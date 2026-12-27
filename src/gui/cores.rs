use std::sync::Arc;

use eframe::egui::{self, Color32, Vec2};

use crate::core_manager;
use crate::models::{
    ActivateCoreReq, CoreTaskState, CoreTaskStatus, EngineCoreStatus, EngineType, InstallCoreReq,
};

use super::theme::{
    self, ACCENT_AMBER, ACCENT_CYAN, ACCENT_EMERALD, ACCENT_INDIGO, ACCENT_ORANGE, ACCENT_ROSE,
    BG_CYAN_SOFT, BG_EMERALD_SOFT, BG_INDIGO_SOFT, BG_ORANGE_SOFT, BG_ROSE_SOFT, BG_SLATE_SOFT,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use super::{CamoufoxApp, GuiEvent};

#[derive(Debug, Clone)]
pub struct CoreDeleteConfirm {
    pub engine: EngineType,
    pub version: String,
}

#[derive(Debug)]
pub struct CoresViewState {
    pub camoucat_version_input: String,
    pub chromium_version_input: String,
    pub camoucat_smart_ua_sync: bool,
    pub chromium_smart_ua_sync: bool,
    pub delete_confirm: Option<CoreDeleteConfirm>,
}

impl Default for CoresViewState {
    fn default() -> Self {
        Self {
            camoucat_version_input: String::new(),
            chromium_version_input: String::new(),
            camoucat_smart_ua_sync: true,
            chromium_smart_ua_sync: true,
            delete_confirm: None,
        }
    }
}

impl CamoufoxApp {
    pub fn render_cores_view(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        // Top Toolbar: Global Auto-Update toggle + Check Updates button
        theme::card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let mut auto_update = self.settings.auto_update_cores;
                let saving = self.saving_settings;
                let toggle_changed = ui
                    .add_enabled_ui(!saving, |ui| {
                        ui.checkbox(
                            &mut auto_update,
                            "Tự động cập nhật Core (Auto-Update) — giữ nguyên phần cứng nhờ Smart UA Sync",
                        )
                        .changed()
                    })
                    .inner;
                if toggle_changed {
                    let mut updated = self.settings.clone();
                    updated.auto_update_cores = auto_update;
                    self.spawn_save_settings(ctx, updated, false);
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let checking = self.checking_cores;
                    ui.add_enabled_ui(!checking, |ui| {
                        let lbl = if checking {
                            "Đang kiểm tra GitHub..."
                        } else {
                            "Kiểm tra cập nhật (Check Updates)"
                        };
                        if theme::primary_button(ui, lbl).clicked() {
                            self.spawn_check_remote_cores(ctx);
                        }
                    });
                });
            });

            if let Some(last_checked) = self
                .cores
                .as_ref()
                .and_then(|c| c.last_checked_at.as_deref())
            {
                ui.label(theme::muted_text(
                    format!(
                        "Lần kiểm tra gần nhất: {}",
                        theme::format_short_datetime(last_checked)
                    ),
                    11.5,
                ));
            }
        });

        ui.add_space(12.0);

        let camoucat_status = self.cores.as_ref().map(|c| c.camoucat.clone());
        let chromium_status = self.cores.as_ref().map(|c| c.chromium.clone());
        let camoucat_task = self.active_core_tasks.get(&EngineType::Camoucat).cloned();
        let chromium_task = self.active_core_tasks.get(&EngineType::Chromium).cloned();

        let wide = ui.available_width() >= 900.0;
        egui::ScrollArea::vertical()
            .id_salt("cores_view_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if wide {
                    ui.columns(2, |cols| {
                        self.render_engine_core_card(
                            ctx,
                            &mut cols[0],
                            EngineType::Camoucat,
                            camoucat_status.as_ref(),
                            camoucat_task.as_ref(),
                        );
                        self.render_engine_core_card(
                            ctx,
                            &mut cols[1],
                            EngineType::Chromium,
                            chromium_status.as_ref(),
                            chromium_task.as_ref(),
                        );
                    });
                } else {
                    self.render_engine_core_card(
                        ctx,
                        ui,
                        EngineType::Camoucat,
                        camoucat_status.as_ref(),
                        camoucat_task.as_ref(),
                    );
                    ui.add_space(12.0);
                    self.render_engine_core_card(
                        ctx,
                        ui,
                        EngineType::Chromium,
                        chromium_status.as_ref(),
                        chromium_task.as_ref(),
                    );
                }
            });

        self.render_core_delete_confirm_modal(ctx);
    }

    fn render_engine_core_card(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        engine: EngineType,
        status: Option<&EngineCoreStatus>,
        task: Option<&CoreTaskStatus>,
    ) {
        let (title, subtitle, accent, soft_bg) = match engine {
            EngineType::Camoucat => (
                "Camoucat (Firefox)",
                "Nhân Camoufox / Camoucat chống phát hiện Fingerprint thuần C++",
                ACCENT_ORANGE,
                BG_ORANGE_SOFT,
            ),
            EngineType::Chromium => (
                "fingerprint-chromium (Chrome)",
                "Nhân Chromium (adryfish) hỗ trợ seed fingerprint & Local Proxy Relay",
                ACCENT_CYAN,
                BG_CYAN_SOFT,
            ),
        };

        let mut trigger_install: Option<Option<String>> = None;
        let mut trigger_activate: Option<(String, bool)> = None;
        let mut trigger_remove: Option<String> = None;

        let task_running = self.starting_core_installs.contains(&engine)
            || self.pending_core_task_ids.contains_key(&engine)
            || task.is_some_and(|t| {
                !matches!(t.state, CoreTaskState::Completed | CoreTaskState::Failed)
            });
        let activating = self.activating_cores.contains(&engine);

        theme::card(ui, |ui| {
            // Header: title + badges on row 1, subtitle cleanly underneath (no RTL overlap)
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::bold_text(title, 15.0, accent));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(st) = status {
                        if st.update_available {
                            theme::pill_badge(ui, "Có bản mới", ACCENT_CYAN, BG_CYAN_SOFT);
                        }
                        if let Some(active_ver) = &st.active_version {
                            theme::dot_pill_badge(
                                ui,
                                active_ver,
                                ACCENT_EMERALD,
                                ACCENT_EMERALD,
                                BG_EMERALD_SOFT,
                            );
                        } else {
                            theme::pill_badge(ui, "Chưa kích hoạt", TEXT_SECONDARY, BG_SLATE_SOFT);
                        }
                    }
                });
            });
            ui.label(theme::muted_text(subtitle, 12.0));

            ui.add_space(10.0);

            // Version summary strip
            theme::subpanel_frame().show(ui, |ui| {
                ui.columns(2, |cols| {
                    cols[0].vertical(|ui| {
                        ui.label(theme::muted_text("Phiên bản đang dùng (Active)", 11.0));
                        let active_str = status
                            .and_then(|s| s.active_version.as_deref())
                            .unwrap_or("—");
                        ui.label(theme::mono_text(active_str, 13.0, TEXT_PRIMARY));
                    });
                    cols[1].vertical(|ui| {
                        ui.label(theme::muted_text("Bản mới nhất trên GitHub", 11.0));
                        let remote_str = status
                            .and_then(|s| s.latest_remote.as_ref())
                            .map(|r| {
                                if r.size_bytes > 0 {
                                    format!("{} ({})", r.version, theme::format_bytes(r.size_bytes))
                                } else {
                                    r.version.clone()
                                }
                            })
                            .unwrap_or_else(|| "Chưa kiểm tra".to_string());
                        ui.label(theme::mono_text(remote_str, 13.0, accent));
                    });
                });
            });

            ui.add_space(10.0);

            // Version input + Install/Update button
            let ver_input = match engine {
                EngineType::Camoucat => &mut self.cores_ui.camoucat_version_input,
                EngineType::Chromium => &mut self.cores_ui.chromium_version_input,
            };
            ui.horizontal(|ui| {
                let input_w = (ui.available_width() - 165.0).max(140.0);
                ui.add(
                    egui::TextEdit::singleline(ver_input)
                        .desired_width(input_w)
                        .hint_text("Phiên bản (để trống = mới nhất)"),
                );
                ui.add_enabled_ui(!task_running, |ui| {
                    let lbl = if task_running {
                        "Đang cài..."
                    } else {
                        "Cài đặt / Cập nhật"
                    };
                    if theme::primary_button(ui, lbl).clicked() {
                        let trimmed = ver_input.trim().to_string();
                        trigger_install = Some(if trimmed.is_empty() {
                            None
                        } else {
                            Some(trimmed)
                        });
                    }
                });
            });

            // Live Progress Bar if task exists
            if let Some(t) = task {
                ui.add_space(8.0);
                theme::subpanel_frame().show(ui, |ui| {
                    let state_label = match t.state {
                        CoreTaskState::Pending => "Đang khởi tạo...",
                        CoreTaskState::Downloading => "Đang tải xuống...",
                        CoreTaskState::Verifying => "Đang xác thực SHA-256...",
                        CoreTaskState::Extracting => "Đang giải nén...",
                        CoreTaskState::Activating => "Đang kích hoạt...",
                        CoreTaskState::Completed => "Hoàn tất!",
                        CoreTaskState::Failed => "Thất bại",
                    };
                    ui.horizontal(|ui| {
                        ui.label(theme::bold_text(
                            format!("{} ({})", state_label, t.version),
                            12.0,
                            if t.state == CoreTaskState::Failed {
                                ACCENT_ROSE
                            } else {
                                accent
                            },
                        ));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(theme::mono_text(
                                format!("{:.0}%", t.progress_pct.clamp(0.0, 100.0)),
                                12.0,
                                TEXT_PRIMARY,
                            ));
                        });
                    });

                    let frac = (t.progress_pct / 100.0).clamp(0.0, 1.0);
                    let bar = egui::ProgressBar::new(frac)
                        .fill(if t.state == CoreTaskState::Failed {
                            ACCENT_ROSE
                        } else if t.state == CoreTaskState::Completed {
                            ACCENT_EMERALD
                        } else {
                            accent
                        })
                        .desired_height(10.0)
                        .animate(task_running);
                    ui.add(bar);

                    let bytes_txt = match t.total_bytes {
                        Some(total) if total > 0 => format!(
                            "{} / {}",
                            theme::format_bytes(t.downloaded_bytes),
                            theme::format_bytes(total)
                        ),
                        _ if t.downloaded_bytes > 0 => theme::format_bytes(t.downloaded_bytes),
                        _ => String::new(),
                    };
                    let meta_line = if !bytes_txt.is_empty() && !t.message.is_empty() {
                        format!("{bytes_txt} · {}", t.message)
                    } else if !t.message.is_empty() {
                        t.message.clone()
                    } else {
                        bytes_txt
                    };
                    if !meta_line.is_empty() {
                        ui.label(theme::mono_text(meta_line, 11.0, TEXT_SECONDARY));
                    }
                    if let Some(err) = &t.error {
                        ui.add_space(4.0);
                        theme::alert_banner(ui, err, ACCENT_ROSE, BG_ROSE_SOFT, ACCENT_ROSE);
                    }
                });
            }

            ui.add_space(8.0);

            // Smart UA Sync checkbox
            let smart_ua = match engine {
                EngineType::Camoucat => &mut self.cores_ui.camoucat_smart_ua_sync,
                EngineType::Chromium => &mut self.cores_ui.chromium_smart_ua_sync,
            };
            ui.checkbox(
                smart_ua,
                "Smart UA Sync — tự động cập nhật UA của các Profile chế độ Auto khi kích hoạt",
            );
            let smart_ua_val = *smart_ua;

            ui.add_space(8.0);
            ui.label(theme::bold_text(
                "Các phiên bản đã cài đặt",
                12.5,
                TEXT_PRIMARY,
            ));

            // Installed versions list
            theme::subpanel_frame().show(ui, |ui| {
                let installed = status.map(|s| s.installed.as_slice()).unwrap_or(&[]);
                if installed.is_empty() {
                    ui.label(theme::muted_text(
                        "Chưa có phiên bản nào được cài đặt. Nhấn \"Cài đặt / Cập nhật\" ở trên.",
                        12.0,
                    ));
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt(format!("core_versions_scroll_{engine}"))
                        .max_height(240.0)
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 6.0;
                            for item in installed {
                                egui::Frame::NONE
                                    .fill(if item.is_active {
                                        BG_EMERALD_SOFT
                                    } else {
                                        Color32::from_rgb(20, 29, 46)
                                    })
                                    .stroke(egui::Stroke::new(
                                        1.0_f32,
                                        if item.is_active {
                                            ACCENT_EMERALD.linear_multiply(0.5)
                                        } else {
                                            theme::STROKE_SUBTLE
                                        },
                                    ))
                                    .corner_radius(egui::CornerRadius::same(7))
                                    .inner_margin(egui::Margin::symmetric(10, 7))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.vertical(|ui| {
                                                ui.horizontal(|ui| {
                                                    ui.label(theme::mono_text(
                                                        &item.version,
                                                        13.0,
                                                        TEXT_PRIMARY,
                                                    ));
                                                    if item.is_active {
                                                        theme::pill_badge(
                                                            ui,
                                                            "Active",
                                                            ACCENT_EMERALD,
                                                            BG_EMERALD_SOFT,
                                                        );
                                                    }
                                                    if !item.channel.is_empty() {
                                                        theme::pill_badge(
                                                            ui,
                                                            &item.channel,
                                                            accent,
                                                            soft_bg,
                                                        );
                                                    }
                                                });
                                                let meta = format!(
                                                    "{} · Cài lúc: {}",
                                                    if item.size_bytes > 0 {
                                                        theme::format_bytes(item.size_bytes)
                                                    } else {
                                                        "System cache".to_string()
                                                    },
                                                    theme::format_short_datetime(
                                                        &item.installed_at
                                                    )
                                                );
                                                ui.label(theme::muted_text(meta, 11.0));
                                            });

                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    let can_delete = !item.is_active;
                                                    ui.add_enabled_ui(can_delete, |ui| {
                                                        let del_resp = theme::compact_button(
                                                            ui,
                                                            "Xóa",
                                                            BG_ROSE_SOFT,
                                                            ACCENT_ROSE,
                                                        )
                                                        .on_disabled_hover_text(
                                                            "Không thể xóa phiên bản đang kích hoạt",
                                                        );
                                                        if del_resp.clicked() {
                                                            trigger_remove =
                                                                Some(item.version.clone());
                                                        }
                                                    });
                                                    if !item.is_active {
                                                        ui.add_enabled_ui(!activating, |ui| {
                                                            if theme::compact_button(
                                                                ui,
                                                                if activating {
                                                                    "..."
                                                                } else {
                                                                    "Kích hoạt"
                                                                },
                                                                BG_INDIGO_SOFT,
                                                                ACCENT_INDIGO,
                                                            )
                                                            .clicked()
                                                            {
                                                                trigger_activate = Some((
                                                                    item.version.clone(),
                                                                    smart_ua_val,
                                                                ));
                                                            }
                                                        });
                                                    }
                                                },
                                            );
                                        });
                                    });
                            }
                        });
                }
            });

            let _ = (ACCENT_AMBER, TEXT_MUTED, Vec2::ZERO);
        });

        if let Some(version_opt) = trigger_install {
            self.spawn_install_core(ctx, engine, version_opt);
        }
        if let Some((version, upgrade_auto)) = trigger_activate {
            self.spawn_activate_core(ctx, engine, version, upgrade_auto);
        }
        if let Some(version) = trigger_remove {
            self.cores_ui.delete_confirm = Some(CoreDeleteConfirm { engine, version });
        }
    }

    fn render_core_delete_confirm_modal(&mut self, ctx: &egui::Context) {
        let Some(target) = self.cores_ui.delete_confirm.take() else {
            return;
        };

        let mut keep_open = true;
        let mut close_clicked = false;
        let mut confirmed = false;

        egui::Window::new("Xác nhận xóa Browser Core")
            .id(egui::Id::new("core_delete_confirm_modal"))
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                theme::alert_banner(
                    ui,
                    &format!(
                        "Bạn có chắc muốn xóa vĩnh viễn nhân {} phiên bản \"{}\"? Các profile đang Pin phiên bản này sẽ không thể khởi chạy cho tới khi cài lại.",
                        target.engine, target.version
                    ),
                    ACCENT_ROSE,
                    BG_ROSE_SOFT,
                    ACCENT_ROSE,
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::danger_button(ui, "Xóa Core").clicked() {
                            confirmed = true;
                            close_clicked = true;
                        }
                        if theme::ghost_button(ui, "Hủy").clicked() {
                            close_clicked = true;
                        }
                    });
                });
            });

        if close_clicked {
            keep_open = false;
        }
        if confirmed {
            self.spawn_remove_core(ctx, target.engine, target.version);
        } else if keep_open {
            self.cores_ui.delete_confirm = Some(target);
        }
    }

    fn spawn_check_remote_cores(&mut self, ctx: &egui::Context) {
        self.checking_cores = true;
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = core_manager::check_remote_releases(&state)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::CoreChecked(res));
            ctx_clone.request_repaint();
        });
    }

    fn spawn_install_core(
        &mut self,
        ctx: &egui::Context,
        engine: EngineType,
        version: Option<String>,
    ) {
        if !self.starting_core_installs.insert(engine) {
            return;
        }
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        let req = InstallCoreReq {
            engine,
            version,
            activate: true,
        };
        self.rt.spawn(async move {
            let res = core_manager::start_install_core(state, req)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::CoreInstallStarted(engine, res));
            ctx_clone.request_repaint();
        });
    }

    fn spawn_activate_core(
        &mut self,
        ctx: &egui::Context,
        engine: EngineType,
        version: String,
        upgrade_auto_profiles: bool,
    ) {
        if !self.activating_cores.insert(engine) {
            return;
        }
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let ver_clone = version.clone();
            let res = tokio::task::spawn_blocking(move || {
                let req = ActivateCoreReq {
                    engine,
                    version: ver_clone,
                    upgrade_auto_profiles,
                };
                core_manager::activate_core(&state, req)
            })
            .await
            .map_err(|e| format!("task join error: {e}"))
            .and_then(|r| r.map_err(|e| e.to_string()))
            .map(|upgraded| (engine, version, upgraded));
            let _ = tx.send(GuiEvent::CoreActivated(engine, res));
            ctx_clone.request_repaint();
        });
    }

    fn spawn_remove_core(&self, ctx: &egui::Context, engine: EngineType, version: String) {
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = core_manager::remove_core(&state, engine, &version)
                .await
                .map(|()| (engine, version))
                .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::CoreRemoved(res));
            ctx_clone.request_repaint();
        });
    }
}
