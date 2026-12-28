use std::collections::HashSet;
use std::sync::Arc;

use eframe::egui::{self, CornerRadius, Frame, Margin, RichText, Stroke, Vec2};

use crate::models::{
    AppSettings, ArrangeWindowsReq, BulkProfileAction, BulkProfileReq, EngineType, ProfileView,
    SyncStartReq,
};
use crate::synchronizer;
use crate::window_tiler;

use super::theme::{
    self, ACCENT_AMBER, ACCENT_CYAN, ACCENT_EMERALD, ACCENT_INDIGO, ACCENT_ORANGE, ACCENT_ROSE,
    BG_AMBER_SOFT, BG_CYAN_SOFT, BG_EMERALD_SOFT, BG_INDIGO_SOFT, BG_INPUT, BG_ORANGE_SOFT,
    BG_ROSE_SOFT, BG_SLATE_SOFT, STROKE_SUBTLE, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use super::{CamoufoxApp, GuiEvent};

#[derive(Debug)]
pub struct SyncTilerViewState {
    // Window Tiler controls
    pub selected_monitor_id: String, // "" = primary/default
    pub cols: u32,                   // 0 = Auto
    pub rows: u32,                   // 0 = Auto
    pub gap: u32,
    pub tiler_selected_ids: HashSet<String>,

    // Action Synchronizer controls
    pub launch_debug_selected_ids: HashSet<String>,
    pub master_id: String,
    pub slave_ids: HashSet<String>,
    pub jitter_min_ms: u64,
    pub jitter_max_ms: u64,
    pub click_jitter_px: i32,
    pub broadcast_url: String,
    pub show_debug_launcher: bool,
    pub initialized_from_settings: bool,
    pub grid_dims_dirty: bool,
    pub grid_gap_dirty: bool,
    pub jitter_dirty: bool,
}

impl SyncTilerViewState {
    pub fn apply_settings_defaults(&mut self, settings: &AppSettings) {
        if !self.grid_dims_dirty {
            self.cols = settings.default_grid_cols;
            self.rows = settings.default_grid_rows;
        }
        if !self.grid_gap_dirty {
            self.gap = settings.default_grid_gap;
        }
        if !self.jitter_dirty {
            self.jitter_min_ms = settings.default_jitter_min_ms;
            self.jitter_max_ms = settings.default_jitter_max_ms;
            self.click_jitter_px = settings.default_click_jitter_px;
        }
        self.initialized_from_settings = true;
    }
}

impl Default for SyncTilerViewState {
    fn default() -> Self {
        Self {
            selected_monitor_id: String::new(),
            cols: 0,
            rows: 0,
            gap: 8,
            tiler_selected_ids: HashSet::new(),
            launch_debug_selected_ids: HashSet::new(),
            master_id: String::new(),
            slave_ids: HashSet::new(),
            jitter_min_ms: 50,
            jitter_max_ms: 250,
            click_jitter_px: 3,
            broadcast_url: "https://browserscan.net".to_string(),
            show_debug_launcher: false,
            initialized_from_settings: false,
            grid_dims_dirty: false,
            grid_gap_dirty: false,
            jitter_dirty: false,
        }
    }
}

impl CamoufoxApp {
    pub fn render_sync_tiler_view(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        if !self.sync_ui.initialized_from_settings {
            self.sync_ui.apply_settings_defaults(&self.settings);
        }

        let wide = ui.available_width() >= 920.0;
        egui::ScrollArea::vertical()
            .id_salt("sync_tiler_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if wide {
                    ui.columns(2, |cols| {
                        self.render_tiler_card(ctx, &mut cols[0]);
                        self.render_synchronizer_card(ctx, &mut cols[1]);
                    });
                } else {
                    self.render_tiler_card(ctx, ui);
                    ui.add_space(12.0);
                    self.render_synchronizer_card(ctx, ui);
                }
            });
    }

    fn render_tiler_card(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let running_profiles: Vec<ProfileView> = self
            .profiles
            .iter()
            .filter(|p| p.running)
            .cloned()
            .collect();
        let monitors_opt = self.monitors.clone();

        theme::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(theme::bold_text(
                    "Tự sắp xếp cửa sổ (Window Tiler)",
                    15.0,
                    TEXT_PRIMARY,
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::secondary_button(ui, "Quét màn hình").clicked() {
                        self.spawn_refresh_monitors(ctx);
                    }
                });
            });
            ui.label(theme::muted_text(
                "Chia lưới tự động (Hyprland / KDE / Sway / X11 / Win32).",
                12.0,
            ));

            ui.add_space(10.0);

            // Detected OS & DE strip
            theme::subpanel_frame().show(ui, |ui| {
                let (os_de, supported) = match &monitors_opt {
                    Some(m) => (format!("{} · {}", m.os, m.desktop_env), m.tiling_supported),
                    None => (format!("{} · {}", std::env::consts::OS, self.host_de), true),
                };
                ui.horizontal_wrapped(|ui| {
                    ui.label(theme::muted_text("Hệ điều hành / DE:", 11.5));
                    ui.label(theme::mono_text(os_de, 12.0, TEXT_PRIMARY));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if supported {
                            theme::dot_pill_badge(
                                ui,
                                "Hỗ trợ xếp lưới",
                                ACCENT_EMERALD,
                                ACCENT_EMERALD,
                                BG_EMERALD_SOFT,
                            );
                        } else {
                            theme::dot_pill_badge(
                                ui,
                                "Hạn chế DE",
                                ACCENT_AMBER,
                                ACCENT_AMBER,
                                BG_AMBER_SOFT,
                            );
                        }
                    });
                });
            });

            if let Some(mon) = &monitors_opt {
                if !mon.tiling_supported {
                    ui.add_space(8.0);
                    let warn_text = mon.warning.clone().unwrap_or_else(|| {
                        format!(
                            "Môi trường {} không hỗ trợ di chuyển cửa sổ lập trình từ ngoài (vd GNOME Wayland).",
                            mon.desktop_env
                        )
                    });
                    theme::alert_banner(ui, &warn_text, ACCENT_AMBER, BG_AMBER_SOFT, ACCENT_AMBER);
                }
            }

            ui.add_space(10.0);

            // Monitor selector
            ui.label(theme::bold_text(
                "Màn hình đích (Monitor)",
                12.5,
                TEXT_PRIMARY,
            ));
            let monitors = monitors_opt
                .as_ref()
                .map(|m| m.monitors.clone())
                .unwrap_or_default();
            let current_mon_label = if self.sync_ui.selected_monitor_id.is_empty() {
                "Màn hình chính (Mặc định)".to_string()
            } else {
                monitors
                    .iter()
                    .find(|m| m.id == self.sync_ui.selected_monitor_id)
                    .map(|m| format!("{} ({}×{})", m.name, m.width, m.height))
                    .unwrap_or_else(|| self.sync_ui.selected_monitor_id.clone())
            };
            egui::ComboBox::from_id_salt("tiler_monitor_combo")
                .selected_text(current_mon_label)
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut self.sync_ui.selected_monitor_id,
                        String::new(),
                        "Màn hình chính (Mặc định)",
                    );
                    for m in &monitors {
                        let primary_tag = if m.is_primary { " [Chính]" } else { "" };
                        ui.selectable_value(
                            &mut self.sync_ui.selected_monitor_id,
                            m.id.clone(),
                            format!("{} ({}×{}){}", m.name, m.width, m.height, primary_tag),
                        );
                    }
                });

            ui.add_space(10.0);

            // Preset grid buttons
            ui.label(theme::bold_text(
                "Bố cục nhanh (Preset Grid)",
                12.5,
                TEXT_PRIMARY,
            ));
            ui.horizontal(|ui| {
                let is_auto = self.sync_ui.cols == 0 && self.sync_ui.rows == 0;
                if theme::segmented_button(ui, "Auto", is_auto).clicked() {
                    self.sync_ui.cols = 0;
                    self.sync_ui.rows = 0;
                    self.sync_ui.grid_dims_dirty = true;
                }
                if theme::segmented_button(
                    ui,
                    "2×2",
                    self.sync_ui.cols == 2 && self.sync_ui.rows == 2,
                )
                .clicked()
                {
                    self.sync_ui.cols = 2;
                    self.sync_ui.rows = 2;
                    self.sync_ui.grid_dims_dirty = true;
                }
                if theme::segmented_button(
                    ui,
                    "3×2",
                    self.sync_ui.cols == 3 && self.sync_ui.rows == 2,
                )
                .clicked()
                {
                    self.sync_ui.cols = 3;
                    self.sync_ui.rows = 2;
                    self.sync_ui.grid_dims_dirty = true;
                }
                if theme::segmented_button(
                    ui,
                    "4×2",
                    self.sync_ui.cols == 4 && self.sync_ui.rows == 2,
                )
                .clicked()
                {
                    self.sync_ui.cols = 4;
                    self.sync_ui.rows = 2;
                    self.sync_ui.grid_dims_dirty = true;
                }
            });

            ui.add_space(8.0);

            // Cols / Rows / Gap drag values
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::muted_text("Cột (0=Auto):", 12.0));
                if ui
                    .add(egui::DragValue::new(&mut self.sync_ui.cols).range(0..=12))
                    .changed()
                {
                    self.sync_ui.grid_dims_dirty = true;
                }
                ui.add_space(8.0);
                ui.label(theme::muted_text("Hàng (0=Auto):", 12.0));
                if ui
                    .add(egui::DragValue::new(&mut self.sync_ui.rows).range(0..=12))
                    .changed()
                {
                    self.sync_ui.grid_dims_dirty = true;
                }
                ui.add_space(8.0);
                ui.label(theme::muted_text("Gap (px):", 12.0));
                if ui
                    .add(egui::DragValue::new(&mut self.sync_ui.gap).range(0..=64))
                    .changed()
                {
                    self.sync_ui.grid_gap_dirty = true;
                }
            });

            ui.add_space(10.0);

            // Running profiles picker
            ui.horizontal(|ui| {
                ui.label(theme::bold_text(
                    format!("Profile đang chạy ({})", running_profiles.len()),
                    12.5,
                    TEXT_PRIMARY,
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::ghost_button(ui, "Bỏ chọn").clicked() {
                        self.sync_ui.tiler_selected_ids.clear();
                    }
                    if theme::ghost_button(ui, "Chọn tất cả").clicked() {
                        for p in &running_profiles {
                            self.sync_ui.tiler_selected_ids.insert(p.profile.id.clone());
                        }
                    }
                });
            });

            theme::subpanel_frame().show(ui, |ui| {
                if running_profiles.is_empty() {
                    ui.label(theme::muted_text("Chưa có profile nào đang chạy.", 12.0));
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("tiler_running_scroll")
                        .max_height(180.0)
                        .show(ui, |ui| {
                            for p in &running_profiles {
                                let id = p.profile.id.clone();
                                let mut checked = self.sync_ui.tiler_selected_ids.contains(&id);
                                ui.horizontal(|ui| {
                                    if ui.checkbox(&mut checked, &p.profile.name).changed() {
                                        if checked {
                                            self.sync_ui.tiler_selected_ids.insert(id.clone());
                                        } else {
                                            self.sync_ui.tiler_selected_ids.remove(&id);
                                        }
                                    }
                                    match p.profile.engine {
                                        EngineType::Camoucat => theme::pill_badge(
                                            ui,
                                            "Camoucat",
                                            ACCENT_ORANGE,
                                            BG_ORANGE_SOFT,
                                        ),
                                        EngineType::Chromium => theme::pill_badge(
                                            ui,
                                            "Chromium",
                                            ACCENT_CYAN,
                                            BG_CYAN_SOFT,
                                        ),
                                    }
                                    if let Some(pid) = p.pid {
                                        ui.label(theme::mono_text(
                                            format!("PID {pid}"),
                                            11.0,
                                            TEXT_MUTED,
                                        ));
                                    }
                                });
                            }
                        });
                }
            });

            ui.add_space(12.0);
            let tiling_busy = self.tiling_busy;
            let can_tile = !tiling_busy && !running_profiles.is_empty();
            let tile_disabled_hint = if running_profiles.is_empty() {
                "Chưa có profile nào đang chạy"
            } else {
                "Đang sắp xếp cửa sổ..."
            };
            if ui
                .add_enabled(
                    can_tile,
                    egui::Button::new(theme::bold_text(
                        if tiling_busy {
                            "Đang xếp lưới..."
                        } else {
                            "Xếp lưới ngay"
                        },
                        13.0,
                        egui::Color32::WHITE,
                    ))
                    .fill(ACCENT_INDIGO)
                    .corner_radius(CornerRadius::same(7))
                    .min_size(Vec2::new(ui.available_width(), 34.0)),
                )
                .on_disabled_hover_text(tile_disabled_hint)
                .clicked()
            {
                let ids: Vec<String> = self
                    .sync_ui
                    .tiler_selected_ids
                    .iter()
                    .filter(|id| running_profiles.iter().any(|p| &p.profile.id == *id))
                    .cloned()
                    .collect();
                let req = ArrangeWindowsReq {
                    profile_ids: ids, // empty arranges all running profiles
                    cols: (self.sync_ui.cols > 0).then_some(self.sync_ui.cols),
                    rows: (self.sync_ui.rows > 0).then_some(self.sync_ui.rows),
                    gap: self.sync_ui.gap,
                    monitor_id: (!self.sync_ui.selected_monitor_id.is_empty())
                        .then(|| self.sync_ui.selected_monitor_id.clone()),
                };
                self.spawn_arrange_windows(ctx, req);
            }
        });
    }

    fn render_synchronizer_card(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let debug_profiles: Vec<ProfileView> = self
            .profiles
            .iter()
            .filter(|p| p.running && p.debug_enabled)
            .cloned()
            .collect();
        let stopped_profiles: Vec<ProfileView> = self
            .profiles
            .iter()
            .filter(|p| !p.running)
            .cloned()
            .collect();

        // Keep master valid
        if !self.sync_ui.master_id.is_empty()
            && !debug_profiles
                .iter()
                .any(|p| p.profile.id == self.sync_ui.master_id)
        {
            self.sync_ui.master_id.clear();
        }
        if self.sync_ui.master_id.is_empty() {
            if let Some(first) = debug_profiles.first() {
                self.sync_ui.master_id = first.profile.id.clone();
            }
        }
        self.sync_ui.slave_ids.remove(&self.sync_ui.master_id);

        let sync_active = self.sync_status.active;

        theme::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(theme::bold_text(
                    "Đồng bộ thao tác (Action Synchronizer)",
                    15.0,
                    TEXT_PRIMARY,
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if sync_active {
                        theme::dot_pill_badge(
                            ui,
                            "Đang đồng bộ",
                            ACCENT_EMERALD,
                            ACCENT_EMERALD,
                            BG_EMERALD_SOFT,
                        );
                    } else {
                        theme::dot_pill_badge(
                            ui,
                            "Idle",
                            TEXT_MUTED,
                            TEXT_SECONDARY,
                            BG_SLATE_SOFT,
                        );
                    }
                });
            });
            ui.label(theme::muted_text(
                "Phản chiếu thao tác từ Master sang Slaves kèm Random Jitter.",
                12.0,
            ));

            ui.add_space(10.0);

            // Live Status Banner
            let (banner_bg, banner_stroke, dot_col, title_txt, detail_txt) = if sync_active {
                let master_name = self
                    .sync_status
                    .master_id
                    .as_deref()
                    .and_then(|mid| self.profiles.iter().find(|p| p.profile.id == mid))
                    .map(|p| p.profile.name.as_str())
                    .or(self.sync_status.master_id.as_deref())
                    .unwrap_or("—");
                (
                    BG_EMERALD_SOFT,
                    ACCENT_EMERALD,
                    ACCENT_EMERALD,
                    format!("Đang đồng bộ · Master: {master_name}"),
                    format!(
                        "Slaves kết nối: {}/{} · Đã chuyển tiếp: {} sự kiện",
                        self.sync_status.connected_slaves.len(),
                        self.sync_status.slave_ids.len(),
                        self.sync_status.events_forwarded
                    ),
                )
            } else {
                (
                    BG_INPUT,
                    STROKE_SUBTLE,
                    TEXT_MUTED,
                    "Synchronizer đang dừng (Idle)".to_string(),
                    "Chọn 1 Master và ít nhất 1 Slave đang bật Debug Port để bắt đầu.".to_string(),
                )
            };

            Frame::NONE
                .fill(banner_bg)
                .stroke(Stroke::new(1.0_f32, banner_stroke))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(12, 9))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(9.0), egui::Sense::hover());
                        ui.painter().circle_filled(r.center(), 4.0, dot_col);
                        ui.vertical(|ui| {
                            ui.label(theme::bold_text(title_txt, 13.0, TEXT_PRIMARY));
                            ui.label(theme::muted_text(detail_txt, 11.5));
                        });
                    });
                });

            if let Some(err) = &self.sync_status.last_error {
                ui.add_space(6.0);
                theme::alert_banner(ui, err, ACCENT_ROSE, BG_ROSE_SOFT, ACCENT_ROSE);
            }

            ui.add_space(8.0);

            // Opt-in Debug Helper
            theme::subpanel_frame().show(ui, |ui| {
                ui.horizontal(|ui| {
                    let toggle_lbl = if self.sync_ui.show_debug_launcher {
                        "v Mở nhanh profile với Debug Port (Opt-in)"
                    } else {
                        "> Mở nhanh profile với Debug Port (Opt-in)"
                    };
                    if ui
                        .add(
                            egui::Button::new(theme::bold_text(toggle_lbl, 12.0, ACCENT_CYAN))
                                .frame(false),
                        )
                        .clicked()
                    {
                        self.sync_ui.show_debug_launcher = !self.sync_ui.show_debug_launcher;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        theme::pill_badge(
                            ui,
                            &format!("{} đang dừng", stopped_profiles.len()),
                            ACCENT_INDIGO,
                            BG_INDIGO_SOFT,
                        );
                    });
                });

                if self.sync_ui.show_debug_launcher {
                    ui.add_space(6.0);
                    if stopped_profiles.is_empty() {
                        ui.label(theme::muted_text("Không có profile nào đang dừng.", 12.0));
                    } else {
                        egui::ScrollArea::vertical()
                            .id_salt("sync_stopped_scroll")
                            .max_height(110.0)
                            .show(ui, |ui| {
                                for p in &stopped_profiles {
                                    let id = p.profile.id.clone();
                                    let mut checked =
                                        self.sync_ui.launch_debug_selected_ids.contains(&id);
                                    if ui
                                        .checkbox(
                                            &mut checked,
                                            format!("{} ({})", p.profile.name, p.profile.engine),
                                        )
                                        .changed()
                                    {
                                        if checked {
                                            self.sync_ui
                                                .launch_debug_selected_ids
                                                .insert(id.clone());
                                        } else {
                                            self.sync_ui.launch_debug_selected_ids.remove(&id);
                                        }
                                    }
                                }
                            });
                        ui.add_space(6.0);
                        let sel_ids: Vec<String> = self
                            .sync_ui
                            .launch_debug_selected_ids
                            .iter()
                            .filter(|id| stopped_profiles.iter().any(|p| &p.profile.id == *id))
                            .cloned()
                            .collect();
                        let bulk_busy = self.bulk_busy;
                        ui.add_enabled_ui(!sel_ids.is_empty() && !bulk_busy, |ui| {
                            let lbl = if bulk_busy {
                                "Đang mở các profile..."
                            } else {
                                "Mở các profile đã chọn với Debug Port"
                            };
                            if theme::secondary_button(ui, lbl).clicked() {
                                self.spawn_bulk_profiles(
                                    ctx,
                                    BulkProfileReq {
                                        action: BulkProfileAction::Launch,
                                        ids: sel_ids,
                                        proxy_id: None,
                                        group_name: None,
                                        enable_debug: true,
                                        confirm: false,
                                    },
                                );
                                self.sync_ui.launch_debug_selected_ids.clear();
                            }
                        });
                    }
                }
            });

            ui.add_space(10.0);

            // Master Dropdown
            ui.label(theme::bold_text(
                "Profile điều khiển chính (Master — đang bật Debug)",
                12.5,
                TEXT_PRIMARY,
            ));
            let master_label = if self.sync_ui.master_id.is_empty() {
                "-- Chưa có profile chạy với Debug Port --".to_string()
            } else {
                debug_profiles
                    .iter()
                    .find(|p| p.profile.id == self.sync_ui.master_id)
                    .map(|p| {
                        format!(
                            "{} ({} · Debug :{})",
                            p.profile.name,
                            p.profile.engine,
                            p.debug_port.unwrap_or(0)
                        )
                    })
                    .unwrap_or_else(|| self.sync_ui.master_id.clone())
            };
            egui::ComboBox::from_id_salt("sync_master_combo")
                .selected_text(master_label)
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for p in &debug_profiles {
                        ui.selectable_value(
                            &mut self.sync_ui.master_id,
                            p.profile.id.clone(),
                            format!(
                                "{} ({} · Debug :{})",
                                p.profile.name,
                                p.profile.engine,
                                p.debug_port.unwrap_or(0)
                            ),
                        );
                    }
                });

            ui.add_space(8.0);

            // Slaves Checklist
            let slave_candidates: Vec<&ProfileView> = debug_profiles
                .iter()
                .filter(|p| p.profile.id != self.sync_ui.master_id)
                .collect();

            ui.horizontal(|ui| {
                ui.label(theme::bold_text(
                    format!(
                        "Các profile nhận lệnh (Slaves — {})",
                        slave_candidates.len()
                    ),
                    12.5,
                    TEXT_PRIMARY,
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::ghost_button(ui, "Chọn tất cả").clicked() {
                        for p in &slave_candidates {
                            self.sync_ui.slave_ids.insert(p.profile.id.clone());
                        }
                    }
                });
            });

            theme::subpanel_frame().show(ui, |ui| {
                if slave_candidates.is_empty() {
                    ui.label(theme::muted_text(
                        "Cần thêm ít nhất 1 profile chạy với Debug Port khác làm Slave.",
                        12.0,
                    ));
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("sync_slaves_scroll")
                        .max_height(110.0)
                        .show(ui, |ui| {
                            for p in &slave_candidates {
                                let id = p.profile.id.clone();
                                let mut checked = self.sync_ui.slave_ids.contains(&id);
                                if ui
                                    .checkbox(
                                        &mut checked,
                                        format!(
                                            "{} ({} · Debug :{})",
                                            p.profile.name,
                                            p.profile.engine,
                                            p.debug_port.unwrap_or(0)
                                        ),
                                    )
                                    .changed()
                                {
                                    if checked {
                                        self.sync_ui.slave_ids.insert(id.clone());
                                    } else {
                                        self.sync_ui.slave_ids.remove(&id);
                                    }
                                }
                            }
                        });
                }
            });

            ui.add_space(10.0);

            // Random Jitter Controls
            theme::subpanel_frame().show(ui, |ui| {
                ui.label(theme::bold_text(
                    "Random Jitter (Chống đồng bộ máy móc)",
                    12.0,
                    TEXT_SECONDARY,
                ));
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Min ms:").size(12.0).color(TEXT_SECONDARY));
                    if ui
                        .add(
                            egui::DragValue::new(&mut self.sync_ui.jitter_min_ms)
                                .range(0..=2000)
                                .speed(5),
                        )
                        .changed()
                    {
                        self.sync_ui.jitter_dirty = true;
                    }
                    ui.add_space(8.0);
                    ui.label(RichText::new("Max ms:").size(12.0).color(TEXT_SECONDARY));
                    if ui
                        .add(
                            egui::DragValue::new(&mut self.sync_ui.jitter_max_ms)
                                .range(0..=3000)
                                .speed(5),
                        )
                        .changed()
                    {
                        self.sync_ui.jitter_dirty = true;
                    }
                    if self.sync_ui.jitter_max_ms < self.sync_ui.jitter_min_ms {
                        self.sync_ui.jitter_max_ms = self.sync_ui.jitter_min_ms;
                    }
                    ui.add_space(8.0);
                    ui.label(RichText::new("Click ±px:").size(12.0).color(TEXT_SECONDARY));
                    if ui
                        .add(egui::DragValue::new(&mut self.sync_ui.click_jitter_px).range(0..=20))
                        .changed()
                    {
                        self.sync_ui.jitter_dirty = true;
                    }
                });
            });

            ui.add_space(10.0);

            // Start / Stop Sync Buttons
            let sync_busy = self.sync_busy;
            ui.horizontal(|ui| {
                if !sync_active {
                    let selected_slaves: Vec<String> = self
                        .sync_ui
                        .slave_ids
                        .iter()
                        .filter(|id| slave_candidates.iter().any(|p| &p.profile.id == *id))
                        .cloned()
                        .collect();
                    let can_start = !sync_busy
                        && !self.sync_ui.master_id.is_empty()
                        && !selected_slaves.is_empty();
                    ui.add_enabled_ui(can_start, |ui| {
                        let lbl = if sync_busy {
                            "Đang khởi chạy..."
                        } else {
                            "Bắt đầu Sync"
                        };
                        if theme::emerald_button(ui, lbl).clicked() {
                            let req = SyncStartReq {
                                master_id: self.sync_ui.master_id.clone(),
                                slave_ids: selected_slaves,
                                jitter_min_ms: self.sync_ui.jitter_min_ms,
                                jitter_max_ms: self.sync_ui.jitter_max_ms,
                                click_jitter_px: self.sync_ui.click_jitter_px,
                            };
                            self.spawn_start_sync(ctx, req);
                        }
                    });
                } else {
                    ui.add_enabled_ui(!sync_busy, |ui| {
                        let lbl = if sync_busy {
                            "Đang dừng..."
                        } else {
                            "Dừng Sync"
                        };
                        if theme::danger_button(ui, lbl).clicked() {
                            self.spawn_stop_sync(ctx);
                        }
                    });
                }
            });

            theme::section_divider(ui);

            // Quick Broadcast Bar
            ui.label(theme::bold_text(
                "Điều hướng đồng loạt (Quick Broadcast)",
                12.5,
                TEXT_PRIMARY,
            ));
            let broadcast_busy = self.sync_broadcast_busy;
            let can_broadcast = sync_active && !broadcast_busy;
            let mut trigger_broadcast = false;
            ui.horizontal(|ui| {
                let url_resp = ui.add(
                    egui::TextEdit::singleline(&mut self.sync_ui.broadcast_url)
                        .desired_width((ui.available_width() - 150.0).max(160.0))
                        .hint_text("https://browserscan.net"),
                );
                if can_broadcast
                    && url_resp.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                {
                    trigger_broadcast = true;
                }
                ui.add_enabled_ui(can_broadcast, |ui| {
                    let lbl = if broadcast_busy {
                        "Đang gửi..."
                    } else {
                        "Mở URL đồng loạt"
                    };
                    if theme::secondary_button(ui, lbl).clicked() {
                        trigger_broadcast = true;
                    }
                });
            });
            if trigger_broadcast {
                match normalize_broadcast_url(&self.sync_ui.broadcast_url) {
                    Some(normalized) => {
                        self.sync_ui.broadcast_url = normalized.clone();
                        self.spawn_sync_navigate(ctx, normalized);
                    }
                    None => {
                        self.push_toast(
                            theme::ToastKind::Warning,
                            "Vui lòng nhập URL cần mở đồng loạt.",
                        );
                    }
                }
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add_enabled_ui(can_broadcast, |ui| {
                    if theme::secondary_button(ui, "Reload").clicked() {
                        self.spawn_sync_nav_action(ctx, "reload");
                    }
                    if theme::secondary_button(ui, "Back").clicked() {
                        self.spawn_sync_nav_action(ctx, "back");
                    }
                    if theme::secondary_button(ui, "Forward").clicked() {
                        self.spawn_sync_nav_action(ctx, "forward");
                    }
                });
            });
        });
    }

    fn spawn_arrange_windows(&mut self, ctx: &egui::Context, req: ArrangeWindowsReq) {
        if self.tiling_busy {
            return;
        }
        self.tiling_busy = true;
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = window_tiler::arrange_running_profiles(&state, &req)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::WindowsArranged(res));
            ctx_clone.request_repaint();
        });
    }

    fn spawn_start_sync(&mut self, ctx: &egui::Context, req: SyncStartReq) {
        if self.sync_busy {
            return;
        }
        self.sync_busy = true;
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = synchronizer::start_sync(state, req)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::SyncStarted(res));
            ctx_clone.request_repaint();
        });
    }

    fn spawn_stop_sync(&mut self, ctx: &egui::Context) {
        if self.sync_busy {
            return;
        }
        self.sync_busy = true;
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = synchronizer::stop_sync(&state)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::SyncStopped(res));
            ctx_clone.request_repaint();
        });
    }

    fn spawn_sync_navigate(&mut self, ctx: &egui::Context, url: String) {
        if self.sync_broadcast_busy {
            return;
        }
        self.sync_broadcast_busy = true;
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = synchronizer::broadcast_navigate(&state, &url)
                .await
                .map(|()| format!("Đã điều hướng đồng loạt tới {url}"))
                .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::SyncBroadcastDone(res));
            ctx_clone.request_repaint();
        });
    }

    fn spawn_sync_nav_action(&mut self, ctx: &egui::Context, action: &'static str) {
        if self.sync_broadcast_busy {
            return;
        }
        self.sync_broadcast_busy = true;
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = match action {
                "reload" => synchronizer::broadcast_reload(&state)
                    .await
                    .map(|()| "Đã gửi lệnh Reload đồng loạt".to_string()),
                "back" => synchronizer::broadcast_back(&state)
                    .await
                    .map(|()| "Đã gửi lệnh Back đồng loạt".to_string()),
                _ => synchronizer::broadcast_forward(&state)
                    .await
                    .map(|()| "Đã gửi lệnh Forward đồng loạt".to_string()),
            }
            .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::SyncBroadcastDone(res));
            ctx_clone.request_repaint();
        });
    }
}

/// Normalize a user-typed Quick Broadcast URL:
/// - Trims whitespace and returns `None` if empty.
/// - Auto-prepends `https://` for bare hostnames and `host:port` endpoints (e.g. `browserscan.net`, `localhost:8080/app`).
/// - Preserves any explicit URI scheme (`http://`, `https://`, `javascript:`, `file:`, `data:`, `about:`)
///   so backend validation cleanly rejects disallowed schemes instead of rewriting them into `https://...`.
pub(crate) fn normalize_broadcast_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if has_explicit_scheme(trimmed) {
        return Some(trimmed.to_string());
    }
    Some(format!("https://{trimmed}"))
}

fn has_explicit_scheme(input: &str) -> bool {
    let Some(colon_idx) = input.find(':') else {
        return false;
    };
    let prefix = &input[..colon_idx];
    let mut chars = prefix.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphabetic()
        || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return false;
    }
    let rest = &input[colon_idx + 1..];
    if rest.starts_with("//") {
        return true;
    }
    // Distinguish `localhost:8080/path` (host:port) from schemes like `javascript:alert(1)` or `data:text/html,...`.
    let port_segment = rest.split(['/', '?', '#']).next().unwrap_or("");
    let looks_like_port =
        !port_segment.is_empty() && port_segment.bytes().all(|b| b.is_ascii_digit());
    !looks_like_port
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_settings_defaults_syncs_grid_dimensions_until_user_edits() {
        let mut view = SyncTilerViewState::default();
        let mut settings = AppSettings {
            default_grid_cols: 3,
            default_grid_rows: 2,
            default_grid_gap: 12,
            ..Default::default()
        };

        view.apply_settings_defaults(&settings);
        assert_eq!(view.cols, 3);
        assert_eq!(view.rows, 2);
        assert_eq!(view.gap, 12);
        assert!(view.initialized_from_settings);

        // Once user edits cols/rows, subsequent settings refreshes must not overwrite them.
        view.cols = 4;
        view.rows = 1;
        view.grid_dims_dirty = true;
        settings.default_grid_cols = 2;
        settings.default_grid_rows = 2;
        view.apply_settings_defaults(&settings);
        assert_eq!(view.cols, 4);
        assert_eq!(view.rows, 1);
    }

    #[test]
    fn normalize_broadcast_url_prepends_https_only_when_scheme_omitted() {
        assert_eq!(normalize_broadcast_url("   "), None);
        assert_eq!(
            normalize_broadcast_url("browserscan.net"),
            Some("https://browserscan.net".to_string())
        );
        assert_eq!(
            normalize_broadcast_url("  localhost:8080/test "),
            Some("https://localhost:8080/test".to_string())
        );
        assert_eq!(
            normalize_broadcast_url("127.0.0.1:8765"),
            Some("https://127.0.0.1:8765".to_string())
        );
        assert_eq!(
            normalize_broadcast_url("http://example.com/a"),
            Some("http://example.com/a".to_string())
        );
        assert_eq!(
            normalize_broadcast_url("HTTPS://example.com"),
            Some("HTTPS://example.com".to_string())
        );
        // Explicit non-HTTP schemes must stay intact for backend validation to reject
        assert_eq!(
            normalize_broadcast_url("javascript:alert(1)"),
            Some("javascript:alert(1)".to_string())
        );
        assert_eq!(
            normalize_broadcast_url("file:///etc/passwd"),
            Some("file:///etc/passwd".to_string())
        );
        assert_eq!(
            normalize_broadcast_url("data:text/html,<h1>x</h1>"),
            Some("data:text/html,<h1>x</h1>".to_string())
        );
        assert_eq!(
            normalize_broadcast_url("about:blank"),
            Some("about:blank".to_string())
        );
    }
}
