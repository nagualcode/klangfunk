//! Liga o núcleo de áudio à placa de som (cpal) e guarda as alças da interface.

use cpal::{
    SampleFormat,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use klangfunk_core::{
    deck::{Deck, DeckParams},
    file_source::{self, Cmd, FileSource, Info},
    mixer::{CueRoute, Mixer, MixerParams, Route},
    ring::{Position, RingTx, ring},
};
use klangfunk_library::{Source, Track};
use klangfunk_spotify::{Account, LoginError, SpotifyDeck};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
};

pub enum Login {
    Idle,
    Connecting,
    Connected(String),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Active {
    None,
    File,
    Spotify,
}

/// Tudo o que a interface precisa de um deck.
pub struct DeckHandle {
    pub slot: usize,
    pub params: Arc<DeckParams>,
    pub position: Position,
    pub file: FileSource,
    pub spotify: Option<SpotifyDeck>,
    pub login: Login,
    pub active: Active,
    pub title: String,
    pub artist: String,
    /// The waveform preview of the song on the deck.
    pub wave: Arc<klangfunk_core::wave::Wave>,
    /// Whether Spotify songs get a waveform (the app sets it from the settings).
    pub spotify_wave: bool,
    /// The album image of the song on the deck (Spotify songs only).
    pub cover_url: Option<String>,
    tx: RingTx,
    slot_dir: Option<PathBuf>,
    login_rx: Option<mpsc::Receiver<Result<SpotifyDeck, LoginError>>>,
    login_task: Option<tokio::task::JoinHandle<()>>,
}

impl DeckHandle {
    /// Estado da faixa carregada, da fonte que está ativa.
    pub fn info(&self) -> &Info {
        match (self.active, &self.spotify) {
            (Active::Spotify, Some(s)) => &s.info,
            _ => &self.file.info,
        }
    }

    /// Fills the deck with a made-up song, for screenshots and tests.
    pub fn demo(&mut self, title: &str, artist: &str, dur_secs: f32, pos_secs: f64) {
        self.title = title.into();
        self.artist = artist.into();
        self.file.info.duration_secs.set(dur_secs);
        self.file.info.loaded.store(true, std::sync::atomic::Ordering::Relaxed);
        self.tx.flush((pos_secs * klangfunk_core::SOURCE_RATE as f64) as u64);
        self.active = Active::File;
        // a made-up waveform: one frame per bar is enough
        let total = (dur_secs as f64 * klangfunk_core::SOURCE_RATE as f64) as u64;
        let g = self.wave.reset(total);
        for i in 0..klangfunk_core::wave::BARS {
            let x = i as f32;
            let amp = (0.25 + 0.7 * (x * 0.071 + self.slot as f32).sin().abs() * (x * 0.013 + 1.0).sin().abs()).min(0.95);
            self.wave.add(g, total * i as u64 / klangfunk_core::wave::BARS as u64, &[amp, amp]);
        }
    }

    pub fn can_load(&self, t: &Track) -> bool {
        match t.source {
            Source::File { .. } => true,
            Source::Spotify { .. } => self.spotify.is_some(),
        }
    }

    pub fn load(&mut self, t: &Track) {
        self.params.play.store(false, std::sync::atomic::Ordering::Relaxed);
        self.params.rev.store(false, std::sync::atomic::Ordering::Relaxed);
        self.params.loop_cmd.store(klangfunk_core::deck::LOOP_CLEAR, std::sync::atomic::Ordering::Relaxed);
        match &t.source {
            Source::File { path } => {
                if let Some(s) = &self.spotify {
                    s.stop();
                }
                let _ = self.file.tx.send(Cmd::Load(path.clone()));
                self.active = Active::File;
            }
            Source::Spotify { uri } => {
                let Some(s) = &self.spotify else { return };
                let _ = self.file.tx.send(Cmd::Unload);
                self.wave.reset(if self.spotify_wave { t.duration_ms as u64 * klangfunk_core::SOURCE_RATE as u64 / 1000 } else { 0 });
                if s.load(uri, t.duration_ms, 0).is_ok() {
                    self.active = Active::Spotify;
                }
            }
        }
        self.title = t.title.clone();
        self.artist = t.artist_line();
        self.cover_url = matches!(t.source, Source::Spotify { .. }).then(|| t.cover_url.clone()).flatten();
    }

    pub fn seek(&self, secs: f64) {
        match (self.active, &self.spotify) {
            (Active::Spotify, Some(s)) => s.seek((secs.max(0.0) * 1000.0) as u32),
            _ => {
                let _ = self.file.tx.send(Cmd::Seek(secs));
            }
        }
    }

    /// Começa o login desta conta (abre o navegador se faltar credencial).
    pub fn connect(&mut self, rt: &tokio::runtime::Handle) {
        let (Some(dir), false) = (self.slot_dir.clone(), matches!(self.login, Login::Connecting)) else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        let (ring_tx, handle) = (self.tx.clone(), rt.clone());
        self.login_task = Some(rt.spawn(async move {
            let r = Account::login(&dir).await.map(|a| SpotifyDeck::new(a, ring_tx, handle));
            let _ = tx.send(r);
        }));
        self.login_rx = Some(rx);
        self.login = Login::Connecting;
    }

    /// Whether this deck has a player login stored on disk.
    pub fn has_saved_login(&self) -> bool {
        self.slot_dir.as_ref().is_some_and(|d| d.join("credentials.json").is_file())
    }

    /// Reuses another deck's stored player login (same account on both decks).
    pub fn copy_login_from(&mut self, other: &DeckHandle) -> Result<(), String> {
        let (Some(from), Some(to)) = (&other.slot_dir, &self.slot_dir) else { return Err("no data folder".into()) };
        std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
        std::fs::copy(from.join("credentials.json"), to.join("credentials.json")).map_err(|e| format!("deck {} has no saved login yet ({e})", if other.slot == 0 { "A" } else { "B" }))?;
        Ok(())
    }

    /// Gives up waiting for the browser.
    pub fn cancel_connect(&mut self) {
        if let Some(t) = self.login_task.take() {
            t.abort();
        }
        self.login_rx = None;
        self.login = Login::Idle;
    }

    /// Forgets this deck's player sign-in, so the next Connect asks again.
    pub fn disconnect(&mut self) {
        self.cancel_connect();
        if let Some(s) = &self.spotify {
            s.stop();
        }
        if self.active == Active::Spotify {
            self.active = Active::None;
        }
        self.spotify = None;
        if let Some(dir) = &self.slot_dir {
            let _ = std::fs::remove_file(dir.join("credentials.json"));
        }
    }

    /// Chamado a cada quadro: recolhe o resultado do login, se chegou.
    pub fn poll_login(&mut self) {
        // a connection that dropped: the name must not stay on the deck as if it were still there
        if self.spotify.as_ref().is_some_and(|s| s.account.session.is_invalid()) {
            if let Some(s) = &self.spotify {
                s.stop();
            }
            if self.active == Active::Spotify {
                self.active = Active::None;
            }
            self.spotify = None;
            self.login = Login::Failed("the connection to Spotify was lost".into());
        }
        let Some(rx) = &self.login_rx else { return };
        let got = match rx.try_recv() {
            Ok(r) => Some(r),
            Err(mpsc::TryRecvError::Empty) => None,
            // the task died before answering
            Err(mpsc::TryRecvError::Disconnected) => {
                self.login_rx = None;
                self.login = Login::Failed("the sign-in stopped unexpectedly. Try again.".into());
                return;
            }
        };
        if let Some(r) = got {
            self.login_rx = None;
            match r {
                Ok(deck) => {
                    self.login = Login::Connected(deck.account.username.clone());
                    self.spotify = Some(deck);
                }
                Err(e) => self.login = Login::Failed(e.to_string()),
            }
        }
    }
}

/// What the person chose in the audio settings.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioConfig {
    /// Output device name; empty = the system default.
    pub device: String,
    /// The headphone card, when the route is `CueRoute::Device`.
    pub cue_device: String,
    /// Headphone delay on a second card, in ms (20 short, 40 normal, 80 safe).
    pub cue_delay_ms: u32,
    pub route: Route,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self { device: String::new(), cue_device: String::new(), cue_delay_ms: 40, route: Route::default() }
    }
}

/// One sound card output, as the audio host reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputInfo {
    pub name: String,
    /// The most channels any of its f32 modes has.
    pub max_channels: usize,
}

/// All output devices of the platform's default audio host
/// (CoreAudio on macOS, ALSA/PipeWire/JACK on Linux through cpal).
pub fn list_outputs() -> Vec<OutputInfo> {
    let host = cpal::default_host();
    host.output_devices()
        .map(|it| {
            it.filter_map(|d| {
                let name = d.name().ok()?;
                let max_channels = d.supported_output_configs().ok()?.filter(|c| c.sample_format() == SampleFormat::F32).map(|c| c.channels() as usize).max().unwrap_or(2);
                Some(OutputInfo { name, max_channels })
            })
            .collect()
        })
        .unwrap_or_default()
}

/// The device and stream config for `cfg`: the smallest f32 mode with enough
/// channels for the route, at the device's preferred sample rate.
fn pick(cfg: &AudioConfig) -> Result<(cpal::Device, cpal::StreamConfig), String> {
    let host = cpal::default_host();
    let device = if cfg.device.is_empty() {
        host.default_output_device()
    } else {
        host.output_devices().map_err(|e| e.to_string())?.find(|d| d.name().is_ok_and(|n| n == cfg.device)).or_else(|| host.default_output_device())
    }
    .ok_or("no audio output")?;
    let need = cfg.route.channels_needed();
    let default = device.default_output_config().map_err(|e| e.to_string())?;
    let want_rate = default.sample_rate().0;
    let best = device
        .supported_output_configs()
        .map_err(|e| e.to_string())?
        .filter(|c| c.sample_format() == SampleFormat::F32 && c.channels() as usize >= need)
        .min_by_key(|c| c.channels());
    let chosen = match best {
        Some(range) => {
            let rate = want_rate.clamp(range.min_sample_rate().0, range.max_sample_rate().0);
            range.with_sample_rate(cpal::SampleRate(rate))
        }
        None if default.sample_format() == SampleFormat::F32 && default.channels() as usize >= need => default,
        None => return Err(format!("{} has fewer than {need} output channels", device.name().unwrap_or_default())),
    };
    Ok((device, chosen.into()))
}

pub struct Engine {
    pub decks: [DeckHandle; 2],
    pub mixer: Arc<MixerParams>,
    pub device_name: String,
    /// The channel count of the open output (0 when no sound card is open).
    pub channels: usize,
    pub rt: tokio::runtime::Runtime,
    core: Arc<Mutex<Mixer>>,
    stream: Option<cpal::Stream>,
    cue_stream: Option<cpal::Stream>,
    /// Why the headphone card could not be opened (the main output still plays).
    pub cue_error: Option<String>,
}

impl Engine {
    /// `audio = false` builds the same engine without opening a sound card
    /// (screenshots, tests).
    pub fn start(data_dir: Option<PathBuf>, audio: bool, cfg: &AudioConfig) -> Result<Self, String> {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().map_err(|e| e.to_string())?;
        let mixer_params = Arc::new(MixerParams::default());
        let (mut decks, mut handles) = (Vec::new(), Vec::new());
        for (idx, slot) in ["deck-a", "deck-b"].into_iter().enumerate() {
            let (tx, rx) = ring();
            let params = Arc::new(DeckParams::default());
            let deck = Deck::new(rx, params.clone(), 48_000);
            handles.push(DeckHandle {
                slot: idx,
                params,
                position: deck.position(),
                file: file_source::spawn(tx.clone()),
                spotify: None,
                login: Login::Idle,
                active: Active::None,
                title: String::new(),
                artist: String::new(),
                wave: tx.wave(),
                spotify_wave: false,
                cover_url: None,
                tx,
                slot_dir: data_dir.as_ref().map(|d| d.join("accounts").join(slot)),
                login_rx: None,
                login_task: None,
            });
            decks.push(deck);
        }
        let [a, b]: [Deck; 2] = decks.try_into().map_err(|_| "decks")?;
        let [da, db]: [DeckHandle; 2] = handles.try_into().map_err(|_| "decks")?;
        let mut e = Self {
            decks: [da, db],
            mixer: mixer_params.clone(),
            device_name: String::new(),
            channels: 0,
            rt,
            core: Arc::new(Mutex::new(Mixer::new([a, b], mixer_params))),
            stream: None,
            cue_stream: None,
            cue_error: None,
        };
        if audio {
            e.open_audio(cfg)?;
        }
        Ok(e)
    }

    /// (Re)opens the sound card with `cfg`. The decks keep playing state and
    /// queues; only the output changes. On error the engine stays silent.
    pub fn open_audio(&mut self, cfg: &AudioConfig) -> Result<(), String> {
        self.stream = None;
        self.cue_stream = None;
        self.cue_error = None;
        self.channels = 0;
        let (device, config) = pick(cfg)?;
        let channels = config.channels as usize;
        {
            let mut m = self.core.lock().map_err(|_| "audio lock")?;
            m.set_rate(config.sample_rate.0);
            m.route = cfg.route;
            m.cue_tx = None;
        }
        // headphones on their own card: a queue carries the cue bus across
        if cfg.route.cue == CueRoute::Device {
            match self.open_cue_device(&cfg.cue_device, config.sample_rate.0, cfg.cue_delay_ms) {
                Ok(tx) => {
                    if let Ok(mut m) = self.core.lock() {
                        m.cue_tx = Some(tx);
                    }
                }
                Err(m) => self.cue_error = Some(m),
            }
        }
        let core = self.core.clone();
        let stream = device
            .build_output_stream(
                &config,
                move |data: &mut [f32], _| match core.try_lock() {
                    Ok(mut m) => m.render(data, channels),
                    Err(_) => data.fill(0.0),
                },
                |e| eprintln!("klangfunk: audio error: {e}"),
                None,
            )
            .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        self.stream = Some(stream);
        self.channels = channels;
        self.device_name = device.name().unwrap_or_default();
        Ok(())
    }

    /// Screenshots only: pretends a multi-channel card is open.
    #[doc(hidden)]
    pub fn demo_route(&mut self, route: Route, channels: usize, name: &str) {
        if let Ok(mut m) = self.core.lock() {
            m.route = route;
        }
        self.channels = channels;
        self.device_name = name.into();
    }

    /// Opens the headphone card as its own stream. The master callback fills a
    /// queue with the cue bus at `src_rate`; this stream reads it, resampling
    /// (the two cards' clocks differ) and nudging the speed to hold the fill.
    fn open_cue_device(&mut self, name: &str, src_rate: u32, delay_ms: u32) -> Result<klangfunk_core::ring::RingTx, String> {
        let host = cpal::default_host();
        let device = host
            .output_devices()
            .map_err(|e| e.to_string())?
            .find(|d| d.name().is_ok_and(|n| n == name))
            .ok_or_else(|| if name.is_empty() { "choose the headphone card".to_owned() } else { format!("{name} is not connected") })?;
        let default = device.default_output_config().map_err(|e| e.to_string())?;
        let range = device
            .supported_output_configs()
            .map_err(|e| e.to_string())?
            .filter(|c| c.sample_format() == SampleFormat::F32 && c.channels() >= 2)
            .min_by_key(|c| c.channels())
            .ok_or("the headphone card has no stereo f32 mode")?;
        let rate = default.sample_rate().0.clamp(range.min_sample_rate().0, range.max_sample_rate().0);
        let config: cpal::StreamConfig = range.with_sample_rate(cpal::SampleRate(rate)).into();
        let channels = config.channels as usize;
        let (tx, rx) = klangfunk_core::ring::ring();
        let mut reader = klangfunk_core::cue_reader::CueReader::new(rx, src_rate, rate, delay_ms);
        let stream = device
            .build_output_stream(
                &config,
                move |data: &mut [f32], _| reader.render(data, channels),
                |e| eprintln!("klangfunk: headphone audio error: {e}"),
                None,
            )
            .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        self.cue_stream = Some(stream);
        Ok(tx)
    }

    /// Whether the headphone output is on and fits the open device.
    pub fn cue_ready(&self) -> bool {
        match self.core.lock().map(|m| m.route.cue) {
            Ok(CueRoute::Off) | Err(_) => false,
            Ok(CueRoute::SplitMono) => self.channels >= 2,
            Ok(CueRoute::Pair(p)) => self.channels >= 2 * p + 2,
            Ok(CueRoute::Device) => self.cue_stream.is_some(),
        }
    }
}
