use std::str::FromStr;
use std::sync::Arc;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::backup;
use crate::config::AppState;
use crate::core_manager;
use crate::db::ProfileFilter;
use crate::error::{AppError, AppResult};
use crate::models::{
    AddProxyReq, ArrangeWindowsReq, CheckProxyReq, CreateBackupReq, CreateProfileReq, EngineType,
    InstallCoreReq, LaunchProfileReq, RestoreBackupReq, SyncStartReq, UpdateProfileReq,
};
use crate::service;
use crate::synchronizer;
use crate::window_tiler;

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// Maximum number of JSON-RPC requests permitted inside a single MCP batch array.
pub const MAX_MCP_BATCH_SIZE: usize = 64;

/// Run the MCP JSON-RPC 2.0 server over stdio (`stdin` -> `stdout`).
///
/// INVARIANT: `stdout` is reserved EXCLUSIVELY for newline-delimited JSON-RPC 2.0 frames.
/// All diagnostics and logs MUST go to `stderr` / log files via `tracing`.
pub async fn run_stdio(state: Arc<AppState>) -> AppResult<()> {
    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut lines = BufReader::new(stdin).lines();

    tracing::info!("MCP stdio server listening on stdin/stdout");

    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let response = match serde_json::from_str::<Value>(trimmed) {
            Ok(req) => handle_jsonrpc_value(Arc::clone(&state), req).await,
            Err(err) => Some(jsonrpc_error(
                Value::Null,
                -32700,
                format!("parse error: {err}"),
            )),
        };

        if let Some(resp_val) = response {
            let mut bytes = serde_json::to_vec(&resp_val)?;
            bytes.push(b'\n');
            stdout.write_all(&bytes).await?;
            stdout.flush().await?;
        }
    }

    tracing::info!("MCP stdio EOF reached, shutting down");
    Ok(())
}

/// Process a single JSON-RPC 2.0 request (or batch) for both Stdio and Streamable HTTP `/mcp`.
/// Returns `None` for notifications (requests without an `id`).
pub async fn handle_jsonrpc_value(state: Arc<AppState>, payload: Value) -> Option<Value> {
    if let Value::Array(items) = payload {
        if items.is_empty() {
            return Some(jsonrpc_error(
                Value::Null,
                -32600,
                "invalid empty batch".to_string(),
            ));
        }
        if items.len() > MAX_MCP_BATCH_SIZE {
            return Some(jsonrpc_error(
                Value::Null,
                -32600,
                format!(
                    "batch size {} exceeds maximum of {MAX_MCP_BATCH_SIZE}",
                    items.len()
                ),
            ));
        }
        let mut results = Vec::new();
        for item in items {
            if let Some(resp) = handle_single_request(Arc::clone(&state), item).await {
                results.push(resp);
            }
        }
        return if results.is_empty() {
            None
        } else {
            Some(Value::Array(results))
        };
    }

    handle_single_request(state, payload).await
}

async fn handle_single_request(state: Arc<AppState>, req: Value) -> Option<Value> {
    let Some(obj) = req.as_object() else {
        return Some(jsonrpc_error(
            Value::Null,
            -32600,
            "invalid JSON-RPC request object".to_string(),
        ));
    };

    let id = obj.get("id").cloned();
    let is_notification = id.is_none();

    let method = match obj.get("method").and_then(Value::as_str) {
        Some(m) => m,
        None => {
            return Some(jsonrpc_error(
                id.unwrap_or(Value::Null),
                -32600,
                "missing method".to_string(),
            ));
        }
    };

    let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

    // Handle notifications (no response required per JSON-RPC 2.0 when `id` is omitted).
    if is_notification {
        if method == "notifications/initialized" {
            tracing::debug!("MCP client signaled notifications/initialized");
        }
        return None;
    }

    let req_id = id.unwrap_or(Value::Null);

    if method.starts_with("notifications/") {
        return Some(jsonrpc_error(
            req_id,
            -32600,
            "notifications must not include an id".to_string(),
        ));
    }

    match method {
        "initialize" => Some(jsonrpc_result(
            req_id,
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": {
                        "listChanged": false
                    }
                },
                "serverInfo": {
                    "name": "camoufox-manager",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
        )),
        "ping" => Some(jsonrpc_result(req_id, json!({}))),
        "tools/list" => Some(jsonrpc_result(
            req_id,
            json!({ "tools": tool_definitions() }),
        )),
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Some(jsonrpc_error(
                    req_id,
                    -32602,
                    "tools/call requires string parameter 'name'".to_string(),
                ));
            };
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let outcome = dispatch_tool(state, name, args).await;
            Some(jsonrpc_result(req_id, format_tool_outcome(outcome)))
        }
        other => Some(jsonrpc_error(
            req_id,
            -32601,
            format!("method not found: {other}"),
        )),
    }
}

fn format_tool_outcome(outcome: AppResult<Value>) -> Value {
    match outcome {
        Ok(value) => {
            let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
            json!({
                "content": [{ "type": "text", "text": text }],
                "structuredContent": value,
                "isError": false,
            })
        }
        Err(err) => json!({
            "content": [{ "type": "text", "text": err.to_string() }],
            "isError": true,
        }),
    }
}

fn jsonrpc_result(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn jsonrpc_error(id: Value, code: i32, message: String) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message,
        }
    })
}

// ============================================================================
// MCP Tool Dispatch
// ============================================================================

async fn dispatch_tool(state: Arc<AppState>, name: &str, args: Value) -> AppResult<Value> {
    match name {
        "list_profiles" => {
            let engine = match args.get("engine").and_then(Value::as_str) {
                Some(s) if !s.trim().is_empty() => Some(EngineType::from_str(s)?),
                _ => None,
            };
            let filter = ProfileFilter {
                engine,
                group_name: args
                    .get("group_name")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
                search: args
                    .get("search")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
            };
            let profiles = service::list_profile_views(&state, Some(&filter)).await?;
            Ok(serde_json::to_value(profiles)?)
        }
        "create_profile" => {
            let req: CreateProfileReq = serde_json::from_value(args)?;
            let created = service::create_profile(&state, req).await?;
            Ok(serde_json::to_value(created)?)
        }
        "update_profile" => {
            let id = required_str(&args, "id")?;
            let req: UpdateProfileReq = serde_json::from_value(args)?;
            let updated = service::update_profile(&state, &id, req).await?;
            Ok(serde_json::to_value(updated)?)
        }
        "delete_profile" => {
            let id = required_str(&args, "id")?;
            let confirm = args
                .get("confirm")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !confirm {
                return Err(AppError::BadRequest(
                    "destructive action delete_profile requires confirm: true".to_string(),
                ));
            }
            let deleted = service::delete_profile(&state, &id).await?;
            if !deleted {
                return Err(AppError::NotFound(format!("profile {id}")));
            }
            Ok(json!({ "deleted": true, "id": id }))
        }
        "launch_profile" => {
            let id = required_str(&args, "id")?;
            let req: LaunchProfileReq = serde_json::from_value(args)?;
            let res = service::launch_profile(state, &id, req).await?;
            Ok(serde_json::to_value(res)?)
        }
        "stop_profile" => {
            let id = required_str(&args, "id")?;
            let stopped = service::stop_profile(&state, &id).await?;
            Ok(json!({ "stopped": stopped, "profile_id": id }))
        }
        "arrange_windows" => {
            let req: ArrangeWindowsReq = serde_json::from_value(args)?;
            let res = window_tiler::arrange_running_profiles(&state, &req).await?;
            Ok(serde_json::to_value(res)?)
        }
        "start_sync" => {
            let req: SyncStartReq = serde_json::from_value(args)?;
            let status = synchronizer::start_sync(state, req).await?;
            Ok(serde_json::to_value(status)?)
        }
        "stop_sync" => {
            let status = synchronizer::stop_sync(&state).await?;
            Ok(serde_json::to_value(status)?)
        }
        "sync_navigate" => {
            let url = required_str(&args, "url")?;
            synchronizer::broadcast_navigate(&state, &url).await?;
            Ok(json!({ "ok": true, "url": url }))
        }
        "list_proxies" => {
            let proxies: Vec<_> = state
                .db
                .list_proxies()?
                .into_iter()
                .map(|p| p.to_public())
                .collect();
            Ok(serde_json::to_value(proxies)?)
        }
        "add_proxy" => {
            let req: AddProxyReq = serde_json::from_value(args)?;
            service::add_proxies(&state, req)
        }
        "check_proxy" => {
            let req: CheckProxyReq = serde_json::from_value(args)?;
            let checked = service::check_proxies(&state, req).await?;
            Ok(serde_json::to_value(checked)?)
        }
        "core_status" => {
            let check_remote = args
                .get("check_remote")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let status = if check_remote {
                core_manager::check_remote_releases(&state).await?
            } else {
                core_manager::get_core_status(&state)?
            };
            Ok(serde_json::to_value(status)?)
        }
        "update_core" => {
            let req: InstallCoreReq = serde_json::from_value(args)?;
            let task_id = core_manager::start_install_core(state, req).await?;
            Ok(json!({ "task_id": task_id, "status": "started" }))
        }
        "create_backup" => {
            let req: CreateBackupReq = serde_json::from_value(args)?;
            let info = backup::create_backup(&state, &req).await?;
            Ok(serde_json::to_value(info)?)
        }
        "restore_backup" => {
            let req: RestoreBackupReq = serde_json::from_value(args)?;
            if !req.confirm {
                return Err(AppError::BadRequest(
                    "destructive action restore_backup requires confirm: true".to_string(),
                ));
            }
            backup::restore_backup(&state, &req).await
        }
        "get_diagnostics" => {
            let diag = service::build_diagnostics(&state).await?;
            Ok(serde_json::to_value(diag)?)
        }
        other => Err(AppError::BadRequest(format!("unknown MCP tool: {other}"))),
    }
}

fn required_str(args: &Value, key: &str) -> AppResult<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .ok_or_else(|| AppError::BadRequest(format!("missing required string argument '{key}'")))
}

// ============================================================================
// MCP Tool Schemas
// ============================================================================

fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "list_profiles",
            "description": "List browser profiles with live running status, proxy summary, and effective core version.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "engine": { "type": "string", "enum": ["camoucat", "chromium"] },
                    "group_name": { "type": "string" },
                    "search": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "create_profile",
            "description": "Create a new Camoucat (Firefox) or fingerprint-chromium profile with an OS-coherent Rust-generated fingerprint.",
            "inputSchema": {
                "type": "object",
                "required": ["name", "engine"],
                "properties": {
                    "name": { "type": "string" },
                    "engine": { "type": "string", "enum": ["camoucat", "chromium"] },
                    "os_target": { "type": "string", "enum": ["windows", "macos", "linux"] },
                    "core_policy": { "type": "string", "enum": ["auto", "pin"] },
                    "pinned_core_version": { "type": "string" },
                    "proxy_id": { "type": "string" },
                    "group_name": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "notes": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "update_profile",
            "description": "Update an existing profile's metadata, proxy (hot-swaps relay if running), core policy, or notes.",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": {
                    "id": { "type": "string" },
                    "name": { "type": "string" },
                    "os_target": { "type": "string", "enum": ["windows", "macos", "linux"] },
                    "core_policy": { "type": "string", "enum": ["auto", "pin"] },
                    "pinned_core_version": { "type": ["string", "null"] },
                    "proxy_id": { "type": ["string", "null"] },
                    "group_name": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "notes": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "delete_profile",
            "description": "Permanently stop and delete a browser profile and its user data directory. Requires confirm: true.",
            "inputSchema": {
                "type": "object",
                "required": ["id", "confirm"],
                "properties": {
                    "id": { "type": "string" },
                    "confirm": { "type": "boolean" }
                }
            }
        }),
        json!({
            "name": "launch_profile",
            "description": "Launch a browser profile through its isolated Local Proxy Relay. Set enable_debug: true only when needed for Sync/MCP.",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": {
                    "id": { "type": "string" },
                    "enable_debug": { "type": "boolean", "default": false },
                    "start_url": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "stop_profile",
            "description": "Terminate a running browser profile tree and shut down its Local Proxy Relay.",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": {
                    "id": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "arrange_windows",
            "description": "Tile running browser profile windows into a grid across the selected monitor.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "profile_ids": { "type": "array", "items": { "type": "string" } },
                    "cols": { "type": "integer", "minimum": 1 },
                    "rows": { "type": "integer", "minimum": 1 },
                    "gap": { "type": "integer", "minimum": 0 },
                    "monitor_id": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "start_sync",
            "description": "Start Action Synchronizer mirroring Master actions to Slaves with Random Jitter (requires opt-in debug ports).",
            "inputSchema": {
                "type": "object",
                "required": ["master_id", "slave_ids"],
                "properties": {
                    "master_id": { "type": "string" },
                    "slave_ids": { "type": "array", "items": { "type": "string" } },
                    "jitter_min_ms": { "type": "integer", "minimum": 0 },
                    "jitter_max_ms": { "type": "integer", "minimum": 0 },
                    "click_jitter_px": { "type": "integer", "minimum": 0 }
                }
            }
        }),
        json!({
            "name": "stop_sync",
            "description": "Stop the currently active Action Synchronizer session.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "sync_navigate",
            "description": "Broadcast a URL navigation to all connected Action Synchronizer slaves.",
            "inputSchema": {
                "type": "object",
                "required": ["url"],
                "properties": {
                    "url": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "list_proxies",
            "description": "List all proxies in the pool (passwords redacted).",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "add_proxy",
            "description": "Add one or multiple proxies (supports raw_lines in host:port:user:pass, http://, socks5:// formats, or structured host/port).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "raw_lines": { "type": "string" },
                    "name": { "type": "string" },
                    "protocol": { "type": "string", "enum": ["http", "https", "socks5"] },
                    "host": { "type": "string" },
                    "port": { "type": "integer" },
                    "username": { "type": "string" },
                    "password": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "check_proxy",
            "description": "Concurrently check proxy connectivity, exit IP, latency, and GeoIP metadata. Omit ids to check all proxies.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "ids": { "type": "array", "items": { "type": "string" } }
                }
            }
        }),
        json!({
            "name": "core_status",
            "description": "Inspect installed and active browser cores for Camoucat and fingerprint-chromium (optionally checking GitHub for updates).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "check_remote": { "type": "boolean", "default": false }
                }
            }
        }),
        json!({
            "name": "update_core",
            "description": "Start an asynchronous download, SHA-256 verification, and atomic install of a Camoucat or Chromium core.",
            "inputSchema": {
                "type": "object",
                "required": ["engine"],
                "properties": {
                    "engine": { "type": "string", "enum": ["camoucat", "chromium"] },
                    "version": { "type": "string" },
                    "activate": { "type": "boolean", "default": true }
                }
            }
        }),
        json!({
            "name": "create_backup",
            "description": "Create a WAL-safe VACUUM INTO backup archive with optional cache exclusion, Cross-OS cookies bundle, and AES-256-GCM encryption.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["full", "selected"] },
                    "profile_ids": { "type": "array", "items": { "type": "string" } },
                    "exclude_cache": { "type": "boolean", "default": true },
                    "cross_os_cookies": { "type": "boolean", "default": false },
                    "password": { "type": "string" },
                    "notes": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "restore_backup",
            "description": "Restore profiles and database from an existing backup archive in data/backups/. Requires confirm: true.",
            "inputSchema": {
                "type": "object",
                "required": ["filename", "confirm"],
                "properties": {
                    "filename": { "type": "string" },
                    "mode": { "type": "string", "enum": ["full", "merge"] },
                    "password": { "type": "string" },
                    "confirm": { "type": "boolean" }
                }
            }
        }),
        json!({
            "name": "get_diagnostics",
            "description": "Return OS/DE info, active cores, running profiles, active local proxy relays, sync status, and redacted recent logs for AI self-diagnosis.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    use crate::config::AppPaths;
    use crate::db::Database;

    fn test_state() -> (TempDir, Arc<AppState>) {
        let tmp = TempDir::new().expect("tempdir");
        let paths = AppPaths::from_root(tmp.path().to_path_buf());
        paths.ensure_dirs().expect("dirs");
        let db = Database::open_in_memory().expect("db");
        let state = Arc::new(AppState::from_parts(paths, db, "mcp-test-tok".to_string()));
        (tmp, state)
    }

    #[tokio::test]
    async fn mcp_initialize_and_tools_list() {
        let (_tmp, state) = test_state();

        let init = handle_jsonrpc_value(
            Arc::clone(&state),
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
        )
        .await
        .expect("init response");
        assert_eq!(init["result"]["protocolVersion"], MCP_PROTOCOL_VERSION);
        assert_eq!(init["result"]["serverInfo"]["name"], "camoufox-manager");

        let notif = handle_jsonrpc_value(
            Arc::clone(&state),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        )
        .await;
        assert!(notif.is_none());

        let notif_with_id = handle_jsonrpc_value(
            Arc::clone(&state),
            json!({"jsonrpc":"2.0","id":99,"method":"notifications/initialized"}),
        )
        .await
        .expect("notification with id must return error");
        assert_eq!(notif_with_id["id"], 99);
        assert_eq!(notif_with_id["error"]["code"], -32600);

        let list = handle_jsonrpc_value(
            state,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
        )
        .await
        .expect("list response");
        let names: Vec<&str> = list["result"]["tools"]
            .as_array()
            .expect("array")
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        for expected in [
            "list_profiles",
            "create_profile",
            "delete_profile",
            "launch_profile",
            "stop_profile",
            "arrange_windows",
            "start_sync",
            "get_diagnostics",
            "restore_backup",
        ] {
            assert!(names.contains(&expected), "missing tool {expected}");
        }
    }

    #[tokio::test]
    async fn mcp_create_list_diagnostics_and_confirm_guard() {
        let (_tmp, state) = test_state();

        // Create profile
        let created = handle_jsonrpc_value(
            Arc::clone(&state),
            json!({
                "jsonrpc":"2.0",
                "id": 10,
                "method":"tools/call",
                "params":{
                    "name":"create_profile",
                    "arguments":{"name":"MCP Alpha","engine":"chromium","os_target":"linux"}
                }
            }),
        )
        .await
        .expect("resp");
        assert_eq!(created["result"]["isError"], false);
        let prof_id = created["result"]["structuredContent"]["id"]
            .as_str()
            .expect("profile id")
            .to_string();

        // List profiles
        let listed = handle_jsonrpc_value(
            Arc::clone(&state),
            json!({
                "jsonrpc":"2.0",
                "id": 11,
                "method":"tools/call",
                "params":{"name":"list_profiles","arguments":{}}
            }),
        )
        .await
        .expect("resp");
        assert_eq!(
            listed["result"]["structuredContent"]
                .as_array()
                .expect("arr")
                .len(),
            1
        );

        // Diagnostics tool
        let diag = handle_jsonrpc_value(
            Arc::clone(&state),
            json!({
                "jsonrpc":"2.0",
                "id": 12,
                "method":"tools/call",
                "params":{"name":"get_diagnostics","arguments":{}}
            }),
        )
        .await
        .expect("resp");
        assert_eq!(diag["result"]["isError"], false);
        assert_eq!(
            diag["result"]["structuredContent"]["app_version"],
            env!("CARGO_PKG_VERSION")
        );

        // Destructive delete without confirm: true MUST fail
        let blocked_del = handle_jsonrpc_value(
            Arc::clone(&state),
            json!({
                "jsonrpc":"2.0",
                "id": 13,
                "method":"tools/call",
                "params":{"name":"delete_profile","arguments":{"id": prof_id}}
            }),
        )
        .await
        .expect("resp");
        assert_eq!(blocked_del["result"]["isError"], true);

        // Destructive restore without confirm: true MUST fail
        let blocked_restore = handle_jsonrpc_value(
            Arc::clone(&state),
            json!({
                "jsonrpc":"2.0",
                "id": 14,
                "method":"tools/call",
                "params":{"name":"restore_backup","arguments":{"filename":"a.zip","confirm":false}}
            }),
        )
        .await
        .expect("resp");
        assert_eq!(blocked_restore["result"]["isError"], true);

        // Delete WITH confirm: true succeeds
        let ok_del = handle_jsonrpc_value(
            state,
            json!({
                "jsonrpc":"2.0",
                "id": 15,
                "method":"tools/call",
                "params":{"name":"delete_profile","arguments":{"id": prof_id, "confirm": true}}
            }),
        )
        .await
        .expect("resp");
        assert_eq!(ok_del["result"]["isError"], false);
        assert_eq!(ok_del["result"]["structuredContent"]["deleted"], true);
    }

    #[tokio::test]
    async fn mcp_rejects_oversized_batch_and_allows_bounded_batch() {
        let (_tmp, state) = test_state();

        let oversized: Vec<Value> = (0..=MAX_MCP_BATCH_SIZE)
            .map(|i| json!({"jsonrpc": "2.0", "id": i, "method": "ping"}))
            .collect();
        let err_resp = handle_jsonrpc_value(Arc::clone(&state), Value::Array(oversized))
            .await
            .expect("oversized batch error");
        assert_eq!(err_resp["error"]["code"], -32600);

        let valid_batch: Vec<Value> = (1..=3)
            .map(|i| json!({"jsonrpc": "2.0", "id": i, "method": "ping"}))
            .collect();
        let ok_resp = handle_jsonrpc_value(state, Value::Array(valid_batch))
            .await
            .expect("valid batch response");
        assert_eq!(ok_resp.as_array().expect("array").len(), 3);
    }
}
