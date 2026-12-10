//! Um deck alimentado por uma conta Spotify.

use crate::{
    account::Account,
    link,
    sink::{PcmStore, StoreSink},
};
use klangfunk_core::{SOURCE_RATE, file_source::Info, ring::RingTx};
use klangfunk_library::Track;
use librespot_core::SpotifyUri;
use librespot_metadata::{Metadata, Playlist, Track as MetaTrack};
use librespot_playback::{
    config::{Bitrate, PlayerConfig},
    mixer::NoOpVolume,
    player::{Player, PlayerEvent},
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::*},
    },
    time::Duration,
};
use tokio::runtime::Handle;

/// Entre a interface e o alimentador.
#[derive(Default)]
struct Feed {
    /// Quadro da faixa para onde a leitura vai (um seek).
    seek: Mutex<Option<u64>>,
    stop: AtomicBool,
}

pub struct SpotifyDeck {
    pub account: Account,
    pub info: Arc<Info>,
    player: Arc<Player>,
    store: Arc<PcmStore>,
    feed: Arc<Feed>,
    rt: Handle,
    feeder: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// Faixa carregada, para baixar de novo se a transferência falhar.
    current: Mutex<Option<SpotifyUri>>,
}

impl Drop for SpotifyDeck {
    fn drop(&mut self) {
        self.feed.stop.store(true, Release);
        // wait for the feeder, so it cannot push a last chunk into a ring the next song now owns
        if let Some(h) = self.feeder.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = h.join();
        }
        self.player.stop();
        self.store.clear();
    }
}

/// A thread que passa a faixa do depósito (RAM) para o anel do deck. É ela que
/// obedece a seek: nada vai ao Spotify.
fn feeder(ring: RingTx, store: Arc<PcmStore>, feed: Arc<Feed>, info: Arc<Info>) {
    let (mut cursor, mut seen, mut buf) = (0u64, store.generation(), Vec::new());
    while !feed.stop.load(Acquire) {
        let want = feed.seek.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(f) = want {
            cursor = f;
            ring.flush(f);
        }
        // the store was emptied (a new load): start the ring again at the cursor
        if store.generation() != seen {
            seen = store.generation();
            ring.flush(cursor);
        }
        if info.loaded.load(Relaxed) {
            let room = ring.free().min(4096);
            if room > 0 {
                let n = store.read(cursor, room, &mut buf);
                if n > 0 {
                    let pushed = ring.push(&buf[..n * 2]);
                    cursor += pushed as u64;
                    continue;
                }
                // nothing more to give: the song is over when it all has arrived
                if store.is_done() && store.frames() <= cursor {
                    info.ended.store(true, Relaxed);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(4));
    }
}

impl SpotifyDeck {
    /// Cria o player da conta. Volume sempre pleno e sem normalização: quem mexe
    /// no nível é o mixer. A faixa inteira é baixada para a RAM.
    pub fn new(account: Account, ring: RingTx, rt: Handle) -> Self {
        let store = Arc::new(PcmStore::default());
        let config = PlayerConfig { bitrate: Bitrate::Bitrate320, normalisation: false, gapless: false, ..Default::default() };
        let sink_store = store.clone();
        let player = Player::new(config, account.session.clone(), Box::new(NoOpVolume), move || Box::new(StoreSink::new(sink_store)));
        let info = Arc::new(Info::default());
        let feed = Arc::new(Feed::default());
        let feeder_handle;
        {
            let (store, feed, info) = (store.clone(), feed.clone(), info.clone());
            let h = std::thread::Builder::new().name("spotify-feed".into()).spawn(move || feeder(ring, store, feed, info)).expect("thread");
            feeder_handle = Some(h);
        }
        let mut events = player.get_player_event_channel();
        let (i, st) = (info.clone(), store.clone());
        rt.spawn(async move {
            while let Some(e) = events.recv().await {
                match e {
                    // decoded to the end: the whole song is in memory
                    PlayerEvent::EndOfTrack { .. } => st.finish(),
                    PlayerEvent::Unavailable { .. } => {
                        i.failed.store(true, Relaxed);
                        i.loaded.store(false, Relaxed);
                    }
                    _ => {}
                }
            }
        });
        Self { account, info, player, store, feed, rt, feeder: Mutex::new(feeder_handle), current: Mutex::new(None) }
    }

    /// Carrega a faixa e começa a baixá-la inteira; a leitura começa em `start_ms`.
    /// O deck do mixer decide quando soar.
    pub fn load(&self, uri: &str, duration_ms: u32, start_ms: u32) -> Result<(), String> {
        let uri = SpotifyUri::from_uri(uri).map_err(|e| e.to_string())?;
        self.info.failed.store(false, Relaxed);
        self.info.ended.store(false, Relaxed);
        self.info.duration_secs.set(duration_ms as f32 / 1000.0);
        self.info.loaded.store(true, Relaxed);
        *self.current.lock().unwrap_or_else(|e| e.into_inner()) = Some(uri.clone());
        self.download(uri, duration_ms, start_ms);
        Ok(())
    }

    fn download(&self, uri: SpotifyUri, duration_ms: u32, start_ms: u32) {
        self.store.reset((duration_ms as u64 * SOURCE_RATE as u64 / 1000) as usize);
        *self.feed.seek.lock().unwrap_or_else(|e| e.into_inner()) = Some(start_ms as u64 * SOURCE_RATE as u64 / 1000);
        self.player.pause();
        self.player.load(uri, true, 0);
    }

    /// Baixa a faixa de novo (a transferência parou, ou o player morreu) sem mexer
    /// na posição de leitura. Devolve false se não há faixa carregada.
    pub fn reload(&self, ms: u32) -> bool {
        let Some(uri) = self.current.lock().unwrap_or_else(|e| e.into_inner()).clone() else { return false };
        self.info.failed.store(false, Relaxed);
        self.info.ended.store(false, Relaxed);
        self.info.loaded.store(true, Relaxed);
        let dur_ms = (self.info.duration_secs.get() * 1000.0) as u32;
        self.download(uri, dur_ms, ms);
        true
    }

    /// Vai a `ms`: lê da RAM, sem pedir nada ao Spotify. Se o fim já passou,
    /// o ponto ainda não chegou e a leitura espera por ele.
    pub fn seek(&self, ms: u32) {
        self.info.ended.store(false, Relaxed);
        *self.feed.seek.lock().unwrap_or_else(|e| e.into_inner()) = Some(ms as u64 * SOURCE_RATE as u64 / 1000);
    }

    /// Quanto da faixa já está na memória (0..=1), para mostrar o andamento.
    pub fn downloaded(&self) -> f32 {
        let total = self.info.duration_secs.get() as f64 * SOURCE_RATE as f64;
        if total <= 0.0 { 0.0 } else { (self.store.frames() as f64 / total).min(1.0) as f32 }
    }

    /// Há uma faixa carregada com áudio na memória (toca mesmo sem sessão).
    pub fn has_audio(&self) -> bool {
        self.info.loaded.load(Relaxed) && self.store.frames() > 0
    }

    /// A faixa inteira já está na memória: nada mais depende da rede.
    pub fn complete(&self) -> bool {
        // the player says it decoded to the end AND the length is really there (a cut-short download stays orange)
        let total = self.info.duration_secs.get() as f64 * SOURCE_RATE as f64;
        self.store.is_done() && self.store.frames() > 0 && self.store.frames() as f64 >= total * 0.95
    }

    /// Esvazia o deck e devolve a memória.
    pub fn stop(&self) {
        self.player.stop();
        self.info.loaded.store(false, Relaxed);
        *self.current.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.store.clear();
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

#[cfg(test)]
mod feeder_tests {
    use super::*;
    use klangfunk_core::ring::ring;

    fn start() -> (Arc<PcmStore>, Arc<Feed>, Arc<Info>, klangfunk_core::ring::RingRx, std::thread::JoinHandle<()>) {
        let (tx, rx) = ring();
        let (store, feed, info) = (Arc::new(PcmStore::default()), Arc::new(Feed::default()), Arc::new(Info::default()));
        store.rewind();
        info.loaded.store(true, Relaxed);
        let (s, f, i) = (store.clone(), feed.clone(), info.clone());
        let h = std::thread::spawn(move || feeder(tx, s, f, i));
        (store, feed, info, rx, h)
    }

    fn wait(mut cond: impl FnMut() -> bool) -> bool {
        for _ in 0..300 {
            if cond() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    #[test]
    fn plays_while_it_arrives_seeks_in_memory_and_ends_when_all_has_been_read() {
        let (store, feed, info, mut rx, h) = start();
        // the first second has arrived; the rest is still on its way
        store.push(&vec![0.25f64; 2 * 44_100]);
        assert!(wait(|| rx.available() >= 44_100), "starts without waiting for the whole song");
        assert_eq!(rx.at(0, 0), 0.25);
        // a seek inside what is there is served from memory
        *feed.seek.lock().unwrap() = Some(1000);
        assert!(wait(|| rx.position_frames() == 1000 && rx.available() > 1000));
        // the rest arrives and the song is over once it has all been read
        store.push(&vec![0.5f64; 2 * 1000]);
        store.finish();
        assert!(!info.ended.load(Relaxed));
        let total = store.frames() as usize;
        let mut got = 0;
        assert!(wait(|| {
            let n = rx.available();
            rx.advance(n);
            got += n;
            info.ended.load(Relaxed)
        }), "ended after reading {got} of {total}");
        feed.stop.store(true, Release);
        h.join().unwrap();
    }

    #[test]
    fn a_new_load_restarts_the_ring_at_the_cursor() {
        let (store, feed, _info, mut rx, h) = start();
        store.push(&vec![0.1f64; 2 * 5000]);
        assert!(wait(|| rx.available() >= 5000));
        // a reload from 2000 frames: the store is emptied, the cursor is where it was asked
        *feed.seek.lock().unwrap() = Some(2000);
        store.rewind();
        store.push(&vec![0.9f64; 2 * 3000]);
        assert!(wait(|| rx.available() == 1000), "only frames 2000..3000 of the new song exist");
        assert_eq!((rx.position_frames(), rx.at(0, 0)), (2000, 0.9));
        feed.stop.store(true, Release);
        h.join().unwrap();
    }
}
