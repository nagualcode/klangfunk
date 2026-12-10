//! The browser: one search field, an outline of the library and of each
//! account, and the list of songs. See `docs/DESIGN.md`.

use crate::{
    accounts::Load,
    app::{App, View},
    theme::{self, Pal},
    widgets::{self, Mark},
};
use klangfunk_library::Track;
use klangfunk_spotify::webapi::PlaylistRef;
use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use std::sync::Arc;

const ROW: f32 = 38.0;

/// The library's zoom for this frame (set once in `browser_ui`).
fn zoom(ui: &Ui) -> f32 {
    ui.data(|d| d.get_temp::<f32>(egui::Id::NULL.with("library-zoom"))).unwrap_or(1.0)
}

enum Act {
    Load(usize, Track),
    Add(Track),
    AddAll,
    AddTo(u64, Track),
    Remove(String),
    NewPlaylist,
    StartRename(u64),
    Rename(u64, String),
    CancelRename,
    AskDelete(u64),
    CancelDelete,
    DeletePlaylist(u64),
    MovePlaylist(usize, usize),
    Select(View),
    OpenPlaylist(usize, PlaylistRef),
    Toggle(String),
    Accounts(usize),
    ClearSearch,
    Submit,
    OpenHit(bool, klangfunk_spotify::webapi::Hit),
    Preview(Track),
}

enum Item<'a> {
    Head(String),
    Note(String),
    Track(&'a Track),
    /// An album (true) or an artist found by the search: click to open its songs.
    Hit(bool, klangfunk_spotify::webapi::Hit),
}

fn fit(p: &egui::Painter, text: &str, font: FontId, color: Color32, max_w: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping { max_width: max_w.max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    p.layout_job(job)
}

fn fmt_dur(ms: u32) -> String {
    if ms == 0 {
        return String::new();
    }
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

struct TreeRow<'a> {
    level: f32,
    label: &'a str,
    count: Option<String>,
    mark: Option<(Mark, Color32)>,
    open: Option<bool>,
    selected: bool,
    soft: bool,
    drag: bool,
}

fn tree_row(ui: &mut Ui, pal: &Pal, r: TreeRow) -> egui::Response {
    let z = zoom(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0 * z), if r.drag { Sense::click_and_drag() } else { Sense::click() });
    let p = ui.painter();
    if r.selected {
        p.rect_filled(rect, 0.0, pal.paper2);
        let bar = r.mark.map(|m| m.1).unwrap_or(pal.ink);
        p.rect_filled(Rect::from_min_size(rect.min, vec2(4.0, rect.height())), 0.0, bar);
    } else if resp.hovered() {
        p.rect_filled(rect, 0.0, pal.paper2.gamma_multiply(0.6));
    }
    let mut x = rect.left() + (12.0 + r.level * 16.0) * z;
    if let Some(open) = r.open {
        widgets::triangle(p, pos2(x + 5.0 * z, rect.center().y), open, pal.ink);
    }
    x += 16.0 * z;
    if let Some((m, c)) = r.mark {
        widgets::mark(p, m, pos2(x + 7.0 * z, rect.center().y), 7.0 * z, c);
        x += 22.0 * z;
    }
    let weight_big = r.open.is_some();
    let color = if r.soft { pal.ink_soft } else { pal.ink };
    let count_w = r.count.as_ref().map(|_| 48.0 * z).unwrap_or(0.0);
    let font = if weight_big { theme::title_font(14.0 * z) } else { FontId::proportional(13.0 * z) };
    let g = fit(p, r.label, font, color, rect.right() - x - count_w - 8.0);
    p.galley(pos2(x, rect.center().y - g.size().y * 0.5), g, color);
    if let Some(c) = r.count {
        p.text(pos2(rect.right() - 10.0, rect.center().y), Align2::RIGHT_CENTER, c, FontId::proportional(11.0 * z), pal.ink_soft);
    }
    if resp.has_focus() {
        p.rect_stroke(rect, 0.0, Stroke::new(2.0, pal.ink), StrokeKind::Inside);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, r.label));
    resp
}

/// One song. `can` says which decks can take it; `selected` is the row the
/// controller's load buttons take; `teach` puts the MIDI learn boxes on this row.
/// Returns whether the row was clicked.
#[allow(clippy::too_many_arguments)]
fn track_row(ui: &mut Ui, pal: &Pal, t: &Track, can: [bool; 2], in_library: bool, in_library_view: bool, playlists: &[(u64, String)], selected: bool, teach: bool, acts: &mut Vec<Act>) -> bool {
    let z = zoom(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW * z), Sense::click());
    let mut picked = resp.clicked();
    if selected {
        ui.painter().rect_filled(rect, 0.0, pal.paper2);
        ui.painter().rect_filled(Rect::from_min_size(rect.min, vec2(4.0, rect.height())), 0.0, pal.ink);
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 0.0, pal.paper2.gamma_multiply(0.7));
    }
    let id = resp.id;
    // deck buttons: the account's own shape, so the button says which deck it feeds
    for slot in 0..2 {
        let c = pos2(rect.left() + (22.0 + slot as f32 * 38.0) * z, rect.center().y);
        let hit = Rect::from_center_size(c, vec2(34.0, 34.0) * z);
        let r = ui.interact(hit, id.with(("deck", slot)), if can[slot] { Sense::click() } else { Sense::hover() });
        let color = theme::account_color(pal, slot);
        let fill = if can[slot] { color } else { pal.paper2 };
        let p = ui.painter();
        // the shape alone says which deck it feeds (no letter)
        widgets::mark(p, Mark::of(slot), c, (if r.hovered() && can[slot] { 13.0 } else { 12.0 }) * z, fill);
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, can[slot], format!("Load on deck {}", if slot == 0 { "A" } else { "B" })));
        if r.clicked() && !crate::learn::active() {
            acts.push(Act::Load(slot, t.clone()));
            picked = true;
        }
        if teach {
            crate::learn::control(ui, pal, hit, &format!("d{slot}.load"));
        }
    }
    let mut right = rect.right() - 12.0;
    let dur = fmt_dur(t.duration_ms);
    if !dur.is_empty() {
        ui.painter().text(pos2(right, rect.center().y), Align2::RIGHT_CENTER, dur, FontId::monospace(11.0 * z), pal.ink_soft);
        right -= 52.0 * z;
    }
    if !in_library {
        let hit = Rect::from_center_size(pos2(right - 12.0 * z, rect.center().y), vec2(30.0, 30.0) * z);
        let r = ui.interact(hit, id.with("add"), Sense::click());
        let p = ui.painter();
        let c = hit.center();
        p.rect_stroke(Rect::from_center_size(c, vec2(18.0, 18.0) * z), 0.0, Stroke::new(if r.hovered() { 2.0 } else { 1.0 }, pal.ink), StrokeKind::Inside);
        p.line_segment([c - vec2(5.0, 0.0) * z, c + vec2(5.0, 0.0) * z], Stroke::new(1.5, pal.ink));
        p.line_segment([c - vec2(0.0, 5.0) * z, c + vec2(0.0, 5.0) * z], Stroke::new(1.5, pal.ink));
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Add to library"));
        if r.clicked() {
            acts.push(Act::Add(t.clone()));
        }
        right -= 40.0 * z;
    }
    let x0 = rect.left() + 88.0 * z;
    let avail = (right - x0).max(40.0);
    let p = ui.painter();
    let title = fit(p, &t.title, FontId::proportional(14.0 * z), pal.ink, avail * 0.6);
    let tw = title.size().x;
    p.galley(pos2(x0, rect.center().y - title.size().y * 0.5), title, pal.ink);
    let artist = fit(p, &t.artist_line(), FontId::proportional(13.0 * z), pal.ink_soft, avail - tw - 14.0 * z);
    p.galley(pos2(x0 + tw + 12.0 * z, rect.center().y - artist.size().y * 0.5), artist, pal.ink_soft);
    p.line_segment([pos2(rect.left(), rect.bottom() - 0.5), pos2(rect.right(), rect.bottom() - 0.5)], Stroke::new(1.0, pal.rule));

    resp.context_menu(|ui| {
        for (slot, name) in ["Load on deck A", "Load on deck B"].into_iter().enumerate() {
            if ui.add_enabled(can[slot], egui::Button::new(name)).clicked() {
                acts.push(Act::Load(slot, t.clone()));
                ui.close();
            }
        }
        ui.separator();
        if !in_library && ui.button("Add to Library").clicked() {
            acts.push(Act::Add(t.clone()));
            ui.close();
        }
        for (pid, pname) in playlists {
            if ui.button(format!("Add to “{pname}”")).clicked() {
                acts.push(Act::AddTo(*pid, t.clone()));
                ui.close();
            }
        }
        if in_library_view && ui.button("Remove from Library").clicked() {
            acts.push(Act::Remove(t.id.clone()));
            ui.close();
        }
    });
    picked
}

/// Where a dragged playlist lands: `gap` is the number of rows whose middle is above
/// the pointer (0 = before the first), `from` the row being dragged.
fn drop_index(from: usize, gap: usize) -> usize {
    if gap > from { gap - 1 } else { gap }
}

impl App {
    pub(crate) fn browser_ui(&mut self, ui: &mut Ui, pal: &Pal) {
        let mut acts: Vec<Act> = Vec::new();
        let z = self.settings.library_zoom.clamp(0.5, 3.0);
        ui.data_mut(|d| d.insert_temp(egui::Id::NULL.with("library-zoom"), z));
        ui.add_space(4.0);
        // one search field for everything: names, artists, links. The zoom ruler sits
        // against the right margin, next to Search; the field takes the rest.
        ui.allocate_ui_with_layout(vec2(ui.available_width(), (36.0f32).max(14.0 * z + 18.0)), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (zr, _) = ui.allocate_exact_size(vec2(34.0, 36.0), egui::Sense::hover());
            let mut zz = self.settings.library_zoom;
            if widgets::zoom_button(ui, pal, zr, &mut zz, "the library") {
                self.set_library_zoom(zz);
            }
            if !self.query.is_empty() && widgets::caps_button(ui, pal, "Clear", false, pal.ink, true).clicked() {
                acts.push(Act::ClearSearch);
            }
            if widgets::icon_button(ui, pal, widgets::Icon::Search, "Search", false, pal.ink, !self.query.trim().is_empty()).clicked() {
                acts.push(Act::Submit);
            }
            // plays the selected song in the headphones only (again: stops)
            let previewing = self.preview_id.is_some();
            if crate::learn::with("library.preview", || widgets::icon_button(ui, pal, widgets::Icon::Headphones, if previewing { "Stop the preview" } else { "Preview the selected song in the headphones" }, previewing, pal.ink, true)).clicked() && !crate::learn::active() {
                self.pending_preview = true;
            }
            let w = ui.available_width() - 20.0;
            let r = ui.add(egui::TextEdit::singleline(&mut self.query).hint_text("Search songs or artists, or paste a playlist link").desired_width(w).margin(vec2(10.0, 8.0)).font(FontId::proportional(14.0 * z)));
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                acts.push(Act::Submit);
            }
        });
        ui.add_space(2.0);

        egui::Panel::left("sidebar").exact_size(256.0 * z.clamp(0.8, 1.6)).resizable(false).show_inside_compat(ui, |ui| self.sidebar(ui, pal, &mut acts));
        egui::CentralPanel::default().show(ui, |ui| self.list_pane(ui, pal, &mut acts));
        self.apply(acts);
    }

    fn sidebar(&mut self, ui: &mut Ui, pal: &Pal, acts: &mut Vec<Act>) {
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            // ---- the local library: independent of any account -----------------
            let open = self.is_open("lib");
            if tree_row(ui, pal, TreeRow { level: 0.0, label: "Library", count: Some(self.library.tracks.len().to_string()), mark: None, open: Some(open), selected: false, soft: false, drag: false }).clicked() {
                acts.push(Act::Toggle("lib".into()));
            }
            if open {
                let sel = self.view == View::Library(None);
                if tree_row(ui, pal, TreeRow { level: 1.0, label: "All songs", count: None, mark: None, open: None, selected: sel, soft: false, drag: false }).clicked() {
                    acts.push(Act::Select(View::Library(None)));
                }
                // the playlists: drag a row to put it elsewhere in the list; right-click for the menu
                let n = self.library.playlists.len();
                let mut rows: Vec<Rect> = Vec::with_capacity(n);
                let mut dragging: Option<usize> = None;
                let mut dropped: Option<usize> = None;
                for (i, p) in self.library.playlists.iter().enumerate() {
                    let sel = self.view == View::Library(Some(p.id));
                    let resp = tree_row(ui, pal, TreeRow { level: 1.0, label: &p.name, count: Some(p.track_ids.len().to_string()), mark: None, open: None, selected: sel, soft: false, drag: true });
                    rows.push(resp.rect);
                    if resp.clicked() {
                        acts.push(Act::Select(View::Library(Some(p.id))));
                    }
                    if resp.dragged() {
                        dragging = Some(i);
                    }
                    if resp.drag_stopped() {
                        dropped = Some(i);
                    }
                    if resp.hovered() && !resp.dragged() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                    }
                    resp.context_menu(|ui| {
                        if ui.button("Rename").clicked() {
                            acts.push(Act::StartRename(p.id));
                            ui.close();
                        }
                        if ui.add_enabled(i > 0, egui::Button::new("Move up")).clicked() {
                            acts.push(Act::MovePlaylist(i, i - 1));
                            ui.close();
                        }
                        if ui.add_enabled(i + 1 < n, egui::Button::new("Move down")).clicked() {
                            acts.push(Act::MovePlaylist(i, i + 1));
                            ui.close();
                        }
                        if ui.button("Delete…").clicked() {
                            acts.push(Act::Select(View::Library(Some(p.id))));
                            acts.push(Act::AskDelete(p.id));
                            ui.close();
                        }
                    });
                }
                if let Some(from) = dragging.or(dropped) {
                    // the gap under the pointer: before the first row whose middle is below it
                    let y = ui.input(|i| i.pointer.latest_pos()).map_or(rows[from].center().y, |p| p.y);
                    let gap = rows.iter().filter(|r| r.center().y < y).count();
                    let to = drop_index(from, gap);
                    if dragging.is_some() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                        let ly = if gap < n { rows[gap].top() } else { rows[n - 1].bottom() };
                        ui.painter().line_segment([pos2(rows[0].left() + 8.0, ly), pos2(rows[0].right() - 8.0, ly)], Stroke::new(2.0, pal.ink));
                    } else if to != from {
                        acts.push(Act::MovePlaylist(from, to));
                    }
                }
                if tree_row(ui, pal, TreeRow { level: 1.0, label: "New playlist", count: None, mark: None, open: None, selected: false, soft: true, drag: false }).clicked() {
                    acts.push(Act::NewPlaylist);
                }
            }
            // ---- what was played, a list per day ---------------------------------
            if !self.library.history.is_empty() {
                let open = self.is_open("history");
                if tree_row(ui, pal, TreeRow { level: 0.0, label: "History", count: Some(self.library.history.len().to_string()), mark: None, open: Some(open), selected: false, soft: false, drag: false }).clicked() {
                    acts.push(Act::Toggle("history".into()));
                }
                if open {
                    for (day, tracks) in self.library.history.iter().rev() {
                        let sel = matches!(&self.view, View::History(d) if d == day);
                        if tree_row(ui, pal, TreeRow { level: 1.0, label: day, count: Some(tracks.len().to_string()), mark: None, open: None, selected: sel, soft: false, drag: false }).clicked() {
                            acts.push(Act::Select(View::History(day.clone())));
                        }
                    }
                }
            }
            // ---- both accounts, side by side in one outline --------------------
            for slot in 0..if self.settings.two_logins { 2 } else { 1 } {
                let key = format!("acct{slot}");
                let open = self.is_open(&key);
                let color = theme::account_color(pal, slot);
                let name = self.name_of(slot);
                if tree_row(ui, pal, TreeRow { level: 0.0, label: &name, count: None, mark: Some((Mark::of(slot), color)), open: Some(open), selected: false, soft: false, drag: false }).clicked() {
                    acts.push(Act::Toggle(key));
                }
                if !open {
                    continue;
                }
                let a = &self.accounts[slot];
                if !a.signed_in() {
                    if tree_row(ui, pal, TreeRow { level: 1.0, label: "Sign in to see playlists", count: None, mark: None, open: None, selected: false, soft: true, drag: false }).clicked() {
                        acts.push(Act::Accounts(slot));
                    }
                    continue;
                }
                let liked_key = format!("liked:{slot}");
                let sel = matches!(&self.view, View::List { key, .. } if *key == liked_key);
                let count = (a.liked_total > 0).then(|| a.liked_total.to_string());
                if tree_row(ui, pal, TreeRow { level: 1.0, label: "Liked songs", count, mark: None, open: None, selected: sel, soft: false, drag: false }).clicked() {
                    acts.push(Act::Select(View::List { key: liked_key, title: format!("{name}: liked songs") }));
                }
                match &a.playlists {
                    Load::Ready(list) => {
                        for p in list {
                            let key = format!("pl:{slot}:{}", p.id);
                            let sel = matches!(&self.view, View::List { key: k, .. } if *k == key);
                            if tree_row(ui, pal, TreeRow { level: 1.0, label: &p.name, count: Some(p.tracks.to_string()), mark: None, open: None, selected: sel, soft: false, drag: false }).clicked() {
                                acts.push(Act::OpenPlaylist(slot, p.clone()));
                            }
                        }
                    }
                    Load::Failed(e) => {
                        tree_row(ui, pal, TreeRow { level: 1.0, label: e, count: None, mark: None, open: None, selected: false, soft: true, drag: false });
                    }
                    _ => {
                        tree_row(ui, pal, TreeRow { level: 1.0, label: "Loading…", count: None, mark: None, open: None, selected: false, soft: true, drag: false });
                    }
                }
            }
        });
    }

    fn list_pane(&mut self, ui: &mut Ui, pal: &Pal, acts: &mut Vec<Act>) {
        let in_library_view = matches!(self.view, View::Library(_));
        let playlists: Vec<(u64, String)> = self.library.playlists.iter().map(|p| (p.id, p.name.clone())).collect();
        let can = |t: &Track| -> [bool; 2] {
            match &self.engine {
                Ok(e) => [e.decks[0].can_load(t), e.decks[1].can_load(t)],
                Err(_) => [false, false],
            }
        };

        // what to list, and what to call it (the scope is always on screen)
        let key = (self.library.tracks.len(), self.lib_gen.get());
        if matches!(self.view, View::Library(None)) && (self.sorted_cache.0, self.sorted_cache.1) != key {
            // sorted by title once per change, not once per frame
            let mut v: Vec<(String, &String)> = self.library.tracks.iter().map(|(id, t)| (t.title.to_lowercase(), id)).collect();
            v.sort();
            self.sorted_cache = (key.0, key.1, v.into_iter().map(|(_, id)| id.clone()).collect());
        }
        let all_ids: Option<&[String]> = matches!(self.view, View::Library(None)).then_some(&self.sorted_cache.2[..]);
        let (title, items): (String, Vec<Item>) = match &self.view {
            View::Library(None) => {
                // rows are looked up one by one while drawing: no per-frame list of every song
                ("Library".into(), Vec::new())
            }
            View::Library(Some(id)) => {
                let name = self.library.playlists.iter().find(|p| p.id == *id).map(|p| p.name.clone()).unwrap_or_default();
                (name, self.library.playlist_tracks(*id).into_iter().map(Item::Track).collect())
            }
            View::List { key, title } => (title.clone(), match self.lists.get(key) {
                Some(Load::Ready(t)) => t.iter().map(Item::Track).collect(),
                Some(Load::Failed(e)) => vec![Item::Note(e.clone())],
                _ => vec![Item::Note("Loading…".into())],
            }),
            View::History(day) => (format!("Played on {day}"), self.library.history.get(day).map(|v| v.iter().map(Item::Track).collect()).unwrap_or_default()),
            View::Search => {
                let q = self.query.trim();
                let mut v = Vec::new();
                let local = self.library.search(q);
                v.push(Item::Head(format!("In your library ({})", local.len())));
                v.extend(local.into_iter().map(Item::Track));
                match self.lists.get("search") {
                    Some(Load::Ready(t)) => {
                        if !self.search_hits.1.is_empty() {
                            v.push(Item::Head("Artists".into()));
                            v.extend(self.search_hits.1.iter().cloned().map(|h| Item::Hit(false, h)));
                        }
                        if !self.search_hits.0.is_empty() {
                            v.push(Item::Head("Albums".into()));
                            v.extend(self.search_hits.0.iter().cloned().map(|h| Item::Hit(true, h)));
                        }
                        v.push(Item::Head(format!("Songs on Spotify ({})", t.len())));
                        v.extend(t.iter().map(Item::Track));
                    }
                    Some(Load::Failed(e)) => v.push(Item::Note(format!("Spotify search failed: {e}"))),
                    Some(Load::Loading) => v.push(Item::Note("Searching Spotify…".into())),
                    _ => v.push(Item::Note("To search Spotify, add your Spotify app in Accounts.".into())),
                }
                (format!("Results for “{}”", self.query.trim()), v)
            }
        };
        let n = all_ids.map_or_else(|| items.iter().filter(|i| matches!(i, Item::Track(_))).count(), <[String]>::len);
        let total = all_ids.map_or(items.len(), <[String]>::len);
        let remote_list = matches!(self.view, View::List { .. });

        let pl_id = match self.view {
            View::Library(Some(id)) => Some(id),
            _ => None,
        };
        let renaming = pl_id.is_some() && matches!(&self.rename, Some((rid, _, _)) if Some(*rid) == pl_id);
        let asking = pl_id.is_some() && self.confirm_delete == pl_id;
        ui.horizontal(|ui| {
            if renaming {
                if let Some((id, text, fresh)) = &mut self.rename {
                    let r = ui.add(egui::TextEdit::singleline(text).desired_width(260.0 * zoom(ui)).font(theme::title_font(20.0 * zoom(ui))));
                    if *fresh {
                        r.request_focus();
                        *fresh = false;
                    }
                    if r.lost_focus() {
                        if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            acts.push(Act::Rename(*id, text.clone()));
                        } else {
                            acts.push(Act::CancelRename);
                        }
                    }
                }
            } else {
                ui.label(egui::RichText::new(&title).font(theme::title_font(20.0 * zoom(ui))));
            }
            ui.label(egui::RichText::new(format!("{n} songs")).color(pal.ink_soft).size(13.0 * zoom(ui)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // MIDI learn: boxes to teach the browsing of the list (the load buttons are on the first song)
                if crate::learn::active() {
                    for (label, id) in [("Browse wheel", "library.browse"), ("Next song", "library.down"), ("Previous song", "library.up")] {
                        // the button itself takes the learn click
                        crate::learn::with(id, || widgets::caps_button(ui, pal, label, false, pal.ink, true));
                    }
                    return;
                }
                if let Some(id) = pl_id {
                    if asking {
                        if widgets::caps_button(ui, pal, "Delete", true, pal.signal, true).clicked() {
                            acts.push(Act::DeletePlaylist(id));
                        }
                        if widgets::caps_button(ui, pal, "Keep", false, pal.ink, true).clicked() {
                            acts.push(Act::CancelDelete);
                        }
                        ui.label(egui::RichText::new("Delete this playlist? Its songs stay in the library.").color(pal.ink_soft).size(12.0));
                    } else {
                        if widgets::caps_button(ui, pal, "Delete", false, pal.ink, true).clicked() {
                            acts.push(Act::AskDelete(id));
                        }
                        if widgets::caps_button(ui, pal, "Rename", false, pal.ink, !renaming).clicked() {
                            acts.push(Act::StartRename(id));
                        }
                    }
                }
                if remote_list && n > 0 && widgets::caps_button(ui, pal, "Save all to Library", false, pal.ink, true).clicked() {
                    acts.push(Act::AddAll);
                }
                if in_library_view && !asking && widgets::icon_button(ui, pal, widgets::Icon::AddFiles, "Add files to the library", false, pal.ink, true).clicked() {
                    acts.push(Act::Remove(String::new()));
                }
                if !self.status.is_empty() {
                    ui.label(egui::RichText::new(&self.status).color(pal.ink_soft).size(12.0));
                }
            });
        });
        // the selected song (what the controller's load buttons take) starts at the top of each view
        let view_key = format!("{title}\u{1}{in_library_view}");
        if self.selected_row.0 != view_key {
            self.selected_row = (view_key, 0);
        }
        let is_song = |i: usize| all_ids.is_some() || matches!(items.get(i), Some(Item::Track(_)));
        let steps = std::mem::take(&mut self.pending_browse);
        let mut selected = self.selected_row.1.min(total.saturating_sub(1));
        // never a heading
        if !is_song(selected) {
            selected = (selected..total).chain((0..selected).rev()).find(|i| is_song(*i)).unwrap_or(0);
        }
        for _ in 0..steps.unsigned_abs() {
            let next = if steps > 0 { (selected + 1..total).find(|i| is_song(*i)) } else { (0..selected).rev().find(|i| is_song(*i)) };
            let Some(n) = next else { break };
            selected = n;
        }
        self.selected_row.1 = selected;
        let load = std::mem::take(&mut self.pending_load);
        let preview = std::mem::take(&mut self.pending_preview);
        if (load.contains(&true) || preview) && total > 0 {
            let track: Option<&Track> = match all_ids {
                Some(ids) => ids.get(selected).and_then(|id| self.library.tracks.get(id)),
                None => match items.get(selected) {
                    Some(Item::Track(t)) => Some(*t),
                    _ => None,
                },
            };
            if let Some(t) = track {
                if preview {
                    acts.push(Act::Preview(t.clone()));
                }
                for slot in (0..2).filter(|s| load[*s] && can(t)[*s]) {
                    acts.push(Act::Load(slot, t.clone()));
                }
            }
        }
        let reveal = steps != 0;
        let mut clicked_row = None;
        if total == 0 {
            ui.add_space(12.0);
            ui.label(egui::RichText::new(if in_library_view { "Nothing here yet. Add files, or save songs from your playlists with the + button." } else { "No songs." }).color(pal.ink_soft));
            return;
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        let z = zoom(ui);
        let mut scroll = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if reveal {
            // keep a row above the selection in sight
            scroll = scroll.vertical_scroll_offset((selected.saturating_sub(1)) as f32 * ROW * z);
        }
        let mut taught = false;
        scroll.show_rows(ui, ROW * z, total, |ui, range| {
            for i in range {
                let row = match all_ids {
                    Some(ids) => match self.library.tracks.get(&ids[i]) {
                        Some(t) => Item::Track(t),
                        None => continue,
                    },
                    None => match &items[i] {
                        Item::Head(h) => Item::Head(h.clone()),
                        Item::Note(m) => Item::Note(m.clone()),
                        Item::Track(t) => Item::Track(t),
                        Item::Hit(a, h) => Item::Hit(*a, h.clone()),
                    },
                };
                match &row {
                    Item::Head(h) => {
                        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW * z), Sense::hover());
                        ui.painter().text(pos2(rect.left() + 12.0, rect.center().y), Align2::LEFT_CENTER, h.to_uppercase(), FontId::proportional(11.0 * z), pal.ink_soft);
                    }
                    Item::Note(msg) => {
                        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW * z), Sense::hover());
                        ui.painter().text(pos2(rect.left() + 12.0, rect.center().y), Align2::LEFT_CENTER, msg, FontId::proportional(13.0 * z), pal.ink_soft);
                    }
                    Item::Hit(album, h) => {
                        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW * z), Sense::click());
                        if resp.hovered() {
                            ui.painter().rect_filled(rect, 0.0, pal.paper2.gamma_multiply(0.7));
                        }
                        let name = ui.painter().layout_no_wrap(h.name.clone(), FontId::proportional(14.0 * z), pal.ink);
                        let w = name.size().x;
                        ui.painter().galley(pos2(rect.left() + 12.0, rect.center().y - name.size().y / 2.0), name, pal.ink);
                        let sub = if *album { format!("album · {}", h.by) } else { "artist".to_owned() };
                        ui.painter().text(pos2(rect.left() + 12.0 + w + 10.0, rect.center().y), Align2::LEFT_CENTER, sub, FontId::proportional(13.0 * z), pal.ink_soft);
                        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Open {}", h.name)));
                        if resp.clicked() {
                            acts.push(Act::OpenHit(*album, h.clone()));
                        }
                    }
                    Item::Track(t) => {
                        let inlib = self.library.tracks.contains_key(&t.id);
                        // in learn mode the boxes go on the first song drawn
                        let teach = crate::learn::active() && !std::mem::replace(&mut taught, true);
                        if track_row(ui, pal, t, can(t), inlib, in_library_view, &playlists, i == selected, teach, acts) {
                            clicked_row = Some(i);
                        }
                    }
                }
            }
        });
        if let Some(i) = clicked_row {
            self.selected_row.1 = i;
        }
    }

    fn apply(&mut self, acts: Vec<Act>) {
        for a in acts {
            match a {
                Act::Load(slot, t) => {
                    let single = !self.settings.two_logins;
                    if let Ok(e) = &mut self.engine {
                        // the connection is coming back by itself: keep the song and load it when it is up
                        let coming_back = matches!(t.source, klangfunk_library::Source::Spotify { .. }) && e.decks[slot].spotify.is_none() && (e.decks[slot].recovering() || (single && e.decks[0].recovering()));
                        if coming_back {
                            e.decks[slot].queue(&t);
                            self.status = format!("Reconnecting to Spotify: deck {} loads it as soon as it is back.", if slot == 0 { "A" } else { "B" });
                        } else if let Err(m) = e.decks[slot].load(&t) {
                            self.status = m;
                        }
                    }
                }
                Act::Add(t) => {
                    self.library.add_track(t);
                    self.save_library();
                }
                Act::AddAll => {
                    let tracks: Vec<Track> = match &self.view {
                        View::List { key, .. } => self.lists.get(key).and_then(|l| l.ready()).cloned().unwrap_or_default(),
                        _ => vec![],
                    };
                    let n = tracks.len();
                    for t in tracks {
                        self.library.add_track(t);
                    }
                    self.status = format!("Saved {n} songs to the library.");
                    self.save_library();
                }
                Act::AddTo(pid, t) => {
                    let id = t.id.clone();
                    self.library.add_track(t);
                    self.library.add_to_playlist(pid, &id);
                    self.save_library();
                }
                // "Add files" reuses the Remove slot with an empty id
                Act::Remove(id) if id.is_empty() => self.add_files(),
                Act::Remove(id) => {
                    self.library.remove_track(&id);
                    self.save_library();
                }
                Act::NewPlaylist => {
                    let n = self.library.playlists.len() + 1;
                    let name = format!("Playlist {n}");
                    let id = self.library.create_playlist(&name);
                    self.view = View::Library(Some(id));
                    // a new playlist is named right away
                    self.rename = Some((id, name, true));
                    self.save_library();
                }
                Act::StartRename(id) => {
                    if let Some(p) = self.library.playlists.iter().find(|p| p.id == id) {
                        self.confirm_delete = None;
                        self.rename = Some((id, p.name.clone(), true));
                    }
                }
                Act::Rename(id, name) => {
                    self.library.rename_playlist(id, &name);
                    self.rename = None;
                    self.save_library();
                }
                Act::CancelRename => self.rename = None,
                Act::AskDelete(id) => {
                    self.rename = None;
                    self.confirm_delete = Some(id);
                }
                Act::CancelDelete => self.confirm_delete = None,
                Act::DeletePlaylist(id) => {
                    self.library.delete_playlist(id);
                    if self.view == View::Library(Some(id)) {
                        self.view = View::Library(None);
                    }
                    self.confirm_delete = None;
                    self.save_library();
                }
                Act::MovePlaylist(from, to) => {
                    self.library.move_playlist(from, to);
                    self.save_library();
                }
                Act::Select(v) => {
                    // a half-done rename or delete belongs to the playlist that was open
                    if v != self.view {
                        self.rename = None;
                        self.confirm_delete = None;
                    }
                    self.view = v;
                }
                Act::OpenPlaylist(slot, p) => self.open_playlist(slot, &p),
                Act::Toggle(k) => self.toggle(&k),
                Act::Accounts(s) => self.open_menu(crate::menus::Menu::Deck(self.acct(s))),
                Act::ClearSearch => {
                    self.query.clear();
                    if self.view == View::Search {
                        self.view = View::Library(None);
                    }
                }
                Act::Submit => self.submit_query(),
                Act::OpenHit(album, h) => self.open_hit(album, h),
                Act::Preview(t) => self.toggle_preview(&t),
            }
        }
    }
}

/// `Panel::show` takes the parent `Ui` in this egui version; keep one place to adapt.
trait ShowInside {
    fn show_inside_compat<R>(self, ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R>;
}
impl ShowInside for egui::Panel {
    fn show_inside_compat<R>(self, ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
        self.show(ui, f)
    }
}

#[cfg(test)]
mod tests {
    use super::drop_index;

    #[test]
    fn a_dragged_row_lands_in_the_gap_under_the_pointer() {
        // rows 0 1 2 3, dragging row 1
        assert_eq!(drop_index(1, 0), 0, "above the first");
        assert_eq!(drop_index(1, 1), 1, "just above itself: stays");
        assert_eq!(drop_index(1, 2), 1, "just below itself: stays");
        assert_eq!(drop_index(1, 3), 2);
        assert_eq!(drop_index(1, 4), 3, "below the last");
        assert_eq!(drop_index(3, 0), 0);
    }
}
