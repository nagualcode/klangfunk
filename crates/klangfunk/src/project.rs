//! A project: what a DAW calls it. One file with the library of songs and
//! playlists, the MIDI controller's assignments, and the sound card setup.
//! Logins are *not* in it (they stay on this computer).

use crate::{midi::Binding, settings::Settings};
use klangfunk_library::Library;
use serde::{Deserialize, Serialize};
use std::{io, path::Path};

pub const EXTENSION: &str = "klangfunk";
/// What projects were saved as when the app was called DJ Shuffle; still opened.
pub const OLD_EXTENSION: &str = "djshuffle";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub version: u32,
    pub library: Library,
    /// The controller's name and what each of its controls moves.
    pub midi_input: String,
    pub midi_map: Vec<Binding>,
    pub leds: Vec<crate::leds::Led>,
    pub crossfader_curve: String,
    pub output_device: String,
    pub cue_device: String,
    pub cue_delay_ms: u32,
    pub master_pair: usize,
    pub cue_mode: String,
    pub cue_pair: usize,
    pub cue_db: f32,
}

impl Default for Project {
    fn default() -> Self {
        let s = Settings::default();
        Self { version: 1, library: Library::default(), midi_input: String::new(), midi_map: vec![], leds: vec![], crossfader_curve: s.crossfader_curve, output_device: s.output_device, cue_device: s.cue_device, cue_delay_ms: s.cue_delay_ms, master_pair: s.master_pair, cue_mode: s.cue_mode, cue_pair: s.cue_pair, cue_db: s.cue_db }
    }
}

impl Project {
    pub fn capture(library: &Library, s: &Settings) -> Self {
        Self {
            version: 1,
            library: library.clone(),
            midi_input: s.midi_input.clone(),
            midi_map: s.midi_map.clone(),
            leds: s.leds.clone(),
            crossfader_curve: s.crossfader_curve.clone(),
            output_device: s.output_device.clone(),
            cue_device: s.cue_device.clone(),
            cue_delay_ms: s.cue_delay_ms,
            master_pair: s.master_pair,
            cue_mode: s.cue_mode.clone(),
            cue_pair: s.cue_pair,
            cue_db: s.cue_db,
        }
    }

    /// Puts the project's choices into `s` (the rest of the settings stay).
    pub fn apply_to(&self, s: &mut Settings) {
        s.midi_input = self.midi_input.clone();
        s.midi_map = self.midi_map.clone();
        s.leds = self.leds.clone();
        s.crossfader_curve = self.crossfader_curve.clone();
        s.output_device = self.output_device.clone();
        s.cue_device = self.cue_device.clone();
        s.cue_delay_ms = self.cue_delay_ms;
        s.master_pair = self.master_pair;
        s.cue_mode = self.cue_mode.clone();
        s.cue_pair = self.cue_pair;
        s.cue_db = self.cue_db;
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(io::Error::other)?)?;
        std::fs::rename(tmp, path)
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        serde_json::from_slice(&std::fs::read(path)?).map_err(io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::midi::Kind;

    #[test]
    fn a_project_carries_library_midi_and_sound_setup_and_ignores_unknown_fields() {
        let dir = std::env::temp_dir().join(format!("djproj-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(format!("casa.{EXTENSION}"));
        let mut lib = Library::default();
        lib.add_track(klangfunk_library::Track::spotify("spotify:track:1", "Águas de Março", &["Elis Regina"], "Elis & Tom", 180_000));
        let mut s = Settings::default();
        s.midi_input = "Controller".into();
        s.midi_map = vec![Binding { control: "d0.pitch".into(), kind: Kind::Cc, ch: 0, num: 1, modifier: None }];
        s.cue_mode = "device".into();
        s.cue_device = "USB Phones".into();
        let proj = Project::capture(&lib, &s);
        proj.save(&p).unwrap();
        let back = Project::load(&p).unwrap();
        assert_eq!(back.library, lib);
        assert_eq!(back.midi_map, s.midi_map);
        let mut s2 = Settings::default();
        back.apply_to(&mut s2);
        assert_eq!((s2.cue_mode.as_str(), s2.cue_device.as_str(), s2.midi_input.as_str()), ("device", "USB Phones", "Controller"));
        std::fs::write(&p, r#"{"version": 9, "campo_novo": true}"#).unwrap();
        assert_eq!(Project::load(&p).unwrap().library, Library::default());
        let _ = std::fs::remove_dir_all(dir);
    }
}
