use std::collections::{HashMap, HashSet};

use async_trait::async_trait;
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, RECT, TRUE};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindow, GetWindowThreadProcessId, IsWindowVisible, SetWindowPos, ShowWindow,
    GW_OWNER, SWP_NOACTIVATE, SWP_NOZORDER, SW_RESTORE,
};

use crate::error::{AppError, AppResult};
use crate::models::{ArrangeWindowsResult, MonitorInfo};
use crate::window_tiler::fallback_monitor;
use crate::{compute_grid_rects, WindowRect, WindowTarget, WindowTiler};

const MONITORINFOF_PRIMARY_FLAG: u32 = 1;

/// Win32 API `WindowTiler` implementation for Windows 10/11.
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsWindowTiler;

impl WindowsWindowTiler {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl WindowTiler for WindowsWindowTiler {
    fn desktop_environment(&self) -> String {
        "Windows (Win32)".to_string()
    }

    fn is_supported(&self) -> bool {
        true
    }

    fn warning_message(&self) -> Option<String> {
        None
    }

    async fn list_monitors(&self) -> AppResult<Vec<MonitorInfo>> {
        let monitors = tokio::task::spawn_blocking(enumerate_win32_monitors)
            .await
            .map_err(|err| AppError::Internal(format!("monitor enum join error: {err}")))?;

        if monitors.is_empty() {
            Ok(vec![fallback_monitor()])
        } else {
            Ok(monitors)
        }
    }

    async fn arrange(
        &self,
        targets: &[WindowTarget],
        monitor: &MonitorInfo,
        cols: Option<u32>,
        rows: Option<u32>,
        gap: u32,
    ) -> AppResult<ArrangeWindowsResult> {
        let rects = compute_grid_rects(monitor, targets.len(), cols, rows, gap);
        let pairs: Vec<(WindowTarget, WindowRect)> = targets.iter().cloned().zip(rects).collect();

        tokio::task::spawn_blocking(move || arrange_win32_windows(&pairs))
            .await
            .map_err(|err| AppError::Internal(format!("window arrange join error: {err}")))
    }
}

fn enumerate_win32_monitors() -> Vec<MonitorInfo> {
    let mut monitors: Vec<MonitorInfo> = Vec::new();

    // SAFETY: `monitors` outlives the synchronous `EnumDisplayMonitors` callback and its raw
    // mutable pointer is passed exclusively via `LPARAM` on the current thread.
    unsafe {
        EnumDisplayMonitors(
            core::ptr::null_mut(),
            core::ptr::null(),
            Some(enum_monitor_proc),
            (&mut monitors as *mut Vec<MonitorInfo>) as LPARAM,
        );
    }

    if !monitors.is_empty() && !monitors.iter().any(|m| m.is_primary) {
        monitors[0].is_primary = true;
    }

    monitors
}

#[deny(unsafe_op_in_unsafe_fn)]
unsafe extern "system" fn enum_monitor_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _lprc_monitor: *mut RECT,
    dw_data: LPARAM,
) -> BOOL {
    if dw_data == 0 {
        return TRUE;
    }

    // SAFETY: `dw_data` is the valid `&mut Vec<MonitorInfo>` pointer passed to `EnumDisplayMonitors`.
    let monitors = unsafe { &mut *(dw_data as *mut Vec<MonitorInfo>) };

    let mut info: MONITORINFOEXW = unsafe { core::mem::zeroed() };
    info.monitorInfo.cbSize = u32::try_from(core::mem::size_of::<MONITORINFOEXW>()).unwrap_or(0);

    // SAFETY: `info` is a properly sized `MONITORINFOEXW` whose prefix is `MONITORINFO`.
    let ok = unsafe {
        GetMonitorInfoW(
            hmonitor,
            (&mut info as *mut MONITORINFOEXW).cast::<MONITORINFO>(),
        )
    };
    if ok != 0 {
        let rc = info.monitorInfo.rcMonitor;
        let work = info.monitorInfo.rcWork;
        let width = u32::try_from(rc.right.saturating_sub(rc.left)).unwrap_or(0);
        let height = u32::try_from(rc.bottom.saturating_sub(rc.top)).unwrap_or(0);
        let work_width = u32::try_from(work.right.saturating_sub(work.left)).unwrap_or(width);
        let work_height = u32::try_from(work.bottom.saturating_sub(work.top)).unwrap_or(height);

        let name_len = info
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.szDevice.len());
        let name = String::from_utf16_lossy(&info.szDevice[..name_len]);
        let idx = monitors.len();

        monitors.push(MonitorInfo {
            id: idx.to_string(),
            name: if name.is_empty() {
                format!("DISPLAY{}", idx + 1)
            } else {
                name
            },
            x: rc.left,
            y: rc.top,
            width,
            height,
            work_x: work.left,
            work_y: work.top,
            work_width,
            work_height,
            scale: 1.0,
            is_primary: (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY_FLAG) != 0,
        });
    }

    TRUE
}

struct EnumWindowsCollector {
    pid_to_hwnds: HashMap<u32, Vec<usize>>,
}

#[deny(unsafe_op_in_unsafe_fn)]
unsafe extern "system" fn enum_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if lparam == 0 || hwnd.is_null() {
        return TRUE;
    }

    // SAFETY: `IsWindowVisible` and `GetWindow` accept any valid `HWND` provided by `EnumWindows`.
    let visible = unsafe { IsWindowVisible(hwnd) };
    if visible == 0 {
        return TRUE;
    }
    let owner = unsafe { GetWindow(hwnd, GW_OWNER) };
    if !owner.is_null() {
        return TRUE;
    }

    let mut pid: u32 = 0;
    // SAFETY: `pid` is a valid mutable stack pointer for `GetWindowThreadProcessId`.
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }

    if pid > 0 {
        // SAFETY: `lparam` is the valid `&mut EnumWindowsCollector` pointer from `arrange_win32_windows`.
        let collector = unsafe { &mut *(lparam as *mut EnumWindowsCollector) };
        collector
            .pid_to_hwnds
            .entry(pid)
            .or_default()
            .push(hwnd as usize);
    }

    TRUE
}

fn arrange_win32_windows(pairs: &[(WindowTarget, WindowRect)]) -> ArrangeWindowsResult {
    let mut collector = EnumWindowsCollector {
        pid_to_hwnds: HashMap::new(),
    };

    // SAFETY: `collector` outlives the synchronous `EnumWindows` enumeration on this thread.
    unsafe {
        EnumWindows(
            Some(enum_window_proc),
            (&mut collector as *mut EnumWindowsCollector) as LPARAM,
        );
    }

    let mut arranged = Vec::new();
    let mut failed = Vec::new();

    for (target, rect) in pairs {
        let tree_pids: HashSet<u32> = crate::process::process_tree_pids(target.pid)
            .into_iter()
            .collect();

        let mut matched_hwnds: Vec<usize> = Vec::new();
        for pid in &tree_pids {
            if let Some(hwnds) = collector.pid_to_hwnds.get(pid) {
                matched_hwnds.extend(hwnds.iter().copied());
            }
        }

        if let Some(&raw_hwnd) = matched_hwnds.first() {
            let hwnd = raw_hwnd as HWND;
            let width = i32::try_from(rect.width).unwrap_or(800);
            let height = i32::try_from(rect.height).unwrap_or(600);

            // SAFETY: `hwnd` was freshly discovered by `EnumWindows` for this browser process.
            // `ShowWindow(SW_RESTORE)` un-maximizes/un-minimizes before `SetWindowPos`.
            let positioned = unsafe {
                ShowWindow(hwnd, SW_RESTORE);
                SetWindowPos(
                    hwnd,
                    core::ptr::null_mut(),
                    rect.x,
                    rect.y,
                    width,
                    height,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };

            if positioned != 0 {
                arranged.push(target.profile_id.clone());
            } else {
                failed.push(target.profile_id.clone());
            }
        } else {
            failed.push(target.profile_id.clone());
        }
    }

    ArrangeWindowsResult {
        arranged,
        failed,
        warning: None,
    }
}
