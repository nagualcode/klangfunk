//! librespot's `Sink`, which keeps the whole song in RAM.
//!
//! The player decodes as fast as the network lets it and the sink never blocks: the
//! audio goes into a [`PcmStore`]. A feeder (see `source.rs`) reads it from there into
//! the deck's queue, so seek, loop, reverse and the wheel ask nothing of Spotify. The
//! memory is given back when the deck is emptied.
//!
//! Each try at downloading a song has a sink of its own, and only the newest one
//! writes. It is given the song from its start and leaves out what is already here, so
//! a download that was cut goes on where it stopped: the store never goes back, and
//! what is playing from it is not disturbed.

use librespot_playback::{
    audio_backend::{Sink, SinkError, SinkResult},
    convert::Converter,
    decoder::AudioPacket,
};
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicBool, AtomicU64, Ordering::*},
};

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
struct Pcm {
    /// Interleaved stereo at 44.1 kHz.
    samples: Vec<f32>,
    /// Which song this is: who still works on the one before is not listened to.
    song: u64,
    /// The sink that may write.
    writer: u64,
}

/// The decoded song, as much of it as has arrived.
#[derive(Default)]
pub struct PcmStore {
    pcm: Mutex<Pcm>,
    /// How many frames are here (kept beside the lock: the interface asks every frame).
    frames: AtomicU64,
    done: AtomicBool,
}

impl PcmStore {
    /// Empties the store for a new song of about `frames` frames. Returns the song's
    /// number, which whoever brings it shows from then on.
    pub fn reset(&self, frames: usize) -> u64 {
        self.replace(Vec::with_capacity(frames * 2 + 8192))
    }

    /// Empties the store and gives the memory back.
    pub fn clear(&self) {
        self.replace(Vec::new());
    }

    fn replace(&self, samples: Vec<f32>) -> u64 {
        let (old, song) = {
            let mut p = lock(&self.pcm);
            p.song += 1;
            p.writer += 1;
            self.frames.store(0, Release);
            self.done.store(false, Release);
            (std::mem::replace(&mut p.samples, samples), p.song)
        };
        // tens of megabytes: given back with the lock already free
        drop(old);
        song
    }

    /// A sink for one more try at `song`: from now on only that one writes. `None` when
    /// another song has taken its place.
    pub fn sink(self: &Arc<Self>, song: u64) -> Option<StoreSink> {
        let mut p = lock(&self.pcm);
        if p.song != song {
            return None;
        }
        p.writer += 1;
        Some(StoreSink { store: self.clone(), id: p.writer, skip: p.samples.len(), decoded: Arc::default() })
    }

    /// Nothing more is taken from this sink. Returns how many frames it was given, also the ones it left out.
    pub fn close(&self, sink: &Given) -> u64 {
        let mut p = lock(&self.pcm);
        if p.writer == sink.id {
            p.writer += 1;
        }
        sink.decoded.load(Relaxed)
    }

    /// All of `song` is here.
    pub fn finish(&self, song: u64) {
        let p = lock(&self.pcm);
        if p.song == song {
            self.done.store(true, Release);
        }
    }

    /// The whole song is here: nothing about it depends on the network any more.
    pub fn is_done(&self) -> bool {
        self.done.load(Acquire)
    }

    pub fn frames(&self) -> u64 {
        self.frames.load(Acquire)
    }

    /// Copies up to `max` frames from frame `from` on; returns how many.
    pub fn read(&self, from: u64, max: usize, out: &mut Vec<f32>) -> usize {
        let p = lock(&self.pcm);
        let start = (from as usize).saturating_mul(2).min(p.samples.len());
        let end = start.saturating_add(max * 2).min(p.samples.len());
        out.clear();
        out.extend_from_slice(&p.samples[start..end]);
        (end - start) / 2
    }
}

pub struct StoreSink {
    store: Arc<PcmStore>,
    id: u64,
    /// Samples still to leave out: they are in the store from a try before.
    skip: usize,
    decoded: Arc<AtomicU64>,
}

/// How a sink that the player has taken is followed from outside.
pub struct Given {
    id: u64,
    decoded: Arc<AtomicU64>,
}

impl Given {
    pub fn frames(&self) -> u64 {
        self.decoded.load(Relaxed)
    }
}

impl StoreSink {
    pub fn given(&self) -> Given {
        Given { id: self.id, decoded: self.decoded.clone() }
    }

    pub fn push(&mut self, samples: &[f64]) {
        let mut p = lock(&self.store.pcm);
        if p.writer != self.id {
            return;
        }
        let old = self.skip.min(samples.len());
        self.skip -= old;
        p.samples.extend(samples[old..].iter().map(|s| *s as f32));
        self.store.frames.store(p.samples.len() as u64 / 2, Release);
        self.decoded.fetch_add(samples.len() as u64 / 2, Relaxed);
    }
}

impl Sink for StoreSink {
    fn write(&mut self, packet: AudioPacket, _: &mut Converter) -> SinkResult<()> {
        match packet {
            AudioPacket::Samples(s) => {
                self.push(&s);
                Ok(())
            }
            AudioPacket::Raw(_) => Err(SinkError::InvalidParams("passthrough is not supported".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_the_player_writes_and_reads_it_back_anywhere() {
        let s = Arc::new(PcmStore::default());
        let song = s.reset(0);
        s.sink(song).unwrap().push(&[0.5, -0.5, 0.25, -0.25, 0.1, -0.1]);
        assert_eq!(s.frames(), 3);
        let mut out = Vec::new();
        assert_eq!(s.read(1, 10, &mut out), 2);
        assert_eq!(out, vec![0.25, -0.25, 0.1, -0.1]);
        assert_eq!(s.read(3, 10, &mut out), 0, "past the end: nothing yet");
        assert_eq!(s.read(0, 1, &mut out), 1);
    }

    #[test]
    fn a_second_try_adds_only_what_was_missing_and_the_first_is_not_listened_to_any_more() {
        let s = Arc::new(PcmStore::default());
        let pcm: Vec<f64> = (0..20).map(|i| i as f64).collect();
        let song = s.reset(10);
        let mut first = s.sink(song).unwrap();
        first.push(&pcm[..7 * 2]);
        // cut: whatever this one still says comes after a hole
        assert_eq!(s.close(&first.given()), 7);
        first.push(&[99.0; 8]);
        assert_eq!((s.frames(), first.given().frames()), (7, 7));
        // the second is given the song from its start, in packets of another size
        let mut second = s.sink(song).unwrap();
        for c in pcm.chunks(6) {
            second.push(c);
            assert!(s.frames() >= 7, "the store never goes back");
        }
        first.push(&[99.0; 8]);
        let mut out = Vec::new();
        assert_eq!(s.read(0, 100, &mut out), 10);
        assert_eq!(out, pcm.iter().map(|v| *v as f32).collect::<Vec<_>>());
        assert_eq!(s.close(&second.given()), 10);
        assert!(!s.is_done());
        s.finish(song);
        assert!(s.is_done());
    }

    #[test]
    fn a_new_song_forgets_the_old_one_and_whoever_still_works_on_it() {
        let s = Arc::new(PcmStore::default());
        let old = s.reset(10);
        let mut late = s.sink(old).unwrap();
        late.push(&[1.0; 100]);
        s.finish(old);
        let new = s.reset(10);
        assert!(s.frames() == 0 && !s.is_done());
        let mut sink = s.sink(new).unwrap();
        // the old song's player and its download speak too late
        late.push(&[1.0; 100]);
        s.close(&late.given());
        s.finish(old);
        assert!(s.sink(old).is_none(), "and may not take the new song's place");
        assert!(s.frames() == 0 && !s.is_done());
        sink.push(&[0.5; 4]);
        assert_eq!(s.frames(), 2, "the new song's own sink still writes");
    }

    #[test]
    fn clear_gives_the_memory_back() {
        let s = Arc::new(PcmStore::default());
        let song = s.reset(44_100 * 240);
        let mut sink = s.sink(song).unwrap();
        sink.push(&[0.0; 10]);
        s.clear();
        assert_eq!(s.frames(), 0);
        assert!(lock(&s.pcm).samples.capacity() == 0);
        sink.push(&[0.0; 10]);
        assert_eq!(s.frames(), 0, "a late packet after the clear is dropped");
    }
}
