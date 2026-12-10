//! The controller's lights. KlangFunk sends MIDI back to it: a light is lit by the
//! same note (or CC) its button sends, with the value as brightness or colour.
//!
//! Each light shows one thing (a deck's play state, a loop, the beat in one region
//! of the spectrum…). Which physical LED shows it is learned in the LED panel: click
//! the thing, press the button on the controller whose light should show it.
//!
//! A thread of its own keeps the LEDs up to date, so they do not wait for the window.

use crate::midi::{Key, Kind};
use klangfunk_core::{
    analyzer::BANDS,
    deck::{DeckParams, NO_LOOP},
    mixer::MixerParams,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

/// One physical LED and what it shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Led {
    /// See `lights()`: "d0.play", "beat.0", …
    pub light: String,
    pub key: Key,
    /// What is sent to light it: 127 on a plain LED; on a colour LED it picks the colour.
    pub value: u8,
}

/// The four regions of the spectrum the beat lights follow, as ranges of analyzer bands.
pub const REGIONS: [(&str, usize, usize); 4] = [("Bass", 0, 7), ("Low mids", 7, 14), ("High mids", 14, 21), ("Treble", 21, BANDS)];

/// What each deck can show.
const DECK_LIGHTS: [(&str, &str); 8] = [("load", "Load button (blinks while the deck is empty)"), ("play", "Play (blinks when paused)"), ("cue", "Cue (stopped, ready)"), ("phones", "Headphones"), ("loop_a", "Loop A set"), ("loop_b", "Loop B set"), ("loop_on", "Loop playing"), ("rev", "Reverse")];

/// Every thing a light can show: (id, label).
pub fn lights() -> Vec<(String, String)> {
    let mut v = Vec::new();
    for slot in 0..2 {
        for (id, label) in DECK_LIGHTS {
            v.push((format!("d{slot}.{id}"), label.to_owned()));
        }
    }
    for (i, (name, ..)) in REGIONS.iter().enumerate() {
        v.push((format!("beat.{i}"), format!("Beat: {name}")));
    }
    v
}

/// The values the colour button of the panel steps through.
pub const VALUES: [u8; 8] = [127, 126, 96, 64, 48, 32, 12, 3];

/// Makes `key` the LED of `light` (instead of whatever either had before).
pub fn assign(leds: &mut Vec<Led>, light: &str, key: Key) {
    leds.retain(|l| l.light != light && l.key != key);
    leds.push(Led { light: light.to_owned(), key, value: 127 });
}

/// The saved lights plus the lights of the load and play buttons: a button learned for
/// "load on deck A/B" blinks while that deck is empty, a play button is lit while the
/// deck plays, with nothing to set up. A light
/// assigned by hand (in the LED panel) wins, and a button never has two lights.
pub fn with_load_lights(saved: &[Led], bindings: &[crate::midi::Binding]) -> Vec<Led> {
    let mut v = saved.to_vec();
    for slot in 0..2 {
        for what in ["load", "play"] {
            let light = format!("d{slot}.{what}");
            if v.iter().any(|l| l.light == light) {
                continue;
            }
            for b in bindings.iter().filter(|b| b.control == light && b.kind == Kind::Note) {
                let key = Key { kind: b.kind, ch: b.ch, num: b.num };
                if !v.iter().any(|l| l.key == key) {
                    v.push(Led { light: light.clone(), key, value: 127 });
                }
            }
        }
    }
    v
}

pub fn forget(leds: &mut Vec<Led>, light: &str) {
    leds.retain(|l| l.light != light);
}

/// The Hercules DJControl Starlight, from its Mixxx mapping: play, cue and headphones
/// on their own buttons; the four pads of deck A (hot cue mode) show the four beat
/// regions, and the lights under the controller follow the bass (left) and high mids (right).
pub fn starlight() -> Vec<Led> {
    let note = |ch, num| Key { kind: Kind::Note, ch, num };
    let mut v = Vec::new();
    for (slot, ch) in [(0, 1), (1, 2)] {
        for (light, num) in [("play", 0x07), ("cue", 0x06), ("phones", 0x0C)] {
            v.push(Led { light: format!("d{slot}.{light}"), key: note(ch, num), value: 127 });
        }
    }
    for i in 0..4 {
        v.push(Led { light: format!("beat.{i}"), key: note(6, i), value: 127 });
    }
    v.push(Led { light: "beat.0".into(), key: note(1, 0x23), value: 96 });
    v.push(Led { light: "beat.2".into(), key: note(2, 0x23), value: 3 });
    v
}

// ---- the beat ------------------------------------------------------------------

/// Finds the hits in each region: a region flashes when its level jumps well above
/// its own recent average.
#[derive(Clone, Copy)]
pub struct Beat {
    env: [f32; 4],
    avg: [f32; 4],
    /// Seconds the flash still lasts.
    on: [f32; 4],
    /// Seconds since the last flash ended.
    off: [f32; 4],
}

impl Default for Beat {
    fn default() -> Self {
        Self { env: [-100.0; 4], avg: [-100.0; 4], on: [0.0; 4], off: [1.0; 4] }
    }
}

impl Beat {
    /// A jump of this many dB over the average is a hit.
    const JUMP_DB: f32 = 3.0;
    /// Quieter than this is never a hit.
    const GATE_DB: f32 = -48.0;
    const FLASH: f32 = 0.09;

    /// `bands` are the analyzer's levels in dB; `dt` the seconds since the last call.
    pub fn tick(&mut self, bands: &[f32], dt: f32) -> [bool; 4] {
        let mut lit = [false; 4];
        for (i, (_, from, to)) in REGIONS.iter().enumerate() {
            let level = bands[*from..*to].iter().copied().fold(-100.0f32, f32::max);
            // rises at once, falls at 80 dB/s: steadies the low bands from block to block
            self.env[i] = level.max(self.env[i] - 80.0 * dt);
            let hit = self.env[i] > self.avg[i] + Self::JUMP_DB && self.env[i] > Self::GATE_DB && self.off[i] >= 0.08;
            self.avg[i] += (self.env[i] - self.avg[i]) * (dt / 0.3).min(1.0);
            if self.on[i] > 0.0 {
                self.on[i] -= dt;
                self.off[i] = 0.0;
            } else if hit {
                self.on[i] = Self::FLASH;
                self.off[i] = 0.0;
            } else {
                self.off[i] += dt;
            }
            lit[i] = self.on[i] > 0.0;
        }
        lit
    }
}

// ---- what is lit ---------------------------------------------------------------

#[derive(Clone, Copy, Default)]
pub struct DeckView {
    pub playing: bool,
    pub loaded: bool,
    pub phones: bool,
    pub rev: bool,
    pub a: bool,
    pub b: bool,
    pub looping: bool,
}

impl DeckView {
    pub fn of(p: &DeckParams) -> Self {
        Self {
            playing: p.play.load(Relaxed),
            loaded: p.loaded.load(Relaxed),
            phones: p.cue.load(Relaxed),
            rev: p.rev.load(Relaxed),
            a: p.loop_a.load(Relaxed) != NO_LOOP,
            b: p.loop_b.load(Relaxed) != NO_LOOP,
            looping: p.loop_on.load(Relaxed),
        }
    }
}

/// Whether `light` is lit now; `ms` is a running clock (for blinking).
pub fn lit(light: &str, decks: &[DeckView; 2], beats: [bool; 4], ms: u64) -> bool {
    if let Some(i) = light.strip_prefix("beat.") {
        return i.parse::<usize>().ok().and_then(|i| beats.get(i).copied()).unwrap_or(false);
    }
    let Some((scope, what)) = light.split_once('.') else { return false };
    let d = &decks[usize::from(scope == "d1")];
    match what {
        // the button that loads a song blinks while there is nothing to play
        "load" => !d.loaded && (ms / 300) % 2 == 0,
        // lit while playing; blinking while a song waits paused; dark with no song
        "play" => d.playing || (d.loaded && (ms / 500) % 2 == 0),
        "cue" => d.loaded && !d.playing,
        "phones" => d.phones,
        "loop_a" => d.a,
        "loop_b" => d.b,
        "loop_on" => d.looping,
        "rev" => d.rev,
        _ => false,
    }
}

// ---- sending it ----------------------------------------------------------------

#[derive(Default)]
pub struct State {
    pub leds: Mutex<Vec<Led>>,
    /// A light that was just assigned blinks for a moment, so one sees which LED it is.
    flash: Mutex<Option<(String, Instant)>>,
    beats: [AtomicBool; 4],
    stop: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The messages to send: each LED whose value changed since `sent` (which is updated).
/// An LED that is no longer assigned is turned off.
pub fn messages(want: &HashMap<(u8, u8), u8>, sent: &mut HashMap<(u8, u8), u8>) -> Vec<[u8; 3]> {
    let mut out = Vec::new();
    sent.retain(|k, v| {
        let keep = want.contains_key(k);
        if !keep && *v != 0 {
            out.push([k.0, k.1, 0]);
        }
        keep
    });
    for (k, v) in want {
        if sent.get(k) != Some(v) {
            out.push([k.0, k.1, *v]);
            sent.insert(*k, *v);
        }
    }
    out
}

fn status(k: Key) -> (u8, u8) {
    ((if k.kind == Kind::Note { 0x90 } else { 0xB0 }) | (k.ch & 15), k.num)
}

/// The thread that drives the lights; dropping it turns them all off.
pub struct Driver {
    pub state: Arc<State>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Driver {
    /// `port` is the controller's name; without an output port of that name the
    /// beat is still followed (for the panel) but nothing is sent.
    pub fn start(port: &str, decks: [Arc<DeckParams>; 2], mixer: Arc<MixerParams>, leds: Vec<Led>) -> Self {
        let state = Arc::new(State { leds: Mutex::new(leds), ..State::default() });
        let mut out = open(port);
        let starlight = port.contains("Starlight");
        let s = state.clone();
        let thread = std::thread::Builder::new()
            .name("klangfunk-leds".into())
            .spawn(move || {
                let start = Instant::now();
                let (mut beat, mut last, mut refresh) = (Beat::default(), Instant::now(), Instant::now());
                let mut sent = HashMap::new();
                // the Starlight's base lights run their own show until told to stop
                let mut took_base = false;
                while !s.stop.load(Relaxed) {
                    std::thread::sleep(Duration::from_millis(15));
                    let dt = last.elapsed().as_secs_f32();
                    last = Instant::now();
                    let bands: Vec<f32> = mixer.bands.iter().map(|b| b.get()).collect();
                    let beats = beat.tick(&bands, dt);
                    for (a, v) in s.beats.iter().zip(beats) {
                        a.store(v, Relaxed);
                    }
                    let Some(conn) = out.as_mut() else { continue };
                    let views = [DeckView::of(&decks[0]), DeckView::of(&decks[1])];
                    let ms = start.elapsed().as_millis() as u64;
                    let flash = lock(&s.flash).clone().filter(|(_, t)| t.elapsed() < Duration::from_millis(1200));
                    let leds = lock(&s.leds).clone();
                    if starlight && !took_base && leds.iter().any(|l| l.key.num == 0x23 && (l.key.ch == 1 || l.key.ch == 2)) {
                        let _ = conn.send(&[0x90, 0x24, 0x00]);
                        took_base = true;
                    }
                    let want: HashMap<(u8, u8), u8> = leds
                        .iter()
                        .map(|l| {
                            let on = match &flash {
                                Some((f, t)) if *f == l.light => (t.elapsed().as_millis() / 150) % 2 == 0,
                                _ => lit(&l.light, &views, beats, ms),
                            };
                            (status(l.key), if on { l.value } else { 0 })
                        })
                        .collect();
                    // now and then send everything again: the controller forgets when its pad mode changes
                    if refresh.elapsed() > Duration::from_secs(2) {
                        sent.retain(|k, _| !want.contains_key(k));
                        refresh = Instant::now();
                    }
                    for m in messages(&want, &mut sent) {
                        let _ = conn.send(&m);
                    }
                }
                if let Some(conn) = out.as_mut() {
                    for (k, v) in &sent {
                        if *v != 0 {
                            let _ = conn.send(&[k.0, k.1, 0]);
                        }
                    }
                    if took_base {
                        let _ = conn.send(&[0x90, 0x24, 0x7F]);
                    }
                }
            })
            .ok();
        Self { state, thread }
    }

    pub fn set(&self, leds: Vec<Led>) {
        *lock(&self.state.leds) = leds;
    }

    pub fn flash(&self, light: &str) {
        *lock(&self.state.flash) = Some((light.to_owned(), Instant::now()));
    }

    pub fn beats(&self) -> [bool; 4] {
        std::array::from_fn(|i| self.state.beats[i].load(Relaxed))
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        self.state.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn open(name: &str) -> Option<midir::MidiOutputConnection> {
    if name.is_empty() {
        return None;
    }
    let out = midir::MidiOutput::new("KlangFunk").ok()?;
    let ports = out.ports();
    let named = |p: &midir::MidiOutputPort| out.port_name(p).unwrap_or_default();
    let port = ports.iter().find(|p| named(p) == name).or_else(|| ports.iter().find(|p| named(p).contains(name) || (!named(p).is_empty() && name.contains(&named(p)))))?.clone();
    out.connect(&port, "klangfunk-leds").ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bands(bass: f32, rest: f32) -> Vec<f32> {
        (0..BANDS).map(|i| if i < 7 { bass } else { rest }).collect()
    }

    #[test]
    fn each_kick_is_one_flash_in_the_bass_and_a_steady_sound_does_not_blink() {
        let mut b = Beat::default();
        let dt = 0.015;
        // two seconds of a steady level, to settle
        for _ in 0..133 {
            b.tick(&bands(-30.0, -30.0), dt);
        }
        for _ in 0..133 {
            assert_eq!(b.tick(&bands(-30.0, -30.0), dt), [false; 4]);
        }
        // eight kicks, one every half second: 60 ms loud, then quiet
        let (mut flashes, mut was) = (0, false);
        for k in 0..(8 * 33) {
            let lit = b.tick(&bands(if k % 33 < 4 { -8.0 } else { -40.0 }, -30.0), dt);
            if lit[0] && !was {
                flashes += 1;
            }
            was = lit[0];
            assert!(!lit[2] && !lit[3], "only the bass moves");
        }
        assert_eq!(flashes, 8);
    }

    #[test]
    fn silence_lights_nothing() {
        let mut b = Beat::default();
        for _ in 0..100 {
            assert_eq!(b.tick(&bands(-100.0, -100.0), 0.015), [false; 4]);
        }
    }

    #[test]
    fn play_is_lit_playing_blinks_paused_and_is_dark_empty() {
        let mut d = [DeckView::default(); 2];
        let on = |d: &[DeckView; 2], ms| lit("d0.play", d, [false; 4], ms);
        assert!(!on(&d, 0) && !on(&d, 600));
        d[0].loaded = true;
        assert!(on(&d, 0) && !on(&d, 600) && on(&d, 1100), "paused: blinks");
        d[0].playing = true;
        assert!(on(&d, 0) && on(&d, 600));
        assert!(!lit("d1.play", &d, [false; 4], 0));
        assert!(lit("beat.2", &d, [false, false, true, false], 0));
    }

    #[test]
    fn only_changes_are_sent_and_a_removed_led_goes_dark() {
        let mut sent = HashMap::new();
        let mut want = HashMap::from([((0x91, 7), 127)]);
        assert_eq!(messages(&want, &mut sent), vec![[0x91, 7, 127]]);
        assert!(messages(&want, &mut sent).is_empty());
        want.insert((0x91, 7), 0);
        assert_eq!(messages(&want, &mut sent), vec![[0x91, 7, 0]]);
        want.insert((0x91, 7), 127);
        messages(&want, &mut sent);
        want.clear();
        assert_eq!(messages(&want, &mut sent), vec![[0x91, 7, 0]]);
    }

    #[test]
    fn assigning_replaces_both_sides_and_the_starlight_preset_names_real_lights() {
        let mut v = starlight();
        let known = lights();
        assert!(v.iter().all(|l| known.iter().any(|(id, _)| *id == l.light)));
        let mut keys: Vec<_> = v.iter().map(|l| status(l.key)).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), v.len(), "no LED is used twice");
        let play_a = Key { kind: Kind::Note, ch: 1, num: 7 };
        assign(&mut v, "d0.rev", play_a);
        assert!(v.iter().any(|l| l.light == "d0.rev" && l.key == play_a));
        assert!(!v.iter().any(|l| l.light == "d0.play"));
        forget(&mut v, "beat.0");
        assert!(!v.iter().any(|l| l.light == "beat.0"));
    }

    #[test]
    fn the_load_button_blinks_while_its_deck_is_empty() {
        let mut d = [DeckView::default(); 2];
        assert!(lit("d0.load", &d, [false; 4], 0) && !lit("d0.load", &d, [false; 4], 300), "blinks");
        d[0].loaded = true;
        assert!(!lit("d0.load", &d, [false; 4], 0), "dark once a song is there");
        assert!(lit("d1.load", &d, [false; 4], 0), "the other deck is still empty");
    }

    #[test]
    fn a_learned_load_button_gets_its_light_without_setup() {
        use crate::midi::Binding;
        let b = |control: &str, num| Binding { control: control.into(), kind: Kind::Note, ch: 0, num, modifier: None };
        let v = with_load_lights(&[], &[b("d0.load", 4), b("d1.load", 51), b("d0.play", 9)]);
        assert_eq!(v.len(), 3, "load A, load B, play A");
        assert!(v.iter().any(|l| l.light == "d0.load" && l.key.num == 4) && v.iter().any(|l| l.light == "d1.load" && l.key.num == 51));
        // a light given by hand wins; a button already lit for something else is left alone
        let own = Led { light: "d0.load".into(), key: Key { kind: Kind::Note, ch: 3, num: 1 }, value: 64 };
        let taken = Led { light: "d0.cue".into(), key: Key { kind: Kind::Note, ch: 0, num: 51 }, value: 127 };
        let v = with_load_lights(&[own, taken], &[b("d0.load", 4), b("d1.load", 51)]);
        assert_eq!(v.len(), 2);
    }
}
