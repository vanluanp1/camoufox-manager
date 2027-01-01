use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke, Vec2};

use crate::backup;
use crate::fingerprint;
use crate::models::{
    AddProxyReq, ArrangeWindowsReq, BulkProfileAction, BulkProfileReq, CookieItem, CorePolicy,
    CreateProfileReq, EngineType, FingerprintConfig, ImportCookiesReq, LaunchProfileReq, OsTarget,
    ProfileView, ProxyStatus, UpdateProfileReq,
};
use crate::service;
use crate::window_tiler;

use super::theme::{
    self, ACCENT_AMBER, ACCENT_CYAN, ACCENT_EMERALD, ACCENT_INDIGO, ACCENT_ORANGE, ACCENT_ROSE,
    BG_AMBER_SOFT, BG_CARD, BG_CARD_HOVER, BG_CYAN_SOFT, BG_EMERALD_SOFT, BG_INDIGO_SOFT, BG_INPUT,
    BG_ORANGE_SOFT, BG_ROSE_SOFT, BG_ROW_ALT, BG_SLATE_SOFT, ROW_DIVIDER, STROKE_SUBTLE,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use super::{CamoufoxApp, GuiEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EngineFilter {
    #[default]
    All,
    Camoucat,
    Chromium,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProxyInputMode {
    #[default]
    Direct,
    Existing,
    InlineNew,
}

#[derive(Debug, Clone)]
pub struct ProfileEditorModal {
    pub editing_id: Option<String>,
    pub name: String,
    pub engine: EngineType,
    pub os_target: OsTarget,
    pub group_name: String,
    pub tags_input: String,
    pub proxy_mode: ProxyInputMode,
    pub proxy_id: String,
    pub inline_proxy_input: String,
    pub inline_proxy_name: String,
    pub core_policy: CorePolicy,
    pub pinned_core_version: String,
    pub notes: String,
    pub enable_debug: bool,
    pub fingerprint: FingerprintConfig,
    pub fingerprint_json: String,
    pub show_advanced: bool,
    pub show_fingerprint_json: bool,
    pub os_fp_notice: Option<String>,
    pub error: Option<String>,
    pub saving: bool,
}

impl ProfileEditorModal {
    pub fn new_create(active_camoucat_ver: Option<&str>) -> Self {
        let host_os = OsTarget::current_host();
        let fp =
            fingerprint::generate_fingerprint(EngineType::Camoucat, host_os, active_camoucat_ver);
        let fp_json = serde_json::to_string_pretty(&fp).unwrap_or_default();
        Self {
            editing_id: None,
            name: String::new(),
            engine: EngineType::Camoucat,
            os_target: host_os,
            group_name: String::new(),
            tags_input: String::new(),
            proxy_mode: ProxyInputMode::Direct,
            proxy_id: String::new(),
            inline_proxy_input: String::new(),
            inline_proxy_name: String::new(),
            core_policy: CorePolicy::Auto,
            pinned_core_version: String::new(),
            notes: String::new(),
            enable_debug: false,
            fingerprint: fp,
            fingerprint_json: fp_json,
            show_advanced: false,
            show_fingerprint_json: false,
            os_fp_notice: None,
            error: None,
            saving: false,
        }
    }

    pub fn from_profile(view: &ProfileView, enable_debug: bool) -> Self {
        let p = &view.profile;
        let fp_json = serde_json::to_string_pretty(&p.fingerprint).unwrap_or_default();
        let proxy_id = p.proxy_id.clone().unwrap_or_default();
        let proxy_mode = if proxy_id.is_empty() {
            ProxyInputMode::Direct
        } else {
            ProxyInputMode::Existing
        };
        Self {
            editing_id: Some(p.id.clone()),
            name: p.name.clone(),
            engine: p.engine,
            os_target: p.os_target,
            group_name: p.group_name.clone(),
            tags_input: p.tags.join(", "),
            proxy_mode,
            proxy_id,
            inline_proxy_input: String::new(),
            inline_proxy_name: String::new(),
            core_policy: p.core_policy,
            pinned_core_version: p.pinned_core_version.clone().unwrap_or_default(),
            notes: p.notes.clone(),
            enable_debug,
            fingerprint: p.fingerprint.clone(),
            fingerprint_json: fp_json,
            show_advanced: false,
            show_fingerprint_json: false,
            os_fp_notice: None,
            error: None,
            saving: false,
        }
    }

    pub fn regenerate_fingerprint(&mut self, active_ver: Option<&str>) {
        let ver = self.effective_core_version(active_ver);
        let fp = fingerprint::generate_fingerprint(self.engine, self.os_target, ver);
        self.fingerprint_json = serde_json::to_string_pretty(&fp).unwrap_or_default();
        self.fingerprint = fp;
    }

    pub fn effective_core_version<'a>(&'a self, active_ver: Option<&'a str>) -> Option<&'a str> {
        match self.core_policy {
            CorePolicy::Pin => {
                let v = self.pinned_core_version.trim();
                if v.is_empty() {
                    active_ver
                } else {
                    Some(v)
                }
            }
            CorePolicy::Auto => active_ver,
        }
    }

    pub fn sync_fingerprint_core_version(&mut self, active_ver: Option<&str>) -> bool {
        let Some(target_ver) = self.effective_core_version(active_ver).map(str::to_string) else {
            return false;
        };
        let changed = fingerprint::smart_ua_sync(&mut self.fingerprint, self.engine, &target_ver);
        if changed {
            self.fingerprint_json =
                serde_json::to_string_pretty(&self.fingerprint).unwrap_or_default();
        }
        changed
    }
}

#[derive(Debug, Clone)]
pub struct CookiesModalState {
    pub profile_id: String,
    pub profile_name: String,
    pub json_text: String,
    pub cookie_count: usize,
    pub loading: bool,
    pub importing: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub enum BulkAssignModal {
    Proxy {
        ids: Vec<String>,
        selected_proxy_id: String,
    },
    Group {
        ids: Vec<String>,
        group_name: String,
    },
}

#[derive(Debug, Clone)]
pub enum DeleteConfirmTarget {
    Single { id: String, name: String },
    Bulk { ids: Vec<String> },
}

#[derive(Debug, Default)]
pub struct ProfilesViewState {
    pub search: String,
    pub engine_filter: EngineFilter,
    pub group_filter: String, // "" means all
    pub selected_ids: HashSet<String>,
    pub editor: Option<ProfileEditorModal>,
    pub cookies_modal: Option<CookiesModalState>,
    pub bulk_assign_modal: Option<BulkAssignModal>,
    pub delete_confirm: Option<DeleteConfirmTarget>,
}

impl CamoufoxApp {
    pub fn open_create_profile_modal(&mut self) {
        let active_ver = self.active_version_for(EngineType::Camoucat);
        self.profiles_ui.editor = Some(ProfileEditorModal::new_create(active_ver.as_deref()));
    }

    pub(crate) fn active_version_for(&self, engine: EngineType) -> Option<String> {
        self.cores.as_ref().and_then(|c| match engine {
            EngineType::Camoucat => c.camoucat.active_version.clone(),
            EngineType::Chromium => c.chromium.active_version.clone(),
        })
    }

    fn installed_versions_for(&self, engine: EngineType) -> Vec<String> {
        self.cores
            .as_ref()
            .map(|c| {
                let list = match engine {
                    EngineType::Camoucat => &c.camoucat.installed,
                    EngineType::Chromium => &c.chromium.installed,
                };
                list.iter().map(|v| v.version.clone()).collect()
            })
            .unwrap_or_default()
    }

    pub fn render_profiles_view(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        // Unified sleek toolbar: Search + Engine segmented filter + Group dropdown + Quick Grid Arrange
        let groups: Vec<String> = self
            .profiles
            .iter()
            .map(|p| p.profile.group_name.trim())
            .filter(|g| !g.is_empty())
            .map(ToString::to_string)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if !self.profiles_ui.group_filter.is_empty()
            && !groups.contains(&self.profiles_ui.group_filter)
        {
            self.profiles_ui.group_filter.clear();
        }
        let selected_group_label = if self.profiles_ui.group_filter.is_empty() {
            format!("Tất cả nhóm ({})", groups.len())
        } else {
            self.profiles_ui.group_filter.clone()
        };

        Frame::NONE
            .fill(BG_CARD)
            .stroke(Stroke::new(1.0_f32, STROKE_SUBTLE))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let wide_toolbar = ui.available_width() >= 960.0;
                let search_w = if wide_toolbar { 215.0 } else { 190.0 };

                let render_left_filters = |ui: &mut egui::Ui, app: &mut CamoufoxApp| {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.profiles_ui.search)
                            .desired_width(search_w)
                            .hint_text("Tìm hồ sơ, nhóm, proxy..."),
                    );

                    theme::segmented_track(ui, |ui| {
                        if theme::segmented_button(
                            ui,
                            "Tất cả",
                            app.profiles_ui.engine_filter == EngineFilter::All,
                        )
                        .clicked()
                        {
                            app.profiles_ui.engine_filter = EngineFilter::All;
                        }
                        if theme::segmented_button(
                            ui,
                            "Firefox",
                            app.profiles_ui.engine_filter == EngineFilter::Camoucat,
                        )
                        .clicked()
                        {
                            app.profiles_ui.engine_filter = EngineFilter::Camoucat;
                        }
                        if theme::segmented_button(
                            ui,
                            "Chrome",
                            app.profiles_ui.engine_filter == EngineFilter::Chromium,
                        )
                        .clicked()
                        {
                            app.profiles_ui.engine_filter = EngineFilter::Chromium;
                        }
                    });

                    egui::ComboBox::from_id_salt("profile_group_filter_combo")
                        .selected_text(&selected_group_label)
                        .width(135.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut app.profiles_ui.group_filter,
                                String::new(),
                                format!("Tất cả nhóm ({})", groups.len()),
                            );
                            for grp in &groups {
                                ui.selectable_value(
                                    &mut app.profiles_ui.group_filter,
                                    grp.clone(),
                                    grp,
                                );
                            }
                        });
                };

                if wide_toolbar {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        render_left_filters(ui, self);

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            if theme::row_ghost_button(ui, "4×2", TEXT_SECONDARY).clicked() {
                                self.spawn_quick_arrange(ctx, Some(4), Some(2));
                            }
                            if theme::row_ghost_button(ui, "3×2", TEXT_SECONDARY).clicked() {
                                self.spawn_quick_arrange(ctx, Some(3), Some(2));
                            }
                            if theme::row_ghost_button(ui, "2×2", TEXT_SECONDARY).clicked() {
                                self.spawn_quick_arrange(ctx, Some(2), Some(2));
                            }
                            if theme::row_ghost_button(ui, "Tự động", TEXT_SECONDARY)
                                .on_hover_text("Xếp cửa sổ tự động mọi hồ sơ đang mở")
                                .clicked()
                            {
                                self.spawn_quick_arrange(ctx, None, None);
                            }
                            ui.label(RichText::new("Xếp cửa sổ:").size(11.5).color(TEXT_MUTED));
                        });
                    });
                } else {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                        render_left_filters(ui, self);
                    });
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                        ui.label(RichText::new("Xếp cửa sổ:").size(11.5).color(TEXT_MUTED));
                        if theme::row_ghost_button(ui, "Tự động", TEXT_SECONDARY)
                            .on_hover_text("Xếp cửa sổ tự động mọi hồ sơ đang mở")
                            .clicked()
                        {
                            self.spawn_quick_arrange(ctx, None, None);
                        }
                        if theme::row_ghost_button(ui, "2×2", TEXT_SECONDARY).clicked() {
                            self.spawn_quick_arrange(ctx, Some(2), Some(2));
                        }
                        if theme::row_ghost_button(ui, "3×2", TEXT_SECONDARY).clicked() {
                            self.spawn_quick_arrange(ctx, Some(3), Some(2));
                        }
                        if theme::row_ghost_button(ui, "4×2", TEXT_SECONDARY).clicked() {
                            self.spawn_quick_arrange(ctx, Some(4), Some(2));
                        }
                    });
                }
            });

        ui.add_space(10.0);

        // Filter profiles BEFORE Bulk Action Bar so bulk actions only target visible rows
        let filtered = filter_profiles(
            &self.profiles,
            &self.profiles_ui.search,
            self.profiles_ui.engine_filter,
            &self.profiles_ui.group_filter,
        );
        let visible_selected_ids =
            visible_selected_profile_ids(&filtered, &self.profiles_ui.selected_ids);

        // Contextual Bulk Action Bar (scoped strictly to visible filtered rows)
        if !visible_selected_ids.is_empty() {
            let visible_count = visible_selected_ids.len();
            let bulk_busy = self.bulk_busy;
            Frame::NONE
                .fill(BG_INDIGO_SOFT)
                .stroke(Stroke::new(1.0_f32, ACCENT_INDIGO.linear_multiply(0.55)))
                .corner_radius(CornerRadius::same(9))
                .inner_margin(Margin::symmetric(12, 7))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        theme::pill_badge(
                            ui,
                            &format!("{visible_count} đã chọn"),
                            Color32::WHITE,
                            ACCENT_INDIGO,
                        );
                        if theme::ghost_button(ui, "Bỏ chọn").clicked() {
                            for id in &visible_selected_ids {
                                self.profiles_ui.selected_ids.remove(id);
                            }
                        }
                        ui.separator();

                        ui.add_enabled_ui(!bulk_busy, |ui| {
                            if theme::emerald_button(ui, "Mở").clicked() {
                                self.spawn_bulk_profiles(
                                    ctx,
                                    BulkProfileReq {
                                        action: BulkProfileAction::Launch,
                                        ids: visible_selected_ids.clone(),
                                        proxy_id: None,
                                        group_name: None,
                                        enable_debug: false,
                                        confirm: false,
                                    },
                                );
                            }
                            if theme::amber_button(ui, "Đóng").clicked() {
                                self.spawn_bulk_profiles(
                                    ctx,
                                    BulkProfileReq {
                                        action: BulkProfileAction::Stop,
                                        ids: visible_selected_ids.clone(),
                                        proxy_id: None,
                                        group_name: None,
                                        enable_debug: false,
                                        confirm: false,
                                    },
                                );
                            }
                            if theme::secondary_button(ui, "Gán Proxy").clicked() {
                                self.profiles_ui.bulk_assign_modal = Some(BulkAssignModal::Proxy {
                                    ids: visible_selected_ids.clone(),
                                    selected_proxy_id: String::new(),
                                });
                            }
                            if theme::secondary_button(ui, "Gán Nhóm").clicked() {
                                self.profiles_ui.bulk_assign_modal = Some(BulkAssignModal::Group {
                                    ids: visible_selected_ids.clone(),
                                    group_name: String::new(),
                                });
                            }
                            if theme::danger_button(ui, "Xóa").clicked() {
                                self.profiles_ui.delete_confirm = Some(DeleteConfirmTarget::Bulk {
                                    ids: visible_selected_ids.clone(),
                                });
                            }
                        });

                        if bulk_busy {
                            ui.label(theme::muted_text("Đang xử lý hàng loạt...", 12.0));
                        }
                    });
                });
            ui.add_space(10.0);
        }

        // Full-Width Proportional Profiles Table Card (spans 100% available width — zero dead void)
        theme::table_card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());

            if filtered.is_empty() {
                ui.add_space(40.0);
                ui.vertical_centered(|ui| {
                    let msg = if self.profiles.is_empty() {
                        "Chưa có profile nào. Nhấn \"+ Tạo Profile\" để khởi tạo profile Camoucat hoặc Chromium đầu tiên."
                    } else {
                        "Không tìm thấy profile phù hợp với bộ lọc hiện tại."
                    };
                    ui.label(theme::muted_text(msg, 13.5));
                    if self.profiles.is_empty() {
                        ui.add_space(12.0);
                        if theme::primary_button(ui, "+ Tạo Profile ngay").clicked() {
                            self.open_create_profile_modal();
                        }
                    }
                });
                ui.add_space(40.0);
                return;
            }

            let all_filtered_selected = !filtered.is_empty()
                && filtered
                    .iter()
                    .all(|v| self.profiles_ui.selected_ids.contains(&v.profile.id));

            let avail_w = ui.available_width().floor();
            let table_w = avail_w.max(720.0);
            let cols = compute_profile_table_columns(table_w);
            let col_widths = [
                cols.chk,
                cols.profile,
                cols.engine,
                cols.proxy,
                cols.status,
                cols.actions,
            ];
            let header_h = 34.0;
            let row_h = 60.0;

            let render_table_contents = |ui: &mut egui::Ui, app: &mut CamoufoxApp| {
                ui.set_min_width(table_w);
                ui.spacing_mut().item_spacing = Vec2::ZERO;

                // Sticky Header Row (exact full-width rect -> zero column collapse)
                let (hdr_rect, _) =
                    ui.allocate_exact_size(Vec2::new(table_w, header_h), egui::Sense::empty());
                ui.painter().rect_filled(
                    hdr_rect,
                    CornerRadius {
                        nw: 10,
                        ne: 10,
                        sw: 0,
                        se: 0,
                    },
                    BG_INPUT,
                );
                ui.painter().line_segment(
                    [hdr_rect.left_bottom(), hdr_rect.right_bottom()],
                    Stroke::new(1.0_f32, ROW_DIVIDER),
                );

                let hdr_cols = theme::slice_row_columns(hdr_rect, col_widths);
                theme::table_cell_mid_left(ui, hdr_cols[0], 12.0, |ui| {
                    let mut select_all = all_filtered_selected;
                    if ui.checkbox(&mut select_all, "").changed() {
                        if select_all {
                            for v in &filtered {
                                app.profiles_ui.selected_ids.insert(v.profile.id.clone());
                            }
                        } else {
                            for v in &filtered {
                                app.profiles_ui.selected_ids.remove(&v.profile.id);
                            }
                        }
                    }
                });
                theme::table_cell_mid_left(ui, hdr_cols[1], 8.0, |ui| {
                    ui.label(theme::bold_text("HỒ SƠ", 10.5, TEXT_MUTED));
                });
                theme::table_cell_mid_left(ui, hdr_cols[2], 8.0, |ui| {
                    ui.label(theme::bold_text("TRÌNH DUYỆT", 10.5, TEXT_MUTED));
                });
                theme::table_cell_mid_left(ui, hdr_cols[3], 8.0, |ui| {
                    ui.label(theme::bold_text("PROXY", 10.5, TEXT_MUTED));
                });
                theme::table_cell_mid_left(ui, hdr_cols[4], 8.0, |ui| {
                    ui.label(theme::bold_text("TRẠNG THÁI", 10.5, TEXT_MUTED));
                });
                theme::table_cell_mid_right(ui, hdr_cols[5], 16.0, |ui| {
                    ui.label(theme::bold_text("THAO TÁC", 10.5, TEXT_MUTED));
                });

                // Scrollable Body Rows
                egui::ScrollArea::vertical()
                    .id_salt("profiles_table_vscroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_min_width(table_w);
                        ui.spacing_mut().item_spacing = Vec2::ZERO;

                        for (idx, view) in filtered.iter().enumerate() {
                            let p = &view.profile;
                            let pid = p.id.clone();
                            let is_busy = app.busy_profiles.contains(&pid);
                            let is_cloning = app.cloning_profiles.contains(&pid);

                            let (row_rect, _) = ui.allocate_exact_size(
                                Vec2::new(table_w, row_h),
                                egui::Sense::empty(),
                            );
                            let hovered = ui.rect_contains_pointer(row_rect);
                            let row_bg = if hovered {
                                BG_CARD_HOVER
                            } else if idx % 2 == 1 {
                                BG_ROW_ALT
                            } else {
                                BG_CARD
                            };
                            ui.painter()
                                .rect_filled(row_rect, CornerRadius::ZERO, row_bg);
                            ui.painter().line_segment(
                                [row_rect.left_bottom(), row_rect.right_bottom()],
                                Stroke::new(1.0_f32, ROW_DIVIDER),
                            );

                            let row_cols = theme::slice_row_columns(row_rect, col_widths);

                            // 1. Checkbox
                            theme::table_cell_mid_left(ui, row_cols[0], 12.0, |ui| {
                                let mut checked = app.profiles_ui.selected_ids.contains(&pid);
                                if ui.checkbox(&mut checked, "").changed() {
                                    if checked {
                                        app.profiles_ui.selected_ids.insert(pid.clone());
                                    } else {
                                        app.profiles_ui.selected_ids.remove(&pid);
                                    }
                                }
                            });

                            // 2. Profile name + Group / Tags / Notes
                            let has_meta = !p.group_name.is_empty()
                                || !p.tags.is_empty()
                                || !p.notes.is_empty();
                            if has_meta {
                                theme::table_cell_stacked(ui, row_cols[1], 8.0, 7.0, |ui| {
                                    ui.spacing_mut().item_spacing.y = 4.0;
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        ui.add(
                                            egui::Label::new(theme::bold_text(
                                                &p.name,
                                                13.0,
                                                TEXT_PRIMARY,
                                            ))
                                            .truncate(),
                                        )
                                        .on_hover_text(&p.name);
                                        if view.running && view.debug_enabled {
                                            let dbg_label = view
                                                .debug_port
                                                .map(|dp| format!("Dbg:{dp}"))
                                                .unwrap_or_else(|| "Dbg".to_string());
                                            theme::pill_badge(
                                                ui,
                                                &dbg_label,
                                                ACCENT_AMBER,
                                                BG_AMBER_SOFT,
                                            );
                                        }
                                    });
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 5.0;
                                        if !p.group_name.is_empty() {
                                            theme::pill_badge(
                                                ui,
                                                &p.group_name,
                                                ACCENT_INDIGO,
                                                BG_INDIGO_SOFT,
                                            );
                                        }
                                        let max_tags = if p.group_name.is_empty() { 2 } else { 1 };
                                        for tag in p.tags.iter().take(max_tags) {
                                            ui.label(
                                                RichText::new(format!("#{tag}"))
                                                    .size(11.0)
                                                    .color(TEXT_MUTED),
                                            );
                                        }
                                        if p.tags.len() > max_tags {
                                            let extra = p.tags.len() - max_tags;
                                            let all_tags = p
                                                .tags
                                                .iter()
                                                .map(|t| format!("#{t}"))
                                                .collect::<Vec<_>>()
                                                .join(", ");
                                            ui.label(
                                                RichText::new(format!("+{extra}"))
                                                    .size(11.0)
                                                    .color(TEXT_MUTED),
                                            )
                                            .on_hover_text(all_tags);
                                        }
                                        if !p.notes.is_empty() {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&p.notes)
                                                        .size(11.0)
                                                        .color(TEXT_MUTED),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(&p.notes);
                                        }
                                    });
                                });
                            } else {
                                theme::table_cell_mid_left(ui, row_cols[1], 8.0, |ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    ui.add(
                                        egui::Label::new(theme::bold_text(
                                            &p.name,
                                            13.0,
                                            TEXT_PRIMARY,
                                        ))
                                        .truncate(),
                                    )
                                    .on_hover_text(&p.name);
                                    if view.running && view.debug_enabled {
                                        let dbg_label = view
                                            .debug_port
                                            .map(|dp| format!("Dbg:{dp}"))
                                            .unwrap_or_else(|| "Dbg".to_string());
                                        theme::pill_badge(
                                            ui,
                                            &dbg_label,
                                            ACCENT_AMBER,
                                            BG_AMBER_SOFT,
                                        );
                                    }
                                });
                            }

                            // 3. Browser + Version + OS (friendly Dolphin-style presentation)
                            theme::table_cell_stacked(ui, row_cols[2], 8.0, 7.0, |ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                let eff_ver = match p.core_policy {
                                    CorePolicy::Pin => p.pinned_core_version.as_deref(),
                                    CorePolicy::Auto => view.effective_core_version.as_deref(),
                                };
                                let major = eff_ver.map(compact_core_version);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    match p.engine {
                                        EngineType::Camoucat => {
                                            let lbl = match &major {
                                                Some(m) => format!("Firefox {m}"),
                                                None => "Firefox".to_string(),
                                            };
                                            theme::pill_badge(
                                                ui,
                                                &lbl,
                                                ACCENT_ORANGE,
                                                BG_ORANGE_SOFT,
                                            );
                                        }
                                        EngineType::Chromium => {
                                            let lbl = match &major {
                                                Some(m) => format!("Chrome {m}"),
                                                None => "Chrome".to_string(),
                                            };
                                            theme::pill_badge(
                                                ui,
                                                &lbl,
                                                ACCENT_CYAN,
                                                BG_CYAN_SOFT,
                                            );
                                        }
                                    }
                                });

                                let os_lbl = os_short_label(p.os_target);
                                let sub_lbl = match p.core_policy {
                                    CorePolicy::Pin => format!("{os_lbl} · Ghim bản"),
                                    CorePolicy::Auto => os_lbl.to_string(),
                                };
                                let full_tip = match p.core_policy {
                                    CorePolicy::Pin => format!(
                                        "{os_lbl} · Core ghim: {}",
                                        eff_ver.unwrap_or("?")
                                    ),
                                    CorePolicy::Auto => format!(
                                        "{os_lbl} · Tự động ({})",
                                        eff_ver.unwrap_or("Mới nhất")
                                    ),
                                };
                                ui.label(RichText::new(sub_lbl).size(11.0).color(TEXT_MUTED))
                                    .on_hover_text(full_tip);
                            });

                            // 4. Proxy
                            if let Some(px) = &view.proxy_summary {
                                let dot = match px.status {
                                    ProxyStatus::Live => ACCENT_EMERALD,
                                    ProxyStatus::Dead => ACCENT_ROSE,
                                    ProxyStatus::Unchecked => ACCENT_AMBER,
                                };
                                let cc = px
                                    .country
                                    .as_deref()
                                    .filter(|c| !c.is_empty())
                                    .unwrap_or("");
                                let endpoint = format!("{}:{}", px.host, px.port);
                                let full_tip = if cc.is_empty() {
                                    format!(
                                        "{}://{}:{} ({})",
                                        px.protocol.as_str(),
                                        px.host,
                                        px.port,
                                        px.status
                                    )
                                } else {
                                    format!(
                                        "{}://{}:{} [{}] ({})",
                                        px.protocol.as_str(),
                                        px.host,
                                        px.port,
                                        cc,
                                        px.status
                                    )
                                };
                                theme::table_cell_stacked(ui, row_cols[3], 8.0, 10.0, |ui| {
                                    ui.spacing_mut().item_spacing.y = 3.0;
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 5.0;
                                        let (r, _) = ui.allocate_exact_size(
                                            Vec2::splat(7.0),
                                            egui::Sense::hover(),
                                        );
                                        ui.painter().circle_filled(r.center(), 3.2, dot);
                                        ui.add(
                                            egui::Label::new(theme::mono_text(
                                                &endpoint,
                                                11.5,
                                                TEXT_PRIMARY,
                                            ))
                                            .truncate(),
                                        )
                                        .on_hover_text(&full_tip);
                                    });
                                    let sub = if cc.is_empty() {
                                        px.protocol.as_str().to_uppercase()
                                    } else {
                                        format!(
                                            "{} · {}",
                                            px.protocol.as_str().to_uppercase(),
                                            cc
                                        )
                                    };
                                    ui.label(RichText::new(sub).size(10.5).color(TEXT_MUTED));
                                });
                            } else {
                                theme::table_cell_mid_left(ui, row_cols[3], 8.0, |ui| {
                                    ui.label(
                                        RichText::new("Trực tiếp").size(12.0).color(TEXT_MUTED),
                                    );
                                });
                            }

                            // 5. Status
                            theme::table_cell_mid_left(ui, row_cols[4], 8.0, |ui| {
                                if view.running {
                                    let tip = format!(
                                        "PID: {}{}{}",
                                        view.pid
                                            .map(|n| n.to_string())
                                            .unwrap_or_else(|| "N/A".to_string()),
                                        view.relay_port
                                            .map(|rp| format!(" · Relay :{rp}"))
                                            .unwrap_or_default(),
                                        view.debug_port
                                            .map(|dp| format!(" · Debug :{dp}"))
                                            .unwrap_or_default(),
                                    );
                                    ui.scope(|ui| {
                                        theme::dot_pill_badge(
                                            ui,
                                            "Đang mở",
                                            ACCENT_EMERALD,
                                            ACCENT_EMERALD,
                                            BG_EMERALD_SOFT,
                                        );
                                    })
                                    .response
                                    .on_hover_text(tip);
                                } else {
                                    theme::dot_pill_badge(
                                        ui,
                                        "Đã dừng",
                                        TEXT_MUTED,
                                        TEXT_SECONDARY,
                                        BG_SLATE_SOFT,
                                    );
                                }
                            });

                            // 6. Actions (right-aligned flush inside rightmost column)
                            theme::table_cell_mid_right(ui, row_cols[5], 16.0, |ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;

                                if theme::row_ghost_button(
                                    ui,
                                    "Xóa",
                                    Color32::from_rgb(235, 110, 130),
                                )
                                .on_hover_text("Xóa hồ sơ")
                                .clicked()
                                {
                                    app.profiles_ui.delete_confirm =
                                        Some(DeleteConfirmTarget::Single {
                                            id: pid.clone(),
                                            name: p.name.clone(),
                                        });
                                }

                                if theme::row_ghost_button(ui, "Cookie", TEXT_SECONDARY)
                                    .on_hover_text("Xuất / Nhập Cookie")
                                    .clicked()
                                {
                                    app.open_cookies_modal(ctx, pid.clone(), p.name.clone());
                                }

                                ui.add_enabled_ui(!is_cloning, |ui| {
                                    if theme::row_ghost_button(
                                        ui,
                                        if is_cloning { "..." } else { "Nhân bản" },
                                        TEXT_SECONDARY,
                                    )
                                    .on_hover_text("Nhân bản hồ sơ")
                                    .clicked()
                                    {
                                        app.spawn_clone_profile(ctx, pid.clone());
                                    }
                                });

                                if theme::row_ghost_button(ui, "Sửa", TEXT_SECONDARY)
                                    .on_hover_text("Chỉnh sửa hồ sơ")
                                    .clicked()
                                {
                                    let dbg =
                                        app.debug_prefs.get(&pid).copied().unwrap_or(false);
                                    app.profiles_ui.editor =
                                        Some(ProfileEditorModal::from_profile(view, dbg));
                                }

                                ui.add_space(4.0);

                                if view.running {
                                    let label = if is_busy { "..." } else { "Dừng" };
                                    if ui
                                        .add_enabled(
                                            !is_busy,
                                            egui::Button::new(theme::bold_text(
                                                label,
                                                11.5,
                                                Color32::WHITE,
                                            ))
                                            .fill(Color32::from_rgb(180, 110, 14))
                                            .stroke(Stroke::NONE)
                                            .corner_radius(CornerRadius::same(6))
                                            .min_size(Vec2::new(48.0, 25.0)),
                                        )
                                        .on_hover_text("Đóng trình duyệt")
                                        .clicked()
                                    {
                                        app.spawn_stop_profile(ctx, pid.clone());
                                    }
                                } else {
                                    let label = if is_busy { "..." } else { "Mở" };
                                    if ui
                                        .add_enabled(
                                            !is_busy,
                                            egui::Button::new(theme::bold_text(
                                                label,
                                                11.5,
                                                Color32::WHITE,
                                            ))
                                            .fill(Color32::from_rgb(14, 152, 108))
                                            .stroke(Stroke::NONE)
                                            .corner_radius(CornerRadius::same(6))
                                            .min_size(Vec2::new(48.0, 25.0)),
                                        )
                                        .on_hover_text("Mở trình duyệt")
                                        .clicked()
                                    {
                                        let enable_dbg =
                                            app.debug_prefs.get(&pid).copied().unwrap_or(false);
                                        app.spawn_launch_profile(ctx, pid.clone(), enable_dbg);
                                    }
                                }
                            });
                        }
                    });
            };

            if avail_w < 720.0 {
                egui::ScrollArea::horizontal()
                    .id_salt("profiles_table_hscroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        render_table_contents(ui, self);
                    });
            } else {
                render_table_contents(ui, self);
            }
        });

        // Render modals
        self.render_profile_editor_modal(ctx);
        self.render_cookies_modal(ctx);
        self.render_bulk_assign_modal(ctx);
        self.render_delete_confirm_modal(ctx);
    }

    fn render_profile_editor_modal(&mut self, ctx: &egui::Context) {
        let Some(mut modal) = self.profiles_ui.editor.take() else {
            return;
        };

        let is_edit = modal.editing_id.is_some();
        let title = if is_edit {
            "Chỉnh sửa hồ sơ"
        } else {
            "Tạo hồ sơ mới"
        };

        let mut keep_open = true;
        let mut close_clicked = false;
        let mut submit_mode: Option<bool> = None; // Some(launch_after)
        let mut trigger_randomize = false;
        let mut trigger_sync_core_ua = false;

        let active_ver_for_engine = self.active_version_for(modal.engine);
        let installed_versions = self.installed_versions_for(modal.engine);
        let proxies_snapshot = self.proxies.clone();

        let max_modal_h = (ctx.screen_rect().height() - 100.0).max(280.0);
        let host_os = OsTarget::current_host();
        let os_option_label = |os: OsTarget| -> String {
            let base = os_short_label(os);
            if os == host_os {
                format!("{base} (Theo máy)")
            } else {
                base.to_string()
            }
        };

        egui::Window::new(title)
            .id(egui::Id::new("profile_editor_modal"))
            .collapsible(false)
            .resizable(true)
            .default_width(580.0)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(max_modal_h)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 10.0;

                        // Row 1: Name & Group (clean responsive 2-col, zero ui.columns)
                        theme::responsive_two_col(
                            ui,
                            12.0,
                            420.0,
                            0.62,
                            |ui| {
                                ui.label(theme::bold_text("Tên hồ sơ *", 12.0, TEXT_PRIMARY));
                                ui.add_space(3.0);
                                ui.add(
                                    egui::TextEdit::singleline(&mut modal.name)
                                        .desired_width(f32::INFINITY)
                                        .hint_text("VD: FB Ads US #01"),
                                );
                            },
                            |ui| {
                                ui.label(theme::bold_text("Nhóm", 12.0, TEXT_SECONDARY));
                                ui.add_space(3.0);
                                ui.add(
                                    egui::TextEdit::singleline(&mut modal.group_name)
                                        .desired_width(f32::INFINITY)
                                        .hint_text("VD: Marketing, Shop..."),
                                );
                            },
                        );

                        // Row 2: Browser Engine + Operating System
                        let mut row2_state = (&mut modal, &mut trigger_randomize);
                        theme::responsive_two_col_mut(
                            ui,
                            12.0,
                            420.0,
                            0.46,
                            &mut row2_state,
                            |(modal, trigger_randomize), ui| {
                                let label = if is_edit {
                                    "Trình duyệt (Đã khóa)"
                                } else {
                                    "Trình duyệt"
                                };
                                ui.label(theme::bold_text(label, 12.0, TEXT_PRIMARY));
                                ui.add_space(3.0);
                                ui.add_enabled_ui(!is_edit, |ui| {
                                    let prev_eng = modal.engine;
                                    theme::segmented_track(ui, |ui| {
                                        if theme::segmented_button(
                                            ui,
                                            "Chrome",
                                            modal.engine == EngineType::Chromium,
                                        )
                                        .clicked()
                                        {
                                            modal.engine = EngineType::Chromium;
                                        }
                                        if theme::segmented_button(
                                            ui,
                                            "Firefox",
                                            modal.engine == EngineType::Camoucat,
                                        )
                                        .clicked()
                                        {
                                            modal.engine = EngineType::Camoucat;
                                        }
                                    });
                                    if modal.engine != prev_eng {
                                        modal.pinned_core_version.clear();
                                        **trigger_randomize = true;
                                    }
                                });
                            },
                            |(modal, trigger_randomize), ui| {
                                ui.label(theme::bold_text("Hệ điều hành", 12.0, TEXT_PRIMARY));
                                ui.add_space(3.0);
                                let prev_os = modal.os_target;
                                egui::ComboBox::from_id_salt("editor_os_combo")
                                    .selected_text(os_option_label(modal.os_target))
                                    .width(ui.available_width())
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut modal.os_target,
                                            OsTarget::Linux,
                                            os_option_label(OsTarget::Linux),
                                        );
                                        ui.selectable_value(
                                            &mut modal.os_target,
                                            OsTarget::Windows,
                                            os_option_label(OsTarget::Windows),
                                        );
                                        ui.selectable_value(
                                            &mut modal.os_target,
                                            OsTarget::Macos,
                                            os_option_label(OsTarget::Macos),
                                        );
                                    });
                                if modal.os_target != prev_os {
                                    **trigger_randomize = true;
                                    if is_edit {
                                        modal.os_fp_notice = Some(format!(
                                            "Đã tự cập nhật cấu hình trình duyệt theo hệ điều hành {}.",
                                            os_short_label(modal.os_target)
                                        ));
                                    }
                                }
                            },
                        );

                        // Row 3: 3-Mode Inline Proxy Switcher
                        ui.label(theme::bold_text("Proxy", 12.0, TEXT_PRIMARY));
                        theme::inset_row_frame().show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 8.0;

                            theme::segmented_track(ui, |ui| {
                                if theme::segmented_button(
                                    ui,
                                    "Trực tiếp",
                                    modal.proxy_mode == ProxyInputMode::Direct,
                                )
                                .clicked()
                                {
                                    modal.proxy_mode = ProxyInputMode::Direct;
                                }
                                let saved_lbl =
                                    format!("Chọn từ kho ({})", proxies_snapshot.len());
                                if theme::segmented_button(
                                    ui,
                                    &saved_lbl,
                                    modal.proxy_mode == ProxyInputMode::Existing,
                                )
                                .clicked()
                                {
                                    modal.proxy_mode = ProxyInputMode::Existing;
                                    if modal.proxy_id.is_empty() {
                                        if let Some(first) = proxies_snapshot.first() {
                                            modal.proxy_id = first.id.clone();
                                        }
                                    }
                                }
                                if theme::segmented_button(
                                    ui,
                                    "+ Nhập Proxy",
                                    modal.proxy_mode == ProxyInputMode::InlineNew,
                                )
                                .clicked()
                                {
                                    modal.proxy_mode = ProxyInputMode::InlineNew;
                                }
                            });

                            match modal.proxy_mode {
                                ProxyInputMode::Direct => {
                                    ui.label(theme::muted_text(
                                        "Dùng mạng trực tiếp của máy (có thể gắn Proxy sau bất cứ lúc nào).",
                                        11.5,
                                    ));
                                }
                                ProxyInputMode::Existing => {
                                    if proxies_snapshot.is_empty() {
                                        ui.horizontal(|ui| {
                                            ui.label(theme::muted_text(
                                                "Kho Proxy đang trống.",
                                                12.0,
                                            ));
                                            if theme::compact_button(
                                                ui,
                                                "+ Nhập Proxy mới",
                                                BG_INDIGO_SOFT,
                                                ACCENT_INDIGO,
                                            )
                                            .clicked()
                                            {
                                                modal.proxy_mode = ProxyInputMode::InlineNew;
                                            }
                                        });
                                    } else {
                                        let current_proxy_label = if modal.proxy_id.is_empty() {
                                            "Chọn 1 proxy...".to_string()
                                        } else {
                                            proxies_snapshot
                                                .iter()
                                                .find(|p| p.id == modal.proxy_id)
                                                .map(|p| {
                                                    let cc = p
                                                        .country
                                                        .as_deref()
                                                        .filter(|s| !s.is_empty())
                                                        .map(|s| format!(" [{s}]"))
                                                        .unwrap_or_default();
                                                    format!(
                                                        "{} {}:{}{} ({})",
                                                        p.protocol.as_str().to_uppercase(),
                                                        p.host,
                                                        p.port,
                                                        cc,
                                                        p.status
                                                    )
                                                })
                                                .unwrap_or_else(|| modal.proxy_id.clone())
                                        };
                                        egui::ComboBox::from_id_salt("editor_proxy_combo")
                                            .selected_text(current_proxy_label)
                                            .width(ui.available_width())
                                            .show_ui(ui, |ui| {
                                                for px in &proxies_snapshot {
                                                    let cc = px
                                                        .country
                                                        .as_deref()
                                                        .filter(|s| !s.is_empty())
                                                        .map(|s| format!(" [{s}]"))
                                                        .unwrap_or_default();
                                                    let txt = format!(
                                                        "{} {}:{}{} ({})",
                                                        px.protocol.as_str().to_uppercase(),
                                                        px.host,
                                                        px.port,
                                                        cc,
                                                        px.status
                                                    );
                                                    ui.selectable_value(
                                                        &mut modal.proxy_id,
                                                        px.id.clone(),
                                                        txt,
                                                    );
                                                }
                                            });
                                    }
                                }
                                ProxyInputMode::InlineNew => {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut modal.inline_proxy_input)
                                            .font(egui::TextStyle::Monospace)
                                            .desired_width(f32::INFINITY)
                                            .hint_text(
                                                "host:port:user:pass hoặc socks5://user:pass@host:port",
                                            ),
                                    );
                                    ui.add(
                                        egui::TextEdit::singleline(&mut modal.inline_proxy_name)
                                            .desired_width(f32::INFINITY)
                                            .hint_text(
                                                "Tên gợi nhớ (tùy chọn, VD: Proxy US #1)",
                                            ),
                                    );
                                    ui.label(
                                        RichText::new(
                                            "Tự động lưu vào kho và tự đồng bộ múi giờ khi mở hồ sơ.",
                                        )
                                        .size(11.0)
                                        .color(TEXT_MUTED),
                                    );
                                }
                            }
                        });

                        // Row 4: Notes (single clean line)
                        ui.add(
                            egui::TextEdit::singleline(&mut modal.notes)
                                .desired_width(f32::INFINITY)
                                .hint_text("Ghi chú (tùy chọn)..."),
                        );

                        // Row 5: Collapsed Advanced Options (Tags, Core Policy, Debug Sync, Fingerprint)
                        let adv_lbl = if modal.show_advanced {
                            "v Ẩn tùy chọn nâng cao"
                        } else {
                            "> Tùy chọn nâng cao (Thẻ, Phiên bản Core, Đồng bộ, Fingerprint)"
                        };
                        if theme::ghost_button(ui, adv_lbl).clicked() {
                            modal.show_advanced = !modal.show_advanced;
                        }

                        if let Some(notice) = &modal.os_fp_notice {
                            ui.label(RichText::new(notice).size(11.5).color(ACCENT_CYAN));
                        }

                        if modal.show_advanced {
                            theme::inset_row_frame().show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.spacing_mut().item_spacing.y = 9.0;

                                theme::responsive_two_col(
                                    ui,
                                    12.0,
                                    400.0,
                                    0.5,
                                    |ui| {
                                        ui.label(theme::bold_text(
                                            "Thẻ (phân cách dấu phẩy)",
                                            11.5,
                                            TEXT_SECONDARY,
                                        ));
                                        ui.add_space(3.0);
                                        ui.add(
                                            egui::TextEdit::singleline(&mut modal.tags_input)
                                                .desired_width(f32::INFINITY)
                                                .hint_text("us, warm, vip"),
                                        );
                                    },
                                    |ui| {
                                        ui.label(theme::bold_text(
                                            "Phiên bản Core",
                                            11.5,
                                            TEXT_SECONDARY,
                                        ));
                                        ui.add_space(3.0);
                                        let prev_policy = modal.core_policy;
                                        let prev_pin = modal.pinned_core_version.clone();
                                        theme::segmented_track(ui, |ui| {
                                            if theme::segmented_button(
                                                ui,
                                                "Tự động",
                                                modal.core_policy == CorePolicy::Auto,
                                            )
                                            .clicked()
                                            {
                                                modal.core_policy = CorePolicy::Auto;
                                            }
                                            if theme::segmented_button(
                                                ui,
                                                "Ghim bản",
                                                modal.core_policy == CorePolicy::Pin,
                                            )
                                            .clicked()
                                            {
                                                modal.core_policy = CorePolicy::Pin;
                                                if modal.pinned_core_version.is_empty() {
                                                    if let Some(v) = installed_versions.first() {
                                                        modal.pinned_core_version = v.clone();
                                                    }
                                                }
                                            }
                                        });
                                        if modal.core_policy == CorePolicy::Pin {
                                            ui.add_space(4.0);
                                            ui.horizontal(|ui| {
                                                let pin_w = (ui.available_width() - 102.0)
                                                    .clamp(90.0, 160.0);
                                                ui.add(
                                                    egui::TextEdit::singleline(
                                                        &mut modal.pinned_core_version,
                                                    )
                                                    .desired_width(pin_w)
                                                    .hint_text("VD: 159.0-beta.48"),
                                                );
                                                if !installed_versions.is_empty() {
                                                    egui::ComboBox::from_id_salt(
                                                        "editor_pin_ver_pick",
                                                    )
                                                    .selected_text("Bản đã cài")
                                                    .width(96.0)
                                                    .show_ui(ui, |ui| {
                                                        for v in &installed_versions {
                                                            ui.selectable_value(
                                                                &mut modal.pinned_core_version,
                                                                v.clone(),
                                                                v,
                                                            );
                                                        }
                                                    });
                                                }
                                            });
                                        }
                                        if modal.core_policy != prev_policy
                                            || (modal.core_policy == CorePolicy::Pin
                                                && modal.pinned_core_version != prev_pin)
                                        {
                                            trigger_sync_core_ua = true;
                                        }
                                    },
                                );

                                ui.checkbox(
                                    &mut modal.enable_debug,
                                    "Mở kèm chế độ Đồng bộ / Điều khiển AI (chỉ bật khi cần)",
                                );

                                let fp_summary = format!(
                                    "{} {} · {}×{} · {}",
                                    match modal.engine {
                                        EngineType::Camoucat => "Firefox",
                                        EngineType::Chromium => "Chrome",
                                    },
                                    modal.fingerprint.browser_major_version,
                                    modal.fingerprint.screen_width,
                                    modal.fingerprint.screen_height,
                                    modal.fingerprint.locale,
                                );
                                ui.horizontal(|ui| {
                                    let toggle_lbl = if modal.show_fingerprint_json {
                                        "v Ẩn JSON"
                                    } else {
                                        "> Xem Fingerprint JSON"
                                    };
                                    if theme::ghost_button(ui, toggle_lbl).clicked() {
                                        modal.show_fingerprint_json = !modal.show_fingerprint_json;
                                    }
                                    ui.label(theme::mono_text(fp_summary, 11.0, TEXT_MUTED));
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if theme::secondary_button(ui, "Đổi Fingerprint")
                                                .clicked()
                                            {
                                                trigger_randomize = true;
                                            }
                                        },
                                    );
                                });

                                if modal.show_fingerprint_json {
                                    theme::subpanel_frame().show(ui, |ui| {
                                        egui::ScrollArea::vertical()
                                            .id_salt("editor_fp_scroll")
                                            .max_height(135.0)
                                            .show(ui, |ui| {
                                                ui.add(
                                                    egui::TextEdit::multiline(
                                                        &mut modal.fingerprint_json,
                                                    )
                                                    .font(egui::TextStyle::Monospace)
                                                    .desired_width(f32::INFINITY)
                                                    .interactive(false),
                                                );
                                            });
                                    });
                                }
                            });
                        }

                        if let Some(err) = &modal.error {
                            theme::alert_banner(
                                ui,
                                err,
                                ACCENT_ROSE,
                                BG_ROSE_SOFT,
                                ACCENT_ROSE,
                            );
                        }

                        theme::section_divider(ui);

                        ui.horizontal(|ui| {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.add_enabled_ui(!modal.saving, |ui| {
                                        if theme::primary_button(
                                            ui,
                                            if modal.saving { "Đang lưu..." } else { "Lưu" },
                                        )
                                        .clicked()
                                        {
                                            submit_mode = Some(false);
                                        }
                                        if theme::emerald_button(ui, "Lưu & Mở").clicked() {
                                            submit_mode = Some(true);
                                        }
                                        if theme::ghost_button(ui, "Hủy").clicked() {
                                            close_clicked = true;
                                        }
                                    });
                                },
                            );
                        });
                    });
            });

        if close_clicked && !modal.saving {
            keep_open = false;
        }
        if modal.saving {
            keep_open = true;
        }

        if trigger_randomize {
            let ver = self
                .active_version_for(modal.engine)
                .or(active_ver_for_engine);
            modal.regenerate_fingerprint(ver.as_deref());
        } else if trigger_sync_core_ua {
            let ver = self
                .active_version_for(modal.engine)
                .or(active_ver_for_engine);
            modal.sync_fingerprint_core_version(ver.as_deref());
        }

        if let Some(launch_after) = submit_mode {
            let trimmed_name = modal.name.trim().to_string();
            let inline_proxy_raw = modal.inline_proxy_input.trim().to_string();
            let inline_proxy_name = modal.inline_proxy_name.trim().to_string();
            if trimmed_name.is_empty() {
                modal.error = Some("Vui lòng nhập tên Profile.".to_string());
            } else if modal.core_policy == CorePolicy::Pin
                && modal.pinned_core_version.trim().is_empty()
            {
                modal.error = Some("Vui lòng nhập phiên bản Core khi chọn chế độ Pin.".to_string());
            } else if modal.proxy_mode == ProxyInputMode::Existing
                && modal.proxy_id.trim().is_empty()
            {
                modal.error = Some(
                    "Vui lòng chọn 1 proxy từ kho hoặc chuyển sang Direct / + Nhập Proxy mới."
                        .to_string(),
                );
            } else if modal.proxy_mode == ProxyInputMode::InlineNew && inline_proxy_raw.is_empty() {
                modal.error = Some(
                    "Vui lòng nhập chuỗi Proxy (VD: host:port:user:pass hoặc socks5://user:pass@host:port)."
                        .to_string(),
                );
            } else {
                modal.error = None;
                modal.saving = true;
                let tags: Vec<String> = modal
                    .tags_input
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                let proxy_mode = modal.proxy_mode;
                let existing_proxy_id = modal.proxy_id.trim().to_string();
                let pinned_opt = if modal.core_policy == CorePolicy::Pin {
                    Some(modal.pinned_core_version.trim().to_string())
                } else {
                    None
                };

                let enable_debug = modal.enable_debug;
                let edit_id_opt = modal.editing_id.clone();
                let engine = modal.engine;
                let os_target = modal.os_target;
                let core_policy = modal.core_policy;
                let fp = modal.fingerprint.clone();
                let group_name = modal.group_name.trim().to_string();
                let notes = modal.notes.trim().to_string();

                let state = Arc::clone(&self.state);
                let tx = self.tx.clone();
                let ctx_clone = ctx.clone();

                self.rt.spawn(async move {
                    let mut created_inline_proxy_id: Option<String> = None;

                    let resolved_proxy: Result<Option<String>, String> = match proxy_mode {
                        ProxyInputMode::Direct => Ok(None),
                        ProxyInputMode::Existing => {
                            Ok((!existing_proxy_id.is_empty()).then_some(existing_proxy_id))
                        }
                        ProxyInputMode::InlineNew => {
                            let st = Arc::clone(&state);
                            let raw_line = inline_proxy_raw;
                            let name_opt =
                                (!inline_proxy_name.is_empty()).then_some(inline_proxy_name);
                            let add_res = tokio::task::spawn_blocking(move || {
                                service::add_proxies(
                                    &st,
                                    AddProxyReq {
                                        raw_lines: Some(raw_line),
                                        name: name_opt,
                                        ..Default::default()
                                    },
                                )
                            })
                            .await
                            .map_err(|e| format!("Lỗi tác vụ thêm proxy: {e}"))
                            .and_then(|r| r.map_err(|e| format!("Proxy không hợp lệ: {e}")))
                            .and_then(|val| extract_inline_created_proxy_id(&val));

                            match add_res {
                                Ok(new_id) => {
                                    created_inline_proxy_id = Some(new_id.clone());
                                    Ok(Some(new_id))
                                }
                                Err(err) => Err(err),
                            }
                        }
                    };

                    let res = match resolved_proxy {
                        Err(err) => Err(err),
                        Ok(proxy_opt) => {
                            let save_res = if let Some(edit_id) = edit_id_opt {
                                let req = UpdateProfileReq {
                                    name: Some(trimmed_name),
                                    os_target: Some(os_target),
                                    core_policy: Some(core_policy),
                                    pinned_core_version: Some(pinned_opt),
                                    fingerprint: Some(fp),
                                    proxy_id: Some(proxy_opt),
                                    group_name: Some(group_name),
                                    tags: Some(tags),
                                    notes: Some(notes),
                                };
                                service::update_profile(&state, &edit_id, req)
                                    .await
                                    .map_err(|e| e.to_string())
                            } else {
                                let req = CreateProfileReq {
                                    name: trimmed_name,
                                    engine,
                                    os_target: Some(os_target),
                                    core_policy: Some(core_policy),
                                    pinned_core_version: pinned_opt,
                                    fingerprint: Some(fp),
                                    proxy_id: proxy_opt,
                                    group_name: Some(group_name),
                                    tags: Some(tags),
                                    notes: Some(notes),
                                };
                                service::create_profile(&state, req)
                                    .await
                                    .map_err(|e| e.to_string())
                            };

                            // Roll back freshly inserted inline proxy if profile creation/update failed
                            if save_res.is_err() {
                                if let Some(orphan_id) = created_inline_proxy_id.take() {
                                    let st = Arc::clone(&state);
                                    let _ = tokio::task::spawn_blocking(move || {
                                        let _ = st.db.delete_proxy(&orphan_id);
                                    })
                                    .await;
                                }
                            }
                            save_res
                        }
                    };

                    let _ = tx.send(GuiEvent::ProfileSaved {
                        result: res,
                        launch_after,
                        enable_debug,
                        refresh_proxies: created_inline_proxy_id.is_some(),
                    });
                    ctx_clone.request_repaint();
                });
            }
        }

        if keep_open {
            self.profiles_ui.editor = Some(modal);
        }
    }

    fn open_cookies_modal(
        &mut self,
        ctx: &egui::Context,
        profile_id: String,
        profile_name: String,
    ) {
        self.profiles_ui.cookies_modal = Some(CookiesModalState {
            profile_id: profile_id.clone(),
            profile_name,
            json_text: "[]".to_string(),
            cookie_count: 0,
            loading: true,
            importing: false,
            error: None,
        });
        self.spawn_export_cookies(ctx, profile_id);
    }

    fn spawn_export_cookies(&self, ctx: &egui::Context, profile_id: String) {
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = backup::export_profile_cookies(&state, &profile_id)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::CookiesExported(profile_id, res));
            ctx_clone.request_repaint();
        });
    }

    fn render_cookies_modal(&mut self, ctx: &egui::Context) {
        let Some(mut modal) = self.profiles_ui.cookies_modal.take() else {
            return;
        };

        let mut keep_open = true;
        let mut close_clicked = false;
        let mut reload = false;
        let mut do_import = false;
        let mut do_copy = false;

        let max_modal_h = (ctx.screen_rect().height() - 120.0).max(260.0);
        let editor_max_h = (max_modal_h - 140.0).max(160.0);

        egui::Window::new(format!("Cookies — {}", modal.profile_name))
            .id(egui::Id::new("profile_cookies_modal"))
            .collapsible(false)
            .resizable(true)
            .default_width(640.0)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("cookies_modal_outer_scroll")
                    .max_height(max_modal_h)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            theme::pill_badge(
                                ui,
                                &format!("{} cookies", modal.cookie_count),
                                ACCENT_CYAN,
                                BG_CYAN_SOFT,
                            );
                            if ui
                                .add_enabled(
                                    !modal.loading,
                                    egui::Button::new(theme::bold_text(
                                        "Tải lại",
                                        12.0,
                                        TEXT_PRIMARY,
                                    ))
                                    .fill(BG_SLATE_SOFT),
                                )
                                .clicked()
                            {
                                reload = true;
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if theme::secondary_button(ui, "Sao chép JSON").clicked() {
                                        do_copy = true;
                                    }
                                },
                            );
                        });

                        ui.add_space(6.0);
                        if modal.loading {
                            ui.label(theme::muted_text(
                                "Đang xuất cookies từ dữ liệu trình duyệt...",
                                12.5,
                            ));
                        }

                        theme::subpanel_frame().show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .id_salt("cookies_json_scroll")
                                .max_height(editor_max_h)
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::TextEdit::multiline(&mut modal.json_text)
                                            .font(egui::TextStyle::Monospace)
                                            .desired_rows(12)
                                            .desired_width(f32::INFINITY)
                                            .hint_text(
                                                "[{\"name\":\"session\",\"value\":\"...\",\"domain\":\".example.com\",\"path\":\"/\"}]",
                                            ),
                                    );
                                });
                        });

                        if let Some(err) = &modal.error {
                            ui.add_space(6.0);
                            theme::alert_banner(ui, err, ACCENT_ROSE, BG_ROSE_SOFT, ACCENT_ROSE);
                        }

                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.add_enabled_ui(!modal.importing && !modal.loading, |ui| {
                                        if theme::primary_button(
                                            ui,
                                            if modal.importing {
                                                "Đang Import..."
                                            } else {
                                                "Import Cookies"
                                            },
                                        )
                                        .clicked()
                                        {
                                            do_import = true;
                                        }
                                    });
                                    ui.add_enabled_ui(!modal.importing, |ui| {
                                        if theme::ghost_button(ui, "Đóng").clicked() {
                                            close_clicked = true;
                                        }
                                    });
                                },
                            );
                        });
                    });
            });

        if close_clicked && !modal.importing {
            keep_open = false;
        }
        if modal.importing {
            keep_open = true;
        }

        if do_copy {
            ctx.copy_text(modal.json_text.clone());
            self.push_toast(
                theme::ToastKind::Success,
                "Đã sao chép JSON Cookies vào clipboard",
            );
        }

        if reload {
            modal.loading = true;
            modal.error = None;
            self.spawn_export_cookies(ctx, modal.profile_id.clone());
        }

        if do_import {
            let trimmed = modal.json_text.trim();
            let parsed_cookies = serde_json::from_str::<Vec<CookieItem>>(trimmed).or_else(|_| {
                serde_json::from_str::<ImportCookiesReq>(trimmed).map(|req| req.cookies)
            });
            match parsed_cookies {
                Ok(cookies) => {
                    modal.importing = true;
                    modal.error = None;
                    let state = Arc::clone(&self.state);
                    let tx = self.tx.clone();
                    let ctx_clone = ctx.clone();
                    let profile_id = modal.profile_id.clone();
                    self.rt.spawn(async move {
                        let res = backup::import_profile_cookies(&state, &profile_id, &cookies)
                            .await
                            .map_err(|e| e.to_string());
                        let _ = tx.send(GuiEvent::CookiesImported(profile_id, res));
                        ctx_clone.request_repaint();
                    });
                }
                Err(err) => {
                    modal.error = Some(format!(
                        "JSON Cookies không hợp lệ (hỗ trợ mảng [...] hoặc {{\"cookies\":[...]}}): {err}"
                    ));
                }
            }
        }

        if keep_open {
            self.profiles_ui.cookies_modal = Some(modal);
        }
    }

    fn render_bulk_assign_modal(&mut self, ctx: &egui::Context) {
        let Some(mut modal) = self.profiles_ui.bulk_assign_modal.take() else {
            return;
        };
        let ids: Vec<String> = match &modal {
            BulkAssignModal::Proxy { ids, .. } | BulkAssignModal::Group { ids, .. } => ids.clone(),
        };
        let count = ids.len();
        let bulk_busy = self.bulk_busy;
        let proxies_snapshot = self.proxies.clone();

        let title = match modal {
            BulkAssignModal::Proxy { .. } => "Gán Proxy hàng loạt",
            BulkAssignModal::Group { .. } => "Gán Nhóm hàng loạt",
        };

        let mut keep_open = true;
        let mut close_clicked = false;
        let mut apply_req: Option<BulkProfileReq> = None;

        egui::Window::new(title)
            .id(egui::Id::new("bulk_assign_modal"))
            .collapsible(false)
            .resizable(false)
            .default_width(400.0)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                ui.label(theme::muted_text(
                    format!("Áp dụng cho {count} profile đang được chọn."),
                    12.5,
                ));
                ui.add_space(8.0);

                match &mut modal {
                    BulkAssignModal::Proxy {
                        selected_proxy_id, ..
                    } => {
                        let label = if selected_proxy_id.is_empty() {
                            "Direct (Gỡ Proxy)".to_string()
                        } else {
                            proxies_snapshot
                                .iter()
                                .find(|p| p.id == *selected_proxy_id)
                                .map(|p| {
                                    format!(
                                        "{} {}:{}",
                                        p.protocol.as_str().to_uppercase(),
                                        p.host,
                                        p.port
                                    )
                                })
                                .unwrap_or_else(|| selected_proxy_id.clone())
                        };
                        egui::ComboBox::from_id_salt("bulk_proxy_combo")
                            .selected_text(label)
                            .width(360.0)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    selected_proxy_id,
                                    String::new(),
                                    "Direct (Gỡ Proxy)",
                                );
                                for px in &proxies_snapshot {
                                    ui.selectable_value(
                                        selected_proxy_id,
                                        px.id.clone(),
                                        format!(
                                            "{} {}:{} ({})",
                                            px.protocol.as_str().to_uppercase(),
                                            px.host,
                                            px.port,
                                            px.status
                                        ),
                                    );
                                }
                            });
                    }
                    BulkAssignModal::Group { group_name, .. } => {
                        ui.add(
                            egui::TextEdit::singleline(group_name)
                                .desired_width(f32::INFINITY)
                                .hint_text("VD: Facebook Ads, Airdrop... (để trống để xóa nhóm)"),
                        );
                    }
                }

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_enabled_ui(!bulk_busy && !ids.is_empty(), |ui| {
                            if theme::primary_button(
                                ui,
                                if bulk_busy {
                                    "Đang áp dụng..."
                                } else {
                                    "Áp dụng"
                                },
                            )
                            .clicked()
                            {
                                match &modal {
                                    BulkAssignModal::Proxy {
                                        selected_proxy_id, ..
                                    } => {
                                        let px = if selected_proxy_id.is_empty() {
                                            None
                                        } else {
                                            Some(selected_proxy_id.clone())
                                        };
                                        apply_req = Some(BulkProfileReq {
                                            action: BulkProfileAction::AssignProxy,
                                            ids: ids.clone(),
                                            proxy_id: px,
                                            group_name: None,
                                            enable_debug: false,
                                            confirm: false,
                                        });
                                    }
                                    BulkAssignModal::Group { group_name, .. } => {
                                        apply_req = Some(BulkProfileReq {
                                            action: BulkProfileAction::AssignGroup,
                                            ids: ids.clone(),
                                            proxy_id: None,
                                            group_name: Some(group_name.trim().to_string()),
                                            enable_debug: false,
                                            confirm: false,
                                        });
                                    }
                                }
                                close_clicked = true;
                            }
                        });
                        if theme::ghost_button(ui, "Hủy").clicked() {
                            close_clicked = true;
                        }
                    });
                });
            });

        if close_clicked {
            keep_open = false;
        }

        if let Some(req) = apply_req {
            self.spawn_bulk_profiles(ctx, req);
        }
        if keep_open {
            self.profiles_ui.bulk_assign_modal = Some(modal);
        }
    }

    fn render_delete_confirm_modal(&mut self, ctx: &egui::Context) {
        let Some(target) = self.profiles_ui.delete_confirm.take() else {
            return;
        };

        let mut keep_open = true;
        let mut close_clicked = false;
        let mut confirmed = false;
        let is_bulk = matches!(target, DeleteConfirmTarget::Bulk { .. });
        let bulk_busy = self.bulk_busy;

        let msg = match &target {
            DeleteConfirmTarget::Single { name, .. } => format!(
                "Bạn có chắc muốn xóa vĩnh viễn profile \"{name}\" cùng toàn bộ dữ liệu trình duyệt? Thao tác này không thể hoàn tác."
            ),
            DeleteConfirmTarget::Bulk { ids } => format!(
                "Bạn có chắc muốn xóa vĩnh viễn {} profile đã chọn cùng dữ liệu trình duyệt? Thao tác này không thể hoàn tác.",
                ids.len()
            ),
        };

        egui::Window::new("Xác nhận xóa Profile")
            .id(egui::Id::new("delete_profile_confirm_modal"))
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                theme::alert_banner(ui, &msg, ACCENT_ROSE, BG_ROSE_SOFT, ACCENT_ROSE);
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_enabled_ui(!(is_bulk && bulk_busy), |ui| {
                            if theme::danger_button(ui, "Xóa vĩnh viễn").clicked() {
                                confirmed = true;
                                close_clicked = true;
                            }
                        });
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
            match target {
                DeleteConfirmTarget::Single { id, .. } => {
                    self.spawn_delete_profile(ctx, id);
                }
                DeleteConfirmTarget::Bulk { ids } => {
                    self.spawn_bulk_profiles(
                        ctx,
                        BulkProfileReq {
                            action: BulkProfileAction::Delete,
                            ids,
                            proxy_id: None,
                            group_name: None,
                            enable_debug: false,
                            confirm: true,
                        },
                    );
                }
            }
        } else if keep_open {
            self.profiles_ui.delete_confirm = Some(target);
        }
    }

    // ========================================================================
    // Async Profile Action Spawners
    // ========================================================================

    pub fn spawn_launch_profile(
        &mut self,
        ctx: &egui::Context,
        profile_id: String,
        enable_debug: bool,
    ) {
        self.busy_profiles.insert(profile_id.clone());
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = service::launch_profile(
                state,
                &profile_id,
                LaunchProfileReq {
                    enable_debug,
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::ProfileLaunched(profile_id, res));
            ctx_clone.request_repaint();
        });
    }

    pub fn spawn_stop_profile(&mut self, ctx: &egui::Context, profile_id: String) {
        self.busy_profiles.insert(profile_id.clone());
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = service::stop_profile(&state, &profile_id)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::ProfileStopped(profile_id, res));
            ctx_clone.request_repaint();
        });
    }

    fn spawn_clone_profile(&mut self, ctx: &egui::Context, profile_id: String) {
        if !self.cloning_profiles.insert(profile_id.clone()) {
            return;
        }
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = service::clone_profile(&state, &profile_id)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::ProfileCloned(profile_id, res));
            ctx_clone.request_repaint();
        });
    }

    fn spawn_delete_profile(&self, ctx: &egui::Context, profile_id: String) {
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = service::delete_profile(&state, &profile_id)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::ProfileDeleted(profile_id, res));
            ctx_clone.request_repaint();
        });
    }

    pub fn spawn_bulk_profiles(&mut self, ctx: &egui::Context, req: BulkProfileReq) {
        if self.bulk_busy {
            return;
        }
        self.bulk_busy = true;
        let action = req.action;
        let remove_selected_ids = if action == BulkProfileAction::Delete {
            req.ids.clone()
        } else {
            Vec::new()
        };
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let result = service::bulk_profiles(state, req)
                .await
                .map(|val| summarize_bulk_result(action, &val))
                .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::BulkProfilesDone {
                remove_selected_ids,
                result,
            });
            ctx_clone.request_repaint();
        });
    }

    fn spawn_quick_arrange(&mut self, ctx: &egui::Context, cols: Option<u32>, rows: Option<u32>) {
        if self.tiling_busy {
            return;
        }
        self.tiling_busy = true;
        let gap = self.settings.default_grid_gap;
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        let req = ArrangeWindowsReq {
            profile_ids: Vec::new(),
            cols,
            rows,
            gap,
            monitor_id: None,
        };
        self.rt.spawn(async move {
            let res = window_tiler::arrange_running_profiles(&state, &req)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::WindowsArranged(res));
            ctx_clone.request_repaint();
        });
    }
}

/// Extract a compact major version label (e.g. `"159.0-beta.48"` -> `"159"`, `"v136.0.7103"` -> `"136"`).
fn compact_core_version(ver: &str) -> String {
    let trimmed = ver.trim().trim_start_matches(['v', 'V']);
    let major = trimmed.split(['.', '-', '_']).next().unwrap_or(trimmed);
    let candidate = if major.is_empty() { trimmed } else { major };
    candidate.chars().take(6).collect()
}

/// Inspect `service::bulk_profiles` JSON response so partial/total Launch errors are surfaced clearly.
fn summarize_bulk_result(
    action: BulkProfileAction,
    val: &serde_json::Value,
) -> (theme::ToastKind, String) {
    match action {
        BulkProfileAction::Launch => {
            let launched = val
                .get("launched")
                .and_then(|v| v.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            let errors = val
                .get("errors")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            if errors.is_empty() {
                (
                    theme::ToastKind::Success,
                    format!("Đã mở thành công {launched} profile."),
                )
            } else {
                let first_err = errors
                    .first()
                    .and_then(|e| e.get("error"))
                    .and_then(|s| s.as_str())
                    .unwrap_or("Không rõ nguyên nhân");
                if launched == 0 {
                    (
                        theme::ToastKind::Error,
                        format!("Mở hàng loạt thất bại ({} lỗi): {first_err}", errors.len()),
                    )
                } else {
                    (
                        theme::ToastKind::Warning,
                        format!(
                            "Đã mở {launched} profile, {} lỗi ({first_err})",
                            errors.len()
                        ),
                    )
                }
            }
        }
        BulkProfileAction::Stop => {
            let stopped = val.get("stopped").and_then(|v| v.as_u64()).unwrap_or(0);
            (
                theme::ToastKind::Info,
                format!("Đã đóng {stopped} profile đang chạy."),
            )
        }
        BulkProfileAction::AssignProxy => {
            let updated = val.get("updated").and_then(|v| v.as_u64()).unwrap_or(0);
            (
                theme::ToastKind::Success,
                format!("Đã gán Proxy cho {updated} profile."),
            )
        }
        BulkProfileAction::AssignGroup => {
            let updated = val.get("updated").and_then(|v| v.as_u64()).unwrap_or(0);
            (
                theme::ToastKind::Success,
                format!("Đã gán Nhóm cho {updated} profile."),
            )
        }
        BulkProfileAction::Delete => {
            let deleted = val.get("deleted").and_then(|v| v.as_u64()).unwrap_or(0);
            (
                theme::ToastKind::Success,
                format!("Đã xóa {deleted} profile."),
            )
        }
    }
}

fn filter_profiles(
    profiles: &[ProfileView],
    search: &str,
    engine_filter: EngineFilter,
    group_filter: &str,
) -> Vec<ProfileView> {
    let query = search.trim().to_lowercase();
    profiles
        .iter()
        .filter(|v| {
            let p = &v.profile;
            match engine_filter {
                EngineFilter::All => {}
                EngineFilter::Camoucat if p.engine != EngineType::Camoucat => return false,
                EngineFilter::Chromium if p.engine != EngineType::Chromium => return false,
                _ => {}
            }
            if !group_filter.is_empty() && p.group_name != group_filter {
                return false;
            }
            if query.is_empty() {
                return true;
            }
            let proxy_hay = v
                .proxy_summary
                .as_ref()
                .map(|px| {
                    format!(
                        "{}:{} {} {}",
                        px.host,
                        px.port,
                        px.country.as_deref().unwrap_or(""),
                        px.exit_ip.as_deref().unwrap_or("")
                    )
                })
                .unwrap_or_default();
            let hay = format!(
                "{} {} {} {} {} {} {} {}",
                p.name,
                p.notes,
                p.id,
                p.group_name,
                p.engine,
                p.os_target,
                p.tags.join(" "),
                proxy_hay
            )
            .to_lowercase();
            hay.contains(&query)
        })
        .cloned()
        .collect()
}

fn visible_selected_profile_ids(
    filtered: &[ProfileView],
    selected_ids: &HashSet<String>,
) -> Vec<String> {
    filtered
        .iter()
        .filter(|v| selected_ids.contains(&v.profile.id))
        .map(|v| v.profile.id.clone())
        .collect()
}

fn os_short_label(os: OsTarget) -> &'static str {
    match os {
        OsTarget::Windows => "Windows",
        OsTarget::Macos => "macOS",
        OsTarget::Linux => "Linux",
    }
}

#[derive(Debug, Clone, Copy)]
struct ProfileTableCols {
    chk: f32,
    profile: f32,
    engine: f32,
    proxy: f32,
    status: f32,
    actions: f32,
}

fn compute_profile_table_columns(table_w: f32) -> ProfileTableCols {
    let chk = 38.0;
    let status = 96.0;
    let actions = 264.0;
    let flex = (table_w - chk - status - actions).max(322.0);
    let profile = (flex * 0.43).floor();
    let engine = (flex * 0.27).floor();
    let proxy = (flex - profile - engine).max(96.0);
    ProfileTableCols {
        chk,
        profile,
        engine,
        proxy,
        status,
        actions,
    }
}

fn extract_inline_created_proxy_id(val: &serde_json::Value) -> Result<String, String> {
    if let Some(errs) = val.get("errors").and_then(|v| v.as_array()) {
        if let Some(first) = errs.first().and_then(|v| v.as_str()) {
            return Err(format!("Proxy không hợp lệ: {first}"));
        }
    }
    val.get("proxies")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.first())
        .and_then(|px| px.get("id"))
        .and_then(|id| id.as_str())
        .filter(|id| !id.is_empty())
        .map(ToString::to_string)
        .ok_or_else(|| "Không nhận được ID proxy mới từ hệ thống.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Profile;
    use serde_json::json;

    fn make_profile_view(id: &str, name: &str, engine: EngineType, group: &str) -> ProfileView {
        let fp = fingerprint::generate_fingerprint(engine, OsTarget::Windows, None);
        ProfileView {
            profile: Profile {
                id: id.to_string(),
                name: name.to_string(),
                engine,
                os_target: OsTarget::Windows,
                proxy_id: None,
                group_name: group.to_string(),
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
            running: false,
            pid: None,
            relay_port: None,
            debug_port: None,
            debug_enabled: false,
            effective_core_version: None,
            proxy_summary: None,
        }
    }

    #[test]
    fn sync_fingerprint_core_version_updates_ua_without_clobbering_hardware() {
        let mut modal = ProfileEditorModal::new_create(Some("159.0-beta.48"));
        let orig_screen_w = modal.fingerprint.screen_width;
        let orig_renderer = modal.fingerprint.webgl_renderer.clone();
        let orig_cpu = modal.fingerprint.hardware_concurrency;
        assert_eq!(modal.fingerprint.browser_major_version, 159);

        modal.core_policy = CorePolicy::Pin;
        modal.pinned_core_version = "148.0".to_string();
        assert!(modal.sync_fingerprint_core_version(Some("159.0-beta.48")));
        assert_eq!(modal.fingerprint.browser_major_version, 148);
        assert!(modal.fingerprint.user_agent.contains("Firefox/148.0"));
        assert!(modal.fingerprint_json.contains("Firefox/148.0"));
        assert_eq!(modal.fingerprint.screen_width, orig_screen_w);
        assert_eq!(modal.fingerprint.webgl_renderer, orig_renderer);
        assert_eq!(modal.fingerprint.hardware_concurrency, orig_cpu);

        modal.core_policy = CorePolicy::Auto;
        assert!(modal.sync_fingerprint_core_version(Some("159.0-beta.48")));
        assert_eq!(modal.fingerprint.browser_major_version, 159);
        assert!(modal.fingerprint.user_agent.contains("Firefox/159.0"));
        assert!(modal.fingerprint_json.contains("Firefox/159.0"));
    }

    #[test]
    fn visible_selected_profile_ids_excludes_hidden_filtered_rows() {
        let profiles = vec![
            make_profile_view("p1", "Ads US", EngineType::Camoucat, "Ads"),
            make_profile_view("p2", "Farm EU", EngineType::Chromium, "Farm"),
        ];
        let mut selected = HashSet::new();
        selected.insert("p1".to_string());
        selected.insert("p2".to_string());

        let filtered = filter_profiles(&profiles, "", EngineFilter::Camoucat, "");
        let visible_selected = visible_selected_profile_ids(&filtered, &selected);
        assert_eq!(visible_selected, vec!["p1".to_string()]);
    }

    #[test]
    fn new_create_defaults_to_current_host_os_and_matches_fingerprint_os() {
        let modal = ProfileEditorModal::new_create(Some("159.0-beta.48"));
        assert_eq!(modal.os_target, OsTarget::current_host());
        assert_eq!(modal.fingerprint.os, OsTarget::current_host());
        assert_eq!(modal.proxy_mode, ProxyInputMode::Direct);
        assert!(!modal.show_fingerprint_json);
    }

    #[test]
    fn extract_inline_created_proxy_id_handles_success_and_parse_errors() {
        let ok = json!({
            "added": 1,
            "proxies": [{ "id": "px-123", "host": "1.2.3.4", "port": 8080 }],
            "errors": []
        });
        assert_eq!(
            extract_inline_created_proxy_id(&ok).as_deref(),
            Ok("px-123")
        );

        let err = json!({
            "added": 0,
            "proxies": [],
            "errors": ["line 1: missing :port"]
        });
        let msg = extract_inline_created_proxy_id(&err).unwrap_err();
        assert!(msg.contains("missing :port"));
    }

    #[test]
    fn compute_profile_table_columns_fills_full_width() {
        for width in [720.0_f32, 1080.0, 1440.0, 1920.0] {
            let cols = compute_profile_table_columns(width);
            let sum =
                cols.chk + cols.profile + cols.engine + cols.proxy + cols.status + cols.actions;
            assert!((sum - width).abs() <= 1.0, "sum {sum} != width {width}");
        }
    }
}
