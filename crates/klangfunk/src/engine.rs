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

/// Quiet reconnects tried before giving up (the wait grows from 2 s to 30 s, so about 14 minutes).
const MAX_RECONNECTS: u32 = 30;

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
    /// Quiet reconnects tried since the connection last held, and when the last one started.
    reconnects: u32,
    last_reconnect: Option<std::time::Instant>,
    connected_at: Option<std::time::Instant>,
    /// Stall watch: the underrun count last seen, when it last rose, when the stall began, when we last recovered.
    seen_under: u32,
    under_at: Option<std::time::Instant>,
    stall_since: Option<std::time::Instant>,
    last_recover: Option<std::time::Instant>,
    /// The last song asked for and when: the same one again, or one after another too fast, is ignored.
    last_load: Option<(String, std::time::Instant)>,
    /// A Spotify song asked for while the connection is coming back; it loads when it is up.
    pub pending: Option<Track>,
    /// The song on the deck.
    pub track: Option<Track>,
    /// The player of a connection that dropped while its song was in memory: it keeps
    /// playing that song to the end while the connection comes back (then it is let go).
    lame: Option<SpotifyDeck>,
}

impl DeckHandle {
    /// Estado da faixa carregada, da fonte que está ativa.
    pub fn info(&self) -> &Info {
        match (self.active, self.lame.as_ref().or(self.spotify.as_ref())) {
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

    /// Puts a song on the deck. `Err` says why it could not (shown to the person).
    pub fn load(&mut self, t: &Track) -> Result<(), String> {
        self.load_from(t, 0.0)
    }

    /// Like `load`, with the playhead at `start` seconds.
    pub fn load_from(&mut self, t: &Track, start: f64) -> Result<(), String> {
        // the same song again within two seconds, or another one within 0.7 s, is a double press:
        // each load costs the Spotify account a set of requests
        let key = match &t.source {
            Source::File { path } => path.display().to_string(),
            Source::Spotify { uri } => uri.clone(),
        };
        if let Some((k, at)) = &self.last_load {
            if *k == key && at.elapsed().as_secs_f32() < 2.0 {
                return Ok(());
            }
            if at.elapsed().as_millis() < 700 {
                return Err("One song at a time: wait a moment.".into());
            }
        }
        self.last_load = Some((key, std::time::Instant::now()));
        self.pending = None;
        self.lame = None;
        self.params.play.store(false, std::sync::atomic::Ordering::Relaxed);
        self.params.rev.store(false, std::sync::atomic::Ordering::Relaxed);
        self.params.loop_cmd.store(klangfunk_core::deck::LOOP_CLEAR, std::sync::atomic::Ordering::Relaxed);
        match &t.source {
            Source::File { path } => {
                if let Some(s) = &self.spotify {
                    s.stop();
                }
                let _ = self.file.tx.send(Cmd::Load(path.clone()));
                if start > 0.0 {
                    let _ = self.file.tx.send(Cmd::Seek(start));
                }
                self.active = Active::File;
            }
            Source::Spotify { uri } => {
                let Some(s) = &self.spotify else {
                    return Err(format!("Deck {} is not connected to Spotify. Open its menu and connect.", if self.slot == 0 { "A" } else { "B" }));
                };
                let _ = self.file.tx.send(Cmd::Unload);
                self.wave.reset(if self.spotify_wave { t.duration_ms as u64 * klangfunk_core::SOURCE_RATE as u64 / 1000 } else { 0 });
                s.load(uri, t.duration_ms, (start * 1000.0) as u32)?;
                self.active = Active::Spotify;
            }
        }
        self.track = Some(t.clone());
        self.title = t.title.clone();
        self.artist = t.artist_line();
        self.cover_url = matches!(t.source, Source::Spotify { .. }).then(|| t.cover_url.clone()).flatten();
        Ok(())
    }

    /// Takes the song off the deck. Not while it plays.
    pub fn unload(&mut self) -> Result<(), String> {
        if self.params.play.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("Pause the deck before unloading it.".into());
        }
        self.lame = None;
        if let Some(s) = &self.spotify {
            s.stop();
        }
        let _ = self.file.tx.send(Cmd::Unload);
        self.params.rev.store(false, std::sync::atomic::Ordering::Relaxed);
        self.params.loop_cmd.store(klangfunk_core::deck::LOOP_CLEAR, std::sync::atomic::Ordering::Relaxed);
        self.tx.flush(0);
        self.wave.reset(0);
        self.active = Active::None;
        self.last_load = None;
        self.pending = None;
        self.track = None;
        self.title.clear();
        self.artist.clear();
        self.cover_url = None;
        Ok(())
    }

    /// Called every frame. A Spotify song that is playing but starving for a few
    /// seconds (a stream that went stale while the deck sat idle) is loaded again
    /// where it was. Returns true when it did.
    pub fn watch(&mut self) -> bool {
        use std::{sync::atomic::Ordering::Relaxed, time::{Duration, Instant}};
        let under = self.params.underruns.load(Relaxed);
        let now = Instant::now();
        if under != self.seen_under {
            self.seen_under = under;
            self.under_at = Some(now);
            self.stall_since.get_or_insert(now);
        } else if self.under_at.is_none_or(|t| t.elapsed() > Duration::from_millis(600)) {
            self.stall_since = None;
        }
        let playing = self.params.play.load(Relaxed) && self.active == Active::Spotify;
        let stalled = self.stall_since.is_some_and(|t| t.elapsed() > Duration::from_secs(3));
        if playing && stalled && self.last_recover.is_none_or(|t| t.elapsed() > Duration::from_secs(10)) {
            self.last_recover = Some(now);
            self.stall_since = None;
            let ms = (self.position.frames() as f64 / klangfunk_core::SOURCE_RATE as f64 * 1000.0) as u32;
            if let Some(s) = self.spotify.as_ref().filter(|s| !s.complete()) {
                return s.reload(ms);
            }
        }
        false
    }

    pub fn seek(&self, secs: f64) {
        match (self.active, self.lame.as_ref().or(self.spotify.as_ref())) {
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
        self.reconnects = 0;
        let (tx, rx) = mpsc::channel();
        let (ring_tx, handle) = (self.tx.clone(), rt.clone());
        self.login_task = Some(rt.spawn(async move {
            let r = Account::login(&dir).await.map(|a| SpotifyDeck::new(a, ring_tx, handle));
            let _ = tx.send(r);
        }));
        self.login_rx = Some(rx);
        self.login = Login::Connecting;
    }

    /// Plays through an account that another deck already connected (one login for both).
    pub fn share_account(&mut self, account: Account, rt: &tokio::runtime::Handle) {
        self.login = Login::Connected(account.username.clone());
        self.spotify = Some(SpotifyDeck::new(account, self.tx.clone(), rt.clone()));
        self.connected_at = Some(std::time::Instant::now());
    }

    /// For the dot on the disc: `Some(false)` while a Spotify song is still being
    /// downloaded into memory, `Some(true)` once all of it is there, `None` otherwise.
    pub fn download_state(&self) -> Option<bool> {
        if self.active != Active::Spotify || !self.info().loaded.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        self.lame.as_ref().or(self.spotify.as_ref()).map(|s| s.complete())
    }

    /// When a song was last put on this deck.
    pub fn last_load_at(&self) -> Option<std::time::Instant> {
        self.last_load.as_ref().map(|(_, t)| *t)
    }

    /// Whether the connection is on its way back by itself (so a load can wait for it).
    pub fn recovering(&self) -> bool {
        matches!(self.login, Login::Connecting) || (matches!(self.login, Login::Failed(_)) && self.reconnects < MAX_RECONNECTS && self.has_saved_login())
    }

    /// Keeps a song to load as soon as the connection is back.
    pub fn queue(&mut self, t: &Track) {
        self.title = t.title.clone();
        self.artist = t.artist_line();
        self.pending = Some(t.clone());
    }

    /// The account of this deck's player, when it is connected.
    pub fn account(&self) -> Option<Account> {
        self.spotify.as_ref().map(|s| s.account.clone())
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
        self.lame = None;
        if let Some(dir) = &self.slot_dir {
            let _ = std::fs::remove_file(dir.join("credentials.json"));
        }
    }

    /// Chamado a cada quadro: recolhe o resultado do login, se chegou.
    /// With `auto`, a dropped connection is retried by itself from the saved login
    /// (never opening the browser), a few times, a little further apart each time.
    pub fn poll_login(&mut self, rt: &tokio::runtime::Handle, auto: bool) {
        // a connection that dropped: the name must not stay on the deck as if it were still there
        if self.spotify.as_ref().is_some_and(|s| s.account.session.is_invalid()) {
            // one that had held for a minute starts the count again
            if self.connected_at.is_some_and(|t| t.elapsed().as_secs() > 60) {
                self.reconnects = 0;
            }
            self.connected_at = None;
            // a song already in memory keeps playing while the connection comes back
            let keep = self.active == Active::Spotify && self.spotify.as_ref().is_some_and(|s| s.has_audio());
            if keep {
                self.lame = self.spotify.take();
            } else {
                if let Some(s) = &self.spotify {
                    s.stop();
                }
                if self.active == Active::Spotify {
                    self.active = Active::None;
                }
                self.spotify = None;
            }
            self.login = Login::Failed("the connection to Spotify was lost".into());
        }
        if auto && self.spotify.is_none() && self.login_rx.is_none() && matches!(self.login, Login::Failed(_)) && self.reconnects < MAX_RECONNECTS && self.has_saved_login() {
            let jitter = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_millis() as u64);
            let wait = std::time::Duration::from_secs((2u64 << self.reconnects.min(4)).min(30)) + std::time::Duration::from_millis(jitter);
            if self.last_reconnect.is_none_or(|t| t.elapsed() >= wait) {
                self.reconnects += 1;
                self.last_reconnect = Some(std::time::Instant::now());
                if let Some(dir) = self.slot_dir.clone() {
                    let (tx, rx) = mpsc::channel();
                    let (ring_tx, handle) = (self.tx.clone(), rt.clone());
                    self.login_task = Some(rt.spawn(async move {
                        let r = Account::reconnect(&dir).await.map(|a| SpotifyDeck::new(a, ring_tx, handle));
                        let _ = tx.send(r);
                    }));
                    self.login_rx = Some(rx);
                    self.login = Login::Connecting;
                }
            }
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
                    self.connected_at = Some(std::time::Instant::now());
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
    /// What is saved in the settings (`pulse:<sink>` for a sound-server output).
    pub name: String,
    /// What the menu shows.
    pub label: String,
    /// The most channels any of its f32 modes has.
    pub max_channels: usize,
}

/// All output devices of the platform's default audio host
/// (CoreAudio on macOS, ALSA/PipeWire/JACK on Linux through cpal).
pub fn list_outputs() -> Vec<OutputInfo> {
    let host = cpal::default_host();
    let sinks = crate::pulse::list_sinks();
    let mut out: Vec<OutputInfo> = host
        .output_devices()
        .map(|it| {
            it.filter_map(|d| {
                let name = d.name().ok()?;
                // with a sound server, "pipewire" and "pulse" are only other names for its default
                // (and its raw ALSA plugs: hw:, plughw:, surround, hdmi, dmix... are not cards, only ways in)
                if !sinks.is_empty() {
                    return None;
                }
                let max_channels = d.supported_output_configs().ok()?.filter(|c| c.sample_format() == SampleFormat::F32).map(|c| c.channels() as usize).max().unwrap_or(2);
                Some(OutputInfo { label: name.clone(), name, max_channels })
            })
            .collect()
        })
        .unwrap_or_default();
    // each card the sound server has, by name: this is how two cards are told apart
    out.extend(sinks.into_iter().map(|s| OutputInfo { name: format!("{}{}", crate::pulse::PREFIX, s.name), label: s.description, max_channels: s.channels.max(2) }));
    out
}

/// The rate used for a sound-server output: the server converts to the card's own.
const PULSE_RATE: u32 = 48_000;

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

/// A deck's handle and its audio-side half, for slot `idx` (2 = the preview).
fn new_handle(idx: usize, slot_dir: Option<PathBuf>) -> (DeckHandle, Deck) {
    let (tx, rx) = ring();
    let params = Arc::new(DeckParams::default());
    let deck = Deck::new(rx, params.clone(), 48_000);
    let handle = DeckHandle {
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
        slot_dir,
        login_rx: None,
        login_task: None,
        reconnects: 0,
        last_reconnect: None,
        connected_at: None,
        seen_under: 0,
        under_at: None,
        stall_since: None,
        last_recover: None,
        last_load: None,
        pending: None,
        track: None,
        lame: None,
    };
    (handle, deck)
}

pub struct Engine {
    pub decks: [DeckHandle; 2],
    /// The preview (heard only in the headphones).
    pub preview: DeckHandle,
    pub mixer: Arc<MixerParams>,
    pub device_name: String,
    /// The channel count of the open output (0 when no sound card is open).
    pub channels: usize,
    pub rt: tokio::runtime::Runtime,
    core: Arc<Mutex<Mixer>>,
    stream: Option<cpal::Stream>,
    cue_stream: Option<cpal::Stream>,
    /// The headphones (or the main mix) on a sound-server output instead of a `cpal` stream.
    cue_pulse: Option<crate::pulse::Playback>,
    master_pulse: Option<crate::pulse::Playback>,
    /// Set when the headphone output went away (unplugged, server restarted).
    pub cue_lost: Arc<std::sync::atomic::AtomicBool>,
    /// The main mix's rate: what the headphone queue is filled at.
    master_rate: u32,
    /// The headphone route in use (kept here so the interface never has to take the audio lock).
    cue_route: CueRoute,
    /// Set by the audio thread when the sound card's stream failed (unplugged, changed).
    pub audio_lost: Arc<std::sync::atomic::AtomicBool>,
    /// How much of each audio block's time the mixer takes (0..1, smoothed, peaks hold a moment).
    pub audio_load: Arc<klangfunk_core::atomic::AtomicF32>,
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
            let (handle, deck) = new_handle(idx, data_dir.as_ref().map(|d| d.join("accounts").join(slot)));
            handles.push(handle);
            decks.push(deck);
        }
        // the preview deck: the same machinery, heard only in the headphones
        let (pv, pdeck) = new_handle(2, None);
        pv.params.cue.store(true, std::sync::atomic::Ordering::Relaxed);
        let [a, b]: [Deck; 2] = decks.try_into().map_err(|_| "decks")?;
        let [da, db]: [DeckHandle; 2] = handles.try_into().map_err(|_| "decks")?;
        let mut e = Self {
            decks: [da, db],
            mixer: mixer_params.clone(),
            device_name: String::new(),
            channels: 0,
            rt,
            preview: pv,
            core: Arc::new(Mutex::new({
                let mut m = Mixer::new([a, b], mixer_params);
                m.preview = Some(pdeck);
                m
            })),
            stream: None,
            cue_stream: None,
            cue_pulse: None,
            master_pulse: None,
            cue_lost: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            master_rate: 48_000,
            cue_route: CueRoute::Off,
            audio_lost: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            audio_load: Arc::new(klangfunk_core::atomic::AtomicF32::new(0.0)),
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
        self.master_pulse = None;
        self.cue_stream = None;
        self.cue_pulse = None;
        self.cue_error = None;
        self.cue_lost.store(false, std::sync::atomic::Ordering::Relaxed);
        self.channels = 0;
        self.cue_route = cfg.route.cue;
        // the main mix on a sound-server output: its own thread, paced by that card
        if let Some(sink) = cfg.device.strip_prefix(crate::pulse::PREFIX) {
            if cfg.route.channels_needed() > 2 {
                return Err("a sound-server output is stereo: choose Outputs 1+2".into());
            }
            {
                let mut m = self.core.lock().map_err(|_| "audio lock")?;
                m.set_rate(PULSE_RATE);
                m.route = cfg.route;
                m.cue_tx = None;
            }
            self.master_rate = PULSE_RATE;
            self.attach_cue(cfg);
            let (core, load) = (self.core.clone(), self.audio_load.clone());
            let play = crate::pulse::Playback::start(sink, "KlangFunk main mix", PULSE_RATE, 2, 40, self.audio_lost.clone(), move |data| match core.try_lock() {
                Ok(mut m) => {
                    let t = std::time::Instant::now();
                    m.render(data, 2);
                    let used = t.elapsed().as_secs_f32() / ((data.len() / 2) as f32 / PULSE_RATE as f32).max(1e-6);
                    let old = load.get();
                    load.set(if used > old { used } else { old + (used - old) * 0.02 });
                }
                Err(_) => data.fill(0.0),
            })?;
            self.master_pulse = Some(play);
            self.channels = 2;
            self.device_name = sink.to_owned();
            self.audio_lost.store(false, std::sync::atomic::Ordering::Relaxed);
            return Ok(());
        }
        let (device, config) = pick(cfg)?;
        let channels = config.channels as usize;
        {
            let mut m = self.core.lock().map_err(|_| "audio lock")?;
            m.set_rate(config.sample_rate.0);
            m.route = cfg.route;
            m.cue_tx = None;
        }
        self.master_rate = config.sample_rate.0;
        self.attach_cue(cfg);
        let core = self.core.clone();
        let lost = self.audio_lost.clone();
        let load = self.audio_load.clone();
        let rate = config.sample_rate.0 as f32;
        let stream = device
            .build_output_stream(
                &config,
                move |data: &mut [f32], _| match core.try_lock() {
                    Ok(mut m) => {
                        let t = std::time::Instant::now();
                        m.render(data, channels);
                        let used = t.elapsed().as_secs_f32() / ((data.len() / channels.max(1)) as f32 / rate).max(1e-6);
                        let old = load.get();
                        load.set(if used > old { used } else { old + (used - old) * 0.02 });
                    }
                    Err(_) => data.fill(0.0),
                },
                move |e| {
                    eprintln!("klangfunk: audio error: {e}");
                    // only a card that went away is reopened; a hiccup of the stream is not worth a restart
                    if matches!(e, cpal::StreamError::DeviceNotAvailable) {
                        lost.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                },
                None,
            )
            .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        self.stream = Some(stream);
        self.channels = channels;
        self.device_name = device.name().unwrap_or_default();
        self.audio_lost.store(false, std::sync::atomic::Ordering::Relaxed);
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

    /// Headphones on their own card: a queue carries the cue bus across. A failure is
    /// kept in `cue_error` (the main mix still plays).
    fn attach_cue(&mut self, cfg: &AudioConfig) {
        if cfg.route.cue != CueRoute::Device {
            return;
        }
        match self.open_cue_device(&cfg.cue_device, self.master_rate, cfg.cue_delay_ms) {
            Ok(tx) => {
                if let Ok(mut m) = self.core.lock() {
                    m.cue_tx = Some(tx);
                }
            }
            Err(m) => self.cue_error = Some(m),
        }
    }

    /// Whether the headphone output wants (re)opening: wanted, and not running.
    pub fn cue_wanted_but_down(&self, cfg: &AudioConfig) -> bool {
        cfg.route.cue == CueRoute::Device && !cfg.cue_device.is_empty() && (!self.cue_ready() || self.cue_lost.load(std::sync::atomic::Ordering::Relaxed))
    }

    /// Opens the headphone output again without touching the main mix (it went
    /// away and came back, or was not there at the start).
    pub fn retry_cue(&mut self, cfg: &AudioConfig) {
        self.cue_stream = None;
        self.cue_pulse = None;
        self.cue_error = None;
        self.cue_lost.store(false, std::sync::atomic::Ordering::Relaxed);
        if let Ok(mut m) = self.core.lock() {
            m.cue_tx = None;
        }
        self.attach_cue(cfg);
    }

    /// Opens the headphone card as its own stream. The master callback fills a
    /// queue with the cue bus at `src_rate`; this stream reads it, resampling
    /// (the two cards' clocks differ) and nudging the speed to hold the fill.
    fn open_cue_device(&mut self, name: &str, src_rate: u32, delay_ms: u32) -> Result<klangfunk_core::ring::RingTx, String> {
        if let Some(sink) = name.strip_prefix(crate::pulse::PREFIX) {
            let (tx, rx) = klangfunk_core::ring::ring();
            let mut reader = klangfunk_core::cue_reader::CueReader::new(rx, src_rate, PULSE_RATE, delay_ms);
            let play = crate::pulse::Playback::start(sink, "KlangFunk headphones", PULSE_RATE, 2, 40, self.cue_lost.clone(), move |data| reader.render(data, 2))?;
            self.cue_pulse = Some(play);
            return Ok(tx);
        }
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
        match self.cue_route {
            CueRoute::Off => false,
            CueRoute::SplitMono => self.channels >= 2,
            CueRoute::Pair(p) => self.channels >= 2 * p + 2,
            CueRoute::Device => (self.cue_stream.is_some() || self.cue_pulse.is_some()) && !self.cue_lost.load(std::sync::atomic::Ordering::Relaxed),
        }
    }
}
