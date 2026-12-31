use crate::fonts::bold_family;
use crate::icons::{draw_icon, Icon};
use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, FontFamily, FontId, Layout, Margin, Pos2, Rect,
    Response, RichText, Sense, Stroke, StrokeKind, TextStyle, Ui, Vec2,
};

#[derive(Clone, Copy)]
pub struct InkPalette {
    pub bg: Color32,
    pub card: Color32,
    pub surface_low: Color32,
    pub surface_container: Color32,
    pub surface_container_high: Color32,
    pub surface_variant: Color32,
    pub primary: Color32,
    pub on_primary: Color32,
    pub primary_container: Color32,
    pub on_primary_container: Color32,
    pub secondary: Color32,
    pub secondary_container: Color32,
    pub on_secondary_container: Color32,
    pub tertiary: Color32,
    pub tertiary_container: Color32,
    pub on_tertiary_container: Color32,
    pub success: Color32,
    pub success_container: Color32,
    pub on_success_container: Color32,
    pub error: Color32,
    pub error_container: Color32,
    pub on_error_container: Color32,
    pub text: Color32,
    pub text_muted: Color32,
    pub outline: Color32,
    pub outline_variant: Color32,
    pub tile_tint: Color32,
    pub header_tint: Color32,
    pub badge_module_bg: Color32,
}

impl InkPalette {
    pub fn light() -> Self {
        Self {
            bg: Color32::from_rgb(0xFA, 0xF9, 0xFE),
            card: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            surface_low: Color32::from_rgb(0xF4, 0xF3, 0xF8),
            surface_container: Color32::from_rgb(0xEE, 0xED, 0xF2),
            surface_container_high: Color32::from_rgb(0xE8, 0xE7, 0xEC),
            surface_variant: Color32::from_rgb(0xE0, 0xE2, 0xED),
            primary: Color32::from_rgb(0xA5, 0xD1, 0xFF),
            on_primary: Color32::from_rgb(0x0B, 0x25, 0x45),
            primary_container: Color32::from_rgb(0xD6, 0xEA, 0xFF),
            on_primary_container: Color32::from_rgb(0x0B, 0x25, 0x45),
            secondary: Color32::from_rgb(0x2D, 0x5B, 0x8F),
            secondary_container: Color32::from_rgb(0xD7, 0xE3, 0xFD),
            on_secondary_container: Color32::from_rgb(0x10, 0x1C, 0x2E),
            tertiary: Color32::from_rgb(0x7F, 0x56, 0x14),
            tertiary_container: Color32::from_rgb(0xFF, 0xEE, 0xDC),
            on_tertiary_container: Color32::from_rgb(0x45, 0x2B, 0x00),
            success: Color32::from_rgb(0x15, 0x80, 0x3D),
            success_container: Color32::from_rgb(0xDC, 0xFC, 0xE7),
            on_success_container: Color32::from_rgb(0x14, 0x53, 0x2D),
            error: Color32::from_rgb(0xBA, 0x1A, 0x1A),
            error_container: Color32::from_rgb(0xFF, 0xDA, 0xD6),
            on_error_container: Color32::from_rgb(0x93, 0x00, 0x0A),
            text: Color32::from_rgb(0x1A, 0x1C, 0x1F),
            text_muted: Color32::from_rgb(0x43, 0x47, 0x4F),
            outline: Color32::from_rgb(0x74, 0x77, 0x80),
            outline_variant: Color32::from_rgb(0xC3, 0xC6, 0xD0),
            tile_tint: Color32::from_rgb(0xF1, 0xF8, 0xFF),
            header_tint: Color32::from_rgb(0xF8, 0xF7, 0xFB),
            badge_module_bg: Color32::from_rgb(0xEB, 0xF5, 0xFF),
        }
    }

    pub fn dark() -> Self {
        Self {
            bg: Color32::from_rgb(0x12, 0x13, 0x17),
            card: Color32::from_rgb(0x1A, 0x1C, 0x1F),
            surface_low: Color32::from_rgb(0x12, 0x13, 0x17),
            surface_container: Color32::from_rgb(0x1E, 0x20, 0x23),
            surface_container_high: Color32::from_rgb(0x29, 0x2A, 0x2E),
            surface_variant: Color32::from_rgb(0x33, 0x35, 0x38),
            primary: Color32::from_rgb(0xA9, 0xC7, 0xFF),
            on_primary: Color32::from_rgb(0x06, 0x30, 0x61),
            primary_container: Color32::from_rgb(0x2B, 0x4C, 0x7E),
            on_primary_container: Color32::from_rgb(0xD7, 0xE3, 0xFD),
            secondary: Color32::from_rgb(0xBB, 0xC7, 0xE0),
            secondary_container: Color32::from_rgb(0x3C, 0x47, 0x5C),
            on_secondary_container: Color32::from_rgb(0xD7, 0xE3, 0xFD),
            tertiary: Color32::from_rgb(0xF3, 0xBD, 0x72),
            tertiary_container: Color32::from_rgb(0x52, 0x36, 0x0A),
            on_tertiary_container: Color32::from_rgb(0xFF, 0xEE, 0xDC),
            success: Color32::from_rgb(0x4A, 0xDE, 0x80),
            success_container: Color32::from_rgb(0x14, 0x3D, 0x23),
            on_success_container: Color32::from_rgb(0xDC, 0xFC, 0xE7),
            error: Color32::from_rgb(0xFF, 0xB4, 0xAB),
            error_container: Color32::from_rgb(0x5C, 0x13, 0x13),
            on_error_container: Color32::from_rgb(0xFF, 0xDA, 0xD6),
            text: Color32::from_rgb(0xE3, 0xE2, 0xE7),
            text_muted: Color32::from_rgb(0xB4, 0xB8, 0xC2),
            outline: Color32::from_rgb(0x8D, 0x90, 0x9A),
            outline_variant: Color32::from_rgb(0x3B, 0x3E, 0x46),
            tile_tint: Color32::from_rgb(0x1F, 0x26, 0x33),
            header_tint: Color32::from_rgb(0x21, 0x23, 0x28),
            badge_module_bg: Color32::from_rgb(0x23, 0x36, 0x52),
        }
    }

    pub fn from_mode(dark: bool) -> Self {
        if dark {
            Self::dark()
        } else {
            Self::light()
        }
    }

    pub fn is_dark(&self) -> bool {
        self.bg.r() < 128
    }
}

pub fn apply_inkmark_theme(ctx: &egui::Context, dark: bool) {
    let p = InkPalette::from_mode(dark);
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };

    visuals.panel_fill = p.surface_low;
    visuals.window_fill = p.card;
    visuals.faint_bg_color = p.surface_low;
    visuals.extreme_bg_color = p.card;
    visuals.code_bg_color = p.surface_variant;
    // IMPORTANT: Do NOT set override_text_color; let fg_stroke and RichText colors work naturally.
    visuals.override_text_color = None;

    if dark {
        visuals.hyperlink_color = p.primary;
        visuals.warn_fg_color = p.tertiary;
        visuals.error_fg_color = p.error;
    }

    visuals.window_corner_radius = CornerRadius::same(12);
    visuals.window_stroke = Stroke::new(1.0_f32, p.outline_variant);
    visuals.selection.bg_fill = p.primary_container;
    visuals.selection.stroke = Stroke::new(
        1.0_f32,
        if dark {
            p.on_primary_container
        } else {
            p.secondary
        },
    );

    let r8 = CornerRadius::same(8);
    let hover_bg = if dark {
        p.surface_container_high
    } else {
        p.surface_low
    };
    visuals.widgets.noninteractive.bg_fill = p.card;
    visuals.widgets.noninteractive.weak_bg_fill = p.surface_low;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.outline_variant);
    visuals.widgets.noninteractive.corner_radius = r8;

    visuals.widgets.inactive.bg_fill = p.card;
    visuals.widgets.inactive.weak_bg_fill = p.card;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.outline_variant);
    visuals.widgets.inactive.corner_radius = r8;

    visuals.widgets.hovered.bg_fill = hover_bg;
    visuals.widgets.hovered.weak_bg_fill = hover_bg;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.secondary);
    visuals.widgets.hovered.corner_radius = r8;

    visuals.widgets.active.bg_fill = p.primary_container;
    visuals.widgets.active.weak_bg_fill = p.primary_container;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, p.on_primary_container);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, p.secondary);
    visuals.widgets.active.corner_radius = r8;

    visuals.widgets.open.bg_fill = p.card;
    visuals.widgets.open.weak_bg_fill = p.card;
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.open.bg_stroke = Stroke::new(1.2_f32, p.secondary);
    visuals.widgets.open.corner_radius = r8;

    let mut style = (*ctx.style()).clone();
    style.visuals = visuals;
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(10.0, 6.0);
    style.spacing.interact_size = egui::vec2(32.0, 28.0);
    style.spacing.combo_height = 240.0;

    style.text_styles.insert(TextStyle::Small, FontId::new(12.0, FontFamily::Proportional));
    style.text_styles.insert(TextStyle::Body, FontId::new(14.0, FontFamily::Proportional));
    style.text_styles.insert(TextStyle::Button, FontId::new(12.5, FontFamily::Proportional));
    style.text_styles.insert(TextStyle::Monospace, FontId::new(12.5, FontFamily::Monospace));
    style.text_styles.insert(TextStyle::Heading, FontId::new(20.0, bold_family()));

    let theme = if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    };
    ctx.set_theme(if dark {
        egui::ThemePreference::Dark
    } else {
        egui::ThemePreference::Light
    });
    ctx.set_style_of(theme, style);
}

// ============================================================================
// Typed Typography Helpers
// ============================================================================

pub fn font_bold(size: f32) -> FontId {
    FontId::new(size, bold_family())
}

pub fn font_regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn font_mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

pub fn t_headline_lg(text: impl Into<String>, color: Color32) -> RichText {
    RichText::new(text.into()).font(font_bold(24.0)).color(color)
}

pub fn t_headline_md(text: impl Into<String>, color: Color32) -> RichText {
    RichText::new(text.into()).font(font_bold(20.0)).color(color)
}

pub fn t_title_md(text: impl Into<String>, color: Color32) -> RichText {
    RichText::new(text.into()).font(font_bold(15.0)).color(color)
}

pub fn t_label_lg(text: impl Into<String>, color: Color32) -> RichText {
    RichText::new(text.into()).font(font_bold(14.0)).color(color)
}

pub fn t_body_md(text: impl Into<String>, color: Color32) -> RichText {
    RichText::new(text.into()).font(font_regular(14.0)).color(color)
}

pub fn t_mono_md(text: impl Into<String>, color: Color32) -> RichText {
    RichText::new(text.into()).font(font_mono(13.0)).color(color)
}

pub fn t_label_md(text: impl Into<String>, color: Color32) -> RichText {
    RichText::new(text.into()).font(font_bold(12.0)).color(color)
}

pub fn t_body_sm(text: impl Into<String>, color: Color32) -> RichText {
    RichText::new(text.into()).font(font_regular(12.0)).color(color)
}

pub fn t_mono_sm(text: impl Into<String>, color: Color32) -> RichText {
    RichText::new(text.into()).font(font_mono(12.0)).color(color)
}

// ============================================================================
// Color Mixing Helper
// ============================================================================

fn mix_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    Color32::from_rgba_unmultiplied(
        (a.r() as f32 * inv + b.r() as f32 * t).round() as u8,
        (a.g() as f32 * inv + b.g() as f32 * t).round() as u8,
        (a.b() as f32 * inv + b.b() as f32 * t).round() as u8,
        (a.a() as f32 * inv + b.a() as f32 * t).round() as u8,
    )
}

// ============================================================================
// Custom Hover-Aware Ink Button & Icon Button
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BtnVariant {
    Primary,
    SecondaryTonal,
    Outline,
    OutlineAccent,
    OutlineSubtle,
    Ghost,
    NavActive,
}

#[allow(dead_code)]
pub fn ink_button(
    ui: &mut Ui,
    icon: Option<Icon>,
    label: &str,
    variant: BtnVariant,
    p: InkPalette,
) -> Response {
    ink_button_sized(ui, icon, label, variant, 34.0, 0.0, p)
}

pub fn ink_button_sized(
    ui: &mut Ui,
    icon: Option<Icon>,
    label: &str,
    variant: BtnVariant,
    height: f32,
    min_width: f32,
    p: InkPalette,
) -> Response {
    let enabled = ui.is_enabled();
    let is_bold = matches!(
        variant,
        BtnVariant::Primary
            | BtnVariant::SecondaryTonal
            | BtnVariant::NavActive
            | BtnVariant::OutlineAccent
    );
    let font_size = if height >= 38.0 {
        13.5
    } else if height <= 30.0 {
        12.5
    } else {
        13.0
    };
    let font_id = if is_bold {
        font_bold(font_size)
    } else {
        font_regular(font_size)
    };
    let icon_sz = if height >= 38.0 {
        16.0
    } else if height <= 30.0 {
        14.0
    } else {
        15.0
    };
    let pad_x = if height <= 30.0 { 10.0 } else { 14.0 };
    let gap = if icon.is_some() && !label.is_empty() { 6.0 } else { 0.0 };

    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font_id, Color32::WHITE);
    let content_w = if icon.is_some() { icon_sz } else { 0.0 } + gap + galley.size().x;
    let total_w = (content_w + pad_x * 2.0).max(min_width);

    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(total_w, height), sense);
    if enabled && resp.hovered() {
        resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    }

    let hovered = enabled && resp.hovered();
    let pressed = enabled && resp.is_pointer_button_down_on();

    let (mut bg, mut fg, mut border) = match variant {
        BtnVariant::Primary => (p.primary, p.on_primary, Stroke::NONE),
        BtnVariant::SecondaryTonal => (p.primary_container, p.on_primary_container, Stroke::NONE),
        BtnVariant::Outline => (p.card, p.text, Stroke::new(1.0_f32, p.outline_variant)),
        BtnVariant::OutlineAccent => (p.card, p.secondary, Stroke::new(1.0_f32, p.outline_variant)),
        BtnVariant::OutlineSubtle => (p.card, p.text, Stroke::new(1.0_f32, p.outline_variant)),
        BtnVariant::Ghost => (Color32::TRANSPARENT, p.text_muted, Stroke::NONE),
        BtnVariant::NavActive => (p.secondary_container, p.on_secondary_container, Stroke::NONE),
    };

    let is_dark = p.is_dark();
    if hovered {
        match variant {
            BtnVariant::Primary => {
                bg = if is_dark {
                    mix_color(p.primary, p.on_primary_container, 0.28)
                } else {
                    mix_color(p.primary, p.secondary, 0.14)
                };
            }
            BtnVariant::SecondaryTonal => {
                bg = mix_color(p.primary_container, p.primary, if is_dark { 0.12 } else { 0.35 });
            }
            BtnVariant::Outline => {
                bg = if is_dark {
                    p.surface_container_high
                } else {
                    p.surface_low
                };
                border = Stroke::new(1.0_f32, p.outline);
            }
            BtnVariant::OutlineAccent => {
                bg = p.tile_tint;
                border = Stroke::new(1.0_f32, p.secondary);
            }
            BtnVariant::OutlineSubtle => {
                bg = if is_dark {
                    p.surface_container_high
                } else {
                    p.surface_low
                };
                border = Stroke::new(1.0_f32, p.outline);
            }
            BtnVariant::Ghost => {
                bg = if is_dark {
                    p.surface_container_high
                } else {
                    p.surface_low
                };
                fg = p.text;
            }
            BtnVariant::NavActive => {
                bg = mix_color(
                    p.secondary_container,
                    p.primary,
                    if is_dark { 0.12 } else { 0.25 },
                );
            }
        }
    }
    if pressed {
        if is_dark {
            bg = match variant {
                BtnVariant::Primary => mix_color(bg, p.primary_container, 0.18),
                BtnVariant::Ghost if bg == Color32::TRANSPARENT => p.surface_container,
                _ => mix_color(bg, p.bg, 0.16),
            };
        } else {
            bg = mix_color(bg, p.secondary, 0.18);
        }
    }
    if !enabled {
        // egui's `add_enabled_ui(false, ...)` already fades the disabled region,
        // so keep colors opaque & muted to avoid double-dimming text into invisibility.
        if is_dark && variant == BtnVariant::Primary {
            bg = mix_color(p.primary_container, p.surface_container, 0.5);
            fg = p.text_muted;
        } else {
            if bg != Color32::TRANSPARENT {
                bg = mix_color(bg, p.surface_container, 0.45);
            }
            fg = mix_color(fg, p.text_muted, 0.5);
        }
    }

    let painter = ui.painter();
    painter.rect(rect, CornerRadius::same(8), bg, border, StrokeKind::Inside);

    let start_x = rect.center().x - content_w * 0.5;
    let cy = rect.center().y;
    let mut cursor_x = start_x;
    if let Some(ic) = icon {
        draw_icon(painter, Pos2::new(cursor_x + icon_sz * 0.5, cy), icon_sz, ic, fg);
        cursor_x += icon_sz + gap;
    }
    if !label.is_empty() {
        let text_galley = ui
            .painter()
            .layout_no_wrap(label.to_owned(), galley.job.sections[0].format.font_id.clone(), fg);
        let text_pos = Pos2::new(cursor_x, cy - text_galley.size().y * 0.5);
        painter.galley(text_pos, text_galley, fg);
    }

    resp
}

pub fn ink_icon_button(
    ui: &mut Ui,
    icon: Icon,
    variant: BtnVariant,
    size: Vec2,
    icon_size: f32,
    p: InkPalette,
) -> Response {
    let enabled = ui.is_enabled();
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, mut resp) = ui.allocate_exact_size(size, sense);
    if enabled && resp.hovered() {
        resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    }
    let hovered = enabled && resp.hovered();

    let (mut bg, mut fg, mut border) = match variant {
        BtnVariant::Primary => (p.primary, p.on_primary, Stroke::NONE),
        BtnVariant::SecondaryTonal => (p.primary_container, p.on_primary_container, Stroke::NONE),
        BtnVariant::Outline | BtnVariant::OutlineSubtle => {
            (p.card, p.text_muted, Stroke::new(1.0_f32, p.outline_variant))
        }
        BtnVariant::OutlineAccent => (p.card, p.secondary, Stroke::new(1.0_f32, p.outline_variant)),
        BtnVariant::Ghost => (Color32::TRANSPARENT, p.text_muted, Stroke::NONE),
        BtnVariant::NavActive => (p.secondary_container, p.on_secondary_container, Stroke::NONE),
    };

    let is_dark = p.is_dark();
    if hovered {
        match variant {
            BtnVariant::Ghost => {
                bg = if is_dark {
                    p.surface_container_high
                } else {
                    p.surface_container
                };
                fg = p.text;
            }
            BtnVariant::Outline | BtnVariant::OutlineSubtle => {
                bg = if is_dark {
                    p.surface_container_high
                } else {
                    p.surface_low
                };
                fg = p.text;
                border = Stroke::new(1.0_f32, p.outline);
            }
            BtnVariant::OutlineAccent => {
                bg = p.tile_tint;
                border = Stroke::new(1.0_f32, p.secondary);
            }
            BtnVariant::Primary if is_dark => {
                bg = mix_color(p.primary, p.on_primary_container, 0.28);
            }
            BtnVariant::SecondaryTonal if is_dark => {
                bg = mix_color(p.primary_container, p.primary, 0.12);
            }
            BtnVariant::NavActive if is_dark => {
                bg = mix_color(p.secondary_container, p.primary, 0.12);
            }
            _ => bg = mix_color(bg, p.secondary, 0.14),
        }
    }
    if !enabled {
        if is_dark && variant == BtnVariant::Primary {
            bg = mix_color(p.primary_container, p.surface_container, 0.5);
            fg = p.text_muted;
        } else {
            if bg != Color32::TRANSPARENT {
                bg = mix_color(bg, p.surface_container, 0.45);
            }
            fg = mix_color(fg, p.text_muted, 0.5);
        }
    }

    ui.painter()
        .rect(rect, CornerRadius::same(8), bg, border, StrokeKind::Inside);
    draw_icon(ui.painter(), rect.center(), icon_size, icon, fg);
    resp
}

// ============================================================================
// Layout & Card Chrome Helpers
// ============================================================================

/// Centers content horizontally within `max_w`, preserving `Layout::top_down(Align::Min)`
/// inside so cards and controls stay cleanly left-aligned (never wraps cards in `vertical_centered`).
pub fn centered_container<R>(ui: &mut Ui, max_w: f32, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    let avail = ui.available_width();
    let inner_w = avail.min(max_w).max(200.0);
    let left_pad = ((avail - inner_w) * 0.5).max(0.0);

    let mut out = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        if left_pad > 0.5 {
            ui.add_space(left_pad);
        }
        ui.allocate_ui_with_layout(
            Vec2::new(inner_w, 0.0),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_width(inner_w);
                out = Some(add_contents(ui));
            },
        );
    });
    out.expect("centered_container always executes body")
}

pub fn hairline_v(ui: &mut Ui, height: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(1.0, height), Sense::hover());
    ui.painter().line_segment(
        [
            Pos2::new(rect.center().x, rect.top()),
            Pos2::new(rect.center().x, rect.bottom()),
        ],
        Stroke::new(1.0_f32, color),
    );
}

pub fn hairline_h(ui: &mut Ui, color: Color32) {
    let w = ui.available_width().max(1.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 1.0), Sense::hover());
    ui.painter().line_segment(
        [
            Pos2::new(rect.left(), rect.center().y),
            Pos2::new(rect.right(), rect.center().y),
        ],
        Stroke::new(1.0_f32, color),
    );
}

pub fn card_frame(p: InkPalette) -> egui::Frame {
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0_f32, p.outline_variant))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(16))
}

pub fn soft_card_frame(_p: InkPalette, fill: Color32, border: Color32) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
}

/// Paints an exact-rect rounded-12 banded card with flush header band, optional flush footer band,
/// hairline dividers, and crisp outer 1px border.
pub fn paint_banded_card_chrome(
    painter: &egui::Painter,
    rect: Rect,
    header_h: f32,
    footer_h: f32,
    header_fill: Color32,
    footer_fill: Option<Color32>,
    p: InkPalette,
) {
    let cr = CornerRadius::same(12);
    painter.rect_filled(rect, cr, p.card);

    if header_h > 0.0 {
        let h_rect = Rect::from_min_max(
            rect.min,
            Pos2::new(rect.max.x, (rect.min.y + header_h).min(rect.max.y)),
        );
        painter.rect_filled(
            h_rect,
            CornerRadius {
                nw: 12,
                ne: 12,
                sw: 0,
                se: 0,
            },
            header_fill,
        );
        painter.line_segment(
            [
                Pos2::new(rect.left() + 1.0, h_rect.bottom()),
                Pos2::new(rect.right() - 1.0, h_rect.bottom()),
            ],
            Stroke::new(1.0_f32, p.outline_variant),
        );
    }

    if footer_h > 0.0 {
        let f_rect = Rect::from_min_max(
            Pos2::new(rect.min.x, (rect.max.y - footer_h).max(rect.min.y)),
            rect.max,
        );
        if let Some(ff) = footer_fill {
            painter.rect_filled(
                f_rect,
                CornerRadius {
                    nw: 0,
                    ne: 0,
                    sw: 12,
                    se: 12,
                },
                ff,
            );
        }
        painter.line_segment(
            [
                Pos2::new(rect.left() + 1.0, f_rect.top()),
                Pos2::new(rect.right() - 1.0, f_rect.top()),
            ],
            Stroke::new(1.0_f32, p.outline_variant),
        );
    }

    painter.rect_stroke(
        rect,
        cr,
        Stroke::new(1.0_f32, p.outline_variant),
        StrokeKind::Inside,
    );
}

// ============================================================================
// Form, Pill, Toggle, Checkbox, Progress Widgets
// ============================================================================

pub fn pill_badge(ui: &mut Ui, text: &str, bg: Color32, fg: Color32) {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font_bold(11.5), fg);
    let size = Vec2::new(galley.size().x + 18.0, 22.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(255), bg);
    let pos = Pos2::new(
        rect.center().x - galley.size().x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(pos, galley, fg);
}

pub fn pill_badge_icon(ui: &mut Ui, icon: Icon, text: &str, bg: Color32, fg: Color32) {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font_bold(11.5), fg);
    let icon_sz = 13.0;
    let gap = 5.0;
    let content_w = icon_sz + gap + galley.size().x;
    let size = Vec2::new(content_w + 18.0, 24.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(255), bg);
    let sx = rect.center().x - content_w * 0.5;
    draw_icon(
        ui.painter(),
        Pos2::new(sx + icon_sz * 0.5, rect.center().y),
        icon_sz,
        icon,
        fg,
    );
    let pos = Pos2::new(
        sx + icon_sz + gap,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(pos, galley, fg);
}

pub fn tag_badge_sm(ui: &mut Ui, text: &str, bg: Color32, fg: Color32) {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font_mono(11.0), fg);
    let size = Vec2::new((galley.size().x + 10.0).max(24.0), 20.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(4), bg);
    let pos = Pos2::new(
        rect.center().x - galley.size().x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(pos, galley, fg);
}

pub fn toggle_switch(ui: &mut Ui, on: &mut bool, p: InkPalette) -> Response {
    let desired = Vec2::new(44.0, 24.0);
    let (rect, mut resp) = ui.allocate_exact_size(desired, Sense::click());
    if resp.hovered() {
        resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    }
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let painter = ui.painter();
    let is_dark = p.is_dark();
    let track_fill = if *on {
        p.primary
    } else {
        p.surface_container_high
    };
    let track_stroke = if *on {
        Stroke::NONE
    } else {
        Stroke::new(1.0_f32, if is_dark { p.outline } else { p.outline_variant })
    };
    painter.rect(
        rect,
        CornerRadius::same(255),
        track_fill,
        track_stroke,
        StrokeKind::Inside,
    );
    let radius = 8.5;
    let cx = egui::lerp((rect.left() + 12.0)..=(rect.right() - 12.0), t);
    let knob_fill = if *on {
        p.on_primary
    } else if is_dark {
        p.text_muted
    } else {
        p.outline
    };
    painter.circle_filled(Pos2::new(cx, rect.center().y), radius, knob_fill);
    resp
}

pub fn checkbox_row(ui: &mut Ui, label: &str, checked: &mut bool, p: InkPalette) -> Response {
    let w = ui.available_width().max(120.0);
    let h = 42.0;
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    if resp.hovered() {
        resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    }
    if resp.clicked() {
        *checked = !*checked;
        resp.mark_changed();
    }

    let painter = ui.painter();
    let border_col = if resp.hovered() {
        p.secondary
    } else {
        p.outline_variant
    };
    let bg = if resp.hovered() {
        p.tile_tint
    } else {
        p.surface_low
    };
    painter.rect(
        rect,
        CornerRadius::same(8),
        bg,
        Stroke::new(1.0_f32, border_col),
        StrokeKind::Inside,
    );

    // Bold label on left
    let galley = painter.layout_no_wrap(label.to_owned(), font_bold(13.0), p.text);
    let text_pos = Pos2::new(rect.left() + 14.0, rect.center().y - galley.size().y * 0.5);
    painter.galley(text_pos, galley, p.text);

    // Crisp #2D5B8F 18x18 rounded-4 square checkbox on right
    let box_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 22.0, rect.center().y),
        Vec2::splat(18.0),
    );
    if *checked {
        let (box_fill, check_fg) = if p.is_dark() {
            (p.primary, p.on_primary)
        } else {
            (p.secondary, Color32::WHITE)
        };
        painter.rect_filled(box_rect, CornerRadius::same(4), box_fill);
        draw_icon(painter, box_rect.center(), 12.0, Icon::Check, check_fg);
    } else {
        painter.rect(
            box_rect,
            CornerRadius::same(4),
            p.card,
            Stroke::new(1.5_f32, p.outline),
            StrokeKind::Inside,
        );
    }

    resp
}

pub fn styled_text_edit(
    ui: &mut Ui,
    value: &mut String,
    hint: &str,
    width: f32,
    p: InkPalette,
) -> Response {
    styled_text_edit_ex(ui, value, hint, width, false, false, false, p)
}

#[allow(clippy::too_many_arguments)]
pub fn styled_text_edit_ex(
    ui: &mut Ui,
    value: &mut String,
    hint: &str,
    width: f32,
    password: bool,
    mono: bool,
    center: bool,
    p: InkPalette,
) -> Response {
    let actual_w = if width.is_finite() {
        width.max(40.0)
    } else {
        ui.available_width().max(60.0)
    };
    let mut inner_resp: Option<Response> = None;
    let frame = egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0_f32, p.outline_variant))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 8));

    let out = frame.show(ui, |ui| {
        let inner_w = (actual_w - 22.0).max(20.0);
        ui.set_width(inner_w);
        ui.set_min_height(18.0);
        let mut te = egui::TextEdit::singleline(value)
            .frame(false)
            .password(password)
            .hint_text(RichText::new(hint).color(p.outline))
            .desired_width(inner_w);
        if mono {
            te = te.font(font_mono(13.0));
        } else {
            te = te.font(font_regular(13.5));
        }
        if center {
            te = te.horizontal_align(Align::Center);
        }
        let r = ui.add(te);
        inner_resp = Some(r);
    });
    let frame_rect = out.response.rect;
    let resp = inner_resp.unwrap_or(out.response);
    if resp.has_focus() {
        ui.painter().rect_stroke(
            frame_rect,
            CornerRadius::same(8),
            Stroke::new(1.5_f32, p.secondary),
            StrokeKind::Inside,
        );
    }
    resp
}

pub fn progress_bar(ui: &mut Ui, fraction: f32, fill: Color32, track: Color32, height: f32) {
    let f = fraction.clamp(0.0, 1.0);
    let width = ui.available_width().max(24.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let cr = CornerRadius::same((height * 0.5).ceil() as u8);
    let painter = ui.painter();
    painter.rect_filled(rect, cr, track);
    if f > 0.001 {
        let mut filled = rect;
        filled.set_width((rect.width() * f).max(height));
        painter.rect_filled(filled, cr, fill);
    }
}

pub fn progress_bar_shimmer(
    ui: &mut Ui,
    fraction: f32,
    fill: Color32,
    track: Color32,
    height: f32,
    time: f64,
) {
    let f = fraction.clamp(0.0, 1.0);
    let width = ui.available_width().max(24.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let cr = CornerRadius::same((height * 0.5).ceil() as u8);
    let painter = ui.painter();
    painter.rect_filled(rect, cr, track);
    if f > 0.001 {
        let fill_w = (rect.width() * f).max(height);
        let filled = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
        painter.rect_filled(filled, cr, fill);

        // Smooth traveling soft specular sheen (non-overlapping tinted highlight, zero white gap)
        let clipped = painter.with_clip_rect(filled);
        let sheen_w = (fill_w * 0.28).clamp(28.0, 88.0);
        let phase = (time * 0.65).fract() as f32;
        let cx = egui::lerp((filled.left() - sheen_w)..=(filled.right() + sheen_w), phase);
        let outer_rect = Rect::from_min_max(
            Pos2::new(cx - sheen_w * 0.5, filled.top()),
            Pos2::new(cx + sheen_w * 0.5, filled.bottom()),
        );
        clipped.rect_filled(
            outer_rect,
            CornerRadius::ZERO,
            mix_color(fill, Color32::WHITE, 0.22),
        );
        let core_rect = Rect::from_min_max(
            Pos2::new(cx - sheen_w * 0.22, filled.top()),
            Pos2::new(cx + sheen_w * 0.22, filled.bottom()),
        );
        clipped.rect_filled(
            core_rect,
            CornerRadius::ZERO,
            mix_color(fill, Color32::WHITE, 0.36),
        );

        // Soft leading-edge breathing highlight
        let tip_w = (fill_w * 0.10).clamp(10.0, 28.0);
        let pulse = ((time * 2.4).sin() * 0.5 + 0.5) as f32;
        let tip_col = mix_color(fill, Color32::WHITE, 0.18 + pulse * 0.14);
        let tip_rect = Rect::from_min_max(
            Pos2::new((filled.right() - tip_w).max(filled.left()), filled.top()),
            filled.max,
        );
        clipped.rect_filled(
            tip_rect,
            CornerRadius {
                nw: 0,
                sw: 0,
                ne: cr.ne,
                se: cr.se,
            },
            tip_col,
        );
    }
}

pub fn segmented_progress_bar(
    ui: &mut Ui,
    segments: &[(f32, Color32)],
    track: Color32,
    height: f32,
) {
    let width = ui.available_width().max(24.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let r = (height * 0.5).ceil() as u8;
    let cr = CornerRadius::same(r);
    let painter = ui.painter();
    painter.rect_filled(rect, cr, track);

    let non_zero: Vec<(f32, Color32)> = segments
        .iter()
        .copied()
        .filter(|(frac, _)| *frac > 0.001)
        .collect();
    if non_zero.is_empty() {
        return;
    }

    let mut x = rect.left();
    for (idx, (frac, col)) in non_zero.iter().enumerate() {
        let seg_w = (rect.width() * frac.clamp(0.0, 1.0)).min(rect.right() - x);
        if seg_w <= 0.5 {
            continue;
        }
        let seg_rect = Rect::from_min_size(Pos2::new(x, rect.top()), Vec2::new(seg_w, height));
        let is_first = idx == 0;
        let is_last = idx + 1 == non_zero.len();
        let seg_cr = CornerRadius {
            nw: if is_first { r } else { 0 },
            sw: if is_first { r } else { 0 },
            ne: if is_last { r } else { 0 },
            se: if is_last { r } else { 0 },
        };
        painter.rect_filled(seg_rect, seg_cr, *col);
        x += seg_w;
    }
}

pub fn draw_dashed_rect(
    painter: &egui::Painter,
    rect: Rect,
    radius: f32,
    stroke: Stroke,
    dash: f32,
    gap: f32,
) {
    let draw_seg = |a: Pos2, b: Pos2| {
        let delta = b - a;
        let len = delta.length();
        if len <= 0.1 {
            return;
        }
        let dir = delta / len;
        let mut pos = 0.0_f32;
        while pos < len {
            let end = (pos + dash).min(len);
            painter.line_segment([a + dir * pos, a + dir * end], stroke);
            pos += dash + gap;
        }
    };
    let r = radius.min(rect.width() * 0.25).min(rect.height() * 0.25);
    draw_seg(
        Pos2::new(rect.left() + r, rect.top()),
        Pos2::new(rect.right() - r, rect.top()),
    );
    draw_seg(
        Pos2::new(rect.right(), rect.top() + r),
        Pos2::new(rect.right(), rect.bottom() - r),
    );
    draw_seg(
        Pos2::new(rect.right() - r, rect.bottom()),
        Pos2::new(rect.left() + r, rect.bottom()),
    );
    draw_seg(
        Pos2::new(rect.left(), rect.bottom() - r),
        Pos2::new(rect.left(), rect.top() + r),
    );
    let draw_corner = |center: Pos2, start_angle: f32| {
        let steps = 5;
        for i in 0..steps {
            let a0 = start_angle + std::f32::consts::FRAC_PI_2 * (i as f32 / steps as f32);
            let a1 = start_angle + std::f32::consts::FRAC_PI_2 * ((i + 1) as f32 / steps as f32);
            let p0 = Pos2::new(center.x + r * a0.cos(), center.y + r * a0.sin());
            let p1 = Pos2::new(center.x + r * a1.cos(), center.y + r * a1.sin());
            painter.line_segment([p0, p1], stroke);
        }
    };
    draw_corner(
        Pos2::new(rect.right() - r, rect.top() + r),
        -std::f32::consts::FRAC_PI_2,
    );
    draw_corner(Pos2::new(rect.right() - r, rect.bottom() - r), 0.0);
    draw_corner(
        Pos2::new(rect.left() + r, rect.bottom() - r),
        std::f32::consts::FRAC_PI_2,
    );
    draw_corner(
        Pos2::new(rect.left() + r, rect.top() + r),
        std::f32::consts::PI,
    );
}

pub fn draw_brand_logo(ui: &mut Ui, p: InkPalette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(26.0, 26.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(7), p.primary);
    draw_icon(ui.painter(), rect.center(), 16.0, Icon::BookOpen, p.on_primary);
}

pub fn draw_upload_circle(ui: &mut Ui, p: InkPalette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(64.0, 64.0), Sense::hover());
    ui.painter()
        .circle_filled(rect.center(), 32.0, p.primary_container);
    draw_icon(
        ui.painter(),
        rect.center(),
        28.0,
        Icon::FolderUpload,
        p.on_primary_container,
    );
}

pub fn draw_scan_icon_tile(ui: &mut Ui, p: InkPalette, time: f64) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(64.0, 80.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(12), p.primary_container);
    painter.rect_stroke(
        rect,
        CornerRadius::same(12),
        Stroke::new(1.0_f32, p.outline_variant),
        StrokeKind::Inside,
    );
    let icon_fg = if p.is_dark() {
        p.on_primary_container
    } else {
        p.secondary
    };
    draw_icon(painter, rect.center(), 34.0, Icon::DocScanner, icon_fg);

    // Animated horizontal #A5D1FF scan beam
    let osc = ((time * 2.2).sin() * 0.5 + 0.5) as f32;
    let beam_y = egui::lerp((rect.top() + 14.0)..=(rect.bottom() - 14.0), osc);
    let glow = Rect::from_center_size(
        Pos2::new(rect.center().x, beam_y),
        Vec2::new(rect.width() - 10.0, 8.0),
    );
    painter.rect_filled(
        glow,
        CornerRadius::same(4),
        Color32::from_rgba_unmultiplied(p.primary.r(), p.primary.g(), p.primary.b(), 120),
    );
    painter.line_segment(
        [
            Pos2::new(rect.left() + 6.0, beam_y),
            Pos2::new(rect.right() - 6.0, beam_y),
        ],
        Stroke::new(2.0_f32, p.secondary),
    );
}
