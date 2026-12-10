//! The master's spectrum, for the LED display: a bank of 1/3-octave band-pass
//! filters (31.6 Hz to 15.8 kHz) over the mixed output. Each block it publishes
//! the level of every band in dB (0 dB = a full-scale sine at the band's
//! centre). It only listens: nothing here changes the sound.

use crate::atomic::AtomicF32;

pub const BANDS: usize = 28;
/// What a silent band reads.
pub const FLOOR_DB: f32 = -100.0;

/// Centre of band `i`: 1 kHz · 10^((i - 15) / 10), the standard base-10 thirds.
pub fn centre_hz(i: usize) -> f64 {
    1000.0 * 10f64.powf((i as f64 - 15.0) / 10.0)
}

/// Two identical band-pass sections in a row (fourth order): steeper skirts,
/// so a tone lights its own band and little else.
#[derive(Clone, Copy, Default)]
struct Band {
    b0: f64,
    a1: f64,
    a2: f64,
    z: [f64; 4],
}

pub struct Analyzer {
    bands: [Band; BANDS],
    rate: f64,
}

impl Analyzer {
    pub fn new(rate: u32) -> Self {
        let mut a = Self { bands: [Band::default(); BANDS], rate: rate as f64 };
        a.set_rate(rate);
        a
    }

    pub fn set_rate(&mut self, rate: u32) {
        self.rate = rate as f64;
        // 1/3 octave: Q = 1 / (2 sinh(ln2/2 · 1/3)); two sections in a row narrow the
        // pass band by ~0.644, so each one is made that much wider
        let q = 1.0 / (2.0 * (std::f64::consts::LN_2 / 2.0 / 3.0).sinh()) * 0.644;
        for (i, b) in self.bands.iter_mut().enumerate() {
            let w0 = std::f64::consts::TAU * centre_hz(i) / self.rate;
            if centre_hz(i) > self.rate * 0.45 {
                *b = Band::default(); // above what the card carries: reads the floor
                continue;
            }
            let alpha = w0.sin() / (2.0 * q);
            let a0 = 1.0 + alpha;
            *b = Band { b0: alpha / a0, a1: -2.0 * w0.cos() / a0, a2: (1.0 - alpha) / a0, z: [0.0; 4] };
        }
    }

    /// Runs one block of mono samples through the bank and writes each band's level (dB) to `out`.
    pub fn run(&mut self, mono: &[f32], out: &[AtomicF32; BANDS]) {
        if mono.is_empty() {
            return;
        }
        for (b, o) in self.bands.iter_mut().zip(out) {
            if b.b0 == 0.0 {
                o.set(FLOOR_DB);
                continue;
            }
            let [mut z1, mut z2, mut w1, mut w2] = b.z;
            let mut sum = 0.0f64;
            for &x in mono {
                let x = x as f64;
                // two sections, transposed direct form II; b1 = 0, b2 = -b0
                let y = b.b0 * x + z1;
                z1 = z2 - b.a1 * y;
                z2 = -b.b0 * x - b.a2 * y;
                let v = b.b0 * y + w1;
                w1 = w2 - b.a1 * v;
                w2 = -b.b0 * y - b.a2 * v;
                sum += v * v;
            }
            b.z = [z1, z2, w1, w2];
            // mean square of a sine of amplitude A is A²/2: scale so a full-scale sine is 0 dB
            let db = 10.0 * (2.0 * sum / mono.len() as f64 + 1e-12).log10();
            o.set((db as f32).max(FLOOR_DB));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_sine(hz: f64, amp: f32, rate: u32, secs: f64) -> Vec<f32> {
        let mut a = Analyzer::new(rate);
        let out: [AtomicF32; BANDS] = std::array::from_fn(|_| AtomicF32::new(FLOOR_DB));
        let n = (rate as f64 * secs) as usize;
        let x: Vec<f32> = (0..n).map(|i| amp * (std::f64::consts::TAU * hz * i as f64 / rate as f64).sin() as f32).collect();
        for c in x.chunks(512) {
            a.run(c, &out);
        }
        out.iter().map(|o| o.get()).collect()
    }

    #[test]
    fn a_sine_lights_its_own_band_at_its_own_level_and_not_its_neighbours() {
        for rate in [44_100, 48_000] {
            let v = run_sine(1000.0, 0.5, rate, 1.0);
            let own = 15;
            assert!((v[own] - 20.0 * 0.5f32.log10()).abs() < 0.6, "{} dB at {rate}", v[own]);
            // fourth order per band: the next band hears much less, an octave away far less
            assert!(v[own + 1] < v[own] - 5.0 && v[own - 1] < v[own] - 5.0, "{:?}", &v[13..18]);
            assert!(v[own + 3] < v[own] - 20.0 && v[own - 3] < v[own] - 20.0, "{:?}", &v[11..20]);
        }
    }

    #[test]
    fn low_and_high_bands_work_too() {
        let v = run_sine(63.0, 1.0, 48_000, 2.0);
        let want = (0..BANDS).min_by(|a, b| (centre_hz(*a) - 63.0).abs().total_cmp(&(centre_hz(*b) - 63.0).abs())).unwrap();
        let loud = (0..BANDS).max_by(|a, b| v[*a].total_cmp(&v[*b])).unwrap();
        assert_eq!(loud, want);
        let v = run_sine(12_500.0, 1.0, 48_000, 0.5);
        let loud = (0..BANDS).max_by(|a, b| v[*a].total_cmp(&v[*b])).unwrap();
        assert!((centre_hz(loud) - 12_500.0).abs() < 1500.0);
    }

    #[test]
    fn silence_reads_the_floor() {
        let v = run_sine(1000.0, 0.0, 44_100, 0.2);
        assert!(v.iter().all(|d| *d <= -99.0));
    }
}
