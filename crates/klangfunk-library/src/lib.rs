//! Biblioteca local do KlangFunk. Não sabe de qual conta Spotify veio cada
//! faixa: guarda só metadados e a origem (URI do Spotify ou arquivo). O áudio
//! nunca é guardado aqui.

use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Source {
    /// `spotify:track:...`
    Spotify { uri: String },
    File { path: PathBuf },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    /// Estável e único: a própria URI, ou `file:<caminho>`.
    pub id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: String,
    pub duration_ms: u32,
    pub source: Source,
    #[serde(default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub bpm: Option<f32>,
}

impl Track {
    pub fn spotify(uri: &str, title: &str, artists: &[&str], album: &str, duration_ms: u32) -> Self {
        Self {
            id: uri.to_owned(),
            title: title.to_owned(),
            artists: artists.iter().map(|s| s.to_string()).collect(),
            album: album.to_owned(),
            duration_ms,
            source: Source::Spotify { uri: uri.to_owned() },
            cover_url: None,
            bpm: None,
        }
    }
    pub fn file(path: &Path, title: &str, artists: &[&str], duration_ms: u32) -> Self {
        Self {
            id: format!("file:{}", path.display()),
            title: title.to_owned(),
            artists: artists.iter().map(|s| s.to_string()).collect(),
            album: String::new(),
            duration_ms,
            source: Source::File { path: path.to_owned() },
            cover_url: None,
            bpm: None,
        }
    }
    pub fn artist_line(&self) -> String {
        self.artists.join(", ")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Playlist {
    pub id: u64,
    pub name: String,
    pub track_ids: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Library {
    pub tracks: BTreeMap<String, Track>,
    pub playlists: Vec<Playlist>,
    #[serde(default)]
    next_playlist: u64,
    /// What was played, one list per day (`YYYY-MM-DD`), in the order it was played.
    #[serde(default)]
    pub history: BTreeMap<String, Vec<Track>>,
}

impl Library {
    /// Notes that `t` was played on `day`.
    pub fn record_played(&mut self, day: &str, t: Track) {
        self.history.entry(day.to_owned()).or_default().push(t);
    }

    /// Adiciona ou atualiza (mesma id = mesma faixa, sem duplicar).
    pub fn add_track(&mut self, t: Track) {
        self.tracks.insert(t.id.clone(), t);
    }

    /// Remove a faixa da biblioteca e de todas as playlists.
    pub fn remove_track(&mut self, id: &str) {
        self.tracks.remove(id);
        for p in &mut self.playlists {
            p.track_ids.retain(|t| t != id);
        }
    }

    pub fn create_playlist(&mut self, name: &str) -> u64 {
        self.next_playlist += 1;
        let id = self.next_playlist;
        self.playlists.push(Playlist { id, name: name.to_owned(), track_ids: vec![] });
        id
    }

    pub fn playlist_mut(&mut self, id: u64) -> Option<&mut Playlist> {
        self.playlists.iter_mut().find(|p| p.id == id)
    }

    /// Renames a playlist (blank names are ignored).
    pub fn rename_playlist(&mut self, id: u64, name: &str) -> bool {
        let name = name.trim();
        match self.playlist_mut(id) {
            Some(p) if !name.is_empty() => {
                p.name = name.to_owned();
                true
            }
            _ => false,
        }
    }

    /// Moves the playlist at position `from` of the list to position `to`.
    pub fn move_playlist(&mut self, from: usize, to: usize) {
        if from < self.playlists.len() && to < self.playlists.len() {
            let p = self.playlists.remove(from);
            self.playlists.insert(to, p);
        }
    }

    pub fn delete_playlist(&mut self, id: u64) {
        self.playlists.retain(|p| p.id != id);
    }

    /// Põe a faixa na playlist (a faixa precisa existir na biblioteca).
    pub fn add_to_playlist(&mut self, playlist: u64, track_id: &str) -> bool {
        if !self.tracks.contains_key(track_id) {
            return false;
        }
        match self.playlist_mut(playlist) {
            Some(p) if !p.track_ids.iter().any(|t| t == track_id) => {
                p.track_ids.push(track_id.to_owned());
                true
            }
            _ => false,
        }
    }

    pub fn move_in_playlist(&mut self, playlist: u64, from: usize, to: usize) {
        if let Some(p) = self.playlist_mut(playlist) {
            if from < p.track_ids.len() && to < p.track_ids.len() {
                let t = p.track_ids.remove(from);
                p.track_ids.insert(to, t);
            }
        }
    }

    pub fn playlist_tracks(&self, id: u64) -> Vec<&Track> {
        self.playlists
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.track_ids.iter().filter_map(|t| self.tracks.get(t)).collect())
            .unwrap_or_default()
    }

    /// Busca sem acento de caixa por título, artista e álbum; todas as
    /// palavras da consulta precisam aparecer.
    pub fn search(&self, query: &str) -> Vec<&Track> {
        let words: Vec<String> = query.split_whitespace().map(fold).collect();
        self.tracks
            .values()
            .filter(|t| {
                let hay = fold(&format!("{} {} {}", t.title, t.artist_line(), t.album));
                words.iter().all(|w| hay.contains(w))
            })
            .collect()
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        match std::fs::read(path) {
            Ok(b) => serde_json::from_slice(&b).map_err(io::Error::other),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    /// Grava de forma atômica: arquivo temporário e `rename`.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(io::Error::other)?)?;
        std::fs::rename(tmp, path)
    }
}

/// Minúsculas e sem acentos comuns do português, para a busca.
fn fold(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

/// Pasta de dados do app, resolvida em tempo de execução (nunca caminho fixo).
/// `home` só vale se for absoluto.
pub fn data_dir(home: Option<PathBuf>, xdg_data_home: Option<PathBuf>) -> Option<PathBuf> {
    let home = home.filter(|h| h.is_absolute());
    if cfg!(target_os = "macos") {
        return home.map(|h| h.join("Library/Application Support/KlangFunk"));
    }
    if cfg!(windows) {
        return std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("KlangFunk"));
    }
    xdg_data_home.filter(|x| x.is_absolute()).or_else(|| home.map(|h| h.join(".local/share"))).map(|d| d.join("klangfunk"))
}

pub fn default_data_dir() -> Option<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let dir = data_dir(home, std::env::var_os("XDG_DATA_HOME").map(PathBuf::from))?;
    adopt_old_data_dir(&dir);
    Some(dir)
}

/// The app used to be called DJ Shuffle: the first time, its data folder (library,
/// logins, settings, MIDI assignments) is renamed to the new one. Never overwrites.
fn adopt_old_data_dir(new: &Path) {
    let old_name = if cfg!(target_os = "macos") || cfg!(windows) { "DJShuffle" } else { "djshuffle" };
    let old = new.with_file_name(old_name);
    if !new.exists() && old.is_dir() {
        if let Err(e) = std::fs::rename(&old, new) {
            eprintln!("klangfunk: could not move {} to {}: {e}", old.display(), new.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Library {
        let mut l = Library::default();
        l.add_track(Track::spotify("spotify:track:1", "Águas de Março", &["Elis Regina", "Tom Jobim"], "Elis & Tom", 180_000));
        l.add_track(Track::spotify("spotify:track:2", "Space Oddity", &["David Bowie"], "Space Oddity", 315_000));
        l.add_track(Track::file(Path::new("/music/a.flac"), "Faixa local", &["Eu"], 200_000));
        l
    }

    #[test]
    fn same_id_does_not_duplicate() {
        let mut l = sample();
        l.add_track(Track::spotify("spotify:track:2", "Space Oddity (2015)", &["David Bowie"], "x", 1));
        assert_eq!(l.tracks.len(), 3);
        assert_eq!(l.tracks["spotify:track:2"].title, "Space Oddity (2015)");
    }

    #[test]
    fn search_ignores_case_and_accents_and_needs_every_word() {
        let l = sample();
        assert_eq!(l.search("aguas marco").len(), 1);
        assert_eq!(l.search("ELIS tom").len(), 1);
        assert_eq!(l.search("bowie oddity").len(), 1);
        assert_eq!(l.search("bowie marco").len(), 0);
        assert_eq!(l.search("").len(), 3);
    }

    #[test]
    fn playlists_keep_order_refuse_unknown_and_dupes_and_follow_removal() {
        let mut l = sample();
        let p = l.create_playlist("Sábado");
        assert!(l.add_to_playlist(p, "spotify:track:1"));
        assert!(l.add_to_playlist(p, "spotify:track:2"));
        assert!(!l.add_to_playlist(p, "spotify:track:2"));
        assert!(!l.add_to_playlist(p, "spotify:track:404"));
        l.move_in_playlist(p, 1, 0);
        assert_eq!(l.playlist_tracks(p)[0].title, "Space Oddity");
        l.remove_track("spotify:track:2");
        assert_eq!(l.playlist_tracks(p).len(), 1);
    }

    #[test]
    fn playlists_can_be_renamed_and_reordered() {
        let mut lib = Library::default();
        let (a, b, c) = (lib.create_playlist("A"), lib.create_playlist("B"), lib.create_playlist("C"));
        assert!(lib.rename_playlist(b, "  Samba  "));
        assert!(!lib.rename_playlist(b, "   "), "a blank name is refused");
        assert!(!lib.rename_playlist(99, "x"));
        let names = |l: &Library| l.playlists.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&lib), ["A", "Samba", "C"]);
        lib.move_playlist(2, 0);
        assert_eq!(names(&lib), ["C", "A", "Samba"]);
        lib.move_playlist(0, 5); // out of range: nothing happens
        assert_eq!(names(&lib), ["C", "A", "Samba"]);
        // the ids follow the playlists, not the positions
        assert_eq!(lib.playlists.iter().map(|p| p.id).collect::<Vec<_>>(), [c, a, b]);
    }

    #[test]
    fn playlist_ids_are_never_reused() {
        let mut l = Library::default();
        let a = l.create_playlist("a");
        l.delete_playlist(a);
        assert_ne!(l.create_playlist("b"), a);
    }

    #[test]
    fn roundtrip_is_atomic_and_missing_file_is_empty() {
        let dir = std::env::temp_dir().join(format!("djlib-{}", std::process::id()));
        let path = dir.join("sub/library.json");
        assert_eq!(Library::load(&path).unwrap(), Library::default());
        let mut l = sample();
        let p = l.create_playlist("X");
        l.add_to_playlist(p, "spotify:track:1");
        l.save(&path).unwrap();
        assert!(!path.with_extension("json.tmp").exists());
        assert_eq!(Library::load(&path).unwrap(), l);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_old_data_folder_is_adopted_once_and_never_overwrites() {
        let root = std::env::temp_dir().join(format!("klangfunk-adopt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let old = root.join(if cfg!(target_os = "macos") || cfg!(windows) { "DJShuffle" } else { "djshuffle" });
        let new = root.join("KlangFunk");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("library.json"), "mine").unwrap();
        adopt_old_data_dir(&new);
        assert_eq!(std::fs::read_to_string(new.join("library.json")).unwrap(), "mine");
        assert!(!old.exists());
        // an old folder that shows up again leaves the new one alone
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("library.json"), "stale").unwrap();
        adopt_old_data_dir(&new);
        assert_eq!(std::fs::read_to_string(new.join("library.json")).unwrap(), "mine");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn data_dir_ignores_a_relative_home() {
        if cfg!(target_os = "macos") {
            assert_eq!(data_dir(Some("relativo".into()), None), None);
            assert!(data_dir(Some("/Users/ana".into()), None).unwrap().ends_with("Library/Application Support/KlangFunk"));
        } else if cfg!(unix) {
            assert_eq!(data_dir(Some("relativo".into()), Some("tambem/relativo".into())), None);
            assert_eq!(data_dir(Some("/home/ana".into()), None).unwrap(), PathBuf::from("/home/ana/.local/share/klangfunk"));
            assert_eq!(data_dir(None, Some("/x".into())).unwrap(), PathBuf::from("/x/klangfunk"));
        }
    }

    #[test]
    fn history_keeps_one_list_per_day_in_play_order_and_survives_saving() {
        let mut l = Library::default();
        let t = |n: &str| Track::spotify(&format!("spotify:track:{n}"), n, &["x"], "", 1000);
        l.record_played("2026-12-10", t("a"));
        l.record_played("2026-12-10", t("b"));
        l.record_played("2026-12-11", t("a"));
        let p = std::env::temp_dir().join(format!("klangfunk-hist-{}.json", std::process::id()));
        l.save(&p).unwrap();
        let back = Library::load(&p).unwrap();
        assert_eq!(back.history["2026-12-10"].iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(back.history.len(), 2);
        let _ = std::fs::remove_file(p);
    }
}
