//! MIDI learn, in the way Tonsetzer does it (Ableton's): turned on, every control a controller
//! can move is washed; click one, move something on the controller, and that moves it. The bar
//! at the top has DONE (keep), CANCEL (forget what was learned now) and UNASSIGN ALL. To
//! forget one assignment, right-click its control (or click it, then FORGET or Delete).
//! Esc cancels. While it is on, the controls themselves do not move.

use crate::{
    app::App,
    midi::{self, Binding},
    theme::Pal,
};
use eframe::egui::{self, Align2, FontId, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use std::cell::RefCell;

#[derive(Clone, Default)]
struct State {
    selected: Option<String>,
    /// The control the MIDI thread is waiting to bind (it follows `selected`).
    armed: Option<String>,
    /// What was assigned when the mode began (CANCEL goes back to it).
    snapshot: Vec<Binding>,
    /// The assignments now (refreshed each frame).
    now: Vec<Binding>,
    /// A control was right-clicked: forget its assignment.
    forget: Option<String>,
}

thread_local! {
    static LEARN: RefCell<Option<State>> = const { RefCell::new(None) };
    static TAG: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// A control was bound: the next one can be chosen (the mode stays on until DONE).
pub fn learned() {
    LEARN.with(|l| {
        if let Some(s) = l.borrow_mut().as_mut() {
            s.selected = None;
            s.armed = None;
        }
    });
}

pub fn active() -> bool {
    LEARN.with(|l| l.borrow().is_some())
}

/// The next control widget drawn is this one (it calls `over`).
pub fn tag(id: &str) {
    TAG.with(|t| *t.borrow_mut() = Some(id.to_owned()));
}

pub fn untag() {
    TAG.with(|t| *t.borrow_mut() = None);
}

/// Runs `f` (which draws one control) as the control `id`.
pub fn with<R>(id: &str, f: impl FnOnce() -> R) -> R {
    tag(id);
    let r = f();
    untag();
    r
}

/// Called by a control widget with its rect: in learn mode draws the wash and takes the click.
/// True while the mode is on (the widget's own change must be ignored).
pub fn over(ui: &mut Ui, pal: &Pal, rect: Rect) -> bool {
    let Some(id) = TAG.with(|t| t.borrow_mut().take()) else { return false };
    control(ui, pal, rect, &id)
}

pub fn control(ui: &mut Ui, pal: &Pal, rect: Rect, id: &str) -> bool {
    let Some(st) = LEARN.with(|l| l.borrow().clone()) else { return false };
    let key = ui.make_persistent_id(("learn", id));
    let resp = ui.interact(rect, key, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let chosen = st.selected.as_deref() == Some(id);
    let assigned = st.now.iter().find(|b| b.control == id);
    let p = ui.painter();
    let (fill, stroke) = if chosen {
        (pal.ink.gamma_multiply(0.30), Stroke::new(3.0, pal.ink))
    } else if assigned.is_some() {
        (pal.ink.gamma_multiply(0.18), Stroke::new(1.5, pal.ink))
    } else {
        (pal.ink.gamma_multiply(0.14), Stroke::new(1.0, pal.ink_soft))
    };
    p.rect_filled(rect, 0.0, fill);
    p.rect_stroke(rect, 0.0, stroke, StrokeKind::Inside);
    if let Some(b) = assigned {
        let t = p.layout_no_wrap(b.tag(), FontId::proportional(10.5), pal.paper);
        let tag = Rect::from_min_size(rect.left_top(), t.size() + vec2(8.0, 4.0));
        p.rect_filled(tag, 0.0, pal.ink);
        p.galley(tag.min + vec2(4.0, 2.0), t, pal.paper);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("MIDI learn: {}", midi::label_of(id))));
    if resp.clicked() || resp.secondary_clicked() {
        LEARN.with(|l| {
            if let Some(s) = l.borrow_mut().as_mut() {
                if resp.secondary_clicked() {
                    s.forget = Some(id.to_owned());
                    s.selected = None;
                } else {
                    s.selected = Some(id.to_owned());
                }
            }
        });
    }
    true
}

impl App {
    pub(crate) fn learn_toggle(&mut self) {
        if active() {
            self.learn_finish(true);
        } else {
            let now = self.midi.bindings();
            LEARN.with(|l| *l.borrow_mut() = Some(State { selected: None, armed: None, snapshot: now.clone(), now, forget: None }));
            self.menu = None;
        }
    }

    fn learn_finish(&mut self, keep: bool) {
        let Some(st) = LEARN.with(|l| l.borrow_mut().take()) else { return };
        self.midi.learn(None);
        if !keep {
            self.midi.set_bindings(st.snapshot);
        }
        self.settings.midi_map = self.midi.bindings();
        self.save_settings();
        self.status = if keep { format!("MIDI learn: {} controls on the controller.", self.settings.midi_map.len()) } else { "MIDI learn cancelled.".into() };
    }

    /// Once per frame: keeps the learn mode and the MIDI thread in step, and draws the bar.
    pub(crate) fn learn_frame(&mut self, ctx: &egui::Context, pal: &Pal) {
        if !active() {
            return;
        }
        // the chosen control is the one the next message goes to
        let sel = LEARN.with(|l| l.borrow().as_ref().and_then(|s| s.selected.clone()));
        let now = self.midi.bindings();
        LEARN.with(|l| {
            if let Some(s) = l.borrow_mut().as_mut() {
                s.now = now;
            }
        });
        // the controller always waits for the chosen control, however many were learned before it
        let armed = LEARN.with(|l| l.borrow().as_ref().and_then(|s| s.armed.clone()));
        if sel != armed {
            self.midi.learn(sel.clone());
            LEARN.with(|l| {
                if let Some(s) = l.borrow_mut().as_mut() {
                    s.armed = sel.clone();
                }
            });
        }
        let forget = LEARN.with(|l| l.borrow_mut().as_mut().and_then(|s| s.forget.take()));
        if let Some(c) = forget {
            self.midi.forget(&c);
            ctx.request_repaint();
        }
        let assigned = sel.as_ref().is_some_and(|c| self.midi.bindings().iter().any(|b| &b.control == c));
        let screen = ctx.content_rect();
        let w = 760.0f32.min(screen.width() - 32.0);
        let r = Rect::from_min_size(pos2(screen.right() - w - 16.0, screen.top() + 52.0), vec2(w, 40.0));
        let mut action = 0; // 1 done, 2 cancel, 3 unassign all, 4 forget the chosen one
        egui::Area::new(egui::Id::unique("midi-learn-bar")).order(egui::Order::Foreground).fixed_pos(r.min).show(ctx, |ui| {
            let (rr, _) = ui.allocate_exact_size(vec2(w, 40.0), Sense::hover());
            let p = ui.painter();
            p.rect_filled(rr, 0.0, pal.ink);
            let hint = match &sel {
                None => "MIDI LEARN · click a control, move something. Hold a button for a combination. Right-click forgets".to_owned(),
                Some(id) => format!("{} · move a knob or press a button on the controller", midi::label_of(id)),
            };
            let last = self.midi.last.lock().map(|l| l.clone()).unwrap_or_default();
            let hint = if last.is_empty() { hint } else { format!("{hint}   ({last})") };
            p.text(pos2(rr.left() + 12.0, rr.center().y), Align2::LEFT_CENTER, crate::widgets::clip(p, &hint, 11.0, w - if assigned { 370.0 } else { 290.0 }), FontId::proportional(11.0), pal.paper);
            let mut x = rr.right() - 6.0;
            for (label, what, bw) in [("DONE", 1, 60.0), ("UNASSIGN ALL", 3, 104.0), ("CANCEL", 2, 70.0), ("FORGET", 4, 70.0)] {
                if what == 4 && !assigned {
                    continue;
                }
                let b = Rect::from_min_size(pos2(x - bw, rr.top() + 6.0), vec2(bw, 28.0));
                x -= bw + 6.0;
                let resp = ui.interact(b, egui::Id::unique(("learn-btn", what)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
                let solid = what == 1 || resp.hovered();
                if solid {
                    p.rect_filled(b, 0.0, pal.paper);
                } else {
                    p.rect_stroke(b, 0.0, Stroke::new(1.0, pal.paper), StrokeKind::Inside);
                }
                p.text(b.center(), Align2::CENTER_CENTER, label, FontId::proportional(11.0), if solid { pal.ink } else { pal.paper });
                if resp.clicked() {
                    action = what;
                }
            }
        });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            action = 2;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace)) {
            action = 4;
        }
        match action {
            1 => self.learn_finish(true),
            2 => self.learn_finish(false),
            3 => self.midi.set_bindings(vec![]),
            4 => {
                if let Some(sel) = &sel {
                    self.midi.forget(sel);
                    learned(); // nothing waits any more
                    self.midi.learn(None);
                }
            }
            _ => {}
        }
    }
}
