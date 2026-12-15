use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use eframe::egui;

pub const BG: egui::Color32 = egui::Color32::from_rgb(11, 15, 20);
pub const PANEL: egui::Color32 = egui::Color32::from_rgb(19, 24, 31);
pub const PANEL_2: egui::Color32 = egui::Color32::from_rgb(25, 31, 40);
pub const HOVER: egui::Color32 = egui::Color32::from_rgb(33, 41, 52);
pub const BORDER: egui::Color32 = egui::Color32::from_rgb(45, 54, 66);
pub const TEXT: egui::Color32 = egui::Color32::from_rgb(226, 233, 240);
pub const MUTED: egui::Color32 = egui::Color32::from_rgb(139, 151, 164);
pub const FAINT: egui::Color32 = egui::Color32::from_rgb(92, 103, 115);
pub const ACCENT: egui::Color32 = egui::Color32::from_rgb(88, 166, 255);
pub const ACCENT_SOFT: egui::Color32 = egui::Color32::from_rgb(34, 57, 86);
pub const GREEN: egui::Color32 = egui::Color32::from_rgb(63, 185, 80);
pub const YELLOW: egui::Color32 = egui::Color32::from_rgb(227, 179, 65);
pub const RED: egui::Color32 = egui::Color32::from_rgb(248, 81, 73);
pub const TERM_BG: egui::Color32 = egui::Color32::from_rgb(8, 11, 15);
pub const TERM_TEXT: egui::Color32 = egui::Color32::from_rgb(214, 222, 230);

const BASE_FONT_SIZE: f32 = 13.0;
static FONT_SIZE: AtomicU32 = AtomicU32::new(BASE_FONT_SIZE.to_bits());

/// Scale a design-time font size by the user's configured base font size.
pub fn scaled(size: f32) -> f32 {
    let base = f32::from_bits(FONT_SIZE.load(Ordering::Relaxed));
    size * (base / BASE_FONT_SIZE)
}

pub fn apply_font_size(ctx: &egui::Context, size: f32) {
    let size = size.clamp(9.0, 24.0);
    let scale = size / BASE_FONT_SIZE;
    FONT_SIZE.store(size.to_bits(), Ordering::Relaxed);
    for theme in [egui::Theme::Dark, egui::Theme::Light] {
        ctx.style_mut_of(theme, |style| {
            style
                .text_styles
                .insert(egui::TextStyle::Body, egui::FontId::proportional(size));
            style
                .text_styles
                .insert(egui::TextStyle::Button, egui::FontId::proportional(size));
            style.text_styles.insert(
                egui::TextStyle::Small,
                egui::FontId::proportional((size - 2.0).max(8.0)),
            );
            style.text_styles.insert(
                egui::TextStyle::Heading,
                egui::FontId::proportional(size + 5.0),
            );
            style.text_styles.insert(
                egui::TextStyle::Monospace,
                egui::FontId::monospace(size - 0.5),
            );
            style.spacing.item_spacing = egui::vec2(8.0 * scale, 7.0 * scale);
            style.spacing.button_padding = egui::vec2(10.0 * scale, 5.0 * scale);
            style.spacing.interact_size.y = 28.0 * scale;
        });
    }
}

pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.set_style_of(egui::Theme::Dark, style());
    ctx.set_style_of(egui::Theme::Light, style());
}

fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();

    // Monospace first: Consolas on Windows, Menlo on macOS, DejaVu on Linux.
    for path in [
        "C:\\Windows\\Fonts\\consola.ttf",
        "/System/Library/Fonts/Menlo.ttc",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert(
                "term-mono".to_owned(),
                Arc::new(egui::FontData::from_owned(bytes)),
            );
            fonts
                .families
                .entry(egui::FontFamily::Monospace)
                .or_default()
                .insert(0, "term-mono".to_owned());
            break;
        }
    }

    // Monospace symbol fallback: block elements, braille, and progress glyphs.
    for path in [
        "C:\\Windows\\Fonts\\CascadiaMono.ttf",
        "/System/Library/Fonts/SFNSMono.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert(
                "term-mono-symbol".to_owned(),
                Arc::new(egui::FontData::from_owned(bytes)),
            );
            fonts
                .families
                .entry(egui::FontFamily::Monospace)
                .or_default()
                .push("term-mono-symbol".to_owned());
            break;
        }
    }

    // Broad symbol fallback for check marks and other terminal status glyphs.
    for path in [
        "C:\\Windows\\Fonts\\seguisym.ttf",
        "/System/Library/Fonts/Apple Symbols.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/noto/NotoSansSymbols2-Regular.ttf",
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert(
                "term-symbol".to_owned(),
                Arc::new(egui::FontData::from_owned(bytes)),
            );
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts
                    .families
                    .entry(family)
                    .or_default()
                    .push("term-symbol".to_owned());
            }
            break;
        }
    }

    // CJK fallback for both proportional and monospace families.
    for path in [
        "C:\\Windows\\Fonts\\msyh.ttc",
        "/System/Library/Fonts/PingFang.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert(
                "term-cjk".to_owned(),
                Arc::new(egui::FontData::from_owned(bytes)),
            );
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts
                    .families
                    .entry(family)
                    .or_default()
                    .push("term-cjk".to_owned());
            }
            break;
        }
    }

    ctx.set_fonts(fonts);
}

pub fn style() -> egui::Style {
    let mut style = egui::Style::default();
    let mut visuals = egui::Visuals::dark();

    visuals.panel_fill = PANEL;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = BG;
    visuals.faint_bg_color = PANEL_2;
    visuals.override_text_color = Some(TEXT);
    visuals.hyperlink_color = ACCENT;
    visuals.warn_fg_color = YELLOW;
    visuals.error_fg_color = RED;
    visuals.selection.bg_fill = ACCENT.gamma_multiply(0.30);
    visuals.selection.stroke = egui::Stroke::new(1.0, ACCENT);

    visuals.widgets.noninteractive.bg_fill = PANEL;
    visuals.widgets.noninteractive.weak_bg_fill = PANEL;
    visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, BORDER);
    visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, MUTED);

    visuals.widgets.inactive.bg_fill = PANEL_2;
    visuals.widgets.inactive.weak_bg_fill = PANEL_2;
    visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, BORDER);
    visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0, TEXT);

    visuals.widgets.hovered.bg_fill = HOVER;
    visuals.widgets.hovered.weak_bg_fill = HOVER;
    visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, ACCENT.gamma_multiply(0.55));
    visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0, TEXT);

    visuals.widgets.active.bg_fill = ACCENT_SOFT;
    visuals.widgets.active.weak_bg_fill = ACCENT_SOFT;
    visuals.widgets.active.bg_stroke = egui::Stroke::new(1.0, ACCENT);
    visuals.widgets.active.fg_stroke = egui::Stroke::new(1.0, TEXT);

    visuals.window_stroke = egui::Stroke::new(1.0, BORDER);
    visuals.window_corner_radius = 12.0.into();
    visuals.menu_corner_radius = 8.0.into();

    style.visuals = visuals;
    #[cfg(debug_assertions)]
    {
        style.debug.show_unaligned = false;
    }
    style.spacing.item_spacing = egui::vec2(8.0, 7.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.interact_size.y = 28.0;
    style.spacing.scroll.bar_width = 6.0;
    style
        .text_styles
        .insert(egui::TextStyle::Body, egui::FontId::proportional(13.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, egui::FontId::proportional(13.0));
    style
        .text_styles
        .insert(egui::TextStyle::Small, egui::FontId::proportional(11.0));
    style
        .text_styles
        .insert(egui::TextStyle::Heading, egui::FontId::proportional(18.0));
    style
        .text_styles
        .insert(egui::TextStyle::Monospace, egui::FontId::monospace(12.5));
    style
}
