//! O `Sink` do librespot que escreve no anel do deck.
//!
//! O player chama `write` na própria thread; bloquear quando o anel está
//! cheio é a contrapressão normal (como numa placa de som). O problema é que
//! um deck pausado nunca esvazia o anel e a thread do player, presa no
//! `write`, não atenderia um seek. Por isso o controle levanta `cancel` antes
//! de pausar o player: o `write` solta o pacote e volta. `start` (que o player
//! chama ao retomar, depois de `stop`) esvazia o anel na posição pedida: tudo
//! o que estava lá é do trecho antigo, e nada novo foi escrito ainda.

use klangfunk_core::{SOURCE_RATE, ring::RingTx};
use librespot_playback::{
    audio_backend::{Sink, SinkError, SinkResult},
    convert::Converter,
    decoder::AudioPacket,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering::*},
    },
    thread,
    time::Duration,
};

/// Combinado entre o controle (interface) e o sink (thread do player).
#[derive(Default)]
pub struct SinkCtl {
    /// Solta o que estiver bloqueado no `write` (e o que chegar até o `start`).
    pub cancel: AtomicBool,
    /// Posição da faixa, em ms, onde a próxima reprodução começa.
    pub start_ms: AtomicU32,
}

pub struct RingSink {
    tx: RingTx,
    ctl: Arc<SinkCtl>,
}

impl RingSink {
    pub fn new(tx: RingTx, ctl: Arc<SinkCtl>) -> Self {
        Self { tx, ctl }
    }

    /// Converte f64 → f32 e empurra tudo, esperando espaço. `false` se cancelado.
    fn push_all(&mut self, samples: &[f64]) -> bool {
        let mut buf = [0f32; 4096];
        for chunk in samples.chunks(buf.len()) {
            for (o, s) in buf.iter_mut().zip(chunk) {
                *o = *s as f32;
            }
            let mut rest = &buf[..chunk.len()];
            while !rest.is_empty() {
                if self.ctl.cancel.load(Acquire) {
                    return false;
                }
                let n = self.tx.push(rest);
                rest = &rest[n * 2..];
                if n == 0 {
                    thread::sleep(Duration::from_millis(3));
                }
            }
        }
        true
    }
}

impl Sink for RingSink {
    fn start(&mut self) -> SinkResult<()> {
        let ms = self.ctl.start_ms.load(Acquire) as u64;
        self.tx.flush(ms * SOURCE_RATE as u64 / 1000);
        self.ctl.cancel.store(false, Release);
        Ok(())
    }

    fn write(&mut self, packet: AudioPacket, _: &mut Converter) -> SinkResult<()> {
        match packet {
            AudioPacket::Samples(s) => {
                self.push_all(&s);
                Ok(())
            }
            AudioPacket::Raw(_) => Err(SinkError::InvalidParams("passthrough não é suportado".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use klangfunk_core::ring::ring;

    fn sink() -> (RingSink, klangfunk_core::ring::RingRx, Arc<SinkCtl>) {
        let (tx, rx) = ring();
        let ctl = Arc::new(SinkCtl::default());
        (RingSink::new(tx, ctl.clone()), rx, ctl)
    }

    #[test]
    fn converts_and_pushes_interleaved_samples() {
        let (mut s, mut rx, _) = sink();
        assert!(s.push_all(&[0.5, -0.5, 0.25, -0.25]));
        assert_eq!(rx.available(), 2);
        assert_eq!((rx.at(0, 0), rx.at(0, 1)), (0.5, -0.5));
        assert_eq!((rx.at(1, 0), rx.at(1, 1)), (0.25, -0.25));
    }

    #[test]
    fn start_flushes_old_audio_and_sets_position() {
        let (mut s, mut rx, ctl) = sink();
        s.push_all(&vec![0.1; 2000]);
        ctl.start_ms.store(30_000, Release);
        ctl.cancel.store(true, Release);
        s.start().unwrap();
        assert!(!ctl.cancel.load(Acquire));
        s.push_all(&[0.9, 0.9]);
        assert_eq!(rx.available(), 1);
        assert_eq!(rx.at(0, 0), 0.9);
        assert_eq!(rx.position_frames(), 30 * SOURCE_RATE as u64);
    }

    #[test]
    fn cancel_frees_a_write_blocked_on_a_full_ring() {
        let (mut s, _rx, ctl) = sink();
        let h = thread::spawn(move || s.push_all(&vec![0.0; 2 * (1 << 17) + 2000])); // passa do anel
        thread::sleep(Duration::from_millis(80));
        assert!(!h.is_finished(), "devia estar bloqueado");
        ctl.cancel.store(true, Release);
        assert!(!h.join().unwrap());
    }
}
