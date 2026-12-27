use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use regex::Regex;
use serde::Deserialize;
use tokio::process::Command;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::models::{ArrangeWindowsResult, MonitorInfo};
use crate::window_tiler::fallback_monitor;
use crate::{compute_grid_rects, WindowRect, WindowTarget, WindowTiler};

const CMD_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_PANEL_RESERVE_PX: u32 = 44;

/// Detected Linux compositor / window manager environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinuxDesktop {
    Hyprland,
    Sway,
    KdeWayland,
    KdeX11,
    GnomeWayland,
    X11Generic,
    UnknownWayland,
}

impl LinuxDesktop {
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Hyprland => "Hyprland (Wayland)",
            Self::Sway => "Sway (Wayland)",
            Self::KdeWayland => "KDE Plasma (Wayland)",
            Self::KdeX11 => "KDE Plasma (X11)",
            Self::GnomeWayland => "GNOME (Wayland)",
            Self::X11Generic => "X11",
            Self::UnknownWayland => "Wayland (Unknown)",
        }
    }
}

#[derive(Debug, Clone)]
struct ToolAvailability {
    kdotool: bool,
    qdbus6: bool,
    qdbus: bool,
    dbus_send: bool,
    kscreen_doctor: bool,
    hyprctl: bool,
    swaymsg: bool,
    xrandr: bool,
    wmctrl: bool,
    xdotool: bool,
}

impl ToolAvailability {
    fn probe() -> Self {
        Self {
            kdotool: command_exists("kdotool"),
            qdbus6: command_exists("qdbus6"),
            qdbus: command_exists("qdbus"),
            dbus_send: command_exists("dbus-send"),
            kscreen_doctor: command_exists("kscreen-doctor"),
            hyprctl: command_exists("hyprctl"),
            swaymsg: command_exists("swaymsg"),
            xrandr: command_exists("xrandr"),
            wmctrl: command_exists("wmctrl"),
            xdotool: command_exists("xdotool"),
        }
    }

    fn has_kwin_dbus(&self) -> bool {
        self.qdbus6 || self.qdbus || self.dbus_send
    }
}

/// Linux `WindowTiler` supporting KDE Plasma (Wayland/X11), Hyprland, Sway, and X11,
/// with explicit unsupported diagnostics for GNOME Wayland.
#[derive(Debug, Clone)]
pub struct LinuxWindowTiler {
    desktop: LinuxDesktop,
    tools: ToolAvailability,
}

impl LinuxWindowTiler {
    /// Probe the current Linux desktop session environment and available compositor CLI tools.
    pub fn detect() -> Self {
        let current_desktop = env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        let session_type = env::var("XDG_SESSION_TYPE").unwrap_or_default();
        let wayland_display = env::var("WAYLAND_DISPLAY").unwrap_or_default();
        let hypr_sig = env::var("HYPRLAND_INSTANCE_SIGNATURE").unwrap_or_default();
        let sway_sock = env::var("SWAYSOCK").unwrap_or_default();

        let desktop = classify_desktop(
            &current_desktop,
            &session_type,
            &wayland_display,
            &hypr_sig,
            &sway_sock,
        );
        let tools = ToolAvailability::probe();
        Self { desktop, tools }
    }

    /// Return the classified Linux desktop backend.
    pub fn desktop(&self) -> LinuxDesktop {
        self.desktop
    }
}

fn classify_desktop(
    xdg_current_desktop: &str,
    xdg_session_type: &str,
    wayland_display: &str,
    hyprland_sig: &str,
    swaysock: &str,
) -> LinuxDesktop {
    let de = xdg_current_desktop.to_ascii_lowercase();
    let is_wayland =
        !wayland_display.trim().is_empty() || xdg_session_type.eq_ignore_ascii_case("wayland");

    if !hyprland_sig.trim().is_empty() || de.contains("hyprland") {
        return LinuxDesktop::Hyprland;
    }
    if !swaysock.trim().is_empty() || de.contains("sway") {
        return LinuxDesktop::Sway;
    }
    if de.contains("kde") || de.contains("plasma") {
        return if is_wayland {
            LinuxDesktop::KdeWayland
        } else {
            LinuxDesktop::KdeX11
        };
    }
    if de.contains("gnome") && is_wayland {
        return LinuxDesktop::GnomeWayland;
    }
    if is_wayland {
        LinuxDesktop::UnknownWayland
    } else {
        LinuxDesktop::X11Generic
    }
}

#[async_trait]
impl WindowTiler for LinuxWindowTiler {
    fn desktop_environment(&self) -> String {
        self.desktop.display_name().to_string()
    }

    fn is_supported(&self) -> bool {
        match self.desktop {
            LinuxDesktop::GnomeWayland | LinuxDesktop::UnknownWayland => false,
            LinuxDesktop::Hyprland => self.tools.hyprctl,
            LinuxDesktop::Sway => self.tools.swaymsg,
            LinuxDesktop::KdeWayland => self.tools.kdotool || self.tools.has_kwin_dbus(),
            LinuxDesktop::KdeX11 => {
                self.tools.kdotool
                    || self.tools.has_kwin_dbus()
                    || self.tools.wmctrl
                    || self.tools.xdotool
            }
            LinuxDesktop::X11Generic => self.tools.wmctrl || self.tools.xdotool,
        }
    }

    fn warning_message(&self) -> Option<String> {
        match self.desktop {
            LinuxDesktop::GnomeWayland => Some(
                "GNOME Wayland (Mutter) restricts external applications from positioning or resizing other windows. Use KDE Plasma, Hyprland, Sway, or an X11 session for automated grid tiling."
                    .to_string(),
            ),
            LinuxDesktop::UnknownWayland => Some(
                "Unsupported Wayland compositor detected. Automated window tiling supports KDE Plasma, Hyprland, Sway, and X11."
                    .to_string(),
            ),
            LinuxDesktop::Hyprland if !self.tools.hyprctl => {
                Some("Hyprland detected, but `hyprctl` was not found in PATH.".to_string())
            }
            LinuxDesktop::Sway if !self.tools.swaymsg => {
                Some("Sway detected, but `swaymsg` was not found in PATH.".to_string())
            }
            LinuxDesktop::KdeWayland if !self.tools.kdotool && !self.tools.has_kwin_dbus() => Some(
                "KDE Plasma Wayland detected, but neither `kdotool` nor `qdbus6`/`qdbus`/`dbus-send` is installed. Install `kdotool` to enable window tiling."
                    .to_string(),
            ),
            LinuxDesktop::KdeWayland if !self.tools.kdotool => Some(
                "KDE Plasma Wayland using KWin DBus scripting fallback (install `kdotool` for fastest window matching)."
                    .to_string(),
            ),
            LinuxDesktop::KdeX11
                if !self.tools.kdotool
                    && !self.tools.has_kwin_dbus()
                    && !self.tools.wmctrl
                    && !self.tools.xdotool =>
            {
                Some("Install `kdotool`, `wmctrl`, or `xdotool` for KDE X11 window tiling.".to_string())
            }
            LinuxDesktop::X11Generic if !self.tools.wmctrl && !self.tools.xdotool => {
                Some("X11 detected, but neither `wmctrl` nor `xdotool` is installed. Install `wmctrl` or `xdotool` to enable window tiling.".to_string())
            }
            _ => None,
        }
    }

    async fn list_monitors(&self) -> AppResult<Vec<MonitorInfo>> {
        let detected = match self.desktop {
            LinuxDesktop::KdeWayland | LinuxDesktop::KdeX11 => self.list_kde_monitors().await,
            LinuxDesktop::Hyprland => self.list_hyprland_monitors().await,
            LinuxDesktop::Sway => self.list_sway_monitors().await,
            LinuxDesktop::X11Generic => self.list_xrandr_monitors().await,
            LinuxDesktop::GnomeWayland | LinuxDesktop::UnknownWayland => {
                let xrandr = self.list_xrandr_monitors().await;
                if xrandr.is_empty() && self.tools.kscreen_doctor {
                    self.list_kde_monitors().await
                } else {
                    xrandr
                }
            }
        };

        if detected.is_empty() {
            Ok(vec![fallback_monitor()])
        } else {
            Ok(detected)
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
        if matches!(
            self.desktop,
            LinuxDesktop::GnomeWayland | LinuxDesktop::UnknownWayland
        ) || !self.is_supported()
        {
            return Ok(ArrangeWindowsResult {
                arranged: Vec::new(),
                failed: targets.iter().map(|t| t.profile_id.clone()).collect(),
                warning: self.warning_message(),
            });
        }

        let rects = compute_grid_rects(monitor, targets.len(), cols, rows, gap);
        let pairs: Vec<(&WindowTarget, WindowRect)> = targets.iter().zip(rects).collect();

        match self.desktop {
            LinuxDesktop::KdeWayland | LinuxDesktop::KdeX11 => {
                self.arrange_kde(&pairs, monitor, cols, rows, gap).await
            }
            LinuxDesktop::Hyprland => self.arrange_hyprland(&pairs).await,
            LinuxDesktop::Sway => self.arrange_sway(&pairs).await,
            LinuxDesktop::X11Generic => self.arrange_x11(&pairs).await,
            LinuxDesktop::GnomeWayland | LinuxDesktop::UnknownWayland => Ok(ArrangeWindowsResult {
                arranged: Vec::new(),
                failed: targets.iter().map(|t| t.profile_id.clone()).collect(),
                warning: self.warning_message(),
            }),
        }
    }
}

// ============================================================================
// Monitor Queries
// ============================================================================

impl LinuxWindowTiler {
    async fn list_kde_monitors(&self) -> Vec<MonitorInfo> {
        if self.tools.kscreen_doctor {
            if let Ok(json_out) = run_cmd("kscreen-doctor", &["-j"]).await {
                let parsed = parse_kscreen_json(&json_out);
                if !parsed.is_empty() {
                    return parsed;
                }
            }
            if let Ok(text_out) = run_cmd("kscreen-doctor", &["-o"]).await {
                let parsed = parse_kscreen_text(&text_out);
                if !parsed.is_empty() {
                    return parsed;
                }
            }
        }
        self.list_xrandr_monitors().await
    }

    async fn list_hyprland_monitors(&self) -> Vec<MonitorInfo> {
        if self.tools.hyprctl {
            if let Ok(out) = run_cmd("hyprctl", &["monitors", "-j"]).await {
                let parsed = parse_hyprland_monitors(&out);
                if !parsed.is_empty() {
                    return parsed;
                }
            }
        }
        Vec::new()
    }

    async fn list_sway_monitors(&self) -> Vec<MonitorInfo> {
        if self.tools.swaymsg {
            if let Ok(out) = run_cmd("swaymsg", &["-t", "get_outputs"]).await {
                let parsed = parse_sway_outputs(&out);
                if !parsed.is_empty() {
                    return parsed;
                }
            }
        }
        Vec::new()
    }

    async fn list_xrandr_monitors(&self) -> Vec<MonitorInfo> {
        if self.tools.xrandr {
            if let Ok(out) = run_cmd("xrandr", &["--query"]).await {
                let parsed = parse_xrandr_output(&out);
                if !parsed.is_empty() {
                    return parsed;
                }
            }
        }
        Vec::new()
    }
}

// ============================================================================
// Window Arrangement Backends
// ============================================================================

impl LinuxWindowTiler {
    async fn arrange_kde(
        &self,
        pairs: &[(&WindowTarget, WindowRect)],
        monitor: &MonitorInfo,
        cols: Option<u32>,
        rows: Option<u32>,
        gap: u32,
    ) -> AppResult<ArrangeWindowsResult> {
        if self.tools.kdotool {
            return self.arrange_kdotool(pairs).await;
        }
        if self.tools.has_kwin_dbus() {
            return self
                .arrange_kwin_dbus(pairs, monitor, cols, rows, gap)
                .await;
        }
        if self.desktop == LinuxDesktop::KdeX11 && (self.tools.wmctrl || self.tools.xdotool) {
            return self.arrange_x11(pairs).await;
        }

        Ok(ArrangeWindowsResult {
            arranged: Vec::new(),
            failed: pairs.iter().map(|(t, _)| t.profile_id.clone()).collect(),
            warning: self.warning_message(),
        })
    }

    async fn arrange_kdotool(
        &self,
        pairs: &[(&WindowTarget, WindowRect)],
    ) -> AppResult<ArrangeWindowsResult> {
        let mut arranged = Vec::new();
        let mut failed = Vec::new();

        for (target, rect) in pairs {
            let mut win_ids = Vec::new();
            if !target.window_class.is_empty() {
                if let Ok(out) =
                    run_cmd("kdotool", &["search", "--class", &target.window_class]).await
                {
                    win_ids = non_empty_lines(&out);
                }
            }
            if win_ids.is_empty() {
                let pid_str = target.pid.to_string();
                if let Ok(out) = run_cmd("kdotool", &["search", "--pid", &pid_str]).await {
                    win_ids = non_empty_lines(&out);
                }
            }

            if let Some(wid) = win_ids.first() {
                let x = rect.x.to_string();
                let y = rect.y.to_string();
                let w = rect.width.to_string();
                let h = rect.height.to_string();
                let moved = run_cmd("kdotool", &["windowmove", wid, &x, &y])
                    .await
                    .is_ok();
                let sized = run_cmd("kdotool", &["windowsize", wid, &w, &h])
                    .await
                    .is_ok();
                if moved && sized {
                    arranged.push(target.profile_id.clone());
                } else {
                    failed.push(target.profile_id.clone());
                }
            } else {
                failed.push(target.profile_id.clone());
            }
        }

        Ok(ArrangeWindowsResult {
            arranged,
            failed,
            warning: None,
        })
    }

    async fn arrange_kwin_dbus(
        &self,
        pairs: &[(&WindowTarget, WindowRect)],
        monitor: &MonitorInfo,
        cols: Option<u32>,
        rows: Option<u32>,
        gap: u32,
    ) -> AppResult<ArrangeWindowsResult> {
        let script_body = build_kwin_tile_script(pairs, monitor, cols, rows, gap)?;

        let plugin_name = format!("camoufox_tile_{}", Uuid::new_v4().simple());
        let script_path = env::temp_dir().join(format!("{plugin_name}.js"));
        fs::write(&script_path, script_body)?;

        let path_str = script_path.to_string_lossy().into_owned();
        let exec_res = self.run_kwin_script(&path_str, &plugin_name).await;
        let _ = fs::remove_file(&script_path);

        match exec_res {
            Ok(()) => Ok(ArrangeWindowsResult {
                arranged: pairs.iter().map(|(t, _)| t.profile_id.clone()).collect(),
                failed: Vec::new(),
                warning: Some(
                    "Arranged via KDE KWin DBus scripting fallback (install `kdotool` for per-window verification)."
                        .to_string(),
                ),
            }),
            Err(err) => {
                tracing::warn!(error = %err, "KWin DBus window tiling failed");
                Ok(ArrangeWindowsResult {
                    arranged: Vec::new(),
                    failed: pairs.iter().map(|(t, _)| t.profile_id.clone()).collect(),
                    warning: Some(format!(
                        "KDE KWin DBus tiling failed ({err}). Install `kdotool` for reliable KDE Plasma tiling."
                    )),
                })
            }
        }
    }

    async fn run_kwin_script(&self, script_path: &str, plugin_name: &str) -> AppResult<()> {
        if self.tools.qdbus6 || self.tools.qdbus {
            let bin = if self.tools.qdbus6 { "qdbus6" } else { "qdbus" };
            let id_out = run_cmd(
                bin,
                &[
                    "org.kde.KWin",
                    "/Scripting",
                    "org.kde.kwin.Scripting.loadScript",
                    script_path,
                    plugin_name,
                ],
            )
            .await?;
            let script_id = id_out.trim();
            if !script_id.is_empty() && script_id != "-1" {
                let obj_path = format!("/Scripting/Script{script_id}");
                if run_cmd(bin, &["org.kde.KWin", &obj_path, "org.kde.kwin.Script.run"])
                    .await
                    .is_err()
                {
                    let _ = run_cmd(
                        bin,
                        &["org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting.start"],
                    )
                    .await;
                }
            }
            let _ = run_cmd(
                bin,
                &[
                    "org.kde.KWin",
                    "/Scripting",
                    "org.kde.kwin.Scripting.unloadScript",
                    plugin_name,
                ],
            )
            .await;
            return Ok(());
        }

        if self.tools.dbus_send {
            let arg_path = format!("string:{script_path}");
            let arg_name = format!("string:{plugin_name}");
            let _ = run_cmd(
                "dbus-send",
                &[
                    "--session",
                    "--print-reply",
                    "--dest=org.kde.KWin",
                    "/Scripting",
                    "org.kde.kwin.Scripting.loadScript",
                    &arg_path,
                    &arg_name,
                ],
            )
            .await?;
            let _ = run_cmd(
                "dbus-send",
                &[
                    "--session",
                    "--print-reply",
                    "--dest=org.kde.KWin",
                    "/Scripting",
                    "org.kde.kwin.Scripting.start",
                ],
            )
            .await?;
            let _ = run_cmd(
                "dbus-send",
                &[
                    "--session",
                    "--print-reply",
                    "--dest=org.kde.KWin",
                    "/Scripting",
                    "org.kde.kwin.Scripting.unloadScript",
                    &arg_name,
                ],
            )
            .await;
            return Ok(());
        }

        Err(AppError::Unsupported(
            "no KWin DBus client available".to_string(),
        ))
    }

    async fn arrange_hyprland(
        &self,
        pairs: &[(&WindowTarget, WindowRect)],
    ) -> AppResult<ArrangeWindowsResult> {
        #[derive(Deserialize)]
        struct HyprClient {
            address: String,
            #[serde(default)]
            class: String,
            #[serde(default)]
            pid: i64,
        }

        let clients_raw = run_cmd("hyprctl", &["clients", "-j"]).await?;
        let clients: Vec<HyprClient> = serde_json::from_str(&clients_raw).unwrap_or_default();

        let mut arranged = Vec::new();
        let mut failed = Vec::new();

        for (target, rect) in pairs {
            let tree_pids = crate::process::process_tree_pids(target.pid);
            let matched = clients.iter().find(|c| {
                (!target.window_class.is_empty()
                    && c.class.eq_ignore_ascii_case(&target.window_class))
                    || u32::try_from(c.pid).is_ok_and(|p| tree_pids.contains(&p))
            });

            if let Some(client) = matched {
                let addr = &client.address;
                let batch = format!(
                    "dispatch setfloating address:{addr}; dispatch resizewindowpixel exact {} {},address:{addr}; dispatch movewindowpixel exact {} {},address:{addr}",
                    rect.width, rect.height, rect.x, rect.y
                );
                if run_cmd("hyprctl", &["--batch", &batch]).await.is_ok() {
                    arranged.push(target.profile_id.clone());
                } else {
                    failed.push(target.profile_id.clone());
                }
            } else {
                failed.push(target.profile_id.clone());
            }
        }

        Ok(ArrangeWindowsResult {
            arranged,
            failed,
            warning: None,
        })
    }

    async fn arrange_sway(
        &self,
        pairs: &[(&WindowTarget, WindowRect)],
    ) -> AppResult<ArrangeWindowsResult> {
        let mut arranged = Vec::new();
        let mut failed = Vec::new();

        for (target, rect) in pairs {
            let mut ok = false;
            if !target.window_class.is_empty() {
                let cmd = format!(
                    "[app_id=\"{}\"] floating enable, resize set {} px {} px, move position {} px {} px",
                    target.window_class, rect.width, rect.height, rect.x, rect.y
                );
                ok = run_cmd("swaymsg", &[&cmd]).await.is_ok();
            }
            if !ok {
                let cmd = format!(
                    "[pid={}] floating enable, resize set {} px {} px, move position {} px {} px",
                    target.pid, rect.width, rect.height, rect.x, rect.y
                );
                ok = run_cmd("swaymsg", &[&cmd]).await.is_ok();
            }

            if ok {
                arranged.push(target.profile_id.clone());
            } else {
                failed.push(target.profile_id.clone());
            }
        }

        Ok(ArrangeWindowsResult {
            arranged,
            failed,
            warning: None,
        })
    }

    async fn arrange_x11(
        &self,
        pairs: &[(&WindowTarget, WindowRect)],
    ) -> AppResult<ArrangeWindowsResult> {
        if self.tools.wmctrl {
            let mut by_class: HashMap<String, String> = HashMap::new();
            let mut by_pid: HashMap<u32, String> = HashMap::new();

            if let Ok(lx) = run_cmd("wmctrl", &["-lx"]).await {
                for line in lx.lines() {
                    let mut parts = line.split_whitespace();
                    let Some(wid) = parts.next() else { continue };
                    let _desktop = parts.next();
                    let Some(wm_class) = parts.next() else {
                        continue;
                    };
                    by_class.insert(wm_class.to_ascii_lowercase(), wid.to_string());
                }
            }
            if let Ok(lp) = run_cmd("wmctrl", &["-lp"]).await {
                for line in lp.lines() {
                    let mut parts = line.split_whitespace();
                    let Some(wid) = parts.next() else { continue };
                    let _desktop = parts.next();
                    let Some(pid_s) = parts.next() else { continue };
                    if let Ok(pid) = pid_s.parse::<u32>() {
                        by_pid.entry(pid).or_insert_with(|| wid.to_string());
                    }
                }
            }

            let mut arranged = Vec::new();
            let mut failed = Vec::new();

            for (target, rect) in pairs {
                let class_lower = target.window_class.to_ascii_lowercase();
                let tree_pids = crate::process::process_tree_pids(target.pid);
                let wid = by_class
                    .iter()
                    .find(|(cls, _)| !class_lower.is_empty() && cls.contains(&class_lower))
                    .map(|(_, id)| id.clone())
                    .or_else(|| tree_pids.iter().find_map(|p| by_pid.get(p).cloned()));

                if let Some(wid) = wid {
                    let _ = run_cmd(
                        "wmctrl",
                        &["-ir", &wid, "-b", "remove,maximized_vert,maximized_horz"],
                    )
                    .await;
                    let geom = format!("0,{},{},{},{}", rect.x, rect.y, rect.width, rect.height);
                    if run_cmd("wmctrl", &["-ir", &wid, "-e", &geom]).await.is_ok() {
                        arranged.push(target.profile_id.clone());
                    } else {
                        failed.push(target.profile_id.clone());
                    }
                } else {
                    failed.push(target.profile_id.clone());
                }
            }

            return Ok(ArrangeWindowsResult {
                arranged,
                failed,
                warning: None,
            });
        }

        if self.tools.xdotool {
            let mut arranged = Vec::new();
            let mut failed = Vec::new();

            for (target, rect) in pairs {
                let mut wids = Vec::new();
                if !target.window_class.is_empty() {
                    if let Ok(out) =
                        run_cmd("xdotool", &["search", "--class", &target.window_class]).await
                    {
                        wids = non_empty_lines(&out);
                    }
                }
                if wids.is_empty() {
                    let pid_s = target.pid.to_string();
                    if let Ok(out) = run_cmd("xdotool", &["search", "--pid", &pid_s]).await {
                        wids = non_empty_lines(&out);
                    }
                }

                if let Some(wid) = wids.last() {
                    let x = rect.x.to_string();
                    let y = rect.y.to_string();
                    let w = rect.width.to_string();
                    let h = rect.height.to_string();
                    let ok = run_cmd(
                        "xdotool",
                        &["windowmove", wid, &x, &y, "windowsize", wid, &w, &h],
                    )
                    .await
                    .is_ok();
                    if ok {
                        arranged.push(target.profile_id.clone());
                    } else {
                        failed.push(target.profile_id.clone());
                    }
                } else {
                    failed.push(target.profile_id.clone());
                }
            }

            return Ok(ArrangeWindowsResult {
                arranged,
                failed,
                warning: None,
            });
        }

        Ok(ArrangeWindowsResult {
            arranged: Vec::new(),
            failed: pairs.iter().map(|(t, _)| t.profile_id.clone()).collect(),
            warning: self.warning_message(),
        })
    }
}

// ============================================================================
// Pure Parsers for Linux Monitor Outputs
// ============================================================================

#[derive(Deserialize)]
struct KscreenRoot {
    #[serde(default)]
    outputs: Vec<KscreenOutput>,
}

#[derive(Deserialize)]
struct KscreenOutput {
    id: i64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    connected: bool,
    #[serde(default)]
    priority: i32,
    #[serde(default)]
    pos: Option<KscreenPos>,
    #[serde(default)]
    size: Option<KscreenSize>,
    #[serde(default = "default_one")]
    scale: f64,
}

#[derive(Deserialize)]
struct KscreenPos {
    x: i32,
    y: i32,
}

#[derive(Deserialize)]
struct KscreenSize {
    width: u32,
    height: u32,
}

fn default_one() -> f64 {
    1.0
}

pub fn parse_kscreen_json(raw: &str) -> Vec<MonitorInfo> {
    let Ok(root) = serde_json::from_str::<KscreenRoot>(raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in root.outputs {
        if !item.enabled || !item.connected {
            continue;
        }
        let Some(size) = item.size else { continue };
        let scale = if item.scale > 0.0 { item.scale } else { 1.0 };
        let logical_w = ((f64::from(size.width)) / scale).round().max(1.0) as u32;
        let logical_h = ((f64::from(size.height)) / scale).round().max(1.0) as u32;
        let pos = item.pos.unwrap_or(KscreenPos { x: 0, y: 0 });
        let work_h = logical_h.saturating_sub(DEFAULT_PANEL_RESERVE_PX).max(200);
        let name = if item.name.is_empty() {
            format!("Display-{}", item.id)
        } else {
            item.name
        };
        out.push(MonitorInfo {
            id: item.id.to_string(),
            name,
            x: pos.x,
            y: pos.y,
            width: logical_w,
            height: logical_h,
            work_x: pos.x,
            work_y: pos.y,
            work_width: logical_w,
            work_height: work_h,
            scale,
            is_primary: item.priority == 1,
        });
    }
    ensure_primary(&mut out);
    out
}

pub fn parse_kscreen_text(raw: &str) -> Vec<MonitorInfo> {
    let cleaned = strip_ansi(raw);
    let mut monitors = Vec::new();
    let mut cur_id = String::new();
    let mut cur_name = String::new();
    let mut enabled = false;
    let mut connected = false;
    let mut primary = false;
    let mut geom: Option<(i32, i32, u32, u32)> = None;
    let mut scale = 1.0f64;

    let flush = |monitors: &mut Vec<MonitorInfo>,
                 cur_id: &str,
                 cur_name: &str,
                 enabled: bool,
                 connected: bool,
                 primary: bool,
                 geom: Option<(i32, i32, u32, u32)>,
                 scale: f64| {
        if enabled && connected {
            if let Some((x, y, w, h)) = geom {
                let work_h = h.saturating_sub(DEFAULT_PANEL_RESERVE_PX).max(200);
                monitors.push(MonitorInfo {
                    id: cur_id.to_string(),
                    name: cur_name.to_string(),
                    x,
                    y,
                    width: w,
                    height: h,
                    work_x: x,
                    work_y: y,
                    work_width: w,
                    work_height: work_h,
                    scale,
                    is_primary: primary,
                });
            }
        }
    };

    for line in cleaned.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Output:") {
            flush(
                &mut monitors,
                &cur_id,
                &cur_name,
                enabled,
                connected,
                primary,
                geom,
                scale,
            );
            let mut parts = rest.split_whitespace();
            cur_id = parts.next().unwrap_or("0").to_string();
            cur_name = parts.next().unwrap_or("Display").to_string();
            enabled = false;
            connected = false;
            primary = false;
            geom = None;
            scale = 1.0;
        } else if trimmed == "enabled" {
            enabled = true;
        } else if trimmed == "connected" {
            connected = true;
        } else if trimmed == "priority 1" {
            primary = true;
        } else if let Some(rest) = trimmed.strip_prefix("Geometry:") {
            let mut parts = rest.split_whitespace();
            if let (Some(xy), Some(wh)) = (parts.next(), parts.next()) {
                if let (Some((xs, ys)), Some((ws, hs))) = (xy.split_once(','), wh.split_once('x')) {
                    if let (Ok(x), Ok(y), Ok(w), Ok(h)) = (
                        xs.parse::<i32>(),
                        ys.parse::<i32>(),
                        ws.parse::<u32>(),
                        hs.parse::<u32>(),
                    ) {
                        geom = Some((x, y, w, h));
                    }
                }
            }
        } else if let Some(rest) = trimmed.strip_prefix("Scale:") {
            if let Ok(parsed) = rest.trim().parse::<f64>() {
                if parsed > 0.0 {
                    scale = parsed;
                }
            }
        }
    }

    flush(
        &mut monitors,
        &cur_id,
        &cur_name,
        enabled,
        connected,
        primary,
        geom,
        scale,
    );
    ensure_primary(&mut monitors);
    monitors
}

#[derive(Deserialize)]
struct HyprMonitor {
    id: i64,
    name: String,
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    #[serde(default = "default_one")]
    scale: f64,
    #[serde(default)]
    focused: bool,
    #[serde(default)]
    reserved: [u32; 4],
}

pub fn parse_hyprland_monitors(raw: &str) -> Vec<MonitorInfo> {
    let Ok(items) = serde_json::from_str::<Vec<HyprMonitor>>(raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for m in items {
        let scale = if m.scale > 0.0 { m.scale } else { 1.0 };
        let logical_w = (f64::from(m.width) / scale).round().max(1.0) as u32;
        let logical_h = (f64::from(m.height) / scale).round().max(1.0) as u32;
        let [res_left, res_top, res_right, res_bottom] = m.reserved;
        let work_x = m.x.saturating_add(i32::try_from(res_left).unwrap_or(0));
        let work_y = m.y.saturating_add(i32::try_from(res_top).unwrap_or(0));
        let work_w = logical_w
            .saturating_sub(res_left.saturating_add(res_right))
            .max(200);
        let work_h = logical_h
            .saturating_sub(res_top.saturating_add(res_bottom))
            .max(200);

        out.push(MonitorInfo {
            id: m.id.to_string(),
            name: m.name,
            x: m.x,
            y: m.y,
            width: logical_w,
            height: logical_h,
            work_x,
            work_y,
            work_width: work_w,
            work_height: work_h,
            scale,
            is_primary: m.focused,
        });
    }
    ensure_primary(&mut out);
    out
}

#[derive(Deserialize)]
struct SwayOutput {
    name: String,
    #[serde(default)]
    active: bool,
    #[serde(default)]
    focused: bool,
    #[serde(default = "default_one")]
    scale: f64,
    rect: Option<SwayRect>,
}

#[derive(Deserialize)]
struct SwayRect {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

pub fn parse_sway_outputs(raw: &str) -> Vec<MonitorInfo> {
    let Ok(items) = serde_json::from_str::<Vec<SwayOutput>>(raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (idx, item) in items.into_iter().enumerate() {
        if !item.active {
            continue;
        }
        let Some(rect) = item.rect else { continue };
        let work_h = rect
            .height
            .saturating_sub(DEFAULT_PANEL_RESERVE_PX)
            .max(200);
        out.push(MonitorInfo {
            id: idx.to_string(),
            name: item.name,
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: rect.height,
            work_x: rect.x,
            work_y: rect.y,
            work_width: rect.width,
            work_height: work_h,
            scale: if item.scale > 0.0 { item.scale } else { 1.0 },
            is_primary: item.focused,
        });
    }
    ensure_primary(&mut out);
    out
}

pub fn parse_xrandr_output(raw: &str) -> Vec<MonitorInfo> {
    let Ok(re) = Regex::new(r"^(\S+)\s+connected\s+(primary\s+)?(\d+)x(\d+)\+(-?\d+)\+(-?\d+)")
    else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        if let Some(caps) = re.captures(line) {
            let name = caps.get(1).map(|m| m.as_str()).unwrap_or("Display");
            let is_primary = caps.get(2).is_some();
            let width = caps
                .get(3)
                .and_then(|m| m.as_str().parse::<u32>().ok())
                .unwrap_or(1920);
            let height = caps
                .get(4)
                .and_then(|m| m.as_str().parse::<u32>().ok())
                .unwrap_or(1080);
            let x = caps
                .get(5)
                .and_then(|m| m.as_str().parse::<i32>().ok())
                .unwrap_or(0);
            let y = caps
                .get(6)
                .and_then(|m| m.as_str().parse::<i32>().ok())
                .unwrap_or(0);
            let work_h = height.saturating_sub(DEFAULT_PANEL_RESERVE_PX).max(200);

            out.push(MonitorInfo {
                id: idx.to_string(),
                name: name.to_string(),
                x,
                y,
                width,
                height,
                work_x: x,
                work_y: y,
                work_width: width,
                work_height: work_h,
                scale: 1.0,
                is_primary,
            });
        }
    }
    ensure_primary(&mut out);
    out
}

fn ensure_primary(monitors: &mut [MonitorInfo]) {
    if !monitors.is_empty() && !monitors.iter().any(|m| m.is_primary) {
        monitors[0].is_primary = true;
    }
}

fn strip_ansi(input: &str) -> String {
    match Regex::new(r"\x1B\[[0-9;]*[A-Za-z]") {
        Ok(re) => re.replace_all(input, "").into_owned(),
        Err(_) => input.to_string(),
    }
}

fn non_empty_lines(input: &str) -> Vec<String> {
    input
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn command_exists(program: &str) -> bool {
    let Some(path_var) = env::var_os("PATH") else {
        return false;
    };
    for dir in env::split_paths(&path_var) {
        let candidate: PathBuf = dir.join(program);
        if candidate.is_file() {
            return true;
        }
    }
    false
}

async fn run_cmd(program: &str, args: &[&str]) -> AppResult<String> {
    let fut = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output();

    let output = tokio::time::timeout(CMD_TIMEOUT, fut)
        .await
        .map_err(|_| AppError::Internal(format!("command `{program}` timed out")))??;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(AppError::Internal(format!(
            "command `{program}` failed ({}): {}",
            output.status,
            stderr.trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn resolve_grid_dims(count: usize, cols: Option<u32>, rows: Option<u32>) -> (u32, u32) {
    let count_u32 = u32::try_from(count.max(1)).unwrap_or(u32::MAX);
    match (cols.filter(|&c| c > 0), rows.filter(|&r| r > 0)) {
        (Some(c), Some(r)) => (c, r),
        (Some(c), None) => (c, count_u32.div_ceil(c).max(1)),
        (None, Some(r)) => (count_u32.div_ceil(r).max(1), r),
        (None, None) => {
            let c = (count.max(1) as f64).sqrt().ceil().max(1.0) as u32;
            let r = count_u32.div_ceil(c).max(1);
            (c, r)
        }
    }
}

/// Build the KWin 5/6 JavaScript snippet used by DBus scripting fallback.
/// Uses KWin's live `workspace.clientArea(KWin.MaximizeArea, ...)` so top panels and bottom docks
/// are respected accurately without overlapping grid rows or clipping under panels.
fn build_kwin_tile_script(
    pairs: &[(&WindowTarget, WindowRect)],
    monitor: &MonitorInfo,
    cols: Option<u32>,
    rows: Option<u32>,
    gap: u32,
) -> AppResult<String> {
    let (grid_cols, grid_rows) = resolve_grid_dims(pairs.len(), cols, rows);
    let script_specs: Vec<serde_json::Value> = pairs
        .iter()
        .enumerate()
        .map(|(slot, (t, r))| {
            let pids = crate::process::process_tree_pids(t.pid);
            serde_json::json!({
                "slot": slot,
                "class": t.window_class.to_ascii_lowercase(),
                "pids": pids,
                "x": r.x,
                "y": r.y,
                "width": r.width,
                "height": r.height,
            })
        })
        .collect();

    let specs_json = serde_json::to_string(&script_specs)?;
    let monitor_json = serde_json::to_string(&serde_json::json!({
        "x": monitor.x,
        "y": monitor.y,
        "width": monitor.width,
        "height": monitor.height,
    }))?;
    let grid_json = serde_json::to_string(&serde_json::json!({
        "cols": grid_cols,
        "rows": grid_rows,
        "gap": gap,
    }))?;

    Ok(format!(
        r#"(function() {{
  var targets = {specs_json};
  var mon = {monitor_json};
  var grid = {grid_json};
  var wins = (typeof workspace.windowList === "function")
    ? workspace.windowList()
    : (typeof workspace.clientList === "function" ? workspace.clientList() : []);
  var areaKind = (typeof KWin !== "undefined" && KWin.MaximizeArea !== undefined)
    ? KWin.MaximizeArea
    : 2;

  function findTargetScreen() {{
    var screens = workspace.screens;
    if (!screens || !screens.length) return null;
    var cx = mon.x + mon.width / 2;
    var cy = mon.y + mon.height / 2;
    for (var s = 0; s < screens.length; s++) {{
      var sc = screens[s];
      var g = sc && sc.geometry;
      if (g && cx >= g.x && cx < g.x + g.width && cy >= g.y && cy < g.y + g.height) {{
        return sc;
      }}
    }}
    return null;
  }}

  function resolveWorkArea(w) {{
    if (typeof workspace.clientArea !== "function") return null;
    var area = null;
    try {{
      var sc = findTargetScreen();
      if (sc && workspace.currentDesktop !== undefined) {{
        area = workspace.clientArea(areaKind, sc, workspace.currentDesktop);
      }}
    }} catch (e) {{}}
    if (!area || area.width < 200 || area.height < 200) {{
      try {{
        area = workspace.clientArea(areaKind, w);
      }} catch (e) {{}}
    }}
    if (!area || area.width < 200 || area.height < 200) return null;
    // Only project onto KWin's area when it belongs to the requested monitor.
    if (area.x + area.width <= mon.x || area.x >= mon.x + mon.width ||
        area.y + area.height <= mon.y || area.y >= mon.y + mon.height) {{
      return null;
    }}
    return area;
  }}

  function computeTargetRect(t, area) {{
    if (!area) {{
      return {{ x: t.x, y: t.y, width: t.width, height: t.height }};
    }}
    var cols = Math.max(1, grid.cols);
    var rows = Math.max(1, grid.rows);
    var gap = Math.max(0, grid.gap);
    var totalGapX = gap * (cols + 1);
    var totalGapY = gap * (rows + 1);
    var cellW = Math.max(100, Math.floor((area.width - totalGapX) / cols));
    var cellH = Math.max(100, Math.floor((area.height - totalGapY) / rows));
    var slot = t.slot % Math.max(1, cols * rows);
    var col = slot % cols;
    var row = Math.floor(slot / cols);
    var gx = Math.round(area.x + gap + col * (cellW + gap));
    var gy = Math.round(area.y + gap + row * (cellH + gap));
    var maxW = Math.max(100, Math.floor(area.x + area.width - gx));
    var maxH = Math.max(100, Math.floor(area.y + area.height - gy));
    return {{
      x: gx,
      y: gy,
      width: Math.min(cellW, maxW),
      height: Math.min(cellH, maxH)
    }};
  }}

  var used = [];
  for (var i = 0; i < targets.length; i++) {{
    var t = targets[i];
    for (var j = 0; j < wins.length; j++) {{
      var w = wins[j];
      if (!w || w.skipTaskbar || w.desktopWindow || w.dock) continue;
      if (used.indexOf(w) !== -1) continue;
      var cls = String(w.resourceClass || "").toLowerCase();
      var name = String(w.resourceName || "").toLowerCase();
      var classMatch = t.class.length > 0 && (cls.indexOf(t.class) !== -1 || name.indexOf(t.class) !== -1);
      var pidMatch = t.pids.indexOf(w.pid) !== -1;
      if (classMatch || pidMatch) {{
        used.push(w);
        w.minimized = false;
        if (typeof w.setMaximize === "function") w.setMaximize(false, false);
        var area = resolveWorkArea(w);
        w.frameGeometry = computeTargetRect(t, area);
        break;
      }}
    }}
  }}
}})();
"#
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_classification_covers_all_linux_environments() {
        assert_eq!(
            classify_desktop("KDE", "wayland", "wayland-1", "", ""),
            LinuxDesktop::KdeWayland
        );
        assert_eq!(
            classify_desktop("KDE", "x11", "", "", ""),
            LinuxDesktop::KdeX11
        );
        assert_eq!(
            classify_desktop("GNOME", "wayland", "wayland-0", "", ""),
            LinuxDesktop::GnomeWayland
        );
        assert_eq!(
            classify_desktop("Hyprland", "wayland", "wayland-1", "sig", ""),
            LinuxDesktop::Hyprland
        );
        assert_eq!(
            classify_desktop("sway", "wayland", "wayland-1", "", "/run/sway.sock"),
            LinuxDesktop::Sway
        );
        assert_eq!(
            classify_desktop("XFCE", "x11", "", "", ""),
            LinuxDesktop::X11Generic
        );
    }

    #[test]
    fn gnome_wayland_reports_unsupported_with_explicit_warning() {
        let tiler = LinuxWindowTiler {
            desktop: LinuxDesktop::GnomeWayland,
            tools: ToolAvailability {
                kdotool: false,
                qdbus6: false,
                qdbus: false,
                dbus_send: false,
                kscreen_doctor: false,
                hyprctl: false,
                swaymsg: false,
                xrandr: false,
                wmctrl: false,
                xdotool: false,
            },
        };
        assert!(!tiler.is_supported());
        let warn = tiler.warning_message().expect("warning");
        assert!(warn.contains("GNOME Wayland"));
    }

    #[test]
    fn parses_real_kscreen_doctor_text_and_json() {
        let sample_text = "\x1b[01;32mOutput: 1 eDP-1 uuid-1\x1b[0m\n\tenabled\n\tconnected\n\tpriority 1\n\tGeometry: 0,0 1536x864\n\tScale: 1.25\n";
        let mons = parse_kscreen_text(sample_text);
        assert_eq!(mons.len(), 1);
        assert_eq!(mons[0].name, "eDP-1");
        assert_eq!(mons[0].width, 1536);
        assert_eq!(mons[0].height, 864);
        assert!((mons[0].scale - 1.25).abs() < 0.001);
        assert!(mons[0].is_primary);

        let sample_json = r#"{"outputs":[{"id":1,"name":"eDP-1","enabled":true,"connected":true,"priority":1,"pos":{"x":0,"y":0},"size":{"width":1920,"height":1080},"scale":1.25}]}"#;
        let json_mons = parse_kscreen_json(sample_json);
        assert_eq!(json_mons.len(), 1);
        assert_eq!(json_mons[0].width, 1536);
        assert_eq!(json_mons[0].height, 864);
    }

    #[test]
    fn parses_hyprland_sway_and_xrandr_outputs() {
        let hypr = r#"[{"id":0,"name":"DP-1","width":2560,"height":1440,"x":0,"y":0,"scale":1.0,"focused":true,"reserved":[0,32,0,0]}]"#;
        let hm = parse_hyprland_monitors(hypr);
        assert_eq!(hm.len(), 1);
        assert_eq!(hm[0].work_y, 32);
        assert_eq!(hm[0].work_height, 1408);

        let sway = r#"[{"name":"HDMI-A-1","active":true,"focused":true,"scale":1.0,"rect":{"x":0,"y":0,"width":1920,"height":1080}}]"#;
        let sm = parse_sway_outputs(sway);
        assert_eq!(sm.len(), 1);
        assert_eq!(sm[0].name, "HDMI-A-1");

        let xrandr = "Screen 0: minimum 320 x 200\nDP-1 connected primary 2560x1440+0+0 (normal)\nHDMI-1 connected 1920x1080+2560+0 (normal)\n";
        let xm = parse_xrandr_output(xrandr);
        assert_eq!(xm.len(), 2);
        assert!(xm[0].is_primary);
        assert_eq!(xm[1].x, 2560);
    }

    #[test]
    fn kwin_tile_script_projects_grid_into_maximize_area() {
        let monitor = MonitorInfo {
            id: "1".to_string(),
            name: "eDP-1".to_string(),
            x: 0,
            y: 0,
            width: 1536,
            height: 864,
            work_x: 0,
            work_y: 0,
            work_width: 1536,
            work_height: 820,
            scale: 1.25,
            is_primary: true,
        };
        let t1 = WindowTarget {
            profile_id: "p1".to_string(),
            pid: 1001,
            window_class: "camou-prof-p1".to_string(),
        };
        let t2 = WindowTarget {
            profile_id: "p2".to_string(),
            pid: 1002,
            window_class: "camou-prof-p2".to_string(),
        };
        let rects = compute_grid_rects(&monitor, 2, Some(2), Some(2), 10);
        let pairs = vec![(&t1, rects[0]), (&t2, rects[1])];
        let js =
            build_kwin_tile_script(&pairs, &monitor, Some(2), Some(2), 10).expect("build kwin js");

        assert!(js.contains("KWin.MaximizeArea"));
        assert!(js.contains("workspace.clientArea"));
        assert!(js.contains("camou-prof-p1"));
        assert!(js.contains("camou-prof-p2"));
        assert!(js.contains("\"cols\":2"));
        assert!(js.contains("\"rows\":2"));
        assert!(js.contains("\"gap\":10"));
    }
}
