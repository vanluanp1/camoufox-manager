use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use rand::Rng;
use tokio::net::TcpStream;
use tokio::sync::{mpsc, Mutex as AsyncMutex};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use url::Url;

use crate::config::{AppState, SyncCommand, SyncSessionHandle};
use crate::error::{AppError, AppResult};
use crate::models::{now_rfc3339, EngineType, SyncStartReq, SyncStatus};
use crate::{MouseButton, SyncEvent, SyncTransport};

type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

const WS_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const RPC_TIMEOUT: Duration = Duration::from_secs(5);
const MASTER_POLL_INTERVAL: Duration = Duration::from_millis(200);
const SLAVE_QUEUE_CAPACITY: usize = 256;

/// Extended control actions handled by an active synchronizer session.
#[derive(Debug, Clone)]
pub enum SyncAction {
    Navigate(String),
    Reload,
    Back,
    Forward,
    Event(SyncEvent),
    Stop,
}

/// Snapshot of a validated running participant with opt-in debug port enabled.
#[derive(Debug, Clone)]
struct ParticipantInfo {
    profile_id: String,
    engine: EngineType,
    debug_port: u16,
    ws_endpoint: Option<String>,
}

/// Internal messages routed to an active synchronizer coordinator task.
#[derive(Debug, Clone)]
enum CoordinatorMsg {
    Action(SyncAction),
    PruneSlave(String),
}

/// Per-`AppState` runtime control entry for an active synchronizer session.
struct SessionRuntimeEntry {
    started_at: String,
    msg_tx: mpsc::UnboundedSender<CoordinatorMsg>,
    done_rx: tokio::sync::watch::Receiver<bool>,
}

/// Per-`AppState` action channel registry (keyed by `Arc::as_ptr(&state.sync_session)` so parallel
/// instances/tests never collide).
fn action_registry() -> &'static StdMutex<HashMap<usize, SessionRuntimeEntry>> {
    static REGISTRY: OnceLock<StdMutex<HashMap<usize, SessionRuntimeEntry>>> = OnceLock::new();
    REGISTRY.get_or_init(|| StdMutex::new(HashMap::new()))
}

/// Per-`AppState` async mutex serializing `start_sync` / `stop_sync` / `on_profile_stopped`
/// lifecycle transitions so concurrent starts can never overlap or orphan slave workers.
fn lifecycle_locks() -> &'static StdMutex<HashMap<usize, Arc<AsyncMutex<()>>>> {
    static LOCKS: OnceLock<StdMutex<HashMap<usize, Arc<AsyncMutex<()>>>>> = OnceLock::new();
    LOCKS.get_or_init(|| StdMutex::new(HashMap::new()))
}

fn lifecycle_lock_for(state: &AppState) -> Arc<AsyncMutex<()>> {
    let key = state_session_key(state);
    if let Ok(mut guard) = lifecycle_locks().lock() {
        return guard
            .entry(key)
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone();
    }
    Arc::new(AsyncMutex::new(()))
}

fn state_session_key(state: &AppState) -> usize {
    Arc::as_ptr(&state.sync_session) as usize
}

fn register_action_sender(
    key: usize,
    started_at: String,
    msg_tx: mpsc::UnboundedSender<CoordinatorMsg>,
    done_rx: tokio::sync::watch::Receiver<bool>,
) {
    if let Ok(mut guard) = action_registry().lock() {
        guard.insert(
            key,
            SessionRuntimeEntry {
                started_at,
                msg_tx,
                done_rx,
            },
        );
    }
}

fn unregister_action_sender(key: usize, expected_started_at: &str) {
    if let Ok(mut guard) = action_registry().lock() {
        let should_remove = guard
            .get(&key)
            .is_some_and(|entry| entry.started_at == expected_started_at);
        if should_remove {
            guard.remove(&key);
        }
    }
}

fn send_registered_msg(state: &AppState, msg: CoordinatorMsg) -> AppResult<()> {
    let key = state_session_key(state);
    let tx_opt = action_registry()
        .lock()
        .ok()
        .and_then(|guard| guard.get(&key).map(|entry| entry.msg_tx.clone()));
    let Some(tx) = tx_opt else {
        return Err(AppError::Conflict(
            "no active action synchronizer session".to_string(),
        ));
    };
    tx.send(msg)
        .map_err(|_| AppError::Conflict("synchronizer session is no longer running".to_string()))
}

fn send_registered_action(state: &AppState, action: SyncAction) -> AppResult<()> {
    send_registered_msg(state, CoordinatorMsg::Action(action))
}

struct SlaveWorkerEntry {
    profile_id: String,
    tx: mpsc::Sender<SyncAction>,
    cancel_tx: tokio::sync::watch::Sender<bool>,
    handle: tokio::task::JoinHandle<()>,
}

// ============================================================================
// Anti-Detect Jitter Helpers & URL Validation
// ============================================================================

/// Compute an independent randomized delay in milliseconds within `min_ms..=max_ms`.
pub fn compute_jitter_delay(min_ms: u64, max_ms: u64) -> u64 {
    if min_ms >= max_ms {
        return min_ms;
    }
    let mut rng = rand::thread_rng();
    rng.gen_range(min_ms..=max_ms)
}

/// Apply uniform random `±max_offset_px` pixel jitter to pointer coordinates, clamped to `>= 0.0`.
pub fn compute_jittered_point(x: f64, y: f64, max_offset_px: i32) -> (f64, f64) {
    if max_offset_px <= 0 {
        return (x.max(0.0), y.max(0.0));
    }
    let mut rng = rand::thread_rng();
    let dx = rng.gen_range(-max_offset_px..=max_offset_px);
    let dy = rng.gen_range(-max_offset_px..=max_offset_px);
    ((x + f64::from(dx)).max(0.0), (y + f64::from(dy)).max(0.0))
}

/// Return a clone of `event` with randomized spatial jitter applied to pointer/wheel coordinates.
pub fn apply_jitter_to_event(event: &SyncEvent, click_jitter_px: i32) -> SyncEvent {
    match event {
        SyncEvent::MouseMove { x, y } => {
            let (jx, jy) = compute_jittered_point(*x, *y, click_jitter_px);
            SyncEvent::MouseMove { x: jx, y: jy }
        }
        SyncEvent::MouseDown { x, y, button } => {
            let (jx, jy) = compute_jittered_point(*x, *y, click_jitter_px);
            SyncEvent::MouseDown {
                x: jx,
                y: jy,
                button: *button,
            }
        }
        SyncEvent::MouseUp { x, y, button } => {
            let (jx, jy) = compute_jittered_point(*x, *y, click_jitter_px);
            SyncEvent::MouseUp {
                x: jx,
                y: jy,
                button: *button,
            }
        }
        SyncEvent::Wheel {
            x,
            y,
            delta_x,
            delta_y,
        } => {
            let (jx, jy) = compute_jittered_point(*x, *y, click_jitter_px);
            SyncEvent::Wheel {
                x: jx,
                y: jy,
                delta_x: *delta_x,
                delta_y: *delta_y,
            }
        }
        other => other.clone(),
    }
}

/// Validate that `raw` is a syntactically valid `http://` or `https://` URL.
pub fn validate_http_url(raw: &str) -> AppResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::BadRequest("url must not be empty".to_string()));
    }
    let parsed = Url::parse(trimmed)
        .map_err(|err| AppError::BadRequest(format!("invalid url '{trimmed}': {err}")))?;
    match parsed.scheme() {
        "http" | "https" if parsed.host_str().is_some() => Ok(parsed.to_string()),
        scheme => Err(AppError::BadRequest(format!(
            "unsupported url scheme '{scheme}': only http:// and https:// are allowed"
        ))),
    }
}

// ============================================================================
// CDP Payload Builders & Stealth Guard (ADR-0002: ZERO Runtime.enable on Slaves)
// ============================================================================

/// Enforce ADR-0002 invariant: slave CDP connections MUST NEVER emit `Runtime.enable`
/// (or any `Runtime.*` method) so anti-bot probes cannot fingerprint CDP attachment.
pub fn validate_slave_cdp_method(method: &str) -> AppResult<()> {
    if method.eq_ignore_ascii_case("Runtime.enable") || method.starts_with("Runtime.") {
        return Err(AppError::Forbidden(format!(
            "CDP method '{method}' is strictly forbidden on sync slaves (ADR-0002)"
        )));
    }
    Ok(())
}

fn cdp_mouse_button(button: MouseButton) -> &'static str {
    match button {
        MouseButton::Left => "left",
        MouseButton::Middle => "middle",
        MouseButton::Right => "right",
    }
}

/// Build stealth CDP JSON-RPC command payload(s) for dispatching `event` to a Chromium Slave.
/// Strictly uses `Input.dispatchMouseEvent`, `Input.dispatchKeyEvent`, and `Page.navigate` —
/// NEVER emits `Runtime.enable`.
pub fn build_cdp_slave_payloads(id_start: u64, event: &SyncEvent) -> Vec<serde_json::Value> {
    match event {
        SyncEvent::MouseMove { x, y } => vec![serde_json::json!({
            "id": id_start,
            "method": "Input.dispatchMouseEvent",
            "params": {
                "type": "mouseMoved",
                "x": x,
                "y": y,
            }
        })],
        SyncEvent::MouseDown { x, y, button } => vec![serde_json::json!({
            "id": id_start,
            "method": "Input.dispatchMouseEvent",
            "params": {
                "type": "mousePressed",
                "x": x,
                "y": y,
                "button": cdp_mouse_button(*button),
                "clickCount": 1,
            }
        })],
        SyncEvent::MouseUp { x, y, button } => vec![serde_json::json!({
            "id": id_start,
            "method": "Input.dispatchMouseEvent",
            "params": {
                "type": "mouseReleased",
                "x": x,
                "y": y,
                "button": cdp_mouse_button(*button),
                "clickCount": 1,
            }
        })],
        SyncEvent::Wheel {
            x,
            y,
            delta_x,
            delta_y,
        } => vec![serde_json::json!({
            "id": id_start,
            "method": "Input.dispatchMouseEvent",
            "params": {
                "type": "mouseWheel",
                "x": x,
                "y": y,
                "deltaX": delta_x,
                "deltaY": delta_y,
            }
        })],
        SyncEvent::KeyDown {
            key,
            code,
            text,
            modifiers,
        } => {
            if let Some(txt) = text.as_deref().filter(|t| !t.is_empty()) {
                vec![serde_json::json!({
                    "id": id_start,
                    "method": "Input.dispatchKeyEvent",
                    "params": {
                        "type": "keyDown",
                        "key": key,
                        "code": code,
                        "text": txt,
                        "unmodifiedText": txt,
                        "modifiers": modifiers,
                    }
                })]
            } else {
                vec![serde_json::json!({
                    "id": id_start,
                    "method": "Input.dispatchKeyEvent",
                    "params": {
                        "type": "rawKeyDown",
                        "key": key,
                        "code": code,
                        "modifiers": modifiers,
                    }
                })]
            }
        }
        SyncEvent::KeyUp {
            key,
            code,
            modifiers,
        } => vec![serde_json::json!({
            "id": id_start,
            "method": "Input.dispatchKeyEvent",
            "params": {
                "type": "keyUp",
                "key": key,
                "code": code,
                "modifiers": modifiers,
            }
        })],
        SyncEvent::Navigate { url } => vec![serde_json::json!({
            "id": id_start,
            "method": "Page.navigate",
            "params": {
                "url": url,
            }
        })],
    }
}

/// Build CDP JSON-RPC payload for `Page.reload`.
pub fn build_cdp_reload_payload(id: u64) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "method": "Page.reload",
        "params": {}
    })
}

/// Build CDP JSON-RPC payload for `Page.getNavigationHistory`.
pub fn build_cdp_history_payload(id: u64) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "method": "Page.getNavigationHistory",
        "params": {}
    })
}

/// Build CDP JSON-RPC payload for `Page.navigateToHistoryEntry`.
pub fn build_cdp_navigate_history_entry_payload(id: u64, entry_id: i64) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "method": "Page.navigateToHistoryEntry",
        "params": {
            "entryId": entry_id,
        }
    })
}

/// Discover the active page WebSocket debugger URL from Chromium's `http://127.0.0.1:<port>/json/list`.
pub async fn discover_cdp_page_ws_url(debug_port: u16) -> AppResult<String> {
    let target = discover_cdp_page_target(debug_port).await?;
    Ok(target.ws_url)
}

#[derive(Debug, Clone)]
struct CdpPageTarget {
    ws_url: String,
    page_url: Option<String>,
}

async fn discover_cdp_page_target(debug_port: u16) -> AppResult<CdpPageTarget> {
    let client = reqwest::Client::builder()
        .timeout(WS_CONNECT_TIMEOUT)
        .build()?;
    let list_url = format!("http://127.0.0.1:{debug_port}/json/list");
    let targets: Vec<serde_json::Value> = client.get(&list_url).send().await?.json().await?;

    // Prefer a standard user page target (ignoring DevTools & extensions).
    for target in &targets {
        let is_page = target.get("type").and_then(|v| v.as_str()) == Some("page");
        let page_url = target
            .get("url")
            .and_then(|v| v.as_str())
            .map(ToString::to_string);
        let is_devtools = page_url
            .as_deref()
            .is_some_and(|u| u.starts_with("devtools://"));
        if is_page && !is_devtools {
            if let Some(ws) = target.get("webSocketDebuggerUrl").and_then(|v| v.as_str()) {
                return Ok(CdpPageTarget {
                    ws_url: ws.to_string(),
                    page_url,
                });
            }
        }
    }

    for target in &targets {
        if let Some(ws) = target.get("webSocketDebuggerUrl").and_then(|v| v.as_str()) {
            let page_url = target
                .get("url")
                .and_then(|v| v.as_str())
                .map(ToString::to_string);
            return Ok(CdpPageTarget {
                ws_url: ws.to_string(),
                page_url,
            });
        }
    }

    Err(AppError::Internal(format!(
        "no CDP page target found at {list_url}"
    )))
}

// ============================================================================
// CdpSyncTransport (Chromium)
// ============================================================================

/// Stealth Chromium CDP transport implementing `crate::SyncTransport`.
/// Guarantees ADR-0002: NEVER sends `Runtime.enable` on sync slaves.
pub struct CdpSyncTransport {
    ws: AsyncMutex<Option<WsStream>>,
    next_id: AtomicU64,
}

impl Default for CdpSyncTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl CdpSyncTransport {
    pub fn new() -> Self {
        Self {
            ws: AsyncMutex::new(None),
            next_id: AtomicU64::new(1),
        }
    }

    fn alloc_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    async fn send_raw_payload(&self, payload: &serde_json::Value) -> AppResult<serde_json::Value> {
        if let Some(method) = payload.get("method").and_then(|v| v.as_str()) {
            validate_slave_cdp_method(method)?;
        }
        let expected_id = payload.get("id").and_then(|v| v.as_u64());
        let mut guard = self.ws.lock().await;
        let stream = guard
            .as_mut()
            .ok_or_else(|| AppError::Conflict("CDP transport is not connected".to_string()))?;

        stream
            .send(Message::Text(payload.to_string().into()))
            .await
            .map_err(|err| AppError::Internal(format!("CDP WebSocket send failed: {err}")))?;

        let Some(req_id) = expected_id else {
            return Ok(serde_json::Value::Null);
        };

        read_json_rpc_response(stream, req_id).await
    }

    /// Reload the active Chromium page via `Page.reload`.
    pub async fn reload(&mut self) -> AppResult<()> {
        let payload = build_cdp_reload_payload(self.alloc_id());
        let _ = self.send_raw_payload(&payload).await?;
        Ok(())
    }

    /// Navigate backward in page history via `Page.getNavigationHistory` + `Page.navigateToHistoryEntry`.
    pub async fn go_back(&mut self) -> AppResult<()> {
        self.traverse_history(-1).await
    }

    /// Navigate forward in page history via `Page.getNavigationHistory` + `Page.navigateToHistoryEntry`.
    pub async fn go_forward(&mut self) -> AppResult<()> {
        self.traverse_history(1).await
    }

    async fn traverse_history(&mut self, delta: isize) -> AppResult<()> {
        let hist_payload = build_cdp_history_payload(self.alloc_id());
        let resp = self.send_raw_payload(&hist_payload).await?;
        let current_idx = resp
            .get("currentIndex")
            .and_then(|v| v.as_i64())
            .and_then(|v| isize::try_from(v).ok());
        let entries = resp.get("entries").and_then(|v| v.as_array());

        if let (Some(curr), Some(list)) = (current_idx, entries) {
            let target_idx = curr + delta;
            if target_idx >= 0 {
                if let Some(entry) = list.get(target_idx as usize) {
                    if let Some(entry_id) = entry.get("id").and_then(|v| v.as_i64()) {
                        let nav_payload =
                            build_cdp_navigate_history_entry_payload(self.alloc_id(), entry_id);
                        let _ = self.send_raw_payload(&nav_payload).await?;
                    }
                }
            }
        }
        Ok(())
    }
}

#[async_trait]
impl SyncTransport for CdpSyncTransport {
    fn engine_type(&self) -> EngineType {
        EngineType::Chromium
    }

    async fn connect(&mut self, ws_url: &str) -> AppResult<()> {
        let resolved_url = if ws_url.starts_with("http://") || ws_url.starts_with("https://") {
            let parsed = Url::parse(ws_url)
                .map_err(|err| AppError::BadRequest(format!("invalid CDP URL {ws_url}: {err}")))?;
            let port = parsed.port().ok_or_else(|| {
                AppError::BadRequest(format!("missing port in CDP URL: {ws_url}"))
            })?;
            discover_cdp_page_ws_url(port).await?
        } else {
            ws_url.to_string()
        };

        let (stream, _) = tokio::time::timeout(
            WS_CONNECT_TIMEOUT,
            tokio_tungstenite::connect_async(&resolved_url),
        )
        .await
        .map_err(|_| AppError::Internal(format!("timed out connecting to CDP at {resolved_url}")))?
        .map_err(|err| AppError::Internal(format!("CDP connect failed ({resolved_url}): {err}")))?;

        let mut guard = self.ws.lock().await;
        *guard = Some(stream);
        Ok(())
    }

    async fn dispatch_event(&mut self, event: &SyncEvent) -> AppResult<()> {
        let id = self.alloc_id();
        let payloads = build_cdp_slave_payloads(id, event);
        for payload in payloads {
            let _ = self.send_raw_payload(&payload).await?;
        }
        Ok(())
    }

    async fn navigate(&mut self, url: &str) -> AppResult<()> {
        let valid_url = validate_http_url(url)?;
        self.dispatch_event(&SyncEvent::Navigate { url: valid_url })
            .await
    }

    async fn close(&mut self) -> AppResult<()> {
        let mut guard = self.ws.lock().await;
        if let Some(mut stream) = guard.take() {
            let _ = stream.close(None).await;
        }
        Ok(())
    }
}

// ============================================================================
// WebDriver BiDi Payload Builders & BiDiSyncTransport (Camoucat / Firefox)
// ============================================================================

fn bidi_mouse_button(button: MouseButton) -> u32 {
    match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
    }
}

fn map_key_to_bidi_value(key: &str, text: Option<&str>) -> String {
    match key {
        "Enter" => "\u{E007}".to_string(),
        "Backspace" => "\u{E003}".to_string(),
        "Tab" => "\u{E004}".to_string(),
        "Escape" => "\u{E00C}".to_string(),
        "Space" | " " => " ".to_string(),
        "PageUp" => "\u{E00E}".to_string(),
        "PageDown" => "\u{E00F}".to_string(),
        "End" => "\u{E010}".to_string(),
        "Home" => "\u{E011}".to_string(),
        "ArrowLeft" => "\u{E012}".to_string(),
        "ArrowUp" => "\u{E013}".to_string(),
        "ArrowRight" => "\u{E014}".to_string(),
        "ArrowDown" => "\u{E015}".to_string(),
        "Insert" => "\u{E016}".to_string(),
        "Delete" => "\u{E017}".to_string(),
        "Shift" => "\u{E008}".to_string(),
        "Control" => "\u{E009}".to_string(),
        "Alt" => "\u{E00A}".to_string(),
        "Meta" => "\u{E03D}".to_string(),
        other => {
            if let Some(t) = text {
                if let Some(ch) = t.chars().next() {
                    return ch.to_string();
                }
            }
            if other.chars().count() == 1 {
                other.to_string()
            } else {
                other
                    .chars()
                    .next()
                    .map(|c| c.to_string())
                    .unwrap_or_default()
            }
        }
    }
}

/// Build a W3C WebDriver BiDi JSON-RPC command payload for `browsingContext.navigate` or `input.performActions`.
pub fn build_bidi_event_payload(id: u64, context: &str, event: &SyncEvent) -> serde_json::Value {
    match event {
        SyncEvent::Navigate { url } => serde_json::json!({
            "id": id,
            "method": "browsingContext.navigate",
            "params": {
                "context": context,
                "url": url,
                "wait": "none",
            }
        }),
        SyncEvent::MouseMove { x, y } => serde_json::json!({
            "id": id,
            "method": "input.performActions",
            "params": {
                "context": context,
                "actions": [{
                    "type": "pointer",
                    "id": "mouse",
                    "parameters": { "pointerType": "mouse" },
                    "actions": [{
                        "type": "pointerMove",
                        "x": x.round() as i64,
                        "y": y.round() as i64,
                        "origin": "viewport",
                    }]
                }]
            }
        }),
        SyncEvent::MouseDown { x, y, button } => serde_json::json!({
            "id": id,
            "method": "input.performActions",
            "params": {
                "context": context,
                "actions": [{
                    "type": "pointer",
                    "id": "mouse",
                    "parameters": { "pointerType": "mouse" },
                    "actions": [
                        {
                            "type": "pointerMove",
                            "x": x.round() as i64,
                            "y": y.round() as i64,
                            "origin": "viewport",
                        },
                        {
                            "type": "pointerDown",
                            "button": bidi_mouse_button(*button),
                        }
                    ]
                }]
            }
        }),
        SyncEvent::MouseUp { x, y, button } => serde_json::json!({
            "id": id,
            "method": "input.performActions",
            "params": {
                "context": context,
                "actions": [{
                    "type": "pointer",
                    "id": "mouse",
                    "parameters": { "pointerType": "mouse" },
                    "actions": [
                        {
                            "type": "pointerMove",
                            "x": x.round() as i64,
                            "y": y.round() as i64,
                            "origin": "viewport",
                        },
                        {
                            "type": "pointerUp",
                            "button": bidi_mouse_button(*button),
                        }
                    ]
                }]
            }
        }),
        SyncEvent::Wheel {
            x,
            y,
            delta_x,
            delta_y,
        } => serde_json::json!({
            "id": id,
            "method": "input.performActions",
            "params": {
                "context": context,
                "actions": [{
                    "type": "wheel",
                    "id": "wheel",
                    "actions": [{
                        "type": "scroll",
                        "x": x.round() as i64,
                        "y": y.round() as i64,
                        "deltaX": delta_x.round() as i64,
                        "deltaY": delta_y.round() as i64,
                        "origin": "viewport",
                    }]
                }]
            }
        }),
        SyncEvent::KeyDown { key, text, .. } => {
            let value = map_key_to_bidi_value(key, text.as_deref());
            serde_json::json!({
                "id": id,
                "method": "input.performActions",
                "params": {
                    "context": context,
                    "actions": [{
                        "type": "key",
                        "id": "keyboard",
                        "actions": [{
                            "type": "keyDown",
                            "value": value,
                        }]
                    }]
                }
            })
        }
        SyncEvent::KeyUp { key, .. } => {
            let value = map_key_to_bidi_value(key, None);
            serde_json::json!({
                "id": id,
                "method": "input.performActions",
                "params": {
                    "context": context,
                    "actions": [{
                        "type": "key",
                        "id": "keyboard",
                        "actions": [{
                            "type": "keyUp",
                            "value": value,
                        }]
                    }]
                }
            })
        }
    }
}

/// Build W3C WebDriver BiDi payload for `browsingContext.reload`.
pub fn build_bidi_reload_payload(id: u64, context: &str) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "method": "browsingContext.reload",
        "params": {
            "context": context,
            "wait": "none",
        }
    })
}

/// Build W3C WebDriver BiDi payload for `browsingContext.traverseHistory`.
pub fn build_bidi_traverse_history_payload(
    id: u64,
    context: &str,
    delta: i32,
) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "method": "browsingContext.traverseHistory",
        "params": {
            "context": context,
            "delta": delta,
        }
    })
}

/// W3C WebDriver BiDi transport for Camoucat (Firefox) implementing `crate::SyncTransport`.
pub struct BiDiSyncTransport {
    ws: AsyncMutex<Option<WsStream>>,
    context_id: Option<String>,
    next_id: AtomicU64,
}

impl Default for BiDiSyncTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl BiDiSyncTransport {
    pub fn new() -> Self {
        Self {
            ws: AsyncMutex::new(None),
            context_id: None,
            next_id: AtomicU64::new(1),
        }
    }

    fn alloc_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    async fn send_bidi(&self, payload: &serde_json::Value) -> AppResult<serde_json::Value> {
        let req_id = payload
            .get("id")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| AppError::Internal("BiDi payload missing id".to_string()))?;

        let mut guard = self.ws.lock().await;
        let stream = guard
            .as_mut()
            .ok_or_else(|| AppError::Conflict("BiDi transport is not connected".to_string()))?;

        stream
            .send(Message::Text(payload.to_string().into()))
            .await
            .map_err(|err| AppError::Internal(format!("BiDi WebSocket send failed: {err}")))?;

        read_json_rpc_response(stream, req_id).await
    }

    async fn refresh_context(&mut self) -> AppResult<String> {
        let id = self.alloc_id();
        let req = serde_json::json!({
            "id": id,
            "method": "browsingContext.getTree",
            "params": {}
        });
        let result = self.send_bidi(&req).await?;
        let ctx = result
            .get("contexts")
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.first())
            .and_then(|item| item.get("context"))
            .and_then(|v| v.as_str())
            .map(ToString::to_string)
            .ok_or_else(|| {
                AppError::Internal(
                    "BiDi browsingContext.getTree returned no active context".to_string(),
                )
            })?;
        self.context_id = Some(ctx.clone());
        Ok(ctx)
    }

    async fn ensure_context(&mut self) -> AppResult<String> {
        if let Some(ctx) = &self.context_id {
            return Ok(ctx.clone());
        }
        self.refresh_context().await
    }

    /// Fetch the active browsing context's current URL via `browsingContext.getTree`.
    pub async fn current_url(&mut self) -> AppResult<Option<String>> {
        let id = self.alloc_id();
        let req = serde_json::json!({
            "id": id,
            "method": "browsingContext.getTree",
            "params": {}
        });
        let result = self.send_bidi(&req).await?;
        let first = result
            .get("contexts")
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.first());
        if let Some(ctx) = first
            .and_then(|item| item.get("context"))
            .and_then(|v| v.as_str())
        {
            self.context_id = Some(ctx.to_string());
        }
        Ok(first
            .and_then(|item| item.get("url"))
            .and_then(|v| v.as_str())
            .map(ToString::to_string))
    }

    /// Reload the active Camoucat browsing context via `browsingContext.reload`.
    pub async fn reload(&mut self) -> AppResult<()> {
        let ctx = self.ensure_context().await?;
        let payload = build_bidi_reload_payload(self.alloc_id(), &ctx);
        let _ = self.send_bidi(&payload).await?;
        Ok(())
    }

    /// Navigate backward in history via `browsingContext.traverseHistory`.
    pub async fn go_back(&mut self) -> AppResult<()> {
        let ctx = self.ensure_context().await?;
        let payload = build_bidi_traverse_history_payload(self.alloc_id(), &ctx, -1);
        let _ = self.send_bidi(&payload).await?;
        Ok(())
    }

    /// Navigate forward in history via `browsingContext.traverseHistory`.
    pub async fn go_forward(&mut self) -> AppResult<()> {
        let ctx = self.ensure_context().await?;
        let payload = build_bidi_traverse_history_payload(self.alloc_id(), &ctx, 1);
        let _ = self.send_bidi(&payload).await?;
        Ok(())
    }
}

#[async_trait]
impl SyncTransport for BiDiSyncTransport {
    fn engine_type(&self) -> EngineType {
        EngineType::Camoucat
    }

    async fn connect(&mut self, ws_url: &str) -> AppResult<()> {
        let (stream, _) =
            tokio::time::timeout(WS_CONNECT_TIMEOUT, tokio_tungstenite::connect_async(ws_url))
                .await
                .map_err(|_| {
                    AppError::Internal(format!("timed out connecting to BiDi at {ws_url}"))
                })?
                .map_err(|err| {
                    AppError::Internal(format!("BiDi connect failed ({ws_url}): {err}"))
                })?;

        {
            let mut guard = self.ws.lock().await;
            *guard = Some(stream);
        }

        // Open a WebDriver BiDi session (ignore if Firefox already holds an active session).
        let session_req = serde_json::json!({
            "id": self.alloc_id(),
            "method": "session.new",
            "params": {
                "capabilities": {}
            }
        });
        if let Err(err) = self.send_bidi(&session_req).await {
            tracing::debug!(error = %err, "BiDi session.new returned non-fatal error; continuing");
        }

        let _ = self.refresh_context().await?;
        Ok(())
    }

    async fn dispatch_event(&mut self, event: &SyncEvent) -> AppResult<()> {
        let ctx = self.ensure_context().await?;
        let payload = build_bidi_event_payload(self.alloc_id(), &ctx, event);
        let _ = self.send_bidi(&payload).await?;
        Ok(())
    }

    async fn navigate(&mut self, url: &str) -> AppResult<()> {
        let valid_url = validate_http_url(url)?;
        self.dispatch_event(&SyncEvent::Navigate { url: valid_url })
            .await
    }

    async fn close(&mut self) -> AppResult<()> {
        let end_id = self.alloc_id();
        let end_req = serde_json::json!({
            "id": end_id,
            "method": "session.end",
            "params": {}
        });
        let mut guard = self.ws.lock().await;
        if let Some(mut stream) = guard.take() {
            // Explicitly end the WebDriver BiDi session so Firefox/Camoucat releases its
            // single active session slot and subsequent sync restarts succeed cleanly.
            let send_res = tokio::time::timeout(
                Duration::from_secs(2),
                stream.send(Message::Text(end_req.to_string().into())),
            )
            .await;
            if matches!(send_res, Ok(Ok(()))) {
                let _ = tokio::time::timeout(
                    Duration::from_secs(2),
                    read_json_rpc_response(&mut stream, end_id),
                )
                .await;
            }
            let _ = tokio::time::timeout(Duration::from_secs(2), stream.close(None)).await;
        }
        self.context_id = None;
        Ok(())
    }
}

async fn read_json_rpc_response(
    stream: &mut WsStream,
    expected_id: u64,
) -> AppResult<serde_json::Value> {
    let deadline = tokio::time::Instant::now() + RPC_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(AppError::Internal(format!(
                "timed out awaiting JSON-RPC response for id {expected_id}"
            )));
        }
        let maybe_frame = tokio::time::timeout(remaining, stream.next())
            .await
            .map_err(|_| {
                AppError::Internal(format!(
                    "timed out awaiting JSON-RPC response for id {expected_id}"
                ))
            })?;
        let Some(frame_res) = maybe_frame else {
            return Err(AppError::Internal(
                "WebSocket closed before response was received".to_string(),
            ));
        };
        let frame =
            frame_res.map_err(|err| AppError::Internal(format!("WebSocket read error: {err}")))?;
        match frame {
            Message::Text(txt) => {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(txt.as_str()) {
                    if val.get("id").and_then(|v| v.as_u64()) == Some(expected_id) {
                        if let Some(err_val) = val.get("error") {
                            return Err(AppError::Internal(format!(
                                "remote protocol error: {err_val}"
                            )));
                        }
                        if val.get("type").and_then(|v| v.as_str()) == Some("error") {
                            let msg = val
                                .get("message")
                                .and_then(|v| v.as_str())
                                .unwrap_or("unknown BiDi error");
                            return Err(AppError::Internal(format!("BiDi error: {msg}")));
                        }
                        return Ok(val
                            .get("result")
                            .cloned()
                            .unwrap_or(serde_json::Value::Null));
                    }
                }
            }
            Message::Ping(data) => {
                let _ = stream.send(Message::Pong(data)).await;
            }
            Message::Close(_) => {
                return Err(AppError::Internal(
                    "remote peer closed WebSocket connection".to_string(),
                ));
            }
            _ => {}
        }
    }
}

// ============================================================================
// Unified Engine Transport Wrapper
// ============================================================================

enum SlaveTransport {
    Cdp(CdpSyncTransport),
    BiDi(BiDiSyncTransport),
}

impl SlaveTransport {
    async fn connect_participant(p: &ParticipantInfo) -> AppResult<Self> {
        match p.engine {
            EngineType::Chromium => {
                let ws_url = match &p.ws_endpoint {
                    Some(ep) if ep.starts_with("ws://") || ep.starts_with("wss://") => ep.clone(),
                    _ => discover_cdp_page_ws_url(p.debug_port).await?,
                };
                let mut transport = CdpSyncTransport::new();
                transport.connect(&ws_url).await?;
                Ok(Self::Cdp(transport))
            }
            EngineType::Camoucat => {
                let ws_url = match &p.ws_endpoint {
                    Some(ep) if ep.starts_with("ws://") || ep.starts_with("wss://") => ep.clone(),
                    _ => format!("ws://127.0.0.1:{}/session", p.debug_port),
                };
                let mut transport = BiDiSyncTransport::new();
                transport.connect(&ws_url).await?;
                Ok(Self::BiDi(transport))
            }
        }
    }

    async fn execute_action(&mut self, action: &SyncAction) -> AppResult<()> {
        match (self, action) {
            (Self::Cdp(t), SyncAction::Navigate(url)) => t.navigate(url).await,
            (Self::BiDi(t), SyncAction::Navigate(url)) => t.navigate(url).await,
            (Self::Cdp(t), SyncAction::Reload) => t.reload().await,
            (Self::BiDi(t), SyncAction::Reload) => t.reload().await,
            (Self::Cdp(t), SyncAction::Back) => t.go_back().await,
            (Self::BiDi(t), SyncAction::Back) => t.go_back().await,
            (Self::Cdp(t), SyncAction::Forward) => t.go_forward().await,
            (Self::BiDi(t), SyncAction::Forward) => t.go_forward().await,
            (Self::Cdp(t), SyncAction::Event(ev)) => t.dispatch_event(ev).await,
            (Self::BiDi(t), SyncAction::Event(ev)) => t.dispatch_event(ev).await,
            (_, SyncAction::Stop) => Ok(()),
        }
    }

    async fn close(&mut self) {
        match self {
            Self::Cdp(t) => {
                let _ = t.close().await;
            }
            Self::BiDi(t) => {
                let _ = t.close().await;
            }
        }
    }
}

// ============================================================================
// Master Observer (Polls Master URL + Captures Input on Master ONLY)
// ============================================================================

const MASTER_CAPTURE_SCRIPT: &str = r#"(() => {
  if (window.__camouSyncInstalled) return;
  window.__camouSyncInstalled = true;
  window.__camouSyncQ = [];
  const push = (ev) => {
    if (window.__camouSyncQ.length >= 64) window.__camouSyncQ.shift();
    window.__camouSyncQ.push(ev);
  };
  const btn = (b) => (b === 1 ? 'middle' : b === 2 ? 'right' : 'left');
  const mods = (e) => (e.altKey ? 1 : 0) | (e.ctrlKey ? 2 : 0) | (e.metaKey ? 4 : 0) | (e.shiftKey ? 8 : 0);
  window.addEventListener('pointerdown', (e) => {
    if (e.isTrusted) push({ type: 'mouse_down', x: e.clientX, y: e.clientY, button: btn(e.button) });
  }, true);
  window.addEventListener('pointerup', (e) => {
    if (e.isTrusted) push({ type: 'mouse_up', x: e.clientX, y: e.clientY, button: btn(e.button) });
  }, true);
  window.addEventListener('wheel', (e) => {
    if (e.isTrusted) push({ type: 'wheel', x: e.clientX, y: e.clientY, delta_x: e.deltaX, delta_y: e.deltaY });
  }, { capture: true, passive: true });
  window.addEventListener('keydown', (e) => {
    if (e.isTrusted) push({
      type: 'key_down',
      key: e.key,
      code: e.code || '',
      text: e.key && e.key.length === 1 ? e.key : null,
      modifiers: mods(e)
    });
  }, true);
  window.addEventListener('keyup', (e) => {
    if (e.isTrusted) push({ type: 'key_up', key: e.key, code: e.code || '', modifiers: mods(e) });
  }, true);
})();"#;

struct MasterObserver {
    info: ParticipantInfo,
    cdp_ws: Option<WsStream>,
    cdp_next_id: u64,
    bidi: Option<BiDiSyncTransport>,
    last_url: Option<String>,
}

impl MasterObserver {
    async fn connect(info: ParticipantInfo) -> Self {
        let mut observer = Self {
            info: info.clone(),
            cdp_ws: None,
            cdp_next_id: 1,
            bidi: None,
            last_url: None,
        };

        match info.engine {
            EngineType::Chromium => {
                if let Ok(target) = discover_cdp_page_target(info.debug_port).await {
                    observer.last_url = target.page_url;
                    if let Ok(Ok((mut ws, _))) = tokio::time::timeout(
                        WS_CONNECT_TIMEOUT,
                        tokio_tungstenite::connect_async(&target.ws_url),
                    )
                    .await
                    {
                        // Install Master-only capture listener (NEVER sent to Slaves; NEVER calls Runtime.enable).
                        let add_script_id = observer.alloc_cdp_id();
                        let add_script = serde_json::json!({
                            "id": add_script_id,
                            "method": "Page.addScriptToEvaluateOnNewDocument",
                            "params": { "source": MASTER_CAPTURE_SCRIPT }
                        });
                        if ws
                            .send(Message::Text(add_script.to_string().into()))
                            .await
                            .is_ok()
                        {
                            let _ = read_json_rpc_response(&mut ws, add_script_id).await;
                        }
                        let eval_id = observer.alloc_cdp_id();
                        let eval_now = serde_json::json!({
                            "id": eval_id,
                            "method": "Runtime.evaluate",
                            "params": {
                                "expression": MASTER_CAPTURE_SCRIPT,
                                "silent": true,
                            }
                        });
                        if ws
                            .send(Message::Text(eval_now.to_string().into()))
                            .await
                            .is_ok()
                        {
                            let _ = read_json_rpc_response(&mut ws, eval_id).await;
                        }
                        observer.cdp_ws = Some(ws);
                    }
                }
            }
            EngineType::Camoucat => {
                let ws_url = info
                    .ws_endpoint
                    .clone()
                    .unwrap_or_else(|| format!("ws://127.0.0.1:{}/session", info.debug_port));
                let mut transport = BiDiSyncTransport::new();
                if transport.connect(&ws_url).await.is_ok() {
                    if let Ok(url) = transport.current_url().await {
                        observer.last_url = url;
                    }
                    observer.bidi = Some(transport);
                }
            }
        }

        observer
    }

    fn alloc_cdp_id(&mut self) -> u64 {
        let id = self.cdp_next_id;
        self.cdp_next_id += 1;
        id
    }

    async fn execute_master_action(&mut self, action: &SyncAction) {
        match self.info.engine {
            EngineType::Chromium => match action {
                SyncAction::Navigate(url) => {
                    self.last_url = Some(url.clone());
                    let req_id = self.alloc_cdp_id();
                    let payload = serde_json::json!({
                        "id": req_id,
                        "method": "Page.navigate",
                        "params": { "url": url }
                    });
                    let _ = self.send_cdp_master(&payload, req_id).await;
                }
                SyncAction::Reload => {
                    let req_id = self.alloc_cdp_id();
                    let payload = build_cdp_reload_payload(req_id);
                    let _ = self.send_cdp_master(&payload, req_id).await;
                }
                SyncAction::Back => {
                    self.traverse_cdp_history(-1).await;
                }
                SyncAction::Forward => {
                    self.traverse_cdp_history(1).await;
                }
                _ => {}
            },
            EngineType::Camoucat => {
                if let Some(bidi) = &mut self.bidi {
                    let _ = match action {
                        SyncAction::Navigate(url) => {
                            self.last_url = Some(url.clone());
                            bidi.navigate(url).await
                        }
                        SyncAction::Reload => bidi.reload().await,
                        SyncAction::Back => bidi.go_back().await,
                        SyncAction::Forward => bidi.go_forward().await,
                        _ => Ok(()),
                    };
                }
            }
        }
    }

    async fn send_cdp_master(
        &mut self,
        payload: &serde_json::Value,
        req_id: u64,
    ) -> Option<serde_json::Value> {
        let ws = self.cdp_ws.as_mut()?;
        if ws
            .send(Message::Text(payload.to_string().into()))
            .await
            .is_err()
        {
            return None;
        }
        read_json_rpc_response(ws, req_id).await.ok()
    }

    async fn traverse_cdp_history(&mut self, delta: isize) {
        let hist_id = self.alloc_cdp_id();
        let hist_payload = build_cdp_history_payload(hist_id);
        let Some(resp) = self.send_cdp_master(&hist_payload, hist_id).await else {
            return;
        };
        let current_idx = resp
            .get("currentIndex")
            .and_then(|v| v.as_i64())
            .and_then(|v| isize::try_from(v).ok());
        let entries = resp.get("entries").and_then(|v| v.as_array());

        if let (Some(curr), Some(list)) = (current_idx, entries) {
            let target_idx = curr + delta;
            if target_idx >= 0 {
                if let Some(entry) = list.get(target_idx as usize) {
                    if let Some(entry_id) = entry.get("id").and_then(|v| v.as_i64()) {
                        if let Some(url) = entry.get("url").and_then(|v| v.as_str()) {
                            self.last_url = Some(url.to_string());
                        }
                        let nav_id = self.alloc_cdp_id();
                        let nav_payload =
                            build_cdp_navigate_history_entry_payload(nav_id, entry_id);
                        let _ = self.send_cdp_master(&nav_payload, nav_id).await;
                    }
                }
            }
        }
    }

    async fn poll_events(&mut self) -> Vec<SyncEvent> {
        let mut events = Vec::new();

        match self.info.engine {
            EngineType::Chromium => {
                // 1. Poll /json/list to detect Master URL navigations reliably.
                if let Ok(target) = discover_cdp_page_target(self.info.debug_port).await {
                    if let Some(url) = target.page_url {
                        if (url.starts_with("http://") || url.starts_with("https://"))
                            && self.last_url.as_deref() != Some(url.as_str())
                        {
                            self.last_url = Some(url.clone());
                            events.push(SyncEvent::Navigate { url });
                        }
                    }
                }

                // 2. Drain captured DOM input events from Master only (no Runtime.enable).
                if let Some(ws) = &mut self.cdp_ws {
                    let req_id = self.cdp_next_id;
                    self.cdp_next_id += 1;
                    let drain = serde_json::json!({
                        "id": req_id,
                        "method": "Runtime.evaluate",
                        "params": {
                            "expression": "JSON.stringify((window.__camouSyncQ || []).splice(0))",
                            "returnByValue": true,
                            "silent": true,
                        }
                    });
                    if ws
                        .send(Message::Text(drain.to_string().into()))
                        .await
                        .is_ok()
                    {
                        if let Ok(result) = read_json_rpc_response(ws, req_id).await {
                            if let Some(raw_json) = result
                                .get("result")
                                .and_then(|r| r.get("value"))
                                .and_then(|v| v.as_str())
                            {
                                if let Ok(drained) =
                                    serde_json::from_str::<Vec<SyncEvent>>(raw_json)
                                {
                                    events.extend(drained);
                                }
                            }
                        }
                    }
                }
            }
            EngineType::Camoucat => {
                if let Some(bidi) = &mut self.bidi {
                    if let Ok(Some(url)) = bidi.current_url().await {
                        if (url.starts_with("http://") || url.starts_with("https://"))
                            && self.last_url.as_deref() != Some(url.as_str())
                        {
                            self.last_url = Some(url.clone());
                            events.push(SyncEvent::Navigate { url });
                        }
                    }
                }
            }
        }

        events
    }

    async fn close(&mut self) {
        if let Some(mut ws) = self.cdp_ws.take() {
            let _ = ws.close(None).await;
        }
        if let Some(mut bidi) = self.bidi.take() {
            let _ = bidi.close().await;
        }
    }
}

// ============================================================================
// Public Synchronizer Lifecycle API
// ============================================================================

/// Start an Action Synchronizer session (`Master -> Slaves`) with opt-in debug port verification
/// (ADR-0002) and randomized per-slave jitter.
pub async fn start_sync(state: Arc<AppState>, req: SyncStartReq) -> AppResult<SyncStatus> {
    let master_id = req.master_id.trim().to_string();
    if master_id.is_empty() {
        return Err(AppError::BadRequest(
            "master_id must not be empty".to_string(),
        ));
    }
    if req.slave_ids.is_empty() {
        return Err(AppError::BadRequest(
            "slave_ids must contain at least one slave profile".to_string(),
        ));
    }
    if req.jitter_min_ms > req.jitter_max_ms {
        return Err(AppError::BadRequest(format!(
            "jitter_min_ms ({}) cannot exceed jitter_max_ms ({})",
            req.jitter_min_ms, req.jitter_max_ms
        )));
    }
    if req.click_jitter_px < 0 {
        return Err(AppError::BadRequest(
            "click_jitter_px must be non-negative".to_string(),
        ));
    }

    let mut seen_slaves = HashSet::new();
    let mut slave_ids = Vec::with_capacity(req.slave_ids.len());
    for raw_id in &req.slave_ids {
        let sid = raw_id.trim().to_string();
        if sid.is_empty() {
            continue;
        }
        if sid == master_id {
            return Err(AppError::BadRequest(format!(
                "master profile '{master_id}' cannot also be listed in slave_ids"
            )));
        }
        if seen_slaves.insert(sid.clone()) {
            slave_ids.push(sid);
        }
    }
    if slave_ids.is_empty() {
        return Err(AppError::BadRequest(
            "slave_ids must contain at least one valid slave profile".to_string(),
        ));
    }

    // Serialize lifecycle transitions per AppState so concurrent start_sync calls
    // never overlap or orphan earlier slave workers.
    let lifecycle_lock = lifecycle_lock_for(&state);
    let _lifecycle_guard = lifecycle_lock.lock().await;

    // Validate all participants are currently running AND have opt-in debug_port enabled.
    let (master_info, slave_infos) = validate_participants(&state, &master_id, &slave_ids).await?;

    // Stop any previous sync session cleanly before starting a new one.
    let _ = stop_sync_unlocked(&state).await;

    let started_at = now_rfc3339();
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<SyncCommand>();
    let (msg_tx, mut msg_rx) = mpsc::unbounded_channel::<CoordinatorMsg>();

    // Connect slave transports concurrently with bounded timeouts.
    let connect_futs = slave_infos.iter().map(|info| {
        let p = info.clone();
        async move {
            let res = SlaveTransport::connect_participant(&p).await;
            (p, res)
        }
    });
    let connect_results = futures_util::future::join_all(connect_futs).await;

    let mut connected_slaves: Vec<String> = Vec::new();
    let mut slave_workers: Vec<SlaveWorkerEntry> = Vec::new();
    let mut connect_errors: Vec<String> = Vec::new();

    for (participant, conn_res) in connect_results {
        match conn_res {
            Ok(transport) => {
                let pid = participant.profile_id.clone();
                connected_slaves.push(pid.clone());
                let (slave_cancel_tx, slave_cancel_rx) = tokio::sync::watch::channel(false);
                let (tx, handle) = spawn_slave_worker(
                    pid.clone(),
                    transport,
                    req.jitter_min_ms,
                    req.jitter_max_ms,
                    req.click_jitter_px,
                    state.clone(),
                    slave_cancel_rx,
                );
                slave_workers.push(SlaveWorkerEntry {
                    profile_id: pid,
                    tx,
                    cancel_tx: slave_cancel_tx,
                    handle,
                });
            }
            Err(err) => {
                tracing::warn!(
                    profile_id = %participant.profile_id,
                    engine = %participant.engine,
                    error = %err,
                    "failed to attach sync transport to slave profile"
                );
                connect_errors.push(format!("{}: {err}", participant.profile_id));
            }
        }
    }

    if connected_slaves.is_empty() {
        let detail = if connect_errors.is_empty() {
            "no slave profiles could be connected".to_string()
        } else {
            connect_errors.join("; ")
        };
        let mut guard = state.sync_session.write().await;
        guard.status.active = false;
        guard.status.connected_slaves.clear();
        guard.status.last_error = Some(detail.clone());
        guard.cmd_tx = None;
        return Err(AppError::Internal(format!(
            "failed to attach sync transport to any slave profile: {detail}"
        )));
    }

    let initial_last_error = if connect_errors.is_empty() {
        None
    } else {
        Some(connect_errors.join("; "))
    };

    let status = SyncStatus {
        active: true,
        master_id: Some(master_id.clone()),
        slave_ids: slave_ids.clone(),
        connected_slaves,
        jitter_min_ms: req.jitter_min_ms,
        jitter_max_ms: req.jitter_max_ms,
        click_jitter_px: req.click_jitter_px,
        events_forwarded: 0,
        started_at: Some(started_at.clone()),
        last_error: initial_last_error,
    };

    {
        let mut guard = state.sync_session.write().await;
        *guard = SyncSessionHandle {
            status: status.clone(),
            cmd_tx: Some(cmd_tx),
        };
    }

    let (done_tx, done_rx) = tokio::sync::watch::channel(false);
    let registry_key = state_session_key(&state);
    register_action_sender(registry_key, started_at.clone(), msg_tx, done_rx);

    let session_state = state.clone();
    let session_started_at = started_at.clone();

    tokio::spawn(async move {
        let mut master = MasterObserver::connect(master_info.clone()).await;
        let mut poll_ticker = tokio::time::interval(MASTER_POLL_INTERVAL);

        loop {
            tokio::select! {
                cmd = cmd_rx.recv() => {
                    match cmd {
                        Some(SyncCommand::Navigate(url)) => {
                            let action = SyncAction::Navigate(url);
                            master.execute_master_action(&action).await;
                            let sent = fanout_to_slaves(&slave_workers, &action);
                            if sent > 0 {
                                increment_events_forwarded(&session_state, 1).await;
                            }
                        }
                        Some(SyncCommand::Stop) | None => {
                            break;
                        }
                    }
                }
                msg = msg_rx.recv() => {
                    match msg {
                        Some(CoordinatorMsg::Action(SyncAction::Stop)) | None => break,
                        Some(CoordinatorMsg::PruneSlave(dead_pid)) => {
                            let mut removed_handles = Vec::new();
                            let mut idx = 0;
                            while idx < slave_workers.len() {
                                if slave_workers[idx].profile_id == dead_pid {
                                    let worker = slave_workers.swap_remove(idx);
                                    let _ = worker.cancel_tx.send(true);
                                    drop(worker.tx);
                                    removed_handles.push(worker.handle);
                                } else {
                                    idx += 1;
                                }
                            }
                            if !removed_handles.is_empty() {
                                let _ = tokio::time::timeout(
                                    Duration::from_secs(2),
                                    futures_util::future::join_all(removed_handles),
                                )
                                .await;
                                let remaining_ids: Vec<String> = slave_workers
                                    .iter()
                                    .map(|w| w.profile_id.clone())
                                    .collect();
                                let mut guard = session_state.sync_session.write().await;
                                if guard.status.started_at.as_deref()
                                    == Some(session_started_at.as_str())
                                {
                                    guard.status.connected_slaves = remaining_ids;
                                }
                            }
                            if slave_workers.is_empty() {
                                tracing::info!(
                                    "last sync slave profile stopped; stopping action synchronizer"
                                );
                                break;
                            }
                        }
                        Some(CoordinatorMsg::Action(action)) => {
                            if matches!(
                                action,
                                SyncAction::Navigate(_)
                                    | SyncAction::Reload
                                    | SyncAction::Back
                                    | SyncAction::Forward
                            ) {
                                master.execute_master_action(&action).await;
                            }
                            let sent = fanout_to_slaves(&slave_workers, &action);
                            if sent > 0 {
                                increment_events_forwarded(&session_state, 1).await;
                            }
                        }
                    }
                }
                _ = poll_ticker.tick() => {
                    // Check Master and Slave liveness atomically under one read lock.
                    let (master_alive, dead_slave_ids): (bool, Vec<String>) = {
                        let guard = session_state.running_profiles.read().await;
                        let m_alive = guard
                            .get(&master_info.profile_id)
                            .is_some_and(|entry| entry.handle.is_alive());
                        let dead: Vec<String> = slave_workers
                            .iter()
                            .filter(|w| {
                                w.tx.is_closed()
                                    || !guard
                                        .get(&w.profile_id)
                                        .is_some_and(|entry| entry.handle.is_alive())
                            })
                            .map(|w| w.profile_id.clone())
                            .collect();
                        (m_alive, dead)
                    };

                    if !master_alive {
                        tracing::info!(
                            master_id = %master_info.profile_id,
                            "master profile exited; stopping action synchronizer"
                        );
                        break;
                    }

                    if !dead_slave_ids.is_empty() {
                        let dead_set: HashSet<&str> =
                            dead_slave_ids.iter().map(String::as_str).collect();
                        let mut removed_handles = Vec::new();
                        let mut idx = 0;
                        while idx < slave_workers.len() {
                            if dead_set.contains(slave_workers[idx].profile_id.as_str()) {
                                let worker = slave_workers.swap_remove(idx);
                                let _ = worker.cancel_tx.send(true);
                                drop(worker.tx);
                                removed_handles.push(worker.handle);
                            } else {
                                idx += 1;
                            }
                        }
                        if !removed_handles.is_empty() {
                            let _ = tokio::time::timeout(
                                Duration::from_secs(2),
                                futures_util::future::join_all(removed_handles),
                            )
                            .await;
                        }
                        let remaining_ids: Vec<String> = slave_workers
                            .iter()
                            .map(|w| w.profile_id.clone())
                            .collect();
                        {
                            let mut guard = session_state.sync_session.write().await;
                            if guard.status.started_at.as_deref()
                                == Some(session_started_at.as_str())
                            {
                                guard.status.connected_slaves = remaining_ids;
                            }
                        }
                        if slave_workers.is_empty() {
                            tracing::info!(
                                "all sync slave profiles exited; stopping action synchronizer"
                            );
                            break;
                        }
                    }

                    let master_events = master.poll_events().await;
                    for ev in master_events {
                        let action = SyncAction::Event(ev);
                        let sent = fanout_to_slaves(&slave_workers, &action);
                        if sent > 0 {
                            increment_events_forwarded(&session_state, 1).await;
                        }
                    }
                }
            }
        }

        // Signal immediate cancellation so buffered jitter delays are discarded and BiDi `session.end`
        // + WS close complete promptly before awaiting worker teardown.
        let mut remaining_handles = Vec::with_capacity(slave_workers.len());
        for worker in slave_workers {
            let _ = worker.cancel_tx.send(true);
            drop(worker.tx);
            remaining_handles.push(worker.handle);
        }
        let _ = tokio::time::timeout(
            Duration::from_secs(3),
            futures_util::future::join_all(remaining_handles),
        )
        .await;
        master.close().await;
        unregister_action_sender(registry_key, &session_started_at);

        let mut guard = session_state.sync_session.write().await;
        if guard.status.started_at.as_deref() == Some(session_started_at.as_str()) {
            guard.status.active = false;
            guard.status.connected_slaves.clear();
            guard.cmd_tx = None;
        }
        let _ = done_tx.send(true);
    });

    tracing::info!(
        master_id = %master_id,
        slaves = slave_ids.len(),
        connected = status.connected_slaves.len(),
        jitter_min_ms = req.jitter_min_ms,
        jitter_max_ms = req.jitter_max_ms,
        click_jitter_px = req.click_jitter_px,
        "action synchronizer session started"
    );

    Ok(status)
}

/// Stop the active Action Synchronizer session if running, awaiting clean transport teardown
/// (including BiDi `session.end`) before returning its final status.
pub async fn stop_sync(state: &AppState) -> AppResult<SyncStatus> {
    let lifecycle_lock = lifecycle_lock_for(state);
    let _lifecycle_guard = lifecycle_lock.lock().await;
    stop_sync_unlocked(state).await
}

async fn stop_sync_unlocked(state: &AppState) -> AppResult<SyncStatus> {
    let cmd_tx = {
        let mut guard = state.sync_session.write().await;
        guard.status.active = false;
        guard.status.connected_slaves.clear();
        guard.cmd_tx.take()
    };
    if let Some(tx) = cmd_tx {
        let _ = tx.send(SyncCommand::Stop);
    }

    let key = state_session_key(state);
    let done_rx = {
        let mut reg = action_registry().lock().ok();
        reg.as_mut().and_then(|map| map.remove(&key)).map(|entry| {
            let _ = entry.msg_tx.send(CoordinatorMsg::Action(SyncAction::Stop));
            entry.done_rx
        })
    };

    if let Some(mut rx) = done_rx {
        let _ = tokio::time::timeout(Duration::from_secs(4), rx.wait_for(|&done| done)).await;
    }

    let mut guard = state.sync_session.write().await;
    guard.status.active = false;
    guard.status.connected_slaves.clear();
    guard.cmd_tx = None;
    Ok(guard.status.clone())
}

/// Notify the Action Synchronizer that `profile_id` has been stopped or deleted.
/// - If `profile_id` is the active Master or the last connected Slave, stops the sync session immediately.
/// - If `profile_id` is one of multiple connected Slaves, prunes it from the session cleanly.
pub async fn on_profile_stopped(state: &AppState, profile_id: &str) {
    let is_relevant = {
        let guard = state.sync_session.read().await;
        guard.status.active
            && (guard.status.master_id.as_deref() == Some(profile_id)
                || guard
                    .status
                    .connected_slaves
                    .iter()
                    .any(|s| s == profile_id)
                || guard.status.slave_ids.iter().any(|s| s == profile_id))
    };
    if !is_relevant {
        return;
    }

    let lifecycle_lock = lifecycle_lock_for(state);
    let _lifecycle_guard = lifecycle_lock.lock().await;

    let should_stop_all = {
        let mut guard = state.sync_session.write().await;
        if !guard.status.active {
            return;
        }
        if guard.status.master_id.as_deref() == Some(profile_id) {
            true
        } else {
            guard.status.connected_slaves.retain(|s| s != profile_id);
            guard.status.connected_slaves.is_empty()
        }
    };

    if should_stop_all {
        tracing::info!(
            profile_id = %profile_id,
            "synced master or last connected slave stopped; stopping action synchronizer"
        );
        let _ = stop_sync_unlocked(state).await;
    } else {
        tracing::info!(
            profile_id = %profile_id,
            "pruning stopped slave profile from active action synchronizer"
        );
        let _ = send_registered_msg(state, CoordinatorMsg::PruneSlave(profile_id.to_string()));
    }
}

/// Return a snapshot of the current Action Synchronizer status.
pub async fn get_sync_status(state: &AppState) -> SyncStatus {
    state.sync_session.read().await.status.clone()
}

/// Broadcast an `http://` or `https://` navigation command to Master and all Slaves (with jitter).
pub async fn broadcast_navigate(state: &AppState, url: &str) -> AppResult<()> {
    let valid_url = validate_http_url(url)?;
    let guard = state.sync_session.read().await;
    if !guard.status.active {
        return Err(AppError::Conflict(
            "no active action synchronizer session".to_string(),
        ));
    }
    let Some(tx) = &guard.cmd_tx else {
        return Err(AppError::Conflict(
            "synchronizer command channel is closed".to_string(),
        ));
    };
    tx.send(SyncCommand::Navigate(valid_url))
        .map_err(|_| AppError::Conflict("synchronizer session is no longer running".to_string()))
}

/// Broadcast a reload command to Master and all Slaves.
pub async fn broadcast_reload(state: &AppState) -> AppResult<()> {
    send_registered_action(state, SyncAction::Reload)
}

/// Broadcast a history-back command to Master and all Slaves.
pub async fn broadcast_back(state: &AppState) -> AppResult<()> {
    send_registered_action(state, SyncAction::Back)
}

/// Broadcast a history-forward command to Master and all Slaves.
pub async fn broadcast_forward(state: &AppState) -> AppResult<()> {
    send_registered_action(state, SyncAction::Forward)
}

/// Relay an explicit `SyncEvent` to all connected Slaves (with randomized per-slave jitter).
pub async fn broadcast_event(state: &AppState, event: SyncEvent) -> AppResult<()> {
    if let SyncEvent::Navigate { url } = &event {
        let _ = validate_http_url(url)?;
    }
    send_registered_action(state, SyncAction::Event(event))
}

async fn validate_participants(
    state: &AppState,
    master_id: &str,
    slave_ids: &[String],
) -> AppResult<(ParticipantInfo, Vec<ParticipantInfo>)> {
    let mut guard = state.running_profiles.write().await;
    guard.retain(|_, entry| entry.handle.is_alive());

    let mut not_running: Vec<String> = Vec::new();
    let mut missing_debug: Vec<String> = Vec::new();

    let all_ids = std::iter::once(master_id).chain(slave_ids.iter().map(String::as_str));
    for pid in all_ids {
        match guard.get(pid) {
            None => not_running.push(pid.to_string()),
            Some(entry) if entry.debug_port.is_none() => missing_debug.push(pid.to_string()),
            Some(_) => {}
        }
    }

    if !not_running.is_empty() {
        return Err(AppError::BadRequest(format!(
            "cannot start sync; profiles are not currently running: {}",
            not_running.join(", ")
        )));
    }

    if !missing_debug.is_empty() {
        return Err(AppError::BadRequest(format!(
            "profiles lack opt-in debug_port (ADR-0002); relaunch with Debug/Sync mode enabled (enable_debug: true): {}",
            missing_debug.join(", ")
        )));
    }

    let extract = |pid: &str| -> AppResult<ParticipantInfo> {
        let entry = guard
            .get(pid)
            .ok_or_else(|| AppError::BadRequest(format!("profile not running: {pid}")))?;
        let debug_port = entry.debug_port.ok_or_else(|| {
            AppError::BadRequest(format!("profile {pid} missing opt-in debug_port"))
        })?;
        Ok(ParticipantInfo {
            profile_id: entry.profile_id.clone(),
            engine: entry.engine,
            debug_port,
            ws_endpoint: entry.ws_endpoint.clone(),
        })
    };

    let master_info = extract(master_id)?;
    let mut slave_infos = Vec::with_capacity(slave_ids.len());
    for sid in slave_ids {
        slave_infos.push(extract(sid)?);
    }

    Ok((master_info, slave_infos))
}

fn spawn_slave_worker(
    profile_id: String,
    mut transport: SlaveTransport,
    jitter_min_ms: u64,
    jitter_max_ms: u64,
    click_jitter_px: i32,
    state: Arc<AppState>,
    mut cancel_rx: tokio::sync::watch::Receiver<bool>,
) -> (mpsc::Sender<SyncAction>, tokio::task::JoinHandle<()>) {
    let (tx, mut rx) = mpsc::channel::<SyncAction>(SLAVE_QUEUE_CAPACITY);
    let handle = tokio::spawn(async move {
        loop {
            if *cancel_rx.borrow() {
                break;
            }
            let action = tokio::select! {
                biased;
                changed = cancel_rx.changed() => {
                    if changed.is_err() || *cancel_rx.borrow() {
                        break;
                    }
                    continue;
                }
                maybe_action = rx.recv() => {
                    match maybe_action {
                        Some(act) => act,
                        None => break,
                    }
                }
            };
            if matches!(action, SyncAction::Stop) {
                break;
            }
            let delay_ms = compute_jitter_delay(jitter_min_ms, jitter_max_ms);
            if delay_ms > 0 {
                let cancelled = tokio::select! {
                    biased;
                    changed = cancel_rx.changed() => changed.is_err() || *cancel_rx.borrow(),
                    _ = tokio::time::sleep(Duration::from_millis(delay_ms)) => false,
                };
                if cancelled || *cancel_rx.borrow() {
                    break;
                }
            }
            let jittered = match &action {
                SyncAction::Event(ev) => {
                    SyncAction::Event(apply_jitter_to_event(ev, click_jitter_px))
                }
                other => other.clone(),
            };
            if let Err(err) = transport.execute_action(&jittered).await {
                tracing::warn!(
                    profile_id = %profile_id,
                    error = %err,
                    "failed dispatching synced action to slave"
                );
                let mut guard = state.sync_session.write().await;
                guard.status.last_error = Some(format!("slave {profile_id}: {err}"));
            }
        }
        transport.close().await;
    });
    (tx, handle)
}

fn fanout_to_slaves(slaves: &[SlaveWorkerEntry], action: &SyncAction) -> usize {
    let mut delivered = 0usize;
    for worker in slaves {
        if worker.tx.try_send(action.clone()).is_ok() {
            delivered += 1;
        } else {
            tracing::warn!(profile_id = %worker.profile_id, "slave sync queue full or closed; dropping action");
        }
    }
    delivered
}

async fn increment_events_forwarded(state: &AppState, delta: u64) {
    let mut guard = state.sync_session.write().await;
    guard.status.events_forwarded = guard.status.events_forwarded.saturating_add(delta);
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AppPaths, ProcessHandle, RunningProfileEntry};
    use tempfile::TempDir;

    struct DummyAliveProcess(u32);
    impl ProcessHandle for DummyAliveProcess {
        fn pid(&self) -> u32 {
            self.0
        }
        fn is_alive(&self) -> bool {
            true
        }
        fn terminate(&self) -> AppResult<()> {
            Ok(())
        }
    }

    fn init_test_state() -> (TempDir, Arc<AppState>) {
        let tmp = TempDir::new().expect("tempdir");
        let paths = AppPaths::from_root(tmp.path().to_path_buf());
        let state = Arc::new(AppState::init(paths).expect("init app state"));
        (tmp, state)
    }

    #[test]
    fn jitter_delay_and_point_stay_strictly_within_bounds() {
        for _ in 0..500 {
            let d = compute_jitter_delay(50, 250);
            assert!((50..=250).contains(&d));
        }
        assert_eq!(compute_jitter_delay(120, 120), 120);
        assert_eq!(compute_jitter_delay(300, 100), 300);

        for _ in 0..500 {
            let (jx, jy) = compute_jittered_point(100.0, 200.0, 4);
            assert!((96.0..=104.0).contains(&jx));
            assert!((196.0..=204.0).contains(&jy));
        }

        // Clamps to >= 0.0 near origin.
        for _ in 0..200 {
            let (jx, jy) = compute_jittered_point(1.0, 0.0, 5);
            assert!(jx >= 0.0);
            assert!(jy >= 0.0);
        }
    }

    #[test]
    fn cdp_slave_payloads_never_emit_runtime_enable_and_guard_blocks_it() {
        let events = [
            SyncEvent::MouseMove { x: 10.5, y: 20.5 },
            SyncEvent::MouseDown {
                x: 50.0,
                y: 60.0,
                button: MouseButton::Left,
            },
            SyncEvent::MouseUp {
                x: 50.0,
                y: 60.0,
                button: MouseButton::Right,
            },
            SyncEvent::Wheel {
                x: 100.0,
                y: 120.0,
                delta_x: 0.0,
                delta_y: 120.0,
            },
            SyncEvent::KeyDown {
                key: "a".to_string(),
                code: "KeyA".to_string(),
                text: Some("a".to_string()),
                modifiers: 0,
            },
            SyncEvent::KeyDown {
                key: "Enter".to_string(),
                code: "Enter".to_string(),
                text: None,
                modifiers: 0,
            },
            SyncEvent::KeyUp {
                key: "a".to_string(),
                code: "KeyA".to_string(),
                modifiers: 0,
            },
            SyncEvent::Navigate {
                url: "https://example.com".to_string(),
            },
        ];

        for (idx, ev) in events.iter().enumerate() {
            let payloads = build_cdp_slave_payloads((idx + 1) as u64, ev);
            assert!(!payloads.is_empty());
            for payload in payloads {
                let raw = payload.to_string();
                assert!(
                    !raw.contains("Runtime.enable"),
                    "CDP slave payload MUST NEVER emit Runtime.enable: {raw}"
                );
                let method = payload["method"].as_str().expect("method string");
                assert!(validate_slave_cdp_method(method).is_ok());
            }
        }

        let reload = build_cdp_reload_payload(99);
        assert_eq!(reload["method"], "Page.reload");
        assert!(!reload.to_string().contains("Runtime.enable"));

        let hist = build_cdp_history_payload(100);
        assert_eq!(hist["method"], "Page.getNavigationHistory");
        let nav_entry = build_cdp_navigate_history_entry_payload(101, 42);
        assert_eq!(nav_entry["method"], "Page.navigateToHistoryEntry");
        assert_eq!(nav_entry["params"]["entryId"], 42);

        // Hard runtime guard MUST reject Runtime.enable!
        assert!(matches!(
            validate_slave_cdp_method("Runtime.enable"),
            Err(AppError::Forbidden(_))
        ));
    }

    #[test]
    fn bidi_payload_builder_produces_valid_w3c_commands() {
        let nav = build_bidi_event_payload(
            1,
            "ctx-1",
            &SyncEvent::Navigate {
                url: "https://mozilla.org".to_string(),
            },
        );
        assert_eq!(nav["method"], "browsingContext.navigate");
        assert_eq!(nav["params"]["context"], "ctx-1");
        assert_eq!(nav["params"]["url"], "https://mozilla.org");
        assert_eq!(nav["params"]["wait"], "none");

        let click = build_bidi_event_payload(
            2,
            "ctx-1",
            &SyncEvent::MouseDown {
                x: 123.4,
                y: 456.6,
                button: MouseButton::Right,
            },
        );
        assert_eq!(click["method"], "input.performActions");
        assert_eq!(click["params"]["actions"][0]["type"], "pointer");
        assert_eq!(click["params"]["actions"][0]["actions"][1]["button"], 2);

        let key = build_bidi_event_payload(
            3,
            "ctx-1",
            &SyncEvent::KeyDown {
                key: "Enter".to_string(),
                code: "Enter".to_string(),
                text: None,
                modifiers: 0,
            },
        );
        assert_eq!(key["method"], "input.performActions");
        assert_eq!(key["params"]["actions"][0]["type"], "key");
        assert_eq!(
            key["params"]["actions"][0]["actions"][0]["value"],
            "\u{E007}"
        );

        let back = build_bidi_traverse_history_payload(4, "ctx-1", -1);
        assert_eq!(back["method"], "browsingContext.traverseHistory");
        assert_eq!(back["params"]["delta"], -1);
    }

    #[tokio::test]
    async fn start_sync_rejects_profiles_without_opt_in_debug_port() {
        let (_tmp, state) = init_test_state();

        {
            let mut running = state.running_profiles.write().await;
            running.insert(
                "master-1".to_string(),
                RunningProfileEntry {
                    profile_id: "master-1".to_string(),
                    profile_name: "Master".to_string(),
                    engine: EngineType::Chromium,
                    core_version: "136.0".to_string(),
                    window_class: "camou-prof-master-1".to_string(),
                    debug_port: Some(9222),
                    ws_endpoint: None,
                    relay_port: None,
                    started_at: now_rfc3339(),
                    handle: Arc::new(DummyAliveProcess(1001)),
                },
            );
            running.insert(
                "slave-no-debug".to_string(),
                RunningProfileEntry {
                    profile_id: "slave-no-debug".to_string(),
                    profile_name: "Slave Clean".to_string(),
                    engine: EngineType::Chromium,
                    core_version: "136.0".to_string(),
                    window_class: "camou-prof-slave-no-debug".to_string(),
                    debug_port: None, // Launched normally without enable_debug!
                    ws_endpoint: None,
                    relay_port: None,
                    started_at: now_rfc3339(),
                    handle: Arc::new(DummyAliveProcess(1002)),
                },
            );
        }

        let err = start_sync(
            state.clone(),
            SyncStartReq {
                master_id: "master-1".to_string(),
                slave_ids: vec!["slave-no-debug".to_string()],
                jitter_min_ms: 50,
                jitter_max_ms: 250,
                click_jitter_px: 3,
            },
        )
        .await;

        match err {
            Err(AppError::BadRequest(msg)) => {
                assert!(
                    msg.contains("slave-no-debug") && msg.contains("enable_debug"),
                    "expected actionable ADR-0002 message, got: {msg}"
                );
            }
            other => panic!("expected BadRequest for missing debug_port, got: {other:?}"),
        }

        // Also validate URL scheme guard.
        assert!(validate_http_url("https://example.com/path").is_ok());
        assert!(validate_http_url("http://127.0.0.1:8080").is_ok());
        assert!(validate_http_url("javascript:alert(1)").is_err());
        assert!(validate_http_url("file:///etc/passwd").is_err());
    }

    #[tokio::test]
    async fn live_mock_cdp_and_bidi_transports_dispatch_without_runtime_enable() {
        // 1. Mock CDP WebSocket server verifying zero Runtime.enable over the wire.
        let cdp_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind cdp");
        let cdp_addr = cdp_listener.local_addr().expect("addr");
        let cdp_seen = Arc::new(AsyncMutex::new(Vec::<String>::new()));
        let cdp_seen_srv = cdp_seen.clone();

        tokio::spawn(async move {
            if let Ok((stream, _)) = cdp_listener.accept().await {
                if let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await {
                    while let Some(Ok(Message::Text(txt))) = ws.next().await {
                        if let Ok(val) = serde_json::from_str::<serde_json::Value>(txt.as_str()) {
                            let id = val["id"].as_u64().unwrap_or(0);
                            if let Some(m) = val["method"].as_str() {
                                cdp_seen_srv.lock().await.push(m.to_string());
                            }
                            let reply = serde_json::json!({"id": id, "result": {}});
                            let _ = ws.send(Message::Text(reply.to_string().into())).await;
                        }
                    }
                }
            }
        });

        let mut cdp = CdpSyncTransport::new();
        cdp.connect(&format!("ws://{cdp_addr}"))
            .await
            .expect("cdp connect");
        cdp.navigate("https://example.com").await.expect("cdp nav");
        cdp.dispatch_event(&SyncEvent::MouseDown {
            x: 40.0,
            y: 50.0,
            button: MouseButton::Left,
        })
        .await
        .expect("cdp mouse");
        cdp.reload().await.expect("cdp reload");
        cdp.close().await.expect("cdp close");

        let recorded_cdp = cdp_seen.lock().await.clone();
        assert_eq!(
            recorded_cdp,
            vec!["Page.navigate", "Input.dispatchMouseEvent", "Page.reload"]
        );
        assert!(!recorded_cdp.iter().any(|m| m.contains("Runtime.enable")));

        // 2. Mock WebDriver BiDi WebSocket server for Camoucat.
        let bidi_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind bidi");
        let bidi_addr = bidi_listener.local_addr().expect("addr");
        let bidi_seen = Arc::new(AsyncMutex::new(Vec::<String>::new()));
        let bidi_seen_srv = bidi_seen.clone();

        tokio::spawn(async move {
            if let Ok((stream, _)) = bidi_listener.accept().await {
                if let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await {
                    while let Some(Ok(Message::Text(txt))) = ws.next().await {
                        if let Ok(val) = serde_json::from_str::<serde_json::Value>(txt.as_str()) {
                            let id = val["id"].as_u64().unwrap_or(0);
                            let method = val["method"].as_str().unwrap_or_default().to_string();
                            bidi_seen_srv.lock().await.push(method.clone());
                            let result = if method == "browsingContext.getTree" {
                                serde_json::json!({
                                    "contexts": [{"context": "ctx-42", "url": "https://example.com"}]
                                })
                            } else {
                                serde_json::json!({})
                            };
                            let reply = serde_json::json!({
                                "type": "success",
                                "id": id,
                                "result": result,
                            });
                            let _ = ws.send(Message::Text(reply.to_string().into())).await;
                        }
                    }
                }
            }
        });

        let mut bidi = BiDiSyncTransport::new();
        bidi.connect(&format!("ws://{bidi_addr}/session"))
            .await
            .expect("bidi connect");
        bidi.navigate("https://camoucat.test")
            .await
            .expect("bidi nav");
        bidi.dispatch_event(&SyncEvent::KeyDown {
            key: "Enter".to_string(),
            code: "Enter".to_string(),
            text: None,
            modifiers: 0,
        })
        .await
        .expect("bidi key");
        bidi.close().await.expect("bidi close");

        let recorded_bidi = bidi_seen.lock().await.clone();
        assert_eq!(
            recorded_bidi,
            vec![
                "session.new",
                "browsingContext.getTree",
                "browsingContext.navigate",
                "input.performActions",
                "session.end",
            ]
        );
    }

    async fn spawn_strict_single_session_bidi_server() -> (u16, Arc<AsyncMutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind strict bidi");
        let port = listener.local_addr().expect("addr").port();
        let methods = Arc::new(AsyncMutex::new(Vec::<String>::new()));
        let active_session = Arc::new(AsyncMutex::new(false));
        let methods_srv = methods.clone();

        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let methods_conn = methods_srv.clone();
                let active_conn = active_session.clone();
                tokio::spawn(async move {
                    if let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await {
                        let mut owns_session = false;
                        while let Some(Ok(Message::Text(txt))) = ws.next().await {
                            let Ok(val) = serde_json::from_str::<serde_json::Value>(txt.as_str())
                            else {
                                continue;
                            };
                            let id = val["id"].as_u64().unwrap_or(0);
                            let method = val["method"].as_str().unwrap_or_default().to_string();
                            methods_conn.lock().await.push(method.clone());

                            let reply = match method.as_str() {
                                "session.new" => {
                                    let mut guard = active_conn.lock().await;
                                    if *guard {
                                        serde_json::json!({
                                            "type": "error",
                                            "id": id,
                                            "error": "session not created",
                                            "message": "Maximum number of active sessions",
                                        })
                                    } else {
                                        *guard = true;
                                        owns_session = true;
                                        serde_json::json!({
                                            "type": "success",
                                            "id": id,
                                            "result": { "sessionId": "s-1", "capabilities": {} },
                                        })
                                    }
                                }
                                "session.end" => {
                                    let mut guard = active_conn.lock().await;
                                    *guard = false;
                                    owns_session = false;
                                    serde_json::json!({
                                        "type": "success",
                                        "id": id,
                                        "result": {},
                                    })
                                }
                                _ if !owns_session => serde_json::json!({
                                    "type": "error",
                                    "id": id,
                                    "error": "invalid session id",
                                    "message": "No active WebDriver BiDi session",
                                }),
                                "browsingContext.getTree" => serde_json::json!({
                                    "type": "success",
                                    "id": id,
                                    "result": {
                                        "contexts": [{ "context": "ctx-1", "url": "https://start.test" }]
                                    },
                                }),
                                _ => serde_json::json!({
                                    "type": "success",
                                    "id": id,
                                    "result": {},
                                }),
                            };
                            let _ = ws.send(Message::Text(reply.to_string().into())).await;
                        }
                    }
                });
            }
        });

        (port, methods)
    }

    #[tokio::test]
    async fn bidi_sync_restart_sends_session_end_and_fails_when_no_slaves_connect() {
        let (_tmp, state) = init_test_state();
        let (master_port, _master_methods) = spawn_strict_single_session_bidi_server().await;
        let (slave_port, slave_methods) = spawn_strict_single_session_bidi_server().await;

        {
            let mut running = state.running_profiles.write().await;
            running.insert(
                "m-bidi".to_string(),
                RunningProfileEntry {
                    profile_id: "m-bidi".to_string(),
                    profile_name: "Master BiDi".to_string(),
                    engine: EngineType::Camoucat,
                    core_version: "159.0".to_string(),
                    window_class: "camou-prof-m-bidi".to_string(),
                    debug_port: Some(master_port),
                    ws_endpoint: None,
                    relay_port: None,
                    started_at: now_rfc3339(),
                    handle: Arc::new(DummyAliveProcess(2001)),
                },
            );
            running.insert(
                "s-bidi".to_string(),
                RunningProfileEntry {
                    profile_id: "s-bidi".to_string(),
                    profile_name: "Slave BiDi".to_string(),
                    engine: EngineType::Camoucat,
                    core_version: "159.0".to_string(),
                    window_class: "camou-prof-s-bidi".to_string(),
                    debug_port: Some(slave_port),
                    ws_endpoint: None,
                    relay_port: None,
                    started_at: now_rfc3339(),
                    handle: Arc::new(DummyAliveProcess(2002)),
                },
            );
            // Closed port to verify start_sync fails instead of returning active: true with 0 slaves.
            let dead_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind dead");
            let dead_port = dead_listener.local_addr().expect("dead addr").port();
            drop(dead_listener);
            running.insert(
                "s-dead".to_string(),
                RunningProfileEntry {
                    profile_id: "s-dead".to_string(),
                    profile_name: "Slave Dead".to_string(),
                    engine: EngineType::Camoucat,
                    core_version: "159.0".to_string(),
                    window_class: "camou-prof-s-dead".to_string(),
                    debug_port: Some(dead_port),
                    ws_endpoint: None,
                    relay_port: None,
                    started_at: now_rfc3339(),
                    handle: Arc::new(DummyAliveProcess(2003)),
                },
            );
        }

        // 1. First sync start -> stop -> immediate restart MUST succeed on strict single-session BiDi.
        let status1 = start_sync(
            state.clone(),
            SyncStartReq {
                master_id: "m-bidi".to_string(),
                slave_ids: vec!["s-bidi".to_string()],
                jitter_min_ms: 0,
                jitter_max_ms: 0,
                click_jitter_px: 0,
            },
        )
        .await
        .expect("first bidi sync start");
        assert!(status1.active);
        assert_eq!(status1.connected_slaves, vec!["s-bidi"]);

        broadcast_navigate(&state, "https://one.example")
            .await
            .expect("nav 1");
        tokio::time::sleep(Duration::from_millis(50)).await;

        let stopped = stop_sync(&state).await.expect("stop 1");
        assert!(!stopped.active);

        // Second start immediately after stop (reproduces QA Bug #1).
        let status2 = start_sync(
            state.clone(),
            SyncStartReq {
                master_id: "m-bidi".to_string(),
                slave_ids: vec!["s-bidi".to_string()],
                jitter_min_ms: 0,
                jitter_max_ms: 0,
                click_jitter_px: 0,
            },
        )
        .await
        .expect("second bidi sync start after stop");
        assert!(status2.active);
        assert_eq!(status2.connected_slaves, vec!["s-bidi"]);

        // Reload & back must work cleanly after restart (verifies action_registry race fix).
        broadcast_reload(&state)
            .await
            .expect("reload after restart");
        broadcast_back(&state).await.expect("back after restart");
        tokio::time::sleep(Duration::from_millis(50)).await;

        let _ = stop_sync(&state).await.expect("stop 2");

        let recorded = slave_methods.lock().await.clone();
        assert_eq!(
            recorded
                .iter()
                .filter(|m| m.as_str() == "session.end")
                .count(),
            2,
            "expected session.end after both stops, got: {recorded:?}"
        );
        assert!(recorded.iter().any(|m| m == "browsingContext.reload"));

        // 2. Starting sync when zero slaves can connect MUST fail and leave active == false.
        let fail_res = start_sync(
            state.clone(),
            SyncStartReq {
                master_id: "m-bidi".to_string(),
                slave_ids: vec!["s-dead".to_string()],
                jitter_min_ms: 0,
                jitter_max_ms: 0,
                click_jitter_px: 0,
            },
        )
        .await;
        assert!(fail_res.is_err());
        assert!(!get_sync_status(&state).await.active);
    }

    #[tokio::test]
    async fn stop_sync_cancels_queued_jittered_events_immediately_and_ends_bidi_session() {
        let (_tmp, state) = init_test_state();
        let (master_port, _) = spawn_strict_single_session_bidi_server().await;
        let (slave_port, slave_methods) = spawn_strict_single_session_bidi_server().await;

        {
            let mut running = state.running_profiles.write().await;
            running.insert(
                "m-q".to_string(),
                RunningProfileEntry {
                    profile_id: "m-q".to_string(),
                    profile_name: "Master Queue".to_string(),
                    engine: EngineType::Camoucat,
                    core_version: "159.0".to_string(),
                    window_class: "camou-prof-m-q".to_string(),
                    debug_port: Some(master_port),
                    ws_endpoint: None,
                    relay_port: None,
                    started_at: now_rfc3339(),
                    handle: Arc::new(DummyAliveProcess(3001)),
                },
            );
            running.insert(
                "s-q".to_string(),
                RunningProfileEntry {
                    profile_id: "s-q".to_string(),
                    profile_name: "Slave Queue".to_string(),
                    engine: EngineType::Camoucat,
                    core_version: "159.0".to_string(),
                    window_class: "camou-prof-s-q".to_string(),
                    debug_port: Some(slave_port),
                    ws_endpoint: None,
                    relay_port: None,
                    started_at: now_rfc3339(),
                    handle: Arc::new(DummyAliveProcess(3002)),
                },
            );
        }

        // 25 queued events × 200ms = 5s of backlog that would exceed the 3s teardown timeout without cancel_rx.
        let started = start_sync(
            state.clone(),
            SyncStartReq {
                master_id: "m-q".to_string(),
                slave_ids: vec!["s-q".to_string()],
                jitter_min_ms: 200,
                jitter_max_ms: 200,
                click_jitter_px: 0,
            },
        )
        .await
        .expect("start sync");
        assert!(started.active);

        for i in 0..25 {
            broadcast_event(
                &state,
                SyncEvent::MouseMove {
                    x: f64::from(i),
                    y: f64::from(i),
                },
            )
            .await
            .expect("broadcast");
        }

        let stop_started = std::time::Instant::now();
        let stopped = stop_sync(&state).await.expect("stop sync");
        assert!(!stopped.active);
        assert!(
            stop_started.elapsed() < Duration::from_millis(1500),
            "stop_sync took too long ({:?}); queued events were not cancelled immediately",
            stop_started.elapsed()
        );

        let recorded = slave_methods.lock().await.clone();
        assert!(
            recorded.iter().any(|m| m == "session.end"),
            "expected BiDi session.end after cancelling backlog, got: {recorded:?}"
        );

        // Immediate restart MUST succeed because session.end cleanly released the BiDi session.
        let restarted = start_sync(
            state.clone(),
            SyncStartReq {
                master_id: "m-q".to_string(),
                slave_ids: vec!["s-q".to_string()],
                jitter_min_ms: 0,
                jitter_max_ms: 0,
                click_jitter_px: 0,
            },
        )
        .await
        .expect("restart sync after cancelled backlog");
        assert!(restarted.active);
        let _ = stop_sync(&state).await;
    }

    #[tokio::test]
    async fn slave_stop_and_exit_prune_or_auto_stop_sync_and_concurrent_starts_serialize() {
        let (_tmp, state) = init_test_state();
        let (master_port, _) = spawn_strict_single_session_bidi_server().await;
        let (slave1_port, _) = spawn_strict_single_session_bidi_server().await;
        let (slave2_port, _) = spawn_strict_single_session_bidi_server().await;

        let make_entry = |id: &str, port: u16, pid: u32| RunningProfileEntry {
            profile_id: id.to_string(),
            profile_name: id.to_string(),
            engine: EngineType::Camoucat,
            core_version: "159.0".to_string(),
            window_class: format!("camou-prof-{id}"),
            debug_port: Some(port),
            ws_endpoint: None,
            relay_port: None,
            started_at: now_rfc3339(),
            handle: Arc::new(DummyAliveProcess(pid)),
        };

        {
            let mut running = state.running_profiles.write().await;
            running.insert(
                "m-live".to_string(),
                make_entry("m-live", master_port, 4001),
            );
            running.insert("s-1".to_string(), make_entry("s-1", slave1_port, 4002));
            running.insert("s-2".to_string(), make_entry("s-2", slave2_port, 4003));
        }

        // 1. Concurrent start_sync calls must serialize cleanly without BiDi session collision.
        let req_a = SyncStartReq {
            master_id: "m-live".to_string(),
            slave_ids: vec!["s-1".to_string(), "s-2".to_string()],
            jitter_min_ms: 0,
            jitter_max_ms: 0,
            click_jitter_px: 0,
        };
        let req_b = req_a.clone();
        let (res_a, res_b) = tokio::join!(
            start_sync(state.clone(), req_a),
            start_sync(state.clone(), req_b)
        );
        assert!(
            res_a.is_ok(),
            "first concurrent start_sync failed: {res_a:?}"
        );
        assert!(
            res_b.is_ok(),
            "second concurrent start_sync failed: {res_b:?}"
        );
        let st = get_sync_status(&state).await;
        assert!(st.active);
        assert_eq!(st.connected_slaves.len(), 2);

        // 2. Stopping 1 of 2 slaves prunes it immediately while keeping sync active on the survivor.
        state.running_profiles.write().await.remove("s-1");
        on_profile_stopped(&state, "s-1").await;
        let st_after_one = get_sync_status(&state).await;
        assert!(st_after_one.active);
        assert_eq!(st_after_one.connected_slaves, vec!["s-2"]);

        // 3. Removing the last remaining slave without calling on_profile_stopped is ALSO caught
        //    automatically by poll_ticker, auto-stopping the session.
        state.running_profiles.write().await.remove("s-2");
        tokio::time::sleep(Duration::from_millis(450)).await;
        let st_after_exit = get_sync_status(&state).await;
        assert!(
            !st_after_exit.active && st_after_exit.connected_slaves.is_empty(),
            "expected sync to auto-stop after last slave exited, got: {st_after_exit:?}"
        );

        // 4. Stopping the sole slave via on_profile_stopped stops sync synchronously & immediately.
        state
            .running_profiles
            .write()
            .await
            .insert("s-1".to_string(), make_entry("s-1", slave1_port, 4004));
        let started_single = start_sync(
            state.clone(),
            SyncStartReq {
                master_id: "m-live".to_string(),
                slave_ids: vec!["s-1".to_string()],
                jitter_min_ms: 0,
                jitter_max_ms: 0,
                click_jitter_px: 0,
            },
        )
        .await
        .expect("start single-slave sync");
        assert!(started_single.active);

        state.running_profiles.write().await.remove("s-1");
        on_profile_stopped(&state, "s-1").await;
        let st_final = get_sync_status(&state).await;
        assert!(!st_final.active);
        assert!(st_final.connected_slaves.is_empty());
        assert!(broadcast_navigate(&state, "https://example.com")
            .await
            .is_err());
    }
}
