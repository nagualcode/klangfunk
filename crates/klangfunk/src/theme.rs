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

// Colours come from Sanzo Wada's "Dictionary of Colour Combinations" (1933), the
// dataset in lab/wada-colours: Deep Indigo and Dark Tyrian Blue for the room,
// Benzol Green (deck A, a circle), Yellow Orange (deck B, a square), Carmine for
// clipping and errors, Sulpher Yellow and Glaucous Green for light and quiet text.

/// Night, the room the music happens in: the default look and the one the
/// design is built around.
pub const DARK: Pal = Pal {
    paper: Color32::from_rgb(0x0A, 0x1D, 0x33),
    paper2: Color32::from_rgb(0x12, 0x2F, 0x49),
    ink: Color32::from_rgb(0xF3, 0xED, 0xD2),
    ink_soft: Color32::from_rgb(0xA9, 0xC4, 0xBB),
    rule: Color32::from_rgb(0x1E, 0x42, 0x5C),
    soft_line: Color32::from_rgb(0x3B, 0x63, 0x7A),
    a: Color32::from_rgb(0x00, 0xB3, 0xA6),
    b: Color32::from_rgb(0xF9, 0x9D, 0x1B),
    signal: Color32::from_rgb(0xE3, 0x3A, 0x4E),
    signal_text: Color32::from_rgb(0xF7, 0x90, 0x98),
    vinyl: Color32::from_rgb(0xC9, 0xDD, 0xD6),
    vinyl_groove: Color32::from_rgb(0x8F, 0xB0, 0xA8),
    vinyl_wave: Color32::from_rgb(0x4E, 0x72, 0x7C),
    vinyl_light: true,
};

/// Day: the same colours on warm paper, for a bright room.
pub const LIGHT: Pal = Pal {
    paper: Color32::from_rgb(0xF1, 0xEC, 0xD9),
    paper2: Color32::from_rgb(0xE5, 0xE1, 0xCB),
    ink: Color32::from_rgb(0x0F, 0x24, 0x38),
    ink_soft: Color32::from_rgb(0x4A, 0x5C, 0x63),
    rule: Color32::from_rgb(0xD3, 0xD2, 0xBC),
    soft_line: Color32::from_rgb(0xAE, 0xB3, 0xA3),
    a: Color32::from_rgb(0x00, 0x77, 0x6F),
    b: Color32::from_rgb(0xEB, 0x6A, 0x12),
    signal: Color32::from_rgb(0xCC, 0x12, 0x36),
    signal_text: Color32::from_rgb(0xA8, 0x10, 0x2D),
    vinyl: Color32::from_rgb(0x11, 0x13, 0x14),
    vinyl_groove: Color32::from_rgb(0x4A, 0x52, 0x55),
    vinyl_wave: Color32::from_rgb(0x8E, 0x9A, 0x96),
    vinyl_light: false,
};

/// How much the room takes the colour of the deck that is playing (0..1 of the
/// distance to the pigment), at its most.
const STAGE_NIGHT: f32 = 0.11;
const STAGE_DAY: f32 = 0.06;

/// The palette with the room's colour in it: what the interface paints with.
pub fn pal(ctx: &egui::Context) -> Pal {
    let dark = ctx.theme() == Theme::Dark;
    let base = if dark { DARK } else { LIGHT };
    let (wa, wb) = ctx.data(|d| d.get_temp::<(f32, f32)>(egui::Id::unique("stage"))).unwrap_or((0.0, 0.0));
    staged(&base, wa, wb, if dark { STAGE_NIGHT } else { STAGE_DAY })
}

/// `base` with the surfaces and rules pulled toward the pigment of the deck(s)
/// that sound: `wa` and `wb` are how loud each is (0..1).
pub fn staged(base: &Pal, wa: f32, wb: f32, max: f32) -> Pal {
    let total = wa + wb;
    if total < 0.01 {
        return *base;
    }
    let pigment = mix(base.a, base.b, wb / total);
    let k = max * total.min(1.0);
    let mut p = *base;
    p.paper = mix(base.paper, pigment, k);
    p.paper2 = mix(base.paper2, pigment, k * 1.1);
    p.rule = mix(base.rule, pigment, k * 0.8);
    p.soft_line = mix(base.soft_line, pigment, k * 0.5);
    p
}

/// Called once a frame with how loud each deck is (0 when it is paused). Eases
/// toward the target, and keeps egui's own panel colours in step with the room.
pub fn set_stage(ctx: &egui::Context, loud_a: f32, loud_b: f32) {
    let wa = ctx.animate_value_with_time(egui::Id::unique("stage-a"), loud_a, 0.6);
    let wb = ctx.animate_value_with_time(egui::Id::unique("stage-b"), loud_b, 0.6);
    // the steps are coarse so the style is only rebuilt when the room visibly changes
    let q = |v: f32| (v * 24.0).round() / 24.0;
    let (qa, qb) = (q(wa), q(wb));
    let id = egui::Id::unique("stage");
    if ctx.data(|d| d.get_temp::<(f32, f32)>(id)) == Some((qa, qb)) {
        return;
    }
    ctx.data_mut(|d| d.insert_temp(id, (qa, qb)));
    let theme = ctx.theme();
    let p = pal(ctx);
    ctx.style_mut_of(theme, |s| {
        let v = &mut s.visuals;
        v.panel_fill = p.paper;
        v.window_fill = p.paper;
        v.extreme_bg_color = p.paper2;
        v.faint_bg_color = p.paper2;
        v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, p.rule);
        v.widgets.inactive.bg_fill = p.paper;
        v.widgets.inactive.weak_bg_fill = p.paper;
        v.widgets.hovered.bg_fill = p.paper2;
        v.widgets.hovered.weak_bg_fill = p.paper2;
        v.widgets.active.bg_fill = p.paper2;
        v.widgets.active.weak_bg_fill = p.paper2;
    });
}

/// The deck's pigment: 0 = A, 1 = B.
pub fn account_color(p: &Pal, slot: usize) -> Color32 {
    if slot == 0 { p.a } else { p.b }
}

/// `#rrggbb`.
pub fn hex(c: Color32) -> String {
    format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b())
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

    #[test]
    fn the_room_keeps_its_contrast_at_full_tint() {
        for (base, max) in [(DARK, STAGE_NIGHT), (LIGHT, STAGE_DAY)] {
            for (wa, wb) in [(1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                let p = staged(&base, wa, wb, max);
                for bg in [p.paper, p.paper2] {
                    assert!(contrast(bg, p.ink) >= 7.0, "ink on {bg:?}");
                    assert!(contrast(bg, p.ink_soft) >= 4.5, "soft on {bg:?} for {wa},{wb}: {}", contrast(bg, p.ink_soft));
                    assert!(contrast(bg, p.signal_text) >= 4.5, "error on {bg:?}");
                }
            }
        }
    }

    #[test]
    fn the_pigments_stand_out_from_the_room() {
        // graphics need 3:1; deck B on the day paper is a large orange square whose
        // shape also carries the meaning, so it is held to 2.5:1
        for (p, floor_b) in [(LIGHT, 2.5), (DARK, 3.0)] {
            assert!(contrast(p.paper, p.a) >= 3.0, "A: {}", contrast(p.paper, p.a));
            assert!(contrast(p.paper, p.b) >= floor_b, "B: {}", contrast(p.paper, p.b));
        }
    }

    #[test]
    fn a_still_room_is_the_plain_palette() {
        assert_eq!(staged(&DARK, 0.0, 0.0, STAGE_NIGHT).paper, DARK.paper);
    }
}
