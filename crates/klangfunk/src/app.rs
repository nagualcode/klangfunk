use crate::{
    accounts::{AccountLib, Load},
    decks,
    engine::{Engine, Login},
    settings::Settings,
    theme::{self, Pal},
    widgets::{self, Mark},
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
    Search(Result<Vec<Track>, String>),
    Import(Result<(Option<String>, Vec<Track>), String>),
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum View {
    /// The local library: all tracks, or one local playlist.
    Library(Option<u64>),
    /// Songs read from Spotify, kept under `key` in `lists`.
    List { key: String, title: String },
    Search,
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
    pub(crate) midi_error: Option<String>,
    pub(crate) midi_ports: Vec<String>,
    pub(crate) project_note: Option<String>,
    pub(crate) menu: Option<crate::menus::Menu>,
    pub(crate) deck_anchor: [egui::Pos2; 2],
    pub(crate) opener_rects: Vec<egui::Rect>,
    pub(crate) outputs: Vec<crate::engine::OutputInfo>,
    pub(crate) confirm_clear: bool,
    pub(crate) audio_status: Option<String>,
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
        self.outputs = vec![OutputInfo { name: "MacBook Pro Speakers".into(), max_channels: 2 }, OutputInfo { name: "Scarlett 4i4 USB".into(), max_channels: 4 }];
        self.settings.output_device = "Scarlett 4i4 USB".into();
        self.settings.cue_mode = "pair".into();
        self.settings.cue_db = -9.0;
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
            midi_error: None,
            midi_ports: vec![],
            project_note: None,
            menu: None,
            deck_anchor: [egui::pos2(12.0, 90.0), egui::pos2(600.0, 90.0)],
            opener_rects: vec![],
            outputs: vec![],
            confirm_clear: false,
            audio_status: None,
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
        }
        if let Ok(e) = &mut app.engine {
            for d in &mut e.decks {
                d.spotify_wave = app.settings.spotify_wave;
            }
        }
        if audio {
            app.connect_midi();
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
        player && (self.accounts[slot].web.is_none() || self.accounts[slot].signed_in())
    }

    /// The account's own name: from Spotify, else the player's, else "Account A".
    pub(crate) fn name_of(&self, slot: usize) -> String {
        if let Some(n) = self.accounts[slot].name() {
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
        let account = e.decks[slot].spotify.as_ref().or(e.decks[1 - slot].spotify.as_ref()).map(|s| s.account.clone());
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
            let _ = tx.send(Msg::Search(web.search(&q).await.map_err(|e| e.to_string())));
        });
    }

    fn open_link(&mut self, kind: klangfunk_spotify::link::Kind, id: &str) {
        use klangfunk_spotify::{link::Kind, source};
        let Ok(e) = &self.engine else { return };
        let uri = klangfunk_spotify::link::uri(kind, id);
        let account = e.decks.iter().find_map(|d| d.spotify.as_ref().map(|s| s.account.clone()));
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
        if self.settings.midi_input.is_empty() {
            return;
        }
        match crate::midi::connect(&self.settings.midi_input, self.midi.clone()) {
            Ok(p) => self.midi_port = Some(p),
            Err(e) => self.midi_error = Some(e),
        }
    }

    /// Connect, in one go: the player first, then (when it is up) the library.
    pub(crate) fn connect_all(&mut self, slot: usize) {
        let player_up = self.engine.as_ref().is_ok_and(|e| e.decks[slot].spotify.is_some());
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

    fn poll(&mut self) {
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
        self.poll_wheel();
        for e in self.midi.take_events() {
            match e {
                crate::midi::Event::Start(slot) => {
                    if let Ok(en) = &self.engine {
                        en.decks[slot].seek(0.0);
                    }
                }
                crate::midi::Event::Learned => {
                    crate::learn::learned();
                    self.settings.midi_map = self.midi.bindings();
                    self.save_settings();
                }
            }
        }
        if let Ok(e) = &mut self.engine {
            for d in &mut e.decks {
                d.poll_login();
            }
        }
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
                    self.lists.insert("search".into(), match r { Ok(t) => Load::Ready(t), Err(e) => Load::Failed(e) });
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
        ui.horizontal_centered(|ui| {
            ui.add_space(8.0);
            // the logo is the app menu: sound card, Spotify app, reset
            let galley = ui.painter().layout_no_wrap("KlangFunk".into(), theme::title_font(26.0), pal.ink);
            let (rect, resp) = ui.allocate_exact_size(vec2(48.0 + galley.size().x + 22.0, 40.0), egui::Sense::click());
            let open = self.menu == Some(crate::menus::Menu::App);
            let p = ui.painter();
            if resp.hovered() || open {
                p.rect_filled(rect, 0.0, pal.paper2);
            }
            let c = rect.left_center() + vec2(24.0, 0.0);
            widgets::mark(p, Mark::Square, c + vec2(8.0, 4.0), 9.0, pal.b);
            widgets::mark(p, Mark::Circle, c + vec2(-6.0, -2.0), 11.0, pal.a);
            p.galley(rect.left_center() + vec2(48.0, -galley.size().y * 0.5), galley.clone(), pal.ink);
            widgets::triangle(p, egui::pos2(rect.right() - 12.0, rect.center().y), open, pal.ink_soft);
            if resp.has_focus() {
                p.rect_stroke(rect, 0.0, egui::Stroke::new(2.0, pal.ink), egui::StrokeKind::Outside);
            }
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "KlangFunk menu: sound card, Spotify app, reset"));
            self.opener_rects.push(rect);
            if resp.clicked() {
                self.open_menu(crate::menus::Menu::App);
            }
        });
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
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

impl App {
    /// The whole window; also called by the screenshot tests.
    pub fn show(&mut self, ui: &mut Ui) {
        // 30 fps while something moves (a deck plays); otherwise a slow tick that only polls background work
        let moving = self.engine.as_ref().is_ok_and(|e| e.decks.iter().any(|d| d.params.play.load(std::sync::atomic::Ordering::Relaxed)));
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(if moving { 33 } else { 200 }));
        self.poll();
        self.opener_rects.clear();
        self.midi.set_ctx(ui.ctx());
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
        // Cmd+, (Ctrl+, elsewhere) opens the app menu, like Settings on the Mac
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Comma)) {
            self.open_menu(crate::menus::Menu::App);
        }
        let pal = theme::pal(ui.ctx());
        for slot in 0..2 {
            if self.is_open(&format!("acct{slot}")) {
                self.ensure(slot);
            }
        }

        egui::Panel::top("top").exact_size(48.0).show(ui, |ui| self.top_bar(ui, &pal));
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
            let device = self.engine.as_ref().map(|e| e.device_name.clone()).unwrap_or_default();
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
            let mut clicked: [Option<(egui::Rect, bool)>; 2] = [None, None];
            let open_slot = match self.menu { Some(crate::menus::Menu::Deck(s)) => Some(s), _ => None };
            let under = e.decks.iter().map(|d| d.params.underruns.load(std::sync::atomic::Ordering::Relaxed)).sum();
            let m = e.mixer.clone();
            let (pa, pb) = (e.decks[0].params.clone(), e.decks[1].params.clone());
            let cue_ready = e.cue_ready();
            let lib_state: [Option<bool>; 2] = std::array::from_fn(|s| self.accounts[s].web.is_some().then(|| self.accounts[s].signed_in()));
            let ctx = ui.ctx().clone();
            let covers: [Option<egui::TextureHandle>; 2] = std::array::from_fn(|s| e.decks[s].cover_url.clone().and_then(|u| self.art.get(&ctx, &u).cloned()));
            ui.scope_builder(egui::UiBuilder::new().max_rect(rects[0].shrink2(vec2(10.0, 6.0))), |ui| clicked[0] = Some(decks::deck(ui, &pal, &mut e.decks[0], names[0].as_deref(), open_slot == Some(0), covers[0].as_ref(), lib_state[0])));
            ui.scope_builder(egui::UiBuilder::new().max_rect(rects[1].shrink2(vec2(4.0, 6.0))), |ui| decks::center(ui, &pal, &m, [&pa, &pb], under, &device, cue_ready));
            ui.scope_builder(egui::UiBuilder::new().max_rect(rects[2].shrink2(vec2(10.0, 6.0))), |ui| clicked[1] = Some(decks::deck(ui, &pal, &mut e.decks[1], names[1].as_deref(), open_slot == Some(1), covers[1].as_ref(), lib_state[1])));
            for (s, c) in clicked.into_iter().enumerate() {
                if let Some((rect, hit)) = c {
                    self.deck_anchor[s] = rect.left_bottom() + vec2(0.0, 4.0);
                    self.opener_rects.push(rect);
                    if hit {
                        self.open_menu(crate::menus::Menu::Deck(s));
                    }
                }
            }
        });
        let ctx = ui.ctx().clone();
        self.menus(&ctx, &pal);
        self.learn_frame(&ctx, &pal);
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
