use crate::{
    accounts::{AccountLib, Load},
    decks,
    engine::{Engine, Login},
    settings::Settings,
    theme::{self, Pal},
    widgets,
};
use klangfunk_library::{Library, Track};
use klangfunk_spotify::webapi::{self, PlaylistRef, WebApi};
use eframe::egui::{self, Ui, vec2};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, mpsc},
};

/// What the background tasks report back.
pub(crate) enum Msg {
    Login(usize, Result<(), String>),
    Playlists(usize, Result<Vec<PlaylistRef>, String>),
    /// More songs for the list `key` (liked songs arrive page by page).
    List { key: String, result: Result<Vec<Track>, String>, total: Option<usize> },
    Search(Result<klangfunk_spotify::webapi::Found, String>),
    Import(Result<(Option<String>, Vec<Track>), String>),
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum View {
    /// The local library: all tracks, or one local playlist.
    Library(Option<u64>),
    /// Songs read from Spotify, kept under `key` in `lists`.
    List { key: String, title: String },
    Search,
    /// What was played on one day (`YYYY-MM-DD`).
    History(String),
}

pub struct App {
    pub(crate) engine: Result<Engine, String>,
    pub(crate) library: Library,
    pub(crate) library_path: Option<PathBuf>,
    pub(crate) settings: Settings,
    settings_path: Option<PathBuf>,
    pub(crate) data_dir: Option<PathBuf>,
    pub(crate) accounts: [AccountLib; 2],
    pub(crate) lists: HashMap<String, Load<Vec<Track>>>,
    pub(crate) view: View,
    pub(crate) query: String,
    pub(crate) status: String,
    pub(crate) tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    /// Bumped whenever the library changes; keys the sorted-list cache.
    pub(crate) lib_gen: std::cell::Cell<u64>,
    pub(crate) sorted_cache: (usize, u64, Vec<String>),
    pub(crate) art: crate::art::ArtCache,
    /// A playlist being renamed: (id, text, just opened).
    pub(crate) rename: Option<(u64, String, bool)>,
    pub(crate) confirm_delete: Option<u64>,
    pub(crate) midi: Arc<crate::midi::Shared>,
    pub(crate) midi_port: Option<crate::midi::Port>,
    /// When the ports were last looked at, to notice a controller plugged or unplugged.
    pub(crate) midi_scan: std::time::Instant,
    /// Drives the controller's lights while one is connected.
    pub(crate) led_driver: Option<crate::leds::Driver>,
    pub(crate) led_panel: bool,
    /// The song selected in the list: which view it is in and its row.
    pub(crate) selected_row: (String, usize),
    /// What the controller asked of the list, done when it is next drawn: songs to
    /// move the selection by, and decks to load the selected song on.
    pub(crate) pending_browse: i32,
    pub(crate) pending_load: [bool; 2],
    /// The controller (or the button) asked to preview the selected song.
    pub(crate) pending_preview: bool,
    /// Per deck: the song being counted for the history, the seconds it has played, whether it is noted.
    pub(crate) played: [(Option<String>, f32, bool); 2],
    pub(crate) played_at: std::time::Instant,
    /// When the sound card was last tried again after its stream failed.
    pub(crate) audio_retry: Option<std::time::Instant>,
    /// There was no sound card at the last look.
    pub(crate) no_sound: bool,
    /// Keeps the computer from sleeping while a song plays (the real app only, not the tests).
    pub(crate) awake: Option<crate::awake::Awake>,
    pub(crate) cue_retry: Option<std::time::Instant>,
    /// The app's CPU use (percent of one core), measured about once a second: (when, cpu seconds then, last value).
    pub(crate) cpu: (std::time::Instant, f64, f32),
    /// The song being previewed.
    pub(crate) preview_id: Option<String>,
    /// The albums and artists the last search found.
    pub(crate) search_hits: (Vec<klangfunk_spotify::webapi::Hit>, Vec<klangfunk_spotify::webapi::Hit>),
    /// Wheel ticks of an empty deck not yet worth a whole song.
    pub(crate) browse_acc: [i32; 2],
    /// The lights last sent to the controller (the saved ones plus the load buttons').
    pub(crate) led_sent: Vec<crate::leds::Led>,
    pub(crate) midi_error: Option<String>,
    pub(crate) midi_ports: Vec<String>,
    pub(crate) project_note: Option<String>,
    pub(crate) menu: Option<crate::menus::Menu>,
    pub(crate) deck_anchor: [egui::Pos2; 2],
    pub(crate) opener_rects: Vec<egui::Rect>,
    pub(crate) outputs: Vec<crate::engine::OutputInfo>,
    pub(crate) confirm_clear: bool,
    pub(crate) reset_note: Option<String>,
    pub(crate) client_input: String,
    pub(crate) api_status: String,
    pub(crate) web_task: [Option<tokio::task::JoinHandle<()>>; 2],
    /// "Connect" was pressed with the player missing: sign in the library right after it connects.
    /// The zoom the library panel's height was chosen for.
    panel_zoom: f32,
    /// The wheel's seek per deck: (target in seconds, last tick, last seek sent, still to send).
    wheel_seek: [Option<(f64, std::time::Instant, std::time::Instant, bool)>; 2],
    pub(crate) then_library: [bool; 2],
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);
        Self::build(klangfunk_library::default_data_dir(), true)
    }

    /// An app with no sound card and made-up content, for screenshots.
    pub fn demo(ctx: &egui::Context) -> Self {
        theme::apply(ctx);
        let mut app = Self::build(None, false);
        crate::demo::fill(&mut app);
        // a made-up 64 px cover on deck A (deck B shows the disc without one)
        let img = egui::ColorImage::from_rgba_unmultiplied([64, 64], &(0..64 * 64).flat_map(|i| {
            let (x, y) = ((i % 64) as f32 - 32.0, (i / 64) as f32 - 32.0);
            let r = (x * x + y * y).sqrt();
            if (r - 18.0).abs() < 4.0 { [246, 192, 0, 255] } else { [59 + (y + 32.0) as u8, 123, 158 - (x + 32.0) as u8 / 2, 255] }
        }).collect::<Vec<u8>>());
        app.art.preload(ctx, "demo://cover-a", img);
        if let Ok(e) = &mut app.engine {
            e.decks[0].cover_url = Some("demo://cover-a".into());
        }
        app
    }

    /// Screenshots only: opens a menu ("app", "deck-a" or "deck-b") with a made-up sound card list.
    #[doc(hidden)]
    pub fn demo_menu(&mut self, which: &str) {
        use crate::{engine::OutputInfo, menus::Menu};
        self.outputs = vec![OutputInfo { name: "MacBook Pro Speakers".into(), label: "MacBook Pro Speakers".into(), max_channels: 2 }, OutputInfo { name: "Scarlett 4i4 USB".into(), label: "Scarlett 4i4 USB".into(), max_channels: 4 }];
        self.settings.output_device = "Scarlett 4i4 USB".into();
        self.settings.cue_mode = "pair".into();
        self.settings.cue_db = -9.0;
        if which == "leds" {
            self.settings.leds = crate::leds::starlight();
            self.led_panel_open();
        }
        if which == "zoom" {
            self.settings.library_zoom = 2.0;
        }
        // playlist views for the screenshots
        if let Some(id) = self.library.playlists.first().map(|p| p.id) {
            match which {
                "playlist" => self.view = View::Library(Some(id)),
                "playlist-delete" => {
                    self.view = View::Library(Some(id));
                    self.confirm_delete = Some(id);
                }
                "playlist-rename" => {
                    self.view = View::Library(Some(id));
                    self.rename = Some((id, "Sunday set".into(), true));
                }
                _ => {}
            }
        }
        self.menu = match which {
            "app" => Some(Menu::App),
            "deck-a" => Some(Menu::Deck(0)),
            "deck-b" => Some(Menu::Deck(1)),
            "learn" => {
                self.learn_toggle();
                None
            }
            _ => None,
        };
    }

    /// Benchmarks only: a library of `n` made-up songs, shown in full.
    #[doc(hidden)]
    pub fn demo_bulk(&mut self, n: usize) {
        for i in 0..n {
            self.library.add_track(Track::spotify(&format!("spotify:track:bulk{i:06}"), &format!("Song number {i}"), &["Some Artist", "Another One"], "Album", 200_000));
        }
        self.view = View::Library(None);
    }

    fn build(data: Option<PathBuf>, audio: bool) -> Self {
        let library_path = data.as_ref().map(|d| d.join("library.json"));
        let library = library_path.as_deref().map(|p| Library::load(p).unwrap_or_default()).unwrap_or_default();
        let settings_path = data.as_ref().map(|d| d.join("settings.json"));
        let settings = settings_path.as_deref().map(Settings::load).unwrap_or_default();
        let (tx, rx) = mpsc::channel();
        let mut app = Self {
            engine: Engine::start(data.clone(), audio, &settings.audio()),
            library,
            library_path,
            client_input: settings.web_client_id.clone(),
            settings,
            settings_path,
            data_dir: data.clone(),
            accounts: Default::default(),
            lists: HashMap::new(),
            view: View::Library(None),
            query: String::new(),
            status: String::new(),
            tx,
            rx,
            lib_gen: std::cell::Cell::new(0),
            sorted_cache: (usize::MAX, 0, vec![]),
            art: crate::art::ArtCache::new(data.clone()),
            rename: None,
            confirm_delete: None,
            midi: crate::midi::Shared::new([Default::default(), Default::default()], Default::default()),
            midi_port: None,
            midi_scan: std::time::Instant::now(),
            led_driver: None,
            led_panel: false,
            selected_row: Default::default(),
            pending_browse: 0,
            pending_load: [false; 2],
            pending_preview: false,
            played: Default::default(),
            played_at: std::time::Instant::now(),
            audio_retry: None,
            no_sound: false,
            awake: None,
            cue_retry: None,
            cpu: (std::time::Instant::now(), 0.0, 0.0),
            preview_id: None,
            search_hits: Default::default(),
            browse_acc: [0; 2],
            led_sent: vec![],
            midi_error: None,
            midi_ports: vec![],
            project_note: None,
            menu: None,
            deck_anchor: [egui::pos2(12.0, 90.0), egui::pos2(600.0, 90.0)],
            opener_rects: vec![],
            outputs: vec![],
            confirm_clear: false,
            reset_note: None,
            api_status: String::new(),
            web_task: [None, None],
            then_library: [false, false],
            panel_zoom: 1.0,
            wheel_seek: [None, None],
        };
        if let Ok(e) = &app.engine {
            e.mixer.cue_db.set(app.settings.cue_db);
            app.midi = crate::midi::Shared::new([e.decks[0].params.clone(), e.decks[1].params.clone()], e.mixer.clone());
            app.midi.set_bindings(app.settings.midi_map.clone());
            app.apply_curve();
        }
        if let Ok(e) = &mut app.engine {
            for d in &mut e.decks {
                d.spotify_wave = app.settings.spotify_wave;
            }
        }
        if audio {
            app.connect_midi();
            // back where one was, without a click: the saved login signs in by itself (the browser stays
            // closed), so that starting the app again in the middle of a party costs a few seconds
            let two = app.settings.two_logins;
            if let Ok(e) = &mut app.engine {
                let rt = e.rt.handle().clone();
                app.awake = Some(crate::awake::Awake::new(&rt));
                for d in e.decks.iter_mut().filter(|d| two || d.slot == 0) {
                    d.connect_quietly(&rt);
                }
            }
        }
        app.rebuild_web();
        app
    }

    // ---- persistence ------------------------------------------------------

    pub(crate) fn save_library(&self) {
        self.lib_gen.set(self.lib_gen.get() + 1);
        if let Some(p) = &self.library_path {
            if let Err(e) = self.library.save(p) {
                eprintln!("klangfunk: could not save the library: {e}");
            }
        }
    }

    pub(crate) fn save_settings(&self) {
        if let Some(p) = &self.settings_path {
            if let Err(e) = self.settings.save(p) {
                eprintln!("klangfunk: could not save settings: {e}");
            }
        }
    }

    pub(crate) fn is_open(&self, key: &str) -> bool {
        !self.settings.collapsed.iter().any(|k| k == key)
    }

    pub(crate) fn toggle(&mut self, key: &str) {
        if let Some(i) = self.settings.collapsed.iter().position(|k| k == key) {
            self.settings.collapsed.remove(i);
        } else {
            self.settings.collapsed.push(key.to_owned());
        }
        self.save_settings();
    }

    // ---- accounts ---------------------------------------------------------

    /// Whether this deck's account is fully connected: the player is up and, when
    /// the Spotify app is set up, the library is signed in. The name on the deck
    /// shows only then, so it is always clear whether the connection is there.
    pub(crate) fn connected(&self, slot: usize) -> bool {
        let player = self.engine.as_ref().is_ok_and(|e| matches!(e.decks[slot].login, Login::Connected(_)));
        let lib = self.acct(slot);
        player && (self.accounts[lib].web.is_none() || self.accounts[lib].signed_in())
    }

    /// Which account a deck uses: its own with two logins, else the first one for both.
    pub(crate) fn acct(&self, slot: usize) -> usize {
        if self.settings.two_logins { slot } else { 0 }
    }

    /// Whether deck `slot`'s connection is on its way back by itself (with one login, deck A's).
    pub(crate) fn coming_back(&self, slot: usize) -> bool {
        self.engine.as_ref().is_ok_and(|e| !e.decks[slot].online() && e.decks[self.acct(slot)].recovering())
    }

    /// The account's own name: from Spotify, else the player's, else "Account A".
    pub(crate) fn name_of(&self, slot: usize) -> String {
        if let Some(n) = self.accounts[self.acct(slot)].name() {
            return n;
        }
        if let Ok(e) = &self.engine {
            if let Login::Connected(u) = &e.decks[slot].login {
                return u.clone();
            }
        }
        format!("Account {}", if slot == 0 { "A" } else { "B" })
    }

    fn rebuild_web(&mut self) {
        let valid = webapi::valid_client_id(&self.settings.web_client_id);
        for slot in 0..2 {
            let path = self.data_dir.as_ref().map(|d| d.join(format!("webapi-{}.json", if slot == 0 { "a" } else { "b" })));
            self.accounts[slot] = AccountLib { web: path.filter(|_| valid).map(|p| Arc::new(WebApi::new(&self.settings.web_client_id, &p))), ..Default::default() };
        }
        self.lists.retain(|k, _| k == "search");
    }

    pub(crate) fn save_client_id(&mut self) {
        let id = self.client_input.trim().to_owned();
        if !id.is_empty() && !webapi::valid_client_id(&id) {
            self.api_status = "A Client ID has 32 characters (0-9, a-f). Copy it again from the dashboard.".into();
            return;
        }
        if id != self.settings.web_client_id {
            for a in &self.accounts {
                if let Some(w) = &a.web {
                    w.logout();
                }
            }
            self.settings.web_client_id = id;
            self.save_settings();
            self.rebuild_web();
        }
        self.api_status = if self.accounts[0].web.is_some() { "Saved. Now sign each account in.".into() } else { "API removed.".into() };
    }

    pub(crate) fn start_web_login(&mut self, slot: usize) {
        let (Some(web), Ok(e)) = (self.accounts[slot].web.clone(), &self.engine) else { return };
        let tx = self.tx.clone();
        self.api_status = "The browser opens: sign in with this account and allow the app.".into();
        if let Some(t) = self.web_task[slot].take() {
            t.abort();
        }
        self.web_task[slot] = Some(e.rt.spawn(async move {
            let _ = tx.send(Msg::Login(slot, web.login().await.map_err(|e| e.to_string())));
        }));
    }

    // ---- loading ----------------------------------------------------------

    fn any_web(&self) -> Option<Arc<WebApi>> {
        self.accounts.iter().find(|a| a.signed_in()).and_then(|a| a.web.clone())
    }

    /// Reads the playlists and the liked songs of an open, signed-in account (once).
    pub(crate) fn ensure(&mut self, slot: usize) {
        let (Some(web), Ok(e)) = (self.accounts[slot].web.clone(), &self.engine) else { return };
        if !web.is_logged_in() {
            return;
        }
        if matches!(self.accounts[slot].playlists, Load::Idle) {
            self.accounts[slot].playlists = Load::Loading;
            let (tx, w) = (self.tx.clone(), web.clone());
            e.rt.spawn(async move {
                let _ = tx.send(Msg::Playlists(slot, w.playlists().await.map_err(|e| e.to_string())));
            });
        }
        let key = format!("liked:{slot}");
        if !self.lists.contains_key(&key) {
            self.lists.insert(key.clone(), Load::Loading);
            let tx = self.tx.clone();
            e.rt.spawn(async move {
                let mut offset = 0;
                loop {
                    match web.liked(offset).await {
                        Ok(page) => {
                            let done = page.next.is_none() || offset + 50 >= 1000;
                            let _ = tx.send(Msg::List { key: key.clone(), result: Ok(page.tracks), total: Some(page.total) });
                            if done {
                                break;
                            }
                            offset += 50;
                        }
                        Err(e) => {
                            let _ = tx.send(Msg::List { key: key.clone(), result: Err(e.to_string()), total: None });
                            break;
                        }
                    }
                }
            });
        }
    }

    pub(crate) fn open_playlist(&mut self, slot: usize, p: &PlaylistRef) {
        let key = format!("pl:{slot}:{}", p.id);
        self.view = View::List { key: key.clone(), title: p.name.clone() };
        if self.lists.contains_key(&key) {
            return;
        }
        let (Some(web), Ok(e)) = (self.accounts[slot].web.clone(), &self.engine) else { return };
        self.lists.insert(key.clone(), Load::Loading);
        let (tx, id) = (self.tx.clone(), p.id.clone());
        // when the Web API refuses (403), the player session can still read it
        let account = e.decks[slot].account().or_else(|| e.decks[1 - slot].account());
        e.rt.spawn(async move {
            let result = match web.playlist_tracks(&id, 1000).await {
                Err(klangfunk_spotify::webapi::WebError::Forbidden) => match account {
                    Some(account) => klangfunk_spotify::source::fetch_playlist(&account, &klangfunk_spotify::link::uri(klangfunk_spotify::link::Kind::Playlist, &id)).await.map(|(_, t)| t),
                    None => Err("Spotify does not let your app read this playlist. Connect a player (click the circle or square above a deck) and open it again.".to_owned()),
                },
                r => r.map_err(|e| e.to_string()),
            };
            let _ = tx.send(Msg::List { key, result, total: None });
        });
    }

    /// The one search field: a link opens or imports it, text searches.
    pub(crate) fn submit_query(&mut self) {
        let q = self.query.trim().to_owned();
        if q.is_empty() {
            return;
        }
        if let Some((kind, id)) = klangfunk_spotify::link::parse(&q) {
            self.query.clear();
            self.open_link(kind, &id);
            return;
        }
        self.view = View::Search;
        let Some(web) = self.any_web() else {
            self.lists.insert("search".into(), Load::Idle);
            return;
        };
        let Ok(e) = &self.engine else { return };
        self.lists.insert("search".into(), Load::Loading);
        let tx = self.tx.clone();
        e.rt.spawn(async move {
            let _ = tx.send(Msg::Search(web.search_all(&q).await.map_err(|e| e.to_string())));
        });
    }

    /// Puts `t` on deck `slot`; while the connection is on its way back, the deck keeps it and loads it then.
    pub(crate) fn load_on(&mut self, slot: usize, t: &Track) {
        let wait = self.coming_back(slot);
        let Ok(e) = &mut self.engine else { return };
        let d = &mut e.decks[slot];
        if !d.can_load(t) && wait {
            d.pending = Some(t.clone());
            self.status = format!("Reconnecting to Spotify: deck {} loads it as soon as it is back.", d.name());
        } else {
            // (a word about the last press does not stay under this one)
            self.status = d.load(t).err().unwrap_or_default();
        }
    }

    /// Starts the preview of `t` in the headphones, or stops it when it is the one playing.
    pub(crate) fn toggle_preview(&mut self, t: &Track) {
        use std::sync::atomic::Ordering::Relaxed;
        let Ok(e) = &mut self.engine else { return };
        if e.preview.params.play.load(Relaxed) && self.preview_id.as_deref() == Some(t.id.as_str()) {
            self.stop_preview();
            return;
        }
        if !e.cue_ready() {
            self.status = "Set up the headphones in the KlangFunk menu to preview songs.".into();
            return;
        }
        let rt = e.rt.handle().clone();
        if matches!(t.source, klangfunk_library::Source::Spotify { .. }) {
            // the preview plays through the account of a connected deck
            if !e.preview.online() {
                match e.decks.iter().find_map(|d| d.account()) {
                    Some(acc) => e.preview.attach(acc, &rt),
                    None => {
                        self.status = "Connect a deck to Spotify to preview its songs.".into();
                        return;
                    }
                }
            }
        }
        e.preview.params.play.store(false, Relaxed);
        let _ = e.preview.unload();
        // from 10 s in, unless the song is too short for that
        let start = if t.duration_ms >= 25_000 { 10.0 } else { 0.0 };
        match e.preview.load_from(t, start) {
            Ok(()) => {
                e.preview.params.play.store(true, Relaxed);
                self.preview_id = Some(t.id.clone());
            }
            Err(m) => self.status = m,
        }
    }

    pub(crate) fn stop_preview(&mut self) {
        if let Ok(e) = &mut self.engine {
            e.preview.params.play.store(false, std::sync::atomic::Ordering::Relaxed);
            let _ = e.preview.unload();
        }
        self.preview_id = None;
    }

    /// Opens an album (`album = true`) or an artist found by the search as a list of songs.
    pub(crate) fn open_hit(&mut self, album: bool, hit: klangfunk_spotify::webapi::Hit) {
        let (Some(web), Ok(e)) = (self.any_web(), &self.engine) else { return };
        let key = format!("{}:{}", if album { "album" } else { "artist" }, hit.id);
        self.view = View::List { key: key.clone(), title: if album { format!("{} · {}", hit.name, hit.by) } else { format!("{}: top songs", hit.name) } };
        if matches!(self.lists.get(&key), Some(Load::Ready(_) | Load::Loading)) {
            return;
        }
        self.lists.insert(key.clone(), Load::Loading);
        let tx = self.tx.clone();
        e.rt.spawn(async move {
            let result = if album { web.album_tracks(&hit.id).await } else { web.artist_tracks(&hit.name).await };
            let _ = tx.send(Msg::List { key, result: result.map_err(|e| e.to_string()), total: None });
        });
    }

    fn open_link(&mut self, kind: klangfunk_spotify::link::Kind, id: &str) {
        use klangfunk_spotify::{link::Kind, source};
        let Ok(e) = &self.engine else { return };
        let uri = klangfunk_spotify::link::uri(kind, id);
        let account = e.decks.iter().find_map(|d| d.account());
        let tx = self.tx.clone();
        match (kind, account) {
            (Kind::Track, Some(account)) => {
                self.status = "Adding the song…".into();
                e.rt.spawn(async move {
                    let _ = tx.send(Msg::Import(source::fetch_track(&account, &uri).await.map(|t| (None, vec![t]))));
                });
            }
            (Kind::Playlist, account) => {
                let key = format!("link:{id}");
                self.view = View::List { key: key.clone(), title: "Playlist from link".into() };
                self.lists.insert(key.clone(), Load::Loading);
                if let Some(web) = self.any_web() {
                    let id = id.to_owned();
                    e.rt.spawn(async move {
                        let result = web.playlist_tracks(&id, 1000).await.map_err(|e| e.to_string());
                        let _ = tx.send(Msg::List { key, result, total: None });
                    });
                } else if let Some(account) = account {
                    e.rt.spawn(async move {
                        let result = source::fetch_playlist(&account, &uri).await.map(|(_, t)| t);
                        let _ = tx.send(Msg::List { key, result, total: None });
                    });
                } else {
                    self.lists.insert(key, Load::Failed("Connect a player or sign an account in to read playlists.".into()));
                }
            }
            (Kind::Track, None) => self.status = "Connect a player first to add a song from a link.".into(),
            (Kind::Album, _) => self.status = "Albums are not supported: use playlists and liked songs.".into(),
        }
    }

    pub(crate) fn add_files(&mut self) {
        let mut dialog = rfd::FileDialog::new().add_filter("Audio", &["mp3", "flac", "wav", "ogg", "m4a", "aac"]);
        if let Some(dir) = std::env::var_os("HOME").map(PathBuf::from).map(|h| h.join("Music")).filter(|d| d.is_dir()) {
            dialog = dialog.set_directory(dir);
        }
        if let Some(files) = dialog.pick_files() {
            for f in files {
                let title = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                self.library.add_track(Track::file(&f, &title, &[], 0));
            }
            self.save_library();
        }
    }

    /// Opens the controller named in the settings (silently: it may be unplugged).
    pub(crate) fn connect_midi(&mut self) {
        self.midi_port = None;
        self.midi_error = None;
        self.led_driver = None; // turns the old controller's lights off
        if self.settings.midi_input.is_empty() {
            return;
        }
        match crate::midi::connect(&self.settings.midi_input, self.midi.clone()) {
            Ok(p) => {
                self.midi_port = Some(p);
                if let Ok(e) = &self.engine {
                    let decks = [e.decks[0].params.clone(), e.decks[1].params.clone()];
                    self.led_driver = Some(crate::leds::Driver::start(&self.settings.midi_input, decks, e.mixer.clone(), crate::leds::with_load_lights(&self.settings.leds, &self.midi.bindings())));
                    self.led_sent = crate::leds::with_load_lights(&self.settings.leds, &self.midi.bindings());
                }
            }
            Err(e) => self.midi_error = Some(e),
        }
    }

    /// Connect, in one go: the player first, then (when it is up) the library.
    pub(crate) fn connect_all(&mut self, slot: usize) {
        let slot = self.acct(slot);
        let player_up = self.engine.as_ref().is_ok_and(|e| e.decks[slot].online());
        if player_up {
            if self.accounts[slot].web.is_some() && !self.accounts[slot].signed_in() && self.web_task[slot].is_none() {
                self.start_web_login(slot);
            }
        } else if let Ok(e) = &mut self.engine {
            let rt = e.rt.handle().clone();
            e.decks[slot].connect(&rt);
            self.then_library[slot] = true;
        }
    }

    /// The window covers the whole screen, dock and panels included (the system's own
    /// full screen: a Space on the Mac, an exclusive surface on Wayland and X11).
    pub(crate) fn toggle_fullscreen(ctx: &egui::Context) {
        let on = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!on));
    }

    /// Every two seconds: connects to the saved controller when it shows up
    /// (plugged in later, or its ALSA number changed) and lets go when it leaves.
    fn watch_midi(&mut self) {
        if self.midi_scan.elapsed() < std::time::Duration::from_secs(2) || self.settings.midi_input.is_empty() {
            return;
        }
        self.midi_scan = std::time::Instant::now();
        let ports = crate::midi::list_ports();
        let present = crate::midi::match_name(&self.settings.midi_input, ports.iter().map(String::as_str)).is_some();
        match (&self.midi_port, present) {
            (None, true) => self.connect_midi(),
            (Some(_), false) => {
                self.connect_midi();
                self.midi_error = Some(format!("{} was unplugged", self.settings.midi_input));
            }
            _ => {}
        }
    }

    fn poll(&mut self) {
        self.watch_midi();
        for slot in 0..2 {
            if !self.then_library[slot] {
                continue;
            }
            match self.engine.as_ref().map(|e| &e.decks[slot].login) {
                Ok(Login::Connected(_)) => {
                    self.then_library[slot] = false;
                    self.connect_all(slot);
                }
                Ok(Login::Connecting) => {}
                _ => self.then_library[slot] = false,
            }
        }
        // (over, or it did not open)
        let preview_over = self.preview_id.is_some() && self.engine.as_ref().is_ok_and(|e| e.preview.params.over.load(std::sync::atomic::Ordering::Relaxed) || e.preview.empty());
        if preview_over {
            self.stop_preview();
        }
        // the sound card's stream failed or did not open (unplugged, changed rate, a server that restarts): it is
        // looked for again by itself, two seconds after the last try. The headphone card alone, without touching the main mix
        let cfg = self.settings.audio();
        if let Ok(e) = &mut self.engine {
            let due = |last: Option<std::time::Instant>| last.is_none_or(|t| t.elapsed().as_secs() >= 2);
            e.poll_outputs();
            if e.audio_lost.load(std::sync::atomic::Ordering::Relaxed) && due(self.audio_retry) {
                e.open_audio(&cfg);
                self.audio_retry = Some(std::time::Instant::now());
            } else if e.cue_wanted_but_down(&cfg) && due(self.cue_retry) {
                e.retry_cue(&cfg);
                self.cue_retry = Some(std::time::Instant::now());
            }
            if let Some(m) = &e.audio_error {
                self.no_sound = true;
                self.status = format!("Sound card: {m}. Trying again…");
            } else if self.no_sound && e.sounding() {
                self.no_sound = false;
                self.status = "The sound card is back.".into();
            }
        }
        if let (Ok(e), Some(a)) = (&self.engine, &mut self.awake) {
            a.tick(e.decks.iter().any(|d| d.params.play.load(std::sync::atomic::Ordering::Relaxed)), std::time::Instant::now());
        }
        self.poll_history();
        self.poll_wheel();
        for e in self.midi.take_events() {
            match e {
                crate::midi::Event::Start(slot) => {
                    if let Ok(en) = &self.engine {
                        en.decks[slot].seek(0.0);
                    }
                }
                crate::midi::Event::Replay(slot) => {
                    if let Ok(en) = &self.engine {
                        en.decks[slot].play_pause();
                    }
                }
                crate::midi::Event::Preview => self.pending_preview = true,
                crate::midi::Event::Unload(slot) => {
                    if let Ok(en) = &mut self.engine {
                        if let Err(m) = en.decks[slot].unload() {
                            self.status = m;
                        }
                    }
                }
                crate::midi::Event::LedPicked(light, key) => {
                    crate::leds::assign(&mut self.settings.leds, &light, key);
                    self.leds_changed();
                    if let Some(d) = &self.led_driver {
                        d.flash(&light);
                    }
                }
                crate::midi::Event::Load(slot) => self.pending_load[slot] = true,
                crate::midi::Event::Browse(n) => self.pending_browse += n,
                crate::midi::Event::Learned => {
                    crate::learn::learned();
                    self.settings.midi_map = self.midi.bindings();
                    self.save_settings();
                }
            }
        }
        if let Ok(e) = &mut self.engine {
            let rt = e.rt.handle().clone();
            let two = self.settings.two_logins;
            for (slot, d) in e.decks.iter_mut().enumerate() {
                // with one login, only deck A reconnects by itself; B gets A's account below
                d.poll_login(&rt, two || slot == 0);
            }
            if !two {
                // one login feeds both decks: B plays through A's account
                let [a, b] = &mut e.decks;
                if !b.online() && !matches!(b.login, Login::Connecting) && let Some(acc) = a.account() {
                    b.attach(acc, &rt);
                }
            }
            for d in &mut e.decks {
                match d.tick() {
                    Ok(true) => self.status = format!("Spotify is back: deck {} has its song.", d.name()),
                    Ok(false) => {}
                    Err(m) => self.status = m,
                }
            }
        }
        self.refresh_leds();
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Login(slot, r) => {
                    self.web_task[slot] = None;
                    self.api_status = match r {
                        Ok(()) => {
                            self.accounts[slot].playlists = Load::Idle;
                            self.lists.remove(&format!("liked:{slot}"));
                            format!("{} is signed in.", self.name_of(slot))
                        }
                        Err(e) => format!("Could not sign in: {e}"),
                    };
                }
                Msg::Playlists(slot, r) => {
                    self.accounts[slot].playlists = match r {
                        Ok(p) => Load::Ready(p),
                        Err(e) => Load::Failed(e),
                    }
                }
                Msg::List { key, result, total } => {
                    if let (Some(t), Some(slot)) = (total, key.strip_prefix("liked:").and_then(|s| s.parse::<usize>().ok())) {
                        self.accounts[slot].liked_total = t;
                    }
                    let entry = self.lists.entry(key).or_insert(Load::Loading);
                    match (result, entry) {
                        (Ok(mut more), Load::Ready(have)) => have.append(&mut more),
                        (Ok(more), e) => *e = Load::Ready(more),
                        (Err(err), e) => *e = Load::Failed(err),
                    }
                }
                Msg::Search(r) => {
                    self.lists.insert("search".into(), match r {
                        Ok(f) => {
                            self.search_hits = (f.albums, f.artists);
                            Load::Ready(f.tracks)
                        }
                        Err(e) => Load::Failed(e),
                    });
                }
                Msg::Import(Ok((_, tracks))) => {
                    self.status = format!("Added {} song(s) to the library.", tracks.len());
                    for t in tracks {
                        self.library.add_track(t);
                    }
                    self.save_library();
                }
                Msg::Import(Err(e)) => self.status = format!("Could not add: {e}"),
            }
        }
    }

    // ---- the accounts window ---------------------------------------------

    fn top_bar(&mut self, ui: &mut Ui, pal: &Pal) {
        // the logo, in the middle, is the app menu: sound card, Spotify app, reset
        const MARK: f32 = 18.0;
        let word_w = crate::logo::wordmark().1 * MARK / crate::logo::CAP;
        let bar = ui.max_rect();
        // equal room on both sides of the word, so the word (not the whole button) is the one centred
        let rect = egui::Rect::from_center_size(bar.center(), vec2(word_w + 2.0 * 34.0, 40.0));
        let resp = ui.interact(rect, ui.scope_id().with("app-menu"), egui::Sense::click());
        let open = self.menu == Some(crate::menus::Menu::App);
        let p = ui.painter();
        if resp.hovered() || open {
            p.rect_filled(rect, 0.0, pal.paper2);
        }
        crate::logo::paint(p, pal, egui::pos2(rect.left() + 34.0, rect.center().y), MARK);
        if resp.has_focus() {
            p.rect_stroke(rect, 0.0, egui::Stroke::new(2.0, pal.ink), egui::StrokeKind::Outside);
        }
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "KlangFunk menu: sound card, Spotify app, reset"));
        self.opener_rects.push(rect);
        if resp.clicked() {
            self.open_menu(crate::menus::Menu::App);
        }
    }

    /// The MIDI wheel moves the song, far more gently than the record on screen:
    /// at normal speed four turns of the wheel are 1/16 of the song. Seeks are sent
    /// at most ten times a second (Spotify takes a moment for each).
    fn poll_wheel(&mut self) {
        use std::{sync::atomic::Ordering::Relaxed, time::Instant};
        let Ok(e) = &self.engine else { return };
        for (slot, d) in e.decks.iter().enumerate() {
            let ticks = self.midi.take_wheel(slot);
            let dur = d.info().duration_secs.get() as f64;
            let now = Instant::now();
            if !d.params.loaded.load(Relaxed) {
                // an empty deck: its wheel scrolls the list instead, to find what to load
                self.browse_acc[slot] += ticks;
                let songs = self.browse_acc[slot] / crate::midi::TICKS_PER_SONG;
                self.browse_acc[slot] -= songs * crate::midi::TICKS_PER_SONG;
                self.pending_browse += songs;
                continue;
            }
            self.browse_acc[slot] = 0;
            if ticks != 0 && dur > 0.0 && d.params.loaded.load(Relaxed) {
                let delta = wheel_fraction(ticks, self.settings.wheel_speed) * dur;
                if d.params.loop_on.load(Relaxed) {
                    // inside a loop the wheel moves within it (a seek would end the loop)
                    d.params.nudge.fetch_add((delta * klangfunk_core::SOURCE_RATE as f64) as i64, Relaxed);
                } else {
                    // while the wheel turns, add to where it is going, not to where the player still is
                    let (base, sent) = match self.wheel_seek[slot] {
                        Some((target, last, sent, _)) if last.elapsed().as_millis() < 700 => (target, sent),
                        _ => (d.position.frames() as f64 / klangfunk_core::SOURCE_RATE as f64, now - std::time::Duration::from_secs(1)),
                    };
                    self.wheel_seek[slot] = Some(((base + delta).clamp(0.0, (dur - 0.2).max(0.0)), now, sent, true));
                }
            }
            if let Some((target, last, sent, true)) = self.wheel_seek[slot] {
                if sent.elapsed().as_millis() >= 100 {
                    d.seek(target);
                    self.wheel_seek[slot] = Some((target, last, now, false));
                }
            }
        }
    }

    /// Counts what each deck plays; a song that has played for more than 30 seconds goes into today's history.
    fn poll_history(&mut self) {
        let dt = self.played_at.elapsed().as_secs_f32().min(1.0);
        self.played_at = std::time::Instant::now();
        let Ok(e) = &self.engine else { return };
        let mut noted: Vec<klangfunk_library::Track> = Vec::new();
        for (slot, d) in e.decks.iter().enumerate() {
            let id = d.track.as_ref().map(|t| t.id.clone());
            let entry = &mut self.played[slot];
            // a song loaded afresh starts the count again
            if entry.0 != id || (id.is_some() && d.last_load_at().is_some_and(|t| t.elapsed().as_secs_f32() < dt + 0.05)) {
                *entry = (id.clone(), 0.0, false);
            }
            if id.is_some() && d.params.play.load(std::sync::atomic::Ordering::Relaxed) && d.info().loaded.load(std::sync::atomic::Ordering::Relaxed) {
                entry.1 += dt;
                if entry.1 > 30.0 && !entry.2 {
                    entry.2 = true;
                    if let Some(t) = &d.track {
                        noted.push(t.clone());
                    }
                }
            }
        }
        if self.settings.history && !noted.is_empty() {
            let day = today();
            for t in noted {
                self.library.record_played(&day, t);
            }
            self.save_library();
        }
    }

    /// The app's CPU use in percent of one core, measured about once a second.
    pub(crate) fn cpu_percent(&mut self) -> f32 {
        let (at, was, _) = self.cpu;
        let dt = at.elapsed().as_secs_f64();
        if dt >= 1.0 {
            let now = process_cpu_seconds();
            self.cpu = (std::time::Instant::now(), now, (((now - was) / dt) * 100.0).max(0.0) as f32);
        }
        self.cpu.2
    }

    /// The library's zoom (for the interface tests).
    pub fn library_zoom(&self) -> f32 {
        self.settings.library_zoom
    }

    /// Zoom of the library's text, 50% to 300%.
    pub(crate) fn set_library_zoom(&mut self, z: f32) {
        let z = z.clamp(0.5, 3.0);
        if (z - self.settings.library_zoom).abs() > 1e-4 {
            self.settings.library_zoom = z;
            self.save_settings();
        }
    }
}

impl eframe::App for App {
    /// Runs before each frame, and also while the window is hidden (minimized, on another
    /// workspace, the screen locked), when nothing is drawn.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !survives(|| self.tick(ctx)) {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        if !survives(|| self.draw(ui)) {
            self.status = "Something went wrong drawing the window. The music is not affected.".into();
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
        }
    }
}

/// Runs a piece of the interface so that a bug in it costs a frame, not the music: the sound has
/// threads of its own, and only the end of the whole program would stop them.
fn survives(f: impl FnOnce()) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_ok()
}

impl App {
    /// The whole window; also called by the interface tests.
    pub fn show(&mut self, ui: &mut Ui) {
        self.tick(ui.ctx());
        self.draw(ui);
    }

    /// Everything that has to go on whether or not there is a window to be seen: the controller,
    /// the connection to Spotify, the sound card, what the decks are waiting for.
    fn tick(&mut self, ctx: &egui::Context) {
        // 30 fps while something moves (a deck plays); otherwise a slow tick that only polls background work
        let moving = self.engine.as_ref().is_ok_and(|e| e.decks.iter().any(|d| d.params.play.load(std::sync::atomic::Ordering::Relaxed)));
        ctx.request_repaint_after(std::time::Duration::from_millis(if moving { 33 } else { 200 }));
        self.midi.set_ctx(ctx);
        self.poll();
    }

    fn draw(&mut self, ui: &mut Ui) {
        self.opener_rects.clear();
        // Cmd + / Cmd - / Cmd 0: the library's text size, in steps of 10%
        let (zin, zout, zreset) = ui.input(|i| {
            let c = i.modifiers.command;
            (c && (i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals)), c && i.key_pressed(egui::Key::Minus), c && i.key_pressed(egui::Key::Num0))
        });
        let z = self.settings.library_zoom;
        if zin {
            self.set_library_zoom(z * 1.1);
        }
        if zout {
            self.set_library_zoom(z / 1.1);
        }
        if zreset {
            self.set_library_zoom(1.0);
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::L)) {
            self.learn_toggle();
        }
        // F11, Alt+Enter, Ctrl+Cmd+F (the Mac's own): real full screen, on and off
        let key = ui.input_mut(|i| {
            i.consume_key(egui::Modifiers::NONE, egui::Key::F11)
                || i.consume_key(egui::Modifiers::ALT, egui::Key::Enter)
                || i.consume_key(egui::Modifiers { ctrl: true, mac_cmd: true, ..Default::default() }, egui::Key::F)
        });
        if key {
            Self::toggle_fullscreen(ui.ctx());
        }
        // Cmd+, (Ctrl+, elsewhere) opens the app menu, like Settings on the Mac
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Comma)) {
            self.open_menu(crate::menus::Menu::App);
        }
        // the room takes the colour of whichever deck is sounding, as far as the crossfader lets it
        {
            use std::sync::atomic::Ordering::Relaxed;
            let (la, lb) = match &self.engine {
                Ok(e) => {
                    let (ga, gb) = e.mixer.curve().gains(e.mixer.crossfader.get());
                    let on = |i: usize| e.decks[i].params.play.load(Relaxed);
                    (if on(0) { ga } else { 0.0 }, if on(1) { gb } else { 0.0 })
                }
                Err(_) => (0.0, 0.0),
            };
            theme::set_stage(ui.ctx(), la, lb);
        }
        let pal = theme::pal(ui.ctx());
        for slot in 0..2 {
            if self.is_open(&format!("acct{slot}")) {
                self.ensure(slot);
            }
        }

        egui::Panel::top("top").exact_size(48.0).show_separator_line(false).show(ui, |ui| self.top_bar(ui, &pal));
        // the library grows with its zoom: each zoom step (25%) has its own remembered height,
        // starting taller than the one before, so large text has room for more than a row
        // While the ruler is open the panel holds still, or the ruler's button would move under the pointer
        if !widgets::ruler_open(ui.ctx()) {
            self.panel_zoom = self.settings.library_zoom;
        }
        let z = self.panel_zoom;
        let avail = ui.available_height();
        let base = (avail * 0.36).clamp(200.0, 320.0);
        // never so tall that the decks lose their last row (they need ~430 px)
        let h = (base * z.clamp(1.0, 1.9)).min(avail - 430.0).max(base);
        egui::Panel::bottom(format!("browser-{}", (z * 4.0).round() as i32)).resizable(true).default_size(h).min_size(180.0).show(ui, |ui| self.browser_ui(ui, &pal));
        egui::CentralPanel::default().show(ui, |ui| {
            let names: [Option<String>; 2] = std::array::from_fn(|s| self.connected(s).then(|| self.name_of(s)));
            let back: [bool; 2] = std::array::from_fn(|s| self.coming_back(s));
            let cpu = self.cpu_percent();
            let lib_state: [Option<bool>; 2] = std::array::from_fn(|s| { let a = self.acct(s); self.accounts[a].web.is_some().then(|| self.accounts[a].signed_in()) });
            let device = self.engine.as_ref().ok().filter(|e| e.audio_error.is_none()).map(|e| e.device_name.clone());
            let Ok(e) = &mut self.engine else {
                if let Err(err) = &self.engine {
                    ui.colored_label(pal.signal_text, format!("No audio: {err}"));
                }
                return;
            };
            let full = ui.available_rect_before_wrap();
            let mid = (full.width() * 0.23).min(full.width() - 940.0).clamp(220.0, 340.0);
            let side = (full.width() - mid) * 0.5;
            let rects = [
                egui::Rect::from_min_size(full.min, vec2(side, full.height())),
                egui::Rect::from_min_size(full.min + vec2(side, 0.0), vec2(mid, full.height())),
                egui::Rect::from_min_size(full.min + vec2(side + mid, 0.0), vec2(side, full.height())),
            ];
            let mut done: [Option<decks::DeckOut>; 2] = [None, None];
            let open_slot = match self.menu { Some(crate::menus::Menu::Deck(s)) => Some(s), _ => None };
            let audio_load = e.audio_load.get();
            let under = e.output_gaps() + e.decks.iter().map(|d| d.params.underruns.load(std::sync::atomic::Ordering::Relaxed)).sum::<u32>();
            let m = e.mixer.clone();
            let (pa, pb) = (e.decks[0].params.clone(), e.decks[1].params.clone());
            let cue_ready = e.cue_ready();
            let ctx = ui.ctx().clone();
            let covers: [Option<egui::TextureHandle>; 2] = std::array::from_fn(|s| e.decks[s].cover_url.clone().and_then(|u| self.art.get(&ctx, &u).cloned()));
            ui.scope_builder(egui::UiBuilder::new().max_rect(rects[0].shrink2(vec2(10.0, 6.0))), |ui| done[0] = Some(decks::deck(ui, &pal, &mut e.decks[0], names[0].as_deref(), back[0], open_slot == Some(0), covers[0].as_ref(), lib_state[0])));
            ui.scope_builder(egui::UiBuilder::new().max_rect(rects[1].shrink2(vec2(4.0, 6.0))), |ui| decks::center(ui, &pal, &m, [&pa, &pb], under, device.as_deref(), cue_ready, cpu, audio_load));
            ui.scope_builder(egui::UiBuilder::new().max_rect(rects[2].shrink2(vec2(10.0, 6.0))), |ui| done[1] = Some(decks::deck(ui, &pal, &mut e.decks[1], names[1].as_deref(), back[1], open_slot == Some(1), covers[1].as_ref(), lib_state[1])));
            for (s, out) in done.into_iter().enumerate() {
                let Some(out) = out else { continue };
                self.deck_anchor[s] = out.mark.left_bottom() + vec2(0.0, 4.0);
                self.opener_rects.push(out.mark);
                if out.menu {
                    self.open_menu(crate::menus::Menu::Deck(s));
                }
                if out.load {
                    // the list knows which song is selected; it is drawn first thing in the next frame
                    self.pending_load[s] = true;
                    ctx.request_repaint();
                }
            }
        });
        let ctx = ui.ctx().clone();
        self.menus(&ctx, &pal);
        self.learn_frame(&ctx, &pal);
        self.led_panel_frame(&ctx, &pal);
    }
}

/// Ticks of one turn of a typical jog wheel.
const WHEEL_TICKS_PER_TURN: f64 = 128.0;

/// The part of the song that `ticks` of the wheel move: four turns = 1/16 at speed 1.
fn wheel_fraction(ticks: i32, speed: f32) -> f64 {
    ticks as f64 / (4.0 * WHEEL_TICKS_PER_TURN) / 16.0 * speed as f64
}

#[cfg(test)]
mod wheel_tests {
    #[test]
    fn four_turns_move_a_sixteenth_of_the_song() {
        assert!((super::wheel_fraction(512, 1.0) - 1.0 / 16.0).abs() < 1e-12);
        assert!((super::wheel_fraction(-512, 2.0) + 1.0 / 8.0).abs() < 1e-12);
    }
}

/// CPU seconds the app has used so far (user + system); 0 where the system does not say.
fn process_cpu_seconds() -> f64 {
    #[cfg(unix)]
    {
        // SAFETY: getrusage only writes into the struct it is given.
        let mut u: libc::rusage = unsafe { std::mem::zeroed() };
        if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) } == 0 {
            let t = |v: libc::timeval| v.tv_sec as f64 + v.tv_usec as f64 * 1e-6;
            return t(u.ru_utime) + t(u.ru_stime);
        }
    }
    0.0
}

/// Today's date in the computer's own time zone, `YYYY-MM-DD`.
fn today() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    #[cfg(unix)]
    {
        // SAFETY: localtime_r writes only into the struct it is given.
        let t: libc::time_t = now as libc::time_t;
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if !unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
            return format!("{:04}-{:02}-{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday);
        }
    }
    // days since 1970 to a civil date (UTC)
    let z = now.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    format!("{:04}-{:02}-{:02}", yoe + era * 400 + i64::from(m <= 2), m, d)
}

#[cfg(test)]
mod date_tests {
    #[test]
    fn today_is_a_plain_iso_date() {
        let d = super::today();
        let p: Vec<&str> = d.split('-').collect();
        assert_eq!((d.len(), p.len()), (10, 3), "{d}");
        assert!(p[0].parse::<u32>().unwrap() >= 2026);
    }
}

#[cfg(test)]
mod play_tests {
    use super::*;
    use crate::{
        engine::tests::Wav,
        midi::{Binding, Kind},
    };
    use egui_kittest::{Harness, kittest::Queryable};
    use std::sync::atomic::Ordering::Relaxed;

    /// An app with three short files in the library and no sound card.
    fn app(ctx: &egui::Context, files: &[Wav]) -> App {
        theme::apply(ctx);
        let mut app = App::build(None, false);
        for (w, title) in files.iter().zip(["Alpha", "Beta", "Gamma"]) {
            app.library.add_track(w.track(title));
        }
        app.midi.set_bindings(
            [("d0.play", 1), ("d1.play", 2), ("library.down", 3), ("d0.load", 4)]
                .map(|(control, num)| Binding { control: control.into(), kind: Kind::Note, ch: 0, num, modifier: None })
                .to_vec(),
        );
        app
    }

    type H<'a> = Harness<'a, Option<App>>;

    fn harness(files: &[Wav]) -> H<'_> {
        Harness::builder().with_size(egui::Vec2::new(1240.0, 800.0)).build_ui_state(
            |ui, a: &mut Option<App>| {
                a.get_or_insert_with(|| app(ui.ctx(), files)).show(ui);
            },
            None,
        )
    }

    fn a<'h>(h: &'h H<'_>) -> &'h App {
        h.state().as_ref().unwrap()
    }

    fn engine<'h>(h: &'h H<'_>) -> &'h Engine {
        a(h).engine.as_ref().ok().unwrap()
    }

    fn titles(h: &H<'_>) -> [String; 2] {
        engine(h).decks.each_ref().map(|d| d.title.clone())
    }

    fn playing(h: &H<'_>) -> [bool; 2] {
        engine(h).decks.each_ref().map(|d| d.params.play.load(Relaxed))
    }

    fn steps(h: &mut H<'_>) {
        for _ in 0..4 {
            h.step();
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    }

    /// Clicks the transport button called `label` on deck `slot` (A is on the left).
    fn click(h: &mut H<'_>, label: &str, slot: usize) {
        let mid = 620.0;
        let at = h.query_all_by_label(label).map(|n| n.rect().center()).find(|c| (c.x > mid) == (slot == 1)).unwrap_or_else(|| panic!("no {label:?} on deck {slot}"));
        for pressed in [true, false] {
            h.event(egui::Event::PointerMoved(at));
            h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
            h.step();
        }
        steps(h);
    }

    fn press(h: &mut H<'_>, note: u8) {
        a(h).midi.handle(&[0x90, note, 100]);
        a(h).midi.handle(&[0x80, note, 0]);
        steps(h);
    }

    #[test]
    fn play_on_an_empty_deck_loads_the_selected_song_and_only_then_plays() {
        let files = [Wav::new("alpha", 1.0), Wav::new("beta", 1.0), Wav::new("gamma", 1.0)];
        let mut h = harness(&files);
        steps(&mut h);
        assert_eq!((titles(&h), playing(&h)), (["".into(), "".into()], [false; 2]));
        // on the screen: the first song of the list is the selected one
        click(&mut h, "Load the selected song", 0);
        assert_eq!((titles(&h), playing(&h)), (["Alpha".into(), "".into()], [false; 2]), "it loads, and does not start by itself");
        click(&mut h, "Play", 0);
        assert_eq!(playing(&h), [true, false]);
        // on the controller: the next song, on deck B
        press(&mut h, 3);
        press(&mut h, 2);
        assert_eq!((titles(&h), playing(&h)), (["Alpha".into(), "Beta".into()], [true, false]));
        press(&mut h, 2);
        assert_eq!(playing(&h), [true, true]);
        // the songs end: both decks stop, on the screen as well, and keep their songs
        engine(&h).pump(1.5);
        steps(&mut h);
        assert_eq!((titles(&h), playing(&h)), (["Alpha".into(), "Beta".into()], [false; 2]));
        assert!(h.query_by_label("Pause").is_none(), "no button says that something plays");
        // PLAY again: from the top, from either place
        click(&mut h, "Play", 0);
        press(&mut h, 2);
        assert_eq!(playing(&h), [true, true]);
        engine(&h).pump(0.3);
        assert!(engine(&h).decks.iter().all(|d| (5_000..20_000).contains(&d.position.frames())));
    }

    #[test]
    fn play_and_load_do_the_same_on_an_empty_deck_also_when_there_is_nothing_to_load() {
        let mut h = harness(&[]);
        steps(&mut h);
        click(&mut h, "Load the selected song", 1);
        assert_eq!(a(&h).status, "No song is selected in the list.");
        h.state_mut().as_mut().unwrap().status.clear();
        press(&mut h, 4);
        assert_eq!(a(&h).status, "No song is selected in the list.");
        h.state_mut().as_mut().unwrap().status.clear();
        press(&mut h, 1);
        assert_eq!((a(&h).status.as_str(), playing(&h)), ("No song is selected in the list.", [false; 2]));
        // a Spotify song with no connection says why, instead of doing nothing
        let t = Track::spotify("spotify:track:4uLU6hMCjMI75M1A2tKUQC", "Far", &["Away"], "", 1000);
        h.state_mut().as_mut().unwrap().library.add_track(t);
        h.state_mut().as_mut().unwrap().save_library();
        press(&mut h, 1);
        assert!(a(&h).status.contains("Deck A is not connected"), "{}", a(&h).status);
        // and while the connection is on its way back, the deck keeps it
        if let Ok(e) = &mut h.state_mut().as_mut().unwrap().engine {
            e.decks[0].login = Login::Connecting;
        }
        press(&mut h, 1);
        assert_eq!(engine(&h).decks[0].pending.as_ref().map(|t| t.title.as_str()), Some("Far"));
        press(&mut h, 2);
        assert!(engine(&h).decks[1].pending.is_some(), "deck B waits for deck A's login");
    }

    #[test]
    fn a_bug_in_the_interface_costs_a_frame_and_not_the_music() {
        assert!(survives(|| {}));
        assert!(!survives(|| panic!("(this panic is part of the test)")));
    }
}
