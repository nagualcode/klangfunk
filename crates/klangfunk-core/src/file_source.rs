//! Fonte de arquivo local (symphonia). Serve de fonte própria e de reserva
//! quando o Spotify muda algo: nada aqui depende de rede.

use crate::{SOURCE_RATE, atomic::AtomicF32, dsp::hermite, ring::RingTx};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{Receiver, Sender, TryRecvError, channel},
    },
    thread,
    time::Duration,
};
use symphonia::core::{
    audio::SampleBuffer,
    codecs::{Decoder, DecoderOptions},
    errors::Error,
    formats::{FormatOptions, FormatReader, SeekMode, SeekTo},
    io::MediaSourceStream,
    meta::MetadataOptions,
    probe::Hint,
    units::Time,
};

pub enum Cmd {
    Load(PathBuf),
    Seek(f64),
    /// Larga a faixa e para de escrever (outra fonte assume o deck).
    Unload,
    Stop,
}

/// Estado visível à interface.
#[derive(Default)]
pub struct Info {
    pub duration_secs: AtomicF32,
    pub loaded: AtomicBool,
    pub failed: AtomicBool,
}

pub struct FileSource {
    pub tx: Sender<Cmd>,
    pub info: Arc<Info>,
}

pub fn spawn(ring: RingTx) -> FileSource {
    let (tx, rx) = channel();
    let info = Arc::new(Info::default());
    let i = info.clone();
    thread::Builder::new().name("file-source".into()).spawn(move || run(ring, rx, i)).expect("thread");
    FileSource { tx, info }
}

/// Reamostrador contínuo (Hermite) de qualquer taxa para 44,1 kHz estéreo.
struct To44k {
    step: f64,
    pos: f64,
    buf: Vec<f32>, // estéreo intercalado
}

impl To44k {
    fn new(rate: u32) -> Self {
        Self { step: rate as f64 / SOURCE_RATE as f64, pos: 0.0, buf: vec![0.0; 6] }
    }
    fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if self.step == 1.0 {
            out.extend_from_slice(input);
            return;
        }
        self.buf.extend_from_slice(input);
        let frames = self.buf.len() / 2;
        // precisa de i-1 .. i+2
        while (self.pos as usize) + 3 < frames {
            let (i, t) = (self.pos as usize, self.pos.fract() as f32);
            for c in 0..2 {
                let y = |k: usize| self.buf[(i + k) * 2 + c];
                out.push(hermite(y(0), y(1), y(2), y(3), t));
            }
            self.pos += self.step;
        }
        let drop = (self.pos as usize).min(frames.saturating_sub(3));
        self.buf.drain(..drop * 2);
        self.pos -= drop as f64;
    }
}

struct Session {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    time_base: Option<symphonia::core::units::TimeBase>,
    rate: u32,
    resampler: To44k,
}

fn open(path: &PathBuf) -> Result<(Session, f32), Error> {
    let file = std::fs::File::open(path)?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let probed = symphonia::default::get_probe().format(
        &hint,
        mss,
        &FormatOptions { enable_gapless: true, ..Default::default() },
        &MetadataOptions::default(),
    )?;
    let format = probed.format;
    let track = format.default_track().ok_or(Error::DecodeError("no audio track"))?;
    let (track_id, params) = (track.id, track.codec_params.clone());
    let rate = params.sample_rate.ok_or(Error::DecodeError("no sample rate"))?;
    let duration = match (params.n_frames, params.time_base) {
        (Some(n), Some(tb)) => {
            let t = tb.calc_time(n);
            t.seconds as f32 + t.frac as f32
        }
        _ => 0.0,
    };
    let decoder = symphonia::default::get_codecs().make(&params, &DecoderOptions::default())?;
    Ok((
        Session { format, decoder, track_id, time_base: params.time_base, rate, resampler: To44k::new(rate) },
        duration,
    ))
}

/// Decodifica o próximo pacote para `out` (estéreo, 44,1 kHz). `false` = fim.
fn decode_next(s: &mut Session, out: &mut Vec<f32>) -> bool {
    loop {
        let packet = match s.format.next_packet() {
            Ok(p) => p,
            Err(_) => return false,
        };
        if packet.track_id() != s.track_id {
            continue;
        }
        let decoded = match s.decoder.decode(&packet) {
            Ok(d) => d,
            Err(Error::DecodeError(_)) => continue,
            Err(_) => return false,
        };
        let spec = *decoded.spec();
        let ch = spec.channels.count().max(1);
        let mut sb = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        sb.copy_interleaved_ref(decoded);
        let stereo: Vec<f32> = match ch {
            1 => sb.samples().iter().flat_map(|&x| [x, x]).collect(),
            2 => sb.samples().to_vec(),
            n => sb.samples().chunks(n).flat_map(|f| [f[0], f[1]]).collect(),
        };
        s.resampler.process(&stereo, out);
        return true;
    }
}

/// Decodes the whole file once to draw its waveform. Stops if a newer song took over.
fn scan(path: &PathBuf, wave: &crate::wave::Wave, generation: u64) {
    let Ok((mut s, _)) = open(path) else { return };
    let (mut out, mut at) = (Vec::<f32>::new(), 0u64);
    while wave.generation() == generation {
        out.clear();
        if !decode_next(&mut s, &mut out) {
            break;
        }
        wave.add(generation, at, &out);
        at += (out.len() / 2) as u64;
    }
}

fn run(ring: RingTx, rx: Receiver<Cmd>, info: Arc<Info>) {
    let mut session: Option<Session> = None;
    let (mut pending, mut off) = (Vec::<f32>::new(), 0usize);
    // `told`: the deck's queue knows that the song ends there
    let (mut eof, mut told) = (false, false);
    loop {
        let idle = session.is_none() || (eof && off >= pending.len());
        let cmd = if idle {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(c) => Some(c),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
                Err(_) => return,
            }
        } else {
            match rx.try_recv() {
                Ok(c) => Some(c),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => return,
            }
        };
        match cmd {
            Some(Cmd::Stop) => return,
            Some(Cmd::Unload) => {
                session = None;
                pending.clear();
                off = 0;
                eof = false;
                info.loaded.store(false, Relaxed);
                info.failed.store(false, Relaxed);
            }
            Some(Cmd::Load(path)) => {
                info.failed.store(false, Relaxed);
                // whatever comes of it, nothing more of the song before
                pending.clear();
                (off, eof, told) = (0, false, false);
                match open(&path) {
                    Ok((s, dur)) => {
                        info.duration_secs.set(dur);
                        // the waveform of the whole file, scanned in the background
                        let wave = ring.wave();
                        let g = wave.reset((dur as f64 * SOURCE_RATE as f64) as u64);
                        let p = path.clone();
                        thread::spawn(move || scan(&p, &wave, g));
                        session = Some(s);
                        ring.flush(0);
                        info.loaded.store(true, Relaxed);
                    }
                    Err(e) => {
                        eprintln!("klangfunk-core: could not open {}: {e}", path.display());
                        info.failed.store(true, Relaxed);
                        info.loaded.store(false, Relaxed);
                        session = None;
                        ring.flush(0);
                    }
                }
            }
            Some(Cmd::Seek(secs)) => {
                // also when it cannot be done: whoever asked for it has taken the end mark away
                told = false;
                if let Some(s) = &mut session {
                    let secs = secs.max(0.0);
                    let to = SeekTo::Time { time: Time::new(secs as u64, secs.fract()), track_id: Some(s.track_id) };
                    if let Ok(done) = s.format.seek(SeekMode::Accurate, to) {
                        s.decoder.reset();
                        s.resampler = To44k::new(s.rate);
                        let actual = match s.time_base {
                            Some(tb) => {
                                let t = tb.calc_time(done.actual_ts);
                                t.seconds as f64 + t.frac
                            }
                            None => secs,
                        };
                        pending.clear();
                        off = 0;
                        eof = false;
                        ring.flush((actual * SOURCE_RATE as f64) as u64);
                    }
                }
            }
            None => {}
        }
        if off < pending.len() {
            let n = ring.push(&pending[off..]);
            off += n * 2;
            if n == 0 {
                thread::sleep(Duration::from_millis(4));
            }
            continue;
        }
        if eof {
            // the last frame has been handed over: the deck stops when it has played it
            if session.is_some() && !told {
                ring.finish();
                told = true;
            }
            continue;
        }
        if let Some(s) = &mut session {
            pending.clear();
            off = 0;
            if !decode_next(s, &mut pending) {
                eof = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        deck::{Deck, DeckParams},
        ring::ring,
    };
    use std::sync::atomic::Ordering::Relaxed;

    /// WAV 16 bits estéreo com uma senoide de `hz`.
    fn write_wav(name: &str, rate: u32, hz: f64, secs: f64) -> PathBuf {
        let n = (rate as f64 * secs) as u32;
        let mut b = Vec::new();
        b.extend(b"RIFF");
        b.extend((36 + n * 4).to_le_bytes());
        b.extend(b"WAVEfmt ");
        b.extend(16u32.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend(2u16.to_le_bytes());
        b.extend(rate.to_le_bytes());
        b.extend((rate * 4).to_le_bytes());
        b.extend(4u16.to_le_bytes());
        b.extend(16u16.to_le_bytes());
        b.extend(b"data");
        b.extend((n * 4).to_le_bytes());
        for i in 0..n {
            let v = ((2.0 * std::f64::consts::PI * hz * i as f64 / rate as f64).sin() * 16000.0) as i16;
            b.extend(v.to_le_bytes());
            b.extend(v.to_le_bytes());
        }
        let p = std::env::temp_dir().join(format!("klangfunk-core-{name}-{}.wav", std::process::id()));
        std::fs::write(&p, b).unwrap();
        p
    }

    /// Frequência por cruzamentos de zero, em Hz.
    fn freq(x: &[f32], rate: f64) -> f64 {
        let z = x.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        z as f64 / (x.len() as f64 / rate)
    }

    fn play(pitch: f32, file_rate: u32, hz: f64, name: &str) -> (Vec<f32>, f64) {
        let (tx, rx) = ring();
        let src = spawn(tx);
        let params = Arc::new(DeckParams::default());
        params.play.store(true, Relaxed);
        params.pitch.set(pitch);
        let mut deck = Deck::new(rx, params, 48_000);
        let p = write_wav(name, file_rate, hz, 3.0);
        src.tx.send(Cmd::Load(p.clone())).unwrap();
        thread::sleep(Duration::from_millis(300));
        let mut out = Vec::new();
        for _ in 0..200 {
            let (mut l, mut r) = (vec![0.0; 480], vec![0.0; 480]);
            let n = l.len();
            deck.process(&mut l, &mut r, &mut vec![0.0; n], &mut vec![0.0; n]);
            out.extend(l);
        }
        let pos = deck.position_secs();
        src.tx.send(Cmd::Stop).unwrap();
        let _ = std::fs::remove_file(p);
        // descarta o início (rampa de play e assentamento do pitch)
        (out[8000..].to_vec(), pos)
    }

    #[test]
    fn plays_a_file_at_the_right_pitch() {
        let (out, pos) = play(0.0, 44_100, 1000.0, "flat");
        assert!((freq(&out, 48_000.0) - 1000.0).abs() < 8.0, "{}", freq(&out, 48_000.0));
        assert!((pos - 2.0).abs() < 0.05, "pos {pos}");
    }

    #[test]
    fn resamples_other_file_rates() {
        let (out, _) = play(0.0, 48_000, 1000.0, "r48");
        assert!((freq(&out, 48_000.0) - 1000.0).abs() < 8.0);
        let (out, _) = play(0.0, 22_050, 1000.0, "r22");
        assert!((freq(&out, 48_000.0) - 1000.0).abs() < 8.0);
    }

    #[test]
    fn pitch_fader_shifts_frequency_and_speed() {
        let (up, pos_up) = play(0.10, 44_100, 1000.0, "up");
        assert!((freq(&up, 48_000.0) - 1100.0).abs() < 10.0, "{}", freq(&up, 48_000.0));
        assert!((pos_up - 2.2).abs() < 0.08, "pos {pos_up}");
        let (dn, _) = play(-0.08, 44_100, 1000.0, "dn");
        assert!((freq(&dn, 48_000.0) - 920.0).abs() < 10.0, "{}", freq(&dn, 48_000.0));
    }

    #[test]
    fn a_file_plays_to_its_end_stops_the_deck_and_plays_again_after_a_seek() {
        let (tx, rx) = ring();
        let src = spawn(tx.clone());
        let params = Arc::new(DeckParams::default());
        let mut deck = Deck::new(rx, params.clone(), 44_100);
        let p = write_wav("end", 44_100, 440.0, 1.0);
        src.tx.send(Cmd::Load(p.clone())).unwrap();
        thread::sleep(Duration::from_millis(200));
        let mut play = |blocks: usize| {
            let (mut l, mut r) = (vec![0.0; 441], vec![0.0; 441]);
            for _ in 0..blocks {
                deck.process(&mut l, &mut r, &mut vec![0.0; 441], &mut vec![0.0; 441]);
            }
            deck.position_secs()
        };
        params.play.store(true, Relaxed);
        play(90);
        assert!(params.play.load(Relaxed), "0.9 s of 1 s");
        let pos = play(30);
        assert!(!params.play.load(Relaxed) && params.over.load(Relaxed), "over at {pos}");
        assert!((pos - 1.0).abs() < 0.01 && params.underruns.load(Relaxed) == 0, "{pos}");
        // back to the top and PLAY, in one go, as the deck's button does
        tx.reopen();
        src.tx.send(Cmd::Seek(0.0)).unwrap();
        params.play.store(true, Relaxed);
        play(1);
        thread::sleep(Duration::from_millis(200));
        let pos = play(50);
        assert!(params.play.load(Relaxed) && (0.3..0.6).contains(&pos), "plays again: {pos}");
        // a file that does not open leaves nothing of the last one behind
        src.tx.send(Cmd::Load("/no/such/file.wav".into())).unwrap();
        thread::sleep(Duration::from_millis(100));
        assert!(src.info.failed.load(Relaxed) && !src.info.loaded.load(Relaxed));
        assert_eq!(play(1), 0.0);
        src.tx.send(Cmd::Stop).unwrap();
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn seek_moves_the_playhead() {
        let (tx, rx) = ring();
        let src = spawn(tx);
        let params = Arc::new(DeckParams::default());
        let mut deck = Deck::new(rx, params, 44_100);
        let p = write_wav("seek", 44_100, 440.0, 10.0);
        src.tx.send(Cmd::Load(p.clone())).unwrap();
        thread::sleep(Duration::from_millis(200));
        assert!((src.info.duration_secs.get() - 10.0).abs() < 0.1);
        src.tx.send(Cmd::Seek(6.0)).unwrap();
        thread::sleep(Duration::from_millis(200));
        deck.params.play.store(true, Relaxed);
        let (mut l, mut r) = (vec![0.0; 441], vec![0.0; 441]);
        for _ in 0..50 {
            let n = l.len();
            deck.process(&mut l, &mut r, &mut vec![0.0; n], &mut vec![0.0; n]);
        }
        let pos = deck.position_secs();
        assert!((pos - 6.5).abs() < 0.05, "pos {pos}");
        src.tx.send(Cmd::Stop).unwrap();
        let _ = std::fs::remove_file(p);
    }
}
