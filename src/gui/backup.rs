use std::collections::HashSet;
use std::sync::Arc;

use eframe::egui::{self, CornerRadius, Vec2};

use crate::backup;
use crate::models::{BackupInfo, BackupMode, CreateBackupReq, RestoreBackupReq, RestoreMode};

use super::theme::{
    self, ACCENT_AMBER, ACCENT_CYAN, ACCENT_EMERALD, ACCENT_INDIGO, ACCENT_ROSE, BG_AMBER_SOFT,
    BG_CYAN_SOFT, BG_EMERALD_SOFT, BG_INDIGO_SOFT, BG_ROSE_SOFT, BG_SLATE_SOFT, TEXT_PRIMARY,
    TEXT_SECONDARY,
};
use super::{CamoufoxApp, GuiEvent};

#[derive(Debug, Clone)]
pub struct RestoreModalState {
    pub filename: String,
    pub encrypted: bool,
    pub mode: RestoreMode,
    pub password: String,
    pub confirmed: bool,
    pub error: Option<String>,
}

#[derive(Debug)]
pub struct BackupViewState {
    pub mode: BackupMode,
    pub selected_profile_ids: HashSet<String>,
    pub exclude_cache: bool,
    pub cross_os_cookies: bool,
    pub password: String,
    pub notes: String,
    pub restore_modal: Option<RestoreModalState>,
    pub delete_confirm_filename: Option<String>,
}

impl Default for BackupViewState {
    fn default() -> Self {
        Self {
            mode: BackupMode::Full,
            selected_profile_ids: HashSet::new(),
            exclude_cache: true,
            cross_os_cookies: true,
            password: String::new(),
            notes: String::new(),
            restore_modal: None,
            delete_confirm_filename: None,
        }
    }
}

impl CamoufoxApp {
    pub fn render_backup_view(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_salt("backup_view_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                theme::responsive_two_col_mut(
                    ui,
                    16.0,
                    960.0,
                    0.44,
                    self,
                    |app, ui| app.render_create_backup_card(ctx, ui),
                    |app, ui| app.render_existing_backups_card(ctx, ui),
                );
            });

        self.render_restore_modal(ctx);
        self.render_delete_backup_confirm_modal(ctx);
    }

    fn render_create_backup_card(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let profiles_snapshot = self.profiles.clone();

        theme::card(ui, |ui| {
            ui.label(theme::bold_text("Tạo bản sao lưu", 15.0, TEXT_PRIMARY));
            ui.label(theme::muted_text(
                "Đóng gói dữ liệu an toàn, hỗ trợ lọc cache nhẹ và mã hóa mật khẩu.",
                12.0,
            ));

            ui.add_space(12.0);

            // Backup Mode
            ui.label(theme::bold_text("Phạm vi sao lưu", 12.5, TEXT_PRIMARY));
            ui.add_space(4.0);
            theme::segmented_track(ui, |ui| {
                if theme::segmented_button(
                    ui,
                    "Toàn bộ dữ liệu",
                    self.backup_ui.mode == BackupMode::Full,
                )
                .clicked()
                {
                    self.backup_ui.mode = BackupMode::Full;
                }
                if theme::segmented_button(
                    ui,
                    "Chọn từng hồ sơ",
                    self.backup_ui.mode == BackupMode::Selected,
                )
                .clicked()
                {
                    self.backup_ui.mode = BackupMode::Selected;
                }
            });

            if self.backup_ui.mode == BackupMode::Selected {
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(theme::bold_text(
                        format!(
                            "Chọn hồ sơ ({}/{})",
                            self.backup_ui.selected_profile_ids.len(),
                            profiles_snapshot.len()
                        ),
                        12.0,
                        TEXT_SECONDARY,
                    ));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::ghost_button(ui, "Bỏ chọn").clicked() {
                            self.backup_ui.selected_profile_ids.clear();
                        }
                        if theme::ghost_button(ui, "Chọn tất cả").clicked() {
                            for p in &profiles_snapshot {
                                self.backup_ui
                                    .selected_profile_ids
                                    .insert(p.profile.id.clone());
                            }
                        }
                    });
                });
                ui.add_space(4.0);
                theme::inset_row_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    if profiles_snapshot.is_empty() {
                        ui.label(theme::muted_text("Chưa có hồ sơ nào.", 12.0));
                    } else {
                        egui::ScrollArea::vertical()
                            .id_salt("backup_profile_picker_scroll")
                            .max_height(150.0)
                            .show(ui, |ui| {
                                for p in &profiles_snapshot {
                                    let id = p.profile.id.clone();
                                    let mut checked =
                                        self.backup_ui.selected_profile_ids.contains(&id);
                                    if ui
                                        .checkbox(
                                            &mut checked,
                                            format!(
                                                "{} ({} · {})",
                                                p.profile.name,
                                                p.profile.engine,
                                                p.profile.os_target
                                            ),
                                        )
                                        .changed()
                                    {
                                        if checked {
                                            self.backup_ui.selected_profile_ids.insert(id.clone());
                                        } else {
                                            self.backup_ui.selected_profile_ids.remove(&id);
                                        }
                                    }
                                }
                            });
                    }
                });
            }

            ui.add_space(12.0);

            ui.checkbox(
                &mut self.backup_ui.exclude_cache,
                "Bỏ Cache cho nhẹ (giảm 70–90% dung lượng)",
            );
            ui.add_space(4.0);
            ui.checkbox(
                &mut self.backup_ui.cross_os_cookies,
                "Kèm Cookie chuyển máy (Linux / Windows)",
            );

            ui.add_space(12.0);

            ui.label(theme::bold_text(
                "Mật khẩu bảo vệ (tùy chọn)",
                12.5,
                TEXT_PRIMARY,
            ));
            ui.add_space(4.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.backup_ui.password)
                    .password(true)
                    .desired_width(f32::INFINITY)
                    .hint_text("Để trống nếu không mã hóa (.zip thường)..."),
            );

            ui.add_space(10.0);
            ui.label(theme::bold_text("Ghi chú (tùy chọn)", 12.5, TEXT_PRIMARY));
            ui.add_space(4.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.backup_ui.notes)
                    .desired_width(f32::INFINITY)
                    .hint_text("VD: Trước khi nâng cấp trình duyệt..."),
            );

            ui.add_space(14.0);
            let creating = self.creating_backup;
            ui.add_enabled_ui(!creating, |ui| {
                let lbl = if creating {
                    "Đang đóng gói bản sao lưu..."
                } else {
                    "Tạo bản sao lưu"
                };
                if ui
                    .add_sized(
                        Vec2::new(ui.available_width(), 36.0),
                        egui::Button::new(theme::bold_text(lbl, 13.0, egui::Color32::WHITE))
                            .fill(ACCENT_INDIGO)
                            .corner_radius(CornerRadius::same(8)),
                    )
                    .clicked()
                {
                    let selected_ids: Vec<String> = self
                        .backup_ui
                        .selected_profile_ids
                        .iter()
                        .filter(|id| profiles_snapshot.iter().any(|p| &p.profile.id == *id))
                        .cloned()
                        .collect();

                    if self.backup_ui.mode == BackupMode::Selected && selected_ids.is_empty() {
                        self.push_toast(
                            theme::ToastKind::Warning,
                            "Vui lòng chọn ít nhất 1 hồ sơ khi sao lưu theo chế độ Chọn từng hồ sơ.",
                        );
                    } else {
                        let pw = self.backup_ui.password.trim().to_string();
                        let notes = self.backup_ui.notes.trim().to_string();
                        let req = CreateBackupReq {
                            mode: self.backup_ui.mode,
                            profile_ids: if self.backup_ui.mode == BackupMode::Selected {
                                selected_ids
                            } else {
                                Vec::new()
                            },
                            exclude_cache: self.backup_ui.exclude_cache,
                            cross_os_cookies: self.backup_ui.cross_os_cookies,
                            password: (!pw.is_empty()).then_some(pw),
                            notes: (!notes.is_empty()).then_some(notes),
                        };
                        self.spawn_create_backup(ctx, req);
                    }
                }
            });
        });
    }

    fn render_existing_backups_card(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let backups_snapshot: Vec<BackupInfo> = self.backups.clone();

        theme::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(theme::bold_text(
                    format!("Lịch sử sao lưu ({})", backups_snapshot.len()),
                    15.0,
                    TEXT_PRIMARY,
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::secondary_button(ui, "Làm mới").clicked() {
                        self.spawn_refresh_backups(ctx);
                    }
                });
            });
            ui.label(theme::muted_text(
                "Tệp lưu tại data/backups/ — chọn bản sao lưu để Khôi phục hoặc Xóa.",
                12.0,
            ));

            ui.add_space(12.0);

            if backups_snapshot.is_empty() {
                ui.add_space(28.0);
                ui.vertical_centered(|ui| {
                    ui.label(theme::muted_text(
                        "Chưa có bản sao lưu nào trong data/backups/.",
                        13.0,
                    ));
                });
                ui.add_space(28.0);
                return;
            }

            egui::ScrollArea::vertical()
                .id_salt("backups_list_scroll")
                .max_height(500.0)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    for item in &backups_snapshot {
                        theme::inset_row_frame().show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.vertical(|ui| {
                                ui.add(
                                    egui::Label::new(theme::mono_text(
                                        &item.filename,
                                        12.5,
                                        TEXT_PRIMARY,
                                    ))
                                    .truncate(),
                                )
                                .on_hover_text(&item.filename);

                                ui.add_space(5.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                                    let mode_lbl = match item.mode {
                                        BackupMode::Full => "Toàn bộ",
                                        BackupMode::Selected => "Từng hồ sơ",
                                    };
                                    theme::pill_badge(ui, mode_lbl, TEXT_PRIMARY, BG_SLATE_SOFT);
                                    if item.encrypted {
                                        theme::pill_badge(
                                            ui,
                                            "Mã hóa .cfbak",
                                            ACCENT_INDIGO,
                                            BG_INDIGO_SOFT,
                                        );
                                    }
                                    if item.cross_os_cookies {
                                        theme::pill_badge(
                                            ui,
                                            "Chuyển máy",
                                            ACCENT_CYAN,
                                            BG_CYAN_SOFT,
                                        );
                                    }
                                    if item.exclude_cache {
                                        theme::pill_badge(
                                            ui,
                                            "Không Cache",
                                            ACCENT_EMERALD,
                                            BG_EMERALD_SOFT,
                                        );
                                    }
                                });

                                ui.add_space(5.0);
                                let meta = format!(
                                    "{} · {} hồ sơ · {}",
                                    theme::format_bytes(item.size_bytes),
                                    item.profile_count,
                                    theme::format_short_datetime(&item.created_at)
                                );
                                ui.label(theme::muted_text(meta, 11.5));
                                if !item.notes.is_empty() {
                                    ui.label(theme::muted_text(&item.notes, 11.5));
                                }

                                ui.add_space(8.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 4.0);
                                    if theme::compact_button(
                                        ui,
                                        "Khôi phục",
                                        BG_CYAN_SOFT,
                                        ACCENT_CYAN,
                                    )
                                    .clicked()
                                    {
                                        self.backup_ui.restore_modal = Some(RestoreModalState {
                                            filename: item.filename.clone(),
                                            encrypted: item.encrypted,
                                            mode: RestoreMode::Merge,
                                            password: String::new(),
                                            confirmed: false,
                                            error: None,
                                        });
                                    }
                                    if theme::compact_button(ui, "Xóa", BG_ROSE_SOFT, ACCENT_ROSE)
                                        .clicked()
                                    {
                                        self.backup_ui.delete_confirm_filename =
                                            Some(item.filename.clone());
                                    }
                                });
                            });
                        });
                    }
                });
        });
    }

    fn render_restore_modal(&mut self, ctx: &egui::Context) {
        let Some(mut modal) = self.backup_ui.restore_modal.take() else {
            return;
        };

        let mut keep_open = true;
        let mut close_clicked = false;
        let mut submit_req: Option<RestoreBackupReq> = None;
        let restoring = self.restoring_backup;

        let max_modal_h = (ctx.screen_rect().height() - 120.0).max(260.0);

        egui::Window::new("Khôi phục bản sao lưu")
            .id(egui::Id::new("backup_restore_modal"))
            .collapsible(false)
            .resizable(false)
            .default_width(480.0)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("backup_restore_modal_scroll")
                    .max_height(max_modal_h)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 10.0;

                        ui.horizontal(|ui| {
                            ui.label(theme::muted_text("Tệp sao lưu:", 12.0));
                            ui.label(theme::mono_text(&modal.filename, 12.5, ACCENT_CYAN));
                        });

                        ui.label(theme::bold_text("Chế độ khôi phục", 12.5, TEXT_PRIMARY));
                        ui.vertical(|ui| {
                            ui.radio_value(
                                &mut modal.mode,
                                RestoreMode::Merge,
                                "Gộp dữ liệu — Giữ hồ sơ cũ, chỉ thêm/cập nhật từ bản sao lưu",
                            );
                            ui.radio_value(
                                &mut modal.mode,
                                RestoreMode::Full,
                                "Khôi phục toàn bộ — Ghi đè dữ liệu hiện tại",
                            );
                        });

                        if modal.encrypted {
                            ui.vertical(|ui| {
                                ui.label(theme::bold_text(
                                    "Mật khẩu giải mã (.cfbak) *",
                                    12.5,
                                    TEXT_PRIMARY,
                                ));
                                ui.add(
                                    egui::TextEdit::singleline(&mut modal.password)
                                        .password(true)
                                        .desired_width(f32::INFINITY)
                                        .hint_text("Nhập mật khẩu đã dùng khi tạo bản sao lưu..."),
                                );
                            });
                        }

                        theme::alert_banner(
                            ui,
                            "Lưu ý: Hãy đảm bảo mọi cửa sổ trình duyệt đang mở đã được đóng trước khi khôi phục.",
                            ACCENT_AMBER,
                            BG_AMBER_SOFT,
                            ACCENT_AMBER,
                        );

                        ui.checkbox(&mut modal.confirmed, "Tôi hiểu và xác nhận khôi phục");

                        if let Some(err) = &modal.error {
                            theme::alert_banner(ui, err, ACCENT_ROSE, BG_ROSE_SOFT, ACCENT_ROSE);
                        }

                        theme::section_divider(ui);

                        ui.horizontal(|ui| {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let can_submit = modal.confirmed && !restoring;
                                ui.add_enabled_ui(can_submit, |ui| {
                                    let lbl = if restoring {
                                        "Đang khôi phục..."
                                    } else {
                                        "Xác nhận khôi phục"
                                    };
                                    if theme::danger_button(ui, lbl).clicked() {
                                        if modal.encrypted && modal.password.trim().is_empty() {
                                            modal.error = Some(
                                                "Bản sao lưu được mã hóa — vui lòng nhập mật khẩu."
                                                    .to_string(),
                                            );
                                        } else {
                                            modal.error = None;
                                            let pw = modal.password.trim().to_string();
                                            submit_req = Some(RestoreBackupReq {
                                                filename: modal.filename.clone(),
                                                mode: modal.mode,
                                                password: (!pw.is_empty()).then_some(pw),
                                                confirm: true,
                                            });
                                        }
                                    }
                                });
                                ui.add_enabled_ui(!restoring, |ui| {
                                    if theme::ghost_button(ui, "Hủy").clicked() {
                                        close_clicked = true;
                                    }
                                });
                            });
                        });
                    });
            });

        if close_clicked && !restoring {
            keep_open = false;
        }
        if restoring {
            keep_open = true;
        }

        if let Some(req) = submit_req {
            self.spawn_restore_backup(ctx, req);
        }
        if keep_open {
            self.backup_ui.restore_modal = Some(modal);
        }
    }

    fn render_delete_backup_confirm_modal(&mut self, ctx: &egui::Context) {
        let Some(filename) = self.backup_ui.delete_confirm_filename.take() else {
            return;
        };
        let mut keep_open = true;
        let mut close_clicked = false;
        let mut confirmed = false;

        egui::Window::new("Xác nhận xóa bản sao lưu")
            .id(egui::Id::new("backup_delete_confirm_modal"))
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                theme::alert_banner(
                    ui,
                    &format!("Bạn có chắc muốn xóa vĩnh viễn tệp sao lưu \"{filename}\"?"),
                    ACCENT_ROSE,
                    BG_ROSE_SOFT,
                    ACCENT_ROSE,
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::danger_button(ui, "Xóa tệp").clicked() {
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
            self.spawn_delete_backup(ctx, filename);
        } else if keep_open {
            self.backup_ui.delete_confirm_filename = Some(filename);
        }
    }

    fn spawn_create_backup(&mut self, ctx: &egui::Context, req: CreateBackupReq) {
        self.creating_backup = true;
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = backup::create_backup(&state, &req)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::BackupCreated(res));
            ctx_clone.request_repaint();
        });
    }

    fn spawn_restore_backup(&mut self, ctx: &egui::Context, req: RestoreBackupReq) {
        self.restoring_backup = true;
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = backup::restore_backup(&state, &req)
                .await
                .map(|_| format!("Đã khôi phục thành công từ {}", req.filename))
                .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::BackupRestored(res));
            ctx_clone.request_repaint();
        });
    }

    fn spawn_delete_backup(&self, ctx: &egui::Context, filename: String) {
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();
        self.rt.spawn(async move {
            let res = backup::delete_backup(&state, &filename)
                .await
                .map(|_| format!("Đã xóa bản sao lưu {filename}"))
                .map_err(|e| e.to_string());
            let _ = tx.send(GuiEvent::BackupDeleted(res));
            ctx_clone.request_repaint();
        });
    }
}
