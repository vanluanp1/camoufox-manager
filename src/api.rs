use std::str::FromStr;
use std::sync::Arc;

use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use rust_embed::RustEmbed;
use serde::Deserialize;
use serde_json::{json, Value};
use tower_http::trace::TraceLayer;
use url::Url;

use crate::backup;
use crate::config::AppState;
use crate::core_manager;
use crate::db::ProfileFilter;
use crate::error::{AppError, AppResult};
use crate::mcp;
use crate::models::{
    ActivateCoreReq, AddProxyReq, AppSettings, ArrangeWindowsReq, ArrangeWindowsResult, BackupInfo,
    BulkProfileReq, CheckProxyReq, CookieItem, CorePolicy, CoreStatusResponse, CoreTaskStatus,
    CreateBackupReq, CreateProfileReq, DiagnosticsResponse, EngineType, FingerprintConfig,
    ImportCookiesReq, InstallCoreReq, LaunchProfileReq, LaunchResult, MonitorsResponse, OsTarget,
    ProfileView, ProxyPublic, RestoreBackupReq, SyncNavigateReq, SyncStartReq, SyncStatus,
    UpdateProfileReq,
};
use crate::service;
use crate::synchronizer;
use crate::window_tiler;

/// Embedded static frontend assets (`web/index.html`, `web/style.css`, `web/app.js`).
#[derive(RustEmbed)]
#[folder = "web/"]
struct WebAssets;

/// Embedded 256×256 PNG application icon served at `GET /icon.png`.
const APP_ICON_PNG: &[u8] = include_bytes!("../assets/icon-256.png");

/// Build the complete Axum router with embedded Dark Mode UI, protected REST API, and Streamable HTTP `/mcp`.
pub fn build_router(state: Arc<AppState>) -> Router {
    let protected = Router::new()
        // Profiles
        .route("/api/profiles", get(list_profiles).post(create_profile))
        .route("/api/profiles/bulk", post(bulk_profiles))
        .route(
            "/api/profiles/{id}",
            get(get_profile).put(update_profile).delete(delete_profile),
        )
        .route("/api/profiles/{id}/clone", post(clone_profile))
        .route("/api/profiles/{id}/randomize-fp", post(randomize_fp))
        .route("/api/fingerprint/preview", post(preview_fingerprint))
        .route("/api/profiles/{id}/launch", post(launch_profile))
        .route("/api/profiles/{id}/stop", post(stop_profile))
        .route(
            "/api/profiles/{id}/cookies",
            get(export_cookies).post(import_cookies),
        )
        // Proxies
        .route("/api/proxies", get(list_proxies).post(add_proxies))
        .route("/api/proxies/{id}", delete(delete_proxy))
        .route("/api/proxies/check", post(check_proxies))
        // Cores
        .route("/api/cores", get(get_cores))
        .route("/api/cores/check", post(check_cores))
        .route("/api/cores/install", post(install_core))
        .route("/api/cores/tasks/{task_id}", get(get_core_task))
        .route("/api/cores/activate", post(activate_core))
        .route("/api/cores/{engine}/{version}", delete(delete_core))
        // Window Tiler
        .route("/api/windows/monitors", get(list_monitors))
        .route("/api/windows/arrange", post(arrange_windows))
        // Action Synchronizer
        .route("/api/sync/status", get(sync_status))
        .route("/api/sync/start", post(sync_start))
        .route("/api/sync/stop", post(sync_stop))
        .route("/api/sync/navigate", post(sync_navigate))
        .route("/api/sync/reload", post(sync_reload))
        .route("/api/sync/back", post(sync_back))
        .route("/api/sync/forward", post(sync_forward))
        // Backups
        .route("/api/backups", get(list_backups))
        .route("/api/backups/create", post(create_backup))
        .route("/api/backups/restore", post(restore_backup))
        .route("/api/backups/{filename}", delete(delete_backup))
        // Settings, MCP config & Diagnostics
        .route("/api/settings", get(get_settings).put(put_settings))
        .route("/api/mcp/config", get(get_mcp_config))
        .route("/api/diagnostics", get(get_diagnostics))
        // Streamable HTTP MCP endpoint
        .route("/mcp", post(mcp_http_handler))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            local_security_middleware,
        ));

    Router::new()
        .route("/", get(serve_index))
        .route("/index.html", get(serve_index))
        .route("/style.css", get(serve_style_css))
        .route("/app.js", get(serve_app_js))
        .route("/icon.png", get(serve_app_icon))
        .merge(protected)
        .fallback(serve_static_asset)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

// ============================================================================
// Local Security Middleware (DNS Rebinding + CSRF Origin + Bearer Token)
// ============================================================================

async fn local_security_middleware(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let headers = req.headers();

    if let Err(err) = verify_local_host(headers) {
        return err.into_response();
    }
    if let Err(err) = verify_local_origin(headers) {
        return err.into_response();
    }
    if let Err(err) = verify_bearer_token(headers, &state.auth_token) {
        return err.into_response();
    }

    next.run(req).await
}

fn verify_local_host(headers: &HeaderMap) -> AppResult<()> {
    let Some(raw) = headers.get(header::HOST) else {
        return Ok(());
    };
    let host_str = raw
        .to_str()
        .map_err(|_| AppError::Forbidden("invalid Host header".to_string()))?
        .trim();

    let host_only = strip_host_port(host_str);
    if is_loopback_hostname(host_only) {
        Ok(())
    } else {
        Err(AppError::Forbidden(format!(
            "rejected non-local Host header: {host_only}"
        )))
    }
}

fn verify_local_origin(headers: &HeaderMap) -> AppResult<()> {
    let Some(raw) = headers.get(header::ORIGIN) else {
        return Ok(());
    };
    let origin_str = raw
        .to_str()
        .map_err(|_| AppError::Forbidden("invalid Origin header".to_string()))?
        .trim();

    let parsed = Url::parse(origin_str)
        .map_err(|_| AppError::Forbidden("malformed Origin header".to_string()))?;

    let scheme_ok = matches!(parsed.scheme(), "http" | "https");
    let host_ok = parsed.host_str().is_some_and(is_loopback_hostname);

    if scheme_ok && host_ok {
        Ok(())
    } else {
        Err(AppError::Forbidden(format!(
            "rejected cross-origin request from {origin_str}"
        )))
    }
}

fn verify_bearer_token(headers: &HeaderMap, expected: &str) -> AppResult<()> {
    let Some(raw) = headers.get(header::AUTHORIZATION) else {
        return Err(AppError::Unauthorized(
            "missing Authorization Bearer token".to_string(),
        ));
    };
    let value = raw
        .to_str()
        .map_err(|_| AppError::Unauthorized("invalid Authorization header".to_string()))?
        .trim();

    let token = value
        .strip_prefix("Bearer ")
        .or_else(|| value.strip_prefix("bearer "))
        .ok_or_else(|| {
            AppError::Unauthorized("Authorization header must use Bearer scheme".to_string())
        })?
        .trim();

    if constant_time_eq(token.as_bytes(), expected.as_bytes()) {
        Ok(())
    } else {
        Err(AppError::Unauthorized("invalid auth token".to_string()))
    }
}

fn strip_host_port(host: &str) -> &str {
    if host.starts_with('[') {
        // IPv6 literal such as `[::1]:8765`
        match host.find(']') {
            Some(end) => &host[..=end],
            None => host,
        }
    } else {
        host.split(':').next().unwrap_or(host)
    }
}

fn is_loopback_hostname(host: &str) -> bool {
    let trimmed = host.trim();
    if trimmed.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let bare = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    bare.parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

// ============================================================================
// Embedded Static UI Handlers
// ============================================================================

async fn serve_index(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(err) = verify_local_host(&headers) {
        return err.into_response();
    }
    match WebAssets::get("index.html") {
        Some(content) => {
            let html = String::from_utf8_lossy(content.data.as_ref())
                .replace("__AUTH_TOKEN__", &state.auth_token);
            let mut resp = Html(html).into_response();
            resp.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("no-store, no-cache, must-revalidate"),
            );
            resp
        }
        None => AppError::NotFound("embedded web/index.html missing".to_string()).into_response(),
    }
}

async fn serve_style_css() -> Response {
    serve_embedded_path("style.css")
}

async fn serve_app_js() -> Response {
    serve_embedded_path("app.js")
}

async fn serve_app_icon() -> Response {
    let mut resp = (StatusCode::OK, APP_ICON_PNG).into_response();
    resp.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=86400"),
    );
    resp
}

async fn serve_static_asset(req: Request) -> Response {
    let path = req.uri().path().trim_start_matches('/');
    if path.starts_with("api/") || path == "api" || path == "mcp" {
        return AppError::NotFound(format!("unknown endpoint: /{path}")).into_response();
    }
    serve_embedded_path(path)
}

fn serve_embedded_path(path: &str) -> Response {
    match WebAssets::get(path) {
        Some(content) => {
            let mime = mime_guess::from_path(path).first_or_octet_stream();
            let mut resp = (StatusCode::OK, content.data.into_owned()).into_response();
            if let Ok(ct) = HeaderValue::from_str(mime.as_ref()) {
                resp.headers_mut().insert(header::CONTENT_TYPE, ct);
            }
            resp
        }
        None => AppError::NotFound(format!("asset not found: /{path}")).into_response(),
    }
}

// ============================================================================
// Profiles Endpoints
// ============================================================================

#[derive(Debug, Deserialize, Default)]
struct ProfileQueryParams {
    engine: Option<String>,
    group: Option<String>,
    search: Option<String>,
}

async fn list_profiles(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ProfileQueryParams>,
) -> AppResult<Json<Vec<ProfileView>>> {
    let engine = match query.engine.as_deref().map(str::trim) {
        Some(s) if !s.is_empty() && !s.eq_ignore_ascii_case("all") => {
            Some(EngineType::from_str(s)?)
        }
        _ => None,
    };
    let filter = ProfileFilter {
        engine,
        group_name: query
            .group
            .filter(|g| !g.trim().is_empty() && !g.eq_ignore_ascii_case("all")),
        search: query.search.filter(|s| !s.trim().is_empty()),
    };
    let views = service::list_profile_views(&state, Some(&filter)).await?;
    Ok(Json(views))
}

async fn get_profile(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> AppResult<Json<ProfileView>> {
    let view = service::get_profile_view(&state, &id).await?;
    Ok(Json(view))
}

async fn create_profile(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CreateProfileReq>,
) -> AppResult<(StatusCode, Json<ProfileView>)> {
    let view = service::create_profile(&state, req).await?;
    Ok((StatusCode::CREATED, Json(view)))
}

async fn update_profile(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<UpdateProfileReq>,
) -> AppResult<Json<ProfileView>> {
    let view = service::update_profile(&state, &id, req).await?;
    Ok(Json(view))
}

async fn delete_profile(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> AppResult<Json<Value>> {
    let deleted = service::delete_profile(&state, &id).await?;
    if !deleted {
        return Err(AppError::NotFound(format!("profile {id}")));
    }
    Ok(Json(json!({ "deleted": true, "id": id })))
}

async fn clone_profile(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> AppResult<(StatusCode, Json<ProfileView>)> {
    let cloned = service::clone_profile(&state, &id).await?;
    Ok((StatusCode::CREATED, Json(cloned)))
}

#[derive(Debug, Deserialize, Default)]
struct RandomizeFpReq {
    #[serde(default)]
    os_target: Option<OsTarget>,
}

async fn randomize_fp(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Option<Json<RandomizeFpReq>>,
) -> AppResult<Json<ProfileView>> {
    let os_override = body.and_then(|Json(v)| v.os_target);
    let updated = service::randomize_profile_fingerprint_for_os(&state, &id, os_override).await?;
    Ok(Json(updated))
}

#[derive(Debug, Deserialize)]
struct PreviewFpReq {
    engine: EngineType,
    os_target: OsTarget,
    #[serde(default)]
    core_policy: Option<CorePolicy>,
    #[serde(default)]
    pinned_core_version: Option<String>,
    #[serde(default)]
    proxy_id: Option<String>,
}

async fn preview_fingerprint(
    State(state): State<Arc<AppState>>,
    Json(req): Json<PreviewFpReq>,
) -> AppResult<Json<FingerprintConfig>> {
    let fp = service::preview_fingerprint(
        &state,
        req.engine,
        req.os_target,
        req.core_policy.unwrap_or(CorePolicy::Auto),
        req.pinned_core_version.as_deref(),
        req.proxy_id.as_deref(),
    )?;
    Ok(Json(fp))
}

async fn launch_profile(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Option<Json<LaunchProfileReq>>,
) -> AppResult<Json<LaunchResult>> {
    let req = body.map(|Json(v)| v).unwrap_or_default();
    let result = service::launch_profile(state, &id, req).await?;
    Ok(Json(result))
}

async fn stop_profile(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> AppResult<Json<Value>> {
    let stopped = service::stop_profile(&state, &id).await?;
    Ok(Json(json!({ "stopped": stopped, "profile_id": id })))
}

async fn bulk_profiles(
    State(state): State<Arc<AppState>>,
    Json(req): Json<BulkProfileReq>,
) -> AppResult<Json<Value>> {
    let result = service::bulk_profiles(state, req).await?;
    Ok(Json(result))
}

async fn export_cookies(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> AppResult<Json<Vec<CookieItem>>> {
    let cookies = backup::export_profile_cookies(&state, &id).await?;
    Ok(Json(cookies))
}

async fn import_cookies(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<ImportCookiesReq>,
) -> AppResult<Json<Value>> {
    let imported = backup::import_profile_cookies(&state, &id, &req.cookies).await?;
    Ok(Json(json!({ "imported": imported, "profile_id": id })))
}

// ============================================================================
// Proxies Endpoints
// ============================================================================

async fn list_proxies(State(state): State<Arc<AppState>>) -> AppResult<Json<Vec<ProxyPublic>>> {
    let proxies: Vec<ProxyPublic> = state
        .db
        .list_proxies()?
        .into_iter()
        .map(|p| p.to_public())
        .collect();
    Ok(Json(proxies))
}

async fn add_proxies(
    State(state): State<Arc<AppState>>,
    Json(req): Json<AddProxyReq>,
) -> AppResult<(StatusCode, Json<Value>)> {
    let result = service::add_proxies(&state, req)?;
    Ok((StatusCode::CREATED, Json(result)))
}

async fn delete_proxy(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> AppResult<Json<Value>> {
    // Hot-swap any running profiles that used this proxy back to Direct.
    let affected_profiles: Vec<String> = state
        .db
        .list_profiles(None)?
        .into_iter()
        .filter(|p| p.proxy_id.as_deref() == Some(id.as_str()))
        .map(|p| p.id)
        .collect();

    let deleted = state.db.delete_proxy(&id)?;
    if !deleted {
        return Err(AppError::NotFound(format!("proxy {id}")));
    }

    {
        let running = state.running_profiles.read().await;
        for prof_id in &affected_profiles {
            if running.contains_key(prof_id) {
                continue;
            }
            if let Ok(Some(mut profile)) = state.db.get_profile(prof_id) {
                crate::fingerprint::clear_proxy_network_fp(&mut profile.fingerprint);
                profile.updated_at = crate::models::now_rfc3339();
                let _ = state.db.update_profile(&profile);
            }
        }
    }

    for prof_id in affected_profiles {
        let _ = service::hotswap_profile_relay(&state, &prof_id, None).await;
    }

    Ok(Json(json!({ "deleted": true, "id": id })))
}

async fn check_proxies(
    State(state): State<Arc<AppState>>,
    body: Option<Json<CheckProxyReq>>,
) -> AppResult<Json<Vec<ProxyPublic>>> {
    let req = body.map(|Json(v)| v).unwrap_or_default();
    let results = service::check_proxies(&state, req).await?;
    Ok(Json(results))
}

// ============================================================================
// Cores Endpoints
// ============================================================================

async fn get_cores(State(state): State<Arc<AppState>>) -> AppResult<Json<CoreStatusResponse>> {
    let status = core_manager::get_core_status(&state)?;
    Ok(Json(status))
}

async fn check_cores(State(state): State<Arc<AppState>>) -> AppResult<Json<CoreStatusResponse>> {
    let status = core_manager::check_remote_releases(&state).await?;
    Ok(Json(status))
}

async fn install_core(
    State(state): State<Arc<AppState>>,
    Json(req): Json<InstallCoreReq>,
) -> AppResult<(StatusCode, Json<Value>)> {
    let task_id = core_manager::start_install_core(state, req).await?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "task_id": task_id }))))
}

async fn get_core_task(
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
) -> AppResult<Json<CoreTaskStatus>> {
    let task = core_manager::get_core_task(&state, &task_id)
        .await
        .ok_or_else(|| AppError::NotFound(format!("core task {task_id}")))?;
    Ok(Json(task))
}

async fn activate_core(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ActivateCoreReq>,
) -> AppResult<Json<Value>> {
    let engine = req.engine;
    let version = req.version.clone();
    let upgraded = core_manager::activate_core(&state, req)?;
    Ok(Json(json!({
        "activated": true,
        "engine": engine,
        "version": version,
        "upgraded_profiles": upgraded,
    })))
}

async fn delete_core(
    State(state): State<Arc<AppState>>,
    Path((engine_str, version)): Path<(String, String)>,
) -> AppResult<Json<Value>> {
    let engine = EngineType::from_str(&engine_str)?;
    core_manager::remove_core(&state, engine, &version).await?;
    Ok(Json(json!({
        "deleted": true,
        "engine": engine,
        "version": version,
    })))
}

// ============================================================================
// Window Tiler Endpoints
// ============================================================================

async fn list_monitors() -> AppResult<Json<MonitorsResponse>> {
    let resp = window_tiler::list_monitors_response().await?;
    Ok(Json(resp))
}

async fn arrange_windows(
    State(state): State<Arc<AppState>>,
    body: Option<Json<ArrangeWindowsReq>>,
) -> AppResult<Json<ArrangeWindowsResult>> {
    let req = body.map(|Json(v)| v).unwrap_or_default();
    let result = window_tiler::arrange_running_profiles(&state, &req).await?;
    Ok(Json(result))
}

// ============================================================================
// Action Synchronizer Endpoints
// ============================================================================

async fn sync_status(State(state): State<Arc<AppState>>) -> Json<SyncStatus> {
    Json(synchronizer::get_sync_status(&state).await)
}

async fn sync_start(
    State(state): State<Arc<AppState>>,
    Json(req): Json<SyncStartReq>,
) -> AppResult<Json<SyncStatus>> {
    let status = synchronizer::start_sync(state, req).await?;
    Ok(Json(status))
}

async fn sync_stop(State(state): State<Arc<AppState>>) -> AppResult<Json<SyncStatus>> {
    let status = synchronizer::stop_sync(&state).await?;
    Ok(Json(status))
}

async fn sync_navigate(
    State(state): State<Arc<AppState>>,
    Json(req): Json<SyncNavigateReq>,
) -> AppResult<Json<Value>> {
    synchronizer::broadcast_navigate(&state, &req.url).await?;
    Ok(Json(json!({ "ok": true, "url": req.url })))
}

async fn sync_reload(State(state): State<Arc<AppState>>) -> AppResult<Json<Value>> {
    synchronizer::broadcast_reload(&state).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn sync_back(State(state): State<Arc<AppState>>) -> AppResult<Json<Value>> {
    synchronizer::broadcast_back(&state).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn sync_forward(State(state): State<Arc<AppState>>) -> AppResult<Json<Value>> {
    synchronizer::broadcast_forward(&state).await?;
    Ok(Json(json!({ "ok": true })))
}

// ============================================================================
// Backup & Restore Endpoints
// ============================================================================

async fn list_backups(State(state): State<Arc<AppState>>) -> AppResult<Json<Vec<BackupInfo>>> {
    let backups = backup::list_backups(&state).await?;
    Ok(Json(backups))
}

async fn create_backup(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CreateBackupReq>,
) -> AppResult<(StatusCode, Json<BackupInfo>)> {
    let info = backup::create_backup(&state, &req).await?;
    Ok((StatusCode::CREATED, Json(info)))
}

async fn restore_backup(
    State(state): State<Arc<AppState>>,
    Json(req): Json<RestoreBackupReq>,
) -> AppResult<Json<Value>> {
    let summary = backup::restore_backup(&state, &req).await?;
    Ok(Json(summary))
}

async fn delete_backup(
    State(state): State<Arc<AppState>>,
    Path(filename): Path<String>,
) -> AppResult<Json<Value>> {
    let deleted = backup::delete_backup(&state, &filename).await?;
    if !deleted {
        return Err(AppError::NotFound(format!("backup {filename}")));
    }
    Ok(Json(json!({ "deleted": true, "filename": filename })))
}

// ============================================================================
// Settings, MCP Config, Diagnostics & Streamable HTTP /mcp
// ============================================================================

async fn get_settings(State(state): State<Arc<AppState>>) -> AppResult<Json<AppSettings>> {
    Ok(Json(state.db.get_app_settings()?))
}

async fn put_settings(
    State(state): State<Arc<AppState>>,
    Json(mut settings): Json<AppSettings>,
) -> AppResult<Json<AppSettings>> {
    if settings.bind_port == 0 {
        settings.bind_port = AppSettings::default().bind_port;
    }
    if settings.auto_backup_keep == 0 {
        settings.auto_backup_keep = 1;
    }
    if settings.default_jitter_max_ms < settings.default_jitter_min_ms {
        settings.default_jitter_max_ms = settings.default_jitter_min_ms;
    }
    settings.default_click_jitter_px = settings.default_click_jitter_px.max(0);
    state.db.save_app_settings(&settings)?;
    Ok(Json(settings))
}

async fn get_mcp_config(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> AppResult<Json<Value>> {
    let settings = state.db.get_app_settings()?;
    let binary_path = std::env::current_exe()
        .map(crate::config::normalize_windows_verbatim_path)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "camoufox-manager".to_string());

    let host_port = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("127.0.0.1:{}", settings.bind_port));

    let http_url = format!("http://{host_port}/mcp");
    let token = state.auth_token.as_str();

    let stdio_config = json!({
        "mcpServers": {
            "camoufox-manager": {
                "command": binary_path,
                "args": ["--mcp", "--data-dir", state.paths.data_dir.to_string_lossy()]
            }
        }
    });

    let http_config = json!({
        "mcpServers": {
            "camoufox-manager-http": {
                "url": http_url,
                "transport": "streamable-http",
                "headers": {
                    "Authorization": format!("Bearer {token}")
                }
            }
        }
    });

    Ok(Json(json!({
        "binary_path": binary_path,
        "http_url": http_url,
        "auth_token": token,
        "stdio_config": stdio_config,
        "http_config": http_config,
    })))
}

async fn get_diagnostics(
    State(state): State<Arc<AppState>>,
) -> AppResult<Json<DiagnosticsResponse>> {
    let diag = service::build_diagnostics(&state).await?;
    Ok(Json(diag))
}

async fn mcp_http_handler(State(state): State<Arc<AppState>>, body: axum::body::Bytes) -> Response {
    let payload: Value = match serde_json::from_slice(&body) {
        Ok(val) => val,
        Err(err) => {
            return (
                StatusCode::OK,
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": {
                        "code": -32700,
                        "message": format!("parse error: {err}"),
                    }
                })),
            )
                .into_response();
        }
    };
    match mcp::handle_jsonrpc_value(state, payload).await {
        Some(response_json) => (StatusCode::OK, Json(response_json)).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use tempfile::TempDir;
    use tower::ServiceExt;

    use crate::config::AppPaths;
    use crate::db::Database;

    fn test_state() -> (TempDir, Arc<AppState>) {
        let tmp = TempDir::new().expect("tempdir");
        let paths = AppPaths::from_root(tmp.path().to_path_buf());
        paths.ensure_dirs().expect("dirs");
        let db = Database::open_in_memory().expect("db");
        let state = Arc::new(AppState::from_parts(
            paths,
            db,
            "test-secret-token-64chars".to_string(),
        ));
        (tmp, state)
    }

    #[tokio::test]
    async fn index_html_injects_auth_token_and_serves_assets() {
        let (_tmp, state) = test_state();
        let app = build_router(Arc::clone(&state));

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header(header::HOST, "127.0.0.1:8765")
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("response");
        assert_eq!(resp.status(), StatusCode::OK);
        let body = to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .expect("bytes");
        let html = String::from_utf8_lossy(&body);
        assert!(html.contains("test-secret-token-64chars"));
        assert!(!html.contains("__AUTH_TOKEN__"));

        let js_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/app.js")
                    .header(header::HOST, "127.0.0.1:8765")
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("js resp");
        assert_eq!(js_resp.status(), StatusCode::OK);

        let icon_resp = app
            .oneshot(
                Request::builder()
                    .uri("/icon.png")
                    .header(header::HOST, "127.0.0.1:8765")
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("icon resp");
        assert_eq!(icon_resp.status(), StatusCode::OK);
        assert_eq!(
            icon_resp
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("image/png")
        );
        let icon_bytes = to_bytes(icon_resp.into_body(), 1024 * 1024)
            .await
            .expect("icon bytes");
        assert!(icon_bytes.starts_with(&[0x89, b'P', b'N', b'G']));
    }

    #[tokio::test]
    async fn security_middleware_enforces_bearer_host_and_origin() {
        let (_tmp, state) = test_state();
        let app = build_router(Arc::clone(&state));

        // 1. Missing token -> 401
        let unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/profiles")
                    .header(header::HOST, "127.0.0.1:8765")
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // 2. DNS rebinding Host -> 403
        let bad_host = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/profiles")
                    .header(header::HOST, "evil.example.com")
                    .header(header::AUTHORIZATION, "Bearer test-secret-token-64chars")
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(bad_host.status(), StatusCode::FORBIDDEN);

        // 3. Cross-origin CSRF -> 403
        let bad_origin = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/profiles")
                    .header(header::HOST, "127.0.0.1:8765")
                    .header(header::ORIGIN, "https://attacker.tld")
                    .header(header::AUTHORIZATION, "Bearer test-secret-token-64chars")
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(bad_origin.status(), StatusCode::FORBIDDEN);

        // 4. Valid local Host + Origin + Bearer -> 200
        let ok = app
            .oneshot(
                Request::builder()
                    .uri("/api/profiles")
                    .header(header::HOST, "127.0.0.1:8765")
                    .header(header::ORIGIN, "http://127.0.0.1:8765")
                    .header(header::AUTHORIZATION, "Bearer test-secret-token-64chars")
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(ok.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn profile_crud_diagnostics_and_mcp_over_http() {
        let (_tmp, state) = test_state();
        let app = build_router(Arc::clone(&state));
        let auth = "Bearer test-secret-token-64chars";

        // Create profile
        let create_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/profiles")
                    .header(header::HOST, "127.0.0.1:8765")
                    .header(header::AUTHORIZATION, auth)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"name":"Test Camou","engine":"camoucat","os_target":"windows","group_name":"vip","tags":["us"]}"#,
                    ))
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(create_resp.status(), StatusCode::CREATED);
        let created_bytes = to_bytes(create_resp.into_body(), 1024 * 1024)
            .await
            .expect("bytes");
        let created: ProfileView = serde_json::from_slice(&created_bytes).expect("parse");
        assert_eq!(created.profile.name, "Test Camou");
        assert!(!created.running);

        // Diagnostics endpoint
        let diag_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/diagnostics")
                    .header(header::HOST, "127.0.0.1:8765")
                    .header(header::AUTHORIZATION, auth)
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(diag_resp.status(), StatusCode::OK);
        let diag_bytes = to_bytes(diag_resp.into_body(), 1024 * 1024)
            .await
            .expect("bytes");
        let diag: DiagnosticsResponse = serde_json::from_slice(&diag_bytes).expect("diag");
        assert_eq!(diag.app_version, env!("CARGO_PKG_VERSION"));

        // Streamable HTTP /mcp initialize + tools/list
        let mcp_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:8765")
                    .header(header::AUTHORIZATION, auth)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#,
                    ))
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(mcp_resp.status(), StatusCode::OK);
        let mcp_bytes = to_bytes(mcp_resp.into_body(), 1024 * 1024)
            .await
            .expect("bytes");
        let mcp_json: Value = serde_json::from_slice(&mcp_bytes).expect("json");
        let tools = mcp_json["result"]["tools"].as_array().expect("tools array");
        assert!(tools.len() >= 18);

        // Delete profile
        let del_resp = app
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/profiles/{}", created.profile.id))
                    .header(header::HOST, "127.0.0.1:8765")
                    .header(header::AUTHORIZATION, auth)
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(del_resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn update_profile_os_syncs_fingerprint_and_randomize_accepts_os_override() {
        let (_tmp, state) = test_state();
        let app = build_router(Arc::clone(&state));
        let auth = "Bearer test-secret-token-64chars";

        let create_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/profiles")
                    .header(header::HOST, "127.0.0.1:8765")
                    .header(header::AUTHORIZATION, auth)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"name":"OS Switch","engine":"camoucat","os_target":"windows"}"#,
                    ))
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(create_resp.status(), StatusCode::CREATED);
        let created: ProfileView = serde_json::from_slice(
            &to_bytes(create_resp.into_body(), 1024 * 1024)
                .await
                .expect("b"),
        )
        .expect("parse");
        assert_eq!(created.profile.fingerprint.os, OsTarget::Windows);
        assert_eq!(created.profile.fingerprint.platform, "Win32");

        // 1. Update os_target without fingerprint -> regenerates Linux-matching fingerprint
        let update_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri(format!("/api/profiles/{}", created.profile.id))
                    .header(header::HOST, "127.0.0.1:8765")
                    .header(header::AUTHORIZATION, auth)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"os_target":"linux"}"#))
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(update_resp.status(), StatusCode::OK);
        let updated: ProfileView = serde_json::from_slice(
            &to_bytes(update_resp.into_body(), 1024 * 1024)
                .await
                .expect("b"),
        )
        .expect("parse");
        assert_eq!(updated.profile.os_target, OsTarget::Linux);
        assert_eq!(updated.profile.fingerprint.os, OsTarget::Linux);
        assert_eq!(updated.profile.fingerprint.platform, "Linux x86_64");

        // 2. Update os_target WITH stale Windows fingerprint -> rejected with 400 Bad Request
        let stale_payload = serde_json::json!({
            "os_target": "macos",
            "fingerprint": created.profile.fingerprint,
        });
        let coerce_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri(format!("/api/profiles/{}", created.profile.id))
                    .header(header::HOST, "127.0.0.1:8765")
                    .header(header::AUTHORIZATION, auth)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(stale_payload.to_string()))
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(coerce_resp.status(), StatusCode::BAD_REQUEST);

        // 3. Randomize-fp with explicit os_target override -> generates MacIntel fingerprint
        let rand_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/profiles/{}/randomize-fp", created.profile.id))
                    .header(header::HOST, "127.0.0.1:8765")
                    .header(header::AUTHORIZATION, auth)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"os_target":"macos"}"#))
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(rand_resp.status(), StatusCode::OK);
        let randomized: ProfileView = serde_json::from_slice(
            &to_bytes(rand_resp.into_body(), 1024 * 1024)
                .await
                .expect("b"),
        )
        .expect("parse");
        assert_eq!(randomized.profile.os_target, OsTarget::Macos);
        assert_eq!(randomized.profile.fingerprint.os, OsTarget::Macos);
        assert_eq!(randomized.profile.fingerprint.platform, "MacIntel");

        // 4. Randomize-fp with empty body still succeeds
        let rand_empty_resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/profiles/{}/randomize-fp", created.profile.id))
                    .header(header::HOST, "127.0.0.1:8765")
                    .header(header::AUTHORIZATION, auth)
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(rand_empty_resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn loopback_ipv6_mcp_parse_error_fingerprint_preview_and_settings_clamp() {
        let (_tmp, state) = test_state();
        let app = build_router(Arc::clone(&state));
        let auth = "Bearer test-secret-token-64chars";

        // 1. Expanded IPv6 loopback Host/Origin and 127.0.0.2 are accepted; non-loopback rejected.
        assert!(is_loopback_hostname(
            "[0000:0000:0000:0000:0000:0000:0000:0001]"
        ));
        assert!(is_loopback_hostname("0:0:0:0:0:0:0:1"));
        assert!(is_loopback_hostname("127.0.0.2"));
        assert!(!is_loopback_hostname("192.168.1.1"));

        let ipv6_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/profiles")
                    .header(
                        header::HOST,
                        "[0000:0000:0000:0000:0000:0000:0000:0001]:8765",
                    )
                    .header(
                        header::ORIGIN,
                        "http://[0000:0000:0000:0000:0000:0000:0000:0001]:8765",
                    )
                    .header(header::AUTHORIZATION, auth)
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(ipv6_resp.status(), StatusCode::OK);

        // 2. Malformed JSON on /mcp returns HTTP 200 with JSON-RPC -32700 parse error.
        let mcp_bad_json = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:8765")
                    .header(header::AUTHORIZATION, auth)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from("{not-valid-json"))
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(mcp_bad_json.status(), StatusCode::OK);
        let err_val: Value = serde_json::from_slice(
            &to_bytes(mcp_bad_json.into_body(), 64 * 1024)
                .await
                .expect("bytes"),
        )
        .expect("json");
        assert_eq!(err_val["jsonrpc"], "2.0");
        assert_eq!(err_val["error"]["code"], -32700);

        // 3. Read-only /api/fingerprint/preview generates fingerprint without creating/mutating DB.
        let preview_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/fingerprint/preview")
                    .header(header::HOST, "127.0.0.1:8765")
                    .header(header::AUTHORIZATION, auth)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"engine":"chromium","os_target":"macos"}"#))
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(preview_resp.status(), StatusCode::OK);
        let preview_fp: FingerprintConfig = serde_json::from_slice(
            &to_bytes(preview_resp.into_body(), 64 * 1024)
                .await
                .expect("bytes"),
        )
        .expect("fp");
        assert_eq!(preview_fp.os, OsTarget::Macos);
        assert!(state.db.list_profiles(None).expect("list").is_empty());

        // 4. PUT /api/settings clamps negative default_click_jitter_px to 0 and preserves
        //    auto_sync_geoip_on_launch.
        let settings = AppSettings {
            auto_sync_geoip_on_launch: true,
            default_click_jitter_px: -5,
            ..Default::default()
        };
        let put_resp = app
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/settings")
                    .header(header::HOST, "127.0.0.1:8765")
                    .header(header::AUTHORIZATION, auth)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(serde_json::to_string(&settings).expect("ser")))
                    .expect("req"),
            )
            .await
            .expect("resp");
        assert_eq!(put_resp.status(), StatusCode::OK);
        let saved: AppSettings = serde_json::from_slice(
            &to_bytes(put_resp.into_body(), 64 * 1024)
                .await
                .expect("bytes"),
        )
        .expect("settings");
        assert_eq!(saved.default_click_jitter_px, 0);
        assert!(saved.auto_sync_geoip_on_launch);
        assert!(
            state
                .db
                .get_app_settings()
                .expect("reload settings")
                .auto_sync_geoip_on_launch
        );
    }
}
