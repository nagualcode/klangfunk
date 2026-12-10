//! Identity: flat paper, ink, two pigments (A petrol, B mustard), Jost in the
//! interface and Josefin Sans in titles. Same family as Tonsetzer.

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, FontId, TextStyle, Theme};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub struct Pal {
    pub paper: Color32,
    pub paper2: Color32,
    pub ink: Color32,
    /// Secondary text and marks: at least 4.5:1 on both papers.
    pub ink_soft: Color32,
    pub rule: Color32,
    pub soft_line: Color32,
    /// Account A (circle) and account B (square).
    pub a: Color32,
    pub b: Color32,
    /// Clipping and errors only (fills and marks).
    pub signal: Color32,
    /// The same hue for error *text*: at least 4.5:1 on both papers.
    pub signal_text: Color32,
    /// The record on the disc: black in the light interface, light in the dark one
    /// (inverted, so it stays a disc against the page).
    pub vinyl: Color32,
    pub vinyl_groove: Color32,
    /// The waveform that has not played yet, on the vinyl.
    pub vinyl_wave: Color32,
    pub vinyl_light: bool,
}

pub const LIGHT: Pal = Pal {
    paper: Color32::from_rgb(0xF3, 0xEE, 0xE1),
    paper2: Color32::from_rgb(0xE9, 0xE3, 0xD3),
    ink: Color32::from_rgb(0x2C, 0x2C, 0x2C),
    ink_soft: Color32::from_rgb(0x67, 0x62, 0x5A),
    rule: Color32::from_rgb(0xD9, 0xD2, 0xC1),
    soft_line: Color32::from_rgb(0xBF, 0xB8, 0xA8),
    a: Color32::from_rgb(0x3B, 0x7B, 0x9E),
    b: Color32::from_rgb(0xF6, 0xC0, 0x00),
    signal: Color32::from_rgb(0xE6, 0x5F, 0x3E),
    signal_text: Color32::from_rgb(0xB0, 0x3A, 0x1A),
    vinyl: Color32::from_rgb(0x1E, 0x1D, 0x1B),
    vinyl_groove: Color32::from_rgb(0x55, 0x52, 0x4C),
    vinyl_wave: Color32::from_rgb(0x9A, 0x95, 0x88),
    vinyl_light: false,
};

pub const DARK: Pal = Pal {
    paper: Color32::from_rgb(0x2B, 0x2A, 0x28),
    paper2: Color32::from_rgb(0x36, 0x34, 0x31),
    ink: Color32::from_rgb(0xEE, 0xE9, 0xDC),
    ink_soft: Color32::from_rgb(0xB3, 0xAD, 0xA0),
    rule: Color32::from_rgb(0x48, 0x45, 0x40),
    soft_line: Color32::from_rgb(0x5C, 0x58, 0x52),
    a: Color32::from_rgb(0x5B, 0x9C, 0xC0),
    b: Color32::from_rgb(0xF6, 0xC0, 0x00),
    signal: Color32::from_rgb(0xF0, 0x7A, 0x5C),
    signal_text: Color32::from_rgb(0xF0, 0x7A, 0x5C),
    vinyl: Color32::from_rgb(0xD9, 0xD3, 0xC4),
    vinyl_groove: Color32::from_rgb(0xA9, 0xA2, 0x90),
    vinyl_wave: Color32::from_rgb(0x6A, 0x64, 0x59),
    vinyl_light: true,
};

pub fn pal(ctx: &egui::Context) -> Pal {
    if ctx.theme() == Theme::Dark { DARK } else { LIGHT }
}

/// The deck's pigment: 0 = A, 1 = B.
pub fn account_color(p: &Pal, slot: usize) -> Color32 {
    if slot == 0 { p.a } else { p.b }
}

/// `a` toward `b` by `t` (0..1), per channel.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

fn luminance(c: Color32) -> f32 {
    let f = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
}

/// WCAG contrast ratio.
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Ink or paper, whichever reads better on `bg` (chosen by measured contrast).
pub fn text_on(p: &Pal, bg: Color32) -> Color32 {
    let (dark, light) = (LIGHT.ink, Color32::from_rgb(0xFE, 0xFE, 0xFC));
    let _ = p;
    if contrast(bg, dark) >= contrast(bg, light) { dark } else { light }
}

pub fn title_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("title".into()))
}

pub fn install_fonts(ctx: &egui::Context) {
    let mut f = FontDefinitions::default();
    f.font_data.insert("jost".into(), Arc::new(FontData::from_static(include_bytes!("../assets/Jost.ttf"))));
    f.font_data.insert("josefin-bold".into(), Arc::new(FontData::from_static(include_bytes!("../assets/JosefinSans-Bold.ttf"))));
    // Jost first; egui's defaults stay behind it for glyphs Jost lacks.
    f.families.entry(FontFamily::Proportional).or_default().insert(0, "jost".into());
    f.families.insert(FontFamily::Name("title".into()), vec!["josefin-bold".into(), "jost".into()]);
    ctx.set_fonts(f);
}

/// Type scale (pt): 10 floor, 12 caps labels, 13 body, 15 list titles, 20 deck titles.
pub fn apply(ctx: &egui::Context) {
    install_fonts(ctx);
    for (theme, p) in [(Theme::Light, LIGHT), (Theme::Dark, DARK)] {
        ctx.style_mut_of(theme, |s| {
            s.text_styles = [
                (TextStyle::Small, FontId::proportional(11.0)),
                (TextStyle::Body, FontId::proportional(13.0)),
                (TextStyle::Button, FontId::proportional(12.0)),
                (TextStyle::Heading, title_font(20.0)),
                (TextStyle::Monospace, FontId::monospace(12.0)),
            ]
            .into();
            s.spacing.item_spacing = egui::vec2(8.0, 8.0);
            s.spacing.button_padding = egui::vec2(10.0, 6.0);
            let v = &mut s.visuals;
            v.panel_fill = p.paper;
            v.window_fill = p.paper;
            v.extreme_bg_color = p.paper2;
            v.faint_bg_color = p.paper2;
            v.override_text_color = Some(p.ink);
            v.window_stroke = egui::Stroke::new(1.0, p.ink);
            v.window_corner_radius = 0.0.into();
            v.menu_corner_radius = 0.0.into();
            v.selection.bg_fill = p.a;
            v.selection.stroke = egui::Stroke::new(1.0, p.ink);
            for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
                w.corner_radius = 0.0.into();
            }
            v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, p.rule);
            v.widgets.inactive.bg_fill = p.paper;
            v.widgets.inactive.weak_bg_fill = p.paper;
            v.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, p.ink);
            v.widgets.hovered.bg_fill = p.paper2;
            v.widgets.hovered.weak_bg_fill = p.paper2;
            v.widgets.hovered.bg_stroke = egui::Stroke::new(1.5, p.ink);
            v.widgets.active.bg_fill = p.paper2;
            v.widgets.active.weak_bg_fill = p.paper2;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secondary_text_reads_on_both_papers_in_both_appearances() {
        for p in [LIGHT, DARK] {
            assert!(contrast(p.ink_soft, p.paper) >= 4.5, "{}", contrast(p.ink_soft, p.paper));
            assert!(contrast(p.ink_soft, p.paper2) >= 4.5, "{}", contrast(p.ink_soft, p.paper2));
            assert!(contrast(p.ink, p.paper) >= 7.0);
        }
    }

    #[test]
    fn error_text_reads_on_both_papers() {
        for p in [LIGHT, DARK] {
            for bg in [p.paper, p.paper2] {
                assert!(contrast(bg, p.signal_text) >= 4.5, "{bg:?}");
                assert!(contrast(bg, p.ink_soft) >= 4.5, "{bg:?}");
            }
        }
    }

    #[test]
    fn text_on_a_pigment_is_the_one_that_reads() {
        for p in [LIGHT, DARK] {
            for bg in [p.a, p.b] {
                assert!(contrast(bg, text_on(&p, bg)) >= 4.5, "{bg:?}");
            }
        }
    }
}
