//! Anel de PCM estéreo, um produtor e um consumidor, sem travas.
//!
//! Índices em quadros (um quadro = L+R). O seek não pode esvaziar o anel pelo
//! lado do produtor, então ele publica `flush_to` (o índice de escrita antes
//! do novo trecho) e sobe `epoch`; o consumidor, ao ver a época mudar, pula a
//! leitura para `flush_to`. Tudo o que o produtor escreve depois é novo.

use crate::wave::Wave;
use std::sync::{
    Arc,
    atomic::{AtomicU32, AtomicU64, Ordering::*},
};

const FRAMES: usize = 1 << 17; // ~3 s a 44,1 kHz
const MASK: usize = FRAMES - 1;

struct Shared {
    data: Box<[AtomicU32]>, // f32 em bits, 2 por quadro
    write: AtomicU64,
    read: AtomicU64,
    flush_to: AtomicU64,
    epoch: AtomicU64,
    /// Posição da faixa, em quadros, no índice `flush_to`.
    base: AtomicU64,
    /// Waveform preview of the song going through.
    wave: Arc<Wave>,
}

/// Clonável para que um deck troque de fonte (arquivo ↔ Spotify), mas só uma
/// fonte escreve por vez: quem assume faz `flush` antes do primeiro `push`.
#[derive(Clone)]
pub struct RingTx(Arc<Shared>);
pub struct RingRx {
    s: Arc<Shared>,
    seen: u64,
}

pub fn ring() -> (RingTx, RingRx) {
    let s = Arc::new(Shared {
        data: (0..FRAMES * 2).map(|_| AtomicU32::new(0)).collect(),
        write: 0.into(),
        read: 0.into(),
        flush_to: 0.into(),
        epoch: 0.into(),
        base: 0.into(),
        wave: Arc::new(Wave::default()),
    });
    (RingTx(s.clone()), RingRx { s, seen: 0 })
}

impl RingTx {
    /// The waveform the sources fill and the interface draws.
    pub fn wave(&self) -> Arc<Wave> {
        self.0.wave.clone()
    }
    /// Quadros que cabem agora.
    pub fn free(&self) -> usize {
        // Depois de um flush o consumidor vai pular para `flush_to`, então o
        // que está antes dele já é espaço livre, mesmo que ele ainda não tenha
        // sincronizado (deck parado, por exemplo).
        let from = self.0.read.load(Acquire).max(self.0.flush_to.load(Relaxed));
        FRAMES - (self.0.write.load(Relaxed) - from) as usize
    }
    /// Empurra quadros intercalados; devolve quantos coube.
    pub fn push(&self, interleaved: &[f32]) -> usize {
        let n = (interleaved.len() / 2).min(self.free());
        let w = self.0.write.load(Relaxed);
        for i in 0..n {
            let at = ((w as usize + i) & MASK) * 2;
            self.0.data[at].store(interleaved[2 * i].to_bits(), Relaxed);
            self.0.data[at + 1].store(interleaved[2 * i + 1].to_bits(), Relaxed);
        }
        // the song's frame index of what was just written, for the waveform
        let start = self.0.base.load(Relaxed) + w.saturating_sub(self.0.flush_to.load(Relaxed));
        self.0.wave.add(self.0.wave.generation(), start, &interleaved[..n * 2]);
        self.0.write.store(w + n as u64, Release);
        n
    }
    /// Descarta o que está no anel; o próximo quadro empurrado é o da
    /// posição `track_frames` da faixa.
    pub fn flush(&self, track_frames: u64) {
        self.0.base.store(track_frames, Relaxed);
        self.0.flush_to.store(self.0.write.load(Relaxed), Relaxed);
        self.0.epoch.fetch_add(1, Release);
    }
}

impl RingRx {
    fn sync(&mut self) {
        let e = self.s.epoch.load(Acquire);
        if e != self.seen {
            self.seen = e;
            let f = self.s.flush_to.load(Relaxed);
            if self.s.read.load(Relaxed) < f {
                self.s.read.store(f, Release);
            }
        }
    }
    /// Quadros prontos para ler (já com seek aplicado).
    pub fn available(&mut self) -> usize {
        self.sync();
        (self.s.write.load(Acquire) - self.s.read.load(Relaxed)) as usize
    }
    /// Amostra do quadro `read + k`, canal `ch`.
    #[inline]
    pub fn at(&self, k: usize, ch: usize) -> f32 {
        let i = ((self.s.read.load(Relaxed) as usize + k) & MASK) * 2 + ch;
        f32::from_bits(self.s.data[i].load(Relaxed))
    }
    /// Avança a leitura em `n` quadros (libera espaço ao produtor).
    pub fn advance(&mut self, n: usize) {
        self.s.read.fetch_add(n as u64, Release);
    }
    /// Posição atual da faixa, em quadros.
    pub fn position_frames(&self) -> u64 {
        self.s.base.load(Relaxed) + self.s.read.load(Relaxed).saturating_sub(self.s.flush_to.load(Relaxed))
    }
}

/// Visão só-leitura da posição, para a interface.
#[derive(Clone)]
pub struct Position(Arc<Shared>);
impl RingRx {
    pub fn position(&self) -> Position {
        Position(self.s.clone())
    }
}
impl Position {
    pub fn frames(&self) -> u64 {
        self.0.base.load(Relaxed) + self.0.read.load(Relaxed).saturating_sub(self.0.flush_to.load(Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_read_and_wrap() {
        let (tx, mut rx) = ring();
        let chunk: Vec<f32> = (0..2000).map(|i| i as f32).collect();
        for _ in 0..200 {
            assert_eq!(tx.push(&chunk), 1000);
            assert_eq!(rx.available(), 1000);
            assert_eq!(rx.at(999, 0), 1998.0);
            assert_eq!(rx.at(999, 1), 1999.0);
            rx.advance(1000);
        }
    }

    #[test]
    fn flush_frees_space_before_the_consumer_syncs() {
        let (tx, mut rx) = ring();
        tx.push(&vec![1.0; FRAMES * 2]);
        assert_eq!(tx.free(), 0);
        tx.flush(0);
        assert_eq!(tx.free(), FRAMES);
        assert_eq!(tx.push(&[3.0, 3.0]), 1);
        assert_eq!(rx.available(), 1);
        assert_eq!(rx.at(0, 0), 3.0);
    }

    #[test]
    fn full_ring_refuses() {
        let (tx, _rx) = ring();
        let big = vec![0.0; FRAMES * 2 + 100];
        assert_eq!(tx.push(&big), FRAMES);
        assert_eq!(tx.free(), 0);
        assert_eq!(tx.push(&[0.0, 0.0]), 0);
    }

    #[test]
    fn flush_drops_old_keeps_new_and_sets_position() {
        let (tx, mut rx) = ring();
        tx.push(&vec![1.0; 2000]); // 1000 quadros velhos
        rx.advance(100);
        tx.flush(44_100 * 30);
        tx.push(&vec![2.0; 200]); // 100 quadros novos
        assert_eq!(rx.available(), 100);
        assert_eq!(rx.at(0, 0), 2.0);
        assert_eq!(rx.position_frames(), 44_100 * 30);
        rx.advance(50);
        assert_eq!(rx.position_frames(), 44_100 * 30 + 50);
    }
}
