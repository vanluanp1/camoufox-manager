mod backup;
mod cores;
mod mcp_diag;
mod profiles;
mod proxies;
mod sync_tiler;
pub mod theme;

use std::collections::{HashMap, HashSet};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Color32, ColorImage, CornerRadius, Frame, Margin, RichText, Stroke, TextureHandle,
    TextureOptions, Vec2,
};

use crate::backup as backup_svc;
use crate::config::AppState;
use crate::core_manager;
use crate::error::{AppError, AppResult};
use crate::models::{
    AppSettings, ArrangeWindowsResult, BackupInfo, CookieItem, CoreStatusResponse, CoreTaskState,
    CoreTaskStatus, DiagnosticsResponse, EngineType, LaunchResult, MonitorsResponse, ProfileView,
    ProxyPublic, ProxyStatus, SyncStatus,
};
use crate::service;
use crate::synchronizer;
use crate::window_tiler;

use theme::{
    ToastItem, ToastKind, ACCENT_CYAN, ACCENT_EMERALD, ACCENT_INDIGO, BG_CYAN_SOFT,
    BG_EMERALD_SOFT, BG_INDIGO_SOFT, BG_PANEL, BG_WINDOW, STROKE_SUBTLE, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY,
};

const BG_POLL_INTERVAL: Duration = Duration::from_millis(2500);
const CORE_TASK_POLL_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavView {
    Profiles,
    Proxies,
    SyncTiler,
    Cores,
    Backup,
    McpDiag,
}

impl NavView {
    pub fn from_cli_arg(arg: &str) -> Option<Self> {
        match arg.trim().to_ascii_lowercase().as_str() {
            "profiles" | "profile" | "hoso" => Some(Self::Profiles),
            "proxies" | "proxy" => Some(Self::Proxies),
            "sync" | "tiler" | "sync-tiler" | "sync_tiler" => Some(Self::SyncTiler),
            "cores" | "core" | "browsers" => Some(Self::Cores),
            "backup" | "backups" | "restore" => Some(Self::Backup),
            "settings" | "setting" | "mcp" | "diag" | "diagnostics" => Some(Self::McpDiag),
            _ => None,
        }
    }

    fn page_title(self) -> &'static str {
        match self {
            Self::Profiles => "Hồ sơ",
            Self::Proxies => "Proxy",
            Self::SyncTiler => "Đồng bộ & Xếp cửa sổ",
            Self::Cores => "Trình duyệt",
            Self::Backup => "Sao lưu",
            Self::McpDiag => "Cài đặt",
        }
    }
}

pub enum GuiEvent {
    ProfilesLoaded(Result<Vec<ProfileView>, String>),
    ProxiesLoaded(Result<Vec<ProxyPublic>, String>),
    CoresLoaded(Result<CoreStatusResponse, String>),
    CoreChecked(Result<CoreStatusResponse, String>),
    CoreInstallStarted(EngineType, Result<String, String>),
    CoreTaskPolled(EngineType, Option<CoreTaskStatus>),
    CoreActivated(EngineType, Result<(EngineType, String, usize), String>),
    CoreRemoved(Result<(EngineType, String), String>),
    MonitorsLoaded(Result<MonitorsResponse, String>),
    SyncStatusLoaded(SyncStatus),
    BackupsLoaded(Result<Vec<BackupInfo>, String>),
    SettingsLoaded(Result<AppSettings, String>),
    SettingsSaved {
        from_global_panel: bool,
        result: Result<AppSettings, String>,
    },
    DiagnosticsLoaded(Result<DiagnosticsResponse, String>),
    ProfileSaved {
        result: Result<ProfileView, String>,
        launch_after: bool,
        enable_debug: bool,
        refresh_proxies: bool,
    },
    ProfileLaunched(String, Result<LaunchResult, String>),
    ProfileStopped(String, Result<bool, String>),
    ProfileCloned(String, Result<ProfileView, String>),
    ProfileDeleted(String, Result<bool, String>),
    BulkProfilesDone {
        remove_selected_ids: Vec<String>,
        result: Result<(ToastKind, String), String>,
    },
    CookiesExported(String, Result<Vec<CookieItem>, String>),
    CookiesImported(String, Result<usize, String>),
    ProxiesAdded(Result<(ToastKind, String, bool), String>),
    ProxiesChecked(Result<usize, String>),
    ProxyDeleted(Result<String, String>),
    WindowsArranged(Result<ArrangeWindowsResult, String>),
    SyncStarted(Result<SyncStatus, String>),
    SyncStopped(Result<SyncStatus, String>),
    SyncBroadcastDone(Result<String, String>),
    BackupCreated(Result<BackupInfo, String>),
    BackupRestored(Result<String, String>),
    BackupDeleted(Result<String, String>),
}

pub struct CamoufoxApp {
    pub(crate) state: Arc<AppState>,
    pub(crate) rt: tokio::runtime::Handle,
    pub(crate) port: u16,
    pub(crate) tx: mpsc::Sender<GuiEvent>,
    pub(crate) rx: mpsc::Receiver<GuiEvent>,
    pub(crate) logo_texture: Option<TextureHandle>,
    pub(crate) host_de: String,

    pub(crate) active_view: NavView,
    pub(crate) toasts: Vec<ToastItem>,
    pub(crate) next_toast_id: u64,

    // Cached backend domain data
    pub(crate) profiles: Vec<ProfileView>,
    pub(crate) proxies: Vec<ProxyPublic>,
    pub(crate) cores: Option<CoreStatusResponse>,
    pub(crate) monitors: Option<MonitorsResponse>,
    pub(crate) sync_status: SyncStatus,
    pub(crate) backups: Vec<BackupInfo>,
    pub(crate) settings: AppSettings,
    pub(crate) diagnostics: Option<DiagnosticsResponse>,

    // Live polling & busy state
    pub(crate) last_bg_poll: Instant,
    pub(crate) last_task_poll: Instant,
    pub(crate) bg_poll_inflight: bool,
    pub(crate) busy_profiles: HashSet<String>,
    pub(crate) cloning_profiles: HashSet<String>,
    pub(crate) bulk_busy: bool,
    pub(crate) debug_prefs: HashMap<String, bool>,
    pub(crate) adding_proxies: bool,
    pub(crate) checking_proxies: bool,
    pub(crate) checking_cores: bool,
    pub(crate) starting_core_installs: HashSet<EngineType>,
    pub(crate) activating_cores: HashSet<EngineType>,
    pub(crate) sync_busy: bool,
    pub(crate) sync_broadcast_busy: bool,
    pub(crate) tiling_busy: bool,
    pub(crate) creating_backup: bool,
    pub(crate) restoring_backup: bool,
    pub(crate) saving_settings: bool,
    pub(crate) pending_core_task_ids: HashMap<EngineType, String>,
    pub(crate) active_core_tasks: HashMap<EngineType, CoreTaskStatus>,

    // View states
    pub(crate) profiles_ui: profiles::ProfilesViewState,
    pub(crate) proxies_ui: proxies::ProxiesViewState,
    pub(crate) sync_ui: sync_tiler::SyncTilerViewState,
    pub(crate) cores_ui: cores::CoresViewState,
    pub(crate) backup_ui: backup::BackupViewState,
    pub(crate) mcp_ui: mcp_diag::McpDiagViewState,
}

impl CamoufoxApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        state: Arc<AppState>,
        rt: tokio::runtime::Handle,
        port: u16,
        startup_warning: Option<String>,
        initial_tab: Option<NavView>,
    ) -> Self {
        theme::apply_dark_slate_theme(&cc.egui_ctx);

        let logo_texture = match theme::load_sidebar_logo_rgba() {
            Ok((rgba, w, h)) => {
                let image = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                Some(
                    cc.egui_ctx
                        .load_texture("sidebar_brand_logo", image, TextureOptions::LINEAR),
                )
            }
            Err(err) => {
                tracing::warn!(error = %err, "failed to load sidebar brand logo texture");
                None
            }
        };

        let host_de = window_tiler::platform_tiler().desktop_environment();
        let initial_settings = state.db.get_app_settings().unwrap_or_default();
        let (tx, rx) = mpsc::channel();
        let active_view = initial_tab.unwrap_or(NavView::Profiles);

        let mut app = Self {
            state,
            rt,
            port,
            tx,
            rx,
            logo_texture,
            host_de,
            active_view,
            toasts: Vec::new(),
            next_toast_id: 1,
            profiles: Vec::new(),
            proxies: Vec::new(),
            cores: None,
            monitors: None,
            sync_status: SyncStatus::default(),
            backups: Vec::new(),
            settings: initial_settings.clone(),
            diagnostics: None,
            last_bg_poll: Instant::now(),
            last_task_poll: Instant::now(),
            bg_poll_inflight: false,
            busy_profiles: HashSet::new(),
            cloning_profiles: HashSet::new(),
            bulk_busy: false,
            debug_prefs: HashMap::new(),
            adding_proxies: false,
            checking_proxies: false,
            checking_cores: false,
            starting_core_installs: HashSet::new(),
            activating_cores: HashSet::new(),
            sync_busy: false,
            sync_broadcast_busy: false,
            tiling_busy: false,
            creating_backup: false,
            restoring_backup: false,
            saving_settings: false,
            pending_core_task_ids: HashMap::new(),
            active_core_tasks: HashMap::new(),
            profiles_ui: profiles::ProfilesViewState::default(),
            proxies_ui: proxies::ProxiesViewState::default(),
            sync_ui: sync_tiler::SyncTilerViewState::default(),
            cores_ui: cores::CoresViewState::default(),
            backup_ui: backup::BackupViewState::default(),
            mcp_ui: mcp_diag::McpDiagViewState {
                settings_draft: initial_settings,
                ..Default::default()
            },
        };

        if let Some(warning) = startup_warning {
            app.push_toast(ToastKind::Warning, warning);
        }

        // Kick off initial non-blocking data loads
        app.spawn_refresh_profiles(&cc.egui_ctx);
        app.spawn_refresh_proxies(&cc.egui_ctx);
        app.spawn_refresh_cores(&cc.egui_ctx);
        app.spawn_refresh_sync_status(&cc.egui_ctx);
        app.spawn_refresh_monitors(&cc.egui_ctx);
        if app.active_view != NavView::Profiles {
            let v = app.active_view;
            app.spawn_refresh_view(&cc.egui_ctx, v);
        }

        app
    }

    pub(crate) fn has_busy_modal(&self) -> bool {
        has_busy_modal_state(&self.profiles_ui, self.restoring_backup)
    }

    pub(crate) fn close_view_modals(&mut self) {
        close_non_busy_modals(
            &mut self.profiles_ui,
            &mut self.proxies_ui,
            &mut self.cores_ui,
            &mut self.backup_ui,
            self.restoring_backup,
        );
    }

    pub(crate) fn switch_view(&mut self, ctx: &egui::Context, view: NavView) {
        if self.active_view != view {
            if self.has_busy_modal() {
                self.push_toast(
                    ToastKind::Warning,
                    "Đang xử lý tác vụ trong hộp thoại, vui lòng chờ hoàn tất.",
                );
                return;
            }
            self.close_view_modals();
            self.active_view = view;
            self.spawn_refresh_view(ctx, view);
        }
    }

    pub(crate) fn push_toast(&mut self, kind: ToastKind, msg: impl Into<String>) {
        let id = self.next_toast_id;
        self.next_toast_id = self.next_toast_id.saturating_add(1);
        self.toasts.push(ToastItem::new(id, kind, msg));
        if self.toasts.len() > 5 {
            self.toasts.remove(0);
        }
    }

    // ========================================================================
    // Non-Blocking Async Data Loaders
    // ========================================================================

    pub(crate) fn spawn_refresh_view(&mut self, ctx: &egui::Context, view: NavView) {
        match view {
            NavView::Profiles => {
                self.spawn_refresh_profiles(ctx);
                self.spawn_refresh_proxies(ctx);
                self.spawn_refresh_cores(ctx);
            }
            NavView::Proxies => {
                self.spawn_refresh_proxies(ctx);
            }
            NavView::SyncTiler => {
                self.spawn_refresh_profiles(ctx);
                self.spawn_refresh_monitors(ctx);
                self.spawn_refresh_sync_status(ctx);
                self.spawn_refresh_settings(ctx);
            }
            NavView::Cores => {
                self.spawn_refresh_cores(ctx);
                self.spawn_refresh_settings(ctx);
            }
            NavView::Backup => {
                self.spawn_refresh_backups(ctx);
                self.spawn_refresh_profiles(ctx);
            }
            NavView::McpDiag => {
                self.spawn_refresh_settings(ctx);
                self.spawn_refresh_diagnostics(ctx);
            }
        }
    }

    pub(crate) fn spawn_refresh_profiles(&self, ctx: &egui::Context) {
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = service::list_profile_views(&state, None)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::ProfilesLoaded(res));
            ctx_clone.request_repaint();
        });
    }

    pub(crate) fn spawn_refresh_proxies(&self, ctx: &egui::Context) {
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = tokio::task::spawn_blocking(move || {
                let list = state
                    .db
                    .list_proxies()?
                    .into_iter()
                    .map(|p| p.to_public())
                    .collect::<Vec<_>>();
                Ok::<_, AppError>(list)
            })
            .await
            .map_err(|e| format!("task join error: {e}"))
            .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = tx.send(GuiEvent::ProxiesLoaded(res));
            ctx_clone.request_repaint();
        });
    }

    pub(crate) fn spawn_refresh_cores(&self, ctx: &egui::Context) {
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = tokio::task::spawn_blocking(move || core_manager::get_core_status(&state))
                .await
                .map_err(|e| format!("task join error: {e}"))
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = tx.send(GuiEvent::CoresLoaded(res));
            ctx_clone.request_repaint();
        });
    }

    pub(crate) fn spawn_refresh_monitors(&self, ctx: &egui::Context) {
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = window_tiler::list_monitors_response()
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::MonitorsLoaded(res));
            ctx_clone.request_repaint();
        });
    }

    pub(crate) fn spawn_refresh_sync_status(&self, ctx: &egui::Context) {
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let status = synchronizer::get_sync_status(&state).await;
            let _ = tx.send(GuiEvent::SyncStatusLoaded(status));
            ctx_clone.request_repaint();
        });
    }

    pub(crate) fn spawn_refresh_backups(&self, ctx: &egui::Context) {
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = backup_svc::list_backups(&state)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::BackupsLoaded(res));
            ctx_clone.request_repaint();
        });
    }

    pub(crate) fn spawn_refresh_settings(&self, ctx: &egui::Context) {
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = tokio::task::spawn_blocking(move || state.db.get_app_settings())
                .await
                .map_err(|e| format!("task join error: {e}"))
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = tx.send(GuiEvent::SettingsLoaded(res));
            ctx_clone.request_repaint();
        });
    }

    pub(crate) fn spawn_save_settings(
        &mut self,
        ctx: &egui::Context,
        settings: AppSettings,
        from_global_panel: bool,
    ) {
        if self.saving_settings {
            return;
        }
        self.saving_settings = true;
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = tokio::task::spawn_blocking(move || {
                state.db.save_app_settings(&settings)?;
                Ok::<_, AppError>(settings)
            })
            .await
            .map_err(|e| format!("task join error: {e}"))
            .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = tx.send(GuiEvent::SettingsSaved {
                from_global_panel,
                result: res,
            });
            ctx_clone.request_repaint();
        });
    }

    pub(crate) fn spawn_refresh_diagnostics(&self, ctx: &egui::Context) {
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = service::build_diagnostics(&state)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::DiagnosticsLoaded(res));
            ctx_clone.request_repaint();
        });
    }

    fn spawn_poll_core_task(&self, ctx: &egui::Context, engine: EngineType, task_id: String) {
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let task = core_manager::get_core_task(&state, &task_id).await;
            let _ = tx.send(GuiEvent::CoreTaskPolled(engine, task));
            ctx_clone.request_repaint();
        });
    }

    // ========================================================================
    // Event Drain & Background Polling
    // ========================================================================

    fn drain_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                GuiEvent::ProfilesLoaded(Ok(list)) => {
                    self.bg_poll_inflight = false;
                    prune_profile_selections_and_modals(
                        &list,
                        &mut self.profiles_ui,
                        &mut self.backup_ui,
                        &mut self.sync_ui,
                        &mut self.debug_prefs,
                    );
                    self.profiles = list;
                }
                GuiEvent::ProfilesLoaded(Err(err)) => {
                    self.bg_poll_inflight = false;
                    self.push_toast(ToastKind::Error, format!("Không tải được profiles: {err}"));
                }

                GuiEvent::ProxiesLoaded(Ok(list)) => {
                    let valid_ids: HashSet<&str> = list.iter().map(|p| p.id.as_str()).collect();
                    self.proxies_ui
                        .selected_ids
                        .retain(|id| valid_ids.contains(id.as_str()));
                    self.proxies = list;
                }
                GuiEvent::ProxiesLoaded(Err(err)) => {
                    self.push_toast(ToastKind::Error, format!("Không tải được proxies: {err}"));
                }

                GuiEvent::CoresLoaded(Ok(status)) => {
                    self.cores = Some(status);
                }
                GuiEvent::CoresLoaded(Err(err)) => {
                    self.push_toast(ToastKind::Error, format!("Không tải được cores: {err}"));
                }

                GuiEvent::CoreChecked(Ok(status)) => {
                    self.checking_cores = false;
                    let has_upd =
                        status.camoucat.update_available || status.chromium.update_available;
                    self.cores = Some(status);
                    if has_upd {
                        self.push_toast(
                            ToastKind::Success,
                            "Phát hiện phiên bản Browser Core mới trên GitHub!",
                        );
                    } else {
                        self.push_toast(
                            ToastKind::Info,
                            "Tất cả Browser Cores đã ở phiên bản mới nhất.",
                        );
                    }
                }
                GuiEvent::CoreChecked(Err(err)) => {
                    self.checking_cores = false;
                    self.push_toast(
                        ToastKind::Error,
                        format!("Kiểm tra cập nhật thất bại: {err}"),
                    );
                }

                GuiEvent::CoreInstallStarted(engine, Ok(task_id)) => {
                    self.starting_core_installs.remove(&engine);
                    self.pending_core_task_ids.insert(engine, task_id.clone());
                    self.push_toast(
                        ToastKind::Info,
                        format!("Đã bắt đầu tải/cài đặt nhân {engine}..."),
                    );
                    self.spawn_poll_core_task(ctx, engine, task_id);
                }
                GuiEvent::CoreInstallStarted(engine, Err(err)) => {
                    self.starting_core_installs.remove(&engine);
                    self.push_toast(
                        ToastKind::Error,
                        format!("Không thể cài nhân {engine}: {err}"),
                    );
                }

                GuiEvent::CoreTaskPolled(engine, Some(task)) => {
                    let finished =
                        matches!(task.state, CoreTaskState::Completed | CoreTaskState::Failed);
                    let state = task.state;
                    let ver = task.version.clone();
                    let err_msg = task.error.clone();
                    self.active_core_tasks.insert(engine, task);
                    if finished {
                        self.pending_core_task_ids.remove(&engine);
                        self.spawn_refresh_cores(ctx);
                        self.spawn_refresh_profiles(ctx);
                        if state == CoreTaskState::Completed {
                            self.push_toast(
                                ToastKind::Success,
                                format!("Đã cài đặt hoàn tất {engine} {ver}!"),
                            );
                        } else {
                            self.push_toast(
                                ToastKind::Error,
                                format!(
                                    "Cài đặt {engine} thất bại: {}",
                                    err_msg.unwrap_or_else(|| "Lỗi không xác định".to_string())
                                ),
                            );
                        }
                    }
                }
                GuiEvent::CoreTaskPolled(engine, None) => {
                    self.pending_core_task_ids.remove(&engine);
                }

                GuiEvent::CoreActivated(engine, Ok((eng, ver, upgraded))) => {
                    self.activating_cores.remove(&engine);
                    self.push_toast(
                        ToastKind::Success,
                        format!(
                            "Đã kích hoạt {eng} {ver} (Smart UA Sync: {upgraded} profile Auto)."
                        ),
                    );
                    self.spawn_refresh_cores(ctx);
                    self.spawn_refresh_profiles(ctx);
                }
                GuiEvent::CoreActivated(engine, Err(err)) => {
                    self.activating_cores.remove(&engine);
                    self.push_toast(ToastKind::Error, format!("Không thể kích hoạt core: {err}"));
                }

                GuiEvent::CoreRemoved(Ok((engine, ver))) => {
                    self.push_toast(ToastKind::Info, format!("Đã xóa core {engine} {ver}."));
                    self.spawn_refresh_cores(ctx);
                }
                GuiEvent::CoreRemoved(Err(err)) => {
                    self.push_toast(ToastKind::Error, format!("Không thể xóa core: {err}"));
                }

                GuiEvent::MonitorsLoaded(Ok(mon)) => {
                    self.host_de = mon.desktop_env.clone();
                    self.monitors = Some(mon);
                }
                GuiEvent::MonitorsLoaded(Err(err)) => {
                    self.push_toast(ToastKind::Warning, format!("Lỗi quét màn hình: {err}"));
                }

                GuiEvent::SyncStatusLoaded(status) => {
                    self.sync_status = status;
                }

                GuiEvent::BackupsLoaded(Ok(list)) => {
                    self.backups = list;
                }
                GuiEvent::BackupsLoaded(Err(err)) => {
                    self.push_toast(ToastKind::Error, format!("Không tải được backups: {err}"));
                }

                GuiEvent::SettingsLoaded(Ok(s)) => {
                    self.settings = s.clone();
                    if !self.mcp_ui.settings_dirty {
                        self.mcp_ui.settings_draft = s.clone();
                    }
                    self.sync_ui.apply_settings_defaults(&s);
                }
                GuiEvent::SettingsLoaded(Err(err)) => {
                    self.push_toast(ToastKind::Error, format!("Không tải được cài đặt: {err}"));
                }

                GuiEvent::SettingsSaved {
                    from_global_panel,
                    result: Ok(s),
                } => {
                    self.saving_settings = false;
                    self.settings = s.clone();
                    if from_global_panel {
                        self.mcp_ui.settings_draft = s.clone();
                        self.mcp_ui.settings_dirty = false;
                    } else if !self.mcp_ui.settings_dirty {
                        self.mcp_ui.settings_draft = s.clone();
                    } else {
                        // Keep unsaved Global Settings edits intact; only mirror the toggled flag.
                        self.mcp_ui.settings_draft.auto_update_cores = s.auto_update_cores;
                    }
                    self.sync_ui.apply_settings_defaults(&s);
                    self.push_toast(ToastKind::Success, "Đã lưu cài đặt hệ thống.");
                }
                GuiEvent::SettingsSaved {
                    from_global_panel: _,
                    result: Err(err),
                } => {
                    self.saving_settings = false;
                    self.push_toast(ToastKind::Error, format!("Lưu cài đặt thất bại: {err}"));
                }

                GuiEvent::DiagnosticsLoaded(Ok(diag)) => {
                    self.host_de = diag.desktop_env.clone();
                    self.diagnostics = Some(diag);
                }
                GuiEvent::DiagnosticsLoaded(Err(err)) => {
                    self.push_toast(
                        ToastKind::Error,
                        format!("Không tải được diagnostics: {err}"),
                    );
                }

                GuiEvent::ProfileSaved {
                    result,
                    launch_after,
                    enable_debug,
                    refresh_proxies,
                } => match result {
                    Ok(view) => {
                        let id = view.profile.id.clone();
                        let name = view.profile.name.clone();
                        if enable_debug {
                            self.debug_prefs.insert(id.clone(), true);
                        } else {
                            self.debug_prefs.remove(&id);
                        }
                        self.profiles_ui.editor = None;
                        self.push_toast(ToastKind::Success, format!("Đã lưu profile \"{name}\"."));
                        self.spawn_refresh_profiles(ctx);
                        if refresh_proxies {
                            self.spawn_refresh_proxies(ctx);
                        }
                        if launch_after {
                            self.spawn_launch_profile(ctx, id, enable_debug);
                        }
                    }
                    Err(err) => {
                        if let Some(editor) = self.profiles_ui.editor.as_mut() {
                            editor.saving = false;
                            editor.error = Some(err.clone());
                        }
                        self.push_toast(ToastKind::Error, format!("Lưu profile thất bại: {err}"));
                    }
                },

                GuiEvent::ProfileLaunched(id, Ok(res)) => {
                    self.busy_profiles.remove(&id);
                    let dbg = res
                        .debug_port
                        .map(|p| format!(" (Debug :{p})"))
                        .unwrap_or_default();
                    self.push_toast(
                        ToastKind::Success,
                        format!("Đã mở profile (PID {}){dbg}", res.pid),
                    );
                    self.spawn_refresh_profiles(ctx);
                }
                GuiEvent::ProfileLaunched(id, Err(err)) => {
                    self.busy_profiles.remove(&id);
                    self.push_toast(ToastKind::Error, format!("Lỗi mở profile: {err}"));
                }

                GuiEvent::ProfileStopped(id, Ok(_)) => {
                    self.busy_profiles.remove(&id);
                    self.push_toast(ToastKind::Info, "Đã đóng trình duyệt.");
                    self.spawn_refresh_profiles(ctx);
                }
                GuiEvent::ProfileStopped(id, Err(err)) => {
                    self.busy_profiles.remove(&id);
                    self.push_toast(ToastKind::Error, format!("Lỗi đóng profile: {err}"));
                }

                GuiEvent::ProfileCloned(src_id, Ok(view)) => {
                    self.cloning_profiles.remove(&src_id);
                    self.push_toast(
                        ToastKind::Success,
                        format!("Đã nhân bản thành \"{}\".", view.profile.name),
                    );
                    self.spawn_refresh_profiles(ctx);
                }
                GuiEvent::ProfileCloned(src_id, Err(err)) => {
                    self.cloning_profiles.remove(&src_id);
                    self.push_toast(ToastKind::Error, format!("Lỗi nhân bản: {err}"));
                }

                GuiEvent::ProfileDeleted(id, Ok(_)) => {
                    self.busy_profiles.remove(&id);
                    self.cloning_profiles.remove(&id);
                    cleanup_deleted_profile_state(
                        &id,
                        &mut self.profiles_ui,
                        &mut self.backup_ui,
                        &mut self.sync_ui,
                        &mut self.debug_prefs,
                    );
                    self.push_toast(ToastKind::Success, "Đã xóa profile.");
                    self.spawn_refresh_profiles(ctx);
                }
                GuiEvent::ProfileDeleted(_, Err(err)) => {
                    self.push_toast(ToastKind::Error, format!("Lỗi xóa profile: {err}"));
                }

                GuiEvent::BulkProfilesDone {
                    remove_selected_ids,
                    result: Ok((kind, msg)),
                } => {
                    self.bulk_busy = false;
                    for id in &remove_selected_ids {
                        cleanup_deleted_profile_state(
                            id,
                            &mut self.profiles_ui,
                            &mut self.backup_ui,
                            &mut self.sync_ui,
                            &mut self.debug_prefs,
                        );
                    }
                    self.push_toast(kind, msg);
                    self.spawn_refresh_profiles(ctx);
                }
                GuiEvent::BulkProfilesDone {
                    remove_selected_ids: _,
                    result: Err(err),
                } => {
                    self.bulk_busy = false;
                    self.push_toast(ToastKind::Error, format!("Thao tác hàng loạt lỗi: {err}"));
                    self.spawn_refresh_profiles(ctx);
                }

                GuiEvent::CookiesExported(profile_id, Ok(cookies)) => {
                    if let Some(modal) = self.profiles_ui.cookies_modal.as_mut() {
                        if modal.profile_id == profile_id {
                            modal.loading = false;
                            modal.cookie_count = cookies.len();
                            modal.json_text = serde_json::to_string_pretty(&cookies)
                                .unwrap_or_else(|_| "[]".to_string());
                        }
                    }
                }
                GuiEvent::CookiesExported(profile_id, Err(err)) => {
                    if let Some(modal) = self.profiles_ui.cookies_modal.as_mut() {
                        if modal.profile_id == profile_id {
                            modal.loading = false;
                            modal.error = Some(err.clone());
                        }
                    }
                    self.push_toast(ToastKind::Error, format!("Xuất cookies lỗi: {err}"));
                }

                GuiEvent::CookiesImported(profile_id, Ok(count)) => {
                    if let Some(modal) = self.profiles_ui.cookies_modal.as_mut() {
                        if modal.profile_id == profile_id {
                            modal.importing = false;
                            modal.cookie_count = count;
                            modal.error = None;
                        }
                    }
                    self.push_toast(
                        ToastKind::Success,
                        format!("Đã nhập {count} cookies vào profile."),
                    );
                }
                GuiEvent::CookiesImported(profile_id, Err(err)) => {
                    if let Some(modal) = self.profiles_ui.cookies_modal.as_mut() {
                        if modal.profile_id == profile_id {
                            modal.importing = false;
                            modal.error = Some(err.clone());
                        }
                    }
                    self.push_toast(ToastKind::Error, format!("Import cookies lỗi: {err}"));
                }

                GuiEvent::ProxiesAdded(Ok((kind, msg, clear_input))) => {
                    self.adding_proxies = false;
                    if clear_input {
                        self.proxies_ui.raw_input.clear();
                    }
                    self.push_toast(kind, msg);
                    self.spawn_refresh_proxies(ctx);
                }
                GuiEvent::ProxiesAdded(Err(err)) => {
                    self.adding_proxies = false;
                    self.push_toast(ToastKind::Error, format!("Thêm proxy lỗi: {err}"));
                }

                GuiEvent::ProxiesChecked(Ok(count)) => {
                    self.checking_proxies = false;
                    self.push_toast(
                        ToastKind::Success,
                        format!("Đã kiểm tra xong {count} proxy."),
                    );
                    self.spawn_refresh_proxies(ctx);
                    self.spawn_refresh_profiles(ctx);
                }
                GuiEvent::ProxiesChecked(Err(err)) => {
                    self.checking_proxies = false;
                    self.push_toast(ToastKind::Error, format!("Kiểm tra proxy lỗi: {err}"));
                }

                GuiEvent::ProxyDeleted(Ok(id)) => {
                    self.proxies_ui.selected_ids.remove(&id);
                    self.push_toast(ToastKind::Info, "Đã xóa proxy.");
                    self.spawn_refresh_proxies(ctx);
                    self.spawn_refresh_profiles(ctx);
                }
                GuiEvent::ProxyDeleted(Err(err)) => {
                    self.push_toast(ToastKind::Error, format!("Xóa proxy lỗi: {err}"));
                }

                GuiEvent::WindowsArranged(Ok(res)) => {
                    self.tiling_busy = false;
                    if let Some(warn) = res.warning {
                        self.push_toast(ToastKind::Warning, warn);
                    } else {
                        self.push_toast(
                            ToastKind::Success,
                            format!(
                                "Đã xếp lưới {} cửa sổ (thất bại: {}).",
                                res.arranged.len(),
                                res.failed.len()
                            ),
                        );
                    }
                }
                GuiEvent::WindowsArranged(Err(err)) => {
                    self.tiling_busy = false;
                    self.push_toast(ToastKind::Error, format!("Xếp lưới lỗi: {err}"));
                }

                GuiEvent::SyncStarted(Ok(status)) => {
                    self.sync_busy = false;
                    self.sync_status = status;
                    self.push_toast(
                        ToastKind::Success,
                        "Đã bắt đầu đồng bộ thao tác Master -> Slaves!",
                    );
                }
                GuiEvent::SyncStarted(Err(err)) => {
                    self.sync_busy = false;
                    self.push_toast(ToastKind::Error, format!("Không thể bắt đầu Sync: {err}"));
                }

                GuiEvent::SyncStopped(Ok(status)) => {
                    self.sync_busy = false;
                    self.sync_status = status;
                    self.push_toast(ToastKind::Info, "Đã dừng đồng bộ thao tác.");
                }
                GuiEvent::SyncStopped(Err(err)) => {
                    self.sync_busy = false;
                    self.push_toast(ToastKind::Error, format!("Lỗi dừng Sync: {err}"));
                }

                GuiEvent::SyncBroadcastDone(Ok(msg)) => {
                    self.sync_broadcast_busy = false;
                    self.push_toast(ToastKind::Success, msg);
                }
                GuiEvent::SyncBroadcastDone(Err(err)) => {
                    self.sync_broadcast_busy = false;
                    self.push_toast(ToastKind::Error, format!("Broadcast lỗi: {err}"));
                }

                GuiEvent::BackupCreated(Ok(info)) => {
                    self.creating_backup = false;
                    self.backup_ui.password.clear();
                    self.backup_ui.notes.clear();
                    self.push_toast(
                        ToastKind::Success,
                        format!(
                            "Đã tạo backup {} ({})",
                            info.filename,
                            theme::format_bytes(info.size_bytes)
                        ),
                    );
                    self.spawn_refresh_backups(ctx);
                }
                GuiEvent::BackupCreated(Err(err)) => {
                    self.creating_backup = false;
                    self.push_toast(ToastKind::Error, format!("Tạo backup thất bại: {err}"));
                }

                GuiEvent::BackupRestored(Ok(msg)) => {
                    self.restoring_backup = false;
                    self.backup_ui.restore_modal = None;
                    self.push_toast(ToastKind::Success, msg);
                    self.spawn_refresh_profiles(ctx);
                    self.spawn_refresh_proxies(ctx);
                    self.spawn_refresh_settings(ctx);
                    self.spawn_refresh_cores(ctx);
                    self.spawn_refresh_backups(ctx);
                }
                GuiEvent::BackupRestored(Err(err)) => {
                    self.restoring_backup = false;
                    if let Some(modal) = self.backup_ui.restore_modal.as_mut() {
                        modal.error = Some(err.clone());
                    }
                    self.push_toast(ToastKind::Error, format!("Khôi phục thất bại: {err}"));
                }

                GuiEvent::BackupDeleted(Ok(msg)) => {
                    self.push_toast(ToastKind::Info, msg);
                    self.spawn_refresh_backups(ctx);
                }
                GuiEvent::BackupDeleted(Err(err)) => {
                    self.push_toast(ToastKind::Error, format!("Xóa backup lỗi: {err}"));
                }
            }
        }
    }

    fn tick_background_polling(&mut self, ctx: &egui::Context) {
        let has_core_tasks = !self.pending_core_task_ids.is_empty();

        // Poll core download/install progress every 500ms while active
        if has_core_tasks && self.last_task_poll.elapsed() >= CORE_TASK_POLL_INTERVAL {
            self.last_task_poll = Instant::now();
            let pending: Vec<(EngineType, String)> = self
                .pending_core_task_ids
                .iter()
                .map(|(&e, id)| (e, id.clone()))
                .collect();
            for (engine, task_id) in pending {
                self.spawn_poll_core_task(ctx, engine, task_id);
            }
        }

        // Light background status refresh every ~2.5s
        if !self.bg_poll_inflight && self.last_bg_poll.elapsed() >= BG_POLL_INTERVAL {
            self.last_bg_poll = Instant::now();
            self.bg_poll_inflight = true;
            self.spawn_refresh_profiles(ctx);
            if self.sync_status.active || self.active_view == NavView::SyncTiler {
                self.spawn_refresh_sync_status(ctx);
            }
        }

        // Schedule repaint without spinning CPU
        if has_core_tasks || !self.toasts.is_empty() || self.sync_status.active {
            ctx.request_repaint_after(Duration::from_millis(500));
        } else {
            ctx.request_repaint_after(BG_POLL_INTERVAL);
        }
    }

    // ========================================================================
    // Sidebar & Topbar Rendering
    // ========================================================================

    fn render_sidebar(&mut self, ctx: &egui::Context) {
        let running_count = self.profiles.iter().filter(|p| p.running).count();
        let total_profiles = self.profiles.len();
        let total_proxies = self.proxies.len();
        let sync_active = self.sync_status.active;
        let has_core_update = self
            .cores
            .as_ref()
            .is_some_and(|c| c.camoucat.update_available || c.chromium.update_available);

        egui::SidePanel::left("camoufox_sidebar")
            .exact_width(204.0)
            .resizable(false)
            .frame(
                Frame::NONE
                    .fill(BG_PANEL)
                    .inner_margin(Margin::symmetric(12, 16)),
            )
            .show(ctx, |ui| {
                // Crisp 1px right divider line along sidebar edge
                let panel_rect = ui.max_rect().expand2(Vec2::new(12.0, 16.0));
                ui.painter().line_segment(
                    [
                        egui::pos2(panel_rect.right(), panel_rect.top()),
                        egui::pos2(panel_rect.right(), panel_rect.bottom()),
                    ],
                    Stroke::new(1.0_f32, STROKE_SUBTLE),
                );

                // Brand Header
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    if let Some(tex) = &self.logo_texture {
                        ui.add(
                            egui::Image::new(tex)
                                .fit_to_exact_size(Vec2::splat(32.0))
                                .corner_radius(CornerRadius::same(8)),
                        );
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(theme::bold_text("Camoufox", 14.5, TEXT_PRIMARY));
                        ui.label(
                            RichText::new("Browser Manager")
                                .size(10.5)
                                .color(TEXT_MUTED),
                        );
                    });
                });

                ui.add_space(18.0);

                // Friendly Everyday Vietnamese Navigation
                let nav_items: &[(NavView, &str)] = &[
                    (NavView::Profiles, "Hồ sơ"),
                    (NavView::Proxies, "Proxy"),
                    (NavView::SyncTiler, "Đồng bộ"),
                    (NavView::Cores, "Trình duyệt"),
                    (NavView::Backup, "Sao lưu"),
                    (NavView::McpDiag, "Cài đặt"),
                ];

                ui.spacing_mut().item_spacing.y = 4.0;
                for &(view, label) in nav_items {
                    let is_active = self.active_view == view;
                    let fill = if is_active {
                        BG_INDIGO_SOFT
                    } else {
                        Color32::TRANSPARENT
                    };
                    let text_col = if is_active {
                        TEXT_PRIMARY
                    } else {
                        TEXT_SECONDARY
                    };

                    let row_resp = Frame::NONE
                        .fill(fill)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(12, 9))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(theme::bold_text(label, 13.0, text_col));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| match view {
                                        NavView::Profiles => {
                                            ui.label(theme::mono_text(
                                                format!("{running_count}/{total_profiles}"),
                                                11.0,
                                                if running_count > 0 {
                                                    ACCENT_EMERALD
                                                } else {
                                                    TEXT_MUTED
                                                },
                                            ));
                                        }
                                        NavView::Proxies => {
                                            ui.label(theme::mono_text(
                                                total_proxies.to_string(),
                                                11.0,
                                                TEXT_MUTED,
                                            ));
                                        }
                                        NavView::SyncTiler if sync_active => {
                                            theme::dot_pill_badge(
                                                ui,
                                                "Đang chạy",
                                                ACCENT_EMERALD,
                                                ACCENT_EMERALD,
                                                BG_EMERALD_SOFT,
                                            );
                                        }
                                        NavView::Cores if has_core_update => {
                                            theme::pill_badge(ui, "Mới", ACCENT_CYAN, BG_CYAN_SOFT);
                                        }
                                        _ => {}
                                    },
                                );
                            });
                        })
                        .response;

                    if is_active {
                        let bar = egui::Rect::from_min_max(
                            egui::pos2(row_resp.rect.left() + 1.0, row_resp.rect.top() + 7.0),
                            egui::pos2(row_resp.rect.left() + 3.5, row_resp.rect.bottom() - 7.0),
                        );
                        ui.painter()
                            .rect_filled(bar, CornerRadius::same(2), ACCENT_INDIGO);
                    }

                    let interact = row_resp.interact(egui::Sense::click());
                    if interact.hovered() && !is_active {
                        ui.painter().rect_filled(
                            row_resp.rect,
                            CornerRadius::same(8),
                            Color32::from_rgba_unmultiplied(148, 163, 184, 14),
                        );
                    }
                    if interact.clicked() && self.active_view != view {
                        self.switch_view(ctx, view);
                    }
                }

                // Minimalist Bottom Footer Strip (zero heavy box clutter)
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    let web_url = format!("http://127.0.0.1:{}", self.port);
                    if ui
                        .add(
                            egui::Button::new(theme::bold_text("Mở bản Web ->", 11.5, ACCENT_CYAN))
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE),
                        )
                        .on_hover_text(&web_url)
                        .clicked()
                    {
                        ctx.open_url(egui::OpenUrl::new_tab(web_url));
                    }

                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let (dot_r, _) =
                            ui.allocate_exact_size(Vec2::splat(7.0), egui::Sense::hover());
                        ui.painter()
                            .circle_filled(dot_r.center(), 3.0, ACCENT_EMERALD);
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("Cổng {} · {}", self.port, self.host_de))
                                    .size(11.0)
                                    .color(TEXT_MUTED),
                            )
                            .truncate(),
                        );
                    });

                    theme::section_divider(ui);
                });
            });
    }

    fn render_topbar(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let title = self.active_view.page_title();
        let running_count = self.profiles.iter().filter(|p| p.running).count();
        let total_profiles = self.profiles.len();
        let live_proxies = self
            .proxies
            .iter()
            .filter(|px| px.status == ProxyStatus::Live)
            .count();

        // Single clean minimalist 48px header row with contextual primary action
        ui.horizontal(|ui| {
            ui.set_min_height(34.0);
            ui.label(theme::bold_text(title, 19.0, TEXT_PRIMARY));

            if self.active_view == NavView::Profiles {
                ui.add_space(10.0);
                ui.label(
                    RichText::new(format!(
                        "{total_profiles} hồ sơ · {running_count} đang mở · {live_proxies} proxy sống"
                    ))
                    .size(12.0)
                    .color(TEXT_MUTED),
                );
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;

                match self.active_view {
                    NavView::Profiles => {
                        if theme::primary_button(ui, "+ Tạo hồ sơ").clicked() {
                            self.open_create_profile_modal();
                        }
                    }
                    NavView::Proxies => {
                        let drawer_lbl = if self.proxies_ui.show_add_drawer {
                            "Ẩn ô thêm"
                        } else {
                            "+ Thêm Proxy"
                        };
                        if theme::primary_button(ui, drawer_lbl).clicked() {
                            self.proxies_ui.show_add_drawer = !self.proxies_ui.show_add_drawer;
                            self.proxies_ui.add_drawer_initialized = true;
                        }
                        let checking = self.checking_proxies;
                        ui.add_enabled_ui(!checking && !self.proxies.is_empty(), |ui| {
                            let lbl = if checking {
                                "Đang kiểm tra..."
                            } else {
                                "Kiểm tra tất cả"
                            };
                            if theme::secondary_button(ui, lbl).clicked() {
                                self.spawn_check_proxies(ctx, Vec::new());
                            }
                        });
                    }
                    NavView::Cores => {
                        let checking = self.checking_cores;
                        ui.add_enabled_ui(!checking, |ui| {
                            let lbl = if checking {
                                "Đang kiểm tra..."
                            } else {
                                "Kiểm tra cập nhật"
                            };
                            if theme::primary_button(ui, lbl).clicked() {
                                self.spawn_check_remote_cores(ctx);
                            }
                        });
                    }
                    NavView::SyncTiler | NavView::Backup | NavView::McpDiag => {}
                }

                if theme::ghost_button(ui, "Làm mới").clicked() {
                    let view = self.active_view;
                    self.spawn_refresh_view(ctx, view);
                }
            });
        });

        ui.add_space(6.0);
        theme::section_divider(ui);
    }
}

impl eframe::App for CamoufoxApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events(ctx);
        self.tick_background_polling(ctx);

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) && !ctx.memory(|m| m.any_popup_open()) {
            self.close_view_modals();
        }

        // Keyboard shortcuts: Ctrl+1..6 switch tabs, Ctrl+N opens Create Profile modal
        if !ctx.wants_keyboard_input() {
            let shortcut_action = ctx.input(|i| {
                if !i.modifiers.command {
                    return None;
                }
                if i.key_pressed(egui::Key::Num1) {
                    Some(Some(NavView::Profiles))
                } else if i.key_pressed(egui::Key::Num2) {
                    Some(Some(NavView::Proxies))
                } else if i.key_pressed(egui::Key::Num3) {
                    Some(Some(NavView::SyncTiler))
                } else if i.key_pressed(egui::Key::Num4) {
                    Some(Some(NavView::Cores))
                } else if i.key_pressed(egui::Key::Num5) {
                    Some(Some(NavView::Backup))
                } else if i.key_pressed(egui::Key::Num6) {
                    Some(Some(NavView::McpDiag))
                } else if i.key_pressed(egui::Key::N) {
                    Some(None)
                } else {
                    None
                }
            });
            match shortcut_action {
                Some(Some(view)) => self.switch_view(ctx, view),
                Some(None) if !self.has_busy_modal() && self.profiles_ui.editor.is_none() => {
                    self.switch_view(ctx, NavView::Profiles);
                    self.open_create_profile_modal();
                }
                _ => {}
            }
        }

        self.render_sidebar(ctx);

        egui::CentralPanel::default()
            .frame(
                Frame::NONE
                    .fill(BG_WINDOW)
                    .inner_margin(Margin::symmetric(18, 14)),
            )
            .show(ctx, |ui| {
                self.render_topbar(ctx, ui);

                match self.active_view {
                    NavView::Profiles => self.render_profiles_view(ctx, ui),
                    NavView::Proxies => self.render_proxies_view(ctx, ui),
                    NavView::SyncTiler => self.render_sync_tiler_view(ctx, ui),
                    NavView::Cores => self.render_cores_view(ctx, ui),
                    NavView::Backup => self.render_backup_view(ctx, ui),
                    NavView::McpDiag => self.render_mcp_diag_view(ctx, ui),
                }
            });

        theme::render_toasts(ctx, &mut self.toasts);
    }
}

/// Launch the Native Desktop GUI (`eframe` / `egui`) on the **main OS thread**
/// while the Axum Local API + HTTP MCP server runs concurrently on `rt_handle`.
pub fn launch_desktop_gui(
    state: Arc<AppState>,
    rt_handle: tokio::runtime::Handle,
    port: u16,
) -> AppResult<()> {
    launch_desktop_gui_with_options(state, rt_handle, port, None, None)
}

/// Launch the Native Desktop GUI with an optional startup warning toast (e.g. automatic port fallback).
pub fn launch_desktop_gui_with_warning(
    state: Arc<AppState>,
    rt_handle: tokio::runtime::Handle,
    port: u16,
    startup_warning: Option<String>,
) -> AppResult<()> {
    launch_desktop_gui_with_options(state, rt_handle, port, startup_warning, None)
}

/// Launch the Native Desktop GUI with optional startup warning toast and initial tab selection.
pub fn launch_desktop_gui_with_options(
    state: Arc<AppState>,
    rt_handle: tokio::runtime::Handle,
    port: u16,
    startup_warning: Option<String>,
    initial_tab: Option<NavView>,
) -> AppResult<()> {
    let icon = theme::load_window_icon()?;

    let viewport = egui::ViewportBuilder::default()
        .with_icon(Arc::new(icon))
        .with_app_id("camoufox-manager")
        .with_title("Camoufox Manager")
        .with_inner_size([1340.0, 760.0])
        .with_min_inner_size([1000.0, 620.0]);

    // Avoid Mesa EGL eglSwapBuffers VSync deadlock on Linux Wayland compositors (e.g., KDE KWin);
    // Wayland compositors pace presentation natively and `request_repaint_after` keeps idle CPU ~0%.
    let disable_wayland_vsync =
        cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some();

    let options = eframe::NativeOptions {
        viewport,
        vsync: !disable_wayland_vsync,
        ..Default::default()
    };

    eframe::run_native(
        "Camoufox Manager",
        options,
        Box::new(move |cc| {
            Ok(Box::new(CamoufoxApp::new(
                cc,
                state,
                rt_handle,
                port,
                startup_warning,
                initial_tab,
            )))
        }),
    )
    .map_err(|err| AppError::Internal(format!("desktop GUI terminated with error: {err}")))
}

fn has_busy_modal_state(profiles_ui: &profiles::ProfilesViewState, restoring_backup: bool) -> bool {
    profiles_ui.editor.as_ref().is_some_and(|m| m.saving)
        || profiles_ui
            .cookies_modal
            .as_ref()
            .is_some_and(|m| m.importing)
        || restoring_backup
}

fn close_non_busy_modals(
    profiles_ui: &mut profiles::ProfilesViewState,
    proxies_ui: &mut proxies::ProxiesViewState,
    cores_ui: &mut cores::CoresViewState,
    backup_ui: &mut backup::BackupViewState,
    restoring_backup: bool,
) {
    if !profiles_ui.editor.as_ref().is_some_and(|m| m.saving) {
        profiles_ui.editor = None;
    }
    if !profiles_ui
        .cookies_modal
        .as_ref()
        .is_some_and(|m| m.importing)
    {
        profiles_ui.cookies_modal = None;
    }
    profiles_ui.bulk_assign_modal = None;
    profiles_ui.delete_confirm = None;
    proxies_ui.delete_confirm = None;
    cores_ui.delete_confirm = None;
    if !restoring_backup {
        backup_ui.restore_modal = None;
    }
    backup_ui.delete_confirm_filename = None;
}

fn prune_profile_selections_and_modals(
    list: &[ProfileView],
    profiles_ui: &mut profiles::ProfilesViewState,
    backup_ui: &mut backup::BackupViewState,
    sync_ui: &mut sync_tiler::SyncTilerViewState,
    debug_prefs: &mut HashMap<String, bool>,
) {
    let valid_ids: HashSet<&str> = list.iter().map(|p| p.profile.id.as_str()).collect();
    let running_ids: HashSet<&str> = list
        .iter()
        .filter(|p| p.running)
        .map(|p| p.profile.id.as_str())
        .collect();
    let stopped_ids: HashSet<&str> = list
        .iter()
        .filter(|p| !p.running)
        .map(|p| p.profile.id.as_str())
        .collect();
    let debug_running_ids: HashSet<&str> = list
        .iter()
        .filter(|p| p.running && p.debug_enabled)
        .map(|p| p.profile.id.as_str())
        .collect();

    profiles_ui
        .selected_ids
        .retain(|id| valid_ids.contains(id.as_str()));
    backup_ui
        .selected_profile_ids
        .retain(|id| valid_ids.contains(id.as_str()));
    sync_ui
        .tiler_selected_ids
        .retain(|id| running_ids.contains(id.as_str()));
    sync_ui
        .launch_debug_selected_ids
        .retain(|id| stopped_ids.contains(id.as_str()));
    sync_ui
        .slave_ids
        .retain(|id| debug_running_ids.contains(id.as_str()));
    debug_prefs.retain(|id, _| valid_ids.contains(id.as_str()));

    if profiles_ui.editor.as_ref().is_some_and(|m| {
        !m.saving
            && m.editing_id
                .as_deref()
                .is_some_and(|id| !valid_ids.contains(id))
    }) {
        profiles_ui.editor = None;
    }
    if profiles_ui
        .cookies_modal
        .as_ref()
        .is_some_and(|m| !m.importing && !valid_ids.contains(m.profile_id.as_str()))
    {
        profiles_ui.cookies_modal = None;
    }
    if let Some(target) = profiles_ui.delete_confirm.as_mut() {
        let drop_target = match target {
            profiles::DeleteConfirmTarget::Single { id, .. } => !valid_ids.contains(id.as_str()),
            profiles::DeleteConfirmTarget::Bulk { ids } => {
                ids.retain(|id| valid_ids.contains(id.as_str()));
                ids.is_empty()
            }
        };
        if drop_target {
            profiles_ui.delete_confirm = None;
        }
    }
    if let Some(modal) = profiles_ui.bulk_assign_modal.as_mut() {
        let empty = match modal {
            profiles::BulkAssignModal::Proxy { ids, .. }
            | profiles::BulkAssignModal::Group { ids, .. } => {
                ids.retain(|id| valid_ids.contains(id.as_str()));
                ids.is_empty()
            }
        };
        if empty {
            profiles_ui.bulk_assign_modal = None;
        }
    }
}

fn cleanup_deleted_profile_state(
    deleted_id: &str,
    profiles_ui: &mut profiles::ProfilesViewState,
    backup_ui: &mut backup::BackupViewState,
    sync_ui: &mut sync_tiler::SyncTilerViewState,
    debug_prefs: &mut HashMap<String, bool>,
) {
    profiles_ui.selected_ids.remove(deleted_id);
    backup_ui.selected_profile_ids.remove(deleted_id);
    sync_ui.tiler_selected_ids.remove(deleted_id);
    sync_ui.launch_debug_selected_ids.remove(deleted_id);
    sync_ui.slave_ids.remove(deleted_id);
    debug_prefs.remove(deleted_id);

    if profiles_ui
        .editor
        .as_ref()
        .is_some_and(|m| m.editing_id.as_deref() == Some(deleted_id))
    {
        profiles_ui.editor = None;
    }
    if profiles_ui
        .cookies_modal
        .as_ref()
        .is_some_and(|m| m.profile_id == deleted_id)
    {
        profiles_ui.cookies_modal = None;
    }
    if let Some(target) = profiles_ui.delete_confirm.as_mut() {
        let drop_target = match target {
            profiles::DeleteConfirmTarget::Single { id, .. } => id == deleted_id,
            profiles::DeleteConfirmTarget::Bulk { ids } => {
                ids.retain(|id| id != deleted_id);
                ids.is_empty()
            }
        };
        if drop_target {
            profiles_ui.delete_confirm = None;
        }
    }
    if let Some(modal) = profiles_ui.bulk_assign_modal.as_mut() {
        let empty = match modal {
            profiles::BulkAssignModal::Proxy { ids, .. }
            | profiles::BulkAssignModal::Group { ids, .. } => {
                ids.retain(|id| id != deleted_id);
                ids.is_empty()
            }
        };
        if empty {
            profiles_ui.bulk_assign_modal = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fingerprint;
    use crate::models::{CorePolicy, OsTarget, Profile, RestoreMode};

    fn sample_profile_view(id: &str, running: bool, debug_enabled: bool) -> ProfileView {
        let fp = fingerprint::generate_fingerprint(EngineType::Camoucat, OsTarget::Windows, None);
        ProfileView {
            profile: Profile {
                id: id.to_string(),
                name: format!("Profile {id}"),
                engine: EngineType::Camoucat,
                os_target: OsTarget::Windows,
                proxy_id: None,
                group_name: String::new(),
                tags: Vec::new(),
                notes: String::new(),
                fingerprint: fp,
                core_policy: CorePolicy::Auto,
                pinned_core_version: None,
                user_data_rel_path: format!("profiles/{id}"),
                last_launched_at: None,
                created_at: "2026-01-01T00:00:00Z".to_string(),
                updated_at: "2026-01-01T00:00:00Z".to_string(),
            },
            running,
            pid: running.then_some(1234),
            relay_port: None,
            debug_port: (running && debug_enabled).then_some(9222),
            debug_enabled,
            effective_core_version: Some("159.0-beta.48".to_string()),
            proxy_summary: None,
        }
    }

    #[test]
    fn prune_profile_selections_clears_ghost_and_wrong_state_ids() {
        let list = vec![
            sample_profile_view("p-run-dbg", true, true),
            sample_profile_view("p-run-nodbg", true, false),
            sample_profile_view("p-stop", false, false),
        ];

        let mut profiles_ui = profiles::ProfilesViewState::default();
        let mut backup_ui = backup::BackupViewState::default();
        let mut sync_ui = sync_tiler::SyncTilerViewState::default();
        let mut debug_prefs = HashMap::new();

        for id in ["p-run-dbg", "p-run-nodbg", "p-stop", "p-deleted"] {
            profiles_ui.selected_ids.insert(id.to_string());
            backup_ui.selected_profile_ids.insert(id.to_string());
            sync_ui.tiler_selected_ids.insert(id.to_string());
            sync_ui.launch_debug_selected_ids.insert(id.to_string());
            sync_ui.slave_ids.insert(id.to_string());
            debug_prefs.insert(id.to_string(), true);
        }

        let deleted_view = sample_profile_view("p-deleted", false, false);
        profiles_ui.editor = Some(profiles::ProfileEditorModal::from_profile(
            &deleted_view,
            false,
        ));
        profiles_ui.cookies_modal = Some(profiles::CookiesModalState {
            profile_id: "p-deleted".to_string(),
            profile_name: "Deleted".to_string(),
            json_text: String::new(),
            cookie_count: 0,
            loading: false,
            importing: false,
            error: None,
        });

        prune_profile_selections_and_modals(
            &list,
            &mut profiles_ui,
            &mut backup_ui,
            &mut sync_ui,
            &mut debug_prefs,
        );

        assert!(!profiles_ui.selected_ids.contains("p-deleted"));
        assert_eq!(profiles_ui.selected_ids.len(), 3);
        assert!(!backup_ui.selected_profile_ids.contains("p-deleted"));
        assert_eq!(backup_ui.selected_profile_ids.len(), 3);
        assert!(!debug_prefs.contains_key("p-deleted"));

        assert!(sync_ui.tiler_selected_ids.contains("p-run-dbg"));
        assert!(sync_ui.tiler_selected_ids.contains("p-run-nodbg"));
        assert!(!sync_ui.tiler_selected_ids.contains("p-stop"));
        assert!(!sync_ui.tiler_selected_ids.contains("p-deleted"));

        assert!(sync_ui.launch_debug_selected_ids.contains("p-stop"));
        assert!(!sync_ui.launch_debug_selected_ids.contains("p-run-dbg"));
        assert!(!sync_ui.launch_debug_selected_ids.contains("p-deleted"));

        assert!(sync_ui.slave_ids.contains("p-run-dbg"));
        assert!(!sync_ui.slave_ids.contains("p-run-nodbg"));
        assert!(!sync_ui.slave_ids.contains("p-stop"));

        assert!(profiles_ui.editor.is_none());
        assert!(profiles_ui.cookies_modal.is_none());
    }

    #[test]
    fn close_non_busy_modals_preserves_mid_flight_operations_only() {
        let mut profiles_ui = profiles::ProfilesViewState::default();
        let mut proxies_ui = proxies::ProxiesViewState::default();
        let mut cores_ui = cores::CoresViewState::default();
        let mut backup_ui = backup::BackupViewState::default();

        // Busy saving editor, loading-only cookies modal (NOT busy), busy restore modal
        let mut editor = profiles::ProfileEditorModal::new_create(None);
        editor.saving = true;
        profiles_ui.editor = Some(editor);
        profiles_ui.cookies_modal = Some(profiles::CookiesModalState {
            profile_id: "p1".to_string(),
            profile_name: "P1".to_string(),
            json_text: String::new(),
            cookie_count: 0,
            loading: true,
            importing: false,
            error: None,
        });
        profiles_ui.delete_confirm = Some(profiles::DeleteConfirmTarget::Single {
            id: "p1".to_string(),
            name: "P1".to_string(),
        });
        backup_ui.restore_modal = Some(backup::RestoreModalState {
            filename: "b.cfbak".to_string(),
            encrypted: false,
            mode: RestoreMode::Merge,
            password: String::new(),
            confirmed: true,
            error: None,
        });

        assert!(has_busy_modal_state(&profiles_ui, true));
        close_non_busy_modals(
            &mut profiles_ui,
            &mut proxies_ui,
            &mut cores_ui,
            &mut backup_ui,
            true,
        );

        assert!(
            profiles_ui.editor.is_some(),
            "saving editor must not be closed mid-flight"
        );
        assert!(
            profiles_ui.cookies_modal.is_none(),
            "loading-only cookies modal must be closeable"
        );
        assert!(profiles_ui.delete_confirm.is_none());
        assert!(
            backup_ui.restore_modal.is_some(),
            "active restore modal must not be closed mid-flight"
        );

        // Once not busy, all modals close cleanly
        if let Some(ed) = profiles_ui.editor.as_mut() {
            ed.saving = false;
        }
        assert!(!has_busy_modal_state(&profiles_ui, false));
        close_non_busy_modals(
            &mut profiles_ui,
            &mut proxies_ui,
            &mut cores_ui,
            &mut backup_ui,
            false,
        );
        assert!(profiles_ui.editor.is_none());
        assert!(backup_ui.restore_modal.is_none());
    }

    #[test]
    fn nav_view_from_cli_arg_parses_all_six_tabs() {
        assert_eq!(NavView::from_cli_arg("profiles"), Some(NavView::Profiles));
        assert_eq!(NavView::from_cli_arg("PROXIES"), Some(NavView::Proxies));
        assert_eq!(NavView::from_cli_arg("sync"), Some(NavView::SyncTiler));
        assert_eq!(NavView::from_cli_arg("cores"), Some(NavView::Cores));
        assert_eq!(NavView::from_cli_arg("backup"), Some(NavView::Backup));
        assert_eq!(NavView::from_cli_arg("settings"), Some(NavView::McpDiag));
        assert_eq!(NavView::from_cli_arg("mcp"), Some(NavView::McpDiag));
        assert_eq!(NavView::from_cli_arg("unknown"), None);
    }
}
