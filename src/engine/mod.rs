pub mod camoucat;
pub mod chromium;

use std::net::TcpListener;

pub use camoucat::{CamoucatEngine, CAMOUCAT_CACHE_DIRS, CAMOU_ENV_CHUNK_BYTES};
pub use chromium::{ChromiumEngine, CHROMIUM_CACHE_DIRS};

use crate::error::{AppError, AppResult};
use crate::models::EngineType;
use crate::BrowserEngine;

/// Return the concrete `BrowserEngine` implementation for the given `EngineType`.
pub fn engine_for(kind: EngineType) -> Box<dyn BrowserEngine> {
    match kind {
        EngineType::Camoucat => Box::new(CamoucatEngine),
        EngineType::Chromium => Box::new(ChromiumEngine),
    }
}

/// Ask the OS for an unused ephemeral TCP port on loopback `127.0.0.1`.
pub fn find_free_local_port() -> AppResult<u16> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    Ok(port)
}

/// Deterministic window class / Wayland `app_id` tag used to match profile windows on Linux.
pub fn window_class_for_profile(profile_id: &str) -> String {
    let sanitized: String = profile_id
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '-'
            }
        })
        .collect();
    format!("camou-prof-{sanitized}")
}

/// Validate a profile launch `start_url` to prevent CLI flag injection (e.g.
/// `--remote-debugging-port=...`) and unsafe non-HTTP URL schemes.
pub fn validate_start_url(raw: &str) -> AppResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::BadRequest(
            "start_url must not be empty".to_string(),
        ));
    }
    if trimmed.starts_with('-') {
        return Err(AppError::BadRequest(format!(
            "invalid start_url `{trimmed}`: CLI flags are not permitted in start_url"
        )));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(AppError::BadRequest(
            "start_url must not contain control characters".to_string(),
        ));
    }
    if trimmed.eq_ignore_ascii_case("about:blank") {
        return Ok("about:blank".to_string());
    }

    let parsed = url::Url::parse(trimmed)
        .map_err(|err| AppError::BadRequest(format!("invalid start_url `{trimmed}`: {err}")))?;
    if !matches!(parsed.scheme(), "http" | "https") || !parsed.has_host() {
        return Err(AppError::BadRequest(format!(
            "invalid start_url `{trimmed}`: only http://, https://, or about:blank are allowed"
        )));
    }
    Ok(trimmed.to_string())
}

/// Defense-in-depth validation on caller-provided or persisted `extra_args` so ADR-0001
/// proxy isolation and ADR-0002 opt-in debugging cannot be bypassed.
pub fn validate_extra_args(extra_args: &[String], debug_enabled: bool) -> AppResult<()> {
    const ALWAYS_BLOCKED: &[&str] = &[
        "-profile",
        "--profile",
        "--user-data-dir",
        "--proxy-server",
        "--proxy-pac-url",
        "--no-proxy-server",
        "--proxy-auto-detect",
        "--host-resolver-rules",
        "--force-webrtc-ip-handling-policy",
        "--webrtc-ip-handling-policy",
        "--disable-non-proxied-udp",
    ];
    const DEBUG_BLOCKED: &[&str] = &[
        "--remote-debugging-port",
        "-remote-debugging-port",
        "--remote-debugging-pipe",
        "-remote-debugging-pipe",
        "--remote-debugging-address",
        "--remote-allow-origins",
        "-marionette",
        "--marionette",
        "-start-debugger-server",
        "--start-debugger-server",
        "-jsdebugger",
        "--devtools",
        "-devtools",
        "--inspect",
        "--inspect-brk",
    ];

    for raw in extra_args {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.chars().any(char::is_control) {
            return Err(AppError::BadRequest(
                "extra_args must not contain control characters".to_string(),
            ));
        }
        let flag_key = trimmed
            .split('=')
            .next()
            .unwrap_or(trimmed)
            .to_ascii_lowercase();
        if ALWAYS_BLOCKED.contains(&flag_key.as_str()) {
            return Err(AppError::BadRequest(format!(
                "extra_args flag `{flag_key}` is reserved by profile/proxy isolation"
            )));
        }
        if !debug_enabled
            && (DEBUG_BLOCKED.contains(&flag_key.as_str())
                || flag_key.starts_with("--remote-debugging")
                || flag_key.starts_with("-remote-debugging"))
        {
            return Err(AppError::BadRequest(format!(
                "extra_args flag `{flag_key}` requires enable_debug: true (ADR-0002)"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_for_returns_matching_engine_types() {
        assert_eq!(
            engine_for(EngineType::Camoucat).engine_type(),
            EngineType::Camoucat
        );
        assert_eq!(
            engine_for(EngineType::Chromium).engine_type(),
            EngineType::Chromium
        );
    }

    #[test]
    fn find_free_local_port_returns_nonzero() {
        let port = find_free_local_port().expect("ephemeral port");
        assert!(port > 0);
    }

    #[test]
    fn window_class_sanitizes_profile_id() {
        assert_eq!(window_class_for_profile("abc-123"), "camou-prof-abc-123");
        assert_eq!(window_class_for_profile("a b/c"), "camou-prof-a-b-c");
    }
}
