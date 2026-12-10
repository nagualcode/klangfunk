//! The headphone card's side of a two-card setup.
//!
//! The master card's callback drives the mixer and pushes the cue bus into a
//! queue at the source rate. This reader runs on the *other* card's callback
//! and turns that queue into audio at the card's own rate. The two cards have
//! separate crystals (tens of ppm apart), so the queue would slowly fill or
//! drain; the reader holds its fill near a target by playing a hair faster or
//! slower (at most ±0.5%), never by dropping or repeating frames.
//!
//! Choices (see docs/DESIGN.md, "Two sound cards"):
//! - the fill is low-passed, because one callback sees the queue just after the
//!   master pushed a block and the next just before: the raw value is a
//!   sawtooth that would wobble the pitch;
//! - interpolation is Catmull-Rom (cubic), not linear, so a 44.1 kHz queue on
//!   a 48 kHz card does not dull the highs or fold them back;
//! - the target delay is short by default and grows itself after an underrun,
//!   up to a cap, so a slow machine ends up safe without being asked.

use crate::ring::RingRx;

/// How fast the fill estimate follows the queue (seconds).
const FILL_TAU: f64 = 0.5;
/// The most the playback speed is trimmed to hold the fill.
const MAX_TRIM: f64 = 0.005;
/// What an underrun adds to the target delay.
const GROW: f64 = 1.25;
/// The target never grows past this (seconds).
const MAX_DELAY: f64 = 0.25;

pub struct CueReader {
    rx: RingRx,
    /// Source frames per device frame when the clocks agree.
    base: f64,
    dev_rate: f64,
    /// The wanted queue fill, in source frames (grows after underruns).
    target: f64,
    max_target: f64,
    pos: f64,
    fill: f64,
    primed: bool,
    /// How many times the queue ran dry since the reader was made.
    pub underruns: u32,
}

impl CueReader {
    /// `src_rate`: the queue's rate; `dev_rate`: this card's; `delay_ms`: the
    /// wanted headphone delay on top of the card's own buffer.
    pub fn new(rx: RingRx, src_rate: u32, dev_rate: u32, delay_ms: u32) -> Self {
        let target = (src_rate as f64 * delay_ms as f64 / 1000.0).max(64.0);
        Self { rx, base: src_rate as f64 / dev_rate as f64, dev_rate: dev_rate as f64, target, max_target: (src_rate as f64 * MAX_DELAY).max(target), pos: 0.0, fill: 0.0, primed: false, underruns: 0 }
    }

    /// The current target delay in source frames.
    pub fn target_frames(&self) -> f64 {
        self.target
    }

    /// Fills `out` (interleaved, `channels` wide; channels past the second get silence).
    pub fn render(&mut self, out: &mut [f32], channels: usize) {
        let frames = out.len() / channels.max(1);
        let avail = self.rx.available();
        // never aim below what two device buffers need
        let want = self.target.max(2.0 * frames as f64 * self.base + 4.0);
        if !self.primed {
            if (avail as f64) < want {
                out.fill(0.0);
                return;
            }
            (self.primed, self.fill, self.pos) = (true, avail as f64, 0.0);
        }
        self.fill += (avail as f64 - self.fill) * self.alpha(frames);
        let trim = ((self.fill - want) / want).clamp(-1.0, 1.0) * MAX_TRIM;
        let ratio = self.base * (1.0 + trim);
        for (n, f) in out.chunks_mut(channels).enumerate() {
            let i = self.pos as usize;
            if i + 3 >= avail {
                // ran dry: silence for the rest of this buffer, refill, and wait a bit longer next time
                for g in out[n * channels..].iter_mut() {
                    *g = 0.0;
                }
                self.primed = false;
                self.underruns += 1;
                self.target = (self.target * GROW).min(self.max_target);
                break;
            }
            let t = (self.pos - i as f64) as f32;
            for ch in 0..2.min(channels) {
                // the span between frames i+1 and i+2 (i and i+3 are its neighbours)
                f[ch] = cubic(self.rx.at(i, ch), self.rx.at(i + 1, ch), self.rx.at(i + 2, ch), self.rx.at(i + 3, ch), t);
            }
            f[2.min(channels)..].fill(0.0);
            self.pos += ratio;
        }
        let used = (self.pos as usize).min(avail);
        self.rx.advance(used);
        self.pos -= used as f64;
    }

    fn alpha(&self, frames: usize) -> f64 {
        1.0 - (-(frames as f64 / self.dev_rate) / FILL_TAU).exp()
    }
}

/// Catmull-Rom between `p1` and `p2` at `t` (0..1).
#[inline]
fn cubic(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
    let c1 = 0.5 * (p2 - p0);
    let c2 = p0 - 2.5 * p1 + 2.0 * p2 - 0.5 * p3;
    let c3 = 0.5 * (p3 - p0) + 1.5 * (p1 - p2);
    ((c3 * t + c2) * t + c1) * t + p1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ring::ring;

    /// Two cards, two clocks: the master pushes `m`-frame blocks at
    /// `src * (1 + src_ppm)`, the headphone card pulls `d`-frame buffers at
    /// `dev * (1 + dev_ppm)`. Runs `secs` of card time and returns the reader,
    /// the biggest sample-to-sample step after priming and the queue's range.
    fn run(src: u32, dev: u32, src_ppm: f64, dev_ppm: f64, m: usize, d: usize, delay_ms: u32, secs: f64) -> (CueReader, f32, (usize, usize)) {
        let (tx, rx) = ring();
        let mut reader = CueReader::new(rx, src, dev, delay_ms);
        let (src_hz, dev_hz) = (src as f64 * (1.0 + src_ppm * 1e-6), dev as f64 * (1.0 + dev_ppm * 1e-6));
        let (mut t_m, mut t_d, mut phase) = (0.0f64, 0.0f64, 0.0f64);
        let w = 2.0 * std::f64::consts::PI * 440.0 / src as f64;
        let (mut block, mut out) = (vec![0.0f32; m * 2], vec![0.0f32; d * 2]);
        let (mut last, mut max_step, mut seen_audio) = (0.0f32, 0.0f32, false);
        let (mut lo, mut hi) = (usize::MAX, 0usize);
        while t_d < secs {
            if t_m <= t_d {
                for f in block.chunks_mut(2) {
                    f[0] = (0.5 * phase.sin()) as f32;
                    f[1] = f[0];
                    phase += w;
                }
                assert_eq!(tx.push(&block), m, "the queue overflowed");
                t_m += m as f64 / src_hz;
            } else {
                reader.render(&mut out, 2);
                for f in out.chunks(2) {
                    if f[0] != 0.0 {
                        if seen_audio {
                            max_step = max_step.max((f[0] - last).abs());
                        }
                        seen_audio = true;
                    }
                    last = f[0];
                }
                t_d += d as f64 / dev_hz;
            }
            if seen_audio && t_d > 1.0 {
                let a = tx.free();
                let held = (1usize << 17) - a;
                lo = lo.min(held);
                hi = hi.max(held);
            }
        }
        (reader, max_step, (lo, hi))
    }

    // 440 Hz at 0.5: the steepest step between samples is 2π·440/48000·0.5 ≈ 0.029
    const CLEAN: f32 = 0.05;

    #[test]
    fn same_rate_cards_ten_minutes_apart_by_100_ppm_never_run_dry_or_click() {
        let (r, step, (lo, hi)) = run(44_100, 44_100, 0.0, 100.0, 512, 256, 40, 600.0);
        assert_eq!(r.underruns, 0);
        assert!(step < CLEAN, "click: {step}");
        assert!(lo > 500 && hi < 4000, "queue wandered: {lo}..{hi}");
    }

    #[test]
    fn a_48k_card_with_the_clocks_100_ppm_the_other_way() {
        let (r, step, (lo, hi)) = run(44_100, 48_000, 100.0, -100.0, 512, 480, 40, 600.0);
        assert_eq!(r.underruns, 0);
        assert!(step < CLEAN, "click: {step}");
        assert!(lo > 500 && hi < 4000, "queue wandered: {lo}..{hi}");
    }

    #[test]
    fn the_queue_draining_the_other_way_is_held_too() {
        // the headphone card is faster than the master: without the trim the queue runs dry in ~9 s
        let (r, step, (lo, hi)) = run(44_100, 48_000, -100.0, 100.0, 512, 480, 40, 600.0);
        assert_eq!(r.underruns, 0);
        assert!(step < CLEAN, "click: {step}");
        assert!(lo > 500 && hi < 4000, "queue wandered: {lo}..{hi}");
    }

    #[test]
    fn a_short_delay_holds_when_the_blocks_are_small() {
        let (r, step, _) = run(44_100, 48_000, 0.0, 50.0, 256, 128, 20, 300.0);
        assert_eq!(r.underruns, 0);
        assert!(step < CLEAN);
    }

    #[test]
    fn a_too_short_delay_for_big_blocks_raises_itself_and_then_stays_up() {
        // 1024-frame master blocks cannot be served by a 10 ms target
        let (r, _, _) = run(44_100, 44_100, 0.0, 30.0, 1024, 128, 10, 120.0);
        assert!(r.underruns > 0, "the test expects the first target to be too short");
        assert!(r.target_frames() > 441.0 * 1.2);
        // and it stopped: not still failing at the end
        let (r2, _, _) = run(44_100, 44_100, 0.0, 30.0, 1024, 128, 10, 600.0);
        assert!(r2.underruns <= r.underruns + 2, "{} then {}", r.underruns, r2.underruns);
    }

    #[test]
    fn cubic_passes_through_its_points_and_keeps_a_line_straight() {
        assert_eq!(cubic(0.0, 1.0, 2.0, 3.0, 0.0), 1.0);
        assert!((cubic(0.0, 1.0, 2.0, 3.0, 1.0) - 2.0).abs() < 1e-6);
        assert!((cubic(0.0, 1.0, 2.0, 3.0, 0.25) - 1.25).abs() < 1e-6);
    }
}
