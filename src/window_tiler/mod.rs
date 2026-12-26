#[cfg(target_os = "linux")]
pub mod linux;

#[cfg(windows)]
pub mod windows;

use crate::config::AppState;
use crate::error::{AppError, AppResult};
use crate::models::{ArrangeWindowsReq, ArrangeWindowsResult, MonitorInfo, MonitorsResponse};
use crate::{WindowTarget, WindowTiler};

/// Construct the platform-appropriate `WindowTiler` implementation for the host OS/desktop.
pub fn platform_tiler() -> Box<dyn WindowTiler> {
    #[cfg(target_os = "linux")]
    {
        Box::new(linux::LinuxWindowTiler::detect())
    }

    #[cfg(windows)]
    {
        Box::new(windows::WindowsWindowTiler::new())
    }

    #[cfg(not(any(target_os = "linux", windows)))]
    {
        Box::new(UnsupportedWindowTiler)
    }
}

/// Query monitors, desktop environment, and tiling capability for `GET /api/windows/monitors`.
pub async fn list_monitors_response() -> AppResult<MonitorsResponse> {
    let tiler = platform_tiler();
    let monitors = tiler.list_monitors().await?;
    Ok(MonitorsResponse {
        os: std::env::consts::OS.to_string(),
        desktop_env: tiler.desktop_environment(),
        tiling_supported: tiler.is_supported(),
        warning: tiler.warning_message(),
        monitors,
    })
}

/// Arrange running profile windows into a deterministic grid using `crate::compute_grid_rects`
/// through the host OS `WindowTiler`.
pub async fn arrange_running_profiles(
    state: &AppState,
    req: &ArrangeWindowsReq,
) -> AppResult<ArrangeWindowsResult> {
    let tiler = platform_tiler();
    let monitors = tiler.list_monitors().await?;

    let monitor = select_monitor(&monitors, req.monitor_id.as_deref())?;

    let (targets, not_running) = collect_running_targets(state, &req.profile_ids).await;

    if targets.is_empty() {
        return Ok(ArrangeWindowsResult {
            arranged: Vec::new(),
            failed: not_running,
            warning: Some(
                tiler
                    .warning_message()
                    .unwrap_or_else(|| "No running browser profiles to arrange.".to_string()),
            ),
        });
    }

    let mut result = tiler
        .arrange(&targets, monitor, req.cols, req.rows, req.gap)
        .await?;
    for id in not_running {
        if !result.failed.contains(&id) {
            result.failed.push(id);
        }
    }
    Ok(result)
}

fn select_monitor<'a>(
    monitors: &'a [MonitorInfo],
    requested_id: Option<&str>,
) -> AppResult<&'a MonitorInfo> {
    if let Some(req_id) = requested_id.map(str::trim).filter(|s| !s.is_empty()) {
        return monitors
            .iter()
            .find(|m| m.id == req_id || m.name.eq_ignore_ascii_case(req_id))
            .ok_or_else(|| AppError::NotFound(format!("monitor `{req_id}` not found")));
    }

    monitors
        .iter()
        .find(|m| m.is_primary)
        .or_else(|| monitors.first())
        .ok_or_else(|| AppError::Internal("no monitors detected".to_string()))
}

async fn collect_running_targets(
    state: &AppState,
    requested_ids: &[String],
) -> (Vec<WindowTarget>, Vec<String>) {
    let running = state.running_profiles.read().await;
    let mut targets = Vec::new();
    let mut not_running = Vec::new();

    if requested_ids.is_empty() {
        let mut entries: Vec<_> = running
            .values()
            .filter(|entry| entry.handle.is_alive())
            .collect();
        entries.sort_by(|a, b| {
            a.started_at
                .cmp(&b.started_at)
                .then_with(|| a.profile_id.cmp(&b.profile_id))
        });

        for entry in entries {
            targets.push(WindowTarget {
                profile_id: entry.profile_id.clone(),
                pid: entry.handle.pid(),
                window_class: entry.window_class.clone(),
            });
        }
    } else {
        for id in requested_ids {
            match running.get(id) {
                Some(entry) if entry.handle.is_alive() => {
                    targets.push(WindowTarget {
                        profile_id: entry.profile_id.clone(),
                        pid: entry.handle.pid(),
                        window_class: entry.window_class.clone(),
                    });
                }
                _ => not_running.push(id.clone()),
            }
        }
    }

    (targets, not_running)
}

/// Safe default fallback monitor when no display query backend is available.
pub(crate) fn fallback_monitor() -> MonitorInfo {
    MonitorInfo {
        id: "0".to_string(),
        name: "Primary".to_string(),
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
        work_x: 0,
        work_y: 0,
        work_width: 1920,
        work_height: 1040,
        scale: 1.0,
        is_primary: true,
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
struct UnsupportedWindowTiler;

#[cfg(not(any(target_os = "linux", windows)))]
#[async_trait::async_trait]
impl WindowTiler for UnsupportedWindowTiler {
    fn desktop_environment(&self) -> String {
        std::env::consts::OS.to_string()
    }

    fn is_supported(&self) -> bool {
        false
    }

    fn warning_message(&self) -> Option<String> {
        Some(format!(
            "Automated window tiling is not yet implemented for {}.",
            std::env::consts::OS
        ))
    }

    async fn list_monitors(&self) -> AppResult<Vec<MonitorInfo>> {
        Ok(vec![fallback_monitor()])
    }

    async fn arrange(
        &self,
        targets: &[WindowTarget],
        _monitor: &MonitorInfo,
        _cols: Option<u32>,
        _rows: Option<u32>,
        _gap: u32,
    ) -> AppResult<ArrangeWindowsResult> {
        Ok(ArrangeWindowsResult {
            arranged: Vec::new(),
            failed: targets.iter().map(|t| t.profile_id.clone()).collect(),
            warning: self.warning_message(),
        })
    }
}
