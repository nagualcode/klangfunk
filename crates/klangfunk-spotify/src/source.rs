//! One deck fed by a Spotify account.
//!
//! Three parts that never wait for each other:
//! - the *store* ([`PcmStore`]) holds what has been decoded of the song, in RAM;
//! - the *feeder*, a thread, passes it to the deck's queue and obeys seeks. It knows
//!   nothing of the network: what is in the store plays, connected or not;
//! - the *download*, a task, fills the store, in as many tries as it takes. A song that
//!   was cut half way goes on where it stopped, also through another connection
//!   ([`SpotifyDeck::revive`]), and the one that is playing never notices.

use crate::{
    account::Account,
    link,
    sink::{PcmStore, StoreSink, lock},
};
use klangfunk_core::{SOURCE_RATE, file_source::Info, ring::RingTx};
use klangfunk_library::Track;
use librespot_core::{Session, SpotifyId, SpotifyUri, audio_key::AudioKeyError, error::ErrorKind};
use librespot_metadata::{Metadata, MetadataError, Playlist, Track as MetaTrack, audio::AudioItem};
use librespot_playback::{
    config::{Bitrate, PlayerConfig},
    mixer::NoOpVolume,
    player::{Player, PlayerEvent, PlayerEventChannel},
};
use std::{
    future::Future,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering::*},
    },
    time::Duration,
};
use tokio::{runtime::Handle, time::Instant};

// ---- the feeder ------------------------------------------------------------------

/// Whether the feeder may write into the deck's queue, and from where.
#[derive(Default)]
struct Turn {
    /// A Spotify song is on the deck. While this is off the queue belongs to another source.
    open: bool,
    /// Song frame to go on from (a seek, or a new song).
    seek: Option<u64>,
}

#[derive(Default)]
struct Feed {
    /// Held while the feeder writes: once it has been closed under the lock, not one more frame comes.
    turn: Mutex<Turn>,
    /// Rung when the turn changes, so that a seek does not wait for the feeder's next look.
    bell: Condvar,
    stop: AtomicBool,
}

/// The thread that passes the song from the store to the deck's queue.
fn feeder(ring: RingTx, store: Arc<PcmStore>, feed: Arc<Feed>) {
    let (mut cursor, mut buf) = (0u64, Vec::new());
    // `fresh`: nothing written since the last seek; `told`: the queue knows that the song ends there
    let (mut fresh, mut told) = (true, false);
    let mut turn = lock(&feed.turn);
    while !feed.stop.load(Acquire) {
        if let Some(frame) = turn.seek.take() {
            (cursor, fresh, told) = (frame, true, false);
            ring.flush(frame);
        }
        let room = if turn.open { ring.free().min(4096) } else { 0 };
        let n = if room > 0 { store.read(cursor, room, &mut buf) } else { 0 };
        if n > 0 {
            // a file that was on the deck may have slipped a last piece in after the seek: start clean
            if std::mem::take(&mut fresh) {
                ring.flush(cursor);
            }
            cursor += ring.push(&buf[..n * 2]) as u64;
            // let in whoever waits for the lock
            drop(turn);
            turn = lock(&feed.turn);
            continue;
        }
        if room > 0 && !told && store.is_done() && store.frames() <= cursor {
            // the deck stops when it has played what is in the queue
            ring.finish();
            told = true;
        }
        // the queue holds three seconds: there is time
        let nap = Duration::from_millis(if turn.open { 8 } else { 100 });
        turn = feed.bell.wait_timeout(turn, nap).unwrap_or_else(|e| e.into_inner()).0;
    }
}

// ---- the download ----------------------------------------------------------------

/// The times the download goes by (the tests shorten them).
#[derive(Clone, Copy)]
struct Pace {
    /// How often it looks around while it waits.
    look: Duration,
    /// Nothing decoded for this long: the try is given up. (librespot waits up to 8 s for a piece of the
    /// file and 10 s for its start, and says so itself; this is for when it does not.)
    silence: Duration,
    /// The wait before the next try, doubled each time nothing came, up to `rest`.
    wait: Duration,
    rest: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self { look: Duration::from_millis(250), silence: Duration::from_secs(20), wait: Duration::from_millis(500), rest: Duration::from_secs(8) }
    }
}

/// Tries that brought nothing, with Spotify answering, before the song is said not to open.
const TRIES: u32 = 4;
/// A song may come out this much shorter than Spotify says it is (in seconds) and still be whole.
const SLACK: f64 = 2.0;

/// How a try ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    /// Nothing more to decode, says the player. It says the same when the connection fails half way.
    Decoded,
    /// The player could not open the song.
    Unavailable,
    /// Nothing came for a long time, or the player died.
    Silence,
}

/// Why a song did not come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    Song,
    Connection,
}

/// A try under way; dropping it ends it.
struct Running {
    events: PlayerEventChannel,
    _player: Box<dyn Send>,
}

/// Who downloads and decodes: librespot, or a stand-in in the tests.
trait Backend: Send + Sync + 'static {
    /// There is a live connection.
    fn online(&self) -> bool;
    /// Starts decoding the song from its start into `sink`.
    fn start(&self, uri: &SpotifyUri, sink: StoreSink) -> Running;
    /// After a song that did not come: is it the song, or the connection?
    fn examine(&self, uri: &SpotifyUri) -> impl Future<Output = Fault> + Send;
}

/// Brings one song (number `song` of the store) into memory, however many tries it takes.
async fn fetch<B: Backend>(backend: Arc<B>, uri: SpotifyUri, song: u64, store: Arc<PcmStore>, info: Arc<Info>, pace: Pace) {
    // in a row: tries that brought nothing new, and those of them where the song itself was at fault
    let (mut empty, mut refused) = (0u32, 0u32);
    let mut ended_at = None;
    loop {
        // with no connection there is nobody to ask: it comes back by itself (the engine sees to that)
        while !backend.online() {
            tokio::time::sleep(pace.look).await;
        }
        let had = store.frames();
        let Some(sink) = store.sink(song) else { return };
        let given = sink.given();
        let mut run = backend.start(&uri, sink);
        let (mut last, mut since) = (0, Instant::now());
        let end = loop {
            tokio::select! {
                e = run.events.recv() => match e {
                    // the length of the very recording that is coming (the list may hold another one's)
                    Some(PlayerEvent::TrackChanged { audio_item }) => info.duration_secs.set(audio_item.duration_ms as f32 / 1000.0),
                    Some(PlayerEvent::EndOfTrack { .. }) => break End::Decoded,
                    Some(PlayerEvent::Unavailable { .. }) => break End::Unavailable,
                    Some(_) => {}
                    None => break End::Silence,
                },
                _ = tokio::time::sleep(pace.look) => {
                    let now = given.frames();
                    if now != last {
                        (last, since) = (now, Instant::now());
                    } else if since.elapsed() >= pace.silence {
                        break End::Silence;
                    }
                }
            }
        };
        // after an error the player would go on from the next piece it can read, leaving a hole: not one more frame from it
        let got = store.close(&given);
        drop(run);
        if end == End::Decoded && got > 0 {
            let whole = info.duration_secs.get() as f64 - SLACK;
            // it is all here, or it ended in the same place twice: then that is where it ends
            if got as f64 / SOURCE_RATE as f64 >= whole || ended_at == Some(got) {
                store.finish(song);
                info.duration_secs.set((store.frames() as f64 / SOURCE_RATE as f64) as f32);
                return;
            }
            ended_at = Some(got);
        }
        if store.frames() > had {
            (empty, refused) = (0, 0);
        } else {
            empty += 1;
            if backend.examine(&uri).await == Fault::Song {
                refused += 1;
            }
            // with part of the song here it never gives up: the deck is playing it
            if refused >= TRIES && store.frames() == 0 {
                info.failed.store(true, Relaxed);
                info.loaded.store(false, Relaxed);
                return;
            }
        }
        let wait = if empty == 0 { pace.look } else { (pace.wait * 2u32.pow((empty - 1).min(8))).min(pace.rest) };
        tokio::time::sleep(wait).await;
    }
}

// ---- librespot -------------------------------------------------------------------

/// Downloads through the connection of the moment.
struct Librespot(Mutex<Session>);

/// Dropping a player waits for its thread, and that one may be waiting for the network:
/// it is done out of the way, so that neither the interface nor another song waits with it.
struct Aside(Option<Arc<Player>>);

impl Drop for Aside {
    fn drop(&mut self) {
        if let Some(player) = self.0.take() {
            // (without a thread to spare it is dropped right here)
            let _ = std::thread::Builder::new().name("player-drop".into()).spawn(move || drop(player));
        }
    }
}

/// Decoding a whole song takes all a core has for a second or two. The thread that does it
/// gives way to everything else, above all to the sound.
fn give_way() {
    #[cfg(target_os = "linux")]
    // SAFETY: a plain system call; on Linux 0 is the calling thread, not the whole process.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 10);
    }
}

impl Librespot {
    fn session(&self) -> Session {
        lock(&self.0).clone()
    }
}

impl Backend for Librespot {
    fn online(&self) -> bool {
        !lock(&self.0).is_invalid()
    }

    /// A player for this try alone, so nothing of the last one (a stuck read, an error it goes
    /// round and round on) is in the way. Full volume and no normalisation: the level is the mixer's.
    fn start(&self, uri: &SpotifyUri, sink: StoreSink) -> Running {
        let config = PlayerConfig { bitrate: Bitrate::Bitrate320, normalisation: false, gapless: false, ..Default::default() };
        let player = Player::new(config, self.session(), Box::new(NoOpVolume), move || {
            give_way();
            Box::new(sink)
        });
        let events = player.get_player_event_channel();
        player.load(uri.clone(), true, 0);
        Running { events, _player: Box::new(Aside(Some(player))) }
    }

    /// Asks Spotify for the song's description and for its key. The key goes through the connection
    /// that was made at sign-in, and that one can be gone without a word (the computer changed networks);
    /// librespot notices only after a minute or more, and until then no song would load. If the key does not
    /// come while the rest of Spotify answers, the session is closed, and the engine opens another at once.
    async fn examine(&self, uri: &SpotifyUri) -> Fault {
        let session = self.session();
        let ask = async {
            let item = match AudioItem::get_file(&session, uri.clone()).await {
                Ok(item) => item,
                Err(e) if e.error.is::<MetadataError>() || matches!(e.kind, ErrorKind::NotFound | ErrorKind::InvalidArgument | ErrorKind::PermissionDenied) => return Fault::Song,
                Err(_) => return Fault::Connection,
            };
            let (Some(file), Ok(id)) = (item.files.values().next(), SpotifyId::try_from(uri)) else { return Fault::Song };
            match session.audio_key().request(id, *file).await {
                Err(e) if matches!(e.error.downcast_ref(), Some(AudioKeyError::Timeout)) => {
                    session.shutdown();
                    Fault::Connection
                }
                _ => Fault::Song,
            }
        };
        tokio::time::timeout(Duration::from_secs(6), ask).await.unwrap_or(Fault::Connection)
    }
}

// ---- the deck --------------------------------------------------------------------

pub struct SpotifyDeck {
    account: Account,
    /// The state of the song on the deck (each song has its own, so a late word about the last one is lost).
    pub info: Arc<Info>,
    backend: Arc<Librespot>,
    store: Arc<PcmStore>,
    feed: Arc<Feed>,
    ring: RingTx,
    rt: Handle,
    feeder: Option<std::thread::JoinHandle<()>>,
    /// The song on the deck and its download.
    current: Option<(String, tokio::task::JoinHandle<()>)>,
}

impl Drop for SpotifyDeck {
    fn drop(&mut self) {
        self.feed.stop.store(true, Release);
        self.feed.bell.notify_all();
        // wait for the feeder (no time at all), so it cannot push a last chunk into a ring the next song now owns
        if let Some(h) = self.feeder.take() {
            let _ = h.join();
        }
        self.stop();
    }
}

impl SpotifyDeck {
    pub fn new(account: Account, ring: RingTx, rt: Handle) -> Self {
        let (store, feed) = (Arc::new(PcmStore::default()), Arc::new(Feed::default()));
        let feeder = {
            let (ring, store, feed) = (ring.clone(), store.clone(), feed.clone());
            std::thread::Builder::new().name("spotify-feed".into()).spawn(move || feeder(ring, store, feed)).expect("thread")
        };
        let backend = Arc::new(Librespot(Mutex::new(account.session.clone())));
        Self { account, info: Arc::default(), backend, store, feed, ring, rt, feeder: Some(feeder), current: None }
    }

    /// The account it plays through, while the connection holds.
    pub fn account(&self) -> Option<&Account> {
        self.online().then_some(&self.account)
    }

    /// The connection is up.
    pub fn online(&self) -> bool {
        self.backend.online()
    }

    /// Goes on through a new connection. The song that is on the deck stays, and if part
    /// of it was still missing, the download picks up from there.
    pub fn revive(&mut self, account: Account) {
        *lock(&self.backend.0) = account.session.clone();
        self.account = account;
    }

    /// Puts a song on the deck and starts bringing all of it into memory; reading begins at
    /// `start_ms`. When it is heard is the mixer's business.
    pub fn load(&mut self, uri: &str, duration_ms: u32, start_ms: u32) -> Result<(), String> {
        let parsed = SpotifyUri::from_uri(uri).map_err(|e| e.to_string())?;
        // the song that is already here, whole: nothing to ask Spotify for
        if !self.has_whole(uri) {
            self.halt();
            let song = self.store.reset((duration_ms as u64 * SOURCE_RATE as u64 / 1000) as usize);
            self.info = Arc::default();
            self.info.duration_secs.set(duration_ms as f32 / 1000.0);
            self.info.loaded.store(true, Relaxed);
            let job = fetch(self.backend.clone(), parsed, song, self.store.clone(), self.info.clone(), Pace::default());
            self.current = Some((uri.to_owned(), self.rt.spawn(job)));
        }
        self.go_to(start_ms, true);
        Ok(())
    }

    /// This very song is on the deck and all of it is in memory.
    pub fn has_whole(&self, uri: &str) -> bool {
        self.complete() && self.current.as_ref().is_some_and(|(u, _)| u == uri)
    }

    /// Goes to `ms`: read from RAM, nothing is asked of Spotify. Where the song has
    /// not arrived yet, reading waits for it.
    pub fn seek(&self, ms: u32) {
        self.go_to(ms, false);
    }

    fn go_to(&self, ms: u32, open: bool) {
        let mut turn = lock(&self.feed.turn);
        self.ring.reopen();
        turn.open |= open;
        turn.seek = Some(ms as u64 * SOURCE_RATE as u64 / 1000);
        self.feed.bell.notify_all();
    }

    /// The whole song is in memory: nothing about it depends on the network any more.
    pub fn complete(&self) -> bool {
        self.store.is_done()
    }

    fn halt(&mut self) {
        if let Some((_, job)) = self.current.take() {
            job.abort();
        }
    }

    /// Takes the song off and gives the memory back. When this returns, the deck's queue is free
    /// for another source.
    pub fn stop(&mut self) {
        *lock(&self.feed.turn) = Turn::default();
        self.halt();
        self.info = Arc::default();
        self.store.clear();
    }
}

pub async fn fetch_track(account: &Account, uri: &str) -> Result<Track, String> {
    let id = SpotifyUri::from_uri(uri).map_err(|e| e.to_string())?;
    let t = MetaTrack::get(&account.session, &id).await.map_err(|e| e.to_string())?;
    let artists: Vec<&str> = t.artists.iter().map(|a| a.name.as_str()).collect();
    Ok(Track::spotify(uri, &t.name, &artists, &t.album.name, t.duration.max(0) as u32))
}

/// The songs of a playlist (by link or URI) through librespot's session.
pub async fn fetch_playlist(account: &Account, input: &str) -> Result<(String, Vec<Track>), String> {
    let (kind, id) = link::parse(input).ok_or("this is not a Spotify link")?;
    if kind != link::Kind::Playlist {
        return Err("this is not a playlist".into());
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
    use klangfunk_core::ring::{RingRx, ring};

    struct Rig {
        store: Arc<PcmStore>,
        song: u64,
        feed: Arc<Feed>,
        ring: RingTx,
        rx: RingRx,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.feed.stop.store(true, Release);
            self.thread.take().unwrap().join().unwrap();
        }
    }

    fn start() -> Rig {
        let (tx, rx) = ring();
        let (store, feed) = (Arc::new(PcmStore::default()), Arc::new(Feed::default()));
        let song = store.reset(100_000);
        *feed.turn.lock().unwrap() = Turn { open: true, seek: Some(0) };
        let (r, s, f) = (tx.clone(), store.clone(), feed.clone());
        Rig { store, song, feed, ring: tx, rx, thread: Some(std::thread::spawn(move || feeder(r, s, f))) }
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
        let mut r = start();
        // the first second has arrived; the rest is still on its way
        let mut sink = r.store.sink(r.song).unwrap();
        sink.push(&vec![0.25f64; 2 * 44_100]);
        assert!(wait(|| r.rx.available() >= 44_100), "starts without waiting for the whole song");
        assert_eq!(r.rx.at(0, 0), 0.25);
        // a seek inside what is there is served from memory
        r.feed.turn.lock().unwrap().seek = Some(1000);
        assert!(wait(|| r.rx.position_frames() == 1000 && r.rx.available() == 43_100));
        r.rx.advance(43_100);
        std::thread::sleep(Duration::from_millis(20));
        assert!(r.rx.available() == 0 && !r.rx.finished(), "nothing left for now is not the end of the song");
        // the rest arrives and the song is over once it has all been read
        sink.push(&vec![0.5f64; 2 * 1000]);
        r.store.finish(r.song);
        assert!(wait(|| r.rx.available() == 1000 && r.rx.finished()), "the queue knows that these are the last");
        // back to the start: no longer over, and it ends again
        r.feed.turn.lock().unwrap().seek = Some(0);
        assert!(wait(|| r.rx.position_frames() == 0 && r.rx.available() == 45_100 && r.rx.finished()));
    }

    #[test]
    fn a_closed_turn_leaves_the_queue_to_another_source_at_once() {
        let mut r = start();
        r.store.sink(r.song).unwrap().push(&vec![0.1f64; 2 * 400_000]);
        assert!(wait(|| r.rx.available() > 100_000));
        r.feed.turn.lock().unwrap().open = false;
        // from here on not one more frame, though there is a lot more to give and room for it
        r.ring.flush(0);
        assert_eq!(r.rx.available(), 0);
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(3));
            assert_eq!(r.rx.available(), 0);
        }
        // and what the other source leaves behind is not heard when the turn comes back
        r.feed.turn.lock().unwrap().seek = Some(0);
        assert!(wait(|| r.feed.turn.lock().unwrap().seek.is_none()));
        r.ring.push(&[9.0; 200]);
        r.feed.turn.lock().unwrap().open = true;
        assert!(wait(|| r.rx.available() > 1000));
        assert_eq!((r.rx.position_frames(), r.rx.at(0, 0)), (0, 0.1));
    }
}

#[cfg(test)]
mod download_tests {
    use super::*;
    use std::{collections::VecDeque, sync::atomic::AtomicU32};
    use tokio::sync::mpsc;

    const URI: &str = "spotify:track:4uLU6hMCjMI75M1A2tKUQC";
    /// The made-up song: ten seconds, every sample different from the ones around it.
    const FRAMES: usize = 10 * SOURCE_RATE as usize;

    fn song() -> Vec<f64> {
        (0..FRAMES * 2).map(|i| (i % 9973) as f64 / 9973.0).collect()
    }

    /// What one try does.
    #[derive(Clone, Copy)]
    enum Act {
        /// Decodes up to this frame, then says the song ended.
        Until(usize),
        /// Decodes up to this frame, then says nothing more.
        Hang(usize),
        /// Decodes up to this frame, says the song ended, and goes on after a hole (librespot, after a failed read).
        Hole(usize),
        No,
    }

    struct Fake {
        acts: Mutex<VecDeque<Act>>,
        tries: AtomicU32,
        online: AtomicBool,
        fault: Fault,
    }

    impl Backend for Fake {
        fn online(&self) -> bool {
            self.online.load(Relaxed)
        }
        fn start(&self, uri: &SpotifyUri, mut sink: StoreSink) -> Running {
            self.tries.fetch_add(1, Relaxed);
            let act = self.acts.lock().unwrap().pop_front().unwrap_or(Act::Until(FRAMES));
            let (tx, events) = mpsc::unbounded_channel();
            let uri = uri.clone();
            let keep = tx.clone();
            std::thread::spawn(move || {
                let song = song();
                let upto = |sink: &mut StoreSink, from: usize, n: usize| song[from * 2..n * 2].chunks(2048).for_each(|c| sink.push(c));
                match act {
                    Act::Until(n) => {
                        upto(&mut sink, 0, n);
                        let _ = tx.send(PlayerEvent::EndOfTrack { play_request_id: 0, track_id: uri });
                    }
                    Act::Hole(n) => {
                        upto(&mut sink, 0, n);
                        let _ = tx.send(PlayerEvent::EndOfTrack { play_request_id: 0, track_id: uri });
                        std::thread::sleep(Duration::from_millis(60));
                        upto(&mut sink, n + 500, FRAMES);
                    }
                    Act::Hang(n) => upto(&mut sink, 0, n),
                    Act::No => {
                        let _ = tx.send(PlayerEvent::Unavailable { play_request_id: 0, track_id: uri });
                    }
                }
            });
            Running { events, _player: Box::new(keep) }
        }
        async fn examine(&self, _: &SpotifyUri) -> Fault {
            self.fault
        }
    }

    struct Rig {
        fake: Arc<Fake>,
        store: Arc<PcmStore>,
        info: Arc<Info>,
        job: tokio::task::JoinHandle<()>,
    }

    fn start(online: bool, fault: Fault, acts: &[Act]) -> Rig {
        let fake = Arc::new(Fake { acts: Mutex::new(acts.iter().copied().collect()), tries: AtomicU32::new(0), online: AtomicBool::new(online), fault });
        let (store, info) = (Arc::new(PcmStore::default()), Arc::new(Info::default()));
        let song = store.reset(FRAMES);
        info.duration_secs.set(10.0);
        info.loaded.store(true, Relaxed);
        let ms = Duration::from_millis;
        let pace = Pace { look: ms(5), silence: ms(100), wait: ms(5), rest: ms(20) };
        let job = tokio::spawn(fetch(fake.clone(), SpotifyUri::from_uri(URI).unwrap(), song, store.clone(), info.clone(), pace));
        Rig { fake, store, info, job }
    }

    impl Rig {
        async fn end(self) -> Self {
            let Rig { fake, store, info, job } = self;
            tokio::time::timeout(Duration::from_secs(20), job).await.expect("in time").unwrap();
            Rig { fake, store, info, job: tokio::spawn(async {}) }
        }
        fn is_the_song(&self) -> bool {
            let mut out = Vec::new();
            self.store.read(0, FRAMES * 2, &mut out);
            out == song().iter().map(|v| *v as f32).collect::<Vec<_>>()
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_song_that_comes_whole_takes_one_try() {
        let r = start(true, Fault::Song, &[]).end().await;
        assert!(r.store.is_done() && r.is_the_song());
        assert_eq!(r.fake.tries.load(Relaxed), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_download_that_is_cut_goes_on_where_it_stopped_without_a_hole() {
        let r = start(true, Fault::Connection, &[Act::Until(100_000), Act::No, Act::Until(40_000), Act::Hang(200_000), Act::Hole(300_000)]).end().await;
        assert_eq!(r.fake.tries.load(Relaxed), 6);
        assert_eq!(r.store.frames(), FRAMES as u64);
        assert!(r.store.is_done() && r.is_the_song(), "every frame, once, in its place");
        assert!(r.info.loaded.load(Relaxed) && !r.info.failed.load(Relaxed));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_song_shorter_than_spotify_says_ends_where_it_ends_twice() {
        let r = start(true, Fault::Song, &[Act::Until(200_000), Act::Until(200_000)]).end().await;
        assert!(r.store.is_done());
        assert_eq!((r.store.frames(), r.fake.tries.load(Relaxed)), (200_000, 2));
        assert!((r.info.duration_secs.get() - 200_000.0 / 44_100.0).abs() < 0.01, "and its length is put right");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_song_that_cannot_be_had_is_given_up_after_a_few_tries() {
        let r = start(true, Fault::Song, &[Act::No; 20]).end().await;
        assert_eq!(r.fake.tries.load(Relaxed), TRIES);
        assert!(r.info.failed.load(Relaxed) && !r.info.loaded.load(Relaxed) && !r.store.is_done());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn while_the_connection_is_at_fault_it_never_gives_up() {
        let r = start(true, Fault::Connection, &[Act::No; 15]).end().await;
        assert_eq!(r.fake.tries.load(Relaxed), 16);
        assert!(r.store.is_done() && !r.info.failed.load(Relaxed));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_waits_for_the_connection_and_goes_on_when_it_is_back() {
        let r = start(false, Fault::Connection, &[]);
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!((r.fake.tries.load(Relaxed), r.store.frames()), (0, 0), "nobody to ask");
        r.fake.online.store(true, Relaxed);
        let r = r.end().await;
        assert!(r.store.is_done() && r.is_the_song());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn letting_go_of_a_real_player_never_waits_for_it() {
        // a session that was never connected: the real player and loader, no Spotify
        let session = Session::new(Default::default(), None);
        let account = Account { session: session.clone(), username: "x".into() };
        let (tx, _rx) = klangfunk_core::ring::ring();
        let mut deck = SpotifyDeck::new(account, tx, Handle::current());
        for _ in 0..3 {
            deck.load(URI, 180_000, 0).unwrap();
            tokio::time::sleep(Duration::from_millis(150)).await;
            let t = std::time::Instant::now();
            deck.stop();
            assert!(t.elapsed() < Duration::from_millis(100), "stop took {:?}", t.elapsed());
        }
        deck.load(URI, 180_000, 0).unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
        let t = std::time::Instant::now();
        drop(deck);
        assert!(t.elapsed() < Duration::from_millis(100), "drop took {:?}", t.elapsed());
    }
}
