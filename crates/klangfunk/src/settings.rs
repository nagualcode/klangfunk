//! Preferências do usuário, num JSON atômico na pasta de dados.

use serde::{Deserialize, Serialize};
use std::{io, path::Path};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Client ID do app do Spotify do próprio usuário (para buscar no catálogo).
    pub web_client_id: String,
    /// Tree nodes the person folded (everything else is open), remembered between runs.
    pub collapsed: Vec<String>,
    /// Output device name; empty = the system default.
    pub output_device: String,
    /// Stereo pair of the main mix (0 = channels 1+2).
    pub master_pair: usize,
    /// "off", "pair" (a second stereo pair) or "split" (left = headphones, right = house, mono).
    pub cue_mode: String,
    /// Stereo pair of the headphones when `cue_mode` is "pair".
    pub cue_pair: usize,
    /// Headphone volume in dB.
    pub cue_db: f32,
    /// The headphone card when `cue_mode` is "device".
    pub cue_device: String,
    /// Headphone delay on a second card, in ms.
    pub cue_delay_ms: u32,
    /// Text size of the library (the lists), 0.5..3.0: for reading it from across a room.
    pub library_zoom: f32,
    /// The crossfader curve (see `Curve::ALL`).
    pub crossfader_curve: String,
    /// How far the MIDI wheel moves the song: 1.0 = four turns for 1/16 of it.
    pub wheel_speed: f32,
    /// Draw the waveform of Spotify songs on the disc (off by default: it costs CPU while the stream decodes).
    pub spotify_wave: bool,
    /// One Spotify login per deck. Off (the default): one login feeds both decks.
    pub two_logins: bool,
    /// Keep a list of what was played (a list per day, in the library). On by default.
    pub history: bool,
    /// The MIDI controller (port name) and what its controls move.
    pub midi_input: String,
    pub midi_map: Vec<crate::midi::Binding>,
    /// The controller's lights: which LED shows what.
    pub leds: Vec<crate::leds::Led>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { web_client_id: String::new(), collapsed: vec![], output_device: String::new(), master_pair: 0, cue_mode: "off".into(), cue_pair: 1, cue_db: -6.0, cue_device: String::new(), cue_delay_ms: 40, library_zoom: 1.0, crossfader_curve: "blend".into(), wheel_speed: 1.0, spotify_wave: false, two_logins: false, history: true, midi_input: String::new(), midi_map: vec![], leds: vec![] }
    }
}

impl Settings {
    pub fn audio(&self) -> crate::engine::AudioConfig {
        crate::engine::AudioConfig { device: self.output_device.clone(), cue_device: self.cue_device.clone(), cue_delay_ms: self.cue_delay_ms, route: self.route() }
    }

    pub fn route(&self) -> klangfunk_core::mixer::Route {
        use klangfunk_core::mixer::{CueRoute, Route};
        let cue = match self.cue_mode.as_str() {
            "pair" => CueRoute::Pair(self.cue_pair),
            "split" => CueRoute::SplitMono,
            "device" => CueRoute::Device,
            _ => CueRoute::Off,
        };
        Route { master_pair: self.master_pair, cue }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Self {
        std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(io::Error::other)?)?;
        std::fs::rename(tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_tolerates_missing_or_broken_file() {
        let dir = std::env::temp_dir().join(format!("djset-{}", std::process::id()));
        let p = dir.join("settings.json");
        assert_eq!(Settings::load(&p), Settings::default());
        let s = Settings { web_client_id: "65b708073fc0480ea92a077233ca87bd".into(), collapsed: vec!["acct1".into()], cue_mode: "split".into(), ..Settings::default() };
        s.save(&p).unwrap();
        assert_eq!(Settings::load(&p), s);
        std::fs::write(&p, "{ quebrado").unwrap();
        assert_eq!(Settings::load(&p), Settings::default());
        std::fs::write(&p, r#"{"campo_novo": 1}"#).unwrap();
        assert_eq!(Settings::load(&p), Settings::default());
        let _ = std::fs::remove_dir_all(dir);
    }
}
