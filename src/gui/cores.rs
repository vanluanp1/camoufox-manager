use std::sync::Arc;

use eframe::egui::{self, Color32, Vec2};

use crate::core_manager;
use crate::models::{
    ActivateCoreReq, CoreTaskState, CoreTaskStatus, EngineCoreStatus, EngineType, InstallCoreReq,
};

use super::theme::{
    self, ACCENT_AMBER, ACCENT_CYAN, ACCENT_EMERALD, ACCENT_INDIGO, ACCENT_ORANGE, ACCENT_ROSE,
    BG_AMBER_SOFT, BG_CYAN_SOFT, BG_EMERALD_SOFT, BG_INDIGO_SOFT, BG_ORANGE_SOFT, BG_ROSE_SOFT,
    BG_SLATE_SOFT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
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
    pub show_camoucat_manual: bool,
    pub show_chromium_manual: bool,
    pub camoucat_smart_ua_sync: bool,
    pub chromium_smart_ua_sync: bool,
    pub delete_confirm: Option<CoreDeleteConfirm>,
}

impl Default for CoresViewState {
    fn default() -> Self {
        Self {
            camoucat_version_input: String::new(),
            chromium_version_input: String::new(),
            show_camoucat_manual: false,
            show_chromium_manual: false,
            camoucat_smart_ua_sync: true,
            chromium_smart_ua_sync: true,
            delete_confirm: None,
        }
    }
}

impl CamoufoxApp {
    pub fn render_cores_view(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        // Clean slim Auto-Update strip (Kiểm tra cập nhật button lives cleanly in Topbar)
        egui::Frame::NONE
            .fill(theme::BG_CARD)
            .stroke(egui::Stroke::new(1.0_f32, theme::STROKE_SUBTLE))
            .corner_radius(egui::CornerRadius::same(10))
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    let mut auto_update = self.settings.auto_update_cores;
                    let saving = self.saving_settings;
                    let toggle_changed = ui
                        .add_enabled_ui(!saving, |ui| {
                            ui.checkbox(&mut auto_update, "Tự động cập nhật nhân trình duyệt mới")
                                .changed()
                        })
                        .inner;
                    if toggle_changed {
                        let mut updated = self.settings.clone();
                        updated.auto_update_cores = auto_update;
                        self.spawn_save_settings(ctx, updated, false);
                    }

                    if let Some(last_checked) = self
                        .cores
                        .as_ref()
                        .and_then(|c| c.last_checked_at.as_deref())
                    {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(theme::muted_text(
                                format!(
                                    "Kiểm tra gần nhất: {}",
                                    theme::format_short_datetime(last_checked)
                                ),
                                11.5,
                            ));
                        });
                    }
                });
            });

        ui.add_space(14.0);

        let camoucat_status = self.cores.as_ref().map(|c| c.camoucat.clone());
        let chromium_status = self.cores.as_ref().map(|c| c.chromium.clone());
        let camoucat_task = self.active_core_tasks.get(&EngineType::Camoucat).cloned();
        let chromium_task = self.active_core_tasks.get(&EngineType::Chromium).cloned();

        egui::ScrollArea::vertical()
            .id_salt("cores_view_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                theme::responsive_two_col_mut(
                    ui,
                    16.0,
                    960.0,
                    0.5,
                    self,
                    |app, ui| {
                        app.render_engine_core_card(
                            ctx,
                            ui,
                            EngineType::Camoucat,
                            camoucat_status.as_ref(),
                            camoucat_task.as_ref(),
                        );
                    },
                    |app, ui| {
                        app.render_engine_core_card(
                            ctx,
                            ui,
                            EngineType::Chromium,
                            chromium_status.as_ref(),
                            chromium_task.as_ref(),
                        );
                    },
                );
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
        let (title, accent, soft_bg) = match engine {
            EngineType::Camoucat => ("Firefox — Camoucat", ACCENT_ORANGE, BG_ORANGE_SOFT),
            EngineType::Chromium => ("Chrome — Chromium", ACCENT_CYAN, BG_CYAN_SOFT),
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
            // Card Header: Clean Title + Status pill on sub-row if needed (never clips or overlaps!)
            ui.horizontal(|ui| {
                ui.label(theme::bold_text(title, 15.5, accent));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(st) = status {
                        if st.update_available {
                            theme::dot_pill_badge(
                                ui,
                                "Có bản mới",
                                ACCENT_AMBER,
                                ACCENT_AMBER,
                                BG_AMBER_SOFT,
                            );
                        } else if st.active_version.is_some() {
                            theme::dot_pill_badge(
                                ui,
                                "Đã mới nhất",
                                ACCENT_EMERALD,
                                ACCENT_EMERALD,
                                BG_EMERALD_SOFT,
                            );
                        } else {
                            theme::pill_badge(ui, "Chưa cài đặt", TEXT_MUTED, BG_SLATE_SOFT);
                        }
                    }
                });
            });

            ui.add_space(12.0);

            // Clean Borderless Version Readout (zero nested borders!)
            let active_ver_opt = status.and_then(|s| s.active_version.as_deref());
            let remote_info = status.and_then(|s| s.latest_remote.as_ref());
            let update_avail = status.is_some_and(|s| s.update_available);

            theme::inset_row_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;

                ui.horizontal(|ui| {
                    ui.label(theme::muted_text("Đang dùng:", 12.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(theme::mono_text(
                                active_ver_opt.unwrap_or("Chưa cài đặt"),
                                13.5,
                                TEXT_PRIMARY,
                            ))
                            .truncate(),
                        );
                    });
                });

                ui.horizontal(|ui| {
                    ui.label(theme::muted_text("Bản mới nhất:", 12.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let remote_str = remote_info
                            .map(|r| {
                                if r.size_bytes > 0 {
                                    format!("{} · {}", r.version, theme::format_bytes(r.size_bytes))
                                } else {
                                    r.version.clone()
                                }
                            })
                            .unwrap_or_else(|| "Chưa kiểm tra".to_string());
                        ui.add(
                            egui::Label::new(theme::mono_text(remote_str, 12.5, accent)).truncate(),
                        );
                    });
                });
            });

            ui.add_space(12.0);

            // Primary Action Row (hides empty manual version box unless user clicks "Chọn bản khác")
            let show_manual = match engine {
                EngineType::Camoucat => &mut self.cores_ui.show_camoucat_manual,
                EngineType::Chromium => &mut self.cores_ui.show_chromium_manual,
            };
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                if update_avail || active_ver_opt.is_none() {
                    let cta = if task_running {
                        "Đang tải & cài đặt...".to_string()
                    } else if let Some(r) = remote_info {
                        format!("Cập nhật lên {}", r.version)
                    } else {
                        "Cài bản mới nhất".to_string()
                    };
                    ui.add_enabled_ui(!task_running, |ui| {
                        if theme::primary_button(ui, &cta).clicked() {
                            trigger_install = Some(None);
                        }
                    });
                    let toggle_lbl = if *show_manual {
                        "Ẩn chọn bản"
                    } else {
                        "Chọn bản khác"
                    };
                    if theme::ghost_button(ui, toggle_lbl).clicked() {
                        *show_manual = !*show_manual;
                    }
                } else {
                    let toggle_lbl = if *show_manual {
                        "Ẩn cài đặt thủ công"
                    } else {
                        "Cài lại / Chọn bản khác"
                    };
                    if theme::secondary_button(ui, toggle_lbl).clicked() {
                        *show_manual = !*show_manual;
                    }
                }
            });

            if *show_manual {
                ui.add_space(8.0);
                let ver_input = match engine {
                    EngineType::Camoucat => &mut self.cores_ui.camoucat_version_input,
                    EngineType::Chromium => &mut self.cores_ui.chromium_version_input,
                };
                ui.horizontal(|ui| {
                    let input_w = (ui.available_width() - 108.0).clamp(110.0, 320.0);
                    ui.add(
                        egui::TextEdit::singleline(ver_input)
                            .desired_width(input_w)
                            .hint_text("Để trống = bản mới nhất"),
                    );
                    ui.add_enabled_ui(!task_running, |ui| {
                        let lbl = if task_running {
                            "Đang cài..."
                        } else {
                            "Tải & Cài"
                        };
                        if theme::primary_button(ui, lbl).clicked() {
                            let trimmed = ver_input.trim().to_string();
                            trigger_install = Some((!trimmed.is_empty()).then_some(trimmed));
                        }
                    });
                });
            }

            // Live Progress Bar when task exists
            if let Some(t) = task {
                ui.add_space(10.0);
                theme::inset_row_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    let state_label = match t.state {
                        CoreTaskState::Pending => "Đang chuẩn bị...",
                        CoreTaskState::Downloading => "Đang tải xuống...",
                        CoreTaskState::Verifying => "Đang kiểm tra toàn vẹn...",
                        CoreTaskState::Extracting => "Đang giải nén...",
                        CoreTaskState::Activating => "Đang kích hoạt...",
                        CoreTaskState::Completed => "Hoàn tất!",
                        CoreTaskState::Failed => "Cài đặt thất bại",
                    };
                    ui.horizontal(|ui| {
                        ui.label(theme::bold_text(
                            format!("{state_label} ({})", t.version),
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
                        .desired_height(8.0)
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
                    if !bytes_txt.is_empty() {
                        ui.label(theme::mono_text(bytes_txt, 11.0, TEXT_MUTED));
                    }
                    if let Some(err) = &t.error {
                        ui.add_space(4.0);
                        theme::alert_banner(ui, err, ACCENT_ROSE, BG_ROSE_SOFT, ACCENT_ROSE);
                    }
                });
            }

            ui.add_space(10.0);

            // Friendly Smart UA Sync toggle
            let smart_ua = match engine {
                EngineType::Camoucat => &mut self.cores_ui.camoucat_smart_ua_sync,
                EngineType::Chromium => &mut self.cores_ui.chromium_smart_ua_sync,
            };
            ui.checkbox(smart_ua, "Tự nâng User-Agent khi đổi nhân");
            let smart_ua_val = *smart_ua;

            ui.add_space(8.0);
            theme::section_divider(ui);

            ui.label(theme::bold_text(
                "Các phiên bản đã cài",
                12.5,
                TEXT_SECONDARY,
            ));
            ui.add_space(6.0);

            let installed = status.map(|s| s.installed.as_slice()).unwrap_or(&[]);
            if installed.is_empty() {
                ui.label(theme::muted_text(
                    "Chưa có phiên bản nào được cài đặt.",
                    12.0,
                ));
            } else {
                egui::ScrollArea::vertical()
                    .id_salt(format!("core_versions_scroll_{engine}"))
                    .max_height(240.0)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        for item in installed {
                            let row_fill = if item.is_active {
                                BG_EMERALD_SOFT
                            } else {
                                theme::BG_CARD_HOVER
                            };
                            egui::Frame::NONE
                                .fill(row_fill)
                                .stroke(egui::Stroke::NONE)
                                .corner_radius(egui::CornerRadius::same(8))
                                .inner_margin(egui::Margin::symmetric(12, 8))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            egui::Label::new(theme::mono_text(
                                                &item.version,
                                                12.5,
                                                TEXT_PRIMARY,
                                            ))
                                            .truncate(),
                                        )
                                        .on_hover_text(&item.version);

                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if item.is_active {
                                                    theme::pill_badge(
                                                        ui,
                                                        "Đang dùng",
                                                        ACCENT_EMERALD,
                                                        BG_EMERALD_SOFT,
                                                    );
                                                } else {
                                                    if theme::row_ghost_button(
                                                        ui,
                                                        "Xóa",
                                                        Color32::from_rgb(235, 110, 130),
                                                    )
                                                    .clicked()
                                                    {
                                                        trigger_remove = Some(item.version.clone());
                                                    }
                                                    ui.add_enabled_ui(!activating, |ui| {
                                                        if theme::compact_button(
                                                            ui,
                                                            if activating {
                                                                "..."
                                                            } else {
                                                                "Dùng bản này"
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

                                    let size_txt = if item.size_bytes > 0 {
                                        theme::format_bytes(item.size_bytes)
                                    } else {
                                        "Bản hệ thống".to_string()
                                    };
                                    ui.label(theme::muted_text(
                                        format!(
                                            "{size_txt} · {}",
                                            theme::format_short_datetime(&item.installed_at)
                                        ),
                                        11.0,
                                    ));
                                });
                        }
                    });
            }

            let _ = soft_bg;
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

    pub(crate) fn spawn_check_remote_cores(&mut self, ctx: &egui::Context) {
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
