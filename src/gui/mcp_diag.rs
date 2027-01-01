use eframe::egui::{self, Color32, Vec2};
use serde_json::json;

use crate::models::AppSettings;

use super::theme::{
    self, ACCENT_AMBER, ACCENT_CYAN, ACCENT_EMERALD, ACCENT_INDIGO, ACCENT_ROSE, BG_CYAN_SOFT,
    BG_EMERALD_SOFT, BG_INDIGO_SOFT, BG_SLATE_SOFT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use super::CamoufoxApp;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogLevelFilter {
    #[default]
    All,
    Error,
    Warn,
    Info,
    Debug,
}

impl LogLevelFilter {
    fn label(self) -> &'static str {
        match self {
            Self::All => "Mọi mức độ",
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
        }
    }

    fn matches(self, level: &str) -> bool {
        match self {
            Self::All => true,
            Self::Error => level.eq_ignore_ascii_case("ERROR"),
            Self::Warn => level.eq_ignore_ascii_case("WARN"),
            Self::Info => level.eq_ignore_ascii_case("INFO"),
            Self::Debug => level.eq_ignore_ascii_case("DEBUG"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsSubTab {
    #[default]
    General,
    AiMcp,
    Diagnostics,
}

#[derive(Debug)]
pub struct McpDiagViewState {
    pub active_tab: SettingsSubTab,
    pub token_revealed: bool,
    pub settings_draft: AppSettings,
    pub settings_dirty: bool,
    pub log_level_filter: LogLevelFilter,
    pub log_search: String,
}

impl Default for McpDiagViewState {
    fn default() -> Self {
        Self {
            active_tab: SettingsSubTab::General,
            token_revealed: false,
            settings_draft: AppSettings::default(),
            settings_dirty: false,
            log_level_filter: LogLevelFilter::All,
            log_search: String::new(),
        }
    }
}

impl CamoufoxApp {
    pub fn render_mcp_diag_view(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        if !self.mcp_ui.settings_dirty {
            self.mcp_ui.settings_draft = self.settings.clone();
        }

        // Clean 3-sub-tab switcher (eliminates giant scroll wall!)
        ui.horizontal(|ui| {
            theme::segmented_track(ui, |ui| {
                if theme::segmented_button(
                    ui,
                    "Cài đặt chung",
                    self.mcp_ui.active_tab == SettingsSubTab::General,
                )
                .clicked()
                {
                    self.mcp_ui.active_tab = SettingsSubTab::General;
                }
                if theme::segmented_button(
                    ui,
                    "Kết nối AI (MCP)",
                    self.mcp_ui.active_tab == SettingsSubTab::AiMcp,
                )
                .clicked()
                {
                    self.mcp_ui.active_tab = SettingsSubTab::AiMcp;
                }
                if theme::segmented_button(
                    ui,
                    "Chẩn đoán & Nhật ký",
                    self.mcp_ui.active_tab == SettingsSubTab::Diagnostics,
                )
                .clicked()
                {
                    self.mcp_ui.active_tab = SettingsSubTab::Diagnostics;
                    self.spawn_refresh_diagnostics(ctx);
                }
            });
        });

        ui.add_space(12.0);

        egui::ScrollArea::vertical()
            .id_salt("mcp_diag_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| match self.mcp_ui.active_tab {
                SettingsSubTab::General => self.render_global_settings_card(ctx, ui),
                SettingsSubTab::AiMcp => self.render_mcp_config_card(ctx, ui),
                SettingsSubTab::Diagnostics => self.render_diagnostics_card(ctx, ui),
            });
    }

    fn render_mcp_config_card(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let binary_path = std::env::current_exe()
            .map(crate::config::normalize_windows_verbatim_path)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "camoufox-manager".to_string());
        let data_dir = self.state.paths.data_dir.to_string_lossy().into_owned();
        let http_url = format!("http://127.0.0.1:{}/mcp", self.port);
        let raw_token = self.state.auth_token.to_string();
        let masked_token = mask_token(&raw_token);
        let display_token = if self.mcp_ui.token_revealed {
            raw_token.to_string()
        } else {
            masked_token.clone()
        };

        let stdio_json = serde_json::to_string_pretty(&json!({
            "mcpServers": {
                "camoufox-manager": {
                    "command": binary_path,
                    "args": ["--mcp", "--data-dir", data_dir]
                }
            }
        }))
        .unwrap_or_default();

        let http_json_real = serde_json::to_string_pretty(&json!({
            "mcpServers": {
                "camoufox-manager-http": {
                    "url": http_url,
                    "transport": "streamable-http",
                    "headers": {
                        "Authorization": format!("Bearer {raw_token}")
                    }
                }
            }
        }))
        .unwrap_or_default();

        let http_json_display = serde_json::to_string_pretty(&json!({
            "mcpServers": {
                "camoufox-manager-http": {
                    "url": http_url,
                    "transport": "streamable-http",
                    "headers": {
                        "Authorization": format!("Bearer {display_token}")
                    }
                }
            }
        }))
        .unwrap_or_default();

        theme::card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.vertical(|ui| {
                    ui.label(theme::bold_text(
                        "Kết nối AI Agent qua MCP (Antigravity / Codex / Claude Code)",
                        15.0,
                        TEXT_PRIMARY,
                    ));
                    ui.label(theme::muted_text(
                        "Sao chép JSON cấu hình Stdio (--mcp) hoặc Streamable HTTP (/mcp) kèm Bearer Token cục bộ.",
                        12.0,
                    ));
                });
            });

            ui.add_space(8.0);

            // Bearer Token bar
            theme::subpanel_frame().show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(theme::bold_text("Bearer Auth Token:", 12.0, TEXT_SECONDARY));
                    ui.label(theme::mono_text(&display_token, 12.0, ACCENT_CYAN));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::secondary_button(ui, "Copy Token").clicked() {
                            ctx.copy_text(raw_token.to_string());
                            self.push_toast(
                                theme::ToastKind::Success,
                                "Đã sao chép Bearer Token vào clipboard",
                            );
                        }
                        let toggle_lbl = if self.mcp_ui.token_revealed {
                            "Ẩn Token"
                        } else {
                            "Hiện Token"
                        };
                        if theme::ghost_button(ui, toggle_lbl).clicked() {
                            self.mcp_ui.token_revealed = !self.mcp_ui.token_revealed;
                        }
                    });
                });
            });

            ui.add_space(10.0);

            let mut copy_stdio = false;
            let mut copy_http = false;

            theme::responsive_two_col(
                ui,
                14.0,
                860.0,
                0.5,
                |ui| {
                    render_mcp_snippet_box(
                        ui,
                        "Stdio (--mcp)",
                        "Antigravity / Claude Code / Codex",
                        ACCENT_EMERALD,
                        BG_EMERALD_SOFT,
                        &stdio_json,
                        "mcp_stdio_block",
                        &mut copy_stdio,
                    );
                },
                |ui| {
                    render_mcp_snippet_box(
                        ui,
                        "Streamable HTTP (/mcp)",
                        "Bearer Auth · 127.0.0.1",
                        ACCENT_CYAN,
                        BG_CYAN_SOFT,
                        &http_json_display,
                        "mcp_http_block",
                        &mut copy_http,
                    );
                },
            );

            if copy_stdio {
                ctx.copy_text(stdio_json);
                self.push_toast(
                    theme::ToastKind::Success,
                    "Đã sao chép cấu hình MCP Stdio JSON",
                );
            }
            if copy_http {
                ctx.copy_text(http_json_real);
                self.push_toast(
                    theme::ToastKind::Success,
                    "Đã sao chép cấu hình MCP Streamable HTTP JSON (kèm Token thật)",
                );
            }
        });
    }

    fn render_global_settings_card(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let mut save_clicked = false;

        theme::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(theme::bold_text("Cài đặt chung", 15.0, TEXT_PRIMARY));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let saving = self.saving_settings;
                    ui.add_enabled_ui(!saving, |ui| {
                        let lbl = if saving {
                            "Đang lưu..."
                        } else {
                            "Lưu cài đặt"
                        };
                        if theme::primary_button(ui, lbl).clicked() {
                            save_clicked = true;
                        }
                    });
                });
            });

            ui.add_space(12.0);

            let draft = &mut self.mcp_ui.settings_draft;
            let dirty = &mut self.mcp_ui.settings_dirty;

            // Group 1: Clean Linear/macOS-style Automation switches
            theme::section_label(ui, "Tự động hóa");
            ui.add_space(6.0);
            theme::inset_row_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;

                if ui
                    .checkbox(
                        &mut draft.auto_update_cores,
                        "Tự động cập nhật nhân trình duyệt mới",
                    )
                    .changed()
                {
                    *dirty = true;
                }

                if ui
                    .checkbox(
                        &mut draft.auto_sync_geoip_on_launch,
                        "Tự đồng bộ múi giờ / GeoIP proxy xoay mỗi lần mở hồ sơ",
                    )
                    .changed()
                {
                    *dirty = true;
                }
                ui.label(theme::muted_text(
                    "Proxy mới chưa kiểm tra sẽ luôn tự đồng bộ múi giờ khi mở.",
                    11.0,
                ));

                ui.horizontal_wrapped(|ui| {
                    if ui
                        .checkbox(&mut draft.auto_backup_enabled, "Tự sao lưu định kỳ")
                        .changed()
                    {
                        *dirty = true;
                    }
                    ui.add_space(16.0);
                    ui.label(theme::muted_text("Giữ lại:", 12.0));
                    if ui
                        .add(
                            egui::DragValue::new(&mut draft.auto_backup_keep)
                                .range(1..=100)
                                .suffix(" bản"),
                        )
                        .changed()
                    {
                        *dirty = true;
                    }
                });
            });

            ui.add_space(14.0);
            theme::section_divider(ui);

            // Group 2: Network & Default Grid / Sync in strictly clipped responsive 2-col
            let mut settings_state = (draft, dirty);
            theme::responsive_two_col_mut(
                ui,
                16.0,
                640.0,
                0.5,
                &mut settings_state,
                |(draft, dirty), ui| {
                    theme::section_label(ui, "Lưới cửa sổ & Cổng mạng");
                    ui.add_space(6.0);
                    theme::inset_row_frame().show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 8.0;
                        ui.horizontal(|ui| {
                            ui.label(theme::muted_text("Số cột (0 = Tự động):", 12.0));
                            if ui
                                .add(
                                    egui::DragValue::new(&mut draft.default_grid_cols)
                                        .range(0..=12),
                                )
                                .changed()
                            {
                                **dirty = true;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label(theme::muted_text("Số hàng (0 = Tự động):", 12.0));
                            if ui
                                .add(
                                    egui::DragValue::new(&mut draft.default_grid_rows)
                                        .range(0..=12),
                                )
                                .changed()
                            {
                                **dirty = true;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label(theme::muted_text("Khoảng cách:", 12.0));
                            if ui
                                .add(
                                    egui::DragValue::new(&mut draft.default_grid_gap)
                                        .range(0..=64)
                                        .suffix(" px"),
                                )
                                .changed()
                            {
                                **dirty = true;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label(theme::muted_text("Cổng Local API:", 12.0));
                            if ui
                                .add(egui::DragValue::new(&mut draft.bind_port).range(1024..=65535))
                                .changed()
                            {
                                **dirty = true;
                            }
                        });
                        ui.label(theme::muted_text(
                            "Đổi cổng có hiệu lực khi khởi động lại ứng dụng.",
                            11.0,
                        ));
                    });
                },
                |(draft, dirty), ui| {
                    theme::section_label(ui, "Độ trễ đồng bộ mặc định");
                    ui.add_space(6.0);
                    theme::inset_row_frame().show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 8.0;
                        ui.horizontal(|ui| {
                            ui.label(theme::muted_text("Độ trễ tối thiểu:", 12.0));
                            if ui
                                .add(
                                    egui::DragValue::new(&mut draft.default_jitter_min_ms)
                                        .range(0..=2000)
                                        .suffix(" ms"),
                                )
                                .changed()
                            {
                                **dirty = true;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label(theme::muted_text("Độ trễ tối đa:", 12.0));
                            if ui
                                .add(
                                    egui::DragValue::new(&mut draft.default_jitter_max_ms)
                                        .range(0..=3000)
                                        .suffix(" ms"),
                                )
                                .changed()
                            {
                                **dirty = true;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label(theme::muted_text("Độ lệch click:", 12.0));
                            if ui
                                .add(
                                    egui::DragValue::new(&mut draft.default_click_jitter_px)
                                        .range(0..=20)
                                        .prefix("±")
                                        .suffix(" px"),
                                )
                                .changed()
                            {
                                **dirty = true;
                            }
                        });
                    });
                },
            );
        });

        if save_clicked {
            let mut to_save = self.mcp_ui.settings_draft.clone();
            if to_save.bind_port == 0 {
                to_save.bind_port = AppSettings::default().bind_port;
            }
            if to_save.auto_backup_keep == 0 {
                to_save.auto_backup_keep = 1;
            }
            if to_save.default_jitter_max_ms < to_save.default_jitter_min_ms {
                to_save.default_jitter_max_ms = to_save.default_jitter_min_ms;
            }
            to_save.default_click_jitter_px = to_save.default_click_jitter_px.max(0);
            self.spawn_save_settings(ctx, to_save, true);
        }
    }

    fn render_diagnostics_card(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let diag_opt = self.diagnostics.clone();

        theme::card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.vertical(|ui| {
                    ui.label(theme::bold_text(
                        "Chẩn đoán hệ thống & Nhật ký JSON (Diagnostics)",
                        15.0,
                        TEXT_PRIMARY,
                    ));
                    ui.label(theme::muted_text(
                        "Tự động che mật khẩu proxy & auth token — sẵn sàng gửi AI Agent phân tích sự cố.",
                        12.0,
                    ));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::primary_button(ui, "Copy Diagnostics cho AI").clicked() {
                        if let Some(diag) = &diag_opt {
                            if let Ok(json_str) = serde_json::to_string_pretty(diag) {
                                ctx.copy_text(json_str);
                                self.push_toast(
                                    theme::ToastKind::Success,
                                    "Đã sao chép JSON Diagnostics (đã che bí mật) cho AI",
                                );
                            }
                        } else {
                            self.push_toast(
                                theme::ToastKind::Warning,
                                "Đang tải dữ liệu chẩn đoán...",
                            );
                        }
                    }
                    if theme::secondary_button(ui, "Làm mới").clicked() {
                        self.spawn_refresh_diagnostics(ctx);
                    }
                });
            });

            ui.add_space(10.0);

            let Some(diag) = diag_opt else {
                ui.label(theme::muted_text("Đang tải dữ liệu chẩn đoán...", 12.5));
                return;
            };

            // Summary strip
            ui.horizontal_wrapped(|ui| {
                theme::stat_chip(
                    ui,
                    "OS / DE:",
                    &format!("{}/{} · {}", diag.os, diag.arch, diag.desktop_env),
                    ACCENT_CYAN,
                );
                theme::stat_chip(
                    ui,
                    "Đang chạy:",
                    &diag.running_profiles.len().to_string(),
                    ACCENT_EMERALD,
                );
                theme::stat_chip(
                    ui,
                    "Active Relays:",
                    &diag.active_relays.len().to_string(),
                    ACCENT_INDIGO,
                );
                theme::stat_chip(
                    ui,
                    "GeoIP:",
                    if diag.geoip_available {
                        "Sẵn sàng"
                    } else {
                        "Online fallback"
                    },
                    if diag.geoip_available {
                        ACCENT_EMERALD
                    } else {
                        ACCENT_AMBER
                    },
                );
                theme::stat_chip(ui, "Phiên bản:", &diag.app_version, TEXT_SECONDARY);
            });

            ui.add_space(10.0);

            // Relays & Running Profiles (collapse to single column on narrow windows)
            let render_relays = |ui: &mut egui::Ui| {
                theme::subpanel_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::bold_text(
                        format!("Active Local Proxy Relays ({})", diag.active_relays.len()),
                        12.5,
                        ACCENT_INDIGO,
                    ));
                    ui.add_space(4.0);
                    if diag.active_relays.is_empty() {
                        ui.label(theme::muted_text(
                            "Không có relay nào đang hoạt động.",
                            12.0,
                        ));
                    } else {
                        egui::ScrollArea::vertical()
                            .id_salt("diag_relays_scroll")
                            .max_height(120.0)
                            .show(ui, |ui| {
                                for r in &diag.active_relays {
                                    let auth_tag = if r.has_auth { " [Auth]" } else { "" };
                                    ui.label(theme::mono_text(
                                        format!(
                                            "127.0.0.1:{} -> {}://{}:{}{} (conn: {})",
                                            r.listen_port,
                                            r.upstream_protocol,
                                            r.upstream_host,
                                            r.upstream_port,
                                            auth_tag,
                                            r.active_connections
                                        ),
                                        11.5,
                                        TEXT_PRIMARY,
                                    ));
                                }
                            });
                    }
                });
            };

            let render_running = |ui: &mut egui::Ui| {
                theme::subpanel_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(theme::bold_text(
                        format!("Running Profiles & Ports ({})", diag.running_profiles.len()),
                        12.5,
                        ACCENT_EMERALD,
                    ));
                    ui.add_space(4.0);
                    if diag.running_profiles.is_empty() {
                        ui.label(theme::muted_text("Không có profile nào đang chạy.", 12.0));
                    } else {
                        egui::ScrollArea::vertical()
                            .id_salt("diag_running_scroll")
                            .max_height(120.0)
                            .show(ui, |ui| {
                                for rp in &diag.running_profiles {
                                    let dbg = rp
                                        .debug_port
                                        .map(|d| format!(" · Debug :{d}"))
                                        .unwrap_or_default();
                                    let rel = rp
                                        .relay_port
                                        .map(|r| format!(" · Relay :{r}"))
                                        .unwrap_or_default();
                                    ui.label(theme::mono_text(
                                        format!(
                                            "{} [{}] PID {}{}{}",
                                            rp.name, rp.engine, rp.pid, rel, dbg
                                        ),
                                        11.5,
                                        TEXT_PRIMARY,
                                    ));
                                }
                            });
                    }
                });
            };

            theme::responsive_two_col(ui, 14.0, 860.0, 0.5, render_relays, render_running);

            ui.add_space(10.0);

            // Redacted Log Viewer with Level & Keyword Filter
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::bold_text(
                    "Nhật ký chẩn đoán (Redacted Logs)",
                    12.5,
                    TEXT_PRIMARY,
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.mcp_ui.log_search)
                            .desired_width(210.0)
                            .hint_text("Lọc từ khóa log..."),
                    );
                    egui::ComboBox::from_id_salt("diag_log_level_combo")
                        .selected_text(self.mcp_ui.log_level_filter.label())
                        .width(120.0)
                        .show_ui(ui, |ui| {
                            for lvl in [
                                LogLevelFilter::All,
                                LogLevelFilter::Error,
                                LogLevelFilter::Warn,
                                LogLevelFilter::Info,
                                LogLevelFilter::Debug,
                            ] {
                                ui.selectable_value(
                                    &mut self.mcp_ui.log_level_filter,
                                    lvl,
                                    lvl.label(),
                                );
                            }
                        });
                });
            });

            ui.add_space(6.0);

            let kw = self.mcp_ui.log_search.trim().to_lowercase();
            let filtered_logs: Vec<_> = diag
                .recent_logs
                .iter()
                .rev()
                .filter(|e| self.mcp_ui.log_level_filter.matches(&e.level))
                .filter(|e| {
                    if kw.is_empty() {
                        return true;
                    }
                    format!("{} {} {}", e.level, e.target, e.message)
                        .to_lowercase()
                        .contains(&kw)
                })
                .collect();

            theme::subpanel_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                if filtered_logs.is_empty() {
                    ui.label(theme::muted_text("Không có dòng log nào phù hợp.", 12.0));
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("diag_logs_scroll")
                        .max_height(240.0)
                        .show(ui, |ui| {
                            for entry in filtered_logs {
                                let lvl_color = match entry.level.to_ascii_uppercase().as_str() {
                                    "ERROR" => ACCENT_ROSE,
                                    "WARN" => ACCENT_AMBER,
                                    "INFO" => ACCENT_CYAN,
                                    _ => TEXT_MUTED,
                                };
                                let short_ts = theme::format_short_datetime(&entry.timestamp);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 2.0);
                                    ui.label(theme::mono_text(short_ts, 11.0, TEXT_MUTED));
                                    ui.label(theme::mono_text(
                                        format!("[{}]", entry.level),
                                        11.0,
                                        lvl_color,
                                    ));
                                    ui.label(theme::mono_text(&entry.target, 11.0, ACCENT_INDIGO));
                                    ui.label(theme::mono_text(&entry.message, 11.5, TEXT_PRIMARY));
                                });
                            }
                        });
                }
            });

            let _ = (BG_INDIGO_SOFT, BG_SLATE_SOFT);
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn render_mcp_snippet_box(
    ui: &mut egui::Ui,
    title: &str,
    badge: &str,
    badge_fg: Color32,
    badge_bg: Color32,
    snippet: &str,
    scroll_id: &str,
    copied_out: &mut bool,
) {
    theme::subpanel_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(theme::bold_text(title, 12.5, TEXT_PRIMARY));
            theme::pill_badge(ui, badge, badge_fg, badge_bg);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::secondary_button(ui, "Copy").clicked() {
                    *copied_out = true;
                }
            });
        });
        ui.add_space(6.0);
        egui::ScrollArea::both()
            .id_salt(scroll_id)
            .max_height(175.0)
            .show(ui, |ui| {
                let mut view_text = snippet.to_string();
                ui.add(
                    egui::TextEdit::multiline(&mut view_text)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY)
                        .interactive(false),
                );
            });
    });
}

fn mask_token(token: &str) -> String {
    let chars: Vec<char> = token.chars().collect();
    if chars.len() <= 10 {
        return "••••••••".to_string();
    }
    let suffix: String = chars[chars.len() - 6..].iter().collect();
    format!("••••••••••••••••••••{suffix}")
}
