use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke, Vec2};

use crate::backup;
use crate::fingerprint;
use crate::models::{
    ArrangeWindowsReq, BulkProfileAction, BulkProfileReq, CookieItem, CorePolicy, CreateProfileReq,
    EngineType, FingerprintConfig, ImportCookiesReq, LaunchProfileReq, OsTarget, ProfileView,
    ProxyStatus, UpdateProfileReq,
};
use crate::service;
use crate::window_tiler;

use super::theme::{
    self, ACCENT_AMBER, ACCENT_CYAN, ACCENT_EMERALD, ACCENT_INDIGO, ACCENT_ORANGE, ACCENT_ROSE,
    BG_AMBER_SOFT, BG_CYAN_SOFT, BG_EMERALD_SOFT, BG_INDIGO_SOFT, BG_ORANGE_SOFT, BG_ROSE_SOFT,
    BG_SLATE_SOFT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use super::{CamoufoxApp, GuiEvent, NavView};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EngineFilter {
    #[default]
    All,
    Camoucat,
    Chromium,
}

#[derive(Debug, Clone)]
pub struct ProfileEditorModal {
    pub editing_id: Option<String>,
    pub name: String,
    pub engine: EngineType,
    pub os_target: OsTarget,
    pub group_name: String,
    pub tags_input: String,
    pub proxy_id: String,
    pub core_policy: CorePolicy,
    pub pinned_core_version: String,
    pub notes: String,
    pub enable_debug: bool,
    pub fingerprint: FingerprintConfig,
    pub fingerprint_json: String,
    pub os_fp_notice: Option<String>,
    pub error: Option<String>,
    pub saving: bool,
}

impl ProfileEditorModal {
    pub fn new_create(active_camoucat_ver: Option<&str>) -> Self {
        let fp = fingerprint::generate_fingerprint(
            EngineType::Camoucat,
            OsTarget::Windows,
            active_camoucat_ver,
        );
        let fp_json = serde_json::to_string_pretty(&fp).unwrap_or_default();
        Self {
            editing_id: None,
            name: String::new(),
            engine: EngineType::Camoucat,
            os_target: OsTarget::Windows,
            group_name: String::new(),
            tags_input: String::new(),
            proxy_id: String::new(),
            core_policy: CorePolicy::Auto,
            pinned_core_version: String::new(),
            notes: String::new(),
            enable_debug: false,
            fingerprint: fp,
            fingerprint_json: fp_json,
            os_fp_notice: None,
            error: None,
            saving: false,
        }
    }

    pub fn from_profile(view: &ProfileView, enable_debug: bool) -> Self {
        let p = &view.profile;
        let fp_json = serde_json::to_string_pretty(&p.fingerprint).unwrap_or_default();
        Self {
            editing_id: Some(p.id.clone()),
            name: p.name.clone(),
            engine: p.engine,
            os_target: p.os_target,
            group_name: p.group_name.clone(),
            tags_input: p.tags.join(", "),
            proxy_id: p.proxy_id.clone().unwrap_or_default(),
            core_policy: p.core_policy,
            pinned_core_version: p.pinned_core_version.clone().unwrap_or_default(),
            notes: p.notes.clone(),
            enable_debug,
            fingerprint: p.fingerprint.clone(),
            fingerprint_json: fp_json,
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
        // Toolbar card: Search + Engine filter + Group filter + Quick Grid Arrange
        theme::card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);

                ui.add(
                    egui::TextEdit::singleline(&mut self.profiles_ui.search)
                        .desired_width(240.0)
                        .hint_text("Tìm tên, ghi chú, thẻ, nhóm, proxy..."),
                );

                ui.separator();

                if theme::segmented_button(
                    ui,
                    "Tất cả",
                    self.profiles_ui.engine_filter == EngineFilter::All,
                )
                .clicked()
                {
                    self.profiles_ui.engine_filter = EngineFilter::All;
                }
                if theme::segmented_button(
                    ui,
                    "Camoucat",
                    self.profiles_ui.engine_filter == EngineFilter::Camoucat,
                )
                .clicked()
                {
                    self.profiles_ui.engine_filter = EngineFilter::Camoucat;
                }
                if theme::segmented_button(
                    ui,
                    "Chromium",
                    self.profiles_ui.engine_filter == EngineFilter::Chromium,
                )
                .clicked()
                {
                    self.profiles_ui.engine_filter = EngineFilter::Chromium;
                }

                // Group filter dropdown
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

                egui::ComboBox::from_id_salt("profile_group_filter_combo")
                    .selected_text(selected_group_label)
                    .width(145.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.profiles_ui.group_filter,
                            String::new(),
                            format!("Tất cả nhóm ({})", groups.len()),
                        );
                        for grp in &groups {
                            ui.selectable_value(
                                &mut self.profiles_ui.group_filter,
                                grp.clone(),
                                grp,
                            );
                        }
                    });
            });

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                ui.label(theme::muted_text("Xếp lưới nhanh:", 12.0));
                if theme::compact_button(ui, "Auto", BG_SLATE_SOFT, TEXT_PRIMARY)
                    .on_hover_text("Xếp lưới tự động mọi cửa sổ đang chạy")
                    .clicked()
                {
                    self.spawn_quick_arrange(ctx, None, None);
                }
                if theme::compact_button(ui, "2×2", BG_SLATE_SOFT, TEXT_PRIMARY).clicked() {
                    self.spawn_quick_arrange(ctx, Some(2), Some(2));
                }
                if theme::compact_button(ui, "3×2", BG_SLATE_SOFT, TEXT_PRIMARY).clicked() {
                    self.spawn_quick_arrange(ctx, Some(3), Some(2));
                }
                if theme::compact_button(ui, "4×2", BG_SLATE_SOFT, TEXT_PRIMARY).clicked() {
                    self.spawn_quick_arrange(ctx, Some(4), Some(2));
                }
                if theme::ghost_button(ui, "Mở Tiler ->").clicked() {
                    self.switch_view(ctx, NavView::SyncTiler);
                }
            });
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
                .stroke(Stroke::new(1.0_f32, ACCENT_INDIGO))
                .corner_radius(CornerRadius::same(9))
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        theme::pill_badge(
                            ui,
                            &format!("{visible_count} đã chọn"),
                            TEXT_PRIMARY,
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

        // Profiles Table Card
        theme::card(ui, |ui| {
            if filtered.is_empty() {
                ui.add_space(28.0);
                ui.vertical_centered(|ui| {
                    let msg = if self.profiles.is_empty() {
                        "Chưa có profile nào. Nhấn \"+ Tạo Profile\" để khởi tạo profile Camoucat hoặc Chromium đầu tiên."
                    } else {
                        "Không tìm thấy profile phù hợp với bộ lọc hiện tại."
                    };
                    ui.label(theme::muted_text(msg, 13.5));
                    if self.profiles.is_empty() {
                        ui.add_space(10.0);
                        if theme::primary_button(ui, "+ Tạo Profile ngay").clicked() {
                            self.open_create_profile_modal();
                        }
                    }
                });
                ui.add_space(28.0);
                return;
            }

            let all_filtered_selected = !filtered.is_empty()
                && filtered
                    .iter()
                    .all(|v| self.profiles_ui.selected_ids.contains(&v.profile.id));

            egui::ScrollArea::both()
                .id_salt("profiles_table_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Grid::new("profiles_table_grid")
                        .num_columns(6)
                        .striped(true)
                        .spacing([6.0, 7.0])
                        .min_col_width(18.0)
                        .show(ui, |ui| {
                            // Compact 6-column layout: fits all 5 actions cleanly down to 1000px width
                            let mut select_all = all_filtered_selected;
                            if ui.checkbox(&mut select_all, "").changed() {
                                if select_all {
                                    for v in &filtered {
                                        self.profiles_ui.selected_ids.insert(v.profile.id.clone());
                                    }
                                } else {
                                    for v in &filtered {
                                        self.profiles_ui.selected_ids.remove(&v.profile.id);
                                    }
                                }
                            }
                            ui.label(theme::bold_text("Profile & Nhóm", 11.5, TEXT_SECONDARY));
                            ui.label(theme::bold_text("Engine / Core", 11.5, TEXT_SECONDARY));
                            ui.label(theme::bold_text("Proxy", 11.5, TEXT_SECONDARY));
                            ui.label(theme::bold_text("Trạng thái", 11.5, TEXT_SECONDARY));
                            ui.label(theme::bold_text("Thao tác", 11.5, TEXT_SECONDARY));
                            ui.end_row();

                            for view in &filtered {
                                let p = &view.profile;
                                let pid = p.id.clone();
                                let is_busy = self.busy_profiles.contains(&pid);
                                let is_cloning = self.cloning_profiles.contains(&pid);

                                // 1. Checkbox
                                let mut checked = self.profiles_ui.selected_ids.contains(&pid);
                                if ui.checkbox(&mut checked, "").changed() {
                                    if checked {
                                        self.profiles_ui.selected_ids.insert(pid.clone());
                                    } else {
                                        self.profiles_ui.selected_ids.remove(&pid);
                                    }
                                }

                                // 2. Profile name + Group/Tags + Notes (compact 2-line cell)
                                ui.vertical(|ui| {
                                    ui.set_min_width(135.0);
                                    ui.set_max_width(195.0);
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        let short_name: String = p.name.chars().take(20).collect();
                                        let display_name = if p.name.chars().count() > 20 {
                                            format!("{short_name}…")
                                        } else {
                                            short_name
                                        };
                                        ui.label(theme::bold_text(
                                            display_name,
                                            12.0,
                                            TEXT_PRIMARY,
                                        ))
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

                                    let has_meta = !p.group_name.is_empty()
                                        || !p.tags.is_empty()
                                        || !p.notes.is_empty();
                                    if has_meta {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 3.0;
                                            if !p.group_name.is_empty() {
                                                let g: String =
                                                    p.group_name.chars().take(10).collect();
                                                let g_lbl = if p.group_name.chars().count() > 10 {
                                                    format!("{g}…")
                                                } else {
                                                    g
                                                };
                                                theme::pill_badge(
                                                    ui,
                                                    &g_lbl,
                                                    ACCENT_INDIGO,
                                                    BG_INDIGO_SOFT,
                                                );
                                            }
                                            let max_tags =
                                                if p.group_name.is_empty() { 2 } else { 1 };
                                            for tag in p.tags.iter().take(max_tags) {
                                                let t: String = tag.chars().take(8).collect();
                                                let t_lbl = if tag.chars().count() > 8 {
                                                    format!("#{t}…")
                                                } else {
                                                    format!("#{t}")
                                                };
                                                theme::pill_badge(
                                                    ui,
                                                    &t_lbl,
                                                    TEXT_SECONDARY,
                                                    BG_SLATE_SOFT,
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
                                                ui.scope(|ui| {
                                                    theme::pill_badge(
                                                        ui,
                                                        &format!("+{extra}"),
                                                        TEXT_MUTED,
                                                        BG_SLATE_SOFT,
                                                    );
                                                })
                                                .response
                                                .on_hover_text(all_tags);
                                            }
                                            if !p.notes.is_empty()
                                                && p.group_name.is_empty()
                                                && p.tags.is_empty()
                                            {
                                                let short_note: String =
                                                    p.notes.chars().take(24).collect();
                                                let display_note = if p.notes.chars().count() > 24 {
                                                    format!("{short_note}…")
                                                } else {
                                                    short_note
                                                };
                                                ui.label(
                                                    RichText::new(display_note)
                                                        .size(10.5)
                                                        .color(TEXT_MUTED),
                                                )
                                                .on_hover_text(&p.notes);
                                            }
                                        });
                                    }
                                });

                                // 3. Combined Engine + OS + Core stacked cleanly
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 3.0;
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 3.0;
                                        match p.engine {
                                            EngineType::Camoucat => {
                                                theme::pill_badge(
                                                    ui,
                                                    "Camoucat",
                                                    ACCENT_ORANGE,
                                                    BG_ORANGE_SOFT,
                                                );
                                            }
                                            EngineType::Chromium => {
                                                theme::pill_badge(
                                                    ui,
                                                    "Chromium",
                                                    ACCENT_CYAN,
                                                    BG_CYAN_SOFT,
                                                );
                                            }
                                        }
                                        match p.os_target {
                                            OsTarget::Windows => {
                                                theme::pill_badge(
                                                    ui,
                                                    "Win",
                                                    ACCENT_INDIGO,
                                                    BG_INDIGO_SOFT,
                                                );
                                            }
                                            OsTarget::Macos => {
                                                theme::pill_badge(
                                                    ui,
                                                    "Mac",
                                                    TEXT_SECONDARY,
                                                    BG_SLATE_SOFT,
                                                );
                                            }
                                            OsTarget::Linux => {
                                                theme::pill_badge(
                                                    ui,
                                                    "Linux",
                                                    ACCENT_CYAN,
                                                    BG_CYAN_SOFT,
                                                );
                                            }
                                        }
                                    });
                                    ui.horizontal(|ui| match p.core_policy {
                                        CorePolicy::Pin => {
                                            let ver =
                                                p.pinned_core_version.as_deref().unwrap_or("?");
                                            let short_ver = compact_core_version(ver);
                                            ui.scope(|ui| {
                                                theme::pill_badge(
                                                    ui,
                                                    &format!("Pin·{short_ver}"),
                                                    ACCENT_INDIGO,
                                                    BG_INDIGO_SOFT,
                                                );
                                            })
                                            .response
                                            .on_hover_text(format!("Pin: {ver}"));
                                        }
                                        CorePolicy::Auto => {
                                            let full_ver = view
                                                .effective_core_version
                                                .as_deref()
                                                .unwrap_or("Active");
                                            let label = match view.effective_core_version.as_deref()
                                            {
                                                Some(v) => {
                                                    format!("Auto·{}", compact_core_version(v))
                                                }
                                                None => "Auto".to_string(),
                                            };
                                            ui.scope(|ui| {
                                                theme::pill_badge(
                                                    ui,
                                                    &label,
                                                    ACCENT_CYAN,
                                                    BG_CYAN_SOFT,
                                                );
                                            })
                                            .response
                                            .on_hover_text(format!("Auto ({full_ver})"));
                                        }
                                    });
                                });

                                // 4. Proxy label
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
                                        .map(|c| format!(" ({c})"))
                                        .unwrap_or_default();
                                    let raw_lbl = format!("{}:{}", px.host, px.port);
                                    let short_lbl: String = raw_lbl.chars().take(13).collect();
                                    let label = if raw_lbl.chars().count() > 13 {
                                        format!("{short_lbl}…")
                                    } else {
                                        short_lbl
                                    };
                                    let full_tip = format!(
                                        "{}://{}:{}{}",
                                        px.protocol.as_str(),
                                        px.host,
                                        px.port,
                                        cc
                                    );
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        let (r, _) = ui.allocate_exact_size(
                                            Vec2::splat(7.0),
                                            egui::Sense::hover(),
                                        );
                                        ui.painter().circle_filled(r.center(), 3.2, dot);
                                        ui.label(theme::mono_text(label, 11.0, TEXT_PRIMARY))
                                            .on_hover_text(full_tip);
                                    });
                                } else {
                                    ui.horizontal(|ui| {
                                        ui.label(theme::muted_text("Direct", 11.5));
                                    });
                                }

                                // 5. Status pill (non-stretching horizontal row)
                                ui.horizontal(|ui| {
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
                                                "Running",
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
                                            "Stopped",
                                            TEXT_MUTED,
                                            TEXT_SECONDARY,
                                            BG_SLATE_SOFT,
                                        );
                                    }
                                });

                                // 6. Row Actions (all 5 buttons fit cleanly down to 1000px)
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 3.0;
                                    ui.spacing_mut().button_padding = Vec2::new(5.5, 2.5);
                                    if view.running {
                                        let label = if is_busy { "..." } else { "Đóng" };
                                        if ui
                                            .add_enabled(
                                                !is_busy,
                                                egui::Button::new(theme::bold_text(
                                                    label,
                                                    10.5,
                                                    Color32::WHITE,
                                                ))
                                                .fill(Color32::from_rgb(180, 110, 10))
                                                .corner_radius(CornerRadius::same(6))
                                                .min_size(Vec2::new(0.0, 21.0)),
                                            )
                                            .on_hover_text("Đóng trình duyệt")
                                            .clicked()
                                        {
                                            self.spawn_stop_profile(ctx, pid.clone());
                                        }
                                    } else {
                                        let label = if is_busy { "..." } else { "Mở" };
                                        if ui
                                            .add_enabled(
                                                !is_busy,
                                                egui::Button::new(theme::bold_text(
                                                    label,
                                                    10.5,
                                                    Color32::WHITE,
                                                ))
                                                .fill(Color32::from_rgb(13, 148, 104))
                                                .corner_radius(CornerRadius::same(6))
                                                .min_size(Vec2::new(0.0, 21.0)),
                                            )
                                            .on_hover_text("Mở trình duyệt")
                                            .clicked()
                                        {
                                            let enable_dbg = self
                                                .debug_prefs
                                                .get(&pid)
                                                .copied()
                                                .unwrap_or(false);
                                            self.spawn_launch_profile(ctx, pid.clone(), enable_dbg);
                                        }
                                    }

                                    if theme::compact_button(ui, "Sửa", BG_SLATE_SOFT, TEXT_PRIMARY)
                                        .on_hover_text("Chỉnh sửa Profile")
                                        .clicked()
                                    {
                                        let dbg =
                                            self.debug_prefs.get(&pid).copied().unwrap_or(false);
                                        self.profiles_ui.editor =
                                            Some(ProfileEditorModal::from_profile(view, dbg));
                                    }

                                    ui.add_enabled_ui(!is_cloning, |ui| {
                                        if theme::compact_button(
                                            ui,
                                            if is_cloning { "..." } else { "Copy" },
                                            BG_SLATE_SOFT,
                                            TEXT_PRIMARY,
                                        )
                                        .on_hover_text("Nhân bản Profile (Clone)")
                                        .clicked()
                                        {
                                            self.spawn_clone_profile(ctx, pid.clone());
                                        }
                                    });

                                    if theme::compact_button(
                                        ui,
                                        "Cookie",
                                        BG_CYAN_SOFT,
                                        ACCENT_CYAN,
                                    )
                                    .on_hover_text("Cookies Import / Export")
                                    .clicked()
                                    {
                                        self.open_cookies_modal(ctx, pid.clone(), p.name.clone());
                                    }

                                    if theme::compact_button(ui, "Xóa", BG_ROSE_SOFT, ACCENT_ROSE)
                                        .on_hover_text("Xóa Profile")
                                        .clicked()
                                    {
                                        self.profiles_ui.delete_confirm =
                                            Some(DeleteConfirmTarget::Single {
                                                id: pid.clone(),
                                                name: p.name.clone(),
                                            });
                                    }
                                });

                                ui.end_row();
                            }
                        });
                });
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
            "Chỉnh sửa Profile"
        } else {
            "Tạo Profile mới"
        };

        let mut keep_open = true;
        let mut close_clicked = false;
        let mut submit_mode: Option<bool> = None; // Some(launch_after)
        let mut trigger_randomize = false;
        let mut trigger_sync_core_ua = false;

        let active_ver_for_engine = self.active_version_for(modal.engine);
        let installed_versions = self.installed_versions_for(modal.engine);
        let proxies_snapshot = self.proxies.clone();

        let max_modal_h = (ctx.screen_rect().height() - 120.0).max(260.0);

        egui::Window::new(title)
            .id(egui::Id::new("profile_editor_modal"))
            .collapsible(false)
            .resizable(true)
            .default_width(660.0)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(max_modal_h)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 10.0;

                        // Row 1: Name & OS Target
                        ui.columns(2, |cols| {
                            cols[0].vertical(|ui| {
                                ui.label(theme::bold_text("Tên Profile *", 12.5, TEXT_PRIMARY));
                                ui.add(
                                    egui::TextEdit::singleline(&mut modal.name)
                                        .desired_width(f32::INFINITY)
                                        .hint_text("VD: FB Ads US #01"),
                                );
                            });
                            cols[1].vertical(|ui| {
                                ui.label(theme::bold_text("Hệ điều hành (OS)", 12.5, TEXT_PRIMARY));
                                let prev_os = modal.os_target;
                                egui::ComboBox::from_id_salt("editor_os_combo")
                                    .selected_text(match modal.os_target {
                                        OsTarget::Windows => "Windows (10/11)",
                                        OsTarget::Macos => "macOS",
                                        OsTarget::Linux => "Linux",
                                    })
                                    .width(ui.available_width())
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut modal.os_target,
                                            OsTarget::Windows,
                                            "Windows (10/11)",
                                        );
                                        ui.selectable_value(
                                            &mut modal.os_target,
                                            OsTarget::Macos,
                                            "macOS",
                                        );
                                        ui.selectable_value(
                                            &mut modal.os_target,
                                            OsTarget::Linux,
                                            "Linux",
                                        );
                                    });
                                if modal.os_target != prev_os {
                                    trigger_randomize = true;
                                    if is_edit {
                                        modal.os_fp_notice = Some(format!(
                                            "Đã tự cập nhật Fingerprint tương thích với HĐH {}.",
                                            modal.os_target
                                        ));
                                    }
                                }
                            });
                        });

                        // Row 2: Engine (locked on edit)
                        ui.vertical(|ui| {
                            let label = if is_edit {
                                "Nhân trình duyệt (Đã khóa khi chỉnh sửa)"
                            } else {
                                "Nhân trình duyệt (Browser Engine)"
                            };
                            ui.label(theme::bold_text(label, 12.5, TEXT_PRIMARY));
                            ui.horizontal(|ui| {
                                ui.add_enabled_ui(!is_edit, |ui| {
                                    let prev_eng = modal.engine;
                                    if theme::segmented_button(
                                        ui,
                                        "Camoucat (Firefox)",
                                        modal.engine == EngineType::Camoucat,
                                    )
                                    .clicked()
                                    {
                                        modal.engine = EngineType::Camoucat;
                                    }
                                    if theme::segmented_button(
                                        ui,
                                        "Chromium (fingerprint-chromium)",
                                        modal.engine == EngineType::Chromium,
                                    )
                                    .clicked()
                                    {
                                        modal.engine = EngineType::Chromium;
                                    }
                                    if modal.engine != prev_eng {
                                        modal.pinned_core_version.clear();
                                        trigger_randomize = true;
                                    }
                                });
                            });
                        });

                        // Row 3: Group & Tags
                        ui.columns(2, |cols| {
                            cols[0].vertical(|ui| {
                                ui.label(theme::bold_text("Nhóm (Group)", 12.5, TEXT_PRIMARY));
                                ui.add(
                                    egui::TextEdit::singleline(&mut modal.group_name)
                                        .desired_width(f32::INFINITY)
                                        .hint_text("VD: Marketing, Airdrop..."),
                                );
                            });
                            cols[1].vertical(|ui| {
                                ui.label(theme::bold_text(
                                    "Thẻ (Tags — phân cách dấu phẩy)",
                                    12.5,
                                    TEXT_PRIMARY,
                                ));
                                ui.add(
                                    egui::TextEdit::singleline(&mut modal.tags_input)
                                        .desired_width(f32::INFINITY)
                                        .hint_text("us, warm, vip"),
                                );
                            });
                        });

                        // Row 4: Proxy & Core Policy
                        ui.columns(2, |cols| {
                            cols[0].vertical(|ui| {
                                ui.label(theme::bold_text("Proxy", 12.5, TEXT_PRIMARY));
                                let current_proxy_label = if modal.proxy_id.is_empty() {
                                    "Direct (Không dùng Proxy)".to_string()
                                } else {
                                    proxies_snapshot
                                        .iter()
                                        .find(|p| p.id == modal.proxy_id)
                                        .map(|p| {
                                            format!(
                                                "{} {}:{} ({})",
                                                p.protocol.as_str().to_uppercase(),
                                                p.host,
                                                p.port,
                                                p.status
                                            )
                                        })
                                        .unwrap_or_else(|| modal.proxy_id.clone())
                                };
                                egui::ComboBox::from_id_salt("editor_proxy_combo")
                                    .selected_text(current_proxy_label)
                                    .width(ui.available_width())
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut modal.proxy_id,
                                            String::new(),
                                            "Direct (Không dùng Proxy)",
                                        );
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
                            });

                            cols[1].vertical(|ui| {
                                ui.label(theme::bold_text("Chính sách Core", 12.5, TEXT_PRIMARY));
                                let prev_policy = modal.core_policy;
                                let prev_pin = modal.pinned_core_version.clone();
                                ui.horizontal(|ui| {
                                    if theme::segmented_button(
                                        ui,
                                        "Auto",
                                        modal.core_policy == CorePolicy::Auto,
                                    )
                                    .clicked()
                                    {
                                        modal.core_policy = CorePolicy::Auto;
                                    }
                                    if theme::segmented_button(
                                        ui,
                                        "Pin",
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
                                        ui.add(
                                            egui::TextEdit::singleline(
                                                &mut modal.pinned_core_version,
                                            )
                                            .desired_width(150.0)
                                            .hint_text("VD: 159.0-beta.48"),
                                        );
                                        if !installed_versions.is_empty() {
                                            egui::ComboBox::from_id_salt("editor_pin_ver_pick")
                                                .selected_text("Chọn bản đã cài")
                                                .width(120.0)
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
                            });
                        });

                        // Row 5: Notes
                        ui.vertical(|ui| {
                            ui.label(theme::bold_text("Ghi chú (Notes)", 12.5, TEXT_PRIMARY));
                            ui.add(
                                egui::TextEdit::multiline(&mut modal.notes)
                                    .desired_rows(2)
                                    .desired_width(f32::INFINITY)
                                    .hint_text("Thông tin tài khoản, lưu ý sử dụng..."),
                            );
                        });

                        // Row 6: Opt-in Debug checkbox
                        ui.checkbox(
                            &mut modal.enable_debug,
                            "Mở kèm Debug Port cho Sync/MCP (Opt-in — tắt để giữ điểm anti-detect sạch 100%)",
                        );

                        // Row 7: Fingerprint JSON preview + Random Fingerprint
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(theme::bold_text(
                                    "Fingerprint Preview (JSON)",
                                    12.5,
                                    TEXT_PRIMARY,
                                ));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if theme::secondary_button(ui, "Random Fingerprint")
                                            .clicked()
                                        {
                                            trigger_randomize = true;
                                        }
                                    },
                                );
                            });

                            if let Some(notice) = &modal.os_fp_notice {
                                ui.label(RichText::new(notice).size(11.5).color(ACCENT_CYAN));
                            }

                            theme::subpanel_frame().show(ui, |ui| {
                                egui::ScrollArea::vertical()
                                    .id_salt("editor_fp_scroll")
                                    .max_height(145.0)
                                    .show(ui, |ui| {
                                        ui.add(
                                            egui::TextEdit::multiline(&mut modal.fingerprint_json)
                                                .font(egui::TextStyle::Monospace)
                                                .desired_width(f32::INFINITY)
                                                .interactive(false),
                                        );
                                    });
                            });
                        });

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
            if trimmed_name.is_empty() {
                modal.error = Some("Vui lòng nhập tên Profile.".to_string());
            } else if modal.core_policy == CorePolicy::Pin
                && modal.pinned_core_version.trim().is_empty()
            {
                modal.error = Some("Vui lòng nhập phiên bản Core khi chọn chế độ Pin.".to_string());
            } else {
                modal.error = None;
                modal.saving = true;
                let tags: Vec<String> = modal
                    .tags_input
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                let proxy_opt = if modal.proxy_id.trim().is_empty() {
                    None
                } else {
                    Some(modal.proxy_id.trim().to_string())
                };
                let pinned_opt = if modal.core_policy == CorePolicy::Pin {
                    Some(modal.pinned_core_version.trim().to_string())
                } else {
                    None
                };

                let enable_debug = modal.enable_debug;
                let state = Arc::clone(&self.state);
                let tx = self.tx.clone();
                let ctx_clone = ctx.clone();

                if let Some(edit_id) = modal.editing_id.clone() {
                    let req = UpdateProfileReq {
                        name: Some(trimmed_name),
                        os_target: Some(modal.os_target),
                        core_policy: Some(modal.core_policy),
                        pinned_core_version: Some(pinned_opt),
                        fingerprint: Some(modal.fingerprint.clone()),
                        proxy_id: Some(proxy_opt),
                        group_name: Some(modal.group_name.trim().to_string()),
                        tags: Some(tags),
                        notes: Some(modal.notes.trim().to_string()),
                    };
                    self.rt.spawn(async move {
                        let res = service::update_profile(&state, &edit_id, req)
                            .await
                            .map_err(|e| e.to_string());
                        let _ = tx.send(GuiEvent::ProfileSaved {
                            result: res,
                            launch_after,
                            enable_debug,
                        });
                        ctx_clone.request_repaint();
                    });
                } else {
                    let req = CreateProfileReq {
                        name: trimmed_name,
                        engine: modal.engine,
                        os_target: Some(modal.os_target),
                        core_policy: Some(modal.core_policy),
                        pinned_core_version: pinned_opt,
                        fingerprint: Some(modal.fingerprint.clone()),
                        proxy_id: proxy_opt,
                        group_name: Some(modal.group_name.trim().to_string()),
                        tags: Some(tags),
                        notes: Some(modal.notes.trim().to_string()),
                    };
                    self.rt.spawn(async move {
                        let res = service::create_profile(&state, req)
                            .await
                            .map_err(|e| e.to_string());
                        let _ = tx.send(GuiEvent::ProfileSaved {
                            result: res,
                            launch_after,
                            enable_debug,
                        });
                        ctx_clone.request_repaint();
                    });
                }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Profile;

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
}
