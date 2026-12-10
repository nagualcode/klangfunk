use std::f64::consts::PI;

/// Fim de curso do fader de EQ: tratado como "kill".
pub const KILL_DB: f32 = -60.0;
pub const EQ_MAX_DB: f32 = 6.0;
/// Frequências de corte dos shelves (grave e agudo).
pub const BASS_HZ: f64 = 200.0;
pub const TREBLE_HZ: f64 = 4_000.0;

#[derive(Clone, Copy, Debug)]
struct Coef {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl Coef {
    const FLAT: Coef = Coef { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0 };

    /// Shelf RBJ com S = 1.
    fn shelf(high: bool, hz: f64, db: f64, rate: f64) -> Self {
        let a = 10f64.powf(db / 40.0);
        let w = 2.0 * PI * hz / rate;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / 2.0 * 2f64.sqrt();
        let k = 2.0 * a.sqrt() * alpha;
        let (b0, b1, b2, a0, a1, a2) = if high {
            (
                a * ((a + 1.0) + (a - 1.0) * cos + k),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                a * ((a + 1.0) + (a - 1.0) * cos - k),
                (a + 1.0) - (a - 1.0) * cos + k,
                2.0 * ((a - 1.0) - (a + 1.0) * cos),
                (a + 1.0) - (a - 1.0) * cos - k,
            )
        } else {
            (
                a * ((a + 1.0) - (a - 1.0) * cos + k),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                a * ((a + 1.0) - (a - 1.0) * cos - k),
                (a + 1.0) + (a - 1.0) * cos + k,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                (a + 1.0) + (a - 1.0) * cos - k,
            )
        };
        Coef { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: a1 / a0, a2: a2 / a0 }
    }
}

/// Biquad estéreo (forma transposta II).
#[derive(Clone, Debug)]
pub struct Shelf {
    high: bool,
    hz: f64,
    rate: f64,
    db: f32,
    c: Coef,
    z: [[f64; 2]; 2],
}

impl Shelf {
    pub fn new(high: bool, hz: f64, rate: f64) -> Self {
        Self { high, hz, rate, db: 0.0, c: Coef::FLAT, z: [[0.0; 2]; 2] }
    }
    /// True when the filter is flat and its memory is empty: it can be skipped.
    #[inline]
    pub fn idle(&self) -> bool {
        self.db.abs() < 0.01 && self.z.iter().flatten().all(|v| v.abs() < 1e-12)
    }
    pub fn set_db(&mut self, db: f32) {
        if (db - self.db).abs() < 1e-3 {
            return;
        }
        self.db = db;
        self.c = if db.abs() < 0.01 { Coef::FLAT } else { Coef::shelf(self.high, self.hz, db as f64, self.rate) };
    }
    /// Resposta de módulo (dB) deste filtro em `hz`, calculada dos coeficientes.
    pub fn magnitude_db(&self, hz: f64) -> f32 {
        let w = 2.0 * PI * hz / self.rate;
        let (c, s) = (self.c, (w.cos(), w.sin()));
        let (c1, s1, c2, s2) = (s.0, -s.1, (2.0 * w).cos(), -(2.0 * w).sin());
        let num = ((c.b0 + c.b1 * c1 + c.b2 * c2).powi(2) + (c.b1 * s1 + c.b2 * s2).powi(2)).sqrt();
        let den = ((1.0 + c.a1 * c1 + c.a2 * c2).powi(2) + (c.a1 * s1 + c.a2 * s2).powi(2)).sqrt();
        (20.0 * (num / den.max(1e-30)).max(1e-9).log10()) as f32
    }

    #[inline]
    pub fn tick(&mut self, ch: usize, x: f32) -> f32 {
        let (x, c, z) = (x as f64, self.c, &mut self.z[ch]);
        let y = c.b0 * x + z[0];
        z[0] = c.b1 * x - c.a1 * y + z[1];
        z[1] = c.b2 * x - c.a2 * y;
        // evita subnormais em silêncio
        if z[0].abs() < 1e-30 {
            z[0] = 0.0;
        }
        if z[1].abs() < 1e-30 {
            z[1] = 0.0;
        }
        y as f32
    }
}

/// Resposta total (dB) do par grave + agudo em `hz`, para a interface
/// desenhar a curva de tom que o ouvido vai receber.
pub fn tone_response_db(bass_db: f32, treble_db: f32, hz: f64) -> f32 {
    let (mut b, mut t) = (Shelf::new(false, BASS_HZ, 48_000.0), Shelf::new(true, TREBLE_HZ, 48_000.0));
    b.set_db(bass_db);
    t.set_db(treble_db);
    b.magnitude_db(hz) + t.magnitude_db(hz)
}

/// The channel fader's top: +12 dB, so a song mastered very quietly can be pushed up.
pub const VOLUME_MAX_DB: f32 = 12.0;
/// The same as a linear gain (what `DeckParams::volume` holds).
pub const VOLUME_MAX_GAIN: f32 = 3.9811; // 10^(12/20)

/// Channel fader position (0..1) to dB: 0.75 is unity (0 dB), the top is
/// `VOLUME_MAX_DB`, and below unity it falls quadratically to silence at 0.
pub fn volume_fader_to_db(pos: f32) -> f32 {
    let p = pos.clamp(0.0, 1.0);
    if p >= 0.75 { (p - 0.75) / 0.25 * VOLUME_MAX_DB } else { KILL_DB * (1.0 - p / 0.75).powi(2) }
}

pub fn volume_db_to_fader(db: f32) -> f32 {
    if db >= 0.0 { 0.75 + db.min(VOLUME_MAX_DB) / VOLUME_MAX_DB * 0.25 } else { 0.75 * (1.0 - (db.max(KILL_DB) / KILL_DB).sqrt()) }
}

/// Fader position to the linear gain the deck uses (silence at the very bottom).
pub fn volume_fader_to_gain(pos: f32) -> f32 {
    if pos <= 0.0 { 0.0 } else { db_to_gain(volume_fader_to_db(pos)) }
}

pub fn volume_gain_to_fader(gain: f32) -> f32 {
    if gain <= 1e-6 { 0.0 } else { volume_db_to_fader(20.0 * gain.log10()) }
}

pub fn db_to_gain(db: f32) -> f32 {
    if db <= KILL_DB { 0.0 } else { 10f32.powf(db / 20.0) }
}

/// Posição do knob de EQ (0 = kill, 0,5 = 0 dB, no meio, 1 = +6 dB) para dB.
/// Abaixo do zero a curva é quadrática: pouco movimento perto de 0 dB e
/// queda rápida até o kill.
pub fn eq_fader_to_db(pos: f32) -> f32 {
    let p = pos.clamp(0.0, 1.0);
    if p >= 0.5 { (p - 0.5) / 0.5 * EQ_MAX_DB } else { KILL_DB * (1.0 - p / 0.5).powi(2) }
}

pub fn eq_db_to_fader(db: f32) -> f32 {
    if db >= 0.0 { 0.5 + db.min(EQ_MAX_DB) / EQ_MAX_DB * 0.5 } else { 0.5 * (1.0 - (db.max(KILL_DB) / KILL_DB).sqrt()) }
}

/// Interpolação cúbica de Hermite (Catmull-Rom) entre `y1` e `y2`.
#[inline]
pub fn hermite(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    let c1 = 0.5 * (y2 - y0);
    let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
    ((c3 * t + c2) * t + c1) * t + y1
}

/// Suavizador de um polo, para parâmetros que a interface mexe.
#[derive(Clone, Copy, Debug)]
pub struct Smooth {
    pub v: f32,
    k: f32,
}
impl Smooth {
    pub fn new(v: f32, ms: f32, rate: f32) -> Self {
        Self { v, k: 1.0 - (-1.0 / (ms * 0.001 * rate)).exp() }
    }
    #[inline]
    pub fn tick(&mut self, target: f32) -> f32 {
        self.v += (target - self.v) * self.k;
        self.v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ganho (dB) de um shelf para uma senoide, medido depois de assentar.
    fn measure(high: bool, db: f32, hz: f64) -> f32 {
        let rate = 44_100.0;
        let mut s = Shelf::new(high, if high { TREBLE_HZ } else { BASS_HZ }, rate);
        s.set_db(db);
        let (mut peak, n) = (0f32, 44_100);
        for i in 0..n {
            let x = (2.0 * PI * hz * i as f64 / rate).sin() as f32;
            let y = s.tick(0, x);
            if i > n / 2 {
                peak = peak.max(y.abs());
            }
        }
        20.0 * peak.log10()
    }

    #[test]
    fn bass_shelf_cuts_lows_and_leaves_highs() {
        assert!((measure(false, -12.0, 50.0) + 12.0).abs() < 0.6);
        assert!(measure(false, -12.0, 8_000.0).abs() < 0.3);
        assert!((measure(false, 6.0, 50.0) - 6.0).abs() < 0.6);
    }

    #[test]
    fn treble_shelf_cuts_highs_and_leaves_lows() {
        assert!((measure(true, -12.0, 12_000.0) + 12.0).abs() < 0.8);
        assert!(measure(true, -12.0, 100.0).abs() < 0.3);
    }

    #[test]
    fn eq_fader_mapping_roundtrips_and_has_detent_at_zero() {
        assert_eq!(eq_fader_to_db(0.5), 0.0);
        assert_eq!(eq_fader_to_db(0.0), KILL_DB);
        assert_eq!(eq_fader_to_db(1.0), EQ_MAX_DB);
        for i in 0..=100 {
            let p = i as f32 / 100.0;
            assert!((eq_db_to_fader(eq_fader_to_db(p)) - p).abs() < 1e-4, "{p}");
        }
        // monotônico
        assert!((1..=100).all(|i| eq_fader_to_db(i as f32 / 100.0) >= eq_fader_to_db((i - 1) as f32 / 100.0)));
    }

    #[test]
    fn magnitude_matches_the_measured_response() {
        for (high, db, hz) in [(false, -12.0f32, 50.0f64), (false, 6.0, 50.0), (true, -12.0, 12_000.0), (true, 6.0, 10_000.0)] {
            let mut s = Shelf::new(high, if high { TREBLE_HZ } else { BASS_HZ }, 44_100.0);
            s.set_db(db);
            assert!((s.magnitude_db(hz) - measure(high, db, hz)).abs() < 0.3, "{high} {db} {hz}: {} vs {}", s.magnitude_db(hz), measure(high, db, hz));
        }
        assert!(tone_response_db(0.0, 0.0, 1000.0).abs() < 0.01);
        assert!(tone_response_db(KILL_DB, 0.0, 60.0) < -40.0);
        assert!(tone_response_db(0.0, KILL_DB, 12_000.0) < -40.0);
    }

    #[test]
    fn kill_is_deep() {
        assert!(measure(false, KILL_DB, 60.0) < -45.0);
        assert!(measure(true, KILL_DB, 12_000.0) < -45.0);
        assert_eq!(db_to_gain(KILL_DB), 0.0);
    }

    #[test]
    fn hermite_hits_endpoints_and_is_linear_on_a_ramp() {
        assert_eq!(hermite(0.0, 1.0, 2.0, 3.0, 0.0), 1.0);
        assert!((hermite(0.0, 1.0, 2.0, 3.0, 0.5) - 1.5).abs() < 1e-6);
        assert!((hermite(0.0, 1.0, 2.0, 3.0, 1.0) - 2.0).abs() < 1e-6);
    }
}

#[cfg(test)]
mod volume_tests {
    use super::*;

    #[test]
    fn the_volume_fader_has_headroom_above_unity() {
        assert_eq!(volume_fader_to_db(0.75), 0.0);
        assert!((volume_fader_to_db(1.0) - 12.0).abs() < 1e-4);
        assert!((volume_fader_to_gain(1.0) - VOLUME_MAX_GAIN).abs() < 1e-3);
        assert_eq!(volume_fader_to_gain(0.0), 0.0);
        for i in 1..=100 {
            let p = i as f32 / 100.0;
            assert!((volume_gain_to_fader(volume_fader_to_gain(p)) - p).abs() < 2e-3, "{p}");
        }
    }
}
