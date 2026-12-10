//! Soma dos dois decks com crossfader e saída mestre.

use crate::{
    atomic::AtomicF32,
    deck::{Deck, DeckParams},
    dsp::db_to_gain,
};
use std::sync::{Arc, atomic::Ordering::Relaxed};

/// Fração do curso, de cada lado do centro, em que o outro canal ainda se ouve.
/// Passado isso ele está mudo: os últimos 20 % do trilho de cada ponta são de um canal só.
pub const CROSSFADE_REACH: f32 = 0.6;

/// Ganhos (A, B) do crossfader `x`, de -1 (só A) a 1 (só B). Potência
/// constante: `a² + b² = 1`, então a soma não faz buraco nem pico no meio
/// (no centro cada lado fica em ~0,71). A transição toda acontece dentro de
/// `±CROSSFADE_REACH`. A interface desenha o círculo e o quadrado com
/// exatamente estes tamanhos.
pub fn crossfade_gains(x: f32) -> (f32, f32) {
    let x = (x / CROSSFADE_REACH).clamp(-1.0, 1.0);
    let t = (x + 1.0) * 0.5 * std::f32::consts::FRAC_PI_2;
    (t.cos(), t.sin())
}

/// The crossfader's curve: how the two channels share the travel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Curve {
    /// Constant power within the middle 60%; the ends are one channel only.
    #[default]
    Blend,
    /// Constant power over the whole travel: the longest, softest transition.
    Smooth,
    /// Gains move in straight lines: a little quieter in the middle.
    Linear,
    /// Both channels full in the middle; each fades only past it (the "mix" curve).
    Dipless,
    /// The scratch curve: each channel is full almost to the other end, then cuts.
    Cut,
}

impl Curve {
    /// (curve, the name it is saved as, the name on screen)
    pub const ALL: [(Curve, &'static str, &'static str); 5] = [
        (Curve::Blend, "blend", "Blend"),
        (Curve::Smooth, "smooth", "Constant power"),
        (Curve::Linear, "linear", "Linear"),
        (Curve::Dipless, "dipless", "Mix (no dip)"),
        (Curve::Cut, "cut", "Scratch cut"),
    ];

    pub fn from_id(id: &str) -> Self {
        Self::ALL.iter().find(|c| c.1 == id).map(|c| c.0).unwrap_or_default()
    }

    /// Gains (A, B) at crossfader position `x`, -1 (only A) to 1 (only B).
    pub fn gains(self, x: f32) -> (f32, f32) {
        let x = x.clamp(-1.0, 1.0);
        let t = (x + 1.0) * 0.5;
        let power = |t: f32| {
            let a = t * std::f32::consts::FRAC_PI_2;
            // the ends are exactly silent (cos of a rounded π/2 is not quite zero)
            (if t >= 1.0 { 0.0 } else { a.cos() }, a.sin())
        };
        match self {
            Curve::Blend => crossfade_gains(x),
            Curve::Smooth => power(t),
            Curve::Linear => (1.0 - t, t),
            Curve::Dipless => ((2.0 * (1.0 - t)).min(1.0), (2.0 * t).min(1.0)),
            Curve::Cut => (((1.0 - t) / 0.05).min(1.0), (t / 0.05).min(1.0)),
        }
    }
}

#[derive(Debug)]
pub struct MixerParams {
    pub crossfader: AtomicF32,
    /// Index into `Curve::ALL`.
    pub curve: std::sync::atomic::AtomicU32,
    pub master_db: AtomicF32,
    pub peak: AtomicF32,
    /// Headphone volume, in dB.
    pub cue_db: AtomicF32,
    /// The level of each 1/3-octave band of the main mix (dB), for the display.
    pub bands: [AtomicF32; crate::analyzer::BANDS],
}

impl MixerParams {
    pub fn curve(&self) -> Curve {
        Curve::ALL.get(self.curve.load(Relaxed) as usize).map(|c| c.0).unwrap_or_default()
    }

    pub fn set_curve(&self, c: Curve) {
        self.curve.store(Curve::ALL.iter().position(|x| x.0 == c).unwrap_or(0) as u32, Relaxed);
    }
}

impl Default for MixerParams {
    fn default() -> Self {
        Self {
            crossfader: AtomicF32::new(0.0),
            curve: Default::default(),
            master_db: AtomicF32::new(0.0),
            peak: AtomicF32::new(0.0),
            cue_db: AtomicF32::new(-6.0),
            bands: std::array::from_fn(|_| AtomicF32::new(crate::analyzer::FLOOR_DB)),
        }
    }
}

const MAX_FRAMES: usize = 4096;

/// Where the headphone (cue) signal goes. Works the same on every platform:
/// it only decides which channels of the open output get which bus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CueRoute {
    /// No headphone output.
    #[default]
    Off,
    /// A second stereo pair of the same device (0 = channels 1+2, 1 = 3+4, …).
    Pair(usize),
    /// One stereo output shared: the headphones get the left channel and the
    /// house gets the right one, both as mono (for a splitter cable).
    SplitMono,
    /// Another sound card (or output) entirely: the engine opens a second
    /// stream and the cue bus travels to it through a queue.
    Device,
}

/// Which channels carry which bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Route {
    /// Stereo pair of the main mix (0 = channels 1+2).
    pub master_pair: usize,
    pub cue: CueRoute,
}

impl Default for Route {
    fn default() -> Self {
        Self { master_pair: 0, cue: CueRoute::Off }
    }
}

impl Route {
    /// How many output channels this route needs.
    pub fn channels_needed(&self) -> usize {
        let cue = match self.cue {
            CueRoute::Pair(p) => 2 * p + 2,
            _ => 0,
        };
        (2 * self.master_pair + 2).max(cue).max(2)
    }
}

pub struct Mixer {
    pub decks: [Deck; 2],
    pub params: Arc<MixerParams>,
    pub route: Route,
    /// Where the cue bus goes when the route is `Device`.
    pub cue_tx: Option<crate::ring::RingTx>,
    cue_scratch: Vec<f32>,
    analyzer: crate::analyzer::Analyzer,
    was_listening: bool,
    mono: Vec<f32>,
    buf: [Vec<f32>; 8],
    xf: (f32, f32),
    /// The preview deck: heard only in the headphones, never in the main mix.
    pub preview: Option<Deck>,
    pbuf: [Vec<f32>; 4],
}

/// Limitador suave: transparente até 0,8, assintótico em 1,0.
#[inline]
fn soft_clip(x: f32) -> f32 {
    let s = x.abs();
    if s <= 0.8 { x } else { x.signum() * (0.8 + 0.2 * ((s - 0.8) / 0.2).tanh()) }
}

impl Mixer {
    pub fn new(decks: [Deck; 2], params: Arc<MixerParams>) -> Self {
        Self { decks, params, route: Route::default(), cue_tx: None, cue_scratch: vec![0.0; MAX_FRAMES * 2], analyzer: crate::analyzer::Analyzer::new(48_000), was_listening: false, mono: vec![0.0; MAX_FRAMES], buf: std::array::from_fn(|_| vec![0.0; MAX_FRAMES]), xf: crossfade_gains(0.0), preview: None, pbuf: std::array::from_fn(|_| vec![0.0; MAX_FRAMES]) }
    }

    pub fn deck_params(&self) -> [Arc<DeckParams>; 2] {
        [self.decks[0].params.clone(), self.decks[1].params.clone()]
    }

    /// The sound card changed its sample rate.
    pub fn set_rate(&mut self, rate: u32) {
        for d in self.decks.iter_mut().chain(self.preview.as_mut()) {
            d.set_rate(rate);
        }
        self.analyzer.set_rate(rate);
    }

    /// Writes `out`, interleaved with `channels` channels, following `self.route`.
    pub fn render(&mut self, out: &mut [f32], channels: usize) {
        let channels = channels.max(1);
        let route = self.route;
        let cue_on = [self.decks[0].params.cue.load(Relaxed), self.decks[1].params.cue.load(Relaxed)];
        let preview_cue = self.preview.as_ref().is_some_and(|p| p.params.cue.load(Relaxed));
        let mut peak = 0f32;
        let listening = self.decks.iter().any(|d| d.params.play.load(Relaxed)) || self.params.peak.get() > 1e-4;
        for chunk in out.chunks_mut(MAX_FRAMES * channels) {
            let frames = chunk.len() / channels;
            let [al, ar, bl, br, acl, acr, bcl, bcr] = &mut self.buf;
            self.decks[0].process(&mut al[..frames], &mut ar[..frames], &mut acl[..frames], &mut acr[..frames]);
            self.decks[1].process(&mut bl[..frames], &mut br[..frames], &mut bcl[..frames], &mut bcr[..frames]);
            let [pl, pr, pcl, pcr] = &mut self.pbuf;
            match &mut self.preview {
                Some(p) => p.process(&mut pl[..frames], &mut pr[..frames], &mut pcl[..frames], &mut pcr[..frames]),
                None => {
                    pcl[..frames].fill(0.0);
                    pcr[..frames].fill(0.0);
                }
            }
            let target = self.params.curve().gains(self.params.crossfader.get());
            let master = db_to_gain(self.params.master_db.get());
            let cue_gain = db_to_gain(self.params.cue_db.get());
            let (x0, x1) = self.xf;
            let (mp, mono_out) = (route.master_pair, channels < 2 * route.master_pair + 2);
            chunk.fill(0.0);
            let to_device = route.cue == CueRoute::Device && self.cue_tx.is_some();
            for i in 0..frames {
                // rampa do crossfader dentro do bloco, sem degrau
                let k = (i + 1) as f32 / frames as f32;
                let (ga, gb) = (x0 + (target.0 - x0) * k, x1 + (target.1 - x1) * k);
                let l = soft_clip((al[i] * ga + bl[i] * gb) * master);
                let r = soft_clip((ar[i] * ga + br[i] * gb) * master);
                peak = peak.max(l.abs()).max(r.abs());
                self.mono[i] = 0.5 * (l + r);
                let (mut cl, mut cr) = (0.0, 0.0);
                if cue_on[0] {
                    cl += acl[i];
                    cr += acr[i];
                }
                if cue_on[1] {
                    cl += bcl[i];
                    cr += bcr[i];
                }
                if preview_cue {
                    cl += pcl[i];
                    cr += pcr[i];
                }
                let (cl, cr) = (soft_clip(cl * cue_gain), soft_clip(cr * cue_gain));
                if to_device {
                    self.cue_scratch[2 * i] = cl;
                    self.cue_scratch[2 * i + 1] = cr;
                }
                let f = &mut chunk[i * channels..(i + 1) * channels];
                match route.cue {
                    CueRoute::SplitMono if channels >= 2 => {
                        f[0] = 0.5 * (cl + cr);
                        f[1] = 0.5 * (l + r);
                    }
                    cue => {
                        if mono_out {
                            f[0] = 0.5 * (l + r);
                        } else {
                            f[2 * mp] = l;
                            f[2 * mp + 1] = r;
                        }
                        if let CueRoute::Pair(c) = cue {
                            if c != mp && channels >= 2 * c + 2 {
                                f[2 * c] = cl;
                                f[2 * c + 1] = cr;
                            }
                        }
                    }
                }
            }
            if to_device {
                if let Some(tx) = &self.cue_tx {
                    tx.push(&self.cue_scratch[..frames * 2]);
                }
            }
            self.xf = target;
            // the display listens to the main mix; with nothing playing, it reads silence
            if listening {
                self.analyzer.run(&self.mono[..frames], &self.params.bands);
            }
        }
        if !listening && self.was_listening {
            for b in &self.params.bands {
                b.set(crate::analyzer::FLOOR_DB);
            }
        }
        self.was_listening = listening;
        self.params.peak.set(peak);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossfader_keeps_power_constant() {
        for i in 0..=20 {
            let (a, b) = crossfade_gains(-1.0 + i as f32 * 0.1);
            assert!((a * a + b * b - 1.0).abs() < 1e-5);
        }
        assert_eq!(crossfade_gains(-1.0).1, 0.0);
        assert!(crossfade_gains(1.0).0.abs() < 1e-6);
        let (a, b) = crossfade_gains(0.0);
        assert!((a - 0.7071).abs() < 1e-3 && (b - 0.7071).abs() < 1e-3);
        assert_eq!(crossfade_gains(5.0), crossfade_gains(1.0));
        // every curve: one channel only at each end, and A only ever goes down as B goes up
        for (curve, id, _) in Curve::ALL {
            assert_eq!(Curve::from_id(id), curve);
            let (l, r) = (curve.gains(-1.0), curve.gains(1.0));
            assert!((l.0 - 1.0).abs() < 1e-5 && l.1.abs() < 1e-5, "{id} {l:?}");
            assert!((r.1 - 1.0).abs() < 1e-5 && r.0.abs() < 1e-5, "{id} {r:?}");
            for i in 1..=40 {
                let (p, q) = (curve.gains(-1.0 + (i - 1) as f32 * 0.05), curve.gains(-1.0 + i as f32 * 0.05));
                assert!(q.0 <= p.0 + 1e-5 && q.1 >= p.1 - 1e-5, "{id} at {i}");
            }
        }
        assert_eq!(Curve::Dipless.gains(0.0), (1.0, 1.0));
        assert_eq!((Curve::Cut.gains(0.8).0, Curve::Cut.gains(-0.8).1), (1.0, 1.0));
        // the other channel is gone well before the end of the rail
        assert!(crossfade_gains(-CROSSFADE_REACH).1.abs() < 1e-6);
        assert!(crossfade_gains(CROSSFADE_REACH).0.abs() < 1e-6);
    }

    #[test]
    fn soft_clip_is_bounded_and_transparent() {
        assert_eq!(soft_clip(0.5), 0.5);
        assert!(soft_clip(10.0) <= 1.0 && soft_clip(-10.0) >= -1.0);
        assert!((soft_clip(0.8) - 0.8).abs() < 1e-6);
    }

    fn mixer_with(a: f32, b: f32) -> Mixer {
        use crate::{SOURCE_RATE, ring::ring};
        let mut decks = Vec::new();
        for v in [a, b] {
            let (tx, rx) = ring();
            tx.push(&vec![v; 2 * 8192]);
            decks.push(Deck::new(rx, Arc::new(DeckParams::default()), SOURCE_RATE));
        }
        let [x, y]: [Deck; 2] = decks.try_into().ok().unwrap();
        Mixer::new([x, y], Arc::new(MixerParams::default()))
    }

    fn settle(m: &mut Mixer, channels: usize) -> Vec<f32> {
        let mut out = vec![0.0; 2048 * channels];
        m.render(&mut out, channels);
        out[1024 * channels..].to_vec()
    }

    #[test]
    fn cue_goes_to_its_own_pair_before_the_fader() {
        let mut m = mixer_with(0.2, 0.0);
        m.decks[0].params.play.store(true, Relaxed);
        m.decks[0].params.cue.store(true, Relaxed);
        m.decks[0].params.volume.set(0.0); // channel fader down: the house hears nothing
        m.params.crossfader.set(-1.0);
        m.params.cue_db.set(0.0);
        m.route = Route { master_pair: 0, cue: CueRoute::Pair(1) };
        let out = settle(&mut m, 4);
        let last = &out[out.len() - 4..];
        assert!(last[0].abs() < 0.02 && last[1].abs() < 0.02, "house silent: {last:?}");
        assert!(last[2] > 0.15 && last[3] > 0.15, "headphones hear it: {last:?}");
    }

    #[test]
    fn split_mono_puts_cue_left_and_house_right() {
        let mut m = mixer_with(0.2, 0.2);
        m.decks[0].params.play.store(true, Relaxed);
        m.decks[1].params.play.store(true, Relaxed);
        m.decks[1].params.cue.store(true, Relaxed);
        m.params.crossfader.set(-1.0); // only deck A on the house
        m.params.cue_db.set(0.0);
        m.route = Route { master_pair: 0, cue: CueRoute::SplitMono };
        let out = settle(&mut m, 2);
        let last = &out[out.len() - 2..];
        assert!(last[0] > 0.15, "left = cue (deck B): {last:?}");
        assert!(last[1] > 0.15, "right = house (deck A): {last:?}");
    }

    #[test]
    fn cue_off_or_unticked_is_silent_and_route_reports_channels() {
        let mut m = mixer_with(0.2, 0.2);
        m.decks[0].params.play.store(true, Relaxed);
        m.route = Route { master_pair: 0, cue: CueRoute::Pair(1) };
        let out = settle(&mut m, 4);
        let last = &out[out.len() - 4..];
        assert!(last[2].abs() < 1e-6 && last[3].abs() < 1e-6, "nothing ticked: {last:?}");
        assert_eq!(m.route.channels_needed(), 4);
        assert_eq!(Route::default().channels_needed(), 2);
        assert_eq!(Route { master_pair: 1, cue: CueRoute::Off }.channels_needed(), 4);
    }

    /// `cargo test -p klangfunk-core --release bench_render -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_render() {
        use crate::{SOURCE_RATE, ring::ring};
        let mut txs = Vec::new();
        let mut decks = Vec::new();
        for _ in 0..2 {
            let (tx, rx) = ring();
            let d = Deck::new(rx, Arc::new(DeckParams::default()), 48_000);
            d.params.play.store(true, Relaxed);
            d.params.pitch.set(0.03);
            d.params.bass_db.set(-6.0);
            d.params.treble_db.set(3.0);
            d.params.cue.store(true, Relaxed);
            txs.push(tx);
            decks.push(d);
        }
        let [a, b]: [Deck; 2] = decks.try_into().ok().unwrap();
        let mut m = Mixer::new([a, b], Arc::new(MixerParams::default()));
        m.route = Route { master_pair: 0, cue: CueRoute::Pair(1) };
        let block = 512usize;
        let src: Vec<f32> = (0..block * 2 * 2).map(|i| ((i as f32) * 0.01).sin() * 0.3).collect();
        let mut out = vec![0.0f32; block * 4];
        let blocks = 48_000 * 20 / block;
        let mut spent = std::time::Duration::ZERO;
        for _ in 0..blocks {
            for tx in &txs {
                tx.push(&src);
            }
            let t = std::time::Instant::now();
            m.render(&mut out, 4);
            spent += t.elapsed();
        }
        let secs = 20.0;
        println!("render: {:.2} ms per second of audio = {:.2}% of one core (source rate {SOURCE_RATE})", spent.as_secs_f64() * 1000.0 / secs, spent.as_secs_f64() / secs * 100.0);
        let _ = (&mut out, &m.params);
    }

    #[test]
    fn the_preview_is_heard_only_in_the_headphones() {
        use crate::{SOURCE_RATE, ring::ring};
        let mut m = mixer_with(0.0, 0.0);
        let (tx, rx) = ring();
        tx.push(&vec![0.2; 2 * 8192]);
        let params = Arc::new(DeckParams::default());
        params.play.store(true, Relaxed);
        params.cue.store(true, Relaxed);
        m.preview = Some(Deck::new(rx, params, SOURCE_RATE));
        m.params.cue_db.set(0.0);
        m.route = Route { master_pair: 0, cue: CueRoute::Pair(1) };
        let out = settle(&mut m, 4);
        let last = &out[out.len() - 4..];
        assert!(last[0].abs() < 0.02 && last[1].abs() < 0.02, "silent in the main mix: {last:?}");
        assert!(last[2] > 0.15 && last[3] > 0.15, "heard in the headphones: {last:?}");
    }
}
