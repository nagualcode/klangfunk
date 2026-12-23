//! Liga o núcleo de áudio à placa de som (cpal) e guarda as alças da interface.

use cpal::{
    SampleFormat,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use klangfunk_core::{
    atomic::AtomicF32,
    deck::{Deck, DeckParams, LOOP_CLEAR},
    file_source::{self, Cmd, FileSource, Info},
    mixer::{CueRoute, Mixer, MixerParams, Route},
    ring::{Position, RingTx, ring},
};
use crate::pulse::{Phase, Playback};
use klangfunk_library::{Source, Track};
use klangfunk_spotify::{Account, LoginError, SpotifyDeck};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, TryLockError,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        mpsc,
    },
    time::{Duration, Instant},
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

/// Two loads closer together than this are a slip of the finger: each one costs the
/// Spotify account a set of requests.
const LOAD_GAP: Duration = Duration::from_millis(700);

/// Tudo o que a interface precisa de um deck.
pub struct DeckHandle {
    pub slot: usize,
    pub params: Arc<DeckParams>,
    pub position: Position,
    pub file: FileSource,
    /// The Spotify side of the deck. It outlives a connection that drops: the song on it plays
    /// on from memory, and the next connection takes over where that one stopped (`attach`).
    spotify: Option<SpotifyDeck>,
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
    login_rx: Option<mpsc::Receiver<Result<Account, LoginError>>>,
    login_task: Option<tokio::task::JoinHandle<()>>,
    /// The sign-in under way was asked for by the person, and may open the browser.
    pub browser: bool,
    /// Quiet reconnects tried since the connection last held, and when the next one is due
    /// (`None`: it is of no use to try by itself).
    reconnects: u32,
    retry_at: Option<Instant>,
    connected_at: Option<Instant>,
    /// The last song asked for and when: the same one again, or one after another too fast, is ignored.
    last_load: Option<(String, Instant)>,
    /// A Spotify song asked for while the connection is coming back; it loads when it is up.
    pub pending: Option<Track>,
    /// The song on the deck.
    pub track: Option<Track>,
}

impl DeckHandle {
    /// Estado da faixa carregada, da fonte que está ativa.
    pub fn info(&self) -> &Info {
        match (self.active, &self.spotify) {
            (Active::Spotify, Some(s)) => &s.info,
            _ => &self.file.info,
        }
    }

    pub fn name(&self) -> &'static str {
        if self.slot == 0 { "A" } else { "B" }
    }

    /// No song on the deck, or one that did not open. PLAY then does what the load button does.
    pub fn empty(&self) -> bool {
        self.active == Active::None || self.info().failed.load(Relaxed)
    }

    /// Fills the deck with a made-up song, for screenshots and tests.
    pub fn demo(&mut self, title: &str, artist: &str, dur_secs: f32, pos_secs: f64) {
        self.title = title.into();
        self.artist = artist.into();
        self.file.info.duration_secs.set(dur_secs);
        self.file.info.loaded.store(true, Relaxed);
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
        match &t.source {
            Source::File { .. } => true,
            // (the song that is already here, whole, needs no connection)
            Source::Spotify { uri } => self.online() || self.spotify.as_ref().is_some_and(|s| s.has_whole(uri)),
        }
    }

    /// Puts a song on the deck. `Err` says why it could not (shown to the person).
    pub fn load(&mut self, t: &Track) -> Result<(), String> {
        self.load_from(t, 0.0)
    }

    /// Like `load`, with the playhead at `start` seconds.
    pub fn load_from(&mut self, t: &Track, start: f64) -> Result<(), String> {
        // first of all, without touching what is on the deck: it may be playing
        if !self.can_load(t) {
            return Err(format!("Deck {} is not connected to Spotify. Open its menu and connect.", self.name()));
        }
        // the same song again within two seconds, or another one right behind it, is a double press
        let key = match &t.source {
            Source::File { path } => path.display().to_string(),
            Source::Spotify { uri } => uri.clone(),
        };
        if let Some((k, at)) = &self.last_load {
            if *k == key && at.elapsed().as_secs_f32() < 2.0 {
                return Ok(());
            }
            if at.elapsed() < LOAD_GAP {
                return Err("One song at a time: wait a moment.".into());
            }
        }
        self.last_load = Some((key, Instant::now()));
        self.pending = None;
        self.halt();
        match &t.source {
            Source::File { path } => {
                if let Some(s) = &mut self.spotify {
                    s.stop();
                }
                let _ = self.file.tx.send(Cmd::Load(path.clone()));
                if start > 0.0 {
                    let _ = self.file.tx.send(Cmd::Seek(start));
                }
                self.active = Active::File;
            }
            Source::Spotify { uri } => {
                let _ = self.file.tx.send(Cmd::Unload);
                self.wave.reset(if self.spotify_wave { t.duration_ms as u64 * klangfunk_core::SOURCE_RATE as u64 / 1000 } else { 0 });
                if let Some(s) = &mut self.spotify
                    && let Err(e) = s.load(uri, t.duration_ms, (start * 1000.0) as u32)
                {
                    self.clear();
                    return Err(e);
                }
                self.active = Active::Spotify;
            }
        }
        // (at once, not at the next tick: a PLAY from the controller may be right behind)
        self.params.loaded.store(true, Relaxed);
        self.track = Some(t.clone());
        self.title = t.title.clone();
        self.artist = t.artist_line();
        self.cover_url = matches!(t.source, Source::Spotify { .. }).then(|| t.cover_url.clone()).flatten();
        Ok(())
    }

    /// Takes the song off the deck. Not while it plays.
    pub fn unload(&mut self) -> Result<(), String> {
        if self.params.play.load(Relaxed) {
            return Err("Pause the deck before unloading it.".into());
        }
        self.clear();
        Ok(())
    }

    /// The playing state of a deck whose song is changing: stopped, forwards, no loop.
    fn halt(&self) {
        let p = &self.params;
        p.play.store(false, Relaxed);
        p.rev.store(false, Relaxed);
        p.over.store(false, Relaxed);
        p.loop_cmd.store(LOOP_CLEAR, Relaxed);
    }

    /// Empties the deck, playing or not.
    fn clear(&mut self) {
        self.halt();
        if let Some(s) = &mut self.spotify {
            s.stop();
        }
        let _ = self.file.tx.send(Cmd::Unload);
        self.tx.flush(0);
        self.wave.reset(0);
        self.active = Active::None;
        self.params.loaded.store(false, Relaxed);
        self.last_load = None;
        self.pending = None;
        self.track = None;
        self.title.clear();
        self.artist.clear();
        self.cover_url = None;
    }

    /// Called all the time, also while the window is hidden: keeps the deck's controls in step with
    /// what is on it, and loads what was asked for while the connection was away. Returns whether it did.
    pub fn tick(&mut self) -> Result<bool, String> {
        let empty = self.empty();
        self.params.loaded.store(!empty, Relaxed);
        if empty {
            // (a song that did not open, with PLAY already pressed)
            self.params.play.store(false, Relaxed);
        }
        // a song that plays is not cut for one asked for a while ago: that one waits until the deck stops
        if self.pending.is_some() && self.online() && !self.params.play.load(Relaxed) && self.last_load.as_ref().is_none_or(|(_, at)| at.elapsed() >= LOAD_GAP) {
            if let Some(t) = self.pending.take() {
                return self.load(&t).map(|()| true);
            }
        }
        Ok(false)
    }

    /// The PLAY button: plays or pauses. A song that is over plays again from the top.
    pub fn play_pause(&self) {
        let on = !self.params.play.load(Relaxed);
        if on && self.params.over.load(Relaxed) {
            self.seek(0.0);
        }
        self.params.play.store(on, Relaxed);
    }

    pub fn seek(&self, secs: f64) {
        // wherever it goes, the song is not over there (a PLAY may be right behind)
        self.params.over.store(false, Relaxed);
        match (self.active, &self.spotify) {
            (Active::Spotify, Some(s)) => s.seek((secs.max(0.0) * 1000.0) as u32),
            _ => {
                self.tx.reopen();
                let _ = self.file.tx.send(Cmd::Seek(secs));
            }
        }
    }

    // ---- the connection to Spotify ---------------------------------------------------

    /// The connection is up.
    pub fn online(&self) -> bool {
        self.spotify.as_ref().is_some_and(|s| s.online())
    }

    /// The account this deck plays through, while it is connected.
    pub fn account(&self) -> Option<Account> {
        self.spotify.as_ref().and_then(|s| s.account().cloned())
    }

    /// Começa o login desta conta (abre o navegador se faltar credencial).
    pub fn connect(&mut self, rt: &tokio::runtime::Handle) {
        if !matches!(self.login, Login::Connecting) {
            self.reconnects = 0;
            self.enter(rt, true);
        }
    }

    /// Signs in from the saved login, if there is one. The browser stays closed.
    pub fn connect_quietly(&mut self, rt: &tokio::runtime::Handle) {
        if matches!(self.login, Login::Idle) && self.has_saved_login() {
            self.enter(rt, false);
        }
    }

    fn enter(&mut self, rt: &tokio::runtime::Handle, browser: bool) {
        let Some(dir) = self.slot_dir.clone() else { return };
        let (tx, rx) = mpsc::channel();
        self.login_task = Some(rt.spawn(async move {
            let _ = tx.send(if browser { Account::login(&dir).await } else { Account::reconnect(&dir).await });
        }));
        self.login_rx = Some(rx);
        self.browser = browser;
        self.login = Login::Connecting;
    }

    /// Puts a live connection on the deck: its own, or one that another deck made (one login for
    /// both). The song that is on it goes on, and what was missing of it is downloaded through this one.
    pub fn attach(&mut self, account: Account, rt: &tokio::runtime::Handle) {
        self.login = Login::Connected(account.username.clone());
        self.connected_at = Some(Instant::now());
        match &mut self.spotify {
            Some(s) => s.revive(account),
            None => self.spotify = Some(SpotifyDeck::new(account, self.tx.clone(), rt.clone())),
        }
    }

    /// For the dot on the disc: `Some(false)` while a Spotify song is still being
    /// downloaded into memory, `Some(true)` once all of it is there, `None` otherwise.
    pub fn download_state(&self) -> Option<bool> {
        if self.active != Active::Spotify || self.empty() {
            return None;
        }
        self.spotify.as_ref().map(|s| s.complete())
    }

    /// When a song was last put on this deck.
    pub fn last_load_at(&self) -> Option<Instant> {
        self.last_load.as_ref().map(|(_, t)| *t)
    }

    /// Whether the connection is on its way back by itself (so a load can wait for it).
    pub fn recovering(&self) -> bool {
        match self.login {
            Login::Connecting => true,
            Login::Failed(_) => self.retry_at.is_some() && self.has_saved_login(),
            _ => false,
        }
    }

    /// Whether this deck has a player login stored on disk.
    pub fn has_saved_login(&self) -> bool {
        self.slot_dir.as_ref().is_some_and(|d| d.join("credentials.json").is_file())
    }

    /// Reuses another deck's stored player login (same account on both decks).
    pub fn copy_login_from(&mut self, other: &DeckHandle) -> Result<(), String> {
        let (Some(from), Some(to)) = (&other.slot_dir, &self.slot_dir) else { return Err("no data folder".into()) };
        std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
        std::fs::copy(from.join("credentials.json"), to.join("credentials.json")).map_err(|e| format!("deck {} has no saved login yet ({e})", other.name()))?;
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
        if self.active == Active::Spotify {
            self.clear();
        }
        self.pending = None;
        self.spotify = None;
        if let Some(dir) = &self.slot_dir {
            let _ = std::fs::remove_file(dir.join("credentials.json"));
        }
    }

    /// Chamado o tempo todo: recolhe o resultado do login, se chegou.
    /// With `auto`, a dropped connection is brought back by itself from the saved login
    /// (never opening the browser), for as long as it takes.
    pub fn poll_login(&mut self, rt: &tokio::runtime::Handle, auto: bool) {
        // a connection that dropped: the name must not stay on the deck as if it were still there
        if matches!(self.login, Login::Connected(_)) && self.spotify.as_ref().is_some_and(|s| !s.online()) {
            // one that had held for a minute starts the count again
            if self.connected_at.take().is_some_and(|t| t.elapsed().as_secs() > 60) {
                self.reconnects = 0;
            }
            self.failed("the connection to Spotify was lost".into(), Some(retry_wait(self.reconnects)));
        }
        if auto && matches!(self.login, Login::Failed(_)) && self.retry_at.is_some_and(|t| Instant::now() >= t) && self.has_saved_login() {
            self.reconnects += 1;
            self.enter(rt, false);
        }
        let Some(rx) = &self.login_rx else { return };
        let answer = match rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return,
            // the task died before answering
            Err(mpsc::TryRecvError::Disconnected) => Err(LoginError::Connect("the sign-in stopped unexpectedly".into())),
        };
        self.login_rx = None;
        match answer {
            Ok(account) => self.attach(account, rt),
            Err(e) => {
                let wait = match e {
                    LoginError::Connect(_) => Some(retry_wait(self.reconnects)),
                    // Spotify said no: it may be a mistake of theirs, but it is not worth asking all the time
                    LoginError::Refused(_) | LoginError::OAuth(_) => Some(Duration::from_secs(60)),
                    LoginError::NotPremium | LoginError::Cache(_) => None,
                };
                self.failed(e.to_string(), wait);
            }
        }
    }

    fn failed(&mut self, why: String, again_in: Option<Duration>) {
        self.login = Login::Failed(why);
        self.retry_at = again_in.map(|w| Instant::now() + w);
    }
}

/// How long to wait before quiet reconnect number `n`: at first hardly at all (Spotify closes
/// connections now and then, and takes the next one at once), then longer, up to 15 s. It never
/// gives up: a party is longer than most outages, and an attempt disturbs nothing.
fn retry_wait(n: u32) -> Duration {
    let secs = [0.3, 2.0, 4.0, 8.0].get(n as usize).copied().unwrap_or(15.0);
    // up to a quarter more, so that everybody who lost Spotify together does not knock together
    let dice = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.subsec_millis() as f64 / 1000.0);
    Duration::from_secs_f64(secs * (1.0 + 0.25 * dice))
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
        browser: false,
        reconnects: 0,
        retry_at: None,
        connected_at: None,
        last_load: None,
        pending: None,
        track: None,
    };
    (handle, deck)
}

/// Tells a hiccup of a card's stream from a card that is gone, and sets `lost` for the second.
/// On Linux cpal does not say which one it is: a card that went away is the same error over and
/// over, as fast as its thread can run, and never one more request for audio.
#[derive(Clone)]
struct Vitals {
    what: &'static str,
    errors: Arc<AtomicU32>,
    lost: Arc<AtomicBool>,
}

impl Vitals {
    /// Errors in a row, with no audio asked for in between, that mean the card is gone.
    const GONE: u32 = 50;

    fn new(what: &'static str, lost: &Arc<AtomicBool>) -> Self {
        Self { what, errors: Arc::default(), lost: lost.clone() }
    }

    /// The card asked for audio.
    fn beat(&self) {
        self.errors.store(0, Relaxed);
    }

    fn error(&self, e: &cpal::StreamError) {
        let n = self.errors.fetch_add(1, Relaxed) + 1;
        if n == 1 {
            eprintln!("klangfunk: {}: {e}", self.what);
        } else {
            // the thread of a dead stream would take a whole core until the stream is reopened
            std::thread::sleep(Duration::from_millis(5));
        }
        if n >= Self::GONE || matches!(e, cpal::StreamError::DeviceNotAvailable) {
            self.lost.store(true, Relaxed);
        }
    }
}

/// One block of the main mix, straight into the card's buffer.
fn render_block(core: &Mutex<Mixer>, load: &AtomicF32, data: &mut [f32], channels: usize, rate: f32) {
    let start = Instant::now();
    // The interface takes this lock only to change the headphone queue, and holds it for a moment.
    // Waiting for that is never heard; giving up, as this once did, is a block of silence for the whole room.
    let mut mixer = loop {
        match core.try_lock() {
            Ok(m) => break m,
            Err(TryLockError::Poisoned(e)) => break e.into_inner(),
            Err(TryLockError::WouldBlock) if start.elapsed() < Duration::from_millis(3) => std::thread::sleep(Duration::from_micros(20)),
            Err(TryLockError::WouldBlock) => return data.fill(0.0),
        }
    };
    mixer.render(data, channels);
    drop(mixer);
    let used = start.elapsed().as_secs_f32() / ((data.len() / channels.max(1)) as f32 / rate).max(1e-6);
    let old = load.get();
    load.set(if used > old { used } else { old + (used - old) * 0.02 });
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
    cue_pulse: Option<Playback>,
    master_pulse: Option<Playback>,
    /// The mixer's end of the headphone queue, until the headphone output is open: filled before
    /// anybody reads it, it would put the headphones seconds behind the room.
    cue_next: Option<RingTx>,
    /// Set when the headphone output went away (unplugged, server restarted).
    pub cue_lost: Arc<AtomicBool>,
    /// The main mix's rate: what the headphone queue is filled at.
    master_rate: u32,
    /// The headphone route in use (kept here so the interface never has to take the audio lock).
    cue_route: CueRoute,
    /// Set when the sound card's stream failed (unplugged, changed) or did not open: it wants opening again.
    pub audio_lost: Arc<AtomicBool>,
    /// Why the sound card is not open, when it is not.
    pub audio_error: Option<String>,
    /// How much of each audio block's time the mixer takes (0..1, smoothed, peaks hold a moment).
    pub audio_load: Arc<AtomicF32>,
    /// Why the headphone card could not be opened (the main output still plays).
    pub cue_error: Option<String>,
}

impl Engine {
    /// `audio = false` builds the same engine without opening a sound card
    /// (screenshots, tests).
    pub fn start(data_dir: Option<PathBuf>, audio: bool, cfg: &AudioConfig) -> Result<Self, String> {
        // four threads: librespot looks names up with blocking calls, and with the network down one of
        // those takes many seconds; the others keep the rest going (the downloads, the other account)
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().map_err(|e| e.to_string())?;
        let mixer_params = Arc::new(MixerParams::default());
        let (mut decks, mut handles) = (Vec::new(), Vec::new());
        for (idx, slot) in ["deck-a", "deck-b"].into_iter().enumerate() {
            let (handle, deck) = new_handle(idx, data_dir.as_ref().map(|d| d.join("accounts").join(slot)));
            handles.push(handle);
            decks.push(deck);
        }
        // the preview deck: the same machinery, heard only in the headphones
        let (pv, pdeck) = new_handle(2, None);
        pv.params.cue.store(true, Relaxed);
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
            cue_next: None,
            cue_lost: Arc::default(),
            master_rate: 48_000,
            cue_route: CueRoute::Off,
            audio_lost: Arc::default(),
            audio_error: None,
            audio_load: Arc::new(AtomicF32::new(0.0)),
            cue_error: None,
        };
        if audio {
            // a card that is not there yet (to be plugged in, a sound server still starting) is no reason
            // to have nothing: `audio_lost` is set, and the app looks for it again every two seconds
            e.open_audio(cfg);
        }
        Ok(e)
    }

    /// (Re)opens the sound card with `cfg`. The decks keep playing state and
    /// queues; only the output changes. On error the engine stays silent, `audio_error` says why and
    /// `audio_lost` that it wants opening again. (A sound-server output opens on its own time, see `poll_outputs`.)
    pub fn open_audio(&mut self, cfg: &AudioConfig) {
        self.stream = None;
        self.master_pulse = None;
        self.cue_stream = None;
        self.cue_pulse = None;
        self.cue_next = None;
        self.cue_error = None;
        self.cue_lost.store(false, Relaxed);
        self.audio_lost.store(false, Relaxed);
        self.channels = 0;
        self.cue_route = cfg.route.cue;
        match self.open_master(cfg) {
            // (still opening: until it is open, what was wrong before still holds)
            Ok(()) if self.master_pulse.is_some() => {}
            Ok(()) => self.audio_error = None,
            Err(m) => self.no_sound(m),
        }
    }

    fn no_sound(&mut self, why: String) {
        self.master_pulse = None;
        self.channels = 0;
        self.audio_error = Some(why);
        self.audio_lost.store(true, Relaxed);
        // nothing is heard: the meters (and the controller's lights) do not stay at the last thing they showed
        for b in &self.mixer.bands {
            b.set(klangfunk_core::analyzer::FLOOR_DB);
        }
        for peak in [&self.mixer.peak, &self.decks[0].params.peak, &self.decks[1].params.peak] {
            peak.set(0.0);
        }
    }

    /// Called all the time: how the sound-server outputs are doing. They open, and go away, on their own threads.
    pub fn poll_outputs(&mut self) {
        match self.master_pulse.as_ref().map(|p| p.phase()) {
            Some(Phase::Open) => self.audio_error = None,
            Some(Phase::Failed(m)) => self.no_sound(m),
            _ => {}
        }
        match self.cue_pulse.as_ref().map(|p| p.phase()) {
            Some(Phase::Open) if self.cue_next.is_some() => {
                let tx = self.cue_next.take();
                self.cue_error = None;
                self.set_cue_queue(tx);
            }
            Some(Phase::Failed(m)) => {
                self.cue_pulse = None;
                self.cue_next = None;
                self.set_cue_queue(None);
                self.cue_error = Some(m);
                self.cue_lost.store(true, Relaxed);
            }
            _ => {}
        }
    }

    /// The sound card is open and asks for audio.
    pub fn sounding(&self) -> bool {
        self.stream.is_some() || self.master_pulse.as_ref().is_some_and(|p| p.phase() == Phase::Open)
    }

    /// How many times the room heard a cut because the card was not fed in time.
    pub fn output_gaps(&self) -> u32 {
        self.master_pulse.as_ref().map_or(0, |p| p.gaps())
    }

    fn open_master(&mut self, cfg: &AudioConfig) -> Result<(), String> {
        // the main mix on a sound-server output: its own thread, paced by that card
        if let Some(sink) = cfg.device.strip_prefix(crate::pulse::PREFIX) {
            if cfg.route.channels_needed() > 2 {
                return Err("a sound-server output is stereo: choose Outputs 1+2".into());
            }
            self.route_master(cfg, PULSE_RATE);
            let (core, load) = (self.core.clone(), self.audio_load.clone());
            self.master_pulse = Some(Playback::start(sink, "KlangFunk main mix", PULSE_RATE, 2, 40, move |data| render_block(&core, &load, data, 2, PULSE_RATE as f32)));
            self.channels = 2;
            self.device_name = sink.to_owned();
            return Ok(());
        }
        let (device, config) = pick(cfg)?;
        let (channels, rate) = (config.channels as usize, config.sample_rate.0);
        self.route_master(cfg, rate);
        let (core, load) = (self.core.clone(), self.audio_load.clone());
        let vitals = Vitals::new("the sound card", &self.audio_lost);
        let alive = vitals.clone();
        let stream = device
            .build_output_stream(
                &config,
                move |data: &mut [f32], _| {
                    alive.beat();
                    render_block(&core, &load, data, channels, rate as f32);
                },
                move |e| vitals.error(&e),
                None,
            )
            .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        self.stream = Some(stream);
        self.channels = channels;
        self.device_name = device.name().unwrap_or_default();
        Ok(())
    }

    /// Sets the mixer up for a card at `rate` and opens the headphones' side (before the main
    /// stream starts: with it closed, nobody waits for the mixer).
    fn route_master(&mut self, cfg: &AudioConfig, rate: u32) {
        {
            let mut m = self.core.lock().unwrap_or_else(|e| e.into_inner());
            m.set_rate(rate);
            m.route = cfg.route;
            m.cue_tx = None;
        }
        self.master_rate = rate;
        self.attach_cue(cfg);
    }

    /// Hands the mixer its end of the headphone queue (`None`: there is none).
    fn set_cue_queue(&self, tx: Option<RingTx>) {
        let old = std::mem::replace(&mut self.core.lock().unwrap_or_else(|e| e.into_inner()).cue_tx, tx);
        // a megabyte given back: with the lock already free, so that the sound does not wait for it
        drop(old);
    }

    /// Tests only: does the sound card's part, `secs` of it, as fast as the decks are fed. Returns the left channel.
    #[cfg(test)]
    pub(crate) fn pump(&self, secs: f64) -> Vec<f32> {
        let mut out = Vec::new();
        for _ in 0..(secs * 100.0).round() as usize {
            // (a real card gives the sources all the time in the world; this one must not outrun them)
            std::thread::sleep(Duration::from_micros(300));
            let mut block = [0f32; 960];
            render_block(&self.core, &self.audio_load, &mut block, 2, 48_000.0);
            out.extend(block.iter().step_by(2));
        }
        out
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
            Ok(tx) if self.cue_pulse.is_some() => self.cue_next = Some(tx),
            Ok(tx) => {
                self.cue_error = None;
                self.set_cue_queue(Some(tx));
            }
            Err(m) => self.cue_error = Some(m),
        }
    }

    /// Whether the headphone output wants (re)opening: wanted, and neither running nor on its way.
    pub fn cue_wanted_but_down(&self, cfg: &AudioConfig) -> bool {
        cfg.route.cue == CueRoute::Device && !cfg.cue_device.is_empty() && !self.cue_ready() && self.cue_next.is_none()
    }

    /// Opens the headphone output again without touching the main mix (it went
    /// away and came back, or was not there at the start).
    pub fn retry_cue(&mut self, cfg: &AudioConfig) {
        self.cue_stream = None;
        self.cue_pulse = None;
        self.cue_next = None;
        self.cue_lost.store(false, Relaxed);
        self.set_cue_queue(None);
        self.attach_cue(cfg);
    }

    /// Opens the headphone card as its own stream. The master callback fills a
    /// queue with the cue bus at `src_rate`; this stream reads it, resampling
    /// (the two cards' clocks differ) and nudging the speed to hold the fill.
    fn open_cue_device(&mut self, name: &str, src_rate: u32, delay_ms: u32) -> Result<RingTx, String> {
        if let Some(sink) = name.strip_prefix(crate::pulse::PREFIX) {
            let (tx, rx) = ring();
            let mut reader = klangfunk_core::cue_reader::CueReader::new(rx, src_rate, PULSE_RATE, delay_ms);
            self.cue_pulse = Some(Playback::start(sink, "KlangFunk headphones", PULSE_RATE, 2, 40, move |data| reader.render(data, 2)));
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
        let (tx, rx) = ring();
        let mut reader = klangfunk_core::cue_reader::CueReader::new(rx, src_rate, rate, delay_ms);
        let vitals = Vitals::new("the headphone card", &self.cue_lost);
        let alive = vitals.clone();
        let stream = device
            .build_output_stream(
                &config,
                move |data: &mut [f32], _| {
                    alive.beat();
                    reader.render(data, channels);
                },
                move |e| vitals.error(&e),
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
            CueRoute::Device => (self.cue_stream.is_some() || (self.cue_pulse.is_some() && self.cue_next.is_none())) && !self.cue_lost.load(Relaxed),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A stereo 16-bit WAV with a sine of `secs` seconds. The file goes away with the value.
    pub(crate) struct Wav(pub PathBuf);

    impl Wav {
        pub(crate) fn new(name: &str, secs: f64) -> Self {
            let n = (44_100.0 * secs) as u32;
            let mut b = b"RIFF".to_vec();
            b.extend((36 + n * 4).to_le_bytes());
            b.extend(b"WAVEfmt ");
            b.extend(16u32.to_le_bytes());
            for v in [1u16, 2] {
                b.extend(v.to_le_bytes());
            }
            b.extend(44_100u32.to_le_bytes());
            b.extend((44_100u32 * 4).to_le_bytes());
            for v in [4u16, 16] {
                b.extend(v.to_le_bytes());
            }
            b.extend(b"data");
            b.extend((n * 4).to_le_bytes());
            for i in 0..n {
                let v = ((std::f64::consts::TAU * 440.0 * i as f64 / 44_100.0).sin() * 16_000.0) as i16;
                b.extend([v.to_le_bytes(), v.to_le_bytes()].concat());
            }
            let p = std::env::temp_dir().join(format!("klangfunk-{name}-{}.wav", std::process::id()));
            std::fs::write(&p, b).unwrap();
            Self(p)
        }
        pub(crate) fn track(&self, title: &str) -> Track {
            Track::file(&self.0, title, &[], 0)
        }
    }

    impl Drop for Wav {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn engine() -> Engine {
        Engine::start(None, false, &AudioConfig::default()).unwrap()
    }

    fn spotify(id: char) -> Track {
        Track::spotify(&format!("spotify:track:4uLU6hMCjMI75M1A2tKU{id}{id}"), &format!("Song {id}"), &["Somebody"], "Album", 200_000)
    }

    fn settle() {
        std::thread::sleep(Duration::from_millis(150));
    }

    fn loud(x: &[f32]) -> bool {
        x.iter().any(|v| v.abs() > 0.1)
    }

    #[test]
    fn a_song_that_ends_stops_its_deck_alone_and_play_starts_it_over() {
        let mut e = engine();
        let (short, long) = (Wav::new("short", 1.0), Wav::new("long", 20.0));
        e.decks[0].load(&short.track("short")).unwrap();
        e.decks[1].load(&long.track("long")).unwrap();
        settle();
        e.decks[0].play_pause();
        e.decks[1].play_pause();
        assert!(loud(&e.pump(0.5)));
        let playing = |e: &Engine| e.decks.each_ref().map(|d| d.params.play.load(Relaxed));
        assert_eq!(playing(&e), [true, true]);
        e.pump(1.0);
        assert_eq!(playing(&e), [false, true], "A is over, B goes on");
        assert_eq!(e.decks.each_ref().map(|d| d.params.underruns.load(Relaxed)), [0, 0]);
        e.decks[1].play_pause();
        e.pump(0.2);
        assert!(!loud(&e.pump(0.2)));
        // the song is still on the deck, at its end; PLAY plays it from the top
        assert!(!e.decks[0].empty() && e.decks[0].params.over.load(Relaxed));
        e.decks[0].play_pause();
        assert!(playing(&e)[0]);
        settle();
        assert!(loud(&e.pump(0.3)) && playing(&e)[0]);
        assert!(e.decks[0].position.frames() < 25_000);
        // the wheel (or a click on the disc) takes it away from the end too
        e.pump(1.0);
        assert!(!playing(&e)[0]);
        e.decks[0].seek(0.5);
        settle();
        e.pump(0.05);
        e.decks[0].play_pause();
        e.pump(0.1);
        assert!(playing(&e)[0] && e.decks[0].position.frames() > 22_000, "from where it was put, not from the top");
    }

    #[test]
    fn a_load_that_cannot_be_done_leaves_the_music_alone() {
        let mut e = engine();
        let w = Wav::new("alone", 5.0);
        e.decks[0].load(&w.track("w")).unwrap();
        settle();
        e.decks[0].play_pause();
        e.pump(0.2);
        std::thread::sleep(LOAD_GAP);
        assert!(e.decks[0].load(&spotify('A')).unwrap_err().contains("not connected"));
        assert!(loud(&e.pump(0.2)) && e.decks[0].params.play.load(Relaxed) && e.decks[0].title == "w");
    }

    #[test]
    fn a_file_that_does_not_open_leaves_an_empty_deck_even_with_play_pressed() {
        let mut e = engine();
        e.decks[0].load(&Track::file(std::path::Path::new("/no/such.wav"), "x", &[], 0)).unwrap();
        e.decks[0].play_pause();
        settle();
        e.decks[0].tick().unwrap();
        assert!(e.decks[0].empty() && !e.decks[0].params.play.load(Relaxed) && !e.decks[0].params.loaded.load(Relaxed));
    }

    #[test]
    fn a_dropped_connection_keeps_the_song_and_what_was_asked_for_meanwhile_waits_for_the_deck_to_stop() {
        let mut e = engine();
        let rt = e.rt.handle().clone();
        let account = |n: &str| e.rt.block_on(async { Account::stub(n) });
        let (first, second) = (account("one"), account("two"));
        let d = &mut e.decks[0];
        d.attach(first.clone(), &rt);
        d.load(&spotify('A')).unwrap();
        assert!(d.params.loaded.load(Relaxed), "a PLAY from the controller right behind plays it");
        assert!(d.online() && !d.empty() && matches!(d.login, Login::Connected(_)));
        d.play_pause();
        // Spotify goes away
        first.session.shutdown();
        d.poll_login(&rt, true);
        assert!(!d.online() && d.account().is_none() && matches!(d.login, Login::Failed(_)));
        assert!(!d.empty() && d.title == "Song A" && d.params.play.load(Relaxed), "the song stays, and goes on");
        assert!(d.can_load(&Wav::new("any", 0.1).track("file")) && !d.can_load(&spotify('B')));
        // another song asked for now is kept
        d.pending = Some(spotify('B'));
        std::thread::sleep(LOAD_GAP);
        assert!(!d.tick().unwrap() && d.pending.is_some() && d.title == "Song A");
        // the connection is back: the song that is playing is not cut for it
        d.attach(second, &rt);
        assert!(!d.tick().unwrap() && d.online() && d.pending.is_some() && d.title == "Song A" && d.params.play.load(Relaxed));
        // the deck stops: now
        d.params.play.store(false, Relaxed);
        assert!(d.tick().unwrap() && d.pending.is_none() && d.title == "Song B" && !d.params.play.load(Relaxed));
        // signing out takes the song along
        d.disconnect();
        assert!(d.empty() && d.title.is_empty() && !d.online() && matches!(d.login, Login::Idle));
    }

    #[test]
    fn the_way_back_to_spotify_starts_at_once_and_never_ends() {
        assert!(retry_wait(0) < Duration::from_millis(500));
        for n in 1..200 {
            let w = retry_wait(n).as_secs_f64();
            assert!((2.0..=18.75).contains(&w), "{n}: {w}");
        }
    }

    #[test]
    fn a_card_that_is_not_there_keeps_nobody_waiting_and_shows_no_sound() {
        let cfg = AudioConfig { device: "pulse:no such card".into(), ..AudioConfig::default() };
        let start = Instant::now();
        let mut e = Engine::start(None, true, &cfg).unwrap();
        e.decks[0].params.peak.set(0.7);
        assert!(start.elapsed() < Duration::from_millis(500), "the window waited {:?}", start.elapsed());
        while e.audio_error.is_none() && start.elapsed() < Duration::from_secs(8) {
            std::thread::sleep(Duration::from_millis(5));
            e.poll_outputs();
        }
        assert!(e.audio_error.is_some() && e.audio_lost.load(Relaxed) && !e.sounding());
        assert_eq!(e.decks[0].params.peak.get(), 0.0, "the meter stayed where it was");
    }

    #[test]
    fn a_card_is_gone_after_errors_in_a_row_not_after_a_hiccup() {
        let lost = Arc::new(AtomicBool::new(false));
        let v = Vitals::new("test", &lost);
        let hiccup = cpal::StreamError::BackendSpecific { err: cpal::BackendSpecificError { description: "xrun".into() } };
        for _ in 0..5 {
            (0..10).for_each(|_| v.error(&hiccup));
            v.beat();
        }
        assert!(!lost.load(Relaxed), "it went on asking for audio");
        (0..Vitals::GONE).for_each(|_| v.error(&hiccup));
        assert!(lost.load(Relaxed));
        lost.store(false, Relaxed);
        Vitals::new("test", &lost).error(&cpal::StreamError::DeviceNotAvailable);
        assert!(lost.load(Relaxed));
    }

    #[test]
    fn a_block_waits_for_the_interface_instead_of_going_silent() {
        let e = engine();
        let w = Wav::new("busy", 5.0);
        let mut e = e;
        e.decks[0].load(&w.track("w")).unwrap();
        settle();
        e.decks[0].play_pause();
        e.pump(0.2);
        let core = e.core.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        // somebody who takes the lock all the time, a third of a millisecond each
        let busy = std::thread::spawn(move || {
            while !s.load(Relaxed) {
                {
                    let _m = core.lock().unwrap();
                    std::thread::sleep(Duration::from_micros(300));
                }
                std::thread::sleep(Duration::from_micros(300));
            }
        });
        let out = e.pump(1.0);
        stop.store(true, Relaxed);
        busy.join().unwrap();
        // a sine is never silent for a whole block
        let silent = out.chunks(480).filter(|b| b.iter().all(|v| *v == 0.0)).count();
        assert_eq!(silent, 0, "{silent} silent blocks of 100");
    }
}
