//! The waveform preview of the song on a deck: 720 peak bars over the whole
//! track, filled in as the PCM goes by (a file is scanned at once, a Spotify
//! stream fills in as it is decoded). Lock-free: the sources write, the
//! interface reads.

use std::sync::atomic::{
    AtomicU8, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};

/// Bars around the disc.
pub const BARS: usize = 720;

pub struct Wave {
    total: AtomicU64,
    generation: AtomicU64,
    peaks: Box<[AtomicU8]>,
}

impl Default for Wave {
    fn default() -> Self {
        Self { total: 0.into(), generation: 0.into(), peaks: (0..BARS).map(|_| AtomicU8::new(0)).collect() }
    }
}

impl Wave {
    /// A new song of `total_frames` (44.1 kHz) begins: the bars are cleared.
    /// Returns the generation a scanner must present to keep writing.
    pub fn reset(&self, total_frames: u64) -> u64 {
        let g = self.generation.fetch_add(1, Release) + 1;
        self.total.store(total_frames, Release);
        for p in self.peaks.iter() {
            p.store(0, Relaxed);
        }
        g
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Acquire)
    }

    pub fn total(&self) -> u64 {
        self.total.load(Acquire)
    }

    /// Folds interleaved stereo frames that start at track frame `start` into
    /// the bars. Ignored when `generation` is stale or the length is unknown.
    pub fn add(&self, generation: u64, start: u64, interleaved: &[f32]) {
        let total = self.total.load(Acquire);
        if total == 0 || generation != self.generation.load(Acquire) {
            return;
        }
        let (mut bar, mut peak) = (usize::MAX, 0f32);
        let flush = |bar: usize, peak: f32| {
            if bar < BARS && peak > 0.0 {
                let v = (peak.min(1.0).sqrt() * 255.0) as u8;
                self.peaks[bar].fetch_max(v, Relaxed);
            }
        };
        for (i, f) in interleaved.chunks_exact(2).enumerate() {
            let b = (((start + i as u64) as u128 * BARS as u128) / total as u128) as usize;
            if b != bar {
                flush(bar, peak);
                (bar, peak) = (b, 0.0);
            }
            peak = peak.max(f[0].abs()).max(f[1].abs());
        }
        flush(bar, peak);
    }

    /// Bar `i`, 0..1 (square-root companded, so quiet passages still show).
    pub fn bar(&self, i: usize) -> f32 {
        self.peaks.get(i).map_or(0.0, |p| p.load(Relaxed) as f32 / 255.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_follow_the_song_and_stale_writers_are_ignored() {
        let w = Wave::default();
        let g = w.reset(BARS as u64 * 100);
        // loud first half, silent second half
        let loud: Vec<f32> = vec![0.5; 2 * BARS * 50];
        w.add(g, 0, &loud);
        assert!(w.bar(10) > 0.5 && w.bar(BARS / 2 - 1) > 0.5);
        assert_eq!(w.bar(BARS - 1), 0.0);
        w.reset(BARS as u64 * 100);
        assert_eq!(w.bar(10), 0.0, "cleared by the new song");
        w.add(g, 0, &loud);
        assert_eq!(w.bar(10), 0.0, "an old scanner no longer writes");
    }
}
