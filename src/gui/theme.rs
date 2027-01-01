use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontData, FontDefinitions, FontFamily, FontId,
    Frame, Margin, Order, RichText, Shadow, Stroke, StrokeKind, TextStyle, Vec2, Visuals,
};

use crate::error::{AppError, AppResult};

// ============================================================================
// Embedded Assets (Icons & Vietnamese-Capable Noto Sans Fonts)
// ============================================================================

const WINDOW_ICON_PNG: &[u8] = include_bytes!("../../assets/icon-256.png");
const SIDEBAR_LOGO_PNG: &[u8] = include_bytes!("../../assets/icon-64.png");
const NOTO_SANS_REGULAR_TTF: &[u8] = include_bytes!("../../assets/fonts/NotoSans-Regular.ttf");
const NOTO_SANS_BOLD_TTF: &[u8] = include_bytes!("../../assets/fonts/NotoSans-Bold.ttf");

pub const FONT_KEY_REGULAR: &str = "noto_sans_regular";
pub const FONT_KEY_BOLD: &str = "noto_sans_bold";
pub const FONT_FAMILY_BOLD: &str = "Bold";

// ============================================================================
// Obsidian Matte Dark Palette (Dolphin{anty} / GPM / Linear Aesthetic)
// ============================================================================

pub const BG_WINDOW: Color32 = Color32::from_rgb(9, 12, 18); // #090c12
pub const BG_PANEL: Color32 = Color32::from_rgb(13, 17, 26); // #0d111a
pub const BG_CARD: Color32 = Color32::from_rgb(17, 22, 34); // #111622
pub const BG_CARD_HOVER: Color32 = Color32::from_rgb(22, 29, 45); // #161d2d
pub const BG_INPUT: Color32 = Color32::from_rgb(12, 16, 25); // #0c1019
pub const BG_ELEVATED: Color32 = Color32::from_rgb(25, 34, 52); // #192234
pub const BG_ROW_ALT: Color32 = Color32::from_rgb(14, 19, 30); // #0e131e

pub const STROKE_SUBTLE: Color32 = Color32::from_rgb(28, 37, 56); // #1c2538
pub const STROKE_STRONG: Color32 = Color32::from_rgb(42, 54, 80); // #2a3650
pub const ROW_DIVIDER: Color32 = Color32::from_rgb(24, 32, 50); // #182032

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(241, 245, 249); // #f1f5f9
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(154, 168, 191); // #9aa8bf
pub const TEXT_MUTED: Color32 = Color32::from_rgb(131, 146, 171); // #8392ab

pub const ACCENT_INDIGO: Color32 = Color32::from_rgb(79, 110, 247); // #4f6ef7
pub const ACCENT_CYAN: Color32 = Color32::from_rgb(56, 189, 248); // #38bdf8
pub const ACCENT_ORANGE: Color32 = Color32::from_rgb(249, 115, 22); // #f97316
pub const ACCENT_EMERALD: Color32 = Color32::from_rgb(16, 185, 129); // #10b981
pub const ACCENT_ROSE: Color32 = Color32::from_rgb(239, 68, 68); // #ef4444
pub const ACCENT_AMBER: Color32 = Color32::from_rgb(245, 158, 11); // #f59e0b

// Soft low-opacity tinted badge & banner fills (premultiplied RGBA for const safety & clean alpha blending)
pub const BG_INDIGO_SOFT: Color32 = Color32::from_rgba_premultiplied(11, 16, 35, 36);
pub const BG_CYAN_SOFT: Color32 = Color32::from_rgba_premultiplied(7, 22, 29, 30);
pub const BG_ORANGE_SOFT: Color32 = Color32::from_rgba_premultiplied(33, 15, 3, 34);
pub const BG_EMERALD_SOFT: Color32 = Color32::from_rgba_premultiplied(2, 23, 16, 32);
pub const BG_ROSE_SOFT: Color32 = Color32::from_rgba_premultiplied(30, 9, 9, 32);
pub const BG_AMBER_SOFT: Color32 = Color32::from_rgba_premultiplied(31, 20, 1, 32);
pub const BG_SLATE_SOFT: Color32 = Color32::from_rgba_premultiplied(15, 17, 20, 26);

// ============================================================================
// Embedded Icon & Font Loaders
// ============================================================================

/// Decode the embedded `assets/icon-256.png` into an `egui::IconData` for the native window icon.
pub fn load_window_icon() -> AppResult<egui::IconData> {
    let img = image::load_from_memory(WINDOW_ICON_PNG)
        .map_err(|err| {
            AppError::Internal(format!("failed to decode embedded icon-256.png: {err}"))
        })?
        .into_rgba8();
    let (width, height) = img.dimensions();
    Ok(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

/// Decode the embedded `assets/icon-64.png` into raw RGBA8 bytes and `(width, height)` for the sidebar logo.
pub fn load_sidebar_logo_rgba() -> AppResult<(Vec<u8>, u32, u32)> {
    let img = image::load_from_memory(SIDEBAR_LOGO_PNG)
        .map_err(|err| AppError::Internal(format!("failed to decode embedded icon-64.png: {err}")))?
        .into_rgba8();
    let (width, height) = img.dimensions();
    Ok((img.into_raw(), width, height))
}

/// Build `egui::FontDefinitions` embedding `NotoSans-Regular.ttf` (primary proportional + fallback)
/// and `NotoSans-Bold.ttf` (`FontFamily::Name("Bold")`) for crisp Vietnamese diacritics on Linux & Windows.
pub fn build_font_definitions() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();

    fonts.font_data.insert(
        FONT_KEY_REGULAR.to_string(),
        Arc::new(FontData::from_static(NOTO_SANS_REGULAR_TTF)),
    );
    fonts.font_data.insert(
        FONT_KEY_BOLD.to_string(),
        Arc::new(FontData::from_static(NOTO_SANS_BOLD_TTF)),
    );

    // Primary Proportional font: NotoSans-Regular first, keeping egui's built-in symbol fallbacks.
    let prop = fonts.families.entry(FontFamily::Proportional).or_default();
    prop.insert(0, FONT_KEY_REGULAR.to_string());

    // Monospace fallback: append NotoSans-Regular so Vietnamese log/note text never shows tofu glyphs.
    let mono = fonts.families.entry(FontFamily::Monospace).or_default();
    mono.push(FONT_KEY_REGULAR.to_string());

    // Custom Bold family: NotoSans-Bold -> NotoSans-Regular -> default symbol fallbacks.
    let mut bold_chain = vec![FONT_KEY_BOLD.to_string(), FONT_KEY_REGULAR.to_string()];
    if let Some(default_prop) = fonts.families.get(&FontFamily::Proportional) {
        for name in default_prop {
            if !bold_chain.contains(name) {
                bold_chain.push(name.clone());
            }
        }
    }
    fonts
        .families
        .insert(FontFamily::Name(FONT_FAMILY_BOLD.into()), bold_chain);

    fonts
}

/// Apply the Dark Slate visual theme, spacing, typography, and embedded Vietnamese fonts.
/// Pins `ThemePreference::Dark` and populates both `Theme::Dark` and `Theme::Light` styles so
/// Windows/Linux OS Light Mode can never revert `TextEdit`, `ComboBox`, or `Checkbox` widgets to
/// white-on-dark light visuals.
pub fn apply_dark_slate_theme(ctx: &egui::Context) {
    ctx.set_fonts(build_font_definitions());
    ctx.set_theme(egui::Theme::Dark);

    let mut visuals = Visuals::dark();
    visuals.dark_mode = true;
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.panel_fill = BG_WINDOW;
    visuals.window_fill = BG_PANEL;
    visuals.extreme_bg_color = BG_INPUT;
    visuals.faint_bg_color = Color32::from_rgb(18, 25, 40);
    visuals.code_bg_color = BG_INPUT;
    visuals.hyperlink_color = ACCENT_CYAN;
    visuals.warn_fg_color = ACCENT_AMBER;
    visuals.error_fg_color = ACCENT_ROSE;

    visuals.window_corner_radius = CornerRadius::same(12);
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.window_stroke = Stroke::new(1.0_f32, STROKE_STRONG);
    visuals.window_shadow = Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(140),
    };
    visuals.popup_shadow = Shadow {
        offset: [0, 4],
        blur: 14,
        spread: 0,
        color: Color32::from_black_alpha(120),
    };

    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(99, 102, 241, 75);
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT_INDIGO);

    visuals.widgets.noninteractive.bg_fill = BG_CARD;
    visuals.widgets.noninteractive.weak_bg_fill = BG_CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, STROKE_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_SECONDARY);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(7);

    visuals.widgets.inactive.bg_fill = BG_ELEVATED;
    visuals.widgets.inactive.weak_bg_fill = BG_ELEVATED;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, STROKE_SUBTLE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(7);

    visuals.widgets.hovered.bg_fill = BG_CARD_HOVER;
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(34, 46, 68);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, STROKE_STRONG);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(7);
    visuals.widgets.hovered.expansion = 0.0;

    visuals.widgets.active.bg_fill = ACCENT_INDIGO;
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(79, 70, 229);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT_INDIGO);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.corner_radius = CornerRadius::same(7);
    visuals.widgets.active.expansion = 0.0;

    visuals.widgets.open.bg_fill = BG_ELEVATED;
    visuals.widgets.open.weak_bg_fill = BG_ELEVATED;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, ACCENT_INDIGO);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.open.corner_radius = CornerRadius::same(7);

    visuals.striped = true;
    visuals.slider_trailing_fill = true;
    visuals.interact_cursor = Some(CursorIcon::PointingHand);

    let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
    style.visuals = visuals;
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    style.spacing.window_margin = Margin::same(16);
    style.spacing.interact_size = Vec2::new(40.0, 28.0);
    style.spacing.combo_width = 160.0;
    style.spacing.scroll.bar_width = 8.0;

    let bold_family = FontFamily::Name(FONT_FAMILY_BOLD.into());
    let mut text_styles = BTreeMap::new();
    text_styles.insert(TextStyle::Heading, FontId::new(19.0, bold_family.clone()));
    text_styles.insert(TextStyle::Body, FontId::new(13.5, FontFamily::Proportional));
    text_styles.insert(TextStyle::Button, FontId::new(13.0, bold_family.clone()));
    text_styles.insert(
        TextStyle::Small,
        FontId::new(11.5, FontFamily::Proportional),
    );
    text_styles.insert(
        TextStyle::Monospace,
        FontId::new(12.5, FontFamily::Monospace),
    );
    text_styles.insert(
        TextStyle::Name("Bold".into()),
        FontId::new(13.5, bold_family),
    );
    style.text_styles = text_styles;

    ctx.set_style_of(egui::Theme::Dark, style.clone());
    ctx.set_style_of(egui::Theme::Light, style);
}

// ============================================================================
// Reusable UI Helpers
// ============================================================================

pub fn bold_text(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text.into())
        .font(FontId::new(size, FontFamily::Name(FONT_FAMILY_BOLD.into())))
        .color(color)
}

pub fn muted_text(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text.into()).size(size).color(TEXT_SECONDARY)
}

pub fn mono_text(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text.into())
        .font(FontId::new(size, FontFamily::Monospace))
        .color(color)
}

pub fn card_frame() -> Frame {
    Frame::NONE
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, STROKE_SUBTLE))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(16))
}

pub fn table_card_frame() -> Frame {
    Frame::NONE
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, STROKE_SUBTLE))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(0))
}

pub fn subpanel_frame() -> Frame {
    Frame::NONE
        .fill(BG_INPUT)
        .stroke(Stroke::new(1.0_f32, STROKE_SUBTLE))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(10))
}

/// Borderless soft inset surface for flat rows & summary blocks (avoids heavy boxes-inside-boxes).
pub fn inset_row_frame() -> Frame {
    Frame::NONE
        .fill(BG_CARD_HOVER)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 9))
}

pub fn card<R>(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    card_frame()
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            add_contents(ui)
        })
        .inner
}

pub fn pill_badge(ui: &mut egui::Ui, label: &str, fg: Color32, bg: Color32) -> egui::Response {
    let font_id = FontId::new(11.0, FontFamily::Name(FONT_FAMILY_BOLD.into()));
    let galley = ui.painter().layout_no_wrap(label.to_string(), font_id, fg);
    let pad_x = 7.0_f32;
    let pad_y = 3.0_f32;
    let width = (pad_x * 2.0 + galley.size().x).ceil();
    let height = (pad_y * 2.0 + galley.size().y).ceil().max(20.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(6), bg);
        let text_pos = egui::pos2(rect.left() + pad_x, rect.center().y - galley.size().y * 0.5);
        painter.galley(text_pos, galley, fg);
    }
    response
}

pub fn dot_pill_badge(
    ui: &mut egui::Ui,
    label: &str,
    dot_color: Color32,
    fg: Color32,
    bg: Color32,
) -> egui::Response {
    let font_id = FontId::new(11.0, FontFamily::Name(FONT_FAMILY_BOLD.into()));
    let galley = ui.painter().layout_no_wrap(label.to_string(), font_id, fg);
    let pad_x = 8.0_f32;
    let pad_y = 3.0_f32;
    let dot_r = 3.0_f32;
    let dot_gap = 5.0_f32;
    let width = (pad_x * 2.0 + dot_r * 2.0 + dot_gap + galley.size().x).ceil();
    let height = (pad_y * 2.0 + galley.size().y.max(dot_r * 2.0))
        .ceil()
        .max(20.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(6), bg);
        let dot_center = egui::pos2(rect.left() + pad_x + dot_r, rect.center().y);
        painter.circle_filled(dot_center, dot_r, dot_color);
        let text_pos = egui::pos2(
            dot_center.x + dot_r + dot_gap,
            rect.center().y - galley.size().y * 0.5,
        );
        painter.galley(text_pos, galley, fg);
    }
    response
}

pub fn stat_chip(
    ui: &mut egui::Ui,
    label: &str,
    value: &str,
    dot_color: Color32,
) -> egui::Response {
    let label_galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::new(11.5, FontFamily::Proportional),
        TEXT_SECONDARY,
    );
    let value_galley = ui.painter().layout_no_wrap(
        value.to_string(),
        FontId::new(12.0, FontFamily::Name(FONT_FAMILY_BOLD.into())),
        TEXT_PRIMARY,
    );
    let pad_x = 9.0_f32;
    let pad_y = 4.0_f32;
    let dot_r = 3.0_f32;
    let gap = 5.0_f32;
    let width =
        (pad_x * 2.0 + dot_r * 2.0 + gap + label_galley.size().x + gap + value_galley.size().x)
            .ceil();
    let content_h = label_galley
        .size()
        .y
        .max(value_galley.size().y)
        .max(dot_r * 2.0);
    let height = (pad_y * 2.0 + content_h).ceil().max(22.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect(
            rect,
            CornerRadius::same(8),
            Color32::from_rgba_unmultiplied(28, 38, 59, 130),
            Stroke::new(1.0_f32, STROKE_SUBTLE),
            egui::StrokeKind::Inside,
        );
        let dot_center = egui::pos2(rect.left() + pad_x + dot_r, rect.center().y);
        painter.circle_filled(dot_center, dot_r, dot_color);
        let label_x = dot_center.x + dot_r + gap;
        let label_pos = egui::pos2(label_x, rect.center().y - label_galley.size().y * 0.5);
        let value_x = label_x + label_galley.size().x + gap;
        let value_pos = egui::pos2(value_x, rect.center().y - value_galley.size().y * 0.5);
        painter.galley(label_pos, label_galley, TEXT_SECONDARY);
        painter.galley(value_pos, value_galley, TEXT_PRIMARY);
    }
    response
}

pub fn alert_banner(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32, border: Color32) {
    Frame::NONE
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, border.linear_multiply(0.55)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new(text).size(12.5).color(fg));
        });
}

pub fn styled_button(
    ui: &mut egui::Ui,
    label: &str,
    bg: Color32,
    fg: Color32,
    stroke_color: Color32,
) -> egui::Response {
    let btn = egui::Button::new(bold_text(label, 12.5, fg))
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, stroke_color))
        .corner_radius(CornerRadius::same(7));
    ui.add(btn)
}

pub fn primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    styled_button(ui, label, ACCENT_INDIGO, Color32::WHITE, ACCENT_INDIGO)
}

pub fn secondary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    styled_button(ui, label, BG_ELEVATED, TEXT_PRIMARY, STROKE_SUBTLE)
}

pub fn emerald_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    styled_button(
        ui,
        label,
        Color32::from_rgb(13, 148, 104),
        Color32::WHITE,
        Color32::from_rgb(16, 165, 118),
    )
}

pub fn amber_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    styled_button(
        ui,
        label,
        Color32::from_rgb(180, 110, 10),
        Color32::WHITE,
        Color32::from_rgb(200, 125, 15),
    )
}

pub fn danger_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    styled_button(
        ui,
        label,
        Color32::from_rgb(190, 38, 68),
        Color32::WHITE,
        Color32::from_rgb(210, 50, 80),
    )
}

pub fn ghost_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let btn = egui::Button::new(bold_text(label, 12.0, TEXT_SECONDARY))
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(6));
    ui.add(btn)
}

pub fn compact_button(ui: &mut egui::Ui, label: &str, bg: Color32, fg: Color32) -> egui::Response {
    let prev_pad = ui.spacing().button_padding;
    ui.spacing_mut().button_padding = Vec2::new(7.0, 3.0);
    let btn = egui::Button::new(bold_text(label, 11.0, fg))
        .fill(bg)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(6))
        .min_size(Vec2::new(0.0, 23.0));
    let resp = ui.add(btn);
    ui.spacing_mut().button_padding = prev_pad;
    resp
}

/// Low-noise ghost action button for table rows: quiet transparent resting state, crisp highlight on hover.
pub fn row_ghost_button(ui: &mut egui::Ui, label: &str, fg: Color32) -> egui::Response {
    let prev_pad = ui.spacing().button_padding;
    ui.spacing_mut().button_padding = Vec2::new(6.0, 3.0);
    let btn = egui::Button::new(RichText::new(label).size(11.5).color(fg))
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(6))
        .min_size(Vec2::new(0.0, 24.0));
    let resp = ui.add(btn);
    ui.spacing_mut().button_padding = prev_pad;
    resp
}

pub fn segmented_button(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let prev_pad = ui.spacing().button_padding;
    ui.spacing_mut().button_padding = Vec2::new(10.0, 4.0);
    let (bg, fg, stroke) = if active {
        (ACCENT_INDIGO, Color32::WHITE, Stroke::NONE)
    } else {
        (Color32::TRANSPARENT, TEXT_SECONDARY, Stroke::NONE)
    };
    let btn = egui::Button::new(bold_text(label, 12.0, fg))
        .fill(bg)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(6))
        .min_size(Vec2::new(0.0, 26.0));
    let resp = ui.add(btn);
    ui.spacing_mut().button_padding = prev_pad;
    resp
}

pub fn segmented_track<R>(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    Frame::NONE
        .fill(BG_INPUT)
        .stroke(Stroke::new(1.0_f32, STROKE_SUBTLE))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                add_contents(ui)
            })
            .inner
        })
        .inner
}

pub fn section_label(ui: &mut egui::Ui, label: &str) {
    ui.label(bold_text(label, 11.5, ACCENT_INDIGO));
}

/// Strictly clipped responsive 2-column layout helper replacing `egui::Ui::columns(...)`.
///
/// - Below `min_two_col_w`, stacks `add_left` then `add_right` in a single full-width column.
/// - At or above `min_two_col_w`, allocates two strictly non-overlapping clipped child regions
///   (`left_w + gap + right_w <= avail_w`) and advances the parent cursor by `max(left_h, right_h)`
///   so cards can NEVER overlap each other or bleed off the right window edge.
pub fn responsive_two_col(
    ui: &mut egui::Ui,
    gap: f32,
    min_two_col_w: f32,
    left_ratio: f32,
    add_left: impl FnOnce(&mut egui::Ui),
    add_right: impl FnOnce(&mut egui::Ui),
) {
    responsive_two_col_mut(
        ui,
        gap,
        min_two_col_w,
        left_ratio,
        &mut (),
        |_, ui| add_left(ui),
        |_, ui| add_right(ui),
    );
}

/// Variant of [`responsive_two_col`] that threads shared mutable state `&mut T` sequentially
/// into the left and right column closures without triggering Rust double-mutable-borrow errors.
pub fn responsive_two_col_mut<T: ?Sized>(
    ui: &mut egui::Ui,
    gap: f32,
    min_two_col_w: f32,
    left_ratio: f32,
    state: &mut T,
    add_left: impl FnOnce(&mut T, &mut egui::Ui),
    add_right: impl FnOnce(&mut T, &mut egui::Ui),
) {
    let avail_w = ui.available_width().floor().max(1.0);
    if avail_w < min_two_col_w {
        ui.vertical(|ui| {
            ui.set_max_width(avail_w);
            add_left(state, ui);
            ui.add_space(gap);
            add_right(state, ui);
        });
        return;
    }

    let left_w = ((avail_w - gap) * left_ratio.clamp(0.2, 0.8))
        .floor()
        .max(1.0);
    let right_w = (avail_w - gap - left_w).floor().max(1.0);
    let top_left = ui.cursor().min;

    let left_bounds = egui::Rect::from_min_size(top_left, Vec2::new(left_w, 10_000.0));
    let right_bounds = egui::Rect::from_min_size(
        egui::pos2(top_left.x + left_w + gap, top_left.y),
        Vec2::new(right_w, 10_000.0),
    );

    let left_h = {
        let mut left_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(left_bounds)
                .layout(egui::Layout::top_down(egui::Align::LEFT)),
        );
        left_ui.set_max_width(left_w);
        left_ui.set_clip_rect(left_bounds.intersect(ui.clip_rect()));
        add_left(state, &mut left_ui);
        left_ui.min_rect().height()
    };

    let right_h = {
        let mut right_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(right_bounds)
                .layout(egui::Layout::top_down(egui::Align::LEFT)),
        );
        right_ui.set_max_width(right_w);
        right_ui.set_clip_rect(right_bounds.intersect(ui.clip_rect()));
        add_right(state, &mut right_ui);
        right_ui.min_rect().height()
    };

    let max_h = left_h.max(right_h).max(1.0);
    ui.allocate_exact_size(Vec2::new(avail_w, max_h), egui::Sense::empty());
}

/// Slice a full-width row rect into non-overlapping column rects from a list of widths.
pub fn slice_row_columns<const N: usize>(
    row_rect: egui::Rect,
    widths: [f32; N],
) -> [egui::Rect; N] {
    let mut out = [egui::Rect::NOTHING; N];
    let mut x = row_rect.left();
    for (i, w) in widths.into_iter().enumerate() {
        out[i] = egui::Rect::from_min_size(
            egui::pos2(x, row_rect.top()),
            Vec2::new(w, row_rect.height()),
        );
        x += w;
    }
    out
}

/// Render a 1-line vertically-centered left-aligned table cell inside an exact column rect
/// without mutating the parent row cursor.
pub fn table_cell_mid_left(
    ui: &mut egui::Ui,
    col_rect: egui::Rect,
    pad_left: f32,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    let band_h = col_rect.height().min(28.0);
    let cy = col_rect.center().y;
    let inner = egui::Rect::from_min_max(
        egui::pos2(col_rect.left() + pad_left, cy - band_h * 0.5),
        egui::pos2(
            (col_rect.right() - 6.0).max(col_rect.left() + pad_left + 4.0),
            cy + band_h * 0.5,
        ),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.set_clip_rect(col_rect.intersect(ui.clip_rect()));
    add_contents(&mut child);
}

/// Render a 1-line vertically-centered right-aligned table cell inside an exact column rect
/// without mutating the parent row cursor.
pub fn table_cell_mid_right(
    ui: &mut egui::Ui,
    col_rect: egui::Rect,
    pad_right: f32,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    let band_h = col_rect.height().min(28.0);
    let cy = col_rect.center().y;
    let inner = egui::Rect::from_min_max(
        egui::pos2(col_rect.left() + 4.0, cy - band_h * 0.5),
        egui::pos2(
            (col_rect.right() - pad_right).max(col_rect.left() + 8.0),
            cy + band_h * 0.5,
        ),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    child.set_clip_rect(col_rect.intersect(ui.clip_rect()));
    add_contents(&mut child);
}

/// Render a 2-line stacked top-down table cell inside an exact column rect without vertical clipping
/// and without mutating the parent row cursor.
pub fn table_cell_stacked(
    ui: &mut egui::Ui,
    col_rect: egui::Rect,
    pad_left: f32,
    pad_top: f32,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    let inner = egui::Rect::from_min_max(
        egui::pos2(col_rect.left() + pad_left, col_rect.top() + pad_top),
        egui::pos2(
            (col_rect.right() - 6.0).max(col_rect.left() + pad_left + 4.0),
            (col_rect.bottom() - 4.0).max(col_rect.top() + pad_top + 4.0),
        ),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::top_down(egui::Align::LEFT)),
    );
    child.set_clip_rect(col_rect.intersect(ui.clip_rect()));
    add_contents(&mut child);
}

pub fn section_divider(ui: &mut egui::Ui) {
    let rect = ui.available_rect_before_wrap();
    let y = rect.top() + 4.0;
    ui.painter().line_segment(
        [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
        Stroke::new(1.0_f32, STROKE_SUBTLE),
    );
    ui.add_space(10.0);
}

// ============================================================================
// Formatting Helpers
// ============================================================================

pub fn format_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".to_string();
    }
    const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB"];
    let mut val = bytes as f64;
    let mut idx = 0usize;
    while val >= 1024.0 && idx + 1 < UNITS.len() {
        val /= 1024.0;
        idx += 1;
    }
    if idx == 0 || val >= 100.0 {
        format!("{val:.0} {}", UNITS[idx])
    } else {
        format!("{val:.1} {}", UNITS[idx])
    }
}

pub fn format_short_datetime(iso: &str) -> String {
    if iso.trim().is_empty() {
        return "—".to_string();
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(iso) {
        let local = dt.with_timezone(&chrono::Local);
        return local.format("%d/%m/%Y %H:%M").to_string();
    }
    iso.chars().take(19).collect()
}

// ============================================================================
// Floating Toast Notifications
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Debug, Clone)]
pub struct ToastItem {
    pub id: u64,
    pub kind: ToastKind,
    pub message: String,
    pub created_at: Instant,
    pub duration: Duration,
}

impl ToastItem {
    pub fn new(id: u64, kind: ToastKind, message: impl Into<String>) -> Self {
        let duration = match kind {
            ToastKind::Error => Duration::from_secs(6),
            ToastKind::Warning => Duration::from_secs(5),
            ToastKind::Success | ToastKind::Info => Duration::from_secs(4),
        };
        Self {
            id,
            kind,
            message: message.into(),
            created_at: Instant::now(),
            duration,
        }
    }

    pub fn is_expired(&self) -> bool {
        self.created_at.elapsed() >= self.duration
    }
}

/// Render active floating toasts in the bottom-right corner and prune expired ones.
pub fn render_toasts(ctx: &egui::Context, toasts: &mut Vec<ToastItem>) {
    toasts.retain(|t| !t.is_expired());
    if toasts.is_empty() {
        return;
    }

    let mut dismiss_id: Option<u64> = None;

    egui::Area::new(egui::Id::new("camoufox_toasts_overlay"))
        .order(Order::Foreground)
        .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-18.0, -18.0))
        .show(ctx, |ui| {
            ui.set_max_width(400.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                for toast in toasts.iter() {
                    let (accent, bg) = match toast.kind {
                        ToastKind::Success => (ACCENT_EMERALD, Color32::from_rgb(13, 38, 35)),
                        ToastKind::Error => (ACCENT_ROSE, Color32::from_rgb(48, 18, 28)),
                        ToastKind::Warning => (ACCENT_AMBER, Color32::from_rgb(48, 34, 15)),
                        ToastKind::Info => (ACCENT_CYAN, Color32::from_rgb(16, 33, 52)),
                    };

                    let resp = Frame::NONE
                        .fill(bg)
                        .stroke(Stroke::new(1.0_f32, accent))
                        .corner_radius(CornerRadius::same(9))
                        .inner_margin(Margin::symmetric(12, 9))
                        .shadow(Shadow {
                            offset: [0, 4],
                            blur: 14,
                            spread: 0,
                            color: Color32::from_black_alpha(110),
                        })
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let (dot_rect, _) =
                                    ui.allocate_exact_size(Vec2::splat(8.0), egui::Sense::hover());
                                ui.painter().circle_filled(dot_rect.center(), 3.8, accent);
                                ui.vertical(|ui| {
                                    ui.set_max_width(330.0);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&toast.message)
                                                .size(12.5)
                                                .color(TEXT_PRIMARY),
                                        )
                                        .wrap(),
                                    );
                                });
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("X").size(11.0).color(TEXT_SECONDARY),
                                        )
                                        .frame(false),
                                    )
                                    .on_hover_text("Đóng thông báo")
                                    .clicked()
                                {
                                    dismiss_id = Some(toast.id);
                                }
                            });
                        });

                    // Subtle accent bar on left edge
                    let left_bar = egui::Rect::from_min_max(
                        resp.response.rect.left_top(),
                        egui::pos2(resp.response.rect.left() + 3.0, resp.response.rect.bottom()),
                    );
                    ui.painter().rect_filled(
                        left_bar,
                        CornerRadius {
                            nw: 9,
                            sw: 9,
                            ne: 0,
                            se: 0,
                        },
                        accent,
                    );
                    let _ = StrokeKind::Inside;
                }
            });
        });

    if let Some(id) = dismiss_id {
        toasts.retain(|t| t.id != id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_window_icon_decodes_256x256_rgba() {
        let icon = load_window_icon().expect("decode embedded icon-256.png");
        assert_eq!(icon.width, 256);
        assert_eq!(icon.height, 256);
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
    }

    #[test]
    fn load_sidebar_logo_rgba_decodes_64x64_rgba() {
        let (rgba, width, height) = load_sidebar_logo_rgba().expect("decode embedded icon-64.png");
        assert_eq!(width, 64);
        assert_eq!(height, 64);
        assert_eq!(rgba.len(), 64 * 64 * 4);
    }

    #[test]
    fn build_font_definitions_embeds_noto_sans_regular_and_bold() {
        let defs = build_font_definitions();
        assert!(defs.font_data.contains_key(FONT_KEY_REGULAR));
        assert!(defs.font_data.contains_key(FONT_KEY_BOLD));

        let prop = defs
            .families
            .get(&FontFamily::Proportional)
            .expect("Proportional family");
        assert_eq!(prop.first().map(String::as_str), Some(FONT_KEY_REGULAR));

        let bold = defs
            .families
            .get(&FontFamily::Name(FONT_FAMILY_BOLD.into()))
            .expect("Bold family");
        assert_eq!(bold.first().map(String::as_str), Some(FONT_KEY_BOLD));
        assert!(bold.iter().any(|k| k == FONT_KEY_REGULAR));
    }

    #[test]
    fn format_bytes_outputs_human_readable_units() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
    }

    #[test]
    fn apply_dark_slate_theme_pins_dark_visuals_for_both_os_themes() {
        let ctx = egui::Context::default();
        apply_dark_slate_theme(&ctx);
        assert_eq!(
            ctx.options(|o| o.theme_preference),
            egui::ThemePreference::Dark
        );
        assert_eq!(
            ctx.style_of(egui::Theme::Dark).visuals.extreme_bg_color,
            BG_INPUT
        );
        assert_eq!(
            ctx.style_of(egui::Theme::Light).visuals.extreme_bg_color,
            BG_INPUT
        );
        assert!(ctx.style_of(egui::Theme::Light).visuals.dark_mode);
    }

    #[test]
    fn table_row_and_dot_pill_badge_geometry_stays_compact_and_aligned() {
        let ctx = egui::Context::default();
        apply_dark_slate_theme(&ctx);

        let mut pill_rect = egui::Rect::NOTHING;
        let mut stacked_bottom = 0.0_f32;
        let mut row0_rect = egui::Rect::NOTHING;
        let mut row1_rect = egui::Rect::NOTHING;
        let mut col_rects = [egui::Rect::NOTHING; 3];

        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                Vec2::new(1000.0, 400.0),
            )),
            ..Default::default()
        };

        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;

                let (r0, _) = ui.allocate_exact_size(Vec2::new(900.0, 60.0), egui::Sense::empty());
                row0_rect = r0;
                col_rects = slice_row_columns(r0, [400.0, 200.0, 300.0]);

                table_cell_stacked(ui, col_rects[0], 8.0, 7.0, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.label(bold_text("Profile 01", 13.0, TEXT_PRIMARY));
                    let r2 = ui.label(muted_text("Ecommerce", 11.0));
                    stacked_bottom = r2.rect.bottom();
                });

                table_cell_mid_left(ui, col_rects[1], 8.0, |ui| {
                    pill_rect =
                        dot_pill_badge(ui, "Stopped", TEXT_MUTED, TEXT_SECONDARY, BG_SLATE_SOFT)
                            .rect;
                });

                table_cell_mid_right(ui, col_rects[2], 16.0, |ui| {
                    let _ = row_ghost_button(ui, "Xóa", ACCENT_ROSE);
                });

                let (r1, _) = ui.allocate_exact_size(Vec2::new(900.0, 60.0), egui::Sense::empty());
                row1_rect = r1;
            });
        });

        assert_eq!(col_rects[0].width(), 400.0);
        assert_eq!(col_rects[1].left(), col_rects[0].right());
        assert_eq!(col_rects[2].left(), col_rects[1].right());
        assert_eq!(col_rects[2].right() - col_rects[0].left(), 900.0);
        assert!(
            (row1_rect.top() - row0_rect.bottom()).abs() < 0.01,
            "consecutive rows must not overlap: row0.bottom={} vs row1.top={}",
            row0_rect.bottom(),
            row1_rect.top()
        );
        assert!(
            pill_rect.height() <= 24.0,
            "dot_pill_badge must stay compact (~20px), got {}px",
            pill_rect.height()
        );
        assert!(
            stacked_bottom <= row0_rect.bottom() - 4.0,
            "2nd line ({stacked_bottom}) must fit cleanly inside row bottom ({})",
            row0_rect.bottom()
        );
    }

    #[test]
    fn dot_pill_badge_inside_right_to_left_stays_within_parent_bounds() {
        let ctx = egui::Context::default();
        apply_dark_slate_theme(&ctx);

        let mut parent_max_right = 0.0_f32;
        let mut badge_rect = egui::Rect::NOTHING;
        let mut chip_rect = egui::Rect::NOTHING;

        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                Vec2::new(600.0, 200.0),
            )),
            ..Default::default()
        };

        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                card(ui, |ui| {
                    parent_max_right = ui.max_rect().right();
                    ui.horizontal(|ui| {
                        ui.label(bold_text("Firefox — Camoucat", 15.0, TEXT_PRIMARY));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            badge_rect = dot_pill_badge(
                                ui,
                                "Đã mới nhất",
                                ACCENT_EMERALD,
                                ACCENT_EMERALD,
                                BG_EMERALD_SOFT,
                            )
                            .rect;
                            chip_rect = stat_chip(ui, "Đang chạy", "3", ACCENT_EMERALD).rect;
                        });
                    });
                });
            });
        });

        assert!(
            badge_rect.right() <= parent_max_right + 0.5,
            "dot_pill_badge overflowed right edge in RTL: badge.right={} > parent.right={}",
            badge_rect.right(),
            parent_max_right
        );
        assert!(
            badge_rect.height() <= 24.0,
            "dot_pill_badge stretched vertically: {}px",
            badge_rect.height()
        );
        assert!(
            chip_rect.right() <= badge_rect.left() + 0.5,
            "stat_chip in RTL should sit cleanly left of badge: chip.right={} vs badge.left={}",
            chip_rect.right(),
            badge_rect.left()
        );
    }

    #[test]
    fn responsive_two_col_prevents_overlap_and_respects_bounds() {
        let ctx = egui::Context::default();
        apply_dark_slate_theme(&ctx);

        // Wide layout (>= 960px): strictly non-overlapping side-by-side columns
        let mut parent_right = 0.0_f32;
        let mut left_rect = egui::Rect::NOTHING;
        let mut right_rect = egui::Rect::NOTHING;
        let mut after_top = 0.0_f32;

        let raw_wide = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                Vec2::new(1120.0, 600.0),
            )),
            ..Default::default()
        };

        let _ = ctx.run(raw_wide, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                parent_right = ui.max_rect().right();
                responsive_two_col(
                    ui,
                    16.0,
                    960.0,
                    0.5,
                    |ui| {
                        left_rect = card_frame()
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.label("Left card content");
                                ui.add_space(60.0);
                            })
                            .response
                            .rect;
                    },
                    |ui| {
                        right_rect = card_frame()
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.label("Right card content");
                                ui.add_space(90.0);
                            })
                            .response
                            .rect;
                    },
                );
                after_top = ui.cursor().top();
            });
        });

        assert!(
            left_rect.right() + 16.0 <= right_rect.left() + 0.5,
            "left card ({}) overlapped right card ({}) with 16px gap",
            left_rect.right(),
            right_rect.left()
        );
        assert!(
            right_rect.right() <= parent_right + 0.5,
            "right card ({}) overflowed parent right edge ({parent_right})",
            right_rect.right()
        );
        assert!(
            after_top >= left_rect.bottom().max(right_rect.bottom()) - 0.5,
            "next widget ({after_top}) overlapped taller column ({})",
            left_rect.bottom().max(right_rect.bottom())
        );

        // Narrow layout (< 960px): stacks cleanly in 1 column without overlap
        let mut narrow_left = egui::Rect::NOTHING;
        let mut narrow_right = egui::Rect::NOTHING;
        let raw_narrow = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                Vec2::new(700.0, 600.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(raw_narrow, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                responsive_two_col(
                    ui,
                    16.0,
                    960.0,
                    0.5,
                    |ui| {
                        narrow_left = card_frame()
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.label("Top stacked card");
                            })
                            .response
                            .rect;
                    },
                    |ui| {
                        narrow_right = card_frame()
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.label("Bottom stacked card");
                            })
                            .response
                            .rect;
                    },
                );
            });
        });

        assert!(
            narrow_right.top() >= narrow_left.bottom() + 15.0,
            "narrow stacked cards overlapped: left.bottom={} vs right.top={}",
            narrow_left.bottom(),
            narrow_right.top()
        );
    }

    fn parse_ttf_cmap_codepoints(ttf: &[u8]) -> std::collections::HashSet<u32> {
        let mut cps = std::collections::HashSet::new();
        let num_tables = u16::from_be_bytes([ttf[4], ttf[5]]) as usize;
        let mut cmap_off = None;
        for i in 0..num_tables {
            let off = 12 + i * 16;
            if &ttf[off..off + 4] == b"cmap" {
                cmap_off = Some(u32::from_be_bytes([
                    ttf[off + 8],
                    ttf[off + 9],
                    ttf[off + 10],
                    ttf[off + 11],
                ]) as usize);
                break;
            }
        }
        let cmap = cmap_off.expect("TTF must contain cmap table");
        let num_sub = u16::from_be_bytes([ttf[cmap + 2], ttf[cmap + 3]]) as usize;
        for i in 0..num_sub {
            let so = cmap + 4 + i * 8;
            let sub_rel =
                u32::from_be_bytes([ttf[so + 4], ttf[so + 5], ttf[so + 6], ttf[so + 7]]) as usize;
            let sub = cmap + sub_rel;
            let fmt = u16::from_be_bytes([ttf[sub], ttf[sub + 1]]);
            if fmt == 4 {
                let seg_count = u16::from_be_bytes([ttf[sub + 6], ttf[sub + 7]]) as usize / 2;
                let end_base = sub + 14;
                let start_base = end_base + 2 * seg_count + 2;
                for s_idx in 0..seg_count {
                    let e = u16::from_be_bytes([
                        ttf[end_base + 2 * s_idx],
                        ttf[end_base + 2 * s_idx + 1],
                    ]);
                    let s = u16::from_be_bytes([
                        ttf[start_base + 2 * s_idx],
                        ttf[start_base + 2 * s_idx + 1],
                    ]);
                    if s != 0xFFFF {
                        for cp in s..=e {
                            cps.insert(u32::from(cp));
                        }
                    }
                }
            } else if fmt == 12 {
                let n_groups = u32::from_be_bytes([
                    ttf[sub + 12],
                    ttf[sub + 13],
                    ttf[sub + 14],
                    ttf[sub + 15],
                ]) as usize;
                for g in 0..n_groups {
                    let go = sub + 16 + g * 12;
                    let s = u32::from_be_bytes([ttf[go], ttf[go + 1], ttf[go + 2], ttf[go + 3]]);
                    let e =
                        u32::from_be_bytes([ttf[go + 4], ttf[go + 5], ttf[go + 6], ttf[go + 7]]);
                    for cp in s..=e {
                        cps.insert(cp);
                    }
                }
            }
        }
        cps
    }

    #[test]
    fn all_gui_source_non_ascii_glyphs_are_supported_by_noto_sans() {
        let regular_cps = parse_ttf_cmap_codepoints(NOTO_SANS_REGULAR_TTF);
        let bold_cps = parse_ttf_cmap_codepoints(NOTO_SANS_BOLD_TTF);
        let sources: &[(&str, &str)] = &[
            ("mod.rs", include_str!("mod.rs")),
            ("theme.rs", include_str!("theme.rs")),
            ("profiles.rs", include_str!("profiles.rs")),
            ("proxies.rs", include_str!("proxies.rs")),
            ("sync_tiler.rs", include_str!("sync_tiler.rs")),
            ("cores.rs", include_str!("cores.rs")),
            ("backup.rs", include_str!("backup.rs")),
            ("mcp_diag.rs", include_str!("mcp_diag.rs")),
        ];

        let mut missing = Vec::new();
        for &(file, content) in sources {
            for (idx, line) in content.lines().enumerate() {
                for ch in line.chars() {
                    let cp = ch as u32;
                    if cp > 127 && (!regular_cps.contains(&cp) || !bold_cps.contains(&cp)) {
                        missing.push(format!("{file}:{} U+{cp:04X} '{ch}'", idx + 1));
                    }
                }
            }
        }
        assert!(
            missing.is_empty(),
            "Unsupported glyphs in src/gui/*.rs (missing from NotoSans Regular/Bold): {}",
            missing.join(", ")
        );
    }
}
