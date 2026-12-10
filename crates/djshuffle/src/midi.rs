//! MIDI: a controller moves the decks and the mixer. Works through `midir`
//! (CoreMIDI on the Mac, ALSA on Linux). The controller's messages are applied
//! on the MIDI thread, straight to the same atomics the screen controls use, so
//! the response does not wait for a frame. Learning is as in Ableton: choose a
//! control (see `learn.rs`), move something on the controller.

use djcore::{
    deck::{DeckParams, LOOP_CLEAR, LOOP_SET_A, LOOP_SET_B, LOOP_TOGGLE, PITCH_RANGE},
    dsp::{eq_fader_to_db, volume_fader_to_gain},
    mixer::MixerParams,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::Ordering::Relaxed,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Cc,
    Note,
}

/// One learned control: the message that moves it and what it moves.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    /// See `controls()`: "d0.pitch", "mixer.crossfader", …
    pub control: String,
    pub kind: Kind,
    /// MIDI channel 0..15.
    pub ch: u8,
    /// CC or note number.
    pub num: u8,
    /// A button held while this one is used (a "shift"): the combination.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modifier: Option<Key>,
}

/// One message of a controller, without its value: which knob or button it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Key {
    pub kind: Kind,
    pub ch: u8,
    pub num: u8,
}

impl Key {
    pub fn tag(&self) -> String {
        match self.kind {
            Kind::Cc => format!("CC {}", self.num),
            Kind::Note => format!("N {}", self.num),
        }
    }
}

impl Binding {
    pub fn key(&self) -> Key {
        Key { kind: self.kind, ch: self.ch, num: self.num }
    }

    /// "CC 21", or "N 36 + CC 21" when a button must be held with it.
    pub fn tag(&self) -> String {
        match &self.modifier {
            Some(m) => format!("{} + {}", m.tag(), self.key().tag()),
            None => self.key().tag(),
        }
    }
}

/// What the interface has to do that the audio atomics cannot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Go back to the start of the song on deck `slot`.
    Start(usize),
    /// A control was just learned.
    Learned,
}

/// Every control a controller can move: (id, label), in the order of the menu.
pub fn controls() -> Vec<(String, String)> {
    let mut v = Vec::new();
    for (slot, name) in ["A", "B"].into_iter().enumerate() {
        for (id, label) in [
            ("pitch", "Pitch"),
            ("bass", "Bass"),
            ("treble", "Treble"),
            ("volume", "Volume"),
            ("play", "Play"),
            ("cue", "Headphones"),
            ("rev", "Rev"),
            ("loop_a", "Loop A"),
            ("loop_b", "Loop B"),
            ("loop_on", "Loop on/off"),
            ("loop_clear", "Clear loop"),
            ("start", "Cue"),
        ] {
            v.push((format!("d{slot}.{id}"), format!("Deck {name} {label}")));
        }
    }
    v.push(("mixer.crossfader".into(), "Crossfader".into()));
    v.push(("mixer.phones".into(), "Headphone volume".into()));
    v
}

pub fn label_of(id: &str) -> String {
    controls().into_iter().find(|(i, _)| i == id).map(|(_, l)| l).unwrap_or_else(|| id.to_owned())
}

/// A knob or fader (follows the controller's value) as opposed to a button (acts on a press).
fn is_button(id: &str) -> bool {
    matches!(id.split_once('.').map(|(_, c)| c), Some("play" | "cue" | "rev" | "loop_a" | "loop_b" | "loop_on" | "loop_clear" | "start"))
}

pub struct Shared {
    pub bindings: Mutex<Vec<Binding>>,
    /// The control waiting for the next message.
    pub learning: Mutex<Option<String>>,
    pub events: Mutex<Vec<Event>>,
    /// The last message that came in, for the menu ("CC 21 · channel 1").
    pub last: Mutex<String>,
    decks: [Arc<DeckParams>; 2],
    mixer: Arc<MixerParams>,
    held: Mutex<HashSet<(u8, u8, u8)>>,
    /// The buttons held down right now, oldest first (they are the "shift" of a combination).
    down: Mutex<Vec<Key>>,
    ctx: Mutex<Option<eframe::egui::Context>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    pub fn new(decks: [Arc<DeckParams>; 2], mixer: Arc<MixerParams>) -> Arc<Self> {
        Arc::new(Self { bindings: Mutex::new(vec![]), learning: Mutex::new(None), events: Mutex::new(vec![]), last: Mutex::new(String::new()), decks, mixer, held: Mutex::new(HashSet::new()), down: Mutex::new(vec![]), ctx: Mutex::new(None) })
    }

    pub fn set_ctx(&self, ctx: &eframe::egui::Context) {
        *lock(&self.ctx) = Some(ctx.clone());
    }

    pub fn bindings(&self) -> Vec<Binding> {
        lock(&self.bindings).clone()
    }

    /// Sets the assignments; ones for controls that no longer exist (an old project) are dropped.
    pub fn set_bindings(&self, mut b: Vec<Binding>) {
        let known = controls();
        b.retain(|x| known.iter().any(|(id, _)| *id == x.control));
        *lock(&self.bindings) = b;
    }

    pub fn learn(&self, control: Option<String>) {
        *lock(&self.learning) = control;
    }

    pub fn take_events(&self) -> Vec<Event> {
        std::mem::take(&mut *lock(&self.events))
    }

    /// One raw MIDI message (from the port, or from a test).
    pub fn handle(&self, msg: &[u8]) {
        let [status, d1, d2] = match msg {
            [s, a, b, ..] => [*s, *a, *b],
            _ => return,
        };
        let (kind, ch, num, val) = match status & 0xF0 {
            0xB0 => (Kind::Cc, status & 15, d1 & 127, d2 & 127),
            0x90 if d2 > 0 => (Kind::Note, status & 15, d1 & 127, d2 & 127),
            0x90 | 0x80 => {
                lock(&self.held).remove(&(0, status & 15, d1 & 127));
                lock(&self.down).retain(|k| !(k.kind == Kind::Note && k.ch == status & 15 && k.num == d1 & 127));
                return;
            }
            _ => return,
        };
        let key = Key { kind, ch, num };
        // which buttons are down: notes, and the CCs of buttons (a knob's CC is not a button)
        let bound_button = lock(&self.bindings).iter().any(|x| x.key() == key && is_button(&x.control));
        if kind == Kind::Note || bound_button {
            let mut down = lock(&self.down);
            down.retain(|k| *k != key);
            if val >= 64 || kind == Kind::Note {
                down.push(key);
            }
        }
        *lock(&self.last) = format!("{} · channel {}", key.tag(), ch + 1);
        if let Some(control) = lock(&self.learning).take() {
            // a button held with it makes this a combination
            let modifier = lock(&self.down).iter().rev().find(|k| **k != key).copied();
            let mut b = lock(&self.bindings);
            // one message, one control: whatever it moved before, and whatever moved this
            b.retain(|x| !(x.key() == key && x.modifier == modifier) && x.control != control);
            b.push(Binding { control, kind, ch, num, modifier });
            drop(b);
            lock(&self.events).push(Event::Learned);
        } else {
            let down = lock(&self.down).clone();
            let all: Vec<Binding> = lock(&self.bindings).iter().filter(|x| x.key() == key).cloned().collect();
            // a combination whose button is down wins over the plain one
            let combo: Vec<&Binding> = all.iter().filter(|x| x.modifier.is_some_and(|m| down.contains(&m))).collect();
            let hits: Vec<String> = if combo.is_empty() { all.iter().filter(|x| x.modifier.is_none()).map(|x| x.control.clone()).collect() } else { combo.iter().map(|x| x.control.clone()).collect() };
            for c in hits {
                self.apply(&c, kind, ch, num, val);
            }
        }
        if let Some(ctx) = &*lock(&self.ctx) {
            ctx.request_repaint();
        }
    }

    fn apply(&self, control: &str, kind: Kind, ch: u8, num: u8, val: u8) {
        let f = val as f32 / 127.0;
        if is_button(control) {
            // a press: a note on, or a CC rising through the middle (a held button fires once)
            let key = (kind as u8 + 1, ch, num);
            let pressed = val >= 64 || kind == Kind::Note;
            let mut held = lock(&self.held);
            if !pressed {
                held.remove(&key);
                return;
            }
            if !held.insert(key) && kind == Kind::Cc {
                return;
            }
            drop(held);
            self.press(control);
            return;
        }
        let Some((scope, name)) = control.split_once('.') else { return };
        if scope == "mixer" {
            let m = &self.mixer;
            match name {
                "crossfader" => m.crossfader.set(if (f - 0.5).abs() < 0.02 { 0.0 } else { f * 2.0 - 1.0 }),
                "phones" => m.cue_db.set(if (f - 34.0 / 46.0).abs() < 0.02 { -6.0 } else { f * 46.0 - 40.0 }),
                _ => {}
            }
            return;
        }
        let Some(p) = scope.strip_prefix('d').and_then(|s| s.parse::<usize>().ok()).and_then(|s| self.decks.get(s)) else { return };
        match name {
            "pitch" => p.pitch.set(if (f - 0.5).abs() < 0.02 { 0.0 } else { (f * 2.0 - 1.0) * PITCH_RANGE }),
            "bass" => {
                let db = eq_fader_to_db(f);
                p.bass_db.set(if db.abs() < 0.4 { 0.0 } else { db });
            }
            "treble" => {
                let db = eq_fader_to_db(f);
                p.treble_db.set(if db.abs() < 0.4 { 0.0 } else { db });
            }
            // the channel fader: 0.75 is unity, the top is +12 dB (see dsp::volume_fader_to_db)
            "volume" => p.volume.set(volume_fader_to_gain(if (f - 0.75).abs() < 0.012 { 0.75 } else { f })),
            _ => {}
        }
    }

    fn press(&self, control: &str) {
        let Some((scope, name)) = control.split_once('.') else { return };
        let Some(slot) = scope.strip_prefix('d').and_then(|s| s.parse::<usize>().ok()).filter(|s| *s < 2) else { return };
        let p = &self.decks[slot];
        let flip = |b: &std::sync::atomic::AtomicBool| b.store(!b.load(Relaxed), Relaxed);
        match name {
            "play" => flip(&p.play),
            "cue" => flip(&p.cue),
            "rev" => flip(&p.rev),
            "loop_a" => p.loop_cmd.store(LOOP_SET_A, Relaxed),
            "loop_b" => p.loop_cmd.store(LOOP_SET_B, Relaxed),
            "loop_on" => p.loop_cmd.store(LOOP_TOGGLE, Relaxed),
            "loop_clear" => p.loop_cmd.store(LOOP_CLEAR, Relaxed),
            "start" => lock(&self.events).push(Event::Start(slot)),
            _ => {}
        }
    }
}

/// The input ports the system offers.
pub fn list_ports() -> Vec<String> {
    midir::MidiInput::new("DJ Shuffle").map(|m| m.ports().iter().filter_map(|p| m.port_name(p).ok()).collect()).unwrap_or_default()
}

/// The open connection to one controller.
pub struct Port {
    pub name: String,
    _conn: midir::MidiInputConnection<()>,
}

pub fn connect(name: &str, shared: Arc<Shared>) -> Result<Port, String> {
    let input = midir::MidiInput::new("DJ Shuffle").map_err(|e| e.to_string())?;
    let port = input.ports().into_iter().find(|p| input.port_name(p).is_ok_and(|n| n == name)).ok_or_else(|| format!("{name} is not connected"))?;
    let conn = input.connect(&port, "djshuffle-in", move |_, msg, _| shared.handle(msg), ()).map_err(|e| e.to_string())?;
    Ok(Port { name: name.to_owned(), _conn: conn })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared() -> Arc<Shared> {
        Shared::new([Arc::new(DeckParams::default()), Arc::new(DeckParams::default())], Arc::new(MixerParams::default()))
    }

    #[test]
    fn learning_binds_the_next_message_and_then_it_moves_the_control() {
        let s = shared();
        s.learn(Some("d1.volume".into()));
        s.handle(&[0xB2, 7, 100]); // CC 7, channel 3
        assert_eq!(s.take_events(), vec![Event::Learned]);
        assert_eq!(s.bindings(), vec![Binding { control: "d1.volume".into(), kind: Kind::Cc, ch: 2, num: 7, modifier: None }]);
        s.handle(&[0xB2, 7, 127]);
        assert!((s.decks[1].volume.get() - djcore::dsp::VOLUME_MAX_GAIN).abs() < 1e-3, "the top of the fader is +12 dB");
        s.handle(&[0xB2, 7, 95]); // about three quarters up: unity
        assert!((s.decks[1].volume.get() - 1.0).abs() < 0.03);
        s.handle(&[0xB2, 7, 0]);
        assert_eq!(s.decks[1].volume.get(), 0.0);
        s.handle(&[0xB0, 7, 127]); // another channel: not bound
        assert_eq!(s.decks[1].volume.get(), 0.0);
    }

    #[test]
    fn pitch_has_a_detent_and_buttons_fire_once_per_press() {
        let s = shared();
        s.set_bindings(vec![
            Binding { control: "d0.pitch".into(), kind: Kind::Cc, ch: 0, num: 1, modifier: None },
            Binding { control: "d0.cue".into(), kind: Kind::Note, ch: 0, num: 36, modifier: None },
            Binding { control: "d0.loop_a".into(), kind: Kind::Cc, ch: 0, num: 20, modifier: None },
            Binding { control: "d0.start".into(), kind: Kind::Note, ch: 0, num: 37, modifier: None },
        ]);
        s.handle(&[0xB0, 1, 64]);
        assert_eq!(s.decks[0].pitch.get(), 0.0, "the middle is zero");
        s.handle(&[0xB0, 1, 127]);
        assert!((s.decks[0].pitch.get() - PITCH_RANGE).abs() < 1e-6);
        s.handle(&[0x90, 36, 100]);
        s.handle(&[0x80, 36, 0]);
        assert!(s.decks[0].cue.load(Relaxed));
        s.handle(&[0x90, 36, 100]);
        assert!(!s.decks[0].cue.load(Relaxed), "a second press toggles it back");
        // a held CC button (value stays high) fires once
        s.handle(&[0xB0, 20, 127]);
        s.decks[0].loop_cmd.store(0, Relaxed);
        s.handle(&[0xB0, 20, 127]);
        assert_eq!(s.decks[0].loop_cmd.load(Relaxed), 0);
        s.handle(&[0xB0, 20, 0]);
        s.handle(&[0xB0, 20, 127]);
        assert_eq!(s.decks[0].loop_cmd.load(Relaxed), LOOP_SET_A);
        s.handle(&[0x90, 37, 90]);
        assert_eq!(s.take_events(), vec![Event::Start(0)]);
    }

    #[test]
    fn one_message_one_control() {
        let s = shared();
        s.learn(Some("d0.bass".into()));
        s.handle(&[0xB0, 5, 10]);
        s.learn(Some("d0.treble".into()));
        s.handle(&[0xB0, 5, 10]);
        let b = s.bindings();
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].control, "d0.treble");
        assert!(controls().iter().all(|(id, _)| !id.is_empty()) && controls().len() == 26);
    }
}

#[cfg(test)]
mod combo_tests {
    use super::*;

    fn shared() -> Arc<Shared> {
        Shared::new([Arc::new(DeckParams::default()), Arc::new(DeckParams::default())], Arc::new(MixerParams::default()))
    }

    #[test]
    fn many_controls_can_be_learned_one_after_another() {
        let s = shared();
        for (i, c) in ["d0.pitch", "d0.bass", "d1.volume", "mixer.crossfader"].into_iter().enumerate() {
            s.learn(Some(c.into()));
            s.handle(&[0xB0, 10 + i as u8, 5]);
        }
        assert_eq!(s.bindings().len(), 4);
    }

    #[test]
    fn a_held_button_makes_a_combination_that_wins_over_the_plain_knob() {
        let s = shared();
        s.learn(Some("d0.bass".into()));
        s.handle(&[0xB0, 21, 5]);
        // hold note 40 (shift) and learn the same knob for treble
        s.handle(&[0x90, 40, 100]);
        s.learn(Some("d0.treble".into()));
        s.handle(&[0xB0, 21, 5]);
        s.handle(&[0x80, 40, 0]);
        let b = s.bindings();
        assert_eq!(b.len(), 2);
        assert_eq!(b.iter().find(|x| x.control == "d0.treble").unwrap().modifier, Some(Key { kind: Kind::Note, ch: 0, num: 40 }));
        assert_eq!(b.iter().find(|x| x.control == "d0.treble").unwrap().tag(), "N 40 + CC 21");
        let (bass, treble) = (s.decks[0].bass_db.get(), s.decks[0].treble_db.get());
        // plain: only bass moves
        s.handle(&[0xB0, 21, 127]);
        assert!(s.decks[0].bass_db.get() > bass + 1.0 && s.decks[0].treble_db.get() == treble);
        let bass = s.decks[0].bass_db.get();
        // with the button down: only treble moves
        s.handle(&[0x90, 40, 100]);
        s.handle(&[0xB0, 21, 0]);
        s.handle(&[0x80, 40, 0]);
        assert!(s.decks[0].treble_db.get() < treble - 1.0 && s.decks[0].bass_db.get() == bass);
    }
}
