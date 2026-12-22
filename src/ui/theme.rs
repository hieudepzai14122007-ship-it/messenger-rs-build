//! Colours and egui style. Light by default; follows the OS dark/light preference when
//! the platform reports one.

use egui::{Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle, Theme, Visuals};

/// Messenger blue.
pub const ACCENT: Color32 = Color32::from_rgb(0x0A, 0x7C, 0xFF);

/// App colours for the current theme.
#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub sidebar_bg: Color32,
    pub bar_bg: Color32,
    pub row_hover: Color32,
    pub row_selected: Color32,
    pub separator: Color32,
    pub text: Color32,
    pub text_weak: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub bubble_in: Color32,
    pub bubble_in_text: Color32,
    pub bubble_out: Color32,
    pub bubble_out_text: Color32,
    pub chip_in: Color32,
    pub chip_out: Color32,
    pub field_bg: Color32,
    pub error: Color32,
    pub warn: Color32,
    pub ok: Color32,
}

const LIGHT: Palette = Palette {
    bg: Color32::WHITE,
    sidebar_bg: Color32::WHITE,
    bar_bg: Color32::from_rgb(0xF7, 0xF8, 0xFA),
    row_hover: Color32::from_rgb(0xF2, 0xF3, 0xF5),
    row_selected: Color32::from_rgb(0xE7, 0xF1, 0xFF),
    separator: Color32::from_rgb(0xE4, 0xE6, 0xEB),
    text: Color32::from_rgb(0x05, 0x05, 0x05),
    text_weak: Color32::from_rgb(0x65, 0x67, 0x6B),
    accent: ACCENT,
    on_accent: Color32::WHITE,
    bubble_in: Color32::from_rgb(0xF0, 0xF0, 0xF0),
    bubble_in_text: Color32::from_rgb(0x05, 0x05, 0x05),
    bubble_out: ACCENT,
    bubble_out_text: Color32::WHITE,
    chip_in: Color32::from_rgb(0xE2, 0xE4, 0xE8),
    chip_out: Color32::from_rgb(0x2E, 0x91, 0xFF),
    field_bg: Color32::from_rgb(0xF0, 0xF2, 0xF5),
    error: Color32::from_rgb(0xD9, 0x1A, 0x2E),
    warn: Color32::from_rgb(0xA3, 0x5E, 0x00),
    ok: Color32::from_rgb(0x31, 0xA2, 0x4C),
};

const DARK: Palette = Palette {
    bg: Color32::from_rgb(0x18, 0x18, 0x1A),
    sidebar_bg: Color32::from_rgb(0x1F, 0x1F, 0x22),
    bar_bg: Color32::from_rgb(0x24, 0x24, 0x27),
    row_hover: Color32::from_rgb(0x2C, 0x2C, 0x30),
    row_selected: Color32::from_rgb(0x1E, 0x33, 0x52),
    separator: Color32::from_rgb(0x33, 0x34, 0x38),
    text: Color32::from_rgb(0xE4, 0xE6, 0xEB),
    text_weak: Color32::from_rgb(0xA8, 0xAB, 0xB0),
    accent: Color32::from_rgb(0x2E, 0x8B, 0xFF),
    on_accent: Color32::WHITE,
    bubble_in: Color32::from_rgb(0x30, 0x30, 0x34),
    bubble_in_text: Color32::from_rgb(0xE4, 0xE6, 0xEB),
    bubble_out: Color32::from_rgb(0x0A, 0x6C, 0xE6),
    bubble_out_text: Color32::WHITE,
    chip_in: Color32::from_rgb(0x3C, 0x3C, 0x42),
    chip_out: Color32::from_rgb(0x2A, 0x82, 0xF0),
    field_bg: Color32::from_rgb(0x2C, 0x2C, 0x30),
    error: Color32::from_rgb(0xFF, 0x5C, 0x6C),
    warn: Color32::from_rgb(0xF0, 0xB2, 0x4A),
    ok: Color32::from_rgb(0x4C, 0xC3, 0x6A),
};

pub fn palette(ctx: &egui::Context) -> Palette {
    if ctx.global_style().visuals.dark_mode {
        DARK
    } else {
        LIGHT
    }
}

/// Avatar background colours, picked by hashing the thread key or user id.
pub fn avatar_color(seed: i64) -> Color32 {
    const COLORS: [Color32; 8] = [
        Color32::from_rgb(0x5B, 0x8D, 0xEF),
        Color32::from_rgb(0xE8, 0x6A, 0x92),
        Color32::from_rgb(0x4D, 0xB6, 0x8A),
        Color32::from_rgb(0xF2, 0x9E, 0x4C),
        Color32::from_rgb(0x9B, 0x6E, 0xE0),
        Color32::from_rgb(0x2B, 0xAE, 0xC4),
        Color32::from_rgb(0xD9, 0x5D, 0x4F),
        Color32::from_rgb(0x7A, 0x8B, 0x99),
    ];
    let h = (seed as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 59;
    COLORS[h as usize % COLORS.len()]
}

pub fn install(ctx: &egui::Context) {
    ctx.options_mut(|o| {
        o.theme_preference = egui::ThemePreference::System;
        o.fallback_theme = Theme::Light;
    });
    for (theme, p) in [(Theme::Light, LIGHT), (Theme::Dark, DARK)] {
        ctx.style_mut_of(theme, |style| {
            style.text_styles = [
                (
                    TextStyle::Small,
                    FontId::new(11.5, FontFamily::Proportional),
                ),
                (TextStyle::Body, FontId::new(14.5, FontFamily::Proportional)),
                (
                    TextStyle::Button,
                    FontId::new(14.0, FontFamily::Proportional),
                ),
                (
                    TextStyle::Heading,
                    FontId::new(20.0, crate::ui::fonts::bold()),
                ),
                (
                    TextStyle::Monospace,
                    FontId::new(12.5, FontFamily::Monospace),
                ),
            ]
            .into();
            style.spacing.item_spacing = egui::vec2(8.0, 6.0);
            style.spacing.button_padding = egui::vec2(12.0, 5.0);
            style.spacing.interact_size.y = 28.0;
            style.visuals = visuals(theme, &p);
        });
    }
}

/// The text sizes offered in Settings, in percent.
pub const TEXT_SIZES: [u32; 6] = [90, 100, 110, 125, 140, 150];
/// The smallest and largest size the keyboard may set.
const TEXT_SIZE_RANGE: (u32, u32) = (80, 200);

/// Sizes the text and everything around it, as a browser's zoom does.
pub fn set_text_size(ctx: &egui::Context, percent: u32) {
    let (min, max) = TEXT_SIZE_RANGE;
    ctx.set_zoom_factor(percent.clamp(min, max) as f32 / 100.0);
}

/// The size in use, in percent: egui's own zoom keys change it too.
pub fn text_size(ctx: &egui::Context) -> u32 {
    let (min, max) = TEXT_SIZE_RANGE;
    let size = (ctx.zoom_factor() * 100.0).round() as u32;
    size.clamp(min, max)
}

/// Use the colours chosen in Settings.
pub fn apply(ctx: &egui::Context, choice: crate::desktop::prefs::ThemeChoice) {
    use crate::desktop::prefs::ThemeChoice;
    ctx.set_theme(match choice {
        ThemeChoice::System => egui::ThemePreference::System,
        ThemeChoice::Light => egui::ThemePreference::Light,
        ThemeChoice::Dark => egui::ThemePreference::Dark,
    });
}

fn visuals(theme: Theme, p: &Palette) -> Visuals {
    let mut v = match theme {
        Theme::Light => Visuals::light(),
        Theme::Dark => Visuals::dark(),
    };
    let r = CornerRadius::same(8);
    v.panel_fill = p.bg;
    v.window_fill = p.bg;
    v.extreme_bg_color = p.field_bg;
    v.text_edit_bg_color = Some(p.field_bg);
    v.faint_bg_color = p.bar_bg;
    v.hyperlink_color = p.accent;
    v.error_fg_color = p.error;
    v.warn_fg_color = p.warn;
    v.selection.bg_fill = p
        .accent
        .gamma_multiply(if theme == Theme::Dark { 0.55 } else { 0.3 });
    v.selection.stroke = Stroke::new(1.5, p.accent);
    v.window_corner_radius = CornerRadius::same(12);

    let w = &mut v.widgets;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.separator);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    for (state, fill) in [
        (&mut w.inactive, p.field_bg),
        (&mut w.hovered, p.row_hover),
        (&mut w.active, p.separator),
    ] {
        state.corner_radius = r;
        state.weak_bg_fill = fill;
        state.bg_fill = fill;
        state.fg_stroke = Stroke::new(1.0, p.text);
    }
    w.inactive.bg_stroke = Stroke::NONE;
    w.hovered.bg_stroke = Stroke::new(1.0, p.separator);
    w.active.bg_stroke = Stroke::new(1.0, p.accent);
    w.open.corner_radius = r;
    w.noninteractive.corner_radius = r;
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_size_stays_usable() {
        let ctx = egui::Context::default();
        let size_after = |percent| {
            set_text_size(&ctx, percent);
            // The zoom takes effect with the next frame.
            let mut frame = ctx.run_ui(egui::RawInput::default(), |_| {});
            frame.textures_delta.clear();
            text_size(&ctx)
        };
        for percent in TEXT_SIZES {
            assert_eq!(size_after(percent), percent);
        }
        // A damaged settings file can't make the app too small or big to use.
        assert_eq!(size_after(0), TEXT_SIZE_RANGE.0);
        assert_eq!(size_after(u32::MAX), TEXT_SIZE_RANGE.1);
    }
}
