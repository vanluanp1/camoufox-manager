use std::collections::HashSet;
use std::sync::Arc;

use eframe::egui::{self, Vec2};

use crate::models::{AddProxyReq, CheckProxyReq, ProxyPublic, ProxyStatus};
use crate::service;

use super::theme::{
    self, ACCENT_AMBER, ACCENT_CYAN, ACCENT_EMERALD, ACCENT_INDIGO, ACCENT_ROSE, BG_AMBER_SOFT,
    BG_CYAN_SOFT, BG_EMERALD_SOFT, BG_INDIGO_SOFT, BG_ROSE_SOFT, BG_SLATE_SOFT, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY,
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
}

impl CamoufoxApp {
    pub fn render_proxies_view(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        // Card 1: Bulk/Single Proxy Input
        theme::card(ui, |ui| {
            ui.label(theme::bold_text(
                "Thêm Proxy (Đơn lẻ hoặc Hàng loạt)",
                14.5,
                TEXT_PRIMARY,
            ));
            ui.label(theme::muted_text(
                "Hỗ trợ: host:port, host:port:user:pass, http://user:pass@host:port, socks5://user:pass@host:port (mỗi dòng 1 proxy). Local Proxy Relay tự xử lý xác thực.",
                12.0,
            ));
            ui.add_space(6.0);

            ui.add(
                egui::TextEdit::multiline(&mut self.proxies_ui.raw_input)
                    .font(egui::TextStyle::Monospace)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY)
                    .hint_text(
                        "103.120.10.5:8080:myuser:mypass\nsocks5://user:pass@45.77.12.34:1080\nhttp://198.51.100.10:3128",
                    ),
            );

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let adding = self.adding_proxies;
                    ui.add_enabled_ui(!adding, |ui| {
                        let lbl = if adding {
                            "Đang thêm..."
                        } else {
                            "+ Thêm Proxy"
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

        // Toolbar: Search, Status Filter, Visible-Scoped Check Selected / Check All
        let mut filtered: Vec<ProxyPublic> = Vec::new();
        theme::card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);

                ui.add(
                    egui::TextEdit::singleline(&mut self.proxies_ui.search)
                        .desired_width(240.0)
                        .hint_text("Tìm host, IP, quốc gia, múi giờ..."),
                );

                egui::ComboBox::from_id_salt("proxy_status_filter_combo")
                    .selected_text(match self.proxies_ui.status_filter {
                        ProxyStatusFilter::All => "Tất cả trạng thái",
                        ProxyStatusFilter::Live => "Live",
                        ProxyStatusFilter::Dead => "Dead",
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
                            "Live",
                        );
                        ui.selectable_value(
                            &mut self.proxies_ui.status_filter,
                            ProxyStatusFilter::Dead,
                            "Dead",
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

                    ui.add_enabled_ui(!checking && !self.proxies.is_empty(), |ui| {
                        let check_all_label = if checking {
                            "Đang kiểm tra..."
                        } else {
                            "Check tất cả"
                        };
                        if theme::primary_button(ui, check_all_label).clicked() {
                            self.spawn_check_proxies(ctx, Vec::new());
                        }
                    });

                    ui.add_enabled_ui(!checking && selected_count > 0, |ui| {
                        let lbl = format!("Check đã chọn ({selected_count})");
                        if theme::secondary_button(ui, &lbl).clicked() {
                            self.spawn_check_proxies(ctx, visible_selected_ids);
                        }
                    });
                });
            });
        });

        ui.add_space(10.0);

        // Proxies Table Card
        theme::card(ui, |ui| {
            if filtered.is_empty() {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    let msg = if self.proxies.is_empty() {
                        "Chưa có proxy nào trong kho. Dán danh sách proxy ở khung phía trên để thêm."
                    } else {
                        "Không tìm thấy proxy phù hợp với bộ lọc."
                    };
                    ui.label(theme::muted_text(msg, 13.0));
                });
                ui.add_space(24.0);
                return;
            }

            let all_selected = !filtered.is_empty()
                && filtered
                    .iter()
                    .all(|px| self.proxies_ui.selected_ids.contains(&px.id));

            egui::ScrollArea::both()
                .id_salt("proxies_table_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Grid::new("proxies_table_grid")
                        .num_columns(7)
                        .striped(true)
                        .spacing([6.0, 6.0])
                        .min_col_width(20.0)
                        .show(ui, |ui| {
                            // Header (compact 7 columns so Check + Xóa fit cleanly at 1000-1070px)
                            let mut sel_all = all_selected;
                            if ui.checkbox(&mut sel_all, "").changed() {
                                if sel_all {
                                    for px in &filtered {
                                        self.proxies_ui.selected_ids.insert(px.id.clone());
                                    }
                                } else {
                                    for px in &filtered {
                                        self.proxies_ui.selected_ids.remove(&px.id);
                                    }
                                }
                            }
                            ui.label(theme::bold_text("Proxy (Host:Port)", 11.5, TEXT_SECONDARY));
                            ui.label(theme::bold_text("Trạng thái", 11.5, TEXT_SECONDARY));
                            ui.label(theme::bold_text("Exit IP", 11.5, TEXT_SECONDARY));
                            ui.label(theme::bold_text("Vị trí / Múi giờ", 11.5, TEXT_SECONDARY));
                            ui.label(theme::bold_text("Độ trễ", 11.5, TEXT_SECONDARY));
                            ui.label(theme::bold_text("Thao tác", 11.5, TEXT_SECONDARY));
                            ui.end_row();

                            for px in &filtered {
                                let px_id = px.id.clone();
                                let full_endpoint =
                                    format!("{}://{}:{}", px.protocol.as_str(), px.host, px.port);

                                // 1. Checkbox
                                let mut checked = self.proxies_ui.selected_ids.contains(&px_id);
                                if ui.checkbox(&mut checked, "").changed() {
                                    if checked {
                                        self.proxies_ui.selected_ids.insert(px_id.clone());
                                    } else {
                                        self.proxies_ui.selected_ids.remove(&px_id);
                                    }
                                }

                                // 2. Protocol + Auth + host:port stacked cleanly
                                ui.vertical(|ui| {
                                    ui.set_min_width(140.0);
                                    ui.set_max_width(195.0);
                                    let host_port = format!("{}:{}", px.host, px.port);
                                    let short_hp: String = host_port.chars().take(24).collect();
                                    let disp_hp = if host_port.chars().count() > 24 {
                                        format!("{short_hp}…")
                                    } else {
                                        short_hp
                                    };
                                    ui.label(theme::mono_text(disp_hp, 11.5, TEXT_PRIMARY))
                                        .on_hover_text(&full_endpoint);
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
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
                                            theme::pill_badge(
                                                ui,
                                                "No Auth",
                                                TEXT_SECONDARY,
                                                BG_SLATE_SOFT,
                                            );
                                        }
                                    });
                                });

                                // 3. Status badge
                                ui.horizontal(|ui| match px.status {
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
                                ui.label(theme::mono_text(
                                    px.exit_ip.as_deref().unwrap_or("—"),
                                    11.5,
                                    TEXT_PRIMARY,
                                ));

                                // 5. Country/City + Timezone stacked
                                ui.vertical(|ui| {
                                    ui.set_max_width(145.0);
                                    let loc = match (
                                        px.country.as_deref().filter(|s| !s.is_empty()),
                                        px.city.as_deref().filter(|s| !s.is_empty()),
                                    ) {
                                        (Some(c), Some(city)) => format!("{c} · {city}"),
                                        (Some(c), None) => c.to_string(),
                                        (None, Some(city)) => city.to_string(),
                                        (None, None) => "—".to_string(),
                                    };
                                    ui.label(theme::muted_text(loc, 11.5));
                                    if let Some(tz) =
                                        px.timezone.as_deref().filter(|s| !s.is_empty())
                                    {
                                        ui.label(theme::mono_text(tz, 10.5, TEXT_MUTED));
                                    }
                                });

                                // 6. Latency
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

                                // 7. Actions
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    ui.add_enabled_ui(!self.checking_proxies, |ui| {
                                        if theme::compact_button(
                                            ui,
                                            "Check",
                                            BG_CYAN_SOFT,
                                            ACCENT_CYAN,
                                        )
                                        .clicked()
                                        {
                                            self.spawn_check_proxies(ctx, vec![px_id.clone()]);
                                        }
                                    });
                                    if theme::compact_button(ui, "Xóa", BG_ROSE_SOFT, ACCENT_ROSE)
                                        .clicked()
                                    {
                                        self.proxies_ui.delete_confirm = Some(ProxyDeleteConfirm {
                                            id: px_id.clone(),
                                            label: full_endpoint,
                                        });
                                    }
                                });

                                ui.end_row();
                            }
                        });
                });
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

    fn spawn_check_proxies(&mut self, ctx: &egui::Context, ids: Vec<String>) {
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
}
