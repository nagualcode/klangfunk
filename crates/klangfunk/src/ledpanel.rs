//! The LED learn panel: every thing a light can show, in three columns (deck A,
//! deck B, the beat). Click one, then press the button on the controller whose
//! light should show it. The lamp beside each shows what it is doing now.

use crate::{
    app::App,
    leds::{self, DeckView},
    theme::{self, Pal},
    widgets,
};
use eframe::egui::{self, Align2, FontId, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

const COL: f32 = 270.0;
const ROW: f32 = 34.0;

/// What a click in the panel asks for.
enum Ask {
    Pick(String),
    Forget(String),
    NextValue(String),
}

fn row(ui: &mut Ui, pal: &Pal, at: Rect, id: &str, label: &str, color: egui::Color32, on: bool, waiting: bool, tag: &str, value: Option<u8>) -> Option<Ask> {
    let value_rect = Rect::from_min_max(pos2(at.right() - 38.0, at.top() + 4.0), pos2(at.right() - 4.0, at.bottom() - 4.0));
    let main = Rect::from_min_max(at.min, pos2(if value.is_some() { value_rect.left() - 4.0 } else { at.right() }, at.bottom()));
    let resp = ui.interact(main, egui::Id::unique(("led-row", id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("LED: {id}")));
    let p = ui.painter();
    if waiting {
        p.rect_filled(at, 0.0, pal.paper2);
        p.rect_stroke(at, 0.0, Stroke::new(2.0, pal.ink), StrokeKind::Inside);
    } else if resp.hovered() {
        p.rect_filled(at, 0.0, pal.paper2);
    }
    let lamp = pos2(at.left() + 14.0, at.center().y);
    p.circle_filled(lamp, 7.0, if on { color } else { pal.paper2 });
    p.circle_stroke(lamp, 7.0, Stroke::new(1.0, pal.ink));
    p.text(pos2(at.left() + 30.0, at.center().y), Align2::LEFT_CENTER, label, FontId::proportional(13.0), pal.ink);
    let tag = if waiting { "press…" } else { tag };
    p.text(pos2(main.right() - 6.0, at.center().y), Align2::RIGHT_CENTER, tag, FontId::monospace(11.0), pal.ink_soft);
    let mut ask = None;
    if let Some(v) = value {
        let r = ui.interact(value_rect, egui::Id::unique(("led-value", id)), Sense::click()).on_hover_text("The value sent to light it: on a colour LED it changes the colour");
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("LED colour: {id}")));
        let p = ui.painter();
        p.rect_stroke(value_rect, 0.0, Stroke::new(1.0, if r.hovered() { pal.ink } else { pal.soft_line }), StrokeKind::Inside);
        p.text(value_rect.center(), Align2::CENTER_CENTER, v.to_string(), FontId::monospace(11.0), pal.ink);
        if r.clicked() {
            ask = Some(Ask::NextValue(id.to_owned()));
        }
    }
    if resp.clicked() {
        ask = Some(Ask::Pick(id.to_owned()));
    }
    if resp.secondary_clicked() {
        ask = Some(Ask::Forget(id.to_owned()));
    }
    ask
}

impl App {
    pub(crate) fn led_panel_open(&mut self) {
        self.menu = None;
        self.led_panel = true;
    }

    pub(crate) fn led_panel_close(&mut self) {
        self.led_panel = false;
        self.midi.pick_led(None);
    }

    /// Sends the thread the lights again when they changed (a load button was learned or forgotten).
    pub(crate) fn refresh_leds(&mut self) {
        let Some(d) = &self.led_driver else { return };
        let want = crate::leds::with_load_lights(&self.settings.leds, &self.midi.bindings());
        if want != self.led_sent {
            d.set(want.clone());
            self.led_sent = want;
        }
    }

    /// The LEDs changed: tell the thread and save.
    pub(crate) fn leds_changed(&mut self) {
        if let Some(d) = &self.led_driver {
            d.set(crate::leds::with_load_lights(&self.settings.leds, &self.midi.bindings()));
        }
        self.save_settings();
    }

    pub(crate) fn led_panel_frame(&mut self, ctx: &egui::Context, pal: &Pal) {
        if !self.led_panel {
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(30));
        let views = match &self.engine {
            Ok(e) => [DeckView::of(&e.decks[0].params), DeckView::of(&e.decks[1].params)],
            Err(_) => Default::default(),
        };
        let beats = self.led_driver.as_ref().map(|d| d.beats()).unwrap_or_default();
        let ms = (ctx.input(|i| i.time) * 1000.0) as u64;
        let waiting = self.midi.picking_led();
        let all = leds::lights();
        let mut ask = None;
        let (mut preset, mut clear, mut done) = (false, false, false);
        let w = COL * 3.0 + 40.0;
        egui::Area::new(egui::Id::unique("led-panel")).order(egui::Order::Foreground).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
            egui::Frame::NONE.fill(pal.paper).stroke(Stroke::new(2.0, pal.ink)).inner_margin(14.0).show(ui, |ui| {
                ui.set_width(w);
                ui.label(egui::RichText::new("Controller lights").font(theme::title_font(20.0)));
                let hint = if self.midi_port.is_none() {
                    "No controller connected: pick it in the KlangFunk menu."
                } else if waiting.is_some() {
                    "Now press the button on the controller whose light should show this."
                } else {
                    "Click what a light should show, then press its button on the controller. Right-click forgets."
                };
                ui.label(egui::RichText::new(hint).size(12.0).color(pal.ink_soft));
                ui.add_space(6.0);
                let rows = 7.0;
                let (area, _) = ui.allocate_exact_size(vec2(w, 22.0 + rows * ROW), Sense::hover());
                for (col, (title, prefix, color)) in [("Deck A", "d0.", pal.a), ("Deck B", "d1.", pal.b), ("Beat, from the main mix", "beat.", pal.signal)].into_iter().enumerate() {
                    let x = area.left() + col as f32 * (COL + 20.0);
                    ui.painter().text(pos2(x + 4.0, area.top() + 8.0), Align2::LEFT_CENTER, title.to_uppercase(), FontId::proportional(11.0), pal.ink_soft);
                    for (i, (id, label)) in all.iter().filter(|(id, _)| id.starts_with(prefix)).enumerate() {
                        let at = Rect::from_min_size(pos2(x, area.top() + 22.0 + i as f32 * ROW), vec2(COL, ROW - 2.0));
                        let mine: Vec<&leds::Led> = self.settings.leds.iter().filter(|l| &l.light == id).collect();
                        let tag = mine.iter().map(|l| format!("{}·{}", l.key.ch + 1, l.key.tag().replace(' ', ""))).collect::<Vec<_>>().join(" ");
                        let on = leds::lit(id, &views, beats, ms);
                        if let Some(a) = row(ui, pal, at, id, label.trim_start_matches("Beat: "), color, on, waiting.as_deref() == Some(id), &tag, mine.first().map(|l| l.value)) {
                            ask = Some(a);
                        }
                    }
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    preset = widgets::caps_button(ui, pal, "Hercules Starlight preset", false, pal.ink, true).clicked();
                    clear = widgets::caps_button(ui, pal, "Clear all", false, pal.ink, !self.settings.leds.is_empty()).clicked();
                    done = widgets::caps_button(ui, pal, "Done", true, pal.ink, true).clicked();
                });
            });
        });
        match ask {
            Some(Ask::Pick(id)) => self.midi.pick_led(Some(id)),
            Some(Ask::Forget(id)) => {
                leds::forget(&mut self.settings.leds, &id);
                self.midi.pick_led(None);
                self.leds_changed();
            }
            Some(Ask::NextValue(id)) => {
                for l in self.settings.leds.iter_mut().filter(|l| l.light == id) {
                    let i = leds::VALUES.iter().position(|v| *v == l.value).map_or(0, |i| (i + 1) % leds::VALUES.len());
                    l.value = leds::VALUES[i];
                }
                self.leds_changed();
                if let Some(d) = &self.led_driver {
                    d.flash(&id);
                }
            }
            None => {}
        }
        if preset {
            self.settings.leds = leds::starlight();
            self.leds_changed();
        }
        if clear {
            self.settings.leds.clear();
            self.leds_changed();
        }
        if done || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.led_panel_close();
        }
    }
}
