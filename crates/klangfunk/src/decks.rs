//! The two decks and the middle: what you mix with.

use crate::{
    engine::DeckHandle,
    theme::{self, Pal},
    widgets::{self},
};
use klangfunk_core::{
    SOURCE_RATE,
    deck::{LOOP_CLEAR, LOOP_SET_A, LOOP_SET_B, LOOP_TOGGLE, NO_LOOP, PITCH_RANGE},
    dsp::{volume_db_to_fader, volume_fader_to_gain, volume_gain_to_fader, eq_db_to_fader, eq_fader_to_db},
    mixer::MixerParams,
};
use eframe::egui::{self, RichText, Ui, vec2};
use std::{f32::consts::TAU, sync::atomic::Ordering::Relaxed};

fn fmt_time(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// What the person did on a deck that the deck cannot do by itself.
pub struct DeckOut {
    /// Where the shape before the name is (it opens the deck's menu), and whether it was clicked.
    pub mark: egui::Rect,
    pub menu: bool,
    /// PLAY on an empty deck: put the selected song on it.
    pub load: bool,
}

/// The record's rotation, kept from frame to frame.
#[derive(Clone, Copy, Default)]
struct Spin {
    angle: f32,
    /// The song frame shown last, and when it last changed.
    at: u64,
    moved: f64,
}

impl Spin {
    /// Turns as long as the song moves, `step` further. PLAY alone is not enough: a song that has not
    /// arrived yet, or with no sound card to play it, stands still, and so does the record.
    fn turn(&mut self, at: u64, now: f64, playing: bool, step: f32) -> f32 {
        if at != self.at {
            (self.at, self.moved) = (at, now);
        }
        // (the position moves once per audio block, less often than the screen on some cards)
        if playing && now - self.moved < 0.25 {
            self.angle = (self.angle + step).rem_euclid(TAU);
        }
        self.angle
    }
}

/// One deck. `name` is the account's own name; `coming_back` says that the connection is
/// on its way back by itself.
#[allow(clippy::too_many_arguments)]
pub fn deck(ui: &mut Ui, pal: &Pal, d: &mut DeckHandle, name: Option<&str>, coming_back: bool, menu_open: bool, art: Option<&egui::TextureHandle>, library: Option<bool>) -> DeckOut {
    let slot = d.slot;
    let color = theme::account_color(pal, slot);
    let p = d.params.clone();
    let mut res = DeckOut { mark: egui::Rect::NOTHING, menu: false, load: false };

    // deck B mirrors deck A: its shape is at the right edge, then the name reading leftwards
    let layout = if slot == 0 { egui::Layout::left_to_right(egui::Align::Center) } else { egui::Layout::right_to_left(egui::Align::Center) };
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 34.0), layout, |ui| {
        // the shape is the deck's account menu; the name is there only while the account is connected
        (res.mark, res.menu) = crate::menus::mark_button(ui, pal, slot, menu_open);
        match name {
            Some(n) => ui.label(RichText::new(n).font(theme::title_font(20.0))),
            None => ui.label(RichText::new(if coming_back { "Connecting…" } else { "Not connected" }).font(theme::title_font(20.0)).color(pal.ink_soft)),
        };
        // when only one of the two connections is missing, say which
        let missing = match (d.online(), library) {
            (true, Some(false)) => Some("library not signed in"),
            (false, Some(true)) if !coming_back => Some("player not connected"),
            _ => None,
        };
        if let Some(m) = missing {
            ui.label(RichText::new(m).size(11.0).color(pal.ink_soft));
        }
    });

    let loaded = !d.empty();
    let dur = d.info().duration_secs.get() as f64;
    // inside a loop (or reversed) what is heard is not the song's own playhead: show what is heard
    let heard = p.heard.load(Relaxed);
    let frames = if heard != NO_LOOP { heard } else { d.position.frames() };
    let pos = frames as f64 / SOURCE_RATE as f64;
    // a song never ends on its very last frame (and the length Spotify gives is rounded): once over, it shows its whole length
    let pos = if p.over.load(Relaxed) && (dur - pos).abs() < 2.0 { dur } else { pos };
    let playing = p.play.load(Relaxed);
    let pitch = p.pitch.get();

    // the notch turns at the song's real speed, so the pitch is visible (and backwards under a reverse)
    let id = ui.make_persistent_id(("deck-angle", slot));
    let (now, dt) = ui.input(|i| (i.time, i.stable_dt.min(0.1)));
    let speed = if p.rev.load(Relaxed) { -1.0 - pitch } else { 1.0 + pitch };
    let angle = ui.ctx().data_mut(|m| m.get_temp_mut_or_default::<Spin>(id).turn(frames, now, playing && loaded, dt * speed * TAU * 0.5556));

    let h_ctrl = (ui.available_height() - 10.0).clamp(150.0, 330.0);
    let sections = if slot == 0 { ["disc", "pitch", "tone", "vol"] } else { ["vol", "tone", "pitch", "disc"] };
    // columns: pitch 44, tone (two knobs), volume 44, and 3 gaps of 14
    const KNOB: f32 = 52.0;
    let tone_w = 2.0 * KNOB + 8.0;
    let controls_w = widgets::PITCH_W + tone_w + 44.0 + 3.0 * 14.0;
    // both decks get the same disc: what is left of the width after the three
    // control columns, and what fits in the height above the buttons under it
    let disc_w = (ui.available_width() - controls_w - 6.0).min(ui.available_height() - 196.0).clamp(120.0, 260.0);
    // the disc stays on the outer edge; the mixing controls gather at the centre
    let gap = (ui.available_width() - disc_w.max(200.0) - controls_w).max(0.0);
    let d_id = |c: &str| format!("d{slot}.{c}");
    let mut unload = false;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        for s in sections {
            match s {
                "disc" => {
                    if slot == 1 {
                        ui.add_space(gap);
                    }
                    ui.vertical(|ui| {
                        ui.set_width(disc_w.max(200.0));
                        let progress = if dur > 0.0 { (pos / dur) as f32 } else { 0.0 };
                        let label = format!("Deck {} position and play", if slot == 0 { "A" } else { "B" });
                        let total = (dur * SOURCE_RATE as f64) as f32;
                        let frac = |f: u64| (f != NO_LOOP && total > 0.0).then(|| (f as f32 / total).clamp(0.0, 1.0));
                        let lv = widgets::LoopView { a: frac(p.loop_a.load(Relaxed)), b: frac(p.loop_b.load(Relaxed)), on: p.loop_on.load(Relaxed) };
                        let out = ui.vertical_centered(|ui| widgets::disc(ui, pal, disc_w, color, progress, angle, loaded, &label, &d.wave, lv, art)).inner;
                        crate::learn::control(ui, pal, out.rect, &d_id("wheel"));
                        // a dot in the middle of the disc: orange while the Spotify song is still coming into memory, green once all of it is
                        if let Some(done) = d.download_state() {
                            let c = if done { egui::Color32::from_rgb(46, 160, 80) } else { egui::Color32::from_rgb(235, 140, 30) };
                            ui.painter().circle_filled(out.rect.center(), 3.0, c);
                        }
                        if !crate::learn::active() {
                            if let Some(f) = out.seek {
                                d.seek(f as f64 * dur);
                            }
                        }
                        ui.add_space(2.0);
                        let w = ui.available_width();
                        let title = if d.title.is_empty() { "Empty deck".to_owned() } else { d.title.clone() };
                        ui.label(RichText::new(widgets::clip(ui.painter(), &title, 15.0, w)).size(15.0).strong().color(if d.title.is_empty() { pal.ink_soft } else { pal.ink }));
                        // the artist, or in its place what the deck is waiting for (nothing else moves on the screen)
                        let (line, color2) = if let Some(t) = &d.pending {
                            let why = if d.online() { "Next" } else { "When Spotify is back" };
                            (format!("{why}: {}", t.title), pal.signal_text)
                        } else if playing && p.waiting.load(Relaxed) {
                            ("Waiting for the song to arrive…".to_owned(), pal.signal_text)
                        } else if d.artist.is_empty() && !d.title.is_empty() {
                            ("Local file".to_owned(), pal.ink_soft)
                        } else {
                            (d.artist.clone(), pal.ink_soft)
                        };
                        ui.label(RichText::new(widgets::clip(ui.painter(), &line, 13.0, w)).color(color2));
                        ui.label(RichText::new(format!("{} / {}", fmt_time(pos), fmt_time(dur))).monospace().color(pal.ink_soft));
                        // the two big buttons, like a CDJ's: CUE (stop, back to the start) and PLAY / PAUSE
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if crate::learn::with(&d_id("start"), || widgets::transport_button(ui, pal, widgets::Transport::Cue, color, loaded)).clicked() {
                                p.play.store(false, Relaxed);
                                d.seek(0.0);
                            }
                            // on an empty deck PLAY is a load button too
                            let play = if loaded { widgets::Transport::Play { playing } } else { widgets::Transport::Load };
                            if crate::learn::with(&d_id("play"), || widgets::transport_button(ui, pal, play, color, true)).clicked() {
                                if loaded {
                                    d.play_pause();
                                } else {
                                    res.load = true;
                                }
                            }
                        });
                        let (a_set, b_set) = (lv.a.is_some(), lv.b.is_some());
                        // loop: A and B mark the start and end of what is heard; LOOP plays it; CLR forgets it
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            let lc = |ui: &mut Ui, label: &str, id: &str, on: bool, enabled: bool, cmd: u32| {
                                if crate::learn::with(&d_id(id), || widgets::caps_button_w(ui, pal, label, on, color, enabled, 4.5)).clicked() {
                                    p.loop_cmd.store(cmd, Relaxed);
                                }
                            };
                            let li = |ui: &mut Ui, icon: widgets::Icon, tip: &str, id: &str, on: bool, enabled: bool, cmd: u32| {
                                if crate::learn::with(&d_id(id), || widgets::icon_button(ui, pal, icon, tip, on, color, enabled)).clicked() {
                                    p.loop_cmd.store(cmd, Relaxed);
                                }
                            };
                            lc(ui, "A", "loop_a", a_set, loaded && playing, LOOP_SET_A);
                            lc(ui, "B", "loop_b", b_set, loaded && a_set, LOOP_SET_B);
                            li(ui, widgets::Icon::Loop, "Loop between A and B", "loop_on", lv.on, a_set && b_set, LOOP_TOGGLE);
                            li(ui, widgets::Icon::Clear, "Forget the loop", "loop_clear", false, a_set, LOOP_CLEAR);
                            let rev = p.rev.load(Relaxed);
                            if crate::learn::with(&d_id("rev"), || widgets::icon_button(ui, pal, widgets::Icon::Reverse, "Play backwards", rev, color, loaded)).clicked() {
                                p.rev.store(!rev, Relaxed);
                            }
                            // takes the song off the deck (or the one it is waiting for); not while it plays
                            if crate::learn::with(&d_id("unload"), || widgets::icon_button(ui, pal, widgets::Icon::Eject, "Take the song off the deck (not while it plays)", false, color, (loaded || d.pending.is_some()) && !playing)).clicked() {
                                unload = true;
                            }
                        });
                        if d.info().failed.load(Relaxed) {
                            ui.label(RichText::new("Could not open this song").color(pal.signal_text));
                        }
                    });
                    if slot == 0 {
                        ui.add_space(gap);
                    }
                }
                "pitch" => {
                    ui.vertical(|ui| {
                        widgets::caption(ui, pal, "Pitch");
                        let mut v = (pitch / PITCH_RANGE + 1.0) * 0.5;
                        if crate::learn::with(&d_id("pitch"), || widgets::pitch_fader(ui, pal, "Pitch", &mut v, h_ctrl - 50.0, color, PITCH_RANGE * 100.0)) {
                            p.pitch.set((v * 2.0 - 1.0) * PITCH_RANGE);
                        }
                        ui.label(RichText::new(format!("{:+.1}%", p.pitch.get() * 100.0)).monospace());
                    });
                }
                "tone" => {
                    ui.vertical(|ui| {
                        ui.set_width(tone_w);
                        ui.spacing_mut().item_spacing.y = 4.0;
                        widgets::caption(ui, pal, "Tone");
                        widgets::tone_curve(ui, pal, p.bass_db.get(), p.treble_db.get(), vec2(tone_w, 70.0), color);
                        ui.add_space(6.0);
                        // bass and treble are knobs: noon is flat, fully left kills the band
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            for (name, id, get) in [("Bass", "bass", &p.bass_db), ("Treble", "treble", &p.treble_db)] {
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.set_width(KNOB);
                                    widgets::caption(ui, pal, name);
                                    let mut t = eq_db_to_fader(get.get());
                                    if crate::learn::with(&d_id(id), || widgets::knob(ui, pal, name, &mut t, KNOB, color, 0.5, 0.5, 0.02)) {
                                        get.set(eq_fader_to_db(t));
                                    }
                                    let db = get.get();
                                    ui.label(RichText::new(if db <= -59.0 { "KILL".into() } else { format!("{db:+.0}") }).monospace().size(11.0));
                                });
                            }
                        });
                    });
                }
                _ => {
                    ui.vertical(|ui| {
                        widgets::caption(ui, pal, "Volume");
                        // the middle is unity; above it is headroom (+12 dB at the top) for songs mastered very quietly
                        let mut f = volume_gain_to_fader(p.volume.get());
                        let ticks: Vec<f32> = [12.0, 6.0, 0.0, -6.0, -12.0, -24.0, -48.0].iter().map(|db| volume_db_to_fader(*db)).collect();
                        if crate::learn::with(&d_id("volume"), || widgets::vfader(ui, pal, "Volume", &mut f, h_ctrl - 50.0, color, Some(p.peak.get().min(1.0)), &ticks, Some(0.5), 0.5)) {
                            p.volume.set(volume_fader_to_gain(if (f - 0.5).abs() < 0.012 { 0.5 } else { f }));
                        }
                        let db = if p.volume.get() <= 1e-4 { "-inf".to_owned() } else { format!("{:+.0} dB", 20.0 * p.volume.get().log10()) };
                        ui.label(RichText::new(db).monospace().size(11.0));
                    });
                }
            }
        }
    });
    if unload {
        let _ = d.unload();
    }
    res
}

/// The middle: the master spectrum, the headphone volume and the one crossfader,
/// with each deck's headphone button at its end of the rail. `device` is what plays the mix; `None`: nothing does.
#[allow(clippy::too_many_arguments)]
pub fn center(ui: &mut Ui, pal: &Pal, m: &MixerParams, decks: [&std::sync::Arc<klangfunk_core::deck::DeckParams>; 2], underruns: u32, device: Option<&str>, cue_ready: bool, cpu: f32, audio_load: f32) {
    ui.vertical_centered(|ui| {
        // post-mixer, so what you see is what leaves: every band's level along the whole spectrum
        let bands: Vec<f32> = m.bands.iter().map(|b| b.get()).collect();
        let h = (ui.available_height() - 290.0).clamp(70.0, 190.0);
        widgets::spectrum(ui, pal, &bands, vec2(ui.available_width().min(300.0), h));
        ui.add_space(8.0);
        widgets::caption(ui, pal, "Phones");
        let mut t = (m.cue_db.get() + 40.0) / 46.0;
        let neutral = 34.0 / 46.0;
        if crate::learn::with("mixer.phones", || widgets::knob(ui, pal, "Headphone volume", &mut t, 56.0, if cue_ready { pal.ink } else { pal.soft_line }, neutral, neutral, 0.02)) {
            m.cue_db.set(if t == neutral { -6.0 } else { t * 46.0 - 40.0 });
        }
        ui.label(RichText::new(format!("{:+.0} dB", m.cue_db.get())).monospace().size(11.0));
        ui.add_space(2.0);
        let mut x = m.crossfader.get();
        let total = ui.available_width().min(340.0);
        let side = 44.0;
        let (row, _) = ui.allocate_exact_size(vec2(total, 120.0), egui::Sense::hover());
        let mid = egui::Rect::from_min_max(egui::pos2(row.left() + side, row.top()), egui::pos2(row.right() - side, row.bottom()));
        let gains = m.curve().gains(x);
        if ui.scope_builder(egui::UiBuilder::new().max_rect(mid), |ui| crate::learn::with("mixer.crossfader", || widgets::crossfader(ui, pal, &mut x, gains, mid.width()))).inner {
            m.crossfader.set(x);
        }
        // the headphone buttons sit at the two ends of the rail (its height is 26 above the bottom)
        let rail_y = row.bottom() - 26.0;
        for (slot, params) in decks.into_iter().enumerate() {
            let cx = if slot == 0 { row.left() + side * 0.5 } else { row.right() - side * 0.5 };
            let rect = egui::Rect::from_center_size(egui::pos2(cx, rail_y), vec2(36.0, 28.0));
            let on = params.cue.load(Relaxed);
            let color = theme::account_color(pal, slot);
            if ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| crate::learn::with(&format!("d{slot}.cue"), || widgets::phones_button(ui, pal, on, color, cue_ready))).inner.clicked() {
                params.cue.store(!on, Relaxed);
            }
        }
        widgets::caption(ui, pal, "Crossfader");
        match device {
            Some("") => {}
            Some(d) => _ = ui.label(RichText::new(d).size(11.0).color(pal.ink_soft)),
            // (the status line says why)
            None => _ = ui.label(RichText::new("No sound: looking for the card…").size(12.0).color(pal.signal_text)),
        }
        // small and quiet: the app's CPU, and how full the audio blocks are (near 100 % is when it drops out)
        ui.label(RichText::new(format!("CPU {:.0}% · audio {:.0}%", cpu, audio_load * 100.0)).size(10.0).color(if audio_load > 0.7 { pal.signal_text } else { pal.ink_soft }));
        if underruns > 0 {
            ui.label(RichText::new(format!("{underruns} buffer gap{}", if underruns == 1 { "" } else { "s" })).size(11.0).color(pal.signal_text));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_record_turns_only_while_the_song_moves() {
        let mut s = Spin::default();
        let (mut now, mut at) = (10.0, 1000);
        let mut run = |s: &mut Spin, secs: f64, moves: bool, playing: bool, step: f32| {
            let before = s.angle;
            for _ in 0..(secs * 30.0) as usize {
                now += 1.0 / 30.0;
                at += if moves { 1470 } else { 0 };
                s.turn(at, now, playing, step);
            }
            s.angle - before
        };
        assert!(run(&mut s, 0.5, true, true, 0.1) > 1.0, "playing");
        run(&mut s, 0.3, false, true, 0.1);
        assert_eq!(run(&mut s, 5.0, false, true, 0.1), 0.0, "PLAY is on but the song does not move: it ended, or has not arrived");
        assert_eq!(run(&mut s, 1.0, true, false, 0.1), 0.0, "a seek while paused does not turn it");
        assert!(run(&mut s, 0.5, true, true, -0.1).abs() > 1.0, "and it turns back under a reverse");
    }
}
