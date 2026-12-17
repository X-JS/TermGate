use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};

use eframe::egui;

use crate::i18n::Language;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

impl Theme {
    pub const ALL: [Self; 2] = [Self::Dark, Self::Light];

    pub fn code(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "dark" => Some(Self::Dark),
            "light" => Some(Self::Light),
            _ => None,
        }
    }

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Dark => lang.text("深色", "Dark"),
            Self::Light => lang.text("浅色", "Light"),
        }
    }
}

struct Palette {
    bg: egui::Color32,
    panel: egui::Color32,
    panel_2: egui::Color32,
    hover: egui::Color32,
    border: egui::Color32,
    text: egui::Color32,
    muted: egui::Color32,
    faint: egui::Color32,
    accent: egui::Color32,
    accent_soft: egui::Color32,
    green: egui::Color32,
    yellow: egui::Color32,
    red: egui::Color32,
    term_bg: egui::Color32,
    term_text: egui::Color32,
}

const DARK_PALETTE: Palette = Palette {
    bg: egui::Color32::from_rgb(11, 15, 20),
    panel: egui::Color32::from_rgb(19, 24, 31),
    panel_2: egui::Color32::from_rgb(25, 31, 40),
    hover: egui::Color32::from_rgb(33, 41, 52),
    border: egui::Color32::from_rgb(45, 54, 66),
    text: egui::Color32::from_rgb(226, 233, 240),
    muted: egui::Color32::from_rgb(139, 151, 164),
    faint: egui::Color32::from_rgb(92, 103, 115),
    accent: egui::Color32::from_rgb(88, 166, 255),
    accent_soft: egui::Color32::from_rgb(34, 57, 86),
    green: egui::Color32::from_rgb(63, 185, 80),
    yellow: egui::Color32::from_rgb(227, 179, 65),
    red: egui::Color32::from_rgb(248, 81, 73),
    term_bg: egui::Color32::from_rgb(8, 11, 15),
    term_text: egui::Color32::from_rgb(214, 222, 230),
};

const LIGHT_PALETTE: Palette = Palette {
    bg: egui::Color32::from_rgb(238, 242, 247),
    panel: egui::Color32::from_rgb(255, 255, 255),
    panel_2: egui::Color32::from_rgb(241, 245, 249),
    hover: egui::Color32::from_rgb(226, 232, 240),
    border: egui::Color32::from_rgb(203, 213, 225),
    text: egui::Color32::from_rgb(28, 36, 46),
    muted: egui::Color32::from_rgb(90, 102, 116),
    faint: egui::Color32::from_rgb(128, 140, 154),
    accent: egui::Color32::from_rgb(9, 105, 218),
    accent_soft: egui::Color32::from_rgb(219, 234, 254),
    green: egui::Color32::from_rgb(26, 127, 55),
    yellow: egui::Color32::from_rgb(154, 103, 0),
    red: egui::Color32::from_rgb(207, 34, 46),
    term_bg: egui::Color32::from_rgb(252, 253, 254),
    term_text: egui::Color32::from_rgb(31, 35, 40),
};

static CURRENT_THEME: AtomicU8 = AtomicU8::new(0);

pub fn is_light() -> bool {
    CURRENT_THEME.load(Ordering::Relaxed) == 1
}

fn palette() -> &'static Palette {
    if is_light() {
        &LIGHT_PALETTE
    } else {
        &DARK_PALETTE
    }
}

pub fn ui_bg() -> egui::Color32 {
    palette().bg
}

pub fn ui_panel() -> egui::Color32 {
    palette().panel
}

pub fn ui_panel_2() -> egui::Color32 {
    palette().panel_2
}

pub fn ui_hover() -> egui::Color32 {
    palette().hover
}

pub fn ui_border() -> egui::Color32 {
    palette().border
}

pub fn ui_text() -> egui::Color32 {
    palette().text
}

pub fn ui_muted() -> egui::Color32 {
    palette().muted
}

pub fn ui_faint() -> egui::Color32 {
    palette().faint
}

pub fn ui_accent() -> egui::Color32 {
    palette().accent
}

pub fn ui_accent_soft() -> egui::Color32 {
    palette().accent_soft
}

pub fn ui_green() -> egui::Color32 {
    palette().green
}

pub fn ui_yellow() -> egui::Color32 {
    palette().yellow
}

pub fn ui_red() -> egui::Color32 {
    palette().red
}

pub fn ui_term_bg() -> egui::Color32 {
    palette().term_bg
}

pub fn ui_term_text() -> egui::Color32 {
    palette().term_text
}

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
    ctx.set_style_of(egui::Theme::Dark, style_for(&DARK_PALETTE, true));
    ctx.set_style_of(egui::Theme::Light, style_for(&LIGHT_PALETTE, false));
}

pub fn apply_theme(ctx: &egui::Context, theme: Theme) {
    CURRENT_THEME.store(
        match theme {
            Theme::Dark => 0,
            Theme::Light => 1,
        },
        Ordering::Relaxed,
    );
    ctx.set_theme(match theme {
        Theme::Dark => egui::ThemePreference::Dark,
        Theme::Light => egui::ThemePreference::Light,
    });
    ctx.request_repaint();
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

fn style_for(palette: &Palette, dark: bool) -> egui::Style {
    let mut style = egui::Style::default();
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };

    visuals.panel_fill = palette.panel;
    visuals.window_fill = palette.panel;
    visuals.extreme_bg_color = palette.bg;
    visuals.faint_bg_color = palette.panel_2;
    visuals.override_text_color = Some(palette.text);
    visuals.hyperlink_color = palette.accent;
    visuals.warn_fg_color = palette.yellow;
    visuals.error_fg_color = palette.red;
    visuals.selection.bg_fill = palette.accent.gamma_multiply(0.30);
    visuals.selection.stroke = egui::Stroke::new(1.0, palette.accent);

    visuals.widgets.noninteractive.bg_fill = palette.panel;
    visuals.widgets.noninteractive.weak_bg_fill = palette.panel;
    visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, palette.border);
    visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, palette.muted);

    visuals.widgets.inactive.bg_fill = palette.panel_2;
    visuals.widgets.inactive.weak_bg_fill = palette.panel_2;
    visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, palette.border);
    visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0, palette.text);

    visuals.widgets.hovered.bg_fill = palette.hover;
    visuals.widgets.hovered.weak_bg_fill = palette.hover;
    visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, palette.accent.gamma_multiply(0.55));
    visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0, palette.text);

    visuals.widgets.active.bg_fill = palette.accent_soft;
    visuals.widgets.active.weak_bg_fill = palette.accent_soft;
    visuals.widgets.active.bg_stroke = egui::Stroke::new(1.0, palette.accent);
    visuals.widgets.active.fg_stroke = egui::Stroke::new(1.0, palette.text);

    visuals.window_stroke = egui::Stroke::new(1.0, palette.border);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_parses_codes_and_has_distinct_palettes() {
        assert_eq!(Theme::parse("dark"), Some(Theme::Dark));
        assert_eq!(Theme::parse(" Light "), Some(Theme::Light));
        assert_eq!(Theme::parse("unknown"), None);
        assert_eq!(Theme::Dark.code(), "dark");
        assert_eq!(Theme::Light.code(), "light");
        assert_ne!(DARK_PALETTE.bg, LIGHT_PALETTE.bg);
        assert_ne!(DARK_PALETTE.text, LIGHT_PALETTE.text);
        assert_ne!(DARK_PALETTE.term_bg, LIGHT_PALETTE.term_bg);
        assert!(LIGHT_PALETTE.term_bg.r() > LIGHT_PALETTE.term_text.r());
    }
}
