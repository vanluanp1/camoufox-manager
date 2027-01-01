use std::collections::HashSet;
use std::sync::Arc;

use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke, Vec2};

use crate::models::{AddProxyReq, CheckProxyReq, ProxyPublic, ProxyStatus};
use crate::service;

use super::theme::{
    self, ACCENT_AMBER, ACCENT_CYAN, ACCENT_EMERALD, ACCENT_INDIGO, ACCENT_ROSE, BG_AMBER_SOFT,
    BG_CARD, BG_CARD_HOVER, BG_CYAN_SOFT, BG_EMERALD_SOFT, BG_INDIGO_SOFT, BG_INPUT, BG_ROSE_SOFT,
    BG_ROW_ALT, ROW_DIVIDER, STROKE_SUBTLE, TEXT_MUTED, TEXT_PRIMARY,
};
use super::{CamoufoxApp, GuiEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProxyStatusFilter {
    #[default]
    All,
    Live,
    Dead,
    Unchecked,
}

#[derive(Debug, Clone)]
pub struct ProxyDeleteConfirm {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Default)]
pub struct ProxiesViewState {
    pub raw_input: String,
    pub search: String,
    pub status_filter: ProxyStatusFilter,
    pub selected_ids: HashSet<String>,
    pub delete_confirm: Option<ProxyDeleteConfirm>,
    pub show_add_drawer: bool,
    pub add_drawer_initialized: bool,
}

impl CamoufoxApp {
    pub fn render_proxies_view(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        // Open inline Add Proxy drawer automatically ONLY when 0 proxies exist
        if !self.proxies_ui.add_drawer_initialized {
            self.proxies_ui.show_add_drawer = self.proxies.is_empty();
            if !self.proxies.is_empty() {
                self.proxies_ui.add_drawer_initialized = true;
            }
        }

        // Collapsible Add Proxy Drawer
        if self.proxies_ui.show_add_drawer {
            theme::card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(theme::bold_text("Thêm Proxy mới", 14.0, TEXT_PRIMARY));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::ghost_button(ui, "Đóng").clicked() {
                            self.proxies_ui.show_add_drawer = false;
                            self.proxies_ui.add_drawer_initialized = true;
                        }
                    });
                });
                ui.label(theme::muted_text(
                    "Mỗi dòng 1 proxy — hỗ trợ HTTP, HTTPS, SOCKS5 có hoặc không có tài khoản.",
                    11.5,
                ));
                ui.add_space(6.0);

                ui.add(
                    egui::TextEdit::multiline(&mut self.proxies_ui.raw_input)
                        .font(egui::TextStyle::Monospace)
                        .desired_rows(3)
                        .desired_width(f32::INFINITY)
                        .hint_text("host:port:user:pass hoặc socks5://user:pass@host:port"),
                );

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let adding = self.adding_proxies;
                        ui.add_enabled_ui(!adding, |ui| {
                            let lbl = if adding {
                                "Đang thêm..."
                            } else {
                                "Thêm vào kho"
                            };
                            if theme::primary_button(ui, lbl).clicked() {
                                let raw = self.proxies_ui.raw_input.trim().to_string();
                                if raw.is_empty() {
                                    self.push_toast(
                                        theme::ToastKind::Warning,
                                        "Vui lòng nhập ít nhất 1 dòng proxy.",
                                    );
                                } else {
                                    self.spawn_add_proxies(ctx, raw);
                                    self.proxies_ui.add_drawer_initialized = true;
                                }
                            }
                        });
                        if theme::ghost_button(ui, "Xóa ô nhập").clicked() {
                            self.proxies_ui.raw_input.clear();
                        }
                    });
                });
            });
            ui.add_space(10.0);
        }

        // Compact 1-Row Filter & Bulk Check Toolbar
        let mut filtered: Vec<ProxyPublic> = Vec::new();
        Frame::NONE
            .fill(BG_CARD)
            .stroke(Stroke::new(1.0_f32, STROKE_SUBTLE))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);

                    ui.add(
                        egui::TextEdit::singleline(&mut self.proxies_ui.search)
                            .desired_width(240.0)
                            .hint_text("Tìm host, IP, quốc gia, múi giờ..."),
                    );

                    egui::ComboBox::from_id_salt("proxy_status_filter_combo")
                        .selected_text(match self.proxies_ui.status_filter {
                            ProxyStatusFilter::All => "Tất cả trạng thái",
                            ProxyStatusFilter::Live => "Sống (Live)",
                            ProxyStatusFilter::Dead => "Lỗi (Dead)",
                            ProxyStatusFilter::Unchecked => "Chưa kiểm tra",
                        })
                        .width(150.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.proxies_ui.status_filter,
                                ProxyStatusFilter::All,
                                "Tất cả trạng thái",
                            );
                            ui.selectable_value(
                                &mut self.proxies_ui.status_filter,
                                ProxyStatusFilter::Live,
                                "Sống (Live)",
                            );
                            ui.selectable_value(
                                &mut self.proxies_ui.status_filter,
                                ProxyStatusFilter::Dead,
                                "Lỗi (Dead)",
                            );
                            ui.selectable_value(
                                &mut self.proxies_ui.status_filter,
                                ProxyStatusFilter::Unchecked,
                                "Chưa kiểm tra",
                            );
                        });

                    filtered = filter_proxies(
                        &self.proxies,
                        &self.proxies_ui.search,
                        self.proxies_ui.status_filter,
                    );
                    let visible_selected_ids =
                        visible_selected_proxy_ids(&filtered, &self.proxies_ui.selected_ids);

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let checking = self.checking_proxies;
                        let selected_count = visible_selected_ids.len();

                        ui.add_enabled_ui(!checking && selected_count > 0, |ui| {
                            let lbl = format!("Kiểm tra đã chọn ({selected_count})");
                            if theme::secondary_button(ui, &lbl).clicked() {
                                self.spawn_check_proxies(ctx, visible_selected_ids);
                            }
                        });
                    });
                });
            });

        ui.add_space(10.0);

        // Full-Width Proportional Proxies Table Card
        theme::table_card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());

            if filtered.is_empty() {
                ui.add_space(32.0);
                ui.vertical_centered(|ui| {
                    let msg = if self.proxies.is_empty() {
                        "Chưa có proxy nào trong kho. Dán danh sách proxy ở khung phía trên để thêm."
                    } else {
                        "Không tìm thấy proxy phù hợp với bộ lọc."
                    };
                    ui.label(theme::muted_text(msg, 13.0));
                });
                ui.add_space(32.0);
                return;
            }

            let all_selected = !filtered.is_empty()
                && filtered
                    .iter()
                    .all(|px| self.proxies_ui.selected_ids.contains(&px.id));

            let avail_w = ui.available_width().floor();
            let table_w = avail_w.max(720.0);
            let cols = compute_proxy_table_columns(table_w);
            let col_widths = [
                cols.chk,
                cols.endpoint,
                cols.status,
                cols.exit_ip,
                cols.location,
                cols.latency,
                cols.actions,
            ];
            let header_h = 34.0;
            let row_h = 60.0;

            let render_proxy_table = |ui: &mut egui::Ui, app: &mut CamoufoxApp| {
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
                    let mut sel_all = all_selected;
                    if ui.checkbox(&mut sel_all, "").changed() {
                        if sel_all {
                            for px in &filtered {
                                app.proxies_ui.selected_ids.insert(px.id.clone());
                            }
                        } else {
                            for px in &filtered {
                                app.proxies_ui.selected_ids.remove(&px.id);
                            }
                        }
                    }
                });
                theme::table_cell_mid_left(ui, hdr_cols[1], 8.0, |ui| {
                    ui.label(theme::bold_text("PROXY (HOST:PORT)", 10.5, TEXT_MUTED));
                });
                theme::table_cell_mid_left(ui, hdr_cols[2], 8.0, |ui| {
                    ui.label(theme::bold_text("TRẠNG THÁI", 10.5, TEXT_MUTED));
                });
                theme::table_cell_mid_left(ui, hdr_cols[3], 8.0, |ui| {
                    ui.label(theme::bold_text("EXIT IP", 10.5, TEXT_MUTED));
                });
                theme::table_cell_mid_left(ui, hdr_cols[4], 8.0, |ui| {
                    ui.label(theme::bold_text("VỊ TRÍ / MÚI GIỜ", 10.5, TEXT_MUTED));
                });
                theme::table_cell_mid_left(ui, hdr_cols[5], 8.0, |ui| {
                    ui.label(theme::bold_text("ĐỘ TRỄ", 10.5, TEXT_MUTED));
                });
                theme::table_cell_mid_right(ui, hdr_cols[6], 16.0, |ui| {
                    ui.label(theme::bold_text("THAO TÁC", 10.5, TEXT_MUTED));
                });

                // Scrollable Body Rows
                egui::ScrollArea::vertical()
                    .id_salt("proxies_table_vscroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_min_width(table_w);
                        ui.spacing_mut().item_spacing = Vec2::ZERO;

                        for (idx, px) in filtered.iter().enumerate() {
                            let px_id = px.id.clone();
                            let full_endpoint =
                                format!("{}://{}:{}", px.protocol.as_str(), px.host, px.port);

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
                                let mut checked = app.proxies_ui.selected_ids.contains(&px_id);
                                if ui.checkbox(&mut checked, "").changed() {
                                    if checked {
                                        app.proxies_ui.selected_ids.insert(px_id.clone());
                                    } else {
                                        app.proxies_ui.selected_ids.remove(&px_id);
                                    }
                                }
                            });

                            // 2. Endpoint + Protocol / Auth badges
                            theme::table_cell_stacked(ui, row_cols[1], 8.0, 7.0, |ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                let host_port = format!("{}:{}", px.host, px.port);
                                ui.add(
                                    egui::Label::new(theme::mono_text(
                                        &host_port,
                                        12.0,
                                        TEXT_PRIMARY,
                                    ))
                                    .truncate(),
                                )
                                .on_hover_text(&full_endpoint);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 5.0;
                                    theme::pill_badge(
                                        ui,
                                        &px.protocol.as_str().to_uppercase(),
                                        ACCENT_CYAN,
                                        BG_CYAN_SOFT,
                                    );
                                    if px.has_auth {
                                        theme::pill_badge(
                                            ui,
                                            "Auth",
                                            ACCENT_INDIGO,
                                            BG_INDIGO_SOFT,
                                        );
                                    } else {
                                        ui.label(
                                            RichText::new("No Auth").size(10.5).color(TEXT_MUTED),
                                        );
                                    }
                                    if !px.name.is_empty() {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&px.name)
                                                    .size(10.5)
                                                    .color(TEXT_MUTED),
                                            )
                                            .truncate(),
                                        );
                                    }
                                });
                            });

                            // 3. Status
                            theme::table_cell_mid_left(ui, row_cols[2], 8.0, |ui| match px.status {
                                ProxyStatus::Live => {
                                    theme::dot_pill_badge(
                                        ui,
                                        "Live",
                                        ACCENT_EMERALD,
                                        ACCENT_EMERALD,
                                        BG_EMERALD_SOFT,
                                    );
                                }
                                ProxyStatus::Dead => {
                                    theme::dot_pill_badge(
                                        ui,
                                        "Dead",
                                        ACCENT_ROSE,
                                        ACCENT_ROSE,
                                        BG_ROSE_SOFT,
                                    );
                                }
                                ProxyStatus::Unchecked => {
                                    theme::dot_pill_badge(
                                        ui,
                                        "Unchecked",
                                        ACCENT_AMBER,
                                        ACCENT_AMBER,
                                        BG_AMBER_SOFT,
                                    );
                                }
                            });

                            // 4. Exit IP
                            theme::table_cell_mid_left(ui, row_cols[3], 8.0, |ui| {
                                ui.add(
                                    egui::Label::new(theme::mono_text(
                                        px.exit_ip.as_deref().unwrap_or("—"),
                                        11.8,
                                        TEXT_PRIMARY,
                                    ))
                                    .truncate(),
                                );
                            });

                            // 5. Location & Timezone
                            let tz_opt = px.timezone.as_deref().filter(|s| !s.is_empty());
                            let loc = match (
                                px.country.as_deref().filter(|s| !s.is_empty()),
                                px.city.as_deref().filter(|s| !s.is_empty()),
                            ) {
                                (Some(c), Some(city)) => format!("{c} · {city}"),
                                (Some(c), None) => c.to_string(),
                                (None, Some(city)) => city.to_string(),
                                (None, None) => "—".to_string(),
                            };
                            if let Some(tz) = tz_opt {
                                theme::table_cell_stacked(ui, row_cols[4], 8.0, 10.0, |ui| {
                                    ui.spacing_mut().item_spacing.y = 3.0;
                                    ui.add(
                                        egui::Label::new(theme::muted_text(&loc, 11.8)).truncate(),
                                    );
                                    ui.add(
                                        egui::Label::new(theme::mono_text(tz, 10.5, TEXT_MUTED))
                                            .truncate(),
                                    );
                                });
                            } else {
                                theme::table_cell_mid_left(ui, row_cols[4], 8.0, |ui| {
                                    ui.add(
                                        egui::Label::new(theme::muted_text(&loc, 11.8)).truncate(),
                                    );
                                });
                            }

                            // 6. Latency
                            theme::table_cell_mid_left(ui, row_cols[5], 8.0, |ui| {
                                let latency_txt = px
                                    .latency_ms
                                    .map(|ms| format!("{ms} ms"))
                                    .unwrap_or_else(|| "—".to_string());
                                let lat_color = match px.latency_ms {
                                    Some(ms) if ms < 300 => ACCENT_EMERALD,
                                    Some(ms) if ms < 900 => ACCENT_AMBER,
                                    Some(_) => ACCENT_ROSE,
                                    None => TEXT_MUTED,
                                };
                                ui.label(theme::mono_text(latency_txt, 11.5, lat_color));
                            });

                            // 7. Actions (right-aligned flush inside rightmost column)
                            theme::table_cell_mid_right(ui, row_cols[6], 16.0, |ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                if theme::row_ghost_button(
                                    ui,
                                    "Xóa",
                                    Color32::from_rgb(235, 110, 130),
                                )
                                .clicked()
                                {
                                    app.proxies_ui.delete_confirm = Some(ProxyDeleteConfirm {
                                        id: px_id.clone(),
                                        label: full_endpoint.clone(),
                                    });
                                }
                                ui.add_enabled_ui(!app.checking_proxies, |ui| {
                                    if theme::compact_button(
                                        ui,
                                        "Check",
                                        BG_CYAN_SOFT,
                                        ACCENT_CYAN,
                                    )
                                    .clicked()
                                    {
                                        app.spawn_check_proxies(ctx, vec![px_id.clone()]);
                                    }
                                });
                            });
                        }
                    });
            };

            if avail_w < 720.0 {
                egui::ScrollArea::horizontal()
                    .id_salt("proxies_table_hscroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        render_proxy_table(ui, self);
                    });
            } else {
                render_proxy_table(ui, self);
            }
        });

        self.render_proxy_delete_confirm_modal(ctx);
    }

    fn render_proxy_delete_confirm_modal(&mut self, ctx: &egui::Context) {
        let Some(target) = self.proxies_ui.delete_confirm.take() else {
            return;
        };

        let mut keep_open = true;
        let mut close_clicked = false;
        let mut confirmed = false;

        egui::Window::new("Xác nhận xóa Proxy")
            .id(egui::Id::new("proxy_delete_confirm_modal"))
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                theme::alert_banner(
                    ui,
                    &format!(
                        "Bạn có chắc muốn xóa proxy \"{}\"? Các profile đang chạy dùng proxy này sẽ tự chuyển sang Direct.",
                        target.label
                    ),
                    ACCENT_ROSE,
                    BG_ROSE_SOFT,
                    ACCENT_ROSE,
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::danger_button(ui, "Xóa Proxy").clicked() {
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
            self.spawn_delete_proxy(ctx, target.id);
        } else if keep_open {
            self.proxies_ui.delete_confirm = Some(target);
        }
    }

    fn spawn_add_proxies(&mut self, ctx: &egui::Context, raw_lines: String) {
        if self.adding_proxies {
            return;
        }
        self.adding_proxies = true;
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = tokio::task::spawn_blocking(move || {
                let req = AddProxyReq {
                    raw_lines: Some(raw_lines),
                    ..Default::default()
                };
                service::add_proxies(&state, req)
            })
            .await
            .map_err(|e| format!("task join error: {e}"))
            .and_then(|r| r.map_err(|e| e.to_string()))
            .map(|val| summarize_add_proxies_result(&val));
            let _ = tx.send(GuiEvent::ProxiesAdded(res));
            ctx_clone.request_repaint();
        });
    }

    pub(crate) fn spawn_check_proxies(&mut self, ctx: &egui::Context, ids: Vec<String>) {
        self.checking_proxies = true;
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = service::check_proxies(&state, CheckProxyReq { ids })
                .await
                .map(|checked| checked.len())
                .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::ProxiesChecked(res));
            ctx_clone.request_repaint();
        });
    }

    fn spawn_delete_proxy(&self, ctx: &egui::Context, proxy_id: String) {
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = async {
                let affected: Vec<String> = {
                    let st = Arc::clone(&state);
                    let pid = proxy_id.clone();
                    tokio::task::spawn_blocking(move || {
                        let affected = st
                            .db
                            .list_profiles(None)?
                            .into_iter()
                            .filter(|p| p.proxy_id.as_deref() == Some(pid.as_str()))
                            .map(|p| p.id)
                            .collect::<Vec<_>>();
                        st.db.delete_proxy(&pid)?;
                        Ok::<_, crate::error::AppError>(affected)
                    })
                    .await
                    .map_err(|e| crate::error::AppError::Internal(e.to_string()))??
                };
                for prof_id in affected {
                    let _ = service::hotswap_profile_relay(&state, &prof_id, None).await;
                }
                Ok::<_, crate::error::AppError>(proxy_id)
            }
            .await
            .map_err(|e| e.to_string());

            let _ = tx.send(GuiEvent::ProxyDeleted(res));
            ctx_clone.request_repaint();
        });
    }
}

/// Summarize `service::add_proxies` output: on partial parse errors, surface `ToastKind::Warning`
/// with the first parse error detail and preserve the user's textarea (`clear_input = false`).
fn summarize_add_proxies_result(val: &serde_json::Value) -> (theme::ToastKind, String, bool) {
    let added = val.get("added").and_then(|v| v.as_u64()).unwrap_or(0);
    let errors = val
        .get("errors")
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if !errors.is_empty() {
        let first_err = errors
            .first()
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("định dạng không hợp lệ");
        (
            theme::ToastKind::Warning,
            format!(
                "Đã thêm {added} proxy ({} dòng lỗi: {first_err})",
                errors.len()
            ),
            false,
        )
    } else {
        (
            theme::ToastKind::Success,
            format!("Đã thêm {added} proxy vào kho"),
            true,
        )
    }
}

fn filter_proxies(
    proxies: &[ProxyPublic],
    search: &str,
    status_filter: ProxyStatusFilter,
) -> Vec<ProxyPublic> {
    let query = search.trim().to_lowercase();
    proxies
        .iter()
        .filter(|px| {
            match status_filter {
                ProxyStatusFilter::All => {}
                ProxyStatusFilter::Live if px.status != ProxyStatus::Live => return false,
                ProxyStatusFilter::Dead if px.status != ProxyStatus::Dead => return false,
                ProxyStatusFilter::Unchecked if px.status != ProxyStatus::Unchecked => {
                    return false;
                }
                _ => {}
            }
            if query.is_empty() {
                return true;
            }
            let hay = format!(
                "{} {}:{} {} {} {} {}",
                px.protocol,
                px.host,
                px.port,
                px.exit_ip.as_deref().unwrap_or(""),
                px.country.as_deref().unwrap_or(""),
                px.city.as_deref().unwrap_or(""),
                px.timezone.as_deref().unwrap_or(""),
            )
            .to_lowercase();
            hay.contains(&query)
        })
        .cloned()
        .collect()
}

fn visible_selected_proxy_ids(
    filtered: &[ProxyPublic],
    selected_ids: &HashSet<String>,
) -> Vec<String> {
    filtered
        .iter()
        .filter(|px| selected_ids.contains(&px.id))
        .map(|px| px.id.clone())
        .collect()
}

#[derive(Debug, Clone, Copy)]
struct ProxyTableCols {
    chk: f32,
    endpoint: f32,
    status: f32,
    exit_ip: f32,
    location: f32,
    latency: f32,
    actions: f32,
}

fn compute_proxy_table_columns(table_w: f32) -> ProxyTableCols {
    let chk = 38.0;
    let status = 104.0;
    let latency = 74.0;
    let actions = 114.0;
    let flex = (table_w - chk - status - latency - actions).max(390.0);
    let endpoint = (flex * 0.39).floor();
    let exit_ip = (flex * 0.25).floor();
    let location = (flex - endpoint - exit_ip).max(120.0);
    ProxyTableCols {
        chk,
        endpoint,
        status,
        exit_ip,
        location,
        latency,
        actions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ProxyProtocol;
    use serde_json::json;

    #[test]
    fn summarize_add_proxies_result_warns_and_preserves_input_on_partial_errors() {
        let clean = summarize_add_proxies_result(&json!({
            "added": 2,
            "errors": []
        }));
        assert_eq!(clean.0, theme::ToastKind::Success);
        assert!(clean.1.contains("2 proxy"));
        assert!(clean.2, "clean add should clear textarea");

        let partial = summarize_add_proxies_result(&json!({
            "added": 1,
            "errors": ["line 2: proxy missing :port", "line 3: invalid port"]
        }));
        assert_eq!(partial.0, theme::ToastKind::Warning);
        assert!(partial.1.contains("1 proxy"));
        assert!(partial.1.contains("2 dòng lỗi"));
        assert!(partial.1.contains("line 2: proxy missing :port"));
        assert!(!partial.2, "partial errors must preserve textarea");
    }

    #[test]
    fn visible_selected_proxy_ids_excludes_filtered_out_rows() {
        let proxies = vec![
            ProxyPublic {
                id: "px-live".to_string(),
                name: "Live US".to_string(),
                protocol: ProxyProtocol::Http,
                host: "1.1.1.1".to_string(),
                port: 8080,
                username: None,
                has_auth: false,
                status: ProxyStatus::Live,
                exit_ip: None,
                country: Some("US".to_string()),
                region: None,
                city: None,
                timezone: None,
                latitude: None,
                longitude: None,
                latency_ms: Some(40),
                last_checked_at: None,
                created_at: "2026-01-01T00:00:00Z".to_string(),
                updated_at: "2026-01-01T00:00:00Z".to_string(),
            },
            ProxyPublic {
                id: "px-dead".to_string(),
                name: "Dead DE".to_string(),
                protocol: ProxyProtocol::Socks5,
                host: "2.2.2.2".to_string(),
                port: 1080,
                username: None,
                has_auth: false,
                status: ProxyStatus::Dead,
                exit_ip: None,
                country: Some("DE".to_string()),
                region: None,
                city: None,
                timezone: None,
                latitude: None,
                longitude: None,
                latency_ms: None,
                last_checked_at: None,
                created_at: "2026-01-01T00:00:00Z".to_string(),
                updated_at: "2026-01-01T00:00:00Z".to_string(),
            },
        ];
        let mut selected = HashSet::new();
        selected.insert("px-live".to_string());
        selected.insert("px-dead".to_string());

        let filtered = filter_proxies(&proxies, "", ProxyStatusFilter::Live);
        let visible = visible_selected_proxy_ids(&filtered, &selected);
        assert_eq!(visible, vec!["px-live".to_string()]);
    }

    #[test]
    fn compute_proxy_table_columns_fills_full_width() {
        for width in [720.0_f32, 1080.0, 1440.0, 1920.0] {
            let cols = compute_proxy_table_columns(width);
            let sum = cols.chk
                + cols.endpoint
                + cols.status
                + cols.exit_ip
                + cols.location
                + cols.latency
                + cols.actions;
            assert!((sum - width).abs() <= 1.0, "sum {sum} != width {width}");
        }
    }
}
