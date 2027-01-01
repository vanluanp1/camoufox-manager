pub mod api;
pub mod backup;
pub mod config;
pub mod core_manager;
pub mod db;
pub mod engine;
pub mod error;
pub mod fingerprint;
pub mod gui;
pub mod mcp;
pub mod models;
pub mod process;
pub mod proxy_checker;
pub mod proxy_relay;
pub mod synchronizer;
pub mod window_tiler;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::AppResult;
use crate::models::{ArrangeWindowsResult, EngineType, MonitorInfo, Profile};

// ============================================================================
// Core Architectural Traits (Modular Boundaries for Dual-Engine / Tiling / Sync)
// ============================================================================

/// Inputs passed to a `BrowserEngine` to construct the launch command & environment.
#[derive(Debug, Clone)]
pub struct LaunchContext {
    pub profile: Profile,
    /// Absolute directory containing the chosen core binary (resolved by `core_manager`).
    pub core_dir: PathBuf,
    /// Absolute path to the profile's user data directory (`data/profiles/<id>`).
    pub user_data_dir: PathBuf,
    /// Local proxy relay port on `127.0.0.1:<port>` if a proxy is attached to this profile.
    pub relay_port: Option<u16>,
    /// Opt-in debug port on `127.0.0.1:<port>` (MUST remain `None` for normal clean launches).
    pub debug_port: Option<u16>,
    /// Deterministic window class / `app_id` tag (`camou-prof-<id>`) for Linux tiling.
    pub window_class: String,
    pub start_url: Option<String>,
    pub extra_args: Vec<String>,
}

/// Pure, OS-portable process spawn specification returned by `BrowserEngine::build_launch_spec`.
#[derive(Debug, Clone)]
pub struct LaunchSpec {
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    pub working_dir: Option<PathBuf>,
}

/// Engine abstraction separating Camoucat (Firefox) and `fingerprint-chromium` (Chromium).
pub trait BrowserEngine: Send + Sync {
    fn engine_type(&self) -> EngineType;

    /// Resolve the platform-specific executable path inside `core_dir`.
    fn binary_path(&self, core_dir: &Path) -> PathBuf;

    /// Construct the direct process spawn command and environment variables
    /// (MUST spawn directly without `cmd.exe` or shell interpolation).
    fn build_launch_spec(&self, ctx: &LaunchContext) -> AppResult<LaunchSpec>;

    /// Directory names inside a profile's `user_data_dir` that can be safely omitted during backup.
    fn cache_exclude_dirs(&self) -> &'static [&'static str];
}

/// Target window descriptor passed into `WindowTiler::arrange`.
#[derive(Debug, Clone)]
pub struct WindowTarget {
    pub profile_id: String,
    pub pid: u32,
    pub window_class: String,
}

/// Computed rectangle in screen coordinates for a single tiled window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Compute a deterministic grid layout across `monitor`'s work area for `count` windows.
pub fn compute_grid_rects(
    monitor: &MonitorInfo,
    count: usize,
    cols: Option<u32>,
    rows: Option<u32>,
    gap: u32,
) -> Vec<WindowRect> {
    if count == 0 || monitor.work_width == 0 || monitor.work_height == 0 {
        return Vec::new();
    }

    let count_u32 = u32::try_from(count).unwrap_or(u32::MAX);
    let (grid_cols, grid_rows) = match (cols.filter(|&c| c > 0), rows.filter(|&r| r > 0)) {
        (Some(c), Some(r)) => (c, r),
        (Some(c), None) => (c, count_u32.div_ceil(c).max(1)),
        (None, Some(r)) => (count_u32.div_ceil(r).max(1), r),
        (None, None) => {
            let c = (count as f64).sqrt().ceil() as u32;
            let c = c.max(1);
            let r = count_u32.div_ceil(c).max(1);
            (c, r)
        }
    };

    let total_gap_x = gap.saturating_mul(grid_cols.saturating_add(1));
    let total_gap_y = gap.saturating_mul(grid_rows.saturating_add(1));
    let cell_w = monitor
        .work_width
        .saturating_sub(total_gap_x)
        .checked_div(grid_cols)
        .unwrap_or(1)
        .max(100);
    let cell_h = monitor
        .work_height
        .saturating_sub(total_gap_y)
        .checked_div(grid_rows)
        .unwrap_or(1)
        .max(100);

    let mut rects = Vec::with_capacity(count);
    for idx in 0..count {
        let slot = u32::try_from(idx).unwrap_or(0) % (grid_cols.saturating_mul(grid_rows).max(1));
        let col = slot % grid_cols;
        let row = slot / grid_cols;
        let offset_x = gap.saturating_add(col.saturating_mul(cell_w.saturating_add(gap)));
        let offset_y = gap.saturating_add(row.saturating_mul(cell_h.saturating_add(gap)));
        rects.push(WindowRect {
            x: monitor
                .work_x
                .saturating_add(i32::try_from(offset_x).unwrap_or(0)),
            y: monitor
                .work_y
                .saturating_add(i32::try_from(offset_y).unwrap_or(0)),
            width: cell_w,
            height: cell_h,
        });
    }
    rects
}

/// Cross-platform window tiling abstraction (Win32 API on Windows; Hyprland/KDE/Sway/X11 on Linux).
#[async_trait]
pub trait WindowTiler: Send + Sync {
    fn desktop_environment(&self) -> String;
    fn is_supported(&self) -> bool;
    fn warning_message(&self) -> Option<String>;
    async fn list_monitors(&self) -> AppResult<Vec<MonitorInfo>>;
    async fn arrange(
        &self,
        targets: &[WindowTarget],
        monitor: &MonitorInfo,
        cols: Option<u32>,
        rows: Option<u32>,
        gap: u32,
    ) -> AppResult<ArrangeWindowsResult>;
}

/// Mouse button enum for Action Synchronizer events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

/// Normalized user input event captured from the Master profile and dispatched to Slaves.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SyncEvent {
    MouseMove {
        x: f64,
        y: f64,
    },
    MouseDown {
        x: f64,
        y: f64,
        button: MouseButton,
    },
    MouseUp {
        x: f64,
        y: f64,
        button: MouseButton,
    },
    Wheel {
        x: f64,
        y: f64,
        delta_x: f64,
        delta_y: f64,
    },
    KeyDown {
        key: String,
        code: String,
        text: Option<String>,
        modifiers: u32,
    },
    KeyUp {
        key: String,
        code: String,
        modifiers: u32,
    },
    Navigate {
        url: String,
    },
}

/// Engine-specific protocol transport for Action Synchronizer:
/// - Chromium: CDP (`Input.dispatch*`, `Page.navigate` — MUST NEVER call `Runtime.enable` on Slaves!)
/// - Camoucat: W3C WebDriver BiDi (`input.performActions`, `browsingContext.navigate`).
#[async_trait]
pub trait SyncTransport: Send + Sync {
    fn engine_type(&self) -> EngineType;
    async fn connect(&mut self, ws_url: &str) -> AppResult<()>;
    async fn dispatch_event(&mut self, event: &SyncEvent) -> AppResult<()>;
    async fn navigate(&mut self, url: &str) -> AppResult<()>;
    async fn close(&mut self) -> AppResult<()>;
}

// ============================================================================
// Shared Service Orchestration (reused by both REST API and MCP Server)
// ============================================================================

pub mod service {
    use std::collections::{HashMap, HashSet};
    use std::fs;
    use std::net::Ipv6Addr;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use serde_json::{json, Value};
    use url::Url;
    use uuid::Uuid;

    use crate::config::{AppState, ProcessHandle, ProxyRelayHandle, RunningProfileEntry};
    use crate::core_manager;
    use crate::db::ProfileFilter;
    use crate::engine;
    use crate::error::{AppError, AppResult};
    use crate::fingerprint;
    use crate::models::{
        now_rfc3339, AddProxyReq, BulkProfileAction, BulkProfileReq, CheckProxyReq, CorePolicy,
        CreateProfileReq, DiagnosticsResponse, EngineType, GeoLocation, LaunchProfileReq,
        LaunchResult, OsTarget, Profile, ProfileView, Proxy, ProxyProtocol, ProxyPublic,
        ProxyStatus, UpdateProfileReq,
    };
    use crate::process;
    use crate::proxy_checker;
    use crate::proxy_relay::LocalProxyRelay;
    use crate::synchronizer;
    use crate::window_tiler;
    use crate::LaunchContext;

    /// Build a `ProfileView` combining persisted DB data with live runtime & proxy state.
    pub fn build_profile_view(
        profile: Profile,
        proxies: &HashMap<String, Proxy>,
        active_cores: &HashMap<EngineType, String>,
        running: &HashMap<String, RunningProfileEntry>,
    ) -> ProfileView {
        let running_entry = running
            .get(&profile.id)
            .filter(|entry| entry.handle.is_alive());

        let effective_core_version = match profile.core_policy {
            CorePolicy::Pin => profile
                .pinned_core_version
                .clone()
                .or_else(|| active_cores.get(&profile.engine).cloned()),
            CorePolicy::Auto => active_cores.get(&profile.engine).cloned(),
        };

        let proxy_summary = profile
            .proxy_id
            .as_deref()
            .and_then(|pid| proxies.get(pid))
            .map(Proxy::to_summary);

        ProfileView {
            running: running_entry.is_some(),
            pid: running_entry.map(|e| e.handle.pid()),
            debug_enabled: running_entry.and_then(|e| e.debug_port).is_some(),
            debug_port: running_entry.and_then(|e| e.debug_port),
            relay_port: running_entry.and_then(|e| e.relay_port),
            effective_core_version,
            proxy_summary,
            profile,
        }
    }

    fn load_active_cores_map(state: &AppState) -> AppResult<HashMap<EngineType, String>> {
        let mut map = HashMap::new();
        for eng in [EngineType::Camoucat, EngineType::Chromium] {
            if let Some(core) = state.db.get_active_core(eng)? {
                map.insert(eng, core.version);
            }
        }
        Ok(map)
    }

    const LAUNCH_GEOIP_CHECK_TIMEOUT: Duration = Duration::from_secs(6);

    fn proxy_has_geo_data(proxy: &Proxy) -> bool {
        proxy
            .timezone
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
            || proxy
                .country
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            || proxy
                .exit_ip
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            || (proxy.latitude.is_some() && proxy.longitude.is_some())
    }

    fn apply_proxy_geo_if_available(fp: &mut crate::models::FingerprintConfig, proxy: &Proxy) {
        let geo = match (proxy.latitude, proxy.longitude) {
            (Some(lat), Some(lon)) => Some(GeoLocation {
                latitude: lat,
                longitude: lon,
                accuracy: 25.0,
            }),
            _ => None,
        };
        fingerprint::apply_proxy_geo_to_fingerprint(
            fp,
            geo.as_ref(),
            proxy.country.as_deref(),
            proxy.timezone.as_deref(),
            proxy.exit_ip.as_deref(),
        );
    }

    /// Ensure an attached proxy's GeoIP / timezone / exit IP is freshly checked (when unchecked,
    /// missing timezone/exit IP, or `force_recheck` is enabled for rotating proxies) and synced
    /// into `profile.fingerprint` right before launching the browser.
    ///
    /// Live proxy checks are bounded by `check_timeout` and never block or abort profile launch
    /// if the proxy check fails or times out.
    pub(crate) async fn sync_proxy_geo_before_launch(
        state: &AppState,
        profile: &mut Profile,
        proxy: &mut Proxy,
        force_recheck: bool,
        check_timeout: Duration,
    ) -> bool {
        let needs_initial_check = proxy.status == ProxyStatus::Unchecked
            || proxy
                .timezone
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
            || proxy.exit_ip.as_deref().is_none_or(|s| s.trim().is_empty());

        if needs_initial_check || force_recheck {
            match tokio::time::timeout(
                check_timeout,
                proxy_checker::check_proxy(proxy, state.paths.geoip_path.as_deref()),
            )
            .await
            {
                Ok(update) => {
                    if update.status == ProxyStatus::Live {
                        if let Err(err) = state.db.update_proxy_check_result(&proxy.id, &update) {
                            tracing::warn!(
                                profile_id = %profile.id,
                                proxy_id = %proxy.id,
                                error = %err,
                                "failed to persist pre-launch proxy GeoIP check result"
                            );
                        } else if let Ok(Some(reloaded)) = state.db.get_proxy(&proxy.id) {
                            *proxy = reloaded;
                        }
                    } else {
                        tracing::warn!(
                            profile_id = %profile.id,
                            proxy_id = %proxy.id,
                            status = %update.status,
                            "pre-launch proxy GeoIP check did not succeed; continuing with cached proxy metadata"
                        );
                    }
                }
                Err(_) => {
                    tracing::warn!(
                        profile_id = %profile.id,
                        proxy_id = %proxy.id,
                        timeout_ms = check_timeout.as_millis() as u64,
                        "pre-launch proxy GeoIP check timed out; continuing with cached proxy metadata"
                    );
                }
            }
        }

        if !proxy_has_geo_data(proxy) {
            return false;
        }

        let before = serde_json::to_string(&profile.fingerprint).ok();
        apply_proxy_geo_if_available(&mut profile.fingerprint, proxy);
        let after = serde_json::to_string(&profile.fingerprint).ok();

        if before != after {
            profile.updated_at = now_rfc3339();
            if let Err(err) = state.db.update_profile(profile) {
                tracing::warn!(
                    profile_id = %profile.id,
                    proxy_id = %proxy.id,
                    error = %err,
                    "failed to persist pre-launch proxy GeoIP sync for profile"
                );
            } else {
                tracing::debug!(
                    profile_id = %profile.id,
                    proxy_id = %proxy.id,
                    timezone = %profile.fingerprint.timezone,
                    locale = %profile.fingerprint.locale,
                    "synced profile fingerprint with proxy GeoIP before launch"
                );
            }
            return true;
        }

        false
    }

    pub async fn list_profile_views(
        state: &AppState,
        filter: Option<&ProfileFilter>,
    ) -> AppResult<Vec<ProfileView>> {
        let profiles = state.db.list_profiles(filter)?;
        let proxies_map: HashMap<String, Proxy> = state
            .db
            .list_proxies()?
            .into_iter()
            .map(|p| (p.id.clone(), p))
            .collect();
        let active_cores = load_active_cores_map(state)?;
        let running = state.running_profiles.read().await;

        Ok(profiles
            .into_iter()
            .map(|p| build_profile_view(p, &proxies_map, &active_cores, &running))
            .collect())
    }

    pub async fn get_profile_view(state: &AppState, profile_id: &str) -> AppResult<ProfileView> {
        let profile = state.db.get_profile_required(profile_id)?;
        let mut proxies_map = HashMap::new();
        if let Some(pid) = &profile.proxy_id {
            if let Some(proxy) = state.db.get_proxy(pid)? {
                proxies_map.insert(proxy.id.clone(), proxy);
            }
        }
        let active_cores = load_active_cores_map(state)?;
        let running = state.running_profiles.read().await;
        Ok(build_profile_view(
            profile,
            &proxies_map,
            &active_cores,
            &running,
        ))
    }

    pub async fn create_profile(state: &AppState, req: CreateProfileReq) -> AppResult<ProfileView> {
        let name = req.name.trim().to_string();
        if name.is_empty() {
            return Err(AppError::BadRequest(
                "profile name must not be empty".to_string(),
            ));
        }

        let core_policy = req.core_policy.unwrap_or(CorePolicy::Auto);
        let pinned_core_version = req
            .pinned_core_version
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        if core_policy == CorePolicy::Pin && pinned_core_version.is_none() {
            return Err(AppError::BadRequest(
                "pinned_core_version is required when core_policy is 'pin'".to_string(),
            ));
        }

        let proxy_id = req
            .proxy_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let attached_proxy = match &proxy_id {
            Some(pid) => Some(
                state
                    .db
                    .get_proxy(pid)?
                    .ok_or_else(|| AppError::NotFound(format!("proxy {pid}")))?,
            ),
            None => None,
        };

        let os_target = req.os_target.unwrap_or(OsTarget::Windows);
        let active_core_ver = match core_policy {
            CorePolicy::Pin => pinned_core_version.clone(),
            CorePolicy::Auto => state.db.get_active_core(req.engine)?.map(|c| c.version),
        };

        let mut fp = match req.fingerprint {
            Some(fp) => {
                validate_profile_fingerprint(&fp, req.engine, os_target)?;
                fp
            }
            None => {
                fingerprint::generate_fingerprint(req.engine, os_target, active_core_ver.as_deref())
            }
        };
        if let Some(proxy) = &attached_proxy {
            apply_proxy_geo_if_available(&mut fp, proxy);
        }

        let id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let user_data_rel_path = format!("profiles/{id}");
        let profile_dir = state.paths.resolve_rel(&user_data_rel_path)?;
        fs::create_dir_all(&profile_dir)?;

        let profile = Profile {
            id: id.clone(),
            name,
            engine: req.engine,
            os_target,
            core_policy,
            pinned_core_version,
            fingerprint: fp,
            proxy_id,
            group_name: req.group_name.unwrap_or_default().trim().to_string(),
            tags: req
                .tags
                .unwrap_or_default()
                .into_iter()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect(),
            notes: req.notes.unwrap_or_default().trim().to_string(),
            user_data_rel_path,
            last_launched_at: None,
            created_at: now.clone(),
            updated_at: now,
        };

        state.db.create_profile(&profile)?;
        tracing::info!(
            profile_id = %profile.id,
            engine = %profile.engine,
            os = %profile.os_target,
            "created browser profile"
        );
        get_profile_view(state, &id).await
    }

    pub async fn update_profile(
        state: &AppState,
        profile_id: &str,
        req: UpdateProfileReq,
    ) -> AppResult<ProfileView> {
        let mut profile = state.db.get_profile_required(profile_id)?;
        let old_proxy_id = profile.proxy_id.clone();
        let old_os = profile.os_target;

        if let Some(name) = req.name {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return Err(AppError::BadRequest(
                    "profile name must not be empty".to_string(),
                ));
            }
            profile.name = trimmed.to_string();
        }
        if let Some(os) = req.os_target {
            profile.os_target = os;
        }
        if let Some(policy) = req.core_policy {
            profile.core_policy = policy;
        }
        if let Some(pinned_opt) = req.pinned_core_version {
            profile.pinned_core_version = pinned_opt
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
        }
        if profile.core_policy == CorePolicy::Pin && profile.pinned_core_version.is_none() {
            return Err(AppError::BadRequest(
                "pinned_core_version is required when core_policy is 'pin'".to_string(),
            ));
        }

        let mut attached_proxy_for_geo: Option<Proxy> = None;
        let mut proxy_unassigned = false;
        if let Some(proxy_opt) = req.proxy_id {
            let normalized = proxy_opt
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            if let Some(ref pid) = normalized {
                let proxy = state
                    .db
                    .get_proxy(pid)?
                    .ok_or_else(|| AppError::NotFound(format!("proxy {pid}")))?;
                attached_proxy_for_geo = Some(proxy);
            } else {
                proxy_unassigned = true;
            }
            profile.proxy_id = normalized;
        }

        if let Some(mut fp) = req.fingerprint {
            validate_profile_fingerprint(&fp, profile.engine, profile.os_target)?;
            if let Some(proxy) = &attached_proxy_for_geo {
                apply_proxy_geo_if_available(&mut fp, proxy);
            } else if proxy_unassigned {
                fingerprint::clear_proxy_network_fp(&mut fp);
            }
            profile.fingerprint = fp;
        } else if profile.os_target != old_os {
            let active_ver = match profile.core_policy {
                CorePolicy::Pin => profile.pinned_core_version.clone(),
                CorePolicy::Auto => state.db.get_active_core(profile.engine)?.map(|c| c.version),
            };
            let mut fp = fingerprint::generate_fingerprint(
                profile.engine,
                profile.os_target,
                active_ver.as_deref(),
            );
            let geo_proxy = match attached_proxy_for_geo {
                Some(proxy) => Some(proxy),
                None => match &profile.proxy_id {
                    Some(pid) => state.db.get_proxy(pid)?,
                    None => None,
                },
            };
            if let Some(proxy) = &geo_proxy {
                apply_proxy_geo_if_available(&mut fp, proxy);
            }
            profile.fingerprint = fp;
        } else {
            profile.fingerprint.os = profile.os_target;
            if let Some(proxy) = &attached_proxy_for_geo {
                apply_proxy_geo_if_available(&mut profile.fingerprint, proxy);
            } else if proxy_unassigned {
                fingerprint::clear_proxy_network_fp(&mut profile.fingerprint);
            }
        }

        if let Some(group) = req.group_name {
            profile.group_name = group.trim().to_string();
        }
        if let Some(tags) = req.tags {
            profile.tags = tags
                .into_iter()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect();
        }
        if let Some(notes) = req.notes {
            profile.notes = notes.trim().to_string();
        }

        profile.updated_at = now_rfc3339();
        state.db.update_profile(&profile)?;

        // Hot-swap running profile's local proxy relay if proxy assignment changed.
        if profile.proxy_id != old_proxy_id {
            hotswap_profile_relay(state, &profile.id, profile.proxy_id.as_deref()).await?;
        }

        get_profile_view(state, &profile.id).await
    }

    pub async fn hotswap_profile_relay(
        state: &AppState,
        profile_id: &str,
        proxy_id: Option<&str>,
    ) -> AppResult<()> {
        let relay = {
            let relays = state.proxy_relays.read().await;
            relays.get(profile_id).cloned()
        };
        if let Some(relay_handle) = relay {
            let upstream = match proxy_id {
                Some(pid) => state.db.get_proxy(pid)?,
                None => None,
            };
            relay_handle.update_upstream(upstream)?;
            tracing::info!(
                profile_id = %profile_id,
                relay_port = relay_handle.listen_port(),
                has_proxy = proxy_id.is_some(),
                "hot-swapped running profile proxy relay upstream"
            );
        }
        Ok(())
    }

    pub async fn clone_profile(state: &AppState, profile_id: &str) -> AppResult<ProfileView> {
        let source = state.db.get_profile_required(profile_id)?;
        let active_ver = match source.core_policy {
            CorePolicy::Pin => source.pinned_core_version.clone(),
            CorePolicy::Auto => state.db.get_active_core(source.engine)?.map(|c| c.version),
        };
        let mut fp = fingerprint::generate_fingerprint(
            source.engine,
            source.os_target,
            active_ver.as_deref(),
        );
        if let Some(pid) = &source.proxy_id {
            if let Some(proxy) = state.db.get_proxy(pid)? {
                apply_proxy_geo_if_available(&mut fp, &proxy);
            }
        }

        let new_id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let rel_path = format!("profiles/{new_id}");
        let profile_dir = state.paths.resolve_rel(&rel_path)?;
        fs::create_dir_all(&profile_dir)?;

        let cloned = Profile {
            id: new_id.clone(),
            name: format!("{} (Copy)", source.name),
            engine: source.engine,
            os_target: source.os_target,
            core_policy: source.core_policy,
            pinned_core_version: source.pinned_core_version,
            fingerprint: fp,
            proxy_id: source.proxy_id,
            group_name: source.group_name,
            tags: source.tags,
            notes: source.notes,
            user_data_rel_path: rel_path,
            last_launched_at: None,
            created_at: now.clone(),
            updated_at: now,
        };
        state.db.create_profile(&cloned)?;
        get_profile_view(state, &new_id).await
    }

    pub async fn randomize_profile_fingerprint(
        state: &AppState,
        profile_id: &str,
    ) -> AppResult<ProfileView> {
        randomize_profile_fingerprint_for_os(state, profile_id, None).await
    }

    pub async fn randomize_profile_fingerprint_for_os(
        state: &AppState,
        profile_id: &str,
        os_override: Option<OsTarget>,
    ) -> AppResult<ProfileView> {
        let mut profile = state.db.get_profile_required(profile_id)?;
        if let Some(target_os) = os_override {
            profile.os_target = target_os;
        }
        let active_ver = match profile.core_policy {
            CorePolicy::Pin => profile.pinned_core_version.clone(),
            CorePolicy::Auto => state.db.get_active_core(profile.engine)?.map(|c| c.version),
        };

        let mut fp = fingerprint::generate_fingerprint(
            profile.engine,
            profile.os_target,
            active_ver.as_deref(),
        );
        if let Some(pid) = &profile.proxy_id {
            if let Some(proxy) = state.db.get_proxy(pid)? {
                apply_proxy_geo_if_available(&mut fp, &proxy);
            }
        }
        profile.fingerprint = fp;
        profile.updated_at = now_rfc3339();
        state.db.update_profile(&profile)?;
        get_profile_view(state, profile_id).await
    }

    /// Generate a fresh fingerprint preview without mutating any profile in SQLite.
    pub fn preview_fingerprint(
        state: &AppState,
        engine: EngineType,
        os_target: OsTarget,
        core_policy: CorePolicy,
        pinned_core_version: Option<&str>,
        proxy_id: Option<&str>,
    ) -> AppResult<crate::models::FingerprintConfig> {
        let active_ver = match core_policy {
            CorePolicy::Pin => pinned_core_version
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .or_else(|| {
                    state
                        .db
                        .get_active_core(engine)
                        .ok()
                        .flatten()
                        .map(|c| c.version)
                }),
            CorePolicy::Auto => state.db.get_active_core(engine)?.map(|c| c.version),
        };
        let mut fp = fingerprint::generate_fingerprint(engine, os_target, active_ver.as_deref());
        if let Some(pid) = proxy_id.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(proxy) = state.db.get_proxy(pid)? {
                apply_proxy_geo_if_available(&mut fp, &proxy);
            }
        }
        Ok(fp)
    }

    pub async fn delete_profile(state: &AppState, profile_id: &str) -> AppResult<bool> {
        let Some(profile) = state.db.get_profile(profile_id)? else {
            return Ok(false);
        };

        // Ensure running process and relay are stopped cleanly first.
        let _ = stop_profile(state, profile_id).await;

        let deleted = state.db.delete_profile(profile_id)?;
        if deleted {
            if let Ok(profile_dir) = state.paths.resolve_rel(&profile.user_data_rel_path) {
                if profile_dir.exists() {
                    if let Err(err) = fs::remove_dir_all(&profile_dir) {
                        tracing::warn!(
                            profile_id = %profile_id,
                            error = %err,
                            "failed to remove profile user data directory"
                        );
                    }
                }
            }
        }
        Ok(deleted)
    }

    /// RAII guard preventing concurrent TOCTOU double-launches for the same `profile_id`.
    struct LaunchGuard {
        in_flight: Arc<Mutex<HashSet<String>>>,
        profile_id: String,
    }

    impl LaunchGuard {
        fn acquire(
            in_flight: &Arc<Mutex<HashSet<String>>>,
            profile_id: &str,
            profile_name: &str,
        ) -> AppResult<Self> {
            let mut set = in_flight
                .lock()
                .map_err(|_| AppError::Internal("launch guard mutex poisoned".to_string()))?;
            if !set.insert(profile_id.to_string()) {
                return Err(AppError::Conflict(format!(
                    "profile '{profile_name}' is already launching"
                )));
            }
            Ok(Self {
                in_flight: Arc::clone(in_flight),
                profile_id: profile_id.to_string(),
            })
        }
    }

    impl Drop for LaunchGuard {
        fn drop(&mut self) {
            if let Ok(mut set) = self.in_flight.lock() {
                set.remove(&self.profile_id);
            }
        }
    }

    /// Validate caller-supplied `FingerprintConfig` against the profile's `engine` and `os_target`.
    /// Prevents persisting cross-engine or cross-OS mismatched fingerprints (e.g. Windows Firefox UA on
    /// a Linux Chromium profile) as well as reserved/debug CLI flags inside `chromium.extra_args`.
    pub fn validate_profile_fingerprint(
        fp: &crate::models::FingerprintConfig,
        engine: EngineType,
        os_target: OsTarget,
    ) -> AppResult<()> {
        if fp.os != os_target {
            return Err(AppError::BadRequest(format!(
                "fingerprint.os '{}' does not match profile os_target '{}'",
                fp.os, os_target
            )));
        }

        if fp.screen_width == 0
            || fp.screen_height == 0
            || fp.avail_width == 0
            || fp.avail_height == 0
        {
            return Err(AppError::BadRequest(
                "fingerprint screen and avail dimensions must be greater than 0".to_string(),
            ));
        }
        if fp.avail_width > fp.screen_width || fp.avail_height > fp.screen_height {
            return Err(AppError::BadRequest(
                "fingerprint avail_width/avail_height must not exceed screen_width/screen_height"
                    .to_string(),
            ));
        }
        if !fp.device_pixel_ratio.is_finite() || !(0.5..=8.0).contains(&fp.device_pixel_ratio) {
            return Err(AppError::BadRequest(
                "fingerprint device_pixel_ratio must be finite and within 0.5..=8.0".to_string(),
            ));
        }
        if !(1..=256).contains(&fp.hardware_concurrency) {
            return Err(AppError::BadRequest(
                "fingerprint hardware_concurrency must be within 1..=256".to_string(),
            ));
        }
        if fp.color_depth == 0 {
            return Err(AppError::BadRequest(
                "fingerprint color_depth must be greater than 0".to_string(),
            ));
        }
        if let Some(geo) = &fp.geolocation {
            if !geo.latitude.is_finite() || !(-90.0..=90.0).contains(&geo.latitude) {
                return Err(AppError::BadRequest(
                    "fingerprint geolocation.latitude must be finite and within -90.0..=90.0"
                        .to_string(),
                ));
            }
            if !geo.longitude.is_finite() || !(-180.0..=180.0).contains(&geo.longitude) {
                return Err(AppError::BadRequest(
                    "fingerprint geolocation.longitude must be finite and within -180.0..=180.0"
                        .to_string(),
                ));
            }
            if !geo.accuracy.is_finite() || geo.accuracy <= 0.0 {
                return Err(AppError::BadRequest(
                    "fingerprint geolocation.accuracy must be finite and greater than 0"
                        .to_string(),
                ));
            }
        }

        match engine {
            EngineType::Camoucat => {
                if fp.camoucat.is_none() || fp.chromium.is_some() {
                    return Err(AppError::BadRequest(
                        "camoucat profile fingerprint must contain 'camoucat' config and omit 'chromium' config"
                            .to_string(),
                    ));
                }
            }
            EngineType::Chromium => {
                let Some(chrom) = fp.chromium.as_ref() else {
                    return Err(AppError::BadRequest(
                        "chromium profile fingerprint must contain 'chromium' config and omit 'camoucat' config"
                            .to_string(),
                    ));
                };
                if fp.camoucat.is_some() {
                    return Err(AppError::BadRequest(
                        "chromium profile fingerprint must contain 'chromium' config and omit 'camoucat' config"
                            .to_string(),
                    ));
                }
                if !chrom.platform.trim().is_empty()
                    && !chrom
                        .platform
                        .trim()
                        .eq_ignore_ascii_case(os_target.as_str())
                {
                    return Err(AppError::BadRequest(format!(
                        "chromium fingerprint platform '{}' does not match profile os_target '{}'",
                        chrom.platform.trim(),
                        os_target
                    )));
                }
                engine::validate_extra_args(&chrom.extra_args, false)?;
            }
        }

        Ok(())
    }

    /// Validate optional `start_url` before passing to any browser CLI to block flag injection
    /// (e.g. `--remote-debugging-port=19222`) and dangerous non-HTTP schemes.
    pub fn validate_launch_start_url(raw: Option<&str>) -> AppResult<Option<String>> {
        let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        if trimmed.starts_with('-') {
            return Err(AppError::BadRequest(
                "start_url must not start with '-' (CLI flag injection blocked)".to_string(),
            ));
        }
        if trimmed.chars().any(char::is_control) {
            return Err(AppError::BadRequest(
                "start_url must not contain control characters".to_string(),
            ));
        }
        if trimmed.eq_ignore_ascii_case("about:blank") {
            return Ok(Some("about:blank".to_string()));
        }
        let parsed = Url::parse(trimmed)
            .map_err(|err| AppError::BadRequest(format!("invalid start_url '{trimmed}': {err}")))?;
        if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
            return Err(AppError::BadRequest(
                "start_url must use http:// or https:// (or about:blank)".to_string(),
            ));
        }
        Ok(Some(trimmed.to_string()))
    }

    /// Validate caller-supplied `extra_args` to preserve isolation and ADR-0002 opt-in debug.
    pub fn validate_launch_extra_args(
        args: &[String],
        enable_debug: bool,
    ) -> AppResult<Vec<String>> {
        engine::validate_extra_args(args, enable_debug)?;
        Ok(args
            .iter()
            .map(|a| a.trim())
            .filter(|a| !a.is_empty())
            .map(ToString::to_string)
            .collect())
    }

    /// Validate a structured proxy hostname / IPv4 / IPv6 address (rejects whitespace, empty, or malformed literals).
    pub fn validate_proxy_host(raw: &str) -> AppResult<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(AppError::BadRequest(
                "proxy host must not be empty".to_string(),
            ));
        }
        if trimmed.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, '/' | '\\' | '@' | '?' | '#')
        }) {
            return Err(AppError::BadRequest(format!(
                "invalid proxy host '{trimmed}': contains forbidden characters"
            )));
        }

        if let Some(rest) = trimmed.strip_prefix('[') {
            let inner = rest.strip_suffix(']').ok_or_else(|| {
                AppError::BadRequest(format!("malformed bracketed IPv6 host '{trimmed}'"))
            })?;
            let ip: Ipv6Addr = inner.parse().map_err(|_| {
                AppError::BadRequest(format!("invalid IPv6 proxy host '{trimmed}'"))
            })?;
            return Ok(ip.to_string());
        }

        if trimmed.contains('[') || trimmed.contains(']') {
            return Err(AppError::BadRequest(format!(
                "malformed brackets in proxy host '{trimmed}'"
            )));
        }

        if trimmed.contains(':') {
            let ip: Ipv6Addr = trimmed.parse().map_err(|_| {
                AppError::BadRequest(format!("invalid IPv6 proxy host '{trimmed}'"))
            })?;
            return Ok(ip.to_string());
        }

        if trimmed.starts_with('.') || trimmed.ends_with('.') || trimmed.contains("..") {
            return Err(AppError::BadRequest(format!(
                "invalid proxy hostname '{trimmed}'"
            )));
        }

        url::Host::parse(trimmed)
            .map_err(|_| AppError::BadRequest(format!("invalid proxy host '{trimmed}'")))?;
        Ok(trimmed.to_string())
    }

    /// Launch a profile using the appropriate Dual-Engine implementation, per-profile Local Proxy Relay,
    /// opt-in debug port (ADR-0002), OS process/Job Object supervisor, and exit reaper.
    pub async fn launch_profile(
        state: Arc<AppState>,
        profile_id: &str,
        req: LaunchProfileReq,
    ) -> AppResult<LaunchResult> {
        let mut profile = state.db.get_profile_required(profile_id)?;

        // Validate caller-supplied launch inputs before acquiring resources.
        let safe_start_url = validate_launch_start_url(req.start_url.as_deref())?;
        let safe_extra_args = validate_launch_extra_args(&req.extra_args, req.enable_debug)?;

        // Atomically claim the in-flight launch slot (prevents TOCTOU concurrent double-launch).
        let _launch_guard =
            LaunchGuard::acquire(&state.launching_profiles, &profile.id, &profile.name)?;

        // Check if already running (prune stale dead handle if exited).
        {
            let mut running = state.running_profiles.write().await;
            if let Some(existing) = running.get(profile_id) {
                if existing.handle.is_alive() {
                    return Err(AppError::Conflict(format!(
                        "profile '{}' is already running (PID {})",
                        profile.name,
                        existing.handle.pid()
                    )));
                }
                running.remove(profile_id);
            }
        }

        let (core_version, core_dir, _binary_path) =
            core_manager::resolve_core_for_profile(&state, &profile)?;

        // Always align browser version tokens (User-Agent, Sec-CH-UA / --fingerprint-brand-version)
        // with the exact resolved binary core version at launch while preserving hardware, seed,
        // screen, GPU, locale, and timezone.
        if fingerprint::smart_ua_sync(&mut profile.fingerprint, profile.engine, &core_version) {
            profile.updated_at = now_rfc3339();
            if let Err(err) = state.db.update_profile(&profile) {
                tracing::warn!(
                    profile_id = %profile.id,
                    core_version = %core_version,
                    error = %err,
                    "failed to persist launch-time UA sync for profile"
                );
            } else {
                tracing::debug!(
                    profile_id = %profile.id,
                    engine = %profile.engine,
                    core_version = %core_version,
                    "synced profile UA and brand version to resolved core before launch"
                );
            }
        }

        let user_data_dir = state.paths.resolve_rel(&profile.user_data_rel_path)?;
        fs::create_dir_all(&user_data_dir)?;

        let mut upstream_proxy = match &profile.proxy_id {
            Some(pid) => state.db.get_proxy(pid)?,
            None => None,
        };

        if let Some(ref mut proxy) = upstream_proxy {
            let force_rotating_check = state
                .db
                .get_app_settings()
                .map(|s| s.auto_sync_geoip_on_launch)
                .unwrap_or(false);
            let _ = sync_proxy_geo_before_launch(
                &state,
                &mut profile,
                proxy,
                force_rotating_check,
                LAUNCH_GEOIP_CHECK_TIMEOUT,
            )
            .await;
        }

        // Always start a per-profile local loopback proxy relay so both authenticated proxies
        // AND live hot-swap (Direct <-> Proxy) work without browser restarts.
        let relay = LocalProxyRelay::start(profile.id.clone(), upstream_proxy).await?;
        let relay_port = relay.port();
        let relay_arc: Arc<dyn ProxyRelayHandle> = Arc::new(relay);

        // ADR-0002: opt-in debugging port ONLY when explicitly requested.
        let debug_port = if req.enable_debug {
            Some(engine::find_free_local_port()?)
        } else {
            None
        };

        let window_class = engine::window_class_for_profile(&profile.id);
        let launch_ctx = LaunchContext {
            profile: profile.clone(),
            core_dir,
            user_data_dir,
            relay_port: Some(relay_port),
            debug_port,
            window_class: window_class.clone(),
            start_url: safe_start_url,
            extra_args: safe_extra_args,
        };

        let browser_engine = engine::engine_for(profile.engine);
        let spec = match browser_engine.build_launch_spec(&launch_ctx) {
            Ok(s) => s,
            Err(err) => {
                relay_arc.shutdown();
                return Err(err);
            }
        };

        let managed = match process::spawn_from_spec(&spec, Some(&window_class)) {
            Ok(proc_handle) => proc_handle,
            Err(err) => {
                relay_arc.shutdown();
                return Err(err);
            }
        };

        let pid = managed.pid();
        let started_at = now_rfc3339();
        let ws_endpoint = debug_port.map(|port| match profile.engine {
            EngineType::Chromium => format!("http://127.0.0.1:{port}/json"),
            EngineType::Camoucat => format!("ws://127.0.0.1:{port}/session"),
        });

        let entry = RunningProfileEntry {
            profile_id: profile.id.clone(),
            profile_name: profile.name.clone(),
            engine: profile.engine,
            core_version: core_version.clone(),
            window_class: window_class.clone(),
            debug_port,
            ws_endpoint: ws_endpoint.clone(),
            relay_port: Some(relay_port),
            started_at: started_at.clone(),
            handle: Arc::clone(&managed) as Arc<dyn ProcessHandle>,
        };

        {
            let mut running = state.running_profiles.write().await;
            running.insert(profile.id.clone(), entry);
        }
        {
            let mut relays = state.proxy_relays.write().await;
            if let Some(old_relay) = relays.insert(profile.id.clone(), relay_arc) {
                old_relay.shutdown();
            }
        }

        let _watcher = process::spawn_exit_watcher(
            Arc::clone(&state),
            profile.id.clone(),
            managed,
            Some(relay_port),
        );
        let _ = state.db.touch_profile_launched(&profile.id, &started_at);

        tracing::info!(
            profile_id = %profile.id,
            engine = %profile.engine,
            pid = pid,
            core_version = %core_version,
            relay_port = relay_port,
            debug_port = ?debug_port,
            "launched browser profile"
        );

        Ok(LaunchResult {
            profile_id: profile.id,
            engine: profile.engine,
            pid,
            core_version,
            relay_port: Some(relay_port),
            debug_port,
            ws_endpoint,
            window_class,
            started_at,
        })
    }

    pub async fn stop_profile(state: &AppState, profile_id: &str) -> AppResult<bool> {
        // Notify Action Synchronizer first so active BiDi/CDP sessions end cleanly (or prune
        // this slave) before terminating the browser process.
        synchronizer::on_profile_stopped(state, profile_id).await;
        process::stop_profile_process(state, profile_id).await
    }

    pub async fn bulk_profiles(state: Arc<AppState>, req: BulkProfileReq) -> AppResult<Value> {
        if req.ids.is_empty() {
            return Err(AppError::BadRequest("ids must not be empty".to_string()));
        }

        match req.action {
            BulkProfileAction::Launch => {
                let mut launched = Vec::new();
                let mut errors = Vec::new();
                for id in &req.ids {
                    match launch_profile(
                        Arc::clone(&state),
                        id,
                        LaunchProfileReq {
                            enable_debug: req.enable_debug,
                            ..Default::default()
                        },
                    )
                    .await
                    {
                        Ok(res) => launched.push(res),
                        Err(err) => errors.push(json!({ "id": id, "error": err.to_string() })),
                    }
                }
                Ok(json!({ "action": "launch", "launched": launched, "errors": errors }))
            }
            BulkProfileAction::Stop => {
                let mut stopped = 0usize;
                for id in &req.ids {
                    if stop_profile(&state, id).await.unwrap_or(false) {
                        stopped += 1;
                    }
                }
                Ok(json!({ "action": "stop", "stopped": stopped }))
            }
            BulkProfileAction::AssignProxy => {
                let proxy_id = req
                    .proxy_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let target_proxy = match proxy_id {
                    Some(pid) => Some(
                        state
                            .db
                            .get_proxy(pid)?
                            .ok_or_else(|| AppError::NotFound(format!("proxy {pid}")))?,
                    ),
                    None => None,
                };
                let updated = state.db.bulk_assign_proxy(&req.ids, proxy_id)?;
                {
                    let running = state.running_profiles.read().await;
                    for id in &req.ids {
                        if running.contains_key(id) {
                            continue;
                        }
                        if let Ok(Some(mut profile)) = state.db.get_profile(id) {
                            if let Some(proxy) = &target_proxy {
                                apply_proxy_geo_if_available(&mut profile.fingerprint, proxy);
                            } else {
                                fingerprint::clear_proxy_network_fp(&mut profile.fingerprint);
                            }
                            profile.updated_at = now_rfc3339();
                            let _ = state.db.update_profile(&profile);
                        }
                    }
                }
                for id in &req.ids {
                    let _ = hotswap_profile_relay(&state, id, proxy_id).await;
                }
                Ok(json!({ "action": "assign_proxy", "updated": updated }))
            }
            BulkProfileAction::AssignGroup => {
                let group = req.group_name.as_deref().unwrap_or("").trim();
                let updated = state.db.bulk_assign_group(&req.ids, group)?;
                Ok(json!({ "action": "assign_group", "updated": updated }))
            }
            BulkProfileAction::Delete => {
                if !req.confirm {
                    return Err(AppError::BadRequest(
                        "confirm: true is required for bulk delete".to_string(),
                    ));
                }
                let mut deleted = 0usize;
                for id in &req.ids {
                    if delete_profile(&state, id).await.unwrap_or(false) {
                        deleted += 1;
                    }
                }
                Ok(json!({ "action": "delete", "deleted": deleted }))
            }
        }
    }

    pub fn add_proxies(state: &AppState, req: AddProxyReq) -> AppResult<Value> {
        let mut to_insert = Vec::new();
        let mut parse_errors = Vec::new();

        if let Some(raw) = req.raw_lines.as_deref().filter(|s| !s.trim().is_empty()) {
            let (parsed, errors) = proxy_checker::parse_proxy_bulk(raw);
            parse_errors.extend(errors);
            for item in parsed {
                to_insert.push(item.to_proxy(req.name.clone()));
            }
        } else if let (Some(host), Some(port)) = (req.host.as_deref(), req.port) {
            if port == 0 {
                return Err(AppError::BadRequest(
                    "proxy port must be between 1 and 65535".to_string(),
                ));
            }
            let valid_host = validate_proxy_host(host)?;
            let now = now_rfc3339();
            to_insert.push(Proxy {
                id: Uuid::new_v4().to_string(),
                name: req.name.unwrap_or_default().trim().to_string(),
                protocol: req.protocol.unwrap_or(ProxyProtocol::Http),
                host: valid_host,
                port,
                username: req
                    .username
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
                password: req.password.filter(|s| !s.is_empty()),
                status: ProxyStatus::Unchecked,
                exit_ip: None,
                country: None,
                region: None,
                city: None,
                timezone: None,
                latitude: None,
                longitude: None,
                latency_ms: None,
                last_checked_at: None,
                created_at: now.clone(),
                updated_at: now,
            });
        } else {
            return Err(AppError::BadRequest(
                "provide raw_lines or host + port".to_string(),
            ));
        }

        if to_insert.is_empty() {
            return Err(AppError::BadRequest(if parse_errors.is_empty() {
                "no valid proxies found in input".to_string()
            } else {
                format!("failed to parse proxies: {}", parse_errors.join("; "))
            }));
        }

        let added = state.db.create_proxies_batch(&to_insert)?;
        let public_proxies: Vec<ProxyPublic> = to_insert.iter().map(Proxy::to_public).collect();
        Ok(json!({
            "added": added,
            "count": added,
            "proxies": public_proxies,
            "errors": parse_errors,
        }))
    }

    pub async fn check_proxies(
        state: &AppState,
        req: CheckProxyReq,
    ) -> AppResult<Vec<ProxyPublic>> {
        let targets: Vec<Proxy> = if req.ids.is_empty() {
            state.db.list_proxies()?
        } else {
            let mut out = Vec::new();
            for id in &req.ids {
                if let Some(proxy) = state.db.get_proxy(id)? {
                    out.push(proxy);
                }
            }
            out
        };

        if targets.is_empty() {
            return Ok(Vec::new());
        }

        let results =
            proxy_checker::check_proxies_concurrent(targets, state.paths.geoip_path.clone(), 16)
                .await;

        let mut updated_ids = Vec::with_capacity(results.len());
        let mut live_geo_by_proxy: HashMap<String, Proxy> = HashMap::new();

        for (id, update) in results {
            let _ = state.db.update_proxy_check_result(&id, &update);
            updated_ids.push(id.clone());
            if update.status == ProxyStatus::Live {
                if let Ok(Some(reloaded)) = state.db.get_proxy(&id) {
                    if reloaded.latitude.is_some()
                        || reloaded.timezone.is_some()
                        || reloaded.country.is_some()
                        || reloaded.exit_ip.is_some()
                    {
                        live_geo_by_proxy.insert(id, reloaded);
                    }
                }
            }
        }

        // Auto-sync discovered GeoIP info into stopped profiles using checked live proxies.
        if !live_geo_by_proxy.is_empty() {
            if let Ok(profiles) = state.db.list_profiles(None) {
                let running = state.running_profiles.read().await;
                for mut profile in profiles {
                    if running.contains_key(&profile.id) {
                        continue;
                    }
                    if let Some(pid) = &profile.proxy_id {
                        if let Some(proxy) = live_geo_by_proxy.get(pid) {
                            apply_proxy_geo_if_available(&mut profile.fingerprint, proxy);
                            profile.updated_at = now_rfc3339();
                            let _ = state.db.update_profile(&profile);
                        }
                    }
                }
            }
        }

        let mut out = Vec::with_capacity(updated_ids.len());
        for id in updated_ids {
            if let Some(proxy) = state.db.get_proxy(&id)? {
                out.push(proxy.to_public());
            }
        }
        Ok(out)
    }

    pub async fn build_diagnostics(state: &AppState) -> AppResult<DiagnosticsResponse> {
        let tiler = window_tiler::platform_tiler();
        let mut active_cores = HashMap::new();
        for eng in [EngineType::Camoucat, EngineType::Chromium] {
            if let Some(core) = state.db.get_active_core(eng)? {
                active_cores.insert(eng.as_str().to_string(), core.version);
            }
        }

        let running_profiles = state.running_profile_diags().await;
        let active_relays = state.active_relay_diags().await;
        let sync_status = synchronizer::get_sync_status(state).await;
        let recent_logs = state.log_buffer.recent(100);

        Ok(DiagnosticsResponse {
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            desktop_env: tiler.desktop_environment(),
            tiling_supported: tiler.is_supported(),
            data_dir: state.paths.data_dir.to_string_lossy().into_owned(),
            geoip_available: state.paths.geoip_path.as_ref().is_some_and(|p| p.is_file()),
            active_cores,
            running_profiles,
            active_relays,
            sync_status,
            recent_logs,
        })
    }

    /// Gracefully stop sync session, all running browser processes, and all local proxy relays.
    pub async fn shutdown_all(state: &AppState) {
        let _ = synchronizer::stop_sync(state).await;

        let running_ids: Vec<String> = {
            let guard = state.running_profiles.read().await;
            guard.keys().cloned().collect()
        };
        for id in running_ids {
            if let Err(err) = stop_profile(state, &id).await {
                tracing::warn!(profile_id = %id, error = %err, "error stopping profile during shutdown");
            }
        }

        let leftover_relays: Vec<Arc<dyn ProxyRelayHandle>> = {
            let mut guard = state.proxy_relays.write().await;
            guard.drain().map(|(_, v)| v).collect()
        };
        for relay in leftover_relays {
            relay.shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_grid_rects_produces_non_overlapping_cells() {
        let monitor = MonitorInfo {
            id: "0".into(),
            name: "Primary".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            work_x: 0,
            work_y: 40,
            work_width: 1920,
            work_height: 1040,
            scale: 1.0,
            is_primary: true,
        };
        let rects = compute_grid_rects(&monitor, 4, Some(2), Some(2), 10);
        assert_eq!(rects.len(), 4);
        assert_eq!(
            rects[0],
            WindowRect {
                x: 10,
                y: 50,
                width: 945,
                height: 505
            }
        );
        assert_eq!(
            rects[1],
            WindowRect {
                x: 965,
                y: 50,
                width: 945,
                height: 505
            }
        );
        assert_eq!(
            rects[2],
            WindowRect {
                x: 10,
                y: 565,
                width: 945,
                height: 505
            }
        );
        assert_eq!(
            rects[3],
            WindowRect {
                x: 965,
                y: 565,
                width: 945,
                height: 505
            }
        );
    }

    #[test]
    fn launch_start_url_and_extra_args_block_flag_injection_and_adr0002_bypass() {
        // start_url checks
        assert_eq!(
            service::validate_launch_start_url(None).expect("none"),
            None
        );
        assert_eq!(
            service::validate_launch_start_url(Some("   ")).expect("empty"),
            None
        );
        assert_eq!(
            service::validate_launch_start_url(Some("https://browserscan.net")).expect("https"),
            Some("https://browserscan.net".to_string())
        );
        assert_eq!(
            service::validate_launch_start_url(Some("about:blank")).expect("blank"),
            Some("about:blank".to_string())
        );
        assert!(service::validate_launch_start_url(Some("--remote-debugging-port=19222")).is_err());
        assert!(service::validate_launch_start_url(Some("-marionette")).is_err());
        assert!(service::validate_launch_start_url(Some("javascript:alert(1)")).is_err());
        assert!(service::validate_launch_start_url(Some("file:///etc/passwd")).is_err());

        // extra_args checks
        assert!(service::validate_launch_extra_args(
            &["--remote-debugging-port=19222".to_string()],
            false
        )
        .is_err());
        assert!(service::validate_launch_extra_args(
            &["--remote-debugging-pipe".to_string()],
            false
        )
        .is_err());
        assert!(service::validate_launch_extra_args(
            &["--user-data-dir=/tmp/evil".to_string()],
            true
        )
        .is_err());
        assert!(service::validate_launch_extra_args(&["-profile".to_string()], true).is_err());
        assert_eq!(
            service::validate_launch_extra_args(&["--mute-audio".to_string()], false)
                .expect("safe arg"),
            vec!["--mute-audio".to_string()]
        );
    }

    #[test]
    fn structured_proxy_host_validation_rejects_whitespace_and_malformed_hosts() {
        assert_eq!(
            service::validate_proxy_host("198.51.100.1").expect("ipv4"),
            "198.51.100.1"
        );
        assert_eq!(
            service::validate_proxy_host("proxy.example.com").expect("domain"),
            "proxy.example.com"
        );
        assert_eq!(
            service::validate_proxy_host("[2001:db8::1]").expect("ipv6 bracket"),
            "2001:db8::1"
        );
        assert_eq!(service::validate_proxy_host("::1").expect("ipv6"), "::1");

        assert!(service::validate_proxy_host("bad host with spaces").is_err());
        assert!(service::validate_proxy_host("[]").is_err());
        assert!(service::validate_proxy_host("[bad host]").is_err());
        assert!(service::validate_proxy_host("").is_err());
        assert!(service::validate_proxy_host("http://1.2.3.4").is_err());
    }

    #[tokio::test]
    async fn launch_profile_blocks_concurrent_inflight_double_launch() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let mut paths = crate::config::AppPaths::from_root(tmp.path().to_path_buf());
        paths.system_camoucat_cache = None;
        paths.ensure_dirs().expect("dirs");
        let db = crate::db::Database::open_in_memory().expect("db");
        let state = std::sync::Arc::new(crate::config::AppState::from_parts(
            paths,
            db,
            "tok".to_string(),
        ));

        let created = service::create_profile(
            &state,
            crate::models::CreateProfileReq {
                name: "Race Test".to_string(),
                engine: EngineType::Camoucat,
                os_target: Some(crate::models::OsTarget::Linux),
                core_policy: Some(crate::models::CorePolicy::Pin),
                pinned_core_version: Some("nonexistent-test-core".to_string()),
                fingerprint: None,
                proxy_id: None,
                group_name: None,
                tags: None,
                notes: None,
            },
        )
        .await
        .expect("create");

        // Simulate an in-flight launch already holding the slot.
        {
            let mut guard = state.launching_profiles.lock().expect("lock");
            guard.insert(created.profile.id.clone());
        }

        let err = service::launch_profile(
            std::sync::Arc::clone(&state),
            &created.profile.id,
            crate::models::LaunchProfileReq::default(),
        )
        .await
        .expect_err("concurrent launch must be rejected");
        assert!(
            matches!(err, crate::error::AppError::Conflict(_)),
            "expected Conflict, got {err:?}"
        );

        // Release simulated slot and verify a failing launch (no core installed) also releases its
        // RAII guard cleanly instead of wedging the profile.
        {
            let mut guard = state.launching_profiles.lock().expect("lock");
            guard.remove(&created.profile.id);
        }
        let fail_err = service::launch_profile(
            std::sync::Arc::clone(&state),
            &created.profile.id,
            crate::models::LaunchProfileReq::default(),
        )
        .await
        .expect_err("missing core should fail cleanly");
        assert!(
            !matches!(fail_err, crate::error::AppError::Conflict(_)),
            "should fail on missing core, not Conflict"
        );
        assert!(
            !state
                .launching_profiles
                .lock()
                .expect("lock")
                .contains(&created.profile.id),
            "RAII LaunchGuard must release slot on launch error"
        );
    }

    #[tokio::test]
    async fn create_and_update_profile_reject_mismatched_fingerprint_engine_or_os() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let paths = crate::config::AppPaths::from_root(tmp.path().to_path_buf());
        paths.ensure_dirs().expect("dirs");
        let db = crate::db::Database::open_in_memory().expect("db");
        let state = crate::config::AppState::from_parts(paths, db, "tok".to_string());

        let camou_win_fp = fingerprint::generate_fingerprint(
            EngineType::Camoucat,
            crate::models::OsTarget::Windows,
            None,
        );
        let chrom_linux_fp = fingerprint::generate_fingerprint(
            EngineType::Chromium,
            crate::models::OsTarget::Linux,
            None,
        );

        // 1. create_profile rejects Camoucat/Windows fingerprint on Chromium/Linux profile
        let err = service::create_profile(
            &state,
            crate::models::CreateProfileReq {
                name: "Bad Cross Engine".to_string(),
                engine: EngineType::Chromium,
                os_target: Some(crate::models::OsTarget::Linux),
                core_policy: None,
                pinned_core_version: None,
                fingerprint: Some(camou_win_fp.clone()),
                proxy_id: None,
                group_name: None,
                tags: None,
                notes: None,
            },
        )
        .await
        .expect_err("mismatched engine/os fp must be rejected");
        assert!(matches!(err, crate::error::AppError::BadRequest(_)));

        // 2. create_profile rejects mismatched Chromium fingerprint on Camoucat/Linux profile
        let err = service::create_profile(
            &state,
            crate::models::CreateProfileReq {
                name: "Bad Engine Same OS".to_string(),
                engine: EngineType::Camoucat,
                os_target: Some(crate::models::OsTarget::Linux),
                core_policy: None,
                pinned_core_version: None,
                fingerprint: Some(chrom_linux_fp.clone()),
                proxy_id: None,
                group_name: None,
                tags: None,
                notes: None,
            },
        )
        .await
        .expect_err("chromium fp on camoucat profile must be rejected");
        assert!(matches!(err, crate::error::AppError::BadRequest(_)));

        // 3. create_profile accepts matching Chromium/Linux fingerprint
        let created = service::create_profile(
            &state,
            crate::models::CreateProfileReq {
                name: "Good Chromium Linux".to_string(),
                engine: EngineType::Chromium,
                os_target: Some(crate::models::OsTarget::Linux),
                core_policy: None,
                pinned_core_version: None,
                fingerprint: Some(chrom_linux_fp.clone()),
                proxy_id: None,
                group_name: None,
                tags: None,
                notes: None,
            },
        )
        .await
        .expect("matching fp should succeed");
        assert_eq!(
            created.profile.fingerprint.os,
            crate::models::OsTarget::Linux
        );

        // 4. update_profile rejects Windows fingerprint when switching to Windows with Camoucat fp
        let err = service::update_profile(
            &state,
            &created.profile.id,
            crate::models::UpdateProfileReq {
                os_target: Some(crate::models::OsTarget::Windows),
                fingerprint: Some(camou_win_fp),
                ..Default::default()
            },
        )
        .await
        .expect_err("camoucat fp on chromium profile update must be rejected");
        assert!(matches!(err, crate::error::AppError::BadRequest(_)));

        // 5. update_profile rejects Linux fingerprint when os_target switches to Windows
        let err = service::update_profile(
            &state,
            &created.profile.id,
            crate::models::UpdateProfileReq {
                os_target: Some(crate::models::OsTarget::Windows),
                fingerprint: Some(chrom_linux_fp),
                ..Default::default()
            },
        )
        .await
        .expect_err("stale Linux fp on Windows os_target update must be rejected");
        assert!(matches!(err, crate::error::AppError::BadRequest(_)));

        // 6. update_profile accepts coherent Windows Chromium fingerprint
        let chrom_win_fp = fingerprint::generate_fingerprint(
            EngineType::Chromium,
            crate::models::OsTarget::Windows,
            None,
        );
        let updated = service::update_profile(
            &state,
            &created.profile.id,
            crate::models::UpdateProfileReq {
                os_target: Some(crate::models::OsTarget::Windows),
                fingerprint: Some(chrom_win_fp),
                ..Default::default()
            },
        )
        .await
        .expect("matching updated fp should succeed");
        assert_eq!(updated.profile.os_target, crate::models::OsTarget::Windows);
        assert_eq!(
            updated.profile.fingerprint.os,
            crate::models::OsTarget::Windows
        );
    }

    #[test]
    fn validate_profile_fingerprint_rejects_invalid_geo_screen_dpr_cpu_and_color_depth() {
        let valid = fingerprint::generate_fingerprint(
            EngineType::Camoucat,
            crate::models::OsTarget::Windows,
            None,
        );
        service::validate_profile_fingerprint(
            &valid,
            EngineType::Camoucat,
            crate::models::OsTarget::Windows,
        )
        .expect("baseline generated fp must be valid");

        // Out-of-range and non-finite GeoLocation
        for bad_geo in [
            crate::models::GeoLocation {
                latitude: 999.0,
                longitude: 0.0,
                accuracy: 25.0,
            },
            crate::models::GeoLocation {
                latitude: 0.0,
                longitude: -500.0,
                accuracy: 25.0,
            },
            crate::models::GeoLocation {
                latitude: 40.7,
                longitude: -74.0,
                accuracy: -10.0,
            },
            crate::models::GeoLocation {
                latitude: 40.7,
                longitude: -74.0,
                accuracy: 0.0,
            },
            crate::models::GeoLocation {
                latitude: f64::NAN,
                longitude: 0.0,
                accuracy: 10.0,
            },
            crate::models::GeoLocation {
                latitude: 10.0,
                longitude: f64::INFINITY,
                accuracy: 10.0,
            },
        ] {
            let mut fp = valid.clone();
            fp.geolocation = Some(bad_geo);
            assert!(service::validate_profile_fingerprint(
                &fp,
                EngineType::Camoucat,
                crate::models::OsTarget::Windows
            )
            .is_err());
        }

        // Valid GeoLocation succeeds
        let mut ok_geo = valid.clone();
        ok_geo.geolocation = Some(crate::models::GeoLocation {
            latitude: 35.6762,
            longitude: 139.6503,
            accuracy: 25.0,
        });
        service::validate_profile_fingerprint(
            &ok_geo,
            EngineType::Camoucat,
            crate::models::OsTarget::Windows,
        )
        .expect("valid geo");

        // Zero screen dimensions & avail > screen
        let mut zero_screen = valid.clone();
        zero_screen.screen_width = 0;
        assert!(service::validate_profile_fingerprint(
            &zero_screen,
            EngineType::Camoucat,
            crate::models::OsTarget::Windows
        )
        .is_err());

        let mut bad_avail = valid.clone();
        bad_avail.avail_width = bad_avail.screen_width + 1;
        assert!(service::validate_profile_fingerprint(
            &bad_avail,
            EngineType::Camoucat,
            crate::models::OsTarget::Windows
        )
        .is_err());

        // Invalid DPR
        for bad_dpr in [-2.0, 0.0, 0.25, 9.0, f64::NAN, f64::INFINITY] {
            let mut fp = valid.clone();
            fp.device_pixel_ratio = bad_dpr;
            assert!(service::validate_profile_fingerprint(
                &fp,
                EngineType::Camoucat,
                crate::models::OsTarget::Windows
            )
            .is_err());
        }

        // Invalid hardware_concurrency & color_depth
        for bad_hw in [0, 257] {
            let mut fp = valid.clone();
            fp.hardware_concurrency = bad_hw;
            assert!(service::validate_profile_fingerprint(
                &fp,
                EngineType::Camoucat,
                crate::models::OsTarget::Windows
            )
            .is_err());
        }

        let mut bad_depth = valid.clone();
        bad_depth.color_depth = 0;
        assert!(service::validate_profile_fingerprint(
            &bad_depth,
            EngineType::Camoucat,
            crate::models::OsTarget::Windows
        )
        .is_err());
    }

    #[tokio::test]
    async fn proxy_geo_and_exit_ip_sync_across_create_update_bulk_and_clear() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let paths = crate::config::AppPaths::from_root(tmp.path().to_path_buf());
        paths.ensure_dirs().expect("dirs");
        let db = crate::db::Database::open_in_memory().expect("db");
        let state = std::sync::Arc::new(crate::config::AppState::from_parts(
            paths,
            db,
            "tok".to_string(),
        ));

        let now = crate::models::now_rfc3339();
        let proxy = crate::models::Proxy {
            id: "px-de-partial".to_string(),
            name: "DE Partial".to_string(),
            protocol: crate::models::ProxyProtocol::Socks5,
            host: "198.51.100.5".to_string(),
            port: 1080,
            username: None,
            password: None,
            status: crate::models::ProxyStatus::Live,
            exit_ip: Some("203.0.113.42".to_string()),
            country: Some("DE".to_string()),
            region: None,
            city: None,
            timezone: Some("Europe/Berlin".to_string()),
            latitude: None,
            longitude: None,
            latency_ms: Some(45),
            last_checked_at: Some(now.clone()),
            created_at: now.clone(),
            updated_at: now,
        };
        state.db.create_proxy(&proxy).expect("create proxy");

        // 1. create_profile with partial-GeoIP proxy syncs timezone, locale, camoucat.config, webrtc:ipv4
        let created = service::create_profile(
            &state,
            crate::models::CreateProfileReq {
                name: "DE Camou".to_string(),
                engine: EngineType::Camoucat,
                os_target: Some(crate::models::OsTarget::Windows),
                core_policy: None,
                pinned_core_version: None,
                fingerprint: None,
                proxy_id: Some(proxy.id.clone()),
                group_name: None,
                tags: None,
                notes: None,
            },
        )
        .await
        .expect("create");
        assert_eq!(created.profile.fingerprint.timezone, "Europe/Berlin");
        assert_eq!(created.profile.fingerprint.locale, "de-DE");
        assert_eq!(
            created.profile.fingerprint.webrtc_ipv4.as_deref(),
            Some("203.0.113.42")
        );
        let camou_cfg = &created
            .profile
            .fingerprint
            .camoucat
            .as_ref()
            .expect("camoucat")
            .config;
        assert_eq!(
            camou_cfg.get("timezone").and_then(|v| v.as_str()),
            Some("Europe/Berlin")
        );
        assert_eq!(
            camou_cfg.get("webrtc:ipv4").and_then(|v| v.as_str()),
            Some("203.0.113.42")
        );

        // 2. Clearing proxy_id via update_profile clears stale webrtc_ipv4
        let cleared = service::update_profile(
            &state,
            &created.profile.id,
            crate::models::UpdateProfileReq {
                proxy_id: Some(None),
                ..Default::default()
            },
        )
        .await
        .expect("clear proxy");
        assert_eq!(cleared.profile.proxy_id, None);
        assert_eq!(cleared.profile.fingerprint.webrtc_ipv4, None);
        assert!(cleared
            .profile
            .fingerprint
            .camoucat
            .as_ref()
            .expect("camoucat")
            .config
            .get("webrtc:ipv4")
            .is_none());

        // 3. bulk_profiles(AssignProxy) syncs stopped profile's GeoIP & exit_ip, and unassign clears it
        service::bulk_profiles(
            std::sync::Arc::clone(&state),
            crate::models::BulkProfileReq {
                action: crate::models::BulkProfileAction::AssignProxy,
                ids: vec![created.profile.id.clone()],
                proxy_id: Some(proxy.id.clone()),
                group_name: None,
                enable_debug: false,
                confirm: false,
            },
        )
        .await
        .expect("bulk assign");
        let after_bulk = state
            .db
            .get_profile_required(&created.profile.id)
            .expect("reload");
        assert_eq!(
            after_bulk.fingerprint.webrtc_ipv4.as_deref(),
            Some("203.0.113.42")
        );
        assert_eq!(after_bulk.fingerprint.timezone, "Europe/Berlin");

        service::bulk_profiles(
            std::sync::Arc::clone(&state),
            crate::models::BulkProfileReq {
                action: crate::models::BulkProfileAction::AssignProxy,
                ids: vec![created.profile.id.clone()],
                proxy_id: None,
                group_name: None,
                enable_debug: false,
                confirm: false,
            },
        )
        .await
        .expect("bulk clear");
        let after_clear = state
            .db
            .get_profile_required(&created.profile.id)
            .expect("reload cleared");
        assert_eq!(after_clear.fingerprint.webrtc_ipv4, None);
    }

    #[tokio::test]
    async fn launch_profile_auto_syncs_stale_ua_and_brand_version_to_resolved_core() {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let mut paths = crate::config::AppPaths::from_root(tmp.path().to_path_buf());
        paths.system_camoucat_cache = None;
        paths.ensure_dirs().expect("dirs");
        let db = crate::db::Database::open_in_memory().expect("db");
        let state = std::sync::Arc::new(crate::config::AppState::from_parts(
            paths,
            db,
            "tok".to_string(),
        ));

        let now = crate::models::now_rfc3339();

        // 1. Seed a managed Chromium 150.0.7871.186 core with a non-executable stub binary so
        //    resolve_core_for_profile + smart_ua_sync + build_launch_spec execute hermetically
        //    without ever spawning a real browser process.
        let chrom_ver = "150.0.7871.186";
        let chrom_dir = state.paths.cores_dir.join("chromium").join(chrom_ver);
        std::fs::create_dir_all(&chrom_dir).expect("mkdir chrom core");
        #[cfg(windows)]
        let chrom_bin_name = "chrome.exe";
        #[cfg(not(windows))]
        let chrom_bin_name = "chrome";
        let chrom_bin = chrom_dir.join(chrom_bin_name);
        std::fs::write(&chrom_bin, b"non-executable-stub").expect("write chrom stub");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&chrom_bin, std::fs::Permissions::from_mode(0o600))
                .expect("chmod 0600");
        }
        state
            .db
            .upsert_core_version(&crate::models::CoreVersion {
                id: None,
                engine: EngineType::Chromium,
                version: chrom_ver.to_string(),
                channel: "managed".to_string(),
                rel_path: format!("cores/chromium/{chrom_ver}"),
                binary_rel_path: format!("cores/chromium/{chrom_ver}/{chrom_bin_name}"),
                sha256: None,
                size_bytes: 19,
                is_active: true,
                installed_at: now.clone(),
                metadata: serde_json::json!({}),
            })
            .expect("upsert chrom core");
        state
            .db
            .set_active_core(EngineType::Chromium, chrom_ver)
            .expect("activate chrom core");

        // Create a Chromium profile with an intentionally stale Chrome/136 fingerprint.
        let mut stale_chr_fp = fingerprint::generate_fingerprint(
            EngineType::Chromium,
            crate::models::OsTarget::Windows,
            Some("136.0.0.0"),
        );
        stale_chr_fp.browser_major_version = 136;
        stale_chr_fp.user_agent = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/136.0.0.0 Safari/537.36".to_string();
        if let Some(ref mut chr) = stale_chr_fp.chromium {
            chr.brand_version = "136.0.0.0".to_string();
        }
        let orig_seed = stale_chr_fp.chromium.as_ref().expect("chr").seed;
        let orig_vendor = stale_chr_fp.webgl_vendor.clone();
        let orig_renderer = stale_chr_fp.webgl_renderer.clone();
        let orig_w = stale_chr_fp.screen_width;
        let orig_h = stale_chr_fp.screen_height;
        let orig_tz = stale_chr_fp.timezone.clone();
        let orig_locale = stale_chr_fp.locale.clone();
        let orig_hw = stale_chr_fp.hardware_concurrency;

        let chr_created = service::create_profile(
            &state,
            crate::models::CreateProfileReq {
                name: "Stale Chrome 136".to_string(),
                engine: EngineType::Chromium,
                os_target: Some(crate::models::OsTarget::Windows),
                core_policy: Some(crate::models::CorePolicy::Auto),
                pinned_core_version: None,
                fingerprint: Some(stale_chr_fp),
                proxy_id: None,
                group_name: None,
                tags: None,
                notes: None,
            },
        )
        .await
        .expect("create stale chromium profile");

        let launch_err = service::launch_profile(
            std::sync::Arc::clone(&state),
            &chr_created.profile.id,
            crate::models::LaunchProfileReq::default(),
        )
        .await
        .expect_err("non-executable stub must not spawn");
        assert!(
            !matches!(launch_err, crate::error::AppError::NotFound(_)),
            "core resolution should succeed before spawn fails: {launch_err:?}"
        );

        let synced_chr = state
            .db
            .get_profile_required(&chr_created.profile.id)
            .expect("reload chromium profile");
        assert_eq!(synced_chr.fingerprint.browser_major_version, 150);
        assert!(
            synced_chr
                .fingerprint
                .user_agent
                .contains("Chrome/150.0.0.0"),
            "expected synced Chrome/150 UA, got {}",
            synced_chr.fingerprint.user_agent
        );
        assert!(!synced_chr.fingerprint.user_agent.contains("Chrome/136"));
        let synced_chr_cfg = synced_chr.fingerprint.chromium.as_ref().expect("chr");
        assert_eq!(synced_chr_cfg.brand_version, chrom_ver);
        assert_eq!(synced_chr_cfg.seed, orig_seed);
        assert_eq!(synced_chr.fingerprint.webgl_vendor, orig_vendor);
        assert_eq!(synced_chr.fingerprint.webgl_renderer, orig_renderer);
        assert_eq!(synced_chr.fingerprint.screen_width, orig_w);
        assert_eq!(synced_chr.fingerprint.screen_height, orig_h);
        assert_eq!(synced_chr.fingerprint.timezone, orig_tz);
        assert_eq!(synced_chr.fingerprint.locale, orig_locale);
        assert_eq!(synced_chr.fingerprint.hardware_concurrency, orig_hw);

        // Verify Chromium launch spec reflects the synced 4-part brand version.
        let spec = crate::engine::engine_for(EngineType::Chromium)
            .build_launch_spec(&crate::LaunchContext {
                profile: synced_chr,
                core_dir: chrom_dir,
                user_data_dir: tmp.path().join("ud-chr"),
                relay_port: None,
                debug_port: None,
                window_class: "test-cls".to_string(),
                start_url: None,
                extra_args: Vec::new(),
            })
            .expect("build launch spec");
        assert!(
            spec.args
                .iter()
                .any(|arg| arg == &format!("--fingerprint-brand-version={chrom_ver}")),
            "expected synced --fingerprint-brand-version flag in {:?}",
            spec.args
        );

        // 2. Seed a managed Camoucat 159.0-beta.48-712e6b1c core and verify stale Firefox/135 UA syncs.
        let camou_ver = "159.0-beta.48-712e6b1c";
        let camou_dir = state.paths.cores_dir.join("camoucat").join(camou_ver);
        std::fs::create_dir_all(&camou_dir).expect("mkdir camou core");
        #[cfg(windows)]
        let camou_bin_name = "camoucat.exe";
        #[cfg(not(windows))]
        let camou_bin_name = "camoucat";
        let camou_bin = camou_dir.join(camou_bin_name);
        std::fs::write(&camou_bin, b"non-executable-stub").expect("write camou stub");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&camou_bin, std::fs::Permissions::from_mode(0o600))
                .expect("chmod 0600");
        }
        state
            .db
            .upsert_core_version(&crate::models::CoreVersion {
                id: None,
                engine: EngineType::Camoucat,
                version: camou_ver.to_string(),
                channel: "managed".to_string(),
                rel_path: format!("cores/camoucat/{camou_ver}"),
                binary_rel_path: format!("cores/camoucat/{camou_ver}/{camou_bin_name}"),
                sha256: None,
                size_bytes: 19,
                is_active: true,
                installed_at: now,
                metadata: serde_json::json!({}),
            })
            .expect("upsert camou core");
        state
            .db
            .set_active_core(EngineType::Camoucat, camou_ver)
            .expect("activate camou core");

        let stale_camou_fp = fingerprint::generate_fingerprint(
            EngineType::Camoucat,
            crate::models::OsTarget::Linux,
            Some("135.0-beta.1"),
        );
        let camou_vendor = stale_camou_fp.webgl_vendor.clone();
        let camou_renderer = stale_camou_fp.webgl_renderer.clone();
        let camou_w = stale_camou_fp.screen_width;
        let camou_h = stale_camou_fp.screen_height;

        let camou_created = service::create_profile(
            &state,
            crate::models::CreateProfileReq {
                name: "Stale Camoucat 135".to_string(),
                engine: EngineType::Camoucat,
                os_target: Some(crate::models::OsTarget::Linux),
                core_policy: Some(crate::models::CorePolicy::Auto),
                pinned_core_version: None,
                fingerprint: Some(stale_camou_fp),
                proxy_id: None,
                group_name: None,
                tags: None,
                notes: None,
            },
        )
        .await
        .expect("create stale camoucat profile");

        let _ = service::launch_profile(
            std::sync::Arc::clone(&state),
            &camou_created.profile.id,
            crate::models::LaunchProfileReq::default(),
        )
        .await
        .expect_err("non-executable stub must not spawn");

        let synced_camou = state
            .db
            .get_profile_required(&camou_created.profile.id)
            .expect("reload camoucat profile");
        assert_eq!(synced_camou.fingerprint.browser_major_version, 159);
        assert!(synced_camou.fingerprint.user_agent.contains("rv:159.0"));
        assert!(synced_camou
            .fingerprint
            .user_agent
            .contains("Firefox/159.0"));
        let camou_cfg = &synced_camou
            .fingerprint
            .camoucat
            .as_ref()
            .expect("camoucat")
            .config;
        assert!(camou_cfg
            .get("navigator.userAgent")
            .and_then(|v| v.as_str())
            .expect("navigator.userAgent")
            .contains("Firefox/159.0"));
        assert!(camou_cfg
            .get("headers.User-Agent")
            .and_then(|v| v.as_str())
            .expect("headers.User-Agent")
            .contains("Firefox/159.0"));
        assert_eq!(synced_camou.fingerprint.webgl_vendor, camou_vendor);
        assert_eq!(synced_camou.fingerprint.webgl_renderer, camou_renderer);
        assert_eq!(synced_camou.fingerprint.screen_width, camou_w);
        assert_eq!(synced_camou.fingerprint.screen_height, camou_h);
    }

    #[test]
    fn app_settings_deserializes_legacy_json_without_auto_sync_geoip_on_launch() {
        let legacy_json = r#"{
            "auto_update_cores": true,
            "auto_backup_enabled": false,
            "auto_backup_keep": 7,
            "default_grid_cols": 3,
            "default_grid_rows": 2,
            "default_grid_gap": 10,
            "default_jitter_min_ms": 25,
            "default_jitter_max_ms": 95,
            "default_click_jitter_px": 4,
            "bind_port": 8765
        }"#;
        let parsed: crate::models::AppSettings =
            serde_json::from_str(legacy_json).expect("legacy AppSettings JSON must deserialize");
        assert!(parsed.auto_update_cores);
        assert_eq!(parsed.auto_backup_keep, 7);
        assert!(!parsed.auto_sync_geoip_on_launch);
        assert!(!crate::models::AppSettings::default().auto_sync_geoip_on_launch);
    }

    #[tokio::test]
    async fn launch_profile_auto_syncs_checked_proxy_geoip_and_handles_dead_unchecked_proxy() {
        use std::time::Duration;

        let tmp = tempfile::TempDir::new().expect("tempdir");
        let mut paths = crate::config::AppPaths::from_root(tmp.path().to_path_buf());
        paths.system_camoucat_cache = None;
        paths.ensure_dirs().expect("dirs");
        let db = crate::db::Database::open_in_memory().expect("db");
        let state = std::sync::Arc::new(crate::config::AppState::from_parts(
            paths,
            db,
            "tok".to_string(),
        ));

        let now = crate::models::now_rfc3339();

        // Seed non-executable stub cores for Camoucat and Chromium so launch_profile runs
        // end-to-end through pre-launch proxy GeoIP sync without spawning a real browser.
        let camou_ver = "159.0-beta.48-712e6b1c";
        let camou_dir = state.paths.cores_dir.join("camoucat").join(camou_ver);
        std::fs::create_dir_all(&camou_dir).expect("mkdir camou");
        #[cfg(windows)]
        let camou_bin_name = "camoucat.exe";
        #[cfg(not(windows))]
        let camou_bin_name = "camoucat";
        let camou_bin = camou_dir.join(camou_bin_name);
        std::fs::write(&camou_bin, b"non-executable-stub").expect("write camou stub");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&camou_bin, std::fs::Permissions::from_mode(0o600))
                .expect("chmod 0600");
        }
        state
            .db
            .upsert_core_version(&crate::models::CoreVersion {
                id: None,
                engine: EngineType::Camoucat,
                version: camou_ver.to_string(),
                channel: "managed".to_string(),
                rel_path: format!("cores/camoucat/{camou_ver}"),
                binary_rel_path: format!("cores/camoucat/{camou_ver}/{camou_bin_name}"),
                sha256: None,
                size_bytes: 19,
                is_active: true,
                installed_at: now.clone(),
                metadata: serde_json::json!({}),
            })
            .expect("upsert camou");
        state
            .db
            .set_active_core(EngineType::Camoucat, camou_ver)
            .expect("activate camou");

        let chrom_ver = "150.0.7871.186";
        let chrom_dir = state.paths.cores_dir.join("chromium").join(chrom_ver);
        std::fs::create_dir_all(&chrom_dir).expect("mkdir chrom");
        #[cfg(windows)]
        let chrom_bin_name = "chrome.exe";
        #[cfg(not(windows))]
        let chrom_bin_name = "chrome";
        let chrom_bin = chrom_dir.join(chrom_bin_name);
        std::fs::write(&chrom_bin, b"non-executable-stub").expect("write chrom stub");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&chrom_bin, std::fs::Permissions::from_mode(0o600))
                .expect("chmod 0600");
        }
        state
            .db
            .upsert_core_version(&crate::models::CoreVersion {
                id: None,
                engine: EngineType::Chromium,
                version: chrom_ver.to_string(),
                channel: "managed".to_string(),
                rel_path: format!("cores/chromium/{chrom_ver}"),
                binary_rel_path: format!("cores/chromium/{chrom_ver}/{chrom_bin_name}"),
                sha256: None,
                size_bytes: 19,
                is_active: true,
                installed_at: now.clone(),
                metadata: serde_json::json!({}),
            })
            .expect("upsert chrom");
        state
            .db
            .set_active_core(EngineType::Chromium, chrom_ver)
            .expect("activate chrom");

        // 1. Checked JP proxy (`Asia/Tokyo`, `JP`, `203.0.113.88`) attached to both Camoucat
        //    and Chromium profiles whose fingerprints currently have stale `America/Los_Angeles`.
        let jp_proxy = crate::models::Proxy {
            id: "px-jp-live".to_string(),
            name: "Tokyo Live".to_string(),
            protocol: crate::models::ProxyProtocol::Socks5,
            host: "198.51.100.88".to_string(),
            port: 1080,
            username: None,
            password: None,
            status: crate::models::ProxyStatus::Live,
            exit_ip: Some("203.0.113.88".to_string()),
            country: Some("JP".to_string()),
            region: Some("Tokyo".to_string()),
            city: Some("Tokyo".to_string()),
            timezone: Some("Asia/Tokyo".to_string()),
            latitude: Some(35.6762),
            longitude: Some(139.6503),
            latency_ms: Some(32),
            last_checked_at: Some(now.clone()),
            created_at: now.clone(),
            updated_at: now.clone(),
        };
        state.db.create_proxy(&jp_proxy).expect("create jp proxy");

        // Create Camoucat profile first without proxy, set stale LA timezone, then link proxy directly in DB
        // (simulating stale fingerprint imported/restored or proxy updated out-of-band).
        let mut camou_fp = fingerprint::generate_fingerprint(
            EngineType::Camoucat,
            crate::models::OsTarget::Windows,
            Some(camou_ver),
        );
        camou_fp.timezone = "America/Los_Angeles".to_string();
        camou_fp.locale = "en-US".to_string();
        if let Some(ref mut c) = camou_fp.camoucat {
            c.config.insert(
                "timezone".into(),
                serde_json::Value::String("America/Los_Angeles".to_string()),
            );
        }
        let camou_view = service::create_profile(
            &state,
            crate::models::CreateProfileReq {
                name: "JP Camou Launch Sync".to_string(),
                engine: EngineType::Camoucat,
                os_target: Some(crate::models::OsTarget::Windows),
                core_policy: Some(crate::models::CorePolicy::Auto),
                pinned_core_version: None,
                fingerprint: Some(camou_fp),
                proxy_id: None,
                group_name: None,
                tags: None,
                notes: None,
            },
        )
        .await
        .expect("create camou profile");
        let mut camou_prof = state
            .db
            .get_profile_required(&camou_view.profile.id)
            .expect("get camou");
        camou_prof.proxy_id = Some(jp_proxy.id.clone());
        state.db.update_profile(&camou_prof).expect("link jp proxy");

        let _ = service::launch_profile(
            std::sync::Arc::clone(&state),
            &camou_prof.id,
            crate::models::LaunchProfileReq::default(),
        )
        .await
        .expect_err("non-executable stub must not spawn");

        let synced_camou = state
            .db
            .get_profile_required(&camou_prof.id)
            .expect("reload camou");
        assert_eq!(synced_camou.fingerprint.timezone, "Asia/Tokyo");
        assert_eq!(synced_camou.fingerprint.locale, "ja-JP");
        assert_eq!(
            synced_camou.fingerprint.webrtc_ipv4.as_deref(),
            Some("203.0.113.88")
        );
        let camou_cfg = &synced_camou
            .fingerprint
            .camoucat
            .as_ref()
            .expect("camoucat")
            .config;
        assert_eq!(
            camou_cfg.get("timezone").and_then(|v| v.as_str()),
            Some("Asia/Tokyo")
        );
        assert_eq!(
            camou_cfg.get("webrtc:ipv4").and_then(|v| v.as_str()),
            Some("203.0.113.88")
        );

        // Same launch-time sync check for Chromium profile.
        let mut chrom_fp = fingerprint::generate_fingerprint(
            EngineType::Chromium,
            crate::models::OsTarget::Windows,
            Some(chrom_ver),
        );
        chrom_fp.timezone = "America/Los_Angeles".to_string();
        chrom_fp.locale = "en-US".to_string();
        if let Some(ref mut chr) = chrom_fp.chromium {
            chr.timezone = "America/Los_Angeles".to_string();
            chr.lang = "en-US".to_string();
        }
        let chrom_view = service::create_profile(
            &state,
            crate::models::CreateProfileReq {
                name: "JP Chromium Launch Sync".to_string(),
                engine: EngineType::Chromium,
                os_target: Some(crate::models::OsTarget::Windows),
                core_policy: Some(crate::models::CorePolicy::Auto),
                pinned_core_version: None,
                fingerprint: Some(chrom_fp),
                proxy_id: None,
                group_name: None,
                tags: None,
                notes: None,
            },
        )
        .await
        .expect("create chrom profile");
        let mut chrom_prof = state
            .db
            .get_profile_required(&chrom_view.profile.id)
            .expect("get chrom");
        chrom_prof.proxy_id = Some(jp_proxy.id.clone());
        state.db.update_profile(&chrom_prof).expect("link jp proxy");

        let _ = service::launch_profile(
            std::sync::Arc::clone(&state),
            &chrom_prof.id,
            crate::models::LaunchProfileReq::default(),
        )
        .await
        .expect_err("non-executable stub must not spawn");

        let synced_chrom = state
            .db
            .get_profile_required(&chrom_prof.id)
            .expect("reload chrom");
        assert_eq!(synced_chrom.fingerprint.timezone, "Asia/Tokyo");
        assert_eq!(synced_chrom.fingerprint.locale, "ja-JP");
        assert_eq!(
            synced_chrom.fingerprint.webrtc_ipv4.as_deref(),
            Some("203.0.113.88")
        );
        let chr_cfg = synced_chrom.fingerprint.chromium.as_ref().expect("chr");
        assert_eq!(chr_cfg.timezone, "Asia/Tokyo");
        assert_eq!(chr_cfg.lang, "ja-JP");

        // 2. Unchecked proxy pointing to an unreachable closed loopback port fails/times out
        //    gracefully without crashing or aborting launch.
        let closed_listener =
            std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
        let closed_port = closed_listener.local_addr().expect("addr").port();
        drop(closed_listener);

        let mut dead_proxy = crate::models::Proxy {
            id: "px-dead-local".to_string(),
            name: "Dead Unchecked Local".to_string(),
            protocol: crate::models::ProxyProtocol::Http,
            host: "127.0.0.1".to_string(),
            port: closed_port,
            username: None,
            password: None,
            status: crate::models::ProxyStatus::Unchecked,
            exit_ip: None,
            country: None,
            region: None,
            city: None,
            timezone: None,
            latitude: None,
            longitude: None,
            latency_ms: None,
            last_checked_at: None,
            created_at: now.clone(),
            updated_at: now,
        };
        state.db.create_proxy(&dead_proxy).expect("create dead");

        let mut dead_prof = state
            .db
            .get_profile_required(&camou_prof.id)
            .expect("reload for dead test");
        dead_prof.proxy_id = Some(dead_proxy.id.clone());
        state
            .db
            .update_profile(&dead_prof)
            .expect("attach dead proxy");

        // Direct helper check with snappy timeout verifies graceful non-fatal return.
        let changed = service::sync_proxy_geo_before_launch(
            &state,
            &mut dead_prof,
            &mut dead_proxy,
            true,
            Duration::from_millis(500),
        )
        .await;
        assert!(!changed);
        assert_eq!(dead_prof.fingerprint.timezone, "Asia/Tokyo");

        // Full launch_profile path also continues past the unreachable unchecked proxy
        // (reaching spawn failure on the non-executable stub instead of failing on GeoIP check).
        let err = service::launch_profile(
            std::sync::Arc::clone(&state),
            &dead_prof.id,
            crate::models::LaunchProfileReq::default(),
        )
        .await
        .expect_err("stub binary fails spawn, not geoip");
        assert!(
            !matches!(err, crate::error::AppError::NotFound(_)),
            "expected spawn error after non-fatal proxy check, got {err:?}"
        );
    }
}
