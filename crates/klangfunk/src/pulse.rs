//! Sound-server outputs on Linux. PipeWire (and PulseAudio) offer every card as a
//! "sink", but the ALSA devices `cpal` sees collapse into one default, so two
//! cards could not be told apart. This module lists the sinks by name and plays
//! to one of them, through the Pulse interface that PipeWire answers too (which
//! a Flatpak already has: `--socket=pulseaudio`).
//!
//! A sink is written in the settings as `pulse:<sink name>`. Elsewhere than Linux
//! the module is empty and no sink is ever offered.

pub const PREFIX: &str = "pulse:";

/// One output of the sound server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sink {
    /// The server's name for it (stable across reboots).
    pub name: String,
    /// What a person calls it: "Built-in Audio Analog Stereo".
    pub description: String,
    pub channels: usize,
}

#[cfg(target_os = "linux")]
pub use linux::{Playback, list_sinks};
#[cfg(not(target_os = "linux"))]
pub use other::{Playback, list_sinks};

#[cfg(target_os = "linux")]
mod linux {
    use super::Sink;
    use libpulse_binding as pa;
    use pa::{
        context::{Context, FlagSet, State},
        def::BufferAttr,
        mainloop::standard::{IterateResult, Mainloop},
        sample::{Format, Spec},
    };
    use std::{
        cell::RefCell,
        rc::Rc,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering::Relaxed},
        },
        thread::JoinHandle,
        time::{Duration, Instant},
    };

    /// The sinks the server has now. Empty when there is no server (or it does not answer in 2 s).
    pub fn list_sinks() -> Vec<Sink> {
        let deadline = Instant::now() + Duration::from_secs(2);
        let Some(mut ml) = Mainloop::new() else { return vec![] };
        let Some(mut ctx) = Context::new(&ml, "KlangFunk") else { return vec![] };
        if ctx.connect(None, FlagSet::NOFLAGS, None).is_err() {
            return vec![];
        }
        let mut spin = |ml: &mut Mainloop| -> bool {
            if Instant::now() > deadline {
                return false;
            }
            match ml.iterate(false) {
                IterateResult::Success(n) if n > 0 => {}
                IterateResult::Success(_) => std::thread::sleep(Duration::from_millis(2)),
                _ => return false,
            }
            true
        };
        loop {
            match ctx.get_state() {
                State::Ready => break,
                State::Failed | State::Terminated => return vec![],
                _ => {}
            }
            if !spin(&mut ml) {
                return vec![];
            }
        }
        let found: Rc<RefCell<(Vec<Sink>, bool)>> = Rc::default();
        let into = found.clone();
        let _op = ctx.introspect().get_sink_info_list(move |r| {
            use pa::callbacks::ListResult;
            let mut f = into.borrow_mut();
            match r {
                ListResult::Item(i) => f.0.push(Sink {
                    name: i.name.as_deref().unwrap_or_default().to_owned(),
                    description: i.description.as_deref().unwrap_or_default().to_owned(),
                    channels: i.sample_spec.channels as usize,
                }),
                ListResult::End | ListResult::Error => f.1 = true,
            }
        });
        while !found.borrow().1 {
            if !spin(&mut ml) {
                break;
            }
        }
        ctx.disconnect();
        let sinks = std::mem::take(&mut found.borrow_mut().0);
        sinks.into_iter().filter(|s| !s.name.is_empty()).collect()
    }

    /// A stream to one sink, run by its own thread: it asks `render` for audio whenever
    /// the sink has room, so the sink's own clock paces it. The stream is pinned to
    /// its sink (`DONT_MOVE`): if the sink goes away the stream ends, instead of the
    /// server quietly moving it to the speakers, and `lost` is set.
    pub struct Playback {
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl Playback {
        /// Opens `sink` for interleaved f32. Errors (no such sink, no server) come back
        /// at once; a sink that goes away later sets `lost`.
        pub fn start(sink: &str, name: &str, rate: u32, channels: u8, latency_ms: u32, lost: Arc<AtomicBool>, render: impl FnMut(&mut [f32]) + Send + 'static) -> Result<Self, String> {
            // PipeWire gives a stream that asks for a sink it does not have the *default* sink
            // (the speakers), so a missing sink has to be refused here, not left to the server
            if !list_sinks().iter().any(|s| s.name == sink) {
                return Err(format!("{sink} is not connected"));
            }
            let stop = Arc::new(AtomicBool::new(false));
            let (tell, hear) = std::sync::mpsc::channel::<Result<(), String>>();
            let (sink, name, flag) = (sink.to_owned(), name.to_owned(), stop.clone());
            let thread = std::thread::Builder::new()
                .name("klangfunk-pulse".into())
                .spawn(move || run(&sink, &name, rate, channels, latency_ms, &flag, &lost, render, tell))
                .map_err(|e| e.to_string())?;
            match hear.recv_timeout(Duration::from_secs(3)) {
                Ok(Ok(())) => Ok(Self { stop, thread: Some(thread) }),
                Ok(Err(e)) => {
                    let _ = thread.join();
                    Err(e)
                }
                Err(_) => {
                    stop.store(true, Relaxed);
                    Err("the sound server did not answer".into())
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn run(sink: &str, name: &str, rate: u32, channels: u8, latency_ms: u32, stop: &AtomicBool, lost: &AtomicBool, mut render: impl FnMut(&mut [f32]), tell: std::sync::mpsc::Sender<Result<(), String>>) {
        use pa::stream::{FlagSet as StreamFlags, SeekMode, State as StreamState, Stream};
        let fail = |m: String| {
            let _ = tell.send(Err(m));
        };
        let Some(mut ml) = Mainloop::new() else { return fail("no main loop".into()) };
        let Some(mut ctx) = Context::new(&ml, "KlangFunk") else { return fail("no context".into()) };
        if ctx.connect(None, FlagSet::NOFLAGS, None).is_err() {
            return fail("no sound server".into());
        }
        let step = |ml: &mut Mainloop| match ml.iterate(false) {
            IterateResult::Success(n) if n > 0 => true,
            IterateResult::Success(_) => {
                std::thread::sleep(Duration::from_millis(2));
                true
            }
            _ => false,
        };
        let started = Instant::now();
        loop {
            match ctx.get_state() {
                State::Ready => break,
                State::Failed | State::Terminated => return fail("no sound server".into()),
                _ => {}
            }
            if started.elapsed() > Duration::from_secs(2) || !step(&mut ml) {
                return fail("the sound server did not answer".into());
            }
        }
        let spec = Spec { format: Format::F32le, channels, rate };
        let frame_bytes = 4 * channels as u32;
        let attr = BufferAttr { maxlength: u32::MAX, tlength: rate * latency_ms / 1000 * frame_bytes, prebuf: u32::MAX, minreq: u32::MAX, fragsize: u32::MAX };
        let Some(mut stream) = Stream::new(&mut ctx, name, &spec, None) else { return fail("no stream".into()) };
        if let Err(e) = stream.connect_playback(Some(sink), Some(&attr), StreamFlags::DONT_MOVE | StreamFlags::ADJUST_LATENCY, None, None) {
            return fail(format!("{sink}: {e}"));
        }
        loop {
            match stream.get_state() {
                StreamState::Ready => break,
                StreamState::Failed | StreamState::Terminated => return fail(format!("{sink} is not available")),
                _ => {}
            }
            if started.elapsed() > Duration::from_secs(3) || !step(&mut ml) {
                return fail(format!("{sink} did not open"));
            }
        }
        let _ = tell.send(Ok(()));
        let chunk = ((rate / 100).max(64)) as usize; // about 10 ms a turn
        let mut buf = vec![0.0f32; chunk * channels as usize];
        let mut bytes = vec![0u8; buf.len() * 4];
        while !stop.load(Relaxed) {
            if !step(&mut ml) || stream.get_state() != StreamState::Ready {
                lost.store(true, Relaxed);
                break;
            }
            while stream.writable_size().unwrap_or(0) >= bytes.len() {
                render(&mut buf);
                for (b, s) in bytes.chunks_exact_mut(4).zip(&buf) {
                    b.copy_from_slice(&s.to_le_bytes());
                }
                if stream.write(&bytes, None, 0, SeekMode::Relative).is_err() {
                    lost.store(true, Relaxed);
                    return;
                }
            }
        }
        let _ = stream.disconnect();
    }

    impl Drop for Playback {
        fn drop(&mut self) {
            self.stop.store(true, Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod other {
    use super::Sink;
    use std::sync::{Arc, atomic::AtomicBool};

    pub fn list_sinks() -> Vec<Sink> {
        vec![]
    }

    pub struct Playback;

    impl Playback {
        pub fn start(_: &str, _: &str, _: u32, _: u8, _: u32, _: Arc<AtomicBool>, _: impl FnMut(&mut [f32]) + Send + 'static) -> Result<Self, String> {
            Err("sound-server outputs exist only on Linux".into())
        }
    }
}
