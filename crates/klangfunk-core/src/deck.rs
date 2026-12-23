//! Um deck: lê PCM do anel com pitch, passa por ganho, EQ e volume.

use crate::{
    SOURCE_RATE,
    atomic::AtomicF32,
    dsp::{BASS_HZ, KILL_DB, Shelf, Smooth, TREBLE_HZ, db_to_gain, hermite},
    ring::RingRx,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering::Relaxed},
};

/// Curso do pitch fader: ±16 % (estilo vinil, tom e andamento juntos).
pub const PITCH_RANGE: f32 = 0.16;
pub const TRIM_RANGE_DB: (f32, f32) = (-24.0, 12.0);
const BLOCK: usize = 32;

/// Parâmetros do deck, compartilhados com a interface.
#[derive(Debug)]
pub struct DeckParams {
    pub play: AtomicBool,
    /// Ganho de entrada (trim), em dB.
    pub trim_db: AtomicF32,
    /// Fader do canal, 0..1.
    pub volume: AtomicF32,
    pub bass_db: AtomicF32,
    pub treble_db: AtomicF32,
    /// -PITCH_RANGE..PITCH_RANGE; positivo = mais rápido e mais agudo.
    pub pitch: AtomicF32,
    /// Send this deck to the headphones (pre-fader listen).
    pub cue: AtomicBool,
    pub peak: AtomicF32,
    /// How many times the sound was cut because the next audio was not there in time.
    pub underruns: AtomicU32,
    /// PLAY is on and the song has not arrived yet (it is still being downloaded): silence for now.
    pub waiting: AtomicBool,
    /// The song played to its end and the deck stopped by itself; nothing is left
    /// to play until a seek. PLAY starts it from the top.
    pub over: AtomicBool,
    /// Slip reverse: while on, the song plays backwards; when off it jumps back
    /// to where it would be (the song keeps running underneath).
    pub rev: AtomicBool,
    /// Loop commands for the audio thread (`LOOP_*`), consumed one at a time.
    pub loop_cmd: AtomicU32,
    /// Loop start/end in song frames (`NO_LOOP` when unset), and whether it plays.
    pub loop_a: AtomicU64,
    pub loop_b: AtomicU64,
    pub loop_on: AtomicBool,
    /// The song frame being heard when it is not the song's own playhead (inside a
    /// loop or under a reverse); `NO_LOOP` otherwise. The disc follows it.
    pub heard: AtomicU64,
    /// Song frames to move the loop's playhead by (the jog wheel), consumed by the audio thread.
    pub nudge: AtomicI64,
    /// A song is on the deck (the interface sets it): without one, PLAY does nothing.
    pub loaded: AtomicBool,
}

pub const NO_LOOP: u64 = u64::MAX;
pub const LOOP_SET_A: u32 = 1;
pub const LOOP_SET_B: u32 = 2;
pub const LOOP_TOGGLE: u32 = 3;
pub const LOOP_CLEAR: u32 = 4;

/// Frames of what was played that the deck remembers (loops and reverse read it): 47 s.
const HIST: usize = 1 << 21;
const HMASK: usize = HIST - 1;

impl Default for DeckParams {
    fn default() -> Self {
        Self {
            play: AtomicBool::new(false),
            trim_db: AtomicF32::new(0.0),
            volume: AtomicF32::new(1.0),
            bass_db: AtomicF32::new(0.0),
            treble_db: AtomicF32::new(0.0),
            pitch: AtomicF32::new(0.0),
            cue: AtomicBool::new(false),
            peak: AtomicF32::new(0.0),
            underruns: AtomicU32::new(0),
            waiting: AtomicBool::new(false),
            over: AtomicBool::new(false),
            rev: AtomicBool::new(false),
            loop_cmd: AtomicU32::new(0),
            loop_a: AtomicU64::new(NO_LOOP),
            loop_b: AtomicU64::new(NO_LOOP),
            loop_on: AtomicBool::new(false),
            heard: AtomicU64::new(NO_LOOP),
            nudge: AtomicI64::new(0),
            loaded: AtomicBool::new(false),
        }
    }
}

pub struct Deck {
    rx: RingRx,
    pub params: Arc<DeckParams>,
    out_rate: f32,
    frac: f32,
    bass: Shelf,
    treble: Shelf,
    play: Smooth,
    pitch: Smooth,
    trim: Smooth,
    vol: Smooth,
    bass_s: Smooth,
    treble_s: Smooth,
    peak: f32,
    // what was played (song frames), for loops and slip reverse
    hist: Vec<f32>,
    hist_start: u64,
    hist_end: u64,
    a: Option<u64>,
    b: Option<u64>,
    looping: bool,
    lpos: f64,
    rev_pos: f64,
    was_rev: bool,
    /// The last block ran out of audio (a gap is counted once, not once per block).
    dry: bool,
}

impl Deck {
    pub fn new(rx: RingRx, params: Arc<DeckParams>, out_rate: u32) -> Self {
        let r = out_rate as f32;
        let blk = r / BLOCK as f32;
        Self {
            rx,
            params,
            out_rate: r,
            frac: 0.0,
            bass: Shelf::new(false, BASS_HZ, out_rate as f64),
            treble: Shelf::new(true, TREBLE_HZ, out_rate as f64),
            play: Smooth::new(0.0, 8.0, r),
            pitch: Smooth::new(0.0, 25.0, blk),
            trim: Smooth::new(1.0, 25.0, blk),
            vol: Smooth::new(1.0, 15.0, r),
            bass_s: Smooth::new(0.0, 20.0, blk),
            treble_s: Smooth::new(0.0, 20.0, blk),
            peak: 0.0,
            hist: vec![0.0; HIST * 2],
            hist_start: 0,
            hist_end: 0,
            a: None,
            b: None,
            looping: false,
            lpos: 0.0,
            rev_pos: 0.0,
            was_rev: false,
            dry: false,
        }
    }

    /// Rebuilds the filters and smoothers for a new output sample rate
    /// (the sound card changed). The queue and parameters are kept.
    pub fn set_rate(&mut self, out_rate: u32) {
        let (rx, params) = (std::mem::replace(&mut self.rx, crate::ring::ring().1), self.params.clone());
        *self = Self::new(rx, params, out_rate);
    }

    /// Oldest song frame still in the history.
    fn lo(&self) -> u64 {
        self.hist_start.max(self.hist_end.saturating_sub(HIST as u64))
    }

    fn h(&self, idx: i64, ch: usize) -> f32 {
        let i = idx.clamp(self.lo() as i64, self.hist_end as i64 - 1).max(0) as usize;
        self.hist[(i & HMASK) * 2 + ch]
    }

    /// The history at song frame `pos`, cubic-interpolated.
    fn read_hist(&self, pos: f64) -> (f32, f32) {
        let i = pos.floor() as i64;
        let t = (pos - pos.floor()) as f32;
        let at = |k: i64, c| self.h(i + k, c);
        (hermite(at(-1, 0), at(0, 0), at(1, 0), at(2, 0), t), hermite(at(-1, 1), at(0, 1), at(1, 1), at(2, 1), t))
    }

    /// Fills `l`/`r` with the deck's output (after the channel fader) and
    /// `cl`/`cr` with the same signal before the fader: what the headphones
    /// hear. All four slices have the same length.
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32], cl: &mut [f32], cr: &mut [f32]) {
        let p = self.params.clone();
        let playing = p.play.load(Relaxed);
        let rev = p.rev.load(Relaxed);
        // a seek (or a new song) moved the playhead: what was remembered is not of this timeline
        let pos0 = self.rx.position_frames();
        if pos0 != self.hist_end {
            self.hist_start = pos0;
            self.hist_end = pos0;
            self.a = None;
            self.b = None;
            self.looping = false;
            self.was_rev = false;
            p.loop_a.store(NO_LOOP, Relaxed);
            p.loop_b.store(NO_LOOP, Relaxed);
            p.loop_on.store(false, Relaxed);
            p.heard.store(NO_LOOP, Relaxed);
            p.over.store(false, Relaxed);
        }
        // the jog wheel inside a loop moves within it, playing or not
        let nudge = p.nudge.swap(0, Relaxed);
        if nudge != 0 && self.looping {
            if let (Some(a), Some(b)) = (self.a, self.b) {
                self.lpos = a as f64 + (self.lpos - a as f64 + nudge as f64).rem_euclid((b - a) as f64);
                p.heard.store(self.lpos as u64, Relaxed);
            }
        }
        // stopped and faded out: nothing to compute (the usual state of a deck)
        if !playing && self.play.v < 1e-4 {
            for s in [&mut *l, &mut *r, &mut *cl, &mut *cr] {
                s.fill(0.0);
            }
            self.peak *= 0.8;
            p.peak.set(self.peak);
            self.dry = false;
            p.waiting.store(false, Relaxed);
            return;
        }
        let avail = self.rx.available();
        // what is in the queue is the last of the song: an empty queue then is its end, not a gap
        let last = self.rx.finished();
        let (mut off, mut copied, mut ran_out) = (0usize, 0usize, false);
        let mut done = 0;
        while done < l.len() {
            let n = BLOCK.min(l.len() - done);
            // where the live playhead is, in song frames
            let cur = pos0 as f64 + off as f64 + self.frac as f64;
            // --- loop commands
            match p.loop_cmd.swap(0, Relaxed) {
                LOOP_SET_A if !self.looping => {
                    self.a = Some(cur as u64);
                    self.b = None;
                }
                LOOP_SET_B => {
                    if let Some(a) = self.a {
                        let b = cur as u64;
                        if b > a + 64 && a >= self.lo() {
                            self.b = Some(b);
                            self.looping = true;
                            self.lpos = a as f64;
                        }
                    }
                }
                LOOP_TOGGLE => {
                    if self.looping {
                        self.looping = false;
                    } else if let (Some(a), Some(b)) = (self.a, self.b) {
                        if a >= self.lo() && b <= self.hist_end {
                            self.looping = true;
                            self.lpos = a as f64;
                        } else {
                            self.a = None;
                            self.b = None;
                        }
                    }
                }
                LOOP_CLEAR => {
                    self.a = None;
                    self.b = None;
                    self.looping = false;
                }
                _ => {}
            }
            if rev && !self.was_rev {
                self.rev_pos = cur - 1.0;
            }
            self.was_rev = rev;
            p.loop_a.store(self.a.unwrap_or(NO_LOOP), Relaxed);
            p.loop_b.store(self.b.unwrap_or(NO_LOOP), Relaxed);
            p.loop_on.store(self.looping, Relaxed);

            let pitch = self.pitch.tick(p.pitch.get().clamp(-PITCH_RANGE, PITCH_RANGE));
            let step = SOURCE_RATE as f32 / self.out_rate * (1.0 + pitch);
            let trim = self.trim.tick(db_to_gain(p.trim_db.get().clamp(TRIM_RANGE_DB.0, TRIM_RANGE_DB.1)));
            self.bass.set_db(self.bass_s.tick(p.bass_db.get().clamp(KILL_DB, 6.0)));
            self.treble.set_db(self.treble_s.tick(p.treble_db.get().clamp(KILL_DB, 6.0)));
            let target_vol = p.volume.get().clamp(0.0, crate::dsp::VOLUME_MAX_GAIN);
            // flat tone controls: skip the four filters per sample
            let eq_off = self.bass.idle() && self.treble.idle();
            let dir = if rev { -1.0 } else { 1.0 };
            for i in done..done + n {
                let pg = self.play.tick(if playing { 1.0 } else { 0.0 });
                let (mut a, mut b) = (0.0, 0.0);
                if pg > 1e-4 {
                    if self.looping {
                        // the loop plays from the history; the song waits where it was
                        if let (Some(la), Some(lb)) = (self.a, self.b) {
                            (a, b) = self.read_hist(self.lpos);
                            self.lpos += dir * step as f64;
                            if self.lpos >= lb as f64 {
                                self.lpos -= (lb - la) as f64;
                            } else if self.lpos < la as f64 {
                                self.lpos += (lb - la) as f64;
                            }
                        }
                    } else {
                        if off + 4 <= avail {
                            if rev {
                                (a, b) = if self.rev_pos > self.lo() as f64 { self.read_hist(self.rev_pos) } else { (0.0, 0.0) };
                                self.rev_pos -= step as f64;
                            } else {
                                let t = self.frac;
                                let at = |k, c| self.rx.at(off + k, c);
                                a = hermite(at(0, 0), at(1, 0), at(2, 0), at(3, 0), t);
                                b = hermite(at(0, 1), at(1, 1), at(2, 1), at(3, 1), t);
                            }
                            // the song itself keeps running (slip), also under a reverse
                            self.frac += step;
                            let whole = self.frac as usize;
                            self.frac -= whole as f32;
                            off += whole;
                        } else {
                            ran_out = playing;
                        }
                    }
                }
                let pre = pg * trim;
                if eq_off {
                    a *= pre;
                    b *= pre;
                } else {
                    a = self.treble.tick(0, self.bass.tick(0, a)) * pre;
                    b = self.treble.tick(1, self.bass.tick(1, b)) * pre;
                }
                cl[i] = a;
                cr[i] = b;
                let g = self.vol.tick(target_vol);
                a *= g;
                b *= g;
                self.peak = self.peak.max(a.abs()).max(b.abs());
                l[i] = a;
                r[i] = b;
            }
            done += n;
            // remember what was consumed, before anything reads it back
            let upto = off.min(avail);
            for k in copied..upto {
                let at = ((pos0 + k as u64) as usize & HMASK) * 2;
                self.hist[at] = self.rx.at(k, 0);
                self.hist[at + 1] = self.rx.at(k, 1);
            }
            if upto > copied {
                self.hist_end = pos0 + upto as u64;
                copied = upto;
            }
        }
        self.rx.advance(off.min(avail));
        if ran_out && last {
            // played to the end: the deck stops, and so does everything that shows it playing
            p.play.store(false, Relaxed);
            p.rev.store(false, Relaxed);
            self.was_rev = false;
            p.over.store(true, Relaxed);
        }
        let dry = ran_out && !last;
        // a gap is sound that was cut: waiting for the first of it to arrive is not one
        if dry && !self.dry && self.hist_end > self.hist_start {
            p.underruns.fetch_add(1, Relaxed);
        }
        self.dry = dry;
        p.waiting.store(dry, Relaxed);
        let heard = if self.looping {
            self.lpos as u64
        } else if self.was_rev {
            self.rev_pos.max(0.0) as u64
        } else {
            NO_LOOP
        };
        p.heard.store(heard, Relaxed);
        // medidor com queda suave
        p.peak.set(self.peak);
        self.peak *= 0.8;
    }

    /// Posição da faixa em segundos.
    pub fn position_secs(&self) -> f64 {
        self.rx.position_frames() as f64 / SOURCE_RATE as f64
    }

    pub fn position(&self) -> crate::ring::Position {
        self.rx.position()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ring::ring;

    /// A deck at 44.1 kHz playing a ramp (sample value = song frame * 1e-5).
    fn ramp_deck(frames: usize) -> Deck {
        let (tx, rx) = ring();
        let data: Vec<f32> = (0..frames).flat_map(|i| [i as f32 * 1e-5, i as f32 * 1e-5]).collect();
        let mut at = 0;
        while at < data.len() {
            at += tx.push(&data[at..]) * 2;
            if at < data.len() && tx.free() == 0 {
                break;
            }
        }
        let d = Deck::new(rx, Arc::new(DeckParams::default()), SOURCE_RATE);
        d.params.play.store(true, Relaxed);
        d
    }

    fn run(d: &mut Deck, frames: usize) -> Vec<f32> {
        let mut out = Vec::new();
        let mut left = frames;
        while left > 0 {
            let n = left.min(512);
            let (mut l, mut r, mut cl, mut cr) = (vec![0.0; n], vec![0.0; n], vec![0.0; n], vec![0.0; n]);
            d.process(&mut l, &mut r, &mut cl, &mut cr);
            out.extend(l);
            left -= n;
        }
        out
    }

    #[test]
    fn loop_repeats_the_marked_region_and_exit_continues_after_it() {
        let mut d = ramp_deck(60_000);
        run(&mut d, 3000);
        d.params.loop_cmd.store(LOOP_SET_A, Relaxed);
        run(&mut d, 4000);
        d.params.loop_cmd.store(LOOP_SET_B, Relaxed);
        run(&mut d, 32);
        let (a, b) = (d.params.loop_a.load(Relaxed), d.params.loop_b.load(Relaxed));
        let period = (b - a) as usize;
        assert!((3000..5000).contains(&period), "a={a} b={b}");
        let out = run(&mut d, period * 3 + 100);
        assert!(d.params.loop_on.load(Relaxed));
        // the second pass of the loop equals the first
        for i in 100..period - 100 {
            assert!((out[i] - out[i + period]).abs() < 2e-5, "i={i}: {} vs {}", out[i], out[i + period]);
        }
        // and it stays inside the marked region
        assert!(out.iter().skip(8).all(|&v| v >= a as f32 * 1e-5 - 3e-5 && v <= b as f32 * 1e-5 + 3e-5));
        // leaving the loop goes on from where the song was (after B), not from A
        d.params.loop_cmd.store(LOOP_TOGGLE, Relaxed);
        let after = run(&mut d, 400);
        assert!(after[200] > b as f32 * 1e-5 - 4e-4, "continues at the end of the loop: {}", after[200]);
        d.params.loop_cmd.store(LOOP_CLEAR, Relaxed);
        run(&mut d, 64);
        assert_eq!(d.params.loop_a.load(Relaxed), NO_LOOP);
    }

    #[test]
    fn reverse_plays_the_song_backwards_and_jumps_back_in_time() {
        let mut d = ramp_deck(60_000);
        run(&mut d, 8000);
        d.params.rev.store(true, Relaxed);
        let out = run(&mut d, 2000);
        assert!(out[1000] < out[200] - 0.005, "values fall while reversed: {} -> {}", out[200], out[1000]);
        d.params.rev.store(false, Relaxed);
        let after = run(&mut d, 600);
        // slip: the song kept running, so forward play resumes ahead of where the reverse ended
        assert!(after[300] > out[1999] + 0.02, "{} vs {}", after[300], out[1999]);
        assert!(after[500] > after[300], "forward again");
    }

    #[test]
    fn the_position_heard_follows_the_loop_and_the_wheel_moves_inside_it() {
        let mut d = ramp_deck(60_000);
        run(&mut d, 3000);
        assert_eq!(d.params.heard.load(Relaxed), NO_LOOP);
        d.params.loop_cmd.store(LOOP_SET_A, Relaxed);
        run(&mut d, 4000);
        d.params.loop_cmd.store(LOOP_SET_B, Relaxed);
        run(&mut d, 32);
        let (a, b) = (d.params.loop_a.load(Relaxed), d.params.loop_b.load(Relaxed));
        let mut seen = Vec::new();
        for _ in 0..40 {
            run(&mut d, 512);
            seen.push(d.params.heard.load(Relaxed));
        }
        assert!(seen.iter().all(|&h| h >= a && h < b), "{seen:?} not in {a}..{b}");
        assert!(seen.windows(2).any(|w| w[1] < w[0]), "it wraps back to A");
        d.params.play.store(false, Relaxed);
        run(&mut d, 4096);
        let before = d.params.heard.load(Relaxed);
        d.params.nudge.store(100, Relaxed);
        run(&mut d, 64);
        let after = d.params.heard.load(Relaxed);
        assert_eq!((after + (b - a) - before) % (b - a), 100);
    }

    #[test]
    fn the_deck_stops_by_itself_when_the_song_is_over() {
        let (tx, rx) = ring();
        tx.push(&vec![0.5; 2 * 10_000]);
        tx.finish();
        let mut d = Deck::new(rx, Arc::new(DeckParams::default()), SOURCE_RATE);
        d.params.play.store(true, Relaxed);
        d.params.rev.store(true, Relaxed);
        run(&mut d, 9_000);
        assert!(d.params.play.load(Relaxed) && !d.params.over.load(Relaxed), "not yet");
        run(&mut d, 2_000);
        assert!(!d.params.play.load(Relaxed), "the song ended: PLAY goes off");
        assert!(d.params.over.load(Relaxed) && !d.params.rev.load(Relaxed));
        assert_eq!(d.params.underruns.load(Relaxed), 0, "the end of a song is not a gap");
        assert_eq!(d.params.heard.load(Relaxed), NO_LOOP);
        // and it stays where it ended
        let at = d.position_secs();
        run(&mut d, 5_000);
        assert!((at - 10_000.0 / SOURCE_RATE as f64).abs() < 0.001 && d.position_secs() == at, "{at}");
        // from the top: the seek is announced, PLAY is pressed at once, and only then does the source answer
        tx.reopen();
        d.params.play.store(true, Relaxed);
        run(&mut d, 600);
        assert!(d.params.play.load(Relaxed), "PLAY right after the seek is not swallowed by the old end");
        assert!(d.params.waiting.load(Relaxed));
        tx.flush(0);
        tx.push(&vec![0.5; 2 * 10_000]);
        let out = run(&mut d, 3_000);
        assert!(out[2_900] > 0.4 && d.params.play.load(Relaxed) && !d.params.over.load(Relaxed) && !d.params.waiting.load(Relaxed));
    }

    #[test]
    fn a_loop_near_the_end_goes_on_after_the_source_has_finished() {
        let (tx, rx) = ring();
        tx.push(&vec![0.5; 2 * 10_000]);
        tx.finish();
        let mut d = Deck::new(rx, Arc::new(DeckParams::default()), SOURCE_RATE);
        d.params.play.store(true, Relaxed);
        run(&mut d, 6_000);
        d.params.loop_cmd.store(LOOP_SET_A, Relaxed);
        run(&mut d, 2_000);
        d.params.loop_cmd.store(LOOP_SET_B, Relaxed);
        run(&mut d, 40_000);
        assert!(d.params.play.load(Relaxed) && d.params.loop_on.load(Relaxed), "the loop holds the song");
        d.params.loop_cmd.store(LOOP_TOGGLE, Relaxed);
        run(&mut d, 4_000);
        assert!(!d.params.play.load(Relaxed) && d.params.over.load(Relaxed), "let go, it plays out and stops");
    }

    #[test]
    fn a_gap_is_counted_once_and_waiting_for_the_first_audio_is_not_one() {
        let (tx, rx) = ring();
        let mut d = Deck::new(rx, Arc::new(DeckParams::default()), SOURCE_RATE);
        d.params.play.store(true, Relaxed);
        run(&mut d, 5_000);
        assert!(d.params.waiting.load(Relaxed) && d.params.play.load(Relaxed), "PLAY waits for the song");
        assert_eq!(d.params.underruns.load(Relaxed), 0);
        for gaps in 1..=2 {
            tx.push(&vec![0.5; 2 * 3_000]);
            run(&mut d, 2_000);
            assert!(!d.params.waiting.load(Relaxed));
            run(&mut d, 20_000);
            assert_eq!(d.params.underruns.load(Relaxed), gaps, "one cut, one gap, however long it lasts");
        }
        assert!(d.params.play.load(Relaxed), "a gap does not stop the deck");
    }

    #[test]
    fn a_seek_forgets_the_history_and_the_loop() {
        let mut d = ramp_deck(60_000);
        run(&mut d, 3000);
        d.params.loop_cmd.store(LOOP_SET_A, Relaxed);
        run(&mut d, 1000);
        d.params.loop_cmd.store(LOOP_SET_B, Relaxed);
        run(&mut d, 64);
        assert!(d.params.loop_on.load(Relaxed));
        // the source moves the playhead: a flush
        let (tx, rx) = ring();
        d.rx = rx;
        tx.flush(30_000);
        tx.push(&vec![0.1; 20_000]);
        run(&mut d, 600);
        assert!(!d.params.loop_on.load(Relaxed));
        assert_eq!(d.params.loop_a.load(Relaxed), NO_LOOP);
    }
}
