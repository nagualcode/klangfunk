//! O `Sink` do librespot que guarda a faixa inteira na RAM.
//!
//! O player decodifica o mais rápido que a rede deixa e o sink nunca bloqueia: o
//! áudio vai para um [`PcmStore`]. Um alimentador (veja `source.rs`) lê dali para o
//! anel do deck, e por isso seek, loop, reverse e jog não pedem nada ao Spotify
//! depois que a faixa foi baixada. A memória é liberada quando o deck é esvaziado.
//!
//! O player é sempre pausado antes de uma nova carga; `start` (que ele chama ao
//! começar a tocar) esvazia o depósito, então nada da faixa antiga sobra.

use librespot_playback::{
    audio_backend::{Sink, SinkError, SinkResult},
    convert::Converter,
    decoder::AudioPacket,
};
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicBool, AtomicU64, Ordering::*},
};

/// A faixa decodificada (estéreo intercalado, 44,1 kHz) que chegou até agora.
#[derive(Default)]
pub struct PcmStore {
    data: Mutex<Vec<f32>>,
    done: AtomicBool,
    /// Depois de `clear` ninguém escreve até a próxima carga (um pacote atrasado do player não pode voltar).
    closed: AtomicBool,
    /// Sobe a cada esvaziamento; o alimentador recomeça o anel quando muda.
    generation: AtomicU64,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl PcmStore {
    /// Esvazia o depósito para uma faixa nova de cerca de `frames` quadros.
    pub fn reset(&self, frames: usize) {
        let mut d = lock(&self.data);
        *d = Vec::with_capacity(frames * 2 + 8192);
        self.closed.store(false, Release);
        self.done.store(false, Release);
        self.generation.fetch_add(1, Release);
    }

    /// Esvazia mas guarda a memória já reservada (o player começou a tocar).
    pub fn rewind(&self) {
        lock(&self.data).clear();
        self.closed.store(false, Release);
        self.done.store(false, Release);
        self.generation.fetch_add(1, Release);
    }

    /// Esvazia e devolve a memória.
    pub fn clear(&self) {
        self.closed.store(true, Release);
        *lock(&self.data) = Vec::new();
        self.done.store(false, Release);
        self.generation.fetch_add(1, Release);
    }

    pub fn push(&self, samples: &[f64]) {
        if self.closed.load(Acquire) {
            return;
        }
        lock(&self.data).extend(samples.iter().map(|s| *s as f32));
    }

    /// A faixa inteira já chegou.
    pub fn finish(&self) {
        self.done.store(true, Release);
    }

    pub fn is_done(&self) -> bool {
        self.done.load(Acquire)
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Acquire)
    }

    pub fn frames(&self) -> u64 {
        (lock(&self.data).len() / 2) as u64
    }

    /// Copia até `max` quadros a partir de `from`; devolve quantos.
    pub fn read(&self, from: u64, max: usize, out: &mut Vec<f32>) -> usize {
        let d = lock(&self.data);
        let start = (from as usize).saturating_mul(2).min(d.len());
        let end = start.saturating_add(max * 2).min(d.len());
        out.clear();
        out.extend_from_slice(&d[start..end]);
        (end - start) / 2
    }
}

pub struct StoreSink {
    store: Arc<PcmStore>,
}

impl StoreSink {
    pub fn new(store: Arc<PcmStore>) -> Self {
        Self { store }
    }
}

impl Sink for StoreSink {
    fn start(&mut self) -> SinkResult<()> {
        self.store.rewind();
        Ok(())
    }

    fn write(&mut self, packet: AudioPacket, _: &mut Converter) -> SinkResult<()> {
        match packet {
            AudioPacket::Samples(s) => {
                self.store.push(&s);
                Ok(())
            }
            AudioPacket::Raw(_) => Err(SinkError::InvalidParams("passthrough não é suportado".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_the_player_writes_and_reads_it_back_anywhere() {
        let s = Arc::new(PcmStore::default());
        let mut sink = StoreSink::new(s.clone());
        sink.start().unwrap();
        s.push(&[0.5, -0.5, 0.25, -0.25, 0.1, -0.1]);
        assert_eq!(s.frames(), 3);
        let mut out = Vec::new();
        assert_eq!(s.read(1, 10, &mut out), 2);
        assert_eq!(out, vec![0.25, -0.25, 0.1, -0.1]);
        assert_eq!(s.read(3, 10, &mut out), 0, "past the end: nothing yet");
        assert_eq!(s.read(0, 1, &mut out), 1);
    }

    #[test]
    fn a_new_start_forgets_the_old_song() {
        let s = Arc::new(PcmStore::default());
        let mut sink = StoreSink::new(s.clone());
        sink.start().unwrap();
        s.push(&[1.0; 100]);
        s.finish();
        let g = s.generation();
        sink.start().unwrap();
        assert_eq!(s.frames(), 0);
        assert!(!s.is_done() && s.generation() > g);
    }

    #[test]
    fn clear_gives_the_memory_back() {
        let s = PcmStore::default();
        s.reset(44_100 * 240);
        s.push(&[0.0; 10]);
        s.clear();
        assert_eq!(s.frames(), 0);
        assert!(lock(&s.data).capacity() == 0);
        s.push(&[0.0; 10]);
        assert_eq!(s.frames(), 0, "a late packet after the clear is dropped");
        s.rewind();
        s.push(&[0.0; 10]);
        assert_eq!(s.frames(), 5, "the next load opens it again");
    }
}
