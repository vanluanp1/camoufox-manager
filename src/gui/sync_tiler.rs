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
    BG_AMBER_SOFT, BG_CYAN_SOFT, BG_EMERALD_SOFT, BG_INDIGO_SOFT, BG_ORANGE_SOFT, BG_ROSE_SOFT,
    STROKE_SUBTLE, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use super::{CamoufoxApp, GuiEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SyncSubTab {
    #[default]
    Grid,
    Sync,
}

#[derive(Debug)]
pub struct SyncTilerViewState {
    pub active_tab: SyncSubTab,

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
    pub show_jitter: bool,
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
            active_tab: SyncSubTab::Grid,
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
            show_jitter: false,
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

        // Clean GPM-style 2-tab switcher (eliminates 100% of crowding & 2-col overlap!)
        ui.horizontal(|ui| {
            theme::segmented_track(ui, |ui| {
                if theme::segmented_button(
                    ui,
                    "Xếp cửa sổ (Grid)",
                    self.sync_ui.active_tab == SyncSubTab::Grid,
                )
                .clicked()
                {
                    self.sync_ui.active_tab = SyncSubTab::Grid;
                }
                let sync_lbl = if self.sync_status.active {
                    format!(
                        "Đồng bộ thao tác ({} máy)",
                        self.sync_status.connected_slaves.len() + 1
                    )
                } else {
                    "Đồng bộ thao tác (Sync)".to_string()
                };
                if theme::segmented_button(
                    ui,
                    &sync_lbl,
                    self.sync_ui.active_tab == SyncSubTab::Sync,
                )
                .clicked()
                {
                    self.sync_ui.active_tab = SyncSubTab::Sync;
                }
            });

            if self.sync_status.active {
                ui.add_space(8.0);
                theme::dot_pill_badge(
                    ui,
                    "Đang đồng bộ",
                    ACCENT_EMERALD,
                    ACCENT_EMERALD,
                    BG_EMERALD_SOFT,
                );
            }
        });

        ui.add_space(12.0);

        egui::ScrollArea::vertical()
            .id_salt("sync_tiler_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| match self.sync_ui.active_tab {
                SyncSubTab::Grid => self.render_tiler_card(ctx, ui),
                SyncSubTab::Sync => self.render_synchronizer_card(ctx, ui),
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
            // Header row: screen info + refresh monitors
            ui.horizontal(|ui| {
                ui.label(theme::bold_text(
                    "Sắp xếp cửa sổ tự động",
                    15.0,
                    TEXT_PRIMARY,
                ));
                ui.add_space(8.0);
                let (os_de, supported) = match &monitors_opt {
                    Some(m) => (m.desktop_env.clone(), m.tiling_supported),
                    None => (self.host_de.clone(), true),
                };
                if supported {
                    theme::dot_pill_badge(
                        ui,
                        &format!("{os_de} · Sẵn sàng"),
                        ACCENT_EMERALD,
                        ACCENT_EMERALD,
                        BG_EMERALD_SOFT,
                    );
                } else {
                    theme::dot_pill_badge(
                        ui,
                        &format!("{os_de} · Hạn chế"),
                        ACCENT_AMBER,
                        ACCENT_AMBER,
                        BG_AMBER_SOFT,
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::secondary_button(ui, "Quét màn hình").clicked() {
                        self.spawn_refresh_monitors(ctx);
                    }
                });
            });

            if let Some(mon) = &monitors_opt {
                if !mon.tiling_supported {
                    ui.add_space(8.0);
                    let warn_text = mon.warning.clone().unwrap_or_else(|| {
                        format!(
                            "Môi trường {} không hỗ trợ di chuyển cửa sổ từ ngoài.",
                            mon.desktop_env
                        )
                    });
                    theme::alert_banner(ui, &warn_text, ACCENT_AMBER, BG_AMBER_SOFT, ACCENT_AMBER);
                }
            }

            ui.add_space(14.0);

            // Step 1: Big friendly GPM Grid Preset Buttons
            ui.label(theme::bold_text("Chọn bố cục lưới", 13.0, TEXT_PRIMARY));
            ui.add_space(6.0);
            let presets: &[(&str, &str, u32, u32)] = &[
                ("Tự động", "Chia đều theo số cửa sổ", 0, 0),
                ("2 × 2", "4 cửa sổ", 2, 2),
                ("3 × 2", "6 cửa sổ", 3, 2),
                ("4 × 2", "8 cửa sổ", 4, 2),
            ];
            let preset_gap = 10.0;
            let avail_w = ui.available_width();
            let btn_w = ((avail_w - preset_gap * 3.0) / 4.0).clamp(110.0, 240.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(preset_gap, 8.0);
                for &(title, sub, c, r) in presets {
                    let active = self.sync_ui.cols == c && self.sync_ui.rows == r;
                    let fill = if active {
                        BG_INDIGO_SOFT
                    } else {
                        theme::BG_CARD_HOVER
                    };
                    let stroke = if active {
                        Stroke::new(1.5_f32, ACCENT_INDIGO)
                    } else {
                        Stroke::new(1.0_f32, STROKE_SUBTLE)
                    };
                    let resp = Frame::NONE
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            ui.set_min_width((btn_w - 24.0).max(80.0));
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(theme::bold_text(
                                    title,
                                    14.0,
                                    if active { TEXT_PRIMARY } else { TEXT_SECONDARY },
                                ));
                                ui.label(RichText::new(sub).size(11.0).color(TEXT_MUTED));
                            });
                        })
                        .response
                        .interact(egui::Sense::click());
                    if resp.clicked() {
                        self.sync_ui.cols = c;
                        self.sync_ui.rows = r;
                        self.sync_ui.grid_dims_dirty = true;
                    }
                }
            });

            ui.add_space(12.0);

            // Screen + Custom Cols / Rows / Gap cleanly in 2 balanced responsive columns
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

            theme::responsive_two_col(
                ui,
                16.0,
                680.0,
                0.5,
                |ui| {
                    ui.label(theme::bold_text("Màn hình hiển thị", 12.5, TEXT_SECONDARY));
                    ui.add_space(4.0);
                    egui::ComboBox::from_id_salt("tiler_monitor_combo")
                        .selected_text(&current_mon_label)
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
                },
                |ui| {
                    ui.label(theme::bold_text("Tùy chỉnh lưới", 12.5, TEXT_SECONDARY));
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(theme::muted_text("Cột:", 12.0));
                        if ui
                            .add(egui::DragValue::new(&mut self.sync_ui.cols).range(0..=12))
                            .changed()
                        {
                            self.sync_ui.grid_dims_dirty = true;
                        }
                        ui.add_space(10.0);
                        ui.label(theme::muted_text("Hàng:", 12.0));
                        if ui
                            .add(egui::DragValue::new(&mut self.sync_ui.rows).range(0..=12))
                            .changed()
                        {
                            self.sync_ui.grid_dims_dirty = true;
                        }
                        ui.add_space(10.0);
                        ui.label(theme::muted_text("Khoảng cách:", 12.0));
                        if ui
                            .add(
                                egui::DragValue::new(&mut self.sync_ui.gap)
                                    .range(0..=64)
                                    .suffix(" px"),
                            )
                            .changed()
                        {
                            self.sync_ui.grid_gap_dirty = true;
                        }
                    });
                },
            );

            ui.add_space(14.0);
            theme::section_divider(ui);

            // Running profiles checklist
            ui.horizontal(|ui| {
                ui.label(theme::bold_text(
                    format!("Hồ sơ đang mở ({})", running_profiles.len()),
                    13.0,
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
            ui.add_space(6.0);

            theme::inset_row_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                if running_profiles.is_empty() {
                    ui.label(theme::muted_text(
                        "Chưa có hồ sơ nào đang mở. Hãy mở vài hồ sơ bên tab Hồ sơ rồi quay lại xếp lưới.",
                        12.0,
                    ));
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("tiler_running_scroll")
                        .max_height(200.0)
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
                                            "Firefox",
                                            ACCENT_ORANGE,
                                            BG_ORANGE_SOFT,
                                        ),
                                        EngineType::Chromium => theme::pill_badge(
                                            ui,
                                            "Chrome",
                                            ACCENT_CYAN,
                                            BG_CYAN_SOFT,
                                        ),
                                    }
                                });
                            }
                        });
                }
            });

            ui.add_space(14.0);
            let tiling_busy = self.tiling_busy;
            let can_tile = !tiling_busy && !running_profiles.is_empty();
            let tile_disabled_hint = if running_profiles.is_empty() {
                "Chưa có hồ sơ nào đang mở"
            } else {
                "Đang sắp xếp cửa sổ..."
            };
            if ui
                .add_enabled(
                    can_tile,
                    egui::Button::new(theme::bold_text(
                        if tiling_busy {
                            "Đang xếp cửa sổ..."
                        } else {
                            "Xếp cửa sổ ngay"
                        },
                        13.5,
                        egui::Color32::WHITE,
                    ))
                    .fill(ACCENT_INDIGO)
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(8))
                    .min_size(Vec2::new(190.0, 36.0)),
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
                    profile_ids: ids,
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
            // Live Status Strip
            let (banner_bg, dot_col, title_txt, detail_txt) = if sync_active {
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
                    format!("Đang đồng bộ · Cửa sổ chính: {master_name}"),
                    format!(
                        "{}/{} cửa sổ phụ đang nhận lệnh · {} thao tác đã đồng bộ",
                        self.sync_status.connected_slaves.len(),
                        self.sync_status.slave_ids.len(),
                        self.sync_status.events_forwarded
                    ),
                )
            } else {
                (
                    theme::BG_CARD_HOVER,
                    TEXT_MUTED,
                    "Chưa bật đồng bộ thao tác".to_string(),
                    "Thao tác chuột & bàn phím trên cửa sổ chính sẽ tự động lặp lại trên các cửa sổ phụ."
                        .to_string(),
                )
            };

            Frame::NONE
                .fill(banner_bg)
                .stroke(Stroke::NONE)
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(14, 10))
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
                ui.add_space(8.0);
                theme::alert_banner(ui, err, ACCENT_ROSE, BG_ROSE_SOFT, ACCENT_ROSE);
            }

            ui.add_space(14.0);

            // Bước 1: Master + 1-click Sync-mode launcher
            ui.horizontal(|ui| {
                ui.label(theme::bold_text(
                    "Bước 1 — Chọn cửa sổ chính (Master)",
                    13.0,
                    TEXT_PRIMARY,
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let btn_lbl = if self.sync_ui.show_debug_launcher {
                        "Ẩn danh sách mở nhanh"
                    } else {
                        "Mở hồ sơ ở chế độ Đồng bộ"
                    };
                    if theme::secondary_button(ui, btn_lbl).clicked() {
                        self.sync_ui.show_debug_launcher = !self.sync_ui.show_debug_launcher;
                    }
                });
            });

            if self.sync_ui.show_debug_launcher {
                ui.add_space(6.0);
                theme::inset_row_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    if stopped_profiles.is_empty() {
                        ui.label(theme::muted_text("Không có hồ sơ nào đang dừng.", 12.0));
                    } else {
                        ui.label(theme::muted_text(
                            "Chọn các hồ sơ cần mở kèm chế độ Đồng bộ:",
                            11.5,
                        ));
                        ui.add_space(4.0);
                        egui::ScrollArea::vertical()
                            .id_salt("sync_stopped_scroll")
                            .max_height(120.0)
                            .show(ui, |ui| {
                                for p in &stopped_profiles {
                                    let id = p.profile.id.clone();
                                    let mut checked =
                                        self.sync_ui.launch_debug_selected_ids.contains(&id);
                                    if ui
                                        .checkbox(
                                            &mut checked,
                                            format!(
                                                "{} ({})",
                                                p.profile.name,
                                                match p.profile.engine {
                                                    EngineType::Camoucat => "Firefox",
                                                    EngineType::Chromium => "Chrome",
                                                }
                                            ),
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
                                "Đang mở..."
                            } else {
                                "Mở các hồ sơ đã chọn"
                            };
                            if theme::primary_button(ui, lbl).clicked() {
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
                });
            }

            ui.add_space(6.0);
            let master_label = if self.sync_ui.master_id.is_empty() {
                "Chưa có cửa sổ nào đang mở chế độ Đồng bộ".to_string()
            } else {
                debug_profiles
                    .iter()
                    .find(|p| p.profile.id == self.sync_ui.master_id)
                    .map(|p| {
                        format!(
                            "{} ({})",
                            p.profile.name,
                            match p.profile.engine {
                                EngineType::Camoucat => "Firefox",
                                EngineType::Chromium => "Chrome",
                            }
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
                                "{} ({})",
                                p.profile.name,
                                match p.profile.engine {
                                    EngineType::Camoucat => "Firefox",
                                    EngineType::Chromium => "Chrome",
                                }
                            ),
                        );
                    }
                });

            ui.add_space(14.0);

            // Bước 2: Slaves Checklist
            let slave_candidates: Vec<&ProfileView> = debug_profiles
                .iter()
                .filter(|p| p.profile.id != self.sync_ui.master_id)
                .collect();

            ui.horizontal(|ui| {
                ui.label(theme::bold_text(
                    format!(
                        "Bước 2 — Chọn cửa sổ phụ nhận lệnh ({})",
                        slave_candidates.len()
                    ),
                    13.0,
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
            ui.add_space(4.0);

            theme::inset_row_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                if slave_candidates.is_empty() {
                    ui.label(theme::muted_text(
                        "Mở ít nhất 2 hồ sơ ở chế độ Đồng bộ để chọn cửa sổ chính và cửa sổ phụ.",
                        12.0,
                    ));
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("sync_slaves_scroll")
                        .max_height(130.0)
                        .show(ui, |ui| {
                            for p in &slave_candidates {
                                let id = p.profile.id.clone();
                                let mut checked = self.sync_ui.slave_ids.contains(&id);
                                if ui
                                    .checkbox(
                                        &mut checked,
                                        format!(
                                            "{} ({})",
                                            p.profile.name,
                                            match p.profile.engine {
                                                EngineType::Camoucat => "Firefox",
                                                EngineType::Chromium => "Chrome",
                                            }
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

            // Collapsed Random Jitter toggle
            let jitter_lbl = if self.sync_ui.show_jitter {
                "v Độ trễ ngẫu nhiên (Chống phát hiện bot)"
            } else {
                "> Độ trễ ngẫu nhiên (Chống phát hiện bot)"
            };
            if theme::ghost_button(ui, jitter_lbl).clicked() {
                self.sync_ui.show_jitter = !self.sync_ui.show_jitter;
            }
            if self.sync_ui.show_jitter {
                ui.add_space(4.0);
                theme::inset_row_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new("Độ trễ tối thiểu:")
                                .size(12.0)
                                .color(TEXT_SECONDARY),
                        );
                        if ui
                            .add(
                                egui::DragValue::new(&mut self.sync_ui.jitter_min_ms)
                                    .range(0..=2000)
                                    .speed(5)
                                    .suffix(" ms"),
                            )
                            .changed()
                        {
                            self.sync_ui.jitter_dirty = true;
                        }
                        ui.add_space(10.0);
                        ui.label(RichText::new("Tối đa:").size(12.0).color(TEXT_SECONDARY));
                        if ui
                            .add(
                                egui::DragValue::new(&mut self.sync_ui.jitter_max_ms)
                                    .range(0..=3000)
                                    .speed(5)
                                    .suffix(" ms"),
                            )
                            .changed()
                        {
                            self.sync_ui.jitter_dirty = true;
                        }
                        if self.sync_ui.jitter_max_ms < self.sync_ui.jitter_min_ms {
                            self.sync_ui.jitter_max_ms = self.sync_ui.jitter_min_ms;
                        }
                        ui.add_space(10.0);
                        ui.label(
                            RichText::new("Lệch vị trí click:")
                                .size(12.0)
                                .color(TEXT_SECONDARY),
                        );
                        if ui
                            .add(
                                egui::DragValue::new(&mut self.sync_ui.click_jitter_px)
                                    .range(0..=20)
                                    .prefix("±")
                                    .suffix(" px"),
                            )
                            .changed()
                        {
                            self.sync_ui.jitter_dirty = true;
                        }
                    });
                });
            }

            ui.add_space(14.0);

            // Bước 3: Start / Stop + Quick URL Broadcast
            ui.label(theme::bold_text(
                "Bước 3 — Điều khiển đồng bộ",
                13.0,
                TEXT_PRIMARY,
            ));
            ui.add_space(6.0);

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
                            "Bắt đầu đồng bộ"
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
                            "Dừng đồng bộ"
                        };
                        if theme::danger_button(ui, lbl).clicked() {
                            self.spawn_stop_sync(ctx);
                        }
                    });
                }
            });

            ui.add_space(12.0);
            theme::section_divider(ui);

            // Quick Broadcast Bar
            ui.label(theme::bold_text("Mở URL đồng loạt", 12.5, TEXT_SECONDARY));
            ui.add_space(4.0);
            let broadcast_busy = self.sync_broadcast_busy;
            let can_broadcast = sync_active && !broadcast_busy;
            let mut trigger_broadcast = false;
            ui.horizontal(|ui| {
                let input_w = (ui.available_width() - 165.0).clamp(140.0, 520.0);
                let url_resp = ui.add(
                    egui::TextEdit::singleline(&mut self.sync_ui.broadcast_url)
                        .desired_width(input_w)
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
                    if theme::secondary_button(ui, "Tải lại").clicked() {
                        self.spawn_sync_nav_action(ctx, "reload");
                    }
                    if theme::secondary_button(ui, "Quay lại").clicked() {
                        self.spawn_sync_nav_action(ctx, "back");
                    }
                    if theme::secondary_button(ui, "Tiến tới").clicked() {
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
