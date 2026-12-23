//! The controls. Each one is drawn so its shape says what it does
//! (`docs/DESIGN.md`). All are keyboard-focusable and carry a text label for
//! screen readers.

use crate::theme::{self, Pal};
use klangfunk_core::dsp::tone_response_db;
use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, Role, pos2, vec2,
};
use std::f32::consts::{FRAC_PI_2, TAU};

/// Account identity: A is a circle, B is a square.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Circle,
    Square,
}

impl Mark {
    pub fn of(slot: usize) -> Self {
        if slot == 0 { Mark::Circle } else { Mark::Square }
    }
}

pub fn mark(p: &egui::Painter, m: Mark, c: Pos2, r: f32, fill: Color32) {
    // a darker edge of the same hue: a light pigment (mustard) still reads as a shape on paper
    let edge = Stroke::new(1.25, Color32::from_rgb((fill.r() as f32 * 0.55) as u8, (fill.g() as f32 * 0.55) as u8, (fill.b() as f32 * 0.55) as u8));
    match m {
        Mark::Circle => {
            p.circle_filled(c, r, fill);
            p.circle_stroke(c, r, edge);
        }
        Mark::Square => {
            let rect = Rect::from_center_size(c, Vec2::splat(r * 1.8));
            p.rect_filled(rect, 0.0, fill);
            p.rect_stroke(rect, 0.0, edge, StrokeKind::Inside);
        }
    }
}

pub fn mark_outline(p: &egui::Painter, m: Mark, c: Pos2, r: f32, stroke: Stroke) {
    match m {
        Mark::Circle => {
            p.circle_stroke(c, r, stroke);
        }
        Mark::Square => {
            p.rect_stroke(Rect::from_center_size(c, Vec2::splat(r * 1.8)), 0.0, stroke, StrokeKind::Inside);
        }
    }
}

fn focus_ring(p: &egui::Painter, pal: &Pal, rect: Rect) {
    p.rect_stroke(rect.expand(2.0), 0.0, Stroke::new(2.0, pal.ink), StrokeKind::Outside);
}

/// A box with an upper-case label, like Tonsetzer's buttons. `on` fills it with `color`.
pub fn caps_button(ui: &mut Ui, pal: &Pal, label: &str, on: bool, color: Color32, enabled: bool) -> Response {
    caps_button_w(ui, pal, label, on, color, enabled, 11.0)
}

/// `pad`: the space on each side of the label (the loop buttons are tighter).
pub fn caps_button_w(ui: &mut Ui, pal: &Pal, label: &str, on: bool, color: Color32, enabled: bool, pad: f32) -> Response {
    let font = FontId::proportional(12.0);
    let galley = ui.painter().layout_no_wrap(label.to_uppercase(), font, pal.ink);
    let size = vec2((galley.size().x + 2.0 * pad).max(28.0), 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let fill = if on { color } else if resp.hovered() && enabled { pal.paper2 } else { pal.paper };
    let text = if on { theme::text_on(pal, color) } else if enabled { pal.ink } else { pal.ink_soft };
    let stroke = if enabled { pal.ink } else { pal.soft_line };
    let p = ui.painter();
    p.rect_filled(rect, 0.0, fill);
    p.rect_stroke(rect, 0.0, Stroke::new(1.0, stroke), StrokeKind::Inside);
    p.text(rect.center(), Align2::CENTER_CENTER, label.to_uppercase(), FontId::proportional(12.0), text);
    if resp.has_focus() {
        focus_ring(p, pal, rect);
    }
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    // in MIDI learn the button is chosen, not pressed
    if crate::learn::over(ui, pal, rect) {
        return resp.with_new_rect(Rect::NOTHING);
    }
    resp
}

/// Shortens `text` with "…" to fit `max_w`.
pub fn clip(p: &egui::Painter, text: &str, size: f32, max_w: f32) -> String {
    let font = FontId::proportional(size);
    let fits = |s: &str| p.layout_no_wrap(s.to_owned(), font.clone(), Color32::WHITE).size().x <= max_w;
    if fits(text) {
        return text.to_owned();
    }
    let mut s: String = text.to_owned();
    while !s.is_empty() && !fits(&format!("{s}…")) {
        s.pop();
    }
    format!("{s}…")
}

/// What a transport button shows.
/// The symbols that stand for buttons that used to carry words.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Loop,
    Clear,
    Reverse,
    Eject,
    Headphones,
    Search,
    AddFiles,
}

fn draw_icon(p: &egui::Painter, icon: Icon, c: Pos2, ink: Color32) {
    let st = Stroke::new(1.8, ink);
    let poly = |pts: Vec<Pos2>| p.add(Shape::convex_polygon(pts, ink, Stroke::NONE));
    match icon {
        Icon::Loop => {
            // an arc almost all the way round, with an arrow head at its end
            let (a0, sweep, r) = (0.7f32, 4.7f32, 6.5f32);
            let pts: Vec<Pos2> = (0..=20).map(|i| {
                let a = a0 + sweep * i as f32 / 20.0;
                c + vec2(a.cos(), a.sin()) * r
            }).collect();
            p.add(Shape::line(pts, st));
            let a1 = a0 + sweep;
            let (n, t) = (vec2(a1.cos(), a1.sin()), vec2(-a1.sin(), a1.cos()));
            let e = c + n * r;
            poly(vec![e + t * 5.0, e - t * 1.5 + n * 4.0, e - t * 1.5 - n * 4.0]);
        }
        Icon::Clear => {
            p.line_segment([c + vec2(-5.0, -5.0), c + vec2(5.0, 5.0)], st);
            p.line_segment([c + vec2(-5.0, 5.0), c + vec2(5.0, -5.0)], st);
        }
        Icon::Reverse => {
            for dx in [-4.5f32, 4.5] {
                poly(vec![c + vec2(dx + 4.0, -5.5), c + vec2(dx - 4.0, 0.0), c + vec2(dx + 4.0, 5.5)]);
            }
        }
        Icon::Eject => {
            poly(vec![c + vec2(0.0, -7.0), c + vec2(-6.5, 1.0), c + vec2(6.5, 1.0)]);
            p.rect_filled(Rect::from_center_size(c + vec2(0.0, 5.5), vec2(13.0, 3.0)), 0.0, ink);
        }
        Icon::Headphones => {
            let band: Vec<Pos2> = (0..=16).map(|i| {
                let a = std::f32::consts::PI * (1.0 + i as f32 / 16.0);
                c + vec2(a.cos() * 8.5, a.sin() * 8.5 + 2.0)
            }).collect();
            p.add(Shape::line(band, Stroke::new(2.0, ink)));
            p.rect_filled(Rect::from_center_size(c + vec2(-8.5, 5.0), vec2(5.0, 8.0)), 0.0, ink);
            p.rect_filled(Rect::from_center_size(c + vec2(8.5, 5.0), vec2(5.0, 8.0)), 0.0, ink);
        }
        Icon::Search => {
            p.circle_stroke(c + vec2(-1.5, -1.5), 5.5, st);
            p.line_segment([c + vec2(2.5, 2.5), c + vec2(7.5, 7.5)], Stroke::new(2.4, ink));
        }
        Icon::AddFiles => {
            p.rect_stroke(Rect::from_center_size(c, vec2(11.0, 15.0)), 0.0, Stroke::new(1.5, ink), StrokeKind::Inside);
            p.line_segment([c + vec2(-3.0, 0.0), c + vec2(3.0, 0.0)], st);
            p.line_segment([c + vec2(0.0, -3.0), c + vec2(0.0, 3.0)], st);
        }
    }
}

/// A square button with a symbol instead of words. `tip` is the hover text and what a screen reader says.
pub fn icon_button(ui: &mut Ui, pal: &Pal, icon: Icon, tip: &str, on: bool, color: Color32, enabled: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(32.0, 28.0), if enabled { Sense::click() } else { Sense::hover() });
    let fill = if on { color } else if resp.hovered() && enabled { pal.paper2 } else { pal.paper };
    let ink = if on { theme::text_on(pal, color) } else if enabled { pal.ink } else { pal.soft_line };
    let p = ui.painter();
    p.rect_filled(rect, 0.0, fill);
    p.rect_stroke(rect, 0.0, Stroke::new(1.0, if enabled { pal.ink } else { pal.soft_line }), StrokeKind::Inside);
    draw_icon(p, icon, rect.center(), ink);
    if resp.has_focus() {
        focus_ring(p, pal, rect);
    }
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, tip));
    if crate::learn::over(ui, pal, rect) {
        return resp.with_new_rect(Rect::NOTHING);
    }
    resp.on_hover_text(tip)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Transport {
    /// Play (a triangle) or, while it plays, pause (two bars).
    Play { playing: bool },
    /// The play button of an empty deck: the same triangle, and it loads the selected song.
    Load,
    /// Stop and go back to the start: a square.
    Cue,
}

/// A big transport button, like the PLAY and CUE of a CDJ: the sign in the deck's
/// colour and in relief (it sinks while pressed), with its name under it.
pub fn transport_button(ui: &mut Ui, pal: &Pal, kind: Transport, color: Color32, enabled: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(60.0, 46.0), if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    // no frame and no caption: the shape says what it does (a faint tint shows the pointer is over it)
    p.rect_filled(rect, 0.0, if resp.hovered() && enabled { pal.paper2 } else { Color32::TRANSPARENT });
    let down = enabled && resp.is_pointer_button_down_on();
    let rise = ui.ctx().animate_bool_with_time(resp.id.with("sink"), !down, 0.08);
    let p = ui.painter();
    let depth = if enabled { 5.0 * rise } else { 0.0 };
    let col = if enabled { color } else { pal.soft_line };
    let c = rect.center();
    let u = 12.0;
    match kind {
        Transport::Play { playing: true } => {
            for dx in [-0.62f32, 0.62] {
                solid(p, depth, col, |p, o, cl| {
                    p.rect_filled(Rect::from_center_size(c + o + vec2(u * dx * 1.2, 0.0), vec2(u * 0.62, u * 2.0)), 0.0, cl);
                });
            }
        }
        Transport::Play { playing: false } | Transport::Load => solid(p, depth, col, |p, o, cl| {
            p.add(Shape::convex_polygon(vec![c + o + vec2(-u * 0.7, -u), c + o + vec2(u * 1.1, 0.0), c + o + vec2(-u * 0.7, u)], cl, Stroke::NONE));
        }),
        Transport::Cue => solid(p, depth, col, |p, o, cl| {
            p.rect_filled(Rect::from_center_size(c + o, Vec2::splat(u * 1.7)), 0.0, cl);
        }),
    }
    let tip = match kind {
        Transport::Play { playing: true } => "Pause",
        Transport::Play { playing: false } => "Play",
        Transport::Load => "Load the selected song",
        Transport::Cue => "Stop and go back to the start of the song",
    };
    if resp.has_focus() {
        focus_ring(p, pal, rect);
    }
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, tip));
    if crate::learn::over(ui, pal, rect) {
        return resp.with_new_rect(Rect::NOTHING);
    }
    resp
}

/// The headphone button of a deck: on = this deck is in the headphones.
pub fn phones_button(ui: &mut Ui, pal: &Pal, on: bool, color: Color32, enabled: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(36.0, 28.0), if enabled { Sense::click() } else { Sense::hover() });
    let fill = if on { color } else if resp.hovered() && enabled { pal.paper2 } else { pal.paper };
    let ink = if on { theme::text_on(pal, color) } else if enabled { pal.ink } else { pal.soft_line };
    let p = ui.painter();
    p.rect_filled(rect, 0.0, fill);
    p.rect_stroke(rect, 0.0, Stroke::new(1.0, if enabled { pal.ink } else { pal.soft_line }), StrokeKind::Inside);
    // a headband and two ear cups
    let c = rect.center() + vec2(0.0, 1.0);
    let band: Vec<Pos2> = (0..=16).map(|i| {
        let a = std::f32::consts::PI * (1.0 + i as f32 / 16.0);
        c + vec2(a.cos() * 8.5, a.sin() * 8.5 + 1.0)
    }).collect();
    p.add(Shape::line(band, Stroke::new(2.0, ink)));
    p.rect_filled(Rect::from_center_size(c + vec2(-8.5, 3.5), vec2(5.0, 8.0)), 0.0, ink);
    p.rect_filled(Rect::from_center_size(c + vec2(8.5, 3.5), vec2(5.0, 8.0)), 0.0, ink);
    if resp.has_focus() {
        focus_ring(p, pal, rect);
    }
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, "Listen to this deck in the headphones"));
    if crate::learn::over(ui, pal, rect) {
        return resp.with_new_rect(Rect::NOTHING);
    }
    resp
}

/// Vertical fader. `value` 0..1 (bottom to top). The level `meter` fills the
/// fader's own track; `ticks` are 0..1 marks; `detent` is a flat notch.
/// Double-click returns to `default`. Returns whether the value changed.
#[allow(clippy::too_many_arguments)]
pub fn vfader(ui: &mut Ui, pal: &Pal, label: &str, value: &mut f32, h: f32, color: Color32, meter: Option<f32>, ticks: &[f32], detent: Option<f32>, default: f32) -> bool {
    let w = 44.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click_and_drag());
    let (top, bottom) = (rect.top() + 8.0, rect.bottom() - 8.0);
    let mut changed = false;
    if resp.double_clicked() {
        *value = default;
        changed = true;
    } else if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked()) {
        *value = ((bottom - pos.y) / (bottom - top)).clamp(0.0, 1.0);
        changed = true;
    }
    if resp.has_focus() {
        let step = ui.input(|i| (i.key_pressed(egui::Key::ArrowUp) as i32 - i.key_pressed(egui::Key::ArrowDown) as i32) as f32);
        if step != 0.0 {
            *value = (*value + step * 0.02).clamp(0.0, 1.0);
            changed = true;
        }
    }
    let x = rect.center().x;
    let p = ui.painter();
    let slot = Rect::from_x_y_ranges(x - 4.0..=x + 4.0, top..=bottom);
    p.rect_filled(slot, 0.0, pal.paper2);
    if let Some(m) = meter {
        let hh = (bottom - top) * m.clamp(0.0, 1.0);
        let c = if m > 0.98 { pal.signal } else { color };
        p.rect_filled(Rect::from_x_y_ranges(slot.x_range(), (bottom - hh)..=bottom), 0.0, c);
    }
    p.rect_stroke(slot, 0.0, Stroke::new(1.0, pal.ink), StrokeKind::Inside);
    for t in ticks {
        let y = bottom - (bottom - top) * t;
        p.line_segment([pos2(x + 8.0, y), pos2(x + 14.0, y)], Stroke::new(1.0, pal.ink_soft));
    }
    if let Some(d) = detent {
        let y = bottom - (bottom - top) * d;
        p.line_segment([pos2(x - 16.0, y), pos2(x - 8.0, y)], Stroke::new(2.0, pal.ink));
    }
    let y = bottom - (bottom - top) * *value;
    let thumb = Rect::from_center_size(pos2(x, y), vec2(30.0, 12.0));
    p.rect_filled(thumb, 0.0, pal.ink);
    p.line_segment([pos2(thumb.left() + 4.0, y), pos2(thumb.right() - 4.0, y)], Stroke::new(1.5, pal.paper));
    if resp.has_focus() {
        focus_ring(p, pal, rect.shrink2(vec2(6.0, 0.0)));
    }
    let v = *value as f64;
    resp.widget_info(|| WidgetInfo::slider(true, v, label));
    if crate::learn::over(ui, pal, rect) {
        return false;
    }
    changed
}

/// The mix control. The circle (A) and the square (B) sit at the ends at the
/// size of their real gains; a thin outline keeps their full size so the
/// missing part is visible. `x` is -1 (A) to 1 (B).
pub fn crossfader(ui: &mut Ui, pal: &Pal, x: &mut f32, gains: (f32, f32), width: f32) -> bool {
    let h = 120.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, h), Sense::click_and_drag());
    let pad = 34.0;
    let (l, r) = (rect.left() + pad, rect.right() - pad);
    let y = rect.bottom() - 26.0;
    let mut changed = false;
    if resp.double_clicked() {
        *x = 0.0;
        changed = true;
    } else if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked()) {
        *x = (((pos.x - l) / (r - l)) * 2.0 - 1.0).clamp(-1.0, 1.0);
        changed = true;
    }
    if resp.has_focus() {
        let step = ui.input(|i| (i.key_pressed(egui::Key::ArrowRight) as i32 - i.key_pressed(egui::Key::ArrowLeft) as i32) as f32);
        if step != 0.0 {
            *x = (*x + step * 0.04).clamp(-1.0, 1.0);
            changed = true;
        }
    }
    let p = ui.painter();
    let big = 30.0;
    let (ca, cb) = (pos2(l, rect.top() + big + 2.0), pos2(r, rect.top() + big + 2.0));
    let thin = Stroke::new(1.0, pal.soft_line);
    mark_outline(p, Mark::Circle, ca, big, thin);
    mark_outline(p, Mark::Square, cb, big, thin);
    mark(p, Mark::Circle, ca, big * gains.0, pal.a);
    mark(p, Mark::Square, cb, big * gains.1, pal.b);
    // the rail, with a notch in the middle
    p.line_segment([pos2(l, y), pos2(r, y)], Stroke::new(2.0, pal.ink));
    for t in 0..=8 {
        let tx = l + (r - l) * t as f32 / 8.0;
        let len = if t == 4 { 10.0 } else { 5.0 };
        p.line_segment([pos2(tx, y + 6.0), pos2(tx, y + 6.0 + len)], Stroke::new(1.0, pal.ink_soft));
    }
    let tx = l + (r - l) * (*x + 1.0) * 0.5;
    let thumb = Rect::from_center_size(pos2(tx, y), vec2(14.0, 34.0));
    p.rect_filled(thumb, 0.0, pal.ink);
    p.line_segment([pos2(tx, thumb.top() + 5.0), pos2(tx, thumb.bottom() - 5.0)], Stroke::new(1.5, pal.paper));
    if resp.has_focus() {
        focus_ring(p, pal, rect.shrink2(vec2(10.0, 4.0)));
    }
    let v = *x as f64;
    resp.widget_info(|| WidgetInfo::slider(true, v, "Crossfader"));
    if crate::learn::over(ui, pal, rect) {
        return false;
    }
    changed
}

/// One step of a knob drag: the raw position moves by `-dy` (up is more) and
/// the value it shows sticks to `default` while within `detent`. The raw
/// position is returned too, so the notch cannot swallow a slow drag.
fn knob_drag(raw: f32, dy: f32, default: f32, detent: f32) -> (f32, f32) {
    let raw = (raw - dy).clamp(0.0, 1.0);
    (raw, if (raw - default).abs() < detent { default } else { raw })
}

/// A knob. `t` is 0..1 (7 o'clock to 5 o'clock); the arc fills from `origin`
/// (where the knob is "neutral") to the pointer. Drag up/down: `DRAG_PX` pixels
/// sweep the whole range (Shift = four times finer). Double-click returns to
/// `default`. Within `detent` of `default` the value sticks to it; the drag
/// itself is kept apart from that, so a slow drag still leaves the notch.
#[allow(clippy::too_many_arguments)]
pub fn knob(ui: &mut Ui, pal: &Pal, label: &str, t: &mut f32, size: f32, color: Color32, origin: f32, default: f32, detent: f32) -> bool {
    /// Pixels of mouse travel for the whole range.
    const DRAG_PX: f32 = 80.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click_and_drag());
    let mut changed = false;
    let raw_id = resp.id.with("raw");
    if resp.double_clicked() {
        *t = default;
        changed = true;
    } else if resp.dragged() {
        let fine = if ui.input(|i| i.modifiers.shift) { 0.25 } else { 1.0 };
        let mut raw = if resp.drag_started() { *t } else { ui.data(|d| d.get_temp::<f32>(raw_id)).unwrap_or(*t) };
        let value;
        (raw, value) = knob_drag(raw, resp.drag_delta().y * fine / DRAG_PX, default, detent);
        ui.data_mut(|d| d.insert_temp(raw_id, raw));
        *t = value;
        changed = true;
    }
    if resp.has_focus() {
        let step = ui.input(|i| (i.key_pressed(egui::Key::ArrowUp) as i32 - i.key_pressed(egui::Key::ArrowDown) as i32) as f32);
        if step != 0.0 {
            *t = (*t + step * 0.02).clamp(0.0, 1.0);
            changed = true;
        }
    }
    let c = rect.center();
    let r = size * 0.40;
    // 270° sweep from lower-left, clockwise
    let (a0, sweep) = (FRAC_PI_2 + 0.25 * TAU * 0.5, 0.75 * TAU);
    let at = |t: f32| a0 + sweep * t;
    let arc = |t0: f32, t1: f32| -> Vec<Pos2> { (0..=24).map(|i| { let a = at(t0 + (t1 - t0) * i as f32 / 24.0); c + vec2(a.cos(), a.sin()) * r }).collect() };
    let p = ui.painter();
    p.add(Shape::line(arc(0.0, 1.0), Stroke::new(5.0, pal.paper2)));
    p.add(Shape::line(arc(origin.min(*t), origin.max(*t)), Stroke::new(5.0, color)));
    p.add(Shape::line(arc(0.0, 1.0), Stroke::new(1.0, pal.ink)));
    let ua = at(origin);
    p.line_segment([c + vec2(ua.cos(), ua.sin()) * (r + 3.0), c + vec2(ua.cos(), ua.sin()) * (r + 8.0)], Stroke::new(2.0, pal.ink));
    let ta = at(*t);
    p.line_segment([c, c + vec2(ta.cos(), ta.sin()) * (r - 2.0)], Stroke::new(2.5, pal.ink));
    p.circle_filled(c, 4.0, pal.ink);
    if resp.has_focus() {
        focus_ring(p, pal, rect);
    }
    let v = *t as f64;
    resp.widget_info(|| WidgetInfo::slider(true, v, label));
    if crate::learn::over(ui, pal, rect) {
        return false;
    }
    changed
}


// ---- zoom ruler (the same control as Tonsetzer's) --------------------------------

/// Zoom to a position on the ruler (0..1): logarithmic, 50% to 300%.
pub fn zoom_frac(z: f32) -> f32 {
    ((z.ln() - 0.5f32.ln()) / (3.0f32.ln() - 0.5f32.ln())).clamp(0.0, 1.0)
}

pub fn zoom_of(f: f32) -> f32 {
    (0.5f32.ln() + f * (3.0f32.ln() - 0.5f32.ln())).exp()
}

/// The small upright ruler: the body, the ticks and a mark at the current zoom.
fn ruler_glyph(p: &egui::Painter, body: Rect, col: Color32, mark: f32) {
    p.rect_stroke(body, 0.0, Stroke::new(1.3, col), StrokeKind::Inside);
    for t in 1..8 {
        let y = body.bottom() - body.height() * t as f32 / 8.0;
        let w = if t == 4 { body.width() * 0.6 } else if t % 2 == 0 { body.width() * 0.42 } else { body.width() * 0.25 };
        p.line_segment([pos2(body.left(), y), pos2(body.left() + w, y)], Stroke::new(1.0, col));
    }
    let y = body.bottom() - mark * body.height();
    p.add(Shape::convex_polygon(vec![pos2(body.right() + 1.0, y), pos2(body.right() + 5.0, y - 3.5), pos2(body.right() + 5.0, y + 3.5)], col, Stroke::NONE));
}

const RULER: Vec2 = Vec2::new(84.0, 330.0);

fn ruler_open_id() -> egui::Id {
    egui::Id::unique("zoom-ruler-open")
}

/// Whether the big ruler is on screen (the layout holds still while it is).
pub fn ruler_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(ruler_open_id())).unwrap_or(false)
}

fn set_ruler_open(ctx: &egui::Context, open: bool) {
    ctx.data_mut(|d| {
        d.insert_temp(ruler_open_id(), open);
        if !open {
            d.remove::<f32>(egui::Id::unique("zoom-ruler-at"));
        }
    });
}

/// The big ruler (a folding carpenter's rule, in the mustard), against the right
/// margin of the window, above (or below) `button`. Click or drag on it to
/// choose. Returns its rect and the point (0..1) picked this frame.
fn ruler(ctx: &egui::Context, button: Rect, name: &str, cur: f32, marks: &[(f32, &str, bool)]) -> (Rect, Option<f32>) {
    let mut picked = None;
    let ink = theme::LIGHT.ink;
    let yellow = theme::LIGHT.b;
    let screen = ctx.content_rect();
    // placed when it opens and left there: the row under it grows with the zoom
    let at_id = egui::Id::unique("zoom-ruler-at");
    let kept = ctx.data(|d| d.get_temp::<f32>(at_id));
    let y = kept.unwrap_or_else(|| {
        let above = button.top() - 4.0 - RULER.y;
        if above >= screen.top() + 4.0 { above } else { (button.bottom() + 4.0).min(screen.bottom() - RULER.y - 4.0) }
    });
    ctx.data_mut(|d| d.insert_temp(at_id, y));
    let at = pos2(screen.right() - RULER.x - 4.0, y);
    egui::Area::new(egui::Id::unique("zoom-ruler")).order(egui::Order::Foreground).fixed_pos(at).show(ctx, |ui| {
        let (rr, resp) = ui.allocate_exact_size(RULER, Sense::click_and_drag());
        resp.widget_info(|| WidgetInfo::labeled(Role::Slider, true, name));
        let p = ui.painter();
        let body = Rect::from_min_max(pos2(rr.left() + 14.0, rr.top() + 4.0), pos2(rr.left() + 62.0, rr.bottom() - 4.0));
        p.rect_filled(body, 0.0, yellow);
        // the joints of the folding rule: two brass pins and the seams
        for f in [0.34f32, 0.67] {
            let y = body.top() + f * body.height();
            p.line_segment([pos2(body.left(), y), pos2(body.right(), y)], Stroke::new(1.0, theme::mix(yellow, ink, 0.3)));
            p.circle_filled(pos2(body.right() - 7.0, y), 2.2, theme::mix(yellow, ink, 0.5));
        }
        let (top, bot) = (body.top() + 10.0, body.bottom() - 10.0);
        let y_of = |f: f32| bot - f * (bot - top);
        let (ticks, major) = (60u32, 10u32);
        for k in 0..=ticks {
            let y = y_of(k as f32 / ticks as f32);
            let w = if k % major == 0 { 12.0 } else if k % (major / 2).max(1) == 0 { 8.0 } else { 5.0 };
            p.line_segment([pos2(body.left(), y), pos2(body.left() + w, y)], Stroke::new(0.9, ink));
        }
        for &(f, label, strong) in marks {
            let y = y_of(f);
            p.line_segment([pos2(body.left(), y), pos2(body.left() + 16.0, y)], Stroke::new(1.6, ink));
            p.text(pos2(body.left() + 19.0, y), Align2::LEFT_CENTER, label, FontId::proportional(if strong { 13.0 } else { 11.0 }), ink);
        }
        // the current point: an ink arrow outside the rule, pointing in
        let y = y_of(cur);
        p.add(Shape::convex_polygon(vec![pos2(body.left() - 1.0, y), pos2(body.left() - 12.0, y - 6.0), pos2(body.left() - 12.0, y + 6.0)], ink, Stroke::NONE));
        p.line_segment([pos2(body.left(), y), pos2(body.right(), y)], Stroke::new(1.5, ink));
        // pressing, dragging and releasing all set it; the ruler stays open
        if (resp.is_pointer_button_down_on() || resp.clicked() || resp.dragged()) && let Some(pp) = resp.interact_pointer_pos() {
            picked = Some(((bot - pp.y) / (bot - top)).clamp(0.0, 1.0));
        }
    });
    (Rect::from_min_size(at, RULER), picked)
}

/// The zoom button: a small ruler. A click opens the big ruler, which stays until a
/// click outside it; click or drag on it to choose; double-click on the button
/// returns to 100%. Near 100% the ruler clicks into place. Returns whether the zoom changed.
pub fn zoom_button(ui: &mut Ui, pal: &Pal, r: Rect, z: &mut f32, what: &str) -> bool {
    let resp = ui.interact(r, egui::Id::unique("zoom-button"), Sense::click());
    let mut open = ruler_open(ui.ctx());
    let mut changed = false;
    if resp.double_clicked() {
        *z = 1.0;
        changed = true;
        open = false;
    } else if resp.clicked() {
        open = !open;
    }
    let p = ui.painter();
    if open {
        p.rect_filled(r, 0.0, pal.b);
    } else if resp.hovered() {
        p.rect_filled(r, 0.0, pal.paper2);
    }
    let col = if open { theme::LIGHT.ink } else if resp.hovered() { pal.ink } else { pal.ink_soft };
    ruler_glyph(p, Rect::from_center_size(r.center(), vec2(10.0, 28.0)), col, zoom_frac(*z));
    if resp.has_focus() {
        focus_ring(p, pal, r);
    }
    let label = format!("Zoom of {what}: {:.0}%", *z * 100.0);
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, label.clone()));
    if !open {
        resp.on_hover_text(format!("{label}. Click for the ruler; double-click: 100% (Cmd + / Cmd -)"));
    }
    if open {
        let marks = [(0.5f32, "50"), (0.75, "75"), (1.0, "100"), (1.5, "150"), (2.0, "200"), (3.0, "300")].map(|(v, l)| (zoom_frac(v), l, v == 1.0));
        let (area, picked) = ruler(ui.ctx(), r, "Zoom ruler", zoom_frac(*z), &marks);
        if let Some(f) = picked {
            let v = zoom_of(f);
            *z = if (v - 1.0).abs() < 0.04 { 1.0 } else { v };
            changed = true;
        }
        // only a press outside the ruler (and its button) closes it, or Escape
        let outside = ui.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|q| !area.contains(q) && !r.contains(q)));
        if outside || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            open = false;
        }
    }
    set_ruler_open(ui.ctx(), open);
    changed
}

// ---- the pitch fader (the DJ turntable's, as Tonsetzer draws it) --------------------

/// Width of the pitch fader's panel.
pub const PITCH_W: f32 = 64.0;

/// The pitch fader of a DJ turntable: a dark panel with a long slot, the scale
/// on both sides (±`range_pct`, ticks every 1%), the lamp for zero (lit in the
/// deck's colour when the cap sits on it) and a wide cap that drags. `value`
/// 0..1, 0.5 = zero; the centre clicks into place. Double-click returns to zero.
pub fn pitch_fader(ui: &mut Ui, pal: &Pal, label: &str, value: &mut f32, h: f32, color: Color32, range_pct: f32) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(PITCH_W, h), Sense::click_and_drag());
    let (top, bot) = (rect.top() + 22.0, rect.bottom() - 22.0);
    let y_of = |f: f32| bot - f * (bot - top);
    let mut changed = false;
    if resp.double_clicked() {
        *value = 0.5;
        changed = true;
    } else if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked()) {
        let f = ((bot - pos.y) / (bot - top)).clamp(0.0, 1.0);
        *value = if (f - 0.5).abs() < 0.015 { 0.5 } else { f };
        changed = true;
    }
    if resp.has_focus() {
        let step = ui.input(|i| (i.key_pressed(egui::Key::ArrowUp) as i32 - i.key_pressed(egui::Key::ArrowDown) as i32) as f32);
        if step != 0.0 {
            *value = (*value + step * 0.01).clamp(0.0, 1.0);
            changed = true;
        }
    }
    let p = ui.painter();
    p.rect_filled(rect, 0.0, pal.paper2);
    p.rect_stroke(rect, 0.0, Stroke::new(1.0, pal.ink), StrokeKind::Inside);
    let cx = rect.left() + 34.0;
    // the slot
    let slot = Rect::from_min_max(pos2(cx - 3.0, top - 6.0), pos2(cx + 3.0, bot + 6.0));
    p.rect_filled(slot, 0.0, pal.paper);
    p.rect_stroke(slot, 0.0, Stroke::new(1.0, pal.ink), StrokeKind::Inside);
    // the scale: a tick per 1%, longer at 4% and 8%
    let steps = (range_pct * 2.0).round() as u32;
    for k in 0..=steps {
        let y = y_of(k as f32 / steps as f32);
        let from_zero = (k as i32 - steps as i32 / 2).unsigned_abs();
        let w = if from_zero % 8 == 0 { 12.0 } else if from_zero % 4 == 0 { 8.0 } else { 5.0 };
        p.line_segment([pos2(cx - 10.0 - w, y), pos2(cx - 10.0, y)], Stroke::new(1.0, pal.ink_soft));
    }
    let half = (range_pct as i32).max(1);
    for (f, txt, strong) in [(1.0, format!("+{half}"), false), (0.75, format!("+{}", half / 2), false), (0.5, "0".to_owned(), true), (0.25, format!("-{}", half / 2), false), (0.0, format!("-{half}"), false)] {
        p.text(pos2(cx + 10.0, y_of(f)), Align2::LEFT_CENTER, txt, FontId::proportional(if strong { 12.0 } else { 10.0 }), if strong { pal.ink } else { pal.ink_soft });
    }
    // the lamp for zero: the deck's colour when the cap sits on it
    let zero = (*value - 0.5).abs() < 0.01;
    p.circle_filled(pos2(rect.left() + 8.0, y_of(0.5)), 3.5, if zero { color } else { pal.soft_line });
    if zero {
        p.circle_stroke(pos2(rect.left() + 8.0, y_of(0.5)), 3.5, Stroke::new(1.0, pal.ink));
    }
    // the cap: ink, with the paper line through it (like the other faders) and the deck's mark
    let y = y_of(*value);
    let cap = Rect::from_center_size(pos2(cx, y), vec2(46.0, 20.0));
    p.rect_filled(cap, 0.0, pal.ink);
    p.line_segment([pos2(cap.left() + 4.0, y), pos2(cap.right() - 4.0, y)], Stroke::new(2.0, pal.paper));
    p.rect_filled(Rect::from_center_size(pos2(cx, y - 6.0), vec2(8.0, 3.0)), 0.0, color);
    if resp.has_focus() {
        focus_ring(p, pal, rect);
    }
    let v = *value as f64;
    resp.widget_info(|| WidgetInfo::slider(true, v, label));
    if crate::learn::over(ui, pal, rect) {
        return false;
    }
    changed
}

/// The tone curve: the real response of the bass and treble shelves.
pub fn tone_curve(ui: &mut Ui, pal: &Pal, bass_db: f32, treble_db: f32, size: Vec2, color: Color32) {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 0.0, pal.paper2);
    p.rect_stroke(rect, 0.0, Stroke::new(1.0, pal.ink), StrokeKind::Inside);
    let (lo, hi) = (-24.0f32, 9.0f32);
    let y_of = |db: f32| rect.bottom() - 4.0 - (db.clamp(lo, hi) - lo) / (hi - lo) * (rect.height() - 8.0);
    p.line_segment([pos2(rect.left(), y_of(0.0)), pos2(rect.right(), y_of(0.0))], Stroke::new(1.0, pal.soft_line));
    let pts: Vec<Pos2> = (0..=64)
        .map(|i| {
            let f = 30.0 * (18_000.0f64 / 30.0).powf(i as f64 / 64.0);
            pos2(rect.left() + 3.0 + (rect.width() - 6.0) * i as f32 / 64.0, y_of(tone_response_db(bass_db, treble_db, f)))
        })
        .collect();
    p.add(Shape::line(pts, Stroke::new(3.0, color)));
    resp.widget_info(|| WidgetInfo::labeled(Role::Image, true, format!("Tone curve, bass {bass_db:+.0} dB, treble {treble_db:+.0} dB")));
}

/// What the person did on the disc.
pub struct DiscOut {
    /// A seek fraction (0..1) when they clicked or finished a drag on the rim.
    pub seek: Option<f32>,
    /// Where the record is (for MIDI learn of the wheel).
    pub rect: Rect,
}

/// The loop as the disc shows it: start and end as fractions of the song, and whether it plays.
#[derive(Clone, Copy, Default)]
pub struct LoopView {
    pub a: Option<f32>,
    pub b: Option<f32>,
    pub on: bool,
}

/// A sign seen from a little above the front, like Tonsetzer's transport buttons:
/// its face, its thickness going straight down (darker), a soft shadow below and a
/// faint light along the top. `draw` paints the sign moved by an offset, in a colour.
/// With `depth` 0 (pressed, or disabled) it is flat.
pub fn solid(p: &egui::Painter, depth: f32, col: Color32, draw: impl Fn(&egui::Painter, Vec2, Color32)) {
    if depth <= 0.0 {
        draw(p, Vec2::ZERO, col);
        return;
    }
    // a dark sign's sides turn toward the paper, not toward black (they would not show)
    let dark = col.r() as u32 + col.g() as u32 + col.b() as u32 <= 3 * 90;
    for (o, a) in [(1.6f32, 22u8), (1.25, 30), (0.95, 38)] {
        draw(p, vec2(depth * 0.25, depth * o), Color32::from_black_alpha(a));
    }
    let steps = (depth * 2.0).ceil().max(1.0) as i32;
    for k in (1..=steps).rev() {
        let t = k as f32 / steps as f32;
        let side = if dark { theme::mix(col, Color32::WHITE, 0.38 - 0.16 * t) } else { theme::mix(col, Color32::BLACK, 0.18 + 0.22 * t) };
        draw(p, vec2(0.0, depth * t), side);
    }
    draw(p, vec2(0.0, -0.6), theme::mix(col, Color32::WHITE, if dark { 0.45 } else { 0.25 }));
    draw(p, Vec2::ZERO, col);
}

/// The deck face: a record. Concentric grooves and two soft sheens give it the
/// vinyl look; the song's waveform stands on it in bars around the centre
/// (the played part in the deck's colour, the rest muted); a needle marks where
/// the song is; a band on the rim marks the loop; a tick on the rim turns at
/// the song's real speed. The centre is the play/pause button, in the deck's
/// colour and in relief; with a cover, the cover is the record's label.
#[allow(clippy::too_many_arguments)]
pub fn disc(ui: &mut Ui, pal: &Pal, d: f32, color: Color32, progress: f32, angle: f32, loaded: bool, label: &str, wave: &klangfunk_core::wave::Wave, lp: LoopView, art: Option<&egui::TextureHandle>) -> DiscOut {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(d), if loaded { Sense::click_and_drag() } else { Sense::hover() });
    let c = rect.center();
    let r = d * 0.5 - 3.0;
    let has_art = art.is_some() && loaded;
    // with a cover the hub grows, so the 64 px picture is large enough to see
    let hub = r * if has_art { 0.44 } else { 0.3 };
    let frac_at = |pos: Pos2| {
        let v = pos - c;
        ((v.y.atan2(v.x) + FRAC_PI_2).rem_euclid(TAU)) / TAU
    };
    let mut out = DiscOut { seek: None, rect };
    let mut shown = progress.clamp(0.0, 1.0);
    let in_hub = |pos: Pos2| (pos - c).length() < hub + 2.0;
    if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked()) {
        if !in_hub(pos) {
            shown = frac_at(pos);
            if resp.clicked() {
                out.seek = Some(shown);
            }
        }
    }
    if resp.drag_stopped() {
        if let Some(pos) = resp.interact_pointer_pos().filter(|p| !in_hub(*p)) {
            out.seek = Some(frac_at(pos));
        }
    }
    // the part already played, in the deck's colour (darker on the light record so it still reads)
    let played = if pal.vinyl_light { theme::mix(color, Color32::BLACK, 0.45) } else { color };
    let p = ui.painter();
    p.circle_filled(c, r, pal.vinyl);
    // grooves: fine rings, a few a little stronger, with the gaps between the "tracks" left bare
    let (g0, g1) = (hub + 3.0, r - 2.5);
    let rings = (((g1 - g0) / 2.2) as usize).max(4);
    for k in 0..rings {
        if k % 17 == 16 {
            continue;
        }
        let rad = g0 + (g1 - g0) * k as f32 / rings as f32;
        let strong = k % 5 == 0;
        p.circle_stroke(c, rad, Stroke::new(0.6, if strong { pal.vinyl_groove } else { pal.vinyl_groove.gamma_multiply(0.7) }));
    }
    // the sheen: two opposite soft wedges of light, as on a record under a lamp
    let sheen = if pal.vinyl_light { Color32::from_black_alpha(14) } else { Color32::from_white_alpha(16) };
    for mid in [-0.62f32, -0.62 + std::f32::consts::PI] {
        let mut pts = vec![c];
        pts.extend((0..=10).map(|i| {
            let a = mid + (i as f32 / 10.0 - 0.5) * 0.5;
            c + vec2(a.cos(), a.sin()) * (r - 1.0)
        }));
        p.add(Shape::convex_polygon(pts, sheen, Stroke::NONE));
    }
    // the played sector, as a tint. A plain fan of triangles: egui's own polygon softens its edges, and
    // where two of them meet at a needle's point (the first and the last moments of a song) that throws
    // a beam of colour off the record
    if loaded && shown > 0.0 {
        let tint = played.gamma_multiply(if pal.vinyl_light { 0.20 } else { 0.15 });
        let n = ((shown * 96.0) as u32).max(2);
        let mut fan = egui::Mesh::default();
        fan.colored_vertex(c, tint);
        for i in 0..=n {
            let a = -FRAC_PI_2 + TAU * shown * i as f32 / n as f32;
            fan.colored_vertex(c + vec2(a.cos(), a.sin()) * (r - 1.0), tint);
            if i > 0 {
                fan.add_triangle(0, i, i + 1);
            }
        }
        p.add(Shape::mesh(fan));
    }
    // the waveform: bars standing on a ring around the hub
    if loaded && wave.total() > 0 {
        let (r0, r1) = (hub + 7.0, r - 9.0);
        let bars = klangfunk_core::wave::BARS;
        let width = (TAU * (r0 + r1) * 0.5 / bars as f32 * 1.1).clamp(0.8, 2.2);
        for i in 0..bars {
            let a = -FRAC_PI_2 + TAU * (i as f32 + 0.5) / bars as f32;
            let len = 1.5 + wave.bar(i) * (r1 - r0 - 1.5);
            let dir = vec2(a.cos(), a.sin());
            let col = if (i as f32 + 0.5) / (bars as f32) <= shown { played } else { pal.vinyl_wave };
            p.line_segment([c + dir * r0, c + dir * (r0 + len)], Stroke::new(width, col));
        }
    }
    // the loop: a band on the rim from A to B, solid while it plays
    let arc = |f0: f32, f1: f32, rad: f32| -> Vec<Pos2> {
        let n = (((f1 - f0).abs() * 90.0) as usize).max(2);
        (0..=n).map(|i| {
            let a = -FRAC_PI_2 + TAU * (f0 + (f1 - f0) * i as f32 / n as f32);
            c + vec2(a.cos(), a.sin()) * rad
        }).collect()
    };
    let loop_col = if pal.vinyl_light { theme::mix(pal.vinyl, Color32::BLACK, 0.8) } else { pal.paper };
    if let Some(a) = lp.a {
        let tick = |f: f32| {
            let a = -FRAC_PI_2 + TAU * f;
            let dir = vec2(a.cos(), a.sin());
            p.line_segment([c + dir * (r - 12.0), c + dir * (r + 2.0)], Stroke::new(3.0, pal.ink));
        };
        if let Some(b) = lp.b {
            p.add(Shape::line(arc(a, b, r - 5.0), Stroke::new(8.0, if lp.on { played } else { pal.vinyl_wave })));
            p.add(Shape::line(arc(a, b, r - 5.0), Stroke::new(1.0, loop_col)));
            tick(b);
        }
        tick(a);
    }
    // the needle: where the song is
    if loaded {
        let a = -FRAC_PI_2 + TAU * shown;
        let dir = vec2(a.cos(), a.sin());
        p.line_segment([c + dir * (hub + 2.0), c + dir * r], Stroke::new(1.5, played));
    }
    p.circle_stroke(c, r, Stroke::new(2.0, pal.ink));
    // twelve o'clock: where the song starts
    p.line_segment([pos2(c.x, c.y - r - 3.0), pos2(c.x, c.y - r + 8.0)], Stroke::new(2.0, pal.ink));
    // the tick that turns at the real speed (so the pitch is visible)
    let a = angle - FRAC_PI_2;
    let dir = vec2(a.cos(), a.sin());
    p.line_segment([c + dir * (r * 0.78), c + dir * (r + 2.0)], Stroke::new(3.0, pal.ink));
    // the label of the record: the album cover (a little dimmed), or the deck's colour
    if loaded {
        match art {
            Some(t) => {
                circle_image(p, t.id(), c, hub - 1.0);
                p.circle_filled(c, hub - 1.0, Color32::from_black_alpha(40));
            }
            None => {
                p.circle_filled(c, hub - 1.0, played);
            }
        }
    } else {
        p.circle_filled(c, hub - 1.0, pal.vinyl_groove);
    }
    p.circle_stroke(c, hub, Stroke::new(1.5, pal.vinyl_wave));
    p.circle_filled(c, 3.0, pal.vinyl);
    if resp.has_focus() {
        p.circle_stroke(c, r + 4.0, Stroke::new(2.0, pal.ink));
    }
    resp.widget_info(|| WidgetInfo::labeled(Role::Slider, loaded, label));
    out
}

/// The master spectrum as LEDs: one column per third-octave band, a segment
/// per 3 dB from -60 to 0 dB, the top two in the warning colour (near clipping),
/// and a held peak that waits a moment and then falls.
pub fn spectrum(ui: &mut Ui, pal: &Pal, bands_db: &[f32], size: Vec2) {
    const SEG_DB: f32 = 3.0;
    const FLOOR: f32 = -60.0;
    #[derive(Clone)]
    struct Smooth {
        lvl: Vec<f32>,
        hold: Vec<f32>,
        hold_t: Vec<f64>,
    }
    let n = bands_db.len();
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let id = resp.id;
    let now = ui.input(|i| i.time);
    let dt = ui.input(|i| i.stable_dt).min(0.1);
    let mut st = ui.data_mut(|d| d.get_temp::<Smooth>(id)).unwrap_or(Smooth { lvl: vec![FLOOR; n], hold: vec![FLOOR; n], hold_t: vec![0.0; n] });
    st.lvl.resize(n, FLOOR);
    st.hold.resize(n, FLOOR);
    st.hold_t.resize(n, 0.0);
    let mut moving = false;
    for i in 0..n {
        let x = bands_db[i].max(FLOOR);
        // quick to rise, slow to fall (30 dB/s)
        st.lvl[i] = if x >= st.lvl[i] { x } else { (st.lvl[i] - 30.0 * dt).max(x.max(FLOOR)) };
        if st.lvl[i] >= st.hold[i] {
            (st.hold[i], st.hold_t[i]) = (st.lvl[i], now);
        } else if now - st.hold_t[i] > 1.2 {
            st.hold[i] = (st.hold[i] - 20.0 * dt).max(st.lvl[i]);
        }
        moving |= st.lvl[i] > FLOOR + 0.1 || st.hold[i] > st.lvl[i] + 0.1;
    }
    let label_h = 14.0;
    let plot = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.max.y - label_h));
    let segs = ((0.0 - FLOOR) / SEG_DB) as usize;
    let gap = 1.5;
    let col_w = (plot.width() - gap * (n as f32 - 1.0)) / n as f32;
    let seg_h = plot.height() / segs as f32;
    let p = ui.painter();
    for i in 0..n {
        let x0 = plot.left() + i as f32 * (col_w + gap);
        for s in 0..segs {
            let db_lo = FLOOR + s as f32 * SEG_DB;
            let y1 = plot.bottom() - s as f32 * seg_h;
            let seg = Rect::from_min_max(pos2(x0, y1 - seg_h + 1.0), pos2(x0 + col_w, y1));
            let hot = db_lo >= -6.0;
            let on = st.lvl[i] > db_lo + 0.5 * SEG_DB;
            let held = st.hold[i] > db_lo && st.hold[i] <= db_lo + SEG_DB && !on;
            let col = if on { if hot { pal.signal } else { pal.ink } } else if held { pal.ink_soft } else { pal.rule };
            p.rect_filled(seg, 0.0, col);
        }
    }
    // frequency marks under the columns: 100 Hz, 1 kHz, 10 kHz
    for (txt, i) in [("100", 5usize), ("1k", 15), ("10k", 25)] {
        if i < n {
            let x = plot.left() + i as f32 * (col_w + gap) + col_w * 0.5;
            p.text(pos2(x, rect.bottom()), Align2::CENTER_BOTTOM, txt, FontId::proportional(10.0), pal.ink_soft);
        }
    }
    ui.data_mut(|d| d.insert_temp(id, st));
    if moving {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
    }
    resp.widget_info(|| WidgetInfo::labeled(Role::Image, true, "Spectrum of the main mix, from 31 hertz to 16 kilohertz"));
}

/// A round picture: a fan of triangles whose corners carry the texture's coordinates.
pub fn circle_image(p: &egui::Painter, tex: egui::TextureId, c: Pos2, r: f32) {
    let n = 48;
    let mut mesh = egui::Mesh::with_texture(tex);
    mesh.vertices.push(egui::epaint::Vertex { pos: c, uv: pos2(0.5, 0.5), color: Color32::WHITE });
    for i in 0..=n {
        let a = TAU * i as f32 / n as f32;
        let d = vec2(a.cos(), a.sin());
        mesh.vertices.push(egui::epaint::Vertex { pos: c + d * r, uv: pos2(0.5 + 0.5 * d.x, 0.5 + 0.5 * d.y), color: Color32::WHITE });
    }
    for i in 1..=n as u32 {
        mesh.add_triangle(0, i, i + 1);
    }
    p.add(Shape::mesh(mesh));
}

/// Disclosure triangle: points right when closed, down when open.
pub fn triangle(p: &egui::Painter, c: Pos2, open: bool, color: Color32) {
    let pts = if open {
        vec![c + vec2(-5.0, -3.0), c + vec2(5.0, -3.0), c + vec2(0.0, 4.0)]
    } else {
        vec![c + vec2(-3.0, -5.0), c + vec2(4.0, 0.0), c + vec2(-3.0, 5.0)]
    };
    p.add(Shape::convex_polygon(pts, color, Stroke::NONE));
}

/// A small centered label under or over a control.
pub fn caption(ui: &mut Ui, pal: &Pal, text: &str) {
    ui.add(egui::Label::new(egui::RichText::new(text.to_uppercase()).size(11.0).color(pal.ink_soft)).wrap_mode(egui::TextWrapMode::Extend));
}


/// A short horizontal slider: a thin line, a square handle, an optional fill.
/// `value` 0..1. Double-click returns to `default`.
pub fn hslider(ui: &mut Ui, pal: &Pal, label: &str, value: &mut f32, width: f32, color: Color32, default: f32) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 24.0), Sense::click_and_drag());
    let (l, r) = (rect.left() + 8.0, rect.right() - 8.0);
    let mut changed = false;
    if resp.double_clicked() {
        *value = default;
        changed = true;
    } else if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked()) {
        *value = ((pos.x - l) / (r - l)).clamp(0.0, 1.0);
        changed = true;
    }
    let step = if ui.input(|i| i.modifiers.shift) { 0.01 } else { 0.05 };
    if resp.has_focus() {
        let d = ui.input(|i| i.key_pressed(egui::Key::ArrowRight) as i32 - i.key_pressed(egui::Key::ArrowLeft) as i32);
        if d != 0 {
            *value = (*value + d as f32 * step).clamp(0.0, 1.0);
            changed = true;
        }
    }
    let x = l + (r - l) * *value;
    let y = rect.center().y;
    let p = ui.painter();
    p.line_segment([pos2(l, y), pos2(r, y)], Stroke::new(2.0, pal.soft_line));
    p.line_segment([pos2(l, y), pos2(x, y)], Stroke::new(4.0, color));
    let h = Rect::from_center_size(pos2(x, y), vec2(10.0, 18.0));
    p.rect_filled(h, 0.0, pal.ink);
    if resp.has_focus() {
        focus_ring(p, pal, h);
    }
    let v = *value;
    resp.widget_info(|| WidgetInfo::slider(true, v as f64, label));
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_zoom_ruler_maps_50_to_300_percent_logarithmically_and_round_trips() {
        assert!((zoom_of(0.0) - 0.5).abs() < 1e-5 && (zoom_of(1.0) - 3.0).abs() < 1e-4);
        for z in [0.5f32, 0.75, 1.0, 1.5, 2.0, 3.0] {
            assert!((zoom_of(zoom_frac(z)) - z).abs() < 1e-4, "{z}");
        }
        assert!(zoom_frac(1.0) > 0.3 && zoom_frac(1.0) < 0.5, "100% sits a little below the middle");
    }

    #[test]
    fn nothing_is_painted_off_the_record_at_any_moment_of_the_song() {
        let ctx = egui::Context::default();
        let wave = klangfunk_core::wave::Wave::default();
        for progress in [0.0, 1e-5, 1e-3, 0.02, 0.5, 0.7, 0.98, 0.999, 0.99999, 1.0, 1.01] {
            let mut rect = Rect::NOTHING;
            let mut out = ctx.run_ui(Default::default(), |ui| {
                let pal = theme::pal(ui.ctx());
                rect = disc(ui, &pal, 180.0, pal.a, progress, 0.3, true, "test", &wave, LoopView { a: None, b: None, on: false }, None).rect;
            });
            out.textures_delta.clear();
            for prim in ctx.tessellate(out.shapes, 1.0) {
                let egui::epaint::Primitive::Mesh(m) = prim.primitive else { continue };
                for v in &m.vertices {
                    assert!(rect.expand(6.0).contains(v.pos), "at {progress} something is painted at {:?}, the record is {rect:?}", v.pos);
                }
            }
        }
    }

    #[test]
    fn a_slow_drag_leaves_the_notch() {
        // 1 px per frame upward from the flat position (the bug: each step was snapped back)
        let (mut raw, mut shown) = (0.75f32, 0.75f32);
        for _ in 0..12 {
            (raw, shown) = knob_drag(raw, -1.0 / 80.0, 0.75, 0.02);
        }
        assert!(shown > 0.8, "still stuck at {shown}");
        // and downward
        let (mut raw, mut shown) = (0.75f32, 0.75f32);
        for _ in 0..12 {
            (raw, shown) = knob_drag(raw, 1.0 / 80.0, 0.75, 0.02);
        }
        assert!(shown < 0.7, "still stuck at {shown}");
    }

    #[test]
    fn the_notch_still_catches_a_pass_through_the_middle() {
        let (_, shown) = knob_drag(0.76, 0.005, 0.75, 0.02);
        assert_eq!(shown, 0.75);
        let (raw, shown) = knob_drag(0.0, -2.0, 0.75, 0.02);
        assert_eq!((raw, shown), (1.0, 1.0));
    }

    #[test]
    fn an_80px_drag_sweeps_the_whole_range() {
        let (mut raw, mut shown) = (0.0f32, 0.0f32);
        for _ in 0..80 {
            (raw, shown) = knob_drag(raw, -1.0 / 80.0, 0.75, 0.0);
        }
        assert!((shown - 1.0).abs() < 1e-3 && (raw - 1.0).abs() < 1e-3);
    }
}
