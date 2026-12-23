//! The two menus: the deck's (click the shape above its disc: who plays and
//! whose library) and the app's (click "KlangFunk": sound card, Spotify app,
//! reset).

use klangfunk_core::mixer::Curve;
use crate::{
    accounts::Load,
    app::App,
    engine::{self, Login},
    theme::{self, Pal},
    widgets::{self, Mark},
};
use klangfunk_core::mixer::{CueRoute, Route};
use klangfunk_spotify::webapi;
use eframe::egui::{self, Id, Order, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    App,
    Deck(usize),
}

const SPOTIFY_LOGOUT: &str = "https://www.spotify.com/logout/";

fn section(ui: &mut Ui, pal: &Pal, title: &str) {
    ui.add_space(10.0);
    ui.label(RichText::new(title).font(theme::title_font(15.0)).color(pal.ink));
    ui.add_space(2.0);
}

fn note(ui: &mut Ui, pal: &Pal, text: &str) {
    ui.label(RichText::new(text).size(12.0).color(pal.ink_soft));
}

fn pair_label(pair: usize) -> String {
    format!("Outputs {}+{}", 2 * pair + 1, 2 * pair + 2)
}

/// The name of a saved output as the menu shows it (a card that is not plugged in keeps its saved name).
fn output_label(outputs: &[engine::OutputInfo], name: &str) -> String {
    outputs.iter().find(|o| o.name == name).map(|o| o.label.clone()).unwrap_or_else(|| format!("{} (not found)", name.strip_prefix(crate::pulse::PREFIX).unwrap_or(name)))
}

impl App {
    pub(crate) fn open_menu(&mut self, m: Menu) {
        if m == Menu::App {
            self.outputs = engine::list_outputs();
            self.midi_ports = crate::midi::list_ports();
        }
        self.confirm_clear = false;
        self.menu = if self.menu == Some(m) { None } else { Some(m) };
    }

    pub(crate) fn menus(&mut self, ctx: &egui::Context, pal: &Pal) {
        let Some(menu) = self.menu else { return };
        let (pos, width) = match menu {
            Menu::App => (pos2(12.0, 52.0), 460.0),
            Menu::Deck(s) => (self.deck_anchor[s], 380.0),
        };
        let max_h = (ctx.content_rect().height() - pos.y - 12.0).max(200.0);
        let area = egui::Area::new(Id::unique(("menu", matches!(menu, Menu::App) as u8))).order(Order::Foreground).fixed_pos(pos).default_size(vec2(width + 40.0, max_h)).constrain_to(ctx.content_rect()).show(ctx, |ui| {
            egui::Frame::new().fill(pal.paper).stroke(Stroke::new(1.5, pal.ink)).inner_margin(16.0).show(ui, |ui| {
                ui.set_width(width);
                egui::ScrollArea::vertical().max_height(max_h - 32.0).auto_shrink([true, true]).show(ui, |ui| match menu {
                    Menu::App => self.app_menu(ui, pal),
                    Menu::Deck(s) => self.deck_menu(ui, pal, s),
                });
            });
        });
        // a click outside, or Escape, closes it
        let rect = area.response.rect;
        let clicked_out = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !rect.contains(p)));
        let on_opener = ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| self.opener_rects.iter().any(|r| r.contains(p)));
        if (clicked_out && !on_opener) || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.menu = None;
        }
    }

    // ---- the deck's menu ----------------------------------------------------

    fn deck_menu(&mut self, ui: &mut Ui, pal: &Pal, slot: usize) {
        let color = theme::account_color(pal, slot);
        let letter = if slot == 0 { "A" } else { "B" };
        let other = 1 - slot;
        let other_letter = if other == 0 { "A" } else { "B" };
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
            widgets::mark(ui.painter(), Mark::of(slot), r.center(), 12.0, color);
            ui.label(RichText::new(format!("Deck {letter}")).font(theme::title_font(20.0)));
        });

        if slot == 1 && !self.settings.two_logins {
            let up = matches!(self.engine.as_ref().map(|e| &e.decks[1].login), Ok(Login::Connected(_)));
            ui.label(RichText::new(if up { format!("Playing through {}", self.name_of(1)) } else { "Waiting for deck A's login".to_owned() }).color(if up { pal.ink } else { pal.ink_soft }));
            note(ui, pal, "One login feeds both decks. Connect it from deck A. To use a different account here, turn on two logins in the KlangFunk menu.");
            return;
        }

        // ---- both at once
        {
            let player = self.engine.as_ref().ok().map(|e| match &e.decks[slot].login {
                Login::Connected(u) => (true, format!("Player: {u}")),
                Login::Connecting => (false, format!("Player: {}", if e.decks[slot].browser { "waiting for the browser…" } else { "connecting…" })),
                Login::Failed(_) => (false, "Player: could not connect".to_owned()),
                Login::Idle => (false, "Player: not connected".to_owned()),
            });
            let has_api = self.accounts[slot].web.is_some();
            let signed = self.accounts[slot].signed_in();
            let waiting = self.web_task[slot].is_some() || self.then_library[slot];
            let (player_ok, player_text) = player.unwrap_or((false, "Player: no sound card".to_owned()));
            let library_text = if !has_api { "Library: needs your Spotify app".to_owned() } else if signed { format!("Library: {}", self.name_of(slot)) } else { "Library: not signed in".to_owned() };
            ui.label(RichText::new(player_text).color(if player_ok { pal.ink } else { pal.ink_soft }));
            ui.label(RichText::new(library_text).color(if signed { pal.ink } else { pal.ink_soft }));
            let missing = !player_ok || (has_api && !signed);
            let failed = matches!(self.engine.as_ref().map(|e| &e.decks[slot].login), Ok(Login::Failed(_))) || self.api_status.starts_with("Could not");
            // with the Spotify app set up, this one button does both; without it, only the player exists
            let one_button = has_api;
            if one_button && missing && !waiting && self.engine.is_ok() && widgets::caps_button(ui, pal, if failed { "Try again" } else { "Connect" }, true, color, true).clicked() {
                self.connect_all(slot);
            }
            if one_button && !player_ok && !waiting {
                let saved = self.engine.as_ref().is_ok_and(|e| e.decks[slot].has_saved_login());
                note(ui, pal, browser_note(saved, Some(signed)));
            }
        }

        // ---- player (librespot)
        section(ui, pal, "Player");
        let Ok(e) = &mut self.engine else {
            note(ui, pal, "No sound card is open, so the player is off.");
            return;
        };
        let one_button = self.accounts[slot].web.is_some();
        let rt = e.rt.handle().clone();
        let other_has_login = e.decks[other].has_saved_login();
        let (state, text) = match &e.decks[slot].login {
            Login::Connected(u) => (1, format!("Connected as {u}")),
            Login::Connecting => (2, if e.decks[slot].browser { "Waiting for the browser…" } else { "Connecting with the saved login…" }.to_owned()),
            Login::Failed(m) => (3, format!("Could not connect: {m}{}", if e.decks[slot].recovering() { ". It keeps trying by itself." } else { "" })),
            Login::Idle => (0, "Not connected".to_owned()),
        };
        ui.label(RichText::new(text).color(if state == 3 { pal.signal_text } else { pal.ink }));
        let mut copy = false;
        ui.horizontal_wrapped(|ui| {
            match state {
                0 | 3 => {
                    if !one_button && widgets::caps_button(ui, pal, if state == 3 { "Try again" } else { "Connect" }, true, color, true).clicked() {
                        e.decks[slot].connect(&rt);
                    }
                    if self.settings.two_logins && widgets::caps_button(ui, pal, &format!("Copy login from deck {other_letter}"), false, color, other_has_login).clicked() {
                        copy = true;
                    }
                }
                2 => {
                    if widgets::caps_button(ui, pal, "Cancel", false, pal.ink, true).clicked() {
                        e.decks[slot].cancel_connect();
                    }
                }
                _ => {
                    if widgets::caps_button(ui, pal, "Disconnect", false, color, true).clicked() {
                        e.decks[slot].disconnect();
                    }
                    if self.settings.two_logins && widgets::caps_button(ui, pal, &format!("Copy login from deck {other_letter}"), false, color, other_has_login).clicked() {
                        copy = true;
                    }
                }
            }
        });
        if copy {
            let (a, b) = e.decks.split_at_mut(1);
            let (me, from) = if slot == 0 { (&mut a[0], &b[0]) } else { (&mut b[0], &a[0]) };
            me.disconnect();
            match me.copy_login_from(from) {
                Ok(()) => me.connect(&rt),
                Err(m) => me.login = Login::Failed(m),
            }
        }
        if (state == 0 || state == 3) && !one_button {
            note(ui, pal, browser_note(e.decks[slot].has_saved_login(), None));
        }

        // ---- library (Web API)
        section(ui, pal, "Library");
        let has_api = self.accounts[slot].web.is_some();
        let signed = self.accounts[slot].signed_in();
        let waiting = self.web_task[slot].is_some();
        if !has_api {
            ui.label("Needs your Spotify app.");
            if widgets::caps_button(ui, pal, "Set up in the KlangFunk menu", false, pal.ink, true).clicked() {
                self.menu = Some(Menu::App);
                self.outputs = engine::list_outputs();
            }
        } else {
            ui.label(if signed { format!("Signed in as {}", self.name_of(slot)) } else if waiting { "Waiting for the browser…".to_owned() } else { "Not signed in".to_owned() });
            ui.horizontal_wrapped(|ui| {
                if waiting && widgets::caps_button(ui, pal, "Cancel", false, pal.ink, true).clicked() {
                    if let Some(t) = self.web_task[slot].take() {
                        t.abort();
                    }
                    self.api_status = "Sign-in cancelled.".into();
                }
                if signed && widgets::caps_button(ui, pal, "Sign out", false, color, true).clicked() {
                    self.sign_out_library(slot);
                }
            });
            if !self.api_status.is_empty() && (waiting || self.api_status.starts_with("Could not") || self.api_status.contains("signed in") || self.api_status.contains("cancelled")) {
                ui.label(RichText::new(&self.api_status).size(12.0).color(if self.api_status.starts_with("Could not") { pal.signal_text } else { pal.ink_soft }));
            }
            if let Load::Failed(m) = &self.accounts[slot].playlists {
                ui.label(RichText::new(m).size(12.0).color(pal.signal_text));
            }
        }

        section(ui, pal, "Reset this deck");
        if widgets::caps_button(ui, pal, "Sign out of everything", false, pal.signal, true).clicked() {
            self.clear_slot(slot);
        }
    }

    // ---- the app's menu -------------------------------------------------------

    fn app_menu(&mut self, ui: &mut Ui, pal: &Pal) {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(40.0, 30.0), Sense::hover());
            widgets::mark(ui.painter(), Mark::Square, r.center() + vec2(8.0, 4.0), 8.0, pal.b);
            widgets::mark(ui.painter(), Mark::Circle, r.center() + vec2(-6.0, -2.0), 10.0, pal.a);
            ui.label(RichText::new("KlangFunk").font(theme::title_font(20.0)));
        });

        // ---- window
        let full = ui.ctx().input(|i| i.viewport().fullscreen.unwrap_or(false));
        if widgets::caps_button(ui, pal, if full { "Leave full screen (F11)" } else { "Full screen (F11)" }, full, pal.ink, true).clicked() {
            App::toggle_fullscreen(ui.ctx());
        }

        // ---- sound card
        section(ui, pal, "Sound card");
        let mut cfg = self.settings.audio();
        let before = cfg.clone();
        let max_ch = {
            let name = if cfg.device.is_empty() { self.engine.as_ref().map(|e| e.device_name.clone()).unwrap_or_default() } else { cfg.device.clone() };
            self.outputs.iter().find(|o| o.name == name).map(|o| o.max_channels).unwrap_or(2)
        };
        let pairs = (max_ch / 2).max(1);
        egui::Grid::new("audio-grid").num_columns(2).spacing(vec2(12.0, 8.0)).show(ui, |ui| {
            ui.label("Output");
            egui::ComboBox::from_id_salt("out-device").width(280.0).selected_text(if cfg.device.is_empty() { "System default".to_owned() } else { output_label(&self.outputs, &cfg.device) }).show_ui(ui, |ui| {
                ui.selectable_value(&mut cfg.device, String::new(), "System default");
                for o in &self.outputs {
                    ui.selectable_value(&mut cfg.device, o.name.clone(), format!("{} ({} ch)", o.label, o.max_channels));
                }
            });
            ui.end_row();

            ui.label("Main mix");
            egui::ComboBox::from_id_salt("out-master").width(280.0).selected_text(pair_label(cfg.route.master_pair)).show_ui(ui, |ui| {
                for p in 0..pairs {
                    ui.selectable_value(&mut cfg.route.master_pair, p, pair_label(p));
                }
            });
            ui.end_row();

            ui.label("Headphones");
            let cue_text = match cfg.route.cue {
                CueRoute::Off => "Off".to_owned(),
                CueRoute::Pair(p) => pair_label(p),
                CueRoute::SplitMono => "Split mono: left ear = headphones, right = house".to_owned(),
                CueRoute::Device => "Another sound card".to_owned(),
            };
            egui::ComboBox::from_id_salt("out-cue").width(280.0).selected_text(cue_text).show_ui(ui, |ui| {
                ui.selectable_value(&mut cfg.route.cue, CueRoute::Off, "Off");
                for p in 0..pairs {
                    if p != cfg.route.master_pair {
                        ui.selectable_value(&mut cfg.route.cue, CueRoute::Pair(p), pair_label(p));
                    }
                }
                ui.selectable_value(&mut cfg.route.cue, CueRoute::SplitMono, "Split mono: left = headphones, right = house");
                ui.selectable_value(&mut cfg.route.cue, CueRoute::Device, "Another sound card");
            });
            ui.end_row();

            if cfg.route.cue == CueRoute::Device {
                ui.label("Headphone card");
                egui::ComboBox::from_id_salt("out-cue-device").width(280.0).selected_text(if cfg.cue_device.is_empty() { "Choose…".to_owned() } else { output_label(&self.outputs, &cfg.cue_device) }).show_ui(ui, |ui| {
                    for o in &self.outputs {
                        ui.selectable_value(&mut cfg.cue_device, o.name.clone(), o.label.clone());
                    }
                });
                ui.end_row();
                ui.label("Delay");
                egui::ComboBox::from_id_salt("out-cue-delay").width(280.0).selected_text(match cfg.cue_delay_ms { 0..=29 => "Short", 30..=59 => "Normal", _ => "Safe" }).show_ui(ui, |ui| {
                    ui.selectable_value(&mut cfg.cue_delay_ms, 20, "Short (20 ms)");
                    ui.selectable_value(&mut cfg.cue_delay_ms, 40, "Normal (40 ms)");
                    ui.selectable_value(&mut cfg.cue_delay_ms, 80, "Safe (80 ms)");
                });
                ui.end_row();
            }

            ui.label("Headphone volume");
            let mut v = (self.settings.cue_db + 40.0) / 46.0;
            if widgets::hslider(ui, pal, "Headphone volume", &mut v, 280.0, pal.ink, 34.0 / 46.0) {
                self.settings.cue_db = if (v - 34.0 / 46.0).abs() < 0.02 { -6.0 } else { v * 46.0 - 40.0 };
                if let Ok(e) = &self.engine {
                    e.mixer.cue_db.set(self.settings.cue_db);
                }
                self.save_settings();
            }
            ui.end_row();
        });
        if let Some(Route { cue: CueRoute::Pair(p), .. }) = Some(cfg.route) {
            if p >= pairs {
                cfg.route.cue = CueRoute::Off;
            }
        }
        if cfg != before {
            self.settings.output_device = cfg.device.clone();
            self.settings.cue_device = cfg.cue_device.clone();
            self.settings.cue_delay_ms = cfg.cue_delay_ms;
            self.settings.master_pair = cfg.route.master_pair;
            (self.settings.cue_mode, self.settings.cue_pair) = match cfg.route.cue {
                CueRoute::Off => ("off".into(), self.settings.cue_pair),
                CueRoute::Pair(p) => ("pair".into(), p),
                CueRoute::SplitMono => ("split".into(), self.settings.cue_pair),
                CueRoute::Device => ("device".into(), self.settings.cue_pair),
            };
            self.save_settings();
            if let Ok(e) = &mut self.engine {
                e.open_audio(&cfg);
            }
        }
        if let Ok(e) = &self.engine {
            if let Some(m) = &e.cue_error {
                ui.label(RichText::new(format!("Headphones: {m}")).size(12.0).color(pal.signal_text));
            }
        }
        match &self.engine {
            Ok(engine::Engine { audio_error: Some(m), .. }) => {
                ui.label(RichText::new(format!("Could not open it: {m}. It is looked for again every two seconds.")).size(12.0).color(pal.signal_text));
            }
            Ok(e) if e.channels > 0 => note(ui, pal, &format!("{}, {} channels", e.device_name, e.channels)),
            _ => {}
        }

        // ---- spotify app
        section(ui, pal, "Your Spotify app (playlists, likes and search)");
        note(ui, pal, "1. Create an app at developer.spotify.com/dashboard");
        ui.horizontal(|ui| {
            note(ui, pal, "2. Redirect URI:");
            ui.monospace(webapi::REDIRECT_URI);
            if widgets::caps_button(ui, pal, "Copy", false, pal.ink, true).clicked() {
                ui.ctx().copy_text(webapi::REDIRECT_URI.to_owned());
            }
        });
        note(ui, pal, "3. Tick Web API; add each account's e-mail under Users");
        note(ui, pal, "4. Paste the Client ID:");
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.client_input).hint_text("Client ID, 32 characters").desired_width(300.0));
            if widgets::caps_button(ui, pal, "Save", false, pal.ink, true).clicked() {
                self.save_client_id();
            }
        });
        if !self.api_status.is_empty() && self.api_status.starts_with("A Client") || self.api_status.starts_with("Saved") || self.api_status.starts_with("API") {
            note(ui, pal, &self.api_status);
        }

        // ---- accounts
        section(ui, pal, "Accounts");
        let mut two = self.settings.two_logins;
        if ui.checkbox(&mut two, "Two logins (one account per deck)").changed() {
            self.settings.two_logins = two;
            self.save_settings();
        }
        note(ui, pal, if two { "Each deck signs in on its own." } else { "One login feeds both decks. Turn this on to use a different account on each deck." });

        let mut hist = self.settings.history;
        if ui.checkbox(&mut hist, "Keep a history of the songs played").changed() {
            self.settings.history = hist;
            self.save_settings();
        }
        note(ui, pal, "A list per day, in the sidebar: every song that played for more than 30 seconds on a deck.");

        // ---- display
        section(ui, pal, "Display");
        let mut wave = self.settings.spotify_wave;
        if ui.checkbox(&mut wave, "Waveform for Spotify songs").changed() {
            self.settings.spotify_wave = wave;
            if let Ok(e) = &mut self.engine {
                for d in &mut e.decks {
                    d.spotify_wave = wave;
                }
            }
            self.save_settings();
        }

        // ---- project
        section(ui, pal, "Project");
        ui.horizontal_wrapped(|ui| {
            if widgets::caps_button(ui, pal, "Open project…", false, pal.ink, true).clicked() {
                self.open_project_dialog();
            }
            if widgets::caps_button(ui, pal, "Save project…", false, pal.ink, true).clicked() {
                self.save_project_dialog();
            }
        });
        if let Some(n) = &self.project_note {
            note(ui, pal, n);
        }

        // ---- crossfader
        section(ui, pal, "Crossfader curve");
        ui.horizontal_wrapped(|ui| {
            for (curve, id, label) in Curve::ALL {
                if widgets::caps_button(ui, pal, label, Curve::from_id(&self.settings.crossfader_curve) == curve, pal.ink, true).clicked() {
                    self.settings.crossfader_curve = id.to_owned();
                    self.apply_curve();
                    self.save_settings();
                }
            }
        });
        curve_plot(ui, pal, Curve::from_id(&self.settings.crossfader_curve));

        // ---- midi
        section(ui, pal, "MIDI controller");
        let mut input = self.settings.midi_input.clone();
        egui::ComboBox::from_id_salt("midi-in").width(300.0).selected_text(if input.is_empty() { "None".to_owned() } else { input.clone() }).show_ui(ui, |ui| {
            ui.selectable_value(&mut input, String::new(), "None");
            for p in &self.midi_ports {
                ui.selectable_value(&mut input, p.clone(), p.clone());
            }
        });
        if input != self.settings.midi_input {
            self.settings.midi_input = input;
            self.save_settings();
            self.connect_midi();
        }
        match (&self.midi_port, &self.midi_error) {
            (Some(p), _) => note(ui, pal, &format!("Listening to {}.", p.name)),
            (None, Some(e)) => {
                ui.label(RichText::new(e).size(12.0).color(pal.signal_text));
            }
            _ => note(ui, pal, "Pick your controller."),
        }
        ui.horizontal_wrapped(|ui| {
            if widgets::caps_button(ui, pal, "Learn (Cmd+L)", false, pal.ink, true).clicked() {
                self.learn_toggle();
            }
            if widgets::caps_button(ui, pal, "LED learn", false, pal.ink, true).clicked() {
                self.led_panel_open();
            }
            if widgets::caps_button(ui, pal, "Unassign all", false, pal.ink, !self.settings.midi_map.is_empty()).clicked() {
                self.midi.set_bindings(vec![]);
                self.settings.midi_map.clear();
                self.save_settings();
            }
        });
        note(ui, pal, &format!("{} controls assigned", self.settings.midi_map.len()));
        // the wheel: 1/4x to 4x, normal in the middle
        let mut v = (self.settings.wheel_speed.clamp(0.25, 4.0) / 0.25).ln() / 16f32.ln();
        note(ui, pal, &format!("Wheel speed {:.2}x", self.settings.wheel_speed));
        if widgets::hslider(ui, pal, "Wheel speed", &mut v, 280.0, pal.ink, 0.5) {
            let s = 0.25 * 16f32.powf(v);
            self.settings.wheel_speed = if (s - 1.0).abs() < 0.08 { 1.0 } else { s };
            self.save_settings();
        }

        // ---- reset
        section(ui, pal, "Reset");
        ui.horizontal_wrapped(|ui| {
            if self.confirm_clear {
                if widgets::caps_button(ui, pal, "Yes, clear everything", true, pal.signal, true).clicked() {
                    self.clear_all();
                }
                if widgets::caps_button(ui, pal, "Keep", false, pal.ink, true).clicked() {
                    self.confirm_clear = false;
                }
            } else if widgets::caps_button(ui, pal, "Clear all logins and cache", false, pal.signal, true).clicked() {
                self.confirm_clear = true;
            }
            if widgets::caps_button(ui, pal, "Sign out of Spotify in the browser", false, pal.ink, true).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(SPOTIFY_LOGOUT));
            }
        });
        note(ui, pal, "Signs out both decks. Your songs, playlists and Client ID stay.");
        if let Some(m) = &self.reset_note {
            ui.label(RichText::new(m).size(12.0).color(pal.ink));
        }
    }

    /// Hands the chosen crossfader curve to the mixer.
    pub(crate) fn apply_curve(&self) {
        if let Ok(e) = &self.engine {
            e.mixer.set_curve(Curve::from_id(&self.settings.crossfader_curve));
        }
    }

    // ---- project files -------------------------------------------------------

    fn save_project_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new().add_filter("KlangFunk project", &[crate::project::EXTENSION]).set_file_name(format!("My set.{}", crate::project::EXTENSION));
        if let Some(dir) = self.data_dir.as_ref().filter(|d| d.is_dir()) {
            dialog = dialog.set_directory(dir);
        }
        let Some(path) = dialog.save_file() else { return };
        let path = if path.extension().is_some() { path } else { path.with_extension(crate::project::EXTENSION) };
        let proj = crate::project::Project::capture(&self.library, &self.settings);
        self.project_note = Some(match proj.save(&path) {
            Ok(()) => format!("Saved {}.", path.display()),
            Err(e) => format!("Could not save: {e}"),
        });
    }

    fn open_project_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new().add_filter("KlangFunk project", &[crate::project::EXTENSION, crate::project::OLD_EXTENSION]);
        if let Some(dir) = self.data_dir.as_ref().filter(|d| d.is_dir()) {
            dialog = dialog.set_directory(dir);
        }
        let Some(path) = dialog.pick_file() else { return };
        match crate::project::Project::load(&path) {
            Ok(p) => {
                self.library = p.library.clone();
                p.apply_to(&mut self.settings);
                self.save_library();
                self.save_settings();
                self.midi.set_bindings(self.settings.midi_map.clone());
                self.apply_curve();
                self.connect_midi();
                let cfg = self.settings.audio();
                if let Ok(e) = &mut self.engine {
                    e.mixer.cue_db.set(self.settings.cue_db);
                    e.open_audio(&cfg);
                }
                self.project_note = Some(format!("Opened {}.", path.display()));
            }
            Err(e) => self.project_note = Some(format!("Could not open it: {e}")),
        }
    }

    // ---- resets ---------------------------------------------------------------

    pub(crate) fn sign_out_library(&mut self, slot: usize) {
        if let Some(w) = &self.accounts[slot].web {
            w.logout();
        }
        if let Some(t) = self.web_task[slot].take() {
            t.abort();
        }
        self.accounts[slot].playlists = Load::Idle;
        self.accounts[slot].liked_total = 0;
        let (liked, pl) = (format!("liked:{slot}"), format!("pl:{slot}:"));
        self.lists.retain(|k, _| *k != liked && !k.starts_with(&pl));
        if let crate::app::View::List { key, .. } = &self.view {
            if *key == liked || key.starts_with(&pl) {
                self.view = crate::app::View::Library(None);
            }
        }
    }

    pub(crate) fn clear_slot(&mut self, slot: usize) {
        if let Ok(e) = &mut self.engine {
            e.decks[slot].disconnect();
        }
        self.sign_out_library(slot);
        self.api_status.clear();
        self.reset_note = Some(format!("Deck {} is signed out.", if slot == 0 { "A" } else { "B" }));
    }

    pub(crate) fn clear_all(&mut self) {
        for s in 0..2 {
            self.clear_slot(s);
        }
        if let Some(d) = &self.data_dir {
            let _ = std::fs::remove_dir_all(d.join("accounts"));
        }
        self.art.clear();
        self.lists.clear();
        self.confirm_clear = false;
        self.reset_note = Some("Cleared. Sign in again from the decks. To change account, also sign out in the browser.".into());
    }
}

/// What Connect does about the browser: `saved`, the player's login is on disk; `library`, whether the
/// library (when there is one) is signed in.
fn browser_note(saved: bool, library: Option<bool>) -> &'static str {
    match (saved, library) {
        (true, Some(false)) => "Opens the browser for the library.",
        (true, _) => "Uses the saved login: the browser opens only if Spotify refuses it.",
        (false, Some(false)) => "Opens the browser twice: player, then library.",
        (false, _) => "Opens your browser.",
    }
}

/// Draws the small clickable mark of a deck and reports clicks. Returns its rect.
pub fn mark_button(ui: &mut Ui, pal: &Pal, slot: usize, open: bool) -> (Rect, bool) {
    let (rect, resp) = ui.allocate_exact_size(vec2(44.0, 30.0), Sense::click());
    let c = pos2(rect.left() + 15.0, rect.center().y);
    let p = ui.painter();
    if resp.hovered() || open {
        p.rect_filled(rect, 0.0, pal.paper2);
    }
    widgets::mark(p, Mark::of(slot), c, 11.0, theme::account_color(pal, slot));
    widgets::triangle(p, pos2(rect.right() - 11.0, rect.center().y), open, pal.ink_soft);
    if resp.has_focus() {
        p.rect_stroke(rect, 0.0, Stroke::new(2.0, pal.ink), egui::StrokeKind::Outside);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Deck {}: accounts", if slot == 0 { "A" } else { "B" })));
    (rect, resp.clicked())
}

/// A small picture of the curve: the level of A and of B along the crossfader's travel.
fn curve_plot(ui: &mut egui::Ui, pal: &Pal, curve: Curve) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(280.0, 54.0), egui::Sense::hover());
    let p = ui.painter();
    p.rect_stroke(rect, 0.0, egui::Stroke::new(1.0, pal.soft_line), egui::StrokeKind::Inside);
    let inner = rect.shrink(5.0);
    for (side, color) in [(0, pal.a), (1, pal.b)] {
        let points: Vec<egui::Pos2> = (0..=80)
            .map(|i| {
                let f = i as f32 / 80.0;
                let g = curve.gains(f * 2.0 - 1.0);
                egui::pos2(inner.left() + f * inner.width(), inner.bottom() - if side == 0 { g.0 } else { g.1 } * inner.height())
            })
            .collect();
        p.add(egui::Shape::line(points, egui::Stroke::new(2.0, color)));
    }
}
