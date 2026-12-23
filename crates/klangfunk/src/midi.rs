//! MIDI: a controller moves the decks and the mixer. Works through `midir`
//! (CoreMIDI on the Mac, ALSA on Linux). The controller's messages are applied
//! on the MIDI thread, straight to the same atomics the screen controls use, so
//! the response does not wait for a frame. Learning is as in Ableton: choose a
//! control (see `learn.rs`), move something on the controller.

use klangfunk_core::{
    deck::{DeckParams, LOOP_CLEAR, LOOP_SET_A, LOOP_SET_B, LOOP_TOGGLE, PITCH_RANGE},
    dsp::{eq_fader_to_db, volume_fader_to_gain},
    mixer::MixerParams,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicI32, Ordering::Relaxed},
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
    /// Load the song selected in the list on deck `slot`.
    Load(usize),
    /// PLAY on a song that is over: play it again from the top.
    Replay(usize),
    /// Play the selected song in the headphones only (again: stop).
    Preview,
    /// Take the song off deck `slot` (refused while it plays).
    Unload(usize),
    /// Move the selection in the list by this many songs.
    Browse(i32),
    /// In the LED panel: this button's light should show this.
    LedPicked(String, Key),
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
            ("wheel", "Position wheel"),
        ] {
            v.push((format!("d{slot}.{id}"), format!("Deck {name} {label}")));
        }
    }
    v.push(("mixer.crossfader".into(), "Crossfader".into()));
    v.push(("mixer.phones".into(), "Headphone volume".into()));
    v.push(("d0.load".into(), "Load selected song on deck A".into()));
    v.push(("d1.load".into(), "Load selected song on deck B".into()));
    v.push(("d0.unload".into(), "Unload deck A".into()));
    v.push(("d1.unload".into(), "Unload deck B".into()));
    v.push(("library.preview".into(), "Library: preview the selected song in the headphones".into()));
    v.push(("library.up".into(), "Library: previous song".into()));
    v.push(("library.down".into(), "Library: next song".into()));
    v.push(("library.browse".into(), "Library: browse wheel".into()));
    v
}

pub fn label_of(id: &str) -> String {
    controls().into_iter().find(|(i, _)| i == id).map(|(_, l)| l).unwrap_or_else(|| id.to_owned())
}

/// A knob or fader (follows the controller's value) as opposed to a button (acts on a press).
fn is_button(id: &str) -> bool {
    matches!(id.split_once('.').map(|(_, c)| c), Some("play" | "cue" | "rev" | "loop_a" | "loop_b" | "loop_on" | "loop_clear" | "start" | "load" | "unload" | "up" | "down" | "preview"))
}

fn is_wheel(id: &str) -> bool {
    id.ends_with(".wheel") || id == "library.browse"
}

/// The ticks of an endless wheel from one CC value. Controllers send them in one of
/// two ways: around 64 (65 = one forward, 63 = one back) or two's complement
/// (1 = one forward, 127 = one back); the value itself says which.
pub fn wheel_ticks(val: u8) -> i32 {
    match val {
        33..=95 => val as i32 - 64,
        0..=32 => val as i32,
        _ => val as i32 - 128,
    }
}

/// Ticks of the browse wheel for one song down the list.
pub const TICKS_PER_SONG: i32 = 6;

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
    /// While learning: a button was pressed and may be the "shift" of a combination.
    pending: Mutex<Option<Key>>,
    /// Wheel ticks per deck that the interface has not applied yet.
    wheel: [AtomicI32; 2],
    /// Ticks of the browse wheel not yet worth a whole song.
    browse: AtomicI32,
    /// The LED panel is waiting for a button, to give its light this to show.
    led_pick: Mutex<Option<String>>,
    ctx: Mutex<Option<eframe::egui::Context>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    pub fn new(decks: [Arc<DeckParams>; 2], mixer: Arc<MixerParams>) -> Arc<Self> {
        Arc::new(Self { bindings: Mutex::new(vec![]), learning: Mutex::new(None), events: Mutex::new(vec![]), last: Mutex::new(String::new()), decks, mixer, held: Mutex::new(HashSet::new()), down: Mutex::new(vec![]), pending: Mutex::new(None), wheel: Default::default(), browse: Default::default(), led_pick: Mutex::new(None), ctx: Mutex::new(None) })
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
        *lock(&self.pending) = None;
        *lock(&self.learning) = control;
    }

    /// Waits for the next button pressed, for the LED panel (`None` stops waiting).
    pub fn pick_led(&self, light: Option<String>) {
        *lock(&self.led_pick) = light;
    }

    pub fn picking_led(&self) -> Option<String> {
        lock(&self.led_pick).clone()
    }

    /// Removes the assignment of one control.
    pub fn forget(&self, control: &str) {
        lock(&self.bindings).retain(|x| x.control != control);
    }

    /// The wheel ticks of deck `slot` since the last call.
    pub fn take_wheel(&self, slot: usize) -> i32 {
        self.wheel[slot].swap(0, Relaxed)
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
            0x90 => (Kind::Note, status & 15, d1 & 127, d2 & 127),
            // note off: a note with no velocity
            0x80 => (Kind::Note, status & 15, d1 & 127, 0),
            _ => return,
        };
        let key = Key { kind, ch, num };
        let release = kind == Kind::Note && val == 0;
        if release {
            lock(&self.held).remove(&(0, ch, num));
        }
        // which buttons are down: notes, and the CCs known to be buttons (a knob's CC is not one)
        let cc_button = kind == Kind::Cc && lock(&self.bindings).iter().any(|x| x.modifier == Some(key) || (x.key() == key && is_button(&x.control)));
        if kind == Kind::Note || cc_button {
            let mut down = lock(&self.down);
            down.retain(|k| *k != key);
            if (kind == Kind::Note && val > 0) || (kind == Kind::Cc && val >= 64) {
                down.push(key);
            }
        }
        if !release {
            *lock(&self.last) = format!("{} · channel {}", key.tag(), ch + 1);
        }
        // the LED panel takes the next button pressed (it does not play or move anything)
        let button_press = (kind == Kind::Note && val > 0) || (kind == Kind::Cc && val == 127);
        let picked = if button_press { lock(&self.led_pick).take() } else { None };
        let learning = lock(&self.learning).clone();
        if let Some(light) = picked {
            lock(&self.events).push(Event::LedPicked(light, key));
        } else if let Some(control) = learning {
            self.learn_message(control, key, val);
        } else if !release {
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

    /// One message while `control` waits to be learned. A button pressed is not bound
    /// at once: if something else moves while it is held, the two together are the
    /// assignment; if it is let go alone, it is bound by itself (to a button control;
    /// a knob or fader goes on waiting, a button cannot turn it).
    fn learn_message(&self, control: String, key: Key, val: u8) {
        let held_first = *lock(&self.pending);
        if let Some(p) = held_first {
            if key != p {
                if val > 0 || key.kind == Kind::Cc {
                    self.bind(control, key, Some(p));
                }
            } else if val == 0 {
                *lock(&self.pending) = None;
                if is_button(&control) {
                    self.bind(control, p, None);
                }
            } else if key.kind == Kind::Cc && val != 127 {
                // it was a knob after all, passing through the top
                self.bind(control, p, None);
            }
            return;
        }
        // a button going down: a note, or a CC at full (a wheel's ticks also reach 127)
        if (key.kind == Kind::Note && val > 0) || (key.kind == Kind::Cc && val == 127 && !is_wheel(&control)) {
            *lock(&self.pending) = Some(key);
            return;
        }
        // a note let go, or a button's CC let go, that was pressed before learning began
        if val == 0 && (key.kind == Kind::Note || is_button(&control)) {
            return;
        }
        let modifier = lock(&self.down).iter().rev().find(|k| **k != key).copied();
        self.bind(control, key, modifier);
    }

    fn bind(&self, control: String, key: Key, modifier: Option<Key>) {
        *lock(&self.pending) = None;
        *lock(&self.learning) = None;
        let mut b = lock(&self.bindings);
        // one message (or combination), one control; one control, one assignment
        b.retain(|x| !(x.key() == key && x.modifier == modifier) && x.control != control);
        b.push(Binding { control, kind: key.kind, ch: key.ch, num: key.num, modifier });
        drop(b);
        lock(&self.events).push(Event::Learned);
    }

    fn apply(&self, control: &str, kind: Kind, ch: u8, num: u8, val: u8) {
        let f = val as f32 / 127.0;
        if control == "library.browse" {
            if kind == Kind::Cc {
                let total = self.browse.fetch_add(wheel_ticks(val), Relaxed) + wheel_ticks(val);
                let songs = total / TICKS_PER_SONG;
                if songs != 0 {
                    self.browse.fetch_sub(songs * TICKS_PER_SONG, Relaxed);
                    lock(&self.events).push(Event::Browse(songs));
                }
            }
            return;
        }
        if is_wheel(control) {
            let slot = if control.starts_with("d1.") { 1 } else { 0 };
            if kind == Kind::Cc {
                self.wheel[slot].fetch_add(wheel_ticks(val), Relaxed);
            }
            return;
        }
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
            // the channel fader: the middle is unity, the top is +12 dB (see dsp::volume_fader_to_db)
            "volume" => p.volume.set(volume_fader_to_gain(if (f - 0.5).abs() < 0.012 { 0.5 } else { f })),
            _ => {}
        }
    }

    fn press(&self, control: &str) {
        let Some((scope, name)) = control.split_once('.') else { return };
        if scope == "library" {
            match name {
                "up" => lock(&self.events).push(Event::Browse(-1)),
                "down" => lock(&self.events).push(Event::Browse(1)),
                "preview" => lock(&self.events).push(Event::Preview),
                _ => {}
            }
            return;
        }
        let Some(slot) = scope.strip_prefix('d').and_then(|s| s.parse::<usize>().ok()).filter(|s| *s < 2) else { return };
        let p = &self.decks[slot];
        let flip = |b: &std::sync::atomic::AtomicBool| b.store(!b.load(Relaxed), Relaxed);
        match name {
            // on an empty deck PLAY is one more load button
            "play" if !p.loaded.load(Relaxed) => lock(&self.events).push(Event::Load(slot)),
            // at the end of a song there is nothing left to play: back to the top first, which takes a seek
            "play" if p.over.load(Relaxed) && !p.play.load(Relaxed) => lock(&self.events).push(Event::Replay(slot)),
            "play" => flip(&p.play),
            "cue" => flip(&p.cue),
            "rev" => flip(&p.rev),
            "loop_a" => p.loop_cmd.store(LOOP_SET_A, Relaxed),
            "loop_b" => p.loop_cmd.store(LOOP_SET_B, Relaxed),
            "loop_on" => p.loop_cmd.store(LOOP_TOGGLE, Relaxed),
            "loop_clear" => p.loop_cmd.store(LOOP_CLEAR, Relaxed),
            "start" => lock(&self.events).push(Event::Start(slot)),
            "load" => lock(&self.events).push(Event::Load(slot)),
            "unload" => lock(&self.events).push(Event::Unload(slot)),
            _ => {}
        }
    }
}

/// A port name without the part that changes between plugs and boots. ALSA
/// (Linux) ends names with the client and port number ("DJControl Compact:DJControl
/// Compact MIDI 1 24:0"); that number is different after every replug, so a saved
/// name would never match again. Other systems' names come back unchanged.
pub fn stable_name(name: &str) -> String {
    if let Some((head, tail)) = name.rsplit_once(' ')
        && tail.split_once(':').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit()))
    {
        return head.trim_end().to_owned();
    }
    name.trim().to_owned()
}

/// Picks the port that `wanted` (a saved name, or one from `list_ports`) means:
/// the same name, else the same name without the ALSA numbers, else one that
/// contains the other (a driver that adds or drops a suffix).
pub fn match_name<'a>(wanted: &str, names: impl IntoIterator<Item = &'a str> + Clone) -> Option<usize> {
    let want = stable_name(wanted).to_lowercase();
    if want.is_empty() {
        return None;
    }
    let stable: Vec<String> = names.clone().into_iter().map(|n| stable_name(n).to_lowercase()).collect();
    let raw: Vec<&str> = names.into_iter().collect();
    raw.iter().position(|n| *n == wanted).or_else(|| stable.iter().position(|n| *n == want)).or_else(|| stable.iter().position(|n| !n.is_empty() && (n.contains(&want) || want.contains(n.as_str()))))
}

/// The input ports the system offers, as names that survive a replug.
/// (When two ports would end up with the same name the full names are kept.)
pub fn list_ports() -> Vec<String> {
    let Ok(m) = midir::MidiInput::new("KlangFunk") else { return vec![] };
    let raw: Vec<String> = m.ports().iter().filter_map(|p| m.port_name(p).ok()).collect();
    let stable: Vec<String> = raw.iter().map(|n| stable_name(n)).collect();
    raw.iter().zip(&stable).map(|(r, s)| if stable.iter().filter(|o| *o == s).count() > 1 { r.clone() } else { s.clone() }).collect()
}

/// The open connection to one controller.
pub struct Port {
    pub name: String,
    _conn: midir::MidiInputConnection<()>,
}

pub fn connect(name: &str, shared: Arc<Shared>) -> Result<Port, String> {
    let input = midir::MidiInput::new("KlangFunk").map_err(|e| e.to_string())?;
    let ports = input.ports();
    let names: Vec<String> = ports.iter().map(|p| input.port_name(p).unwrap_or_default()).collect();
    let Some(i) = match_name(name, names.iter().map(String::as_str)) else {
        let seen = if names.is_empty() { "no MIDI ports found".to_owned() } else { format!("ports seen: {}", names.join(", ")) };
        return Err(format!("{name} is not connected ({seen})"));
    };
    let conn = input.connect(&ports[i], "klangfunk-in", move |_, msg, _| shared.handle(msg), ()).map_err(|e| e.to_string())?;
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
        assert!((s.decks[1].volume.get() - klangfunk_core::dsp::VOLUME_MAX_GAIN).abs() < 1e-3, "the top of the fader is +12 dB");
        s.handle(&[0xB2, 7, 64]); // the middle of the knob: unity
        assert_eq!(s.decks[1].volume.get(), 1.0);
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
        assert!(controls().iter().all(|(id, _)| !id.is_empty()) && controls().len() == 36);
    }
}

#[cfg(test)]
mod combo_tests {
    use super::*;

    #[test]
    fn a_button_and_an_already_assigned_knob_can_be_learned_together() {
        for (press, release) in [([0x90u8, 40, 100], [0x80u8, 40, 0]), ([0xB0, 64, 127], [0xB0, 64, 0])] {
            let s = shared();
            s.learn(Some("d0.volume".into()));
            s.handle(&[0xB0, 7, 20]);
            // now pitch: press the button (nothing is bound yet), turn the same knob
            s.learn(Some("d0.pitch".into()));
            s.handle(&press);
            assert_eq!(s.bindings().len(), 1, "the button alone must not be taken");
            s.handle(&[0xB0, 7, 21]);
            s.handle(&release);
            let b = s.bindings();
            assert_eq!(b.len(), 2, "{b:?}");
            assert_eq!(b.iter().find(|x| x.control == "d0.pitch").unwrap().modifier.unwrap().num, press[1]);
            // and both work
            s.handle(&[0xB0, 7, 127]);
            assert!(s.decks[0].volume.get() > 3.0 && s.decks[0].pitch.get() == 0.0);
            let v = s.decks[0].volume.get();
            s.handle(&press);
            s.handle(&[0xB0, 7, 0]);
            s.handle(&release);
            assert!(s.decks[0].pitch.get() < -0.1 && s.decks[0].volume.get() == v);
        }
    }

    #[test]
    fn a_button_pressed_alone_is_bound_when_let_go() {
        let s = shared();
        s.learn(Some("d0.cue".into()));
        s.handle(&[0x90, 36, 100]);
        assert!(s.bindings().is_empty());
        s.handle(&[0x80, 36, 0]);
        assert_eq!(s.bindings()[0].tag(), "N 36");
        // a button cannot turn a knob: it goes on waiting for one
        s.learn(Some("d0.bass".into()));
        s.handle(&[0x90, 37, 100]);
        s.handle(&[0x80, 37, 0]);
        assert_eq!(s.bindings().len(), 1);
        s.handle(&[0xB0, 3, 60]);
        assert_eq!(s.bindings().len(), 2);
    }

    #[test]
    fn play_loads_on_an_empty_deck_and_starts_over_at_the_end_of_a_song() {
        let s = shared();
        s.set_bindings(vec![
            Binding { control: "d0.play".into(), kind: Kind::Note, ch: 0, num: 1, modifier: None },
            Binding { control: "d0.rev".into(), kind: Kind::Note, ch: 0, num: 2, modifier: None },
        ]);
        let press = |s: &Shared| {
            s.handle(&[0x90, 1, 100]);
            s.handle(&[0x80, 1, 0]);
        };
        press(&s);
        assert!(!s.decks[0].play.load(Relaxed), "empty deck: nothing to play");
        assert_eq!(s.take_events(), vec![Event::Load(0)], "it asks for the selected song, as the load button does");
        s.decks[0].loaded.store(true, Relaxed);
        press(&s);
        assert!(s.decks[0].play.load(Relaxed));
        press(&s);
        assert!(!s.decks[0].play.load(Relaxed));
        assert!(s.take_events().is_empty(), "with a song it plays and pauses, nothing else");
        // the song played to its end
        s.decks[0].over.store(true, Relaxed);
        press(&s);
        assert_eq!(s.take_events(), vec![Event::Replay(0)]);
        s.forget("d0.play");
        assert_eq!(s.bindings().len(), 1);
        assert_eq!(s.bindings()[0].control, "d0.rev");
    }

    #[test]
    fn the_led_panel_takes_the_next_button_and_nothing_plays() {
        let s = shared();
        s.set_bindings(vec![Binding { control: "d0.cue".into(), kind: Kind::Note, ch: 1, num: 12, modifier: None }]);
        s.pick_led(Some("d0.phones".into()));
        s.handle(&[0xB0, 5, 40]); // a knob moving is not a button
        s.handle(&[0x91, 12, 127]);
        assert_eq!(s.take_events(), vec![Event::LedPicked("d0.phones".into(), Key { kind: Kind::Note, ch: 1, num: 12 })]);
        assert!(!s.decks[0].cue.load(Relaxed));
        assert_eq!(s.picking_led(), None);
        s.handle(&[0x81, 12, 0]);
        s.handle(&[0x91, 12, 127]);
        assert!(s.decks[0].cue.load(Relaxed), "afterwards the button works as before");
    }

    #[test]
    fn songs_can_be_browsed_and_loaded_from_the_controller() {
        let s = shared();
        for (control, num) in [("d1.load", 1), ("library.down", 2), ("library.up", 3)] {
            s.learn(Some(control.into()));
            s.handle(&[0x90, num, 100]);
            s.handle(&[0x80, num, 0]);
        }
        s.learn(Some("library.browse".into()));
        s.handle(&[0xB0, 30, 1]);
        s.take_events();
        for num in [1, 2, 3] {
            s.handle(&[0x90, num, 100]);
            s.handle(&[0x80, num, 0]);
        }
        assert_eq!(s.take_events(), vec![Event::Load(1), Event::Browse(1), Event::Browse(-1)]);
        for _ in 0..13 {
            s.handle(&[0xB0, 30, 1]);
        }
        assert_eq!(s.take_events(), vec![Event::Browse(1), Event::Browse(1)]);
        for _ in 0..7 {
            s.handle(&[0xB0, 30, 127]);
        }
        assert_eq!(s.take_events(), vec![Event::Browse(-1)]);
    }

    #[test]
    fn the_wheel_counts_ticks_both_ways_in_either_encoding() {
        assert_eq!((wheel_ticks(65), wheel_ticks(63), wheel_ticks(1), wheel_ticks(127)), (1, -1, 1, -1));
        let s = shared();
        s.learn(Some("d1.wheel".into()));
        s.handle(&[0xB0, 34, 127]);
        assert_eq!(s.bindings().len(), 1, "a wheel is bound by its first tick, whatever its value");
        for v in [65, 65, 66, 63] {
            s.handle(&[0xB0, 34, v]);
        }
        assert_eq!(s.take_wheel(1), 3);
        assert_eq!(s.take_wheel(1), 0);
    }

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

#[cfg(test)]
mod name_tests {
    use super::*;

    #[test]
    fn alsa_numbers_are_dropped_and_other_names_are_kept() {
        assert_eq!(stable_name("DJControl Compact:DJControl Compact MIDI 1 24:0"), "DJControl Compact:DJControl Compact MIDI 1");
        assert_eq!(stable_name("DJControl Starlight"), "DJControl Starlight");
        assert_eq!(stable_name("IAC Driver Bus 1"), "IAC Driver Bus 1");
    }

    #[test]
    fn a_saved_name_finds_its_port_after_the_number_changed() {
        let now = ["Midi Through:Midi Through Port-0 14:0", "DJControl Compact:DJControl Compact MIDI 1 28:0"];
        assert_eq!(match_name("DJControl Compact:DJControl Compact MIDI 1 24:0", now), Some(1));
        assert_eq!(match_name("DJControl Compact:DJControl Compact MIDI 1", now), Some(1));
        assert_eq!(match_name("DJControl Compact", now), Some(1), "an older, shorter name still works");
        assert_eq!(match_name("Other", now), None);
        assert_eq!(match_name("", now), None);
    }
}
