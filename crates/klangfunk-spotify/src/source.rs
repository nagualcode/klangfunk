//! Um deck alimentado por uma conta Spotify.

use crate::{
    account::Account,
    link,
    sink::{RingSink, SinkCtl},
};
use klangfunk_core::{file_source::Info, ring::RingTx};
use klangfunk_library::Track;
use librespot_core::SpotifyUri;
use librespot_metadata::{Metadata, Playlist, Track as MetaTrack};
use librespot_playback::{
    config::{Bitrate, PlayerConfig},
    mixer::NoOpVolume,
    player::{Player, PlayerEvent},
};
use std::sync::{Arc, Mutex, atomic::Ordering::*};
use tokio::runtime::Handle;

pub struct SpotifyDeck {
    pub account: Account,
    pub info: Arc<Info>,
    player: Arc<Player>,
    ctl: Arc<SinkCtl>,
    rt: Handle,
    /// Faixa carregada, para recarregar se o seek vier depois do fim.
    current: Mutex<Option<SpotifyUri>>,
}

impl SpotifyDeck {
    /// Cria o player da conta, escrevendo em `ring`. Volume sempre pleno e sem
    /// normalização: quem mexe no nível é o mixer.
    pub fn new(account: Account, ring: RingTx, rt: Handle) -> Self {
        let ctl = Arc::new(SinkCtl::default());
        let config = PlayerConfig { bitrate: Bitrate::Bitrate320, normalisation: false, gapless: false, ..Default::default() };
        let sink_ctl = ctl.clone();
        let player = Player::new(config, account.session.clone(), Box::new(NoOpVolume), move || {
            Box::new(RingSink::new(ring, sink_ctl))
        });
        let info = Arc::new(Info::default());
        let mut events = player.get_player_event_channel();
        let i = info.clone();
        rt.spawn(async move {
            while let Some(e) = events.recv().await {
                match e {
                    PlayerEvent::EndOfTrack { .. } => i.ended.store(true, Relaxed),
                    PlayerEvent::Unavailable { .. } => {
                        i.failed.store(true, Relaxed);
                        i.loaded.store(false, Relaxed);
                    }
                    PlayerEvent::Playing { .. } | PlayerEvent::Seeked { .. } => i.ended.store(false, Relaxed),
                    _ => {}
                }
            }
        });
        Self { account, info, player, ctl, rt, current: Mutex::new(None) }
    }

    /// Carrega a faixa a partir de `start_ms`. O deck do mixer decide quando soar.
    pub fn load(&self, uri: &str, duration_ms: u32, start_ms: u32) -> Result<(), String> {
        let uri = SpotifyUri::from_uri(uri).map_err(|e| e.to_string())?;
        self.info.failed.store(false, Relaxed);
        self.info.ended.store(false, Relaxed);
        self.info.duration_secs.set(duration_ms as f32 / 1000.0);
        self.info.loaded.store(true, Relaxed);
        *self.current.lock().unwrap_or_else(|e| e.into_inner()) = Some(uri.clone());
        self.restart(start_ms, |p| p.load(uri, true, start_ms));
        Ok(())
    }

    pub fn seek(&self, ms: u32) {
        // Depois do fim o player está parado e recusa seek: recarrega.
        let reload = self.info.ended.swap(false, Relaxed).then(|| self.current.lock().unwrap_or_else(|e| e.into_inner()).clone()).flatten();
        match reload {
            Some(uri) => self.restart(ms, |p| p.load(uri, true, ms)),
            None => self.restart(ms, |p| {
                p.seek(ms);
                p.play();
            }),
        }
    }

    /// Pausa o player (isso chama `Sink::stop`), marca onde a próxima
    /// reprodução começa e executa `then`; o `Sink::start` esvazia o anel.
    fn restart(&self, start_ms: u32, then: impl FnOnce(&Player)) {
        self.ctl.start_ms.store(start_ms, Release);
        self.ctl.cancel.store(true, Release);
        self.player.pause();
        then(&self.player);
    }

    pub fn stop(&self) {
        self.ctl.cancel.store(true, Release);
        self.player.stop();
        self.info.loaded.store(false, Relaxed);
    }

    /// Metadados de uma faixa, prontos para a biblioteca.
    pub async fn fetch_track(&self, uri: &str) -> Result<Track, String> {
        fetch_track(&self.account, uri).await
    }

    pub fn runtime(&self) -> &Handle {
        &self.rt
    }
}

pub async fn fetch_track(account: &Account, uri: &str) -> Result<Track, String> {
    let id = SpotifyUri::from_uri(uri).map_err(|e| e.to_string())?;
    let t = MetaTrack::get(&account.session, &id).await.map_err(|e| e.to_string())?;
    let artists: Vec<&str> = t.artists.iter().map(|a| a.name.as_str()).collect();
    Ok(Track::spotify(uri, &t.name, &artists, &t.album.name, t.duration.max(0) as u32))
}

/// Faixas de uma playlist (pelo link ou URI) pela sessão do librespot.
pub async fn fetch_playlist(account: &Account, input: &str) -> Result<(String, Vec<Track>), String> {
    let (kind, id) = link::parse(input).ok_or("link inválido")?;
    if kind != link::Kind::Playlist {
        return Err("não é uma playlist".into());
    }
    let uri = SpotifyUri::from_uri(&link::uri(kind, &id)).map_err(|e| e.to_string())?;
    let pl = Playlist::get(&account.session, &uri).await.map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for item in pl.contents.items.iter() {
        if let Ok(u) = item.id.to_uri() {
            if u.starts_with("spotify:track:") {
                if let Ok(t) = fetch_track(account, &u).await {
                    out.push(t);
                }
            }
        }
    }
    Ok((pl.attributes.name.clone(), out))
}
