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

/// How an output is doing. It opens, and goes away, on a thread of its own: a sound server
/// that does not answer keeps nobody waiting, least of all the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Opening,
    Open,
    /// It did not open, or it was there and is gone.
    Failed(String),
}

#[cfg(target_os = "linux")]
pub use linux::{Playback, list_sinks};
#[cfg(not(target_os = "linux"))]
pub use other::{Playback, list_sinks};

#[cfg(target_os = "linux")]
mod linux {
    use super::{Phase, Sink};
    use libpulse_binding as pa;
    use pa::{
        context::{Context, FlagSet, State},
        def::BufferAttr,
        mainloop::standard::{IterateResult, Mainloop},
        sample::{Format, Spec},
        stream::{FlagSet as StreamFlags, SeekMode, State as StreamState, Stream},
    };
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        },
        thread::JoinHandle,
        time::{Duration, Instant},
    };

    /// How long the sound server may take to answer one question.
    const PATIENCE: Duration = Duration::from_secs(2);

    /// Turns the main loop until `done` says something. `None`: it took too long, the server is
    /// gone, or `stop` was set meanwhile.
    fn turn_until<T>(ml: &mut Mainloop, stop: &AtomicBool, mut done: impl FnMut() -> Option<T>) -> Option<T> {
        let deadline = Instant::now() + PATIENCE;
        loop {
            if let Some(r) = done() {
                return Some(r);
            }
            if stop.load(Relaxed) || Instant::now() > deadline || !turn(ml) {
                return None;
            }
        }
    }

    /// One turn of the main loop, with a short rest when there was nothing to do. `false`: the server is gone.
    fn turn(ml: &mut Mainloop) -> bool {
        match ml.iterate(false) {
            IterateResult::Success(0) => {
                std::thread::sleep(Duration::from_millis(2));
                true
            }
            IterateResult::Success(_) => true,
            _ => false,
        }
    }

    /// A connection to the server and the main loop it runs on. Never take the two apart: they go
    /// away in the order they are written here, and a connection that outlives its loop is a crash.
    struct Link {
        ctx: Context,
        ml: Mainloop,
    }

    /// Connects, ready to be asked. (It never starts a server of its own: while PipeWire restarts,
    /// that would put a PulseAudio in its place.)
    fn connect(server: Option<&str>, stop: &AtomicBool) -> Option<Link> {
        let ml = Mainloop::new()?;
        let mut l = Link { ctx: Context::new(&ml, "KlangFunk")?, ml };
        l.ctx.connect(server, FlagSet::NOAUTOSPAWN, None).ok()?;
        let up = turn_until(&mut l.ml, stop, || match l.ctx.get_state() {
            State::Ready => Some(true),
            State::Failed | State::Terminated => Some(false),
            _ => None,
        });
        (up == Some(true)).then_some(l)
    }

    fn sinks(l: &mut Link, stop: &AtomicBool) -> Vec<Sink> {
        let found: Rc<RefCell<(Vec<Sink>, bool)>> = Rc::default();
        let into = found.clone();
        let _op = l.ctx.introspect().get_sink_info_list(move |r| {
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
        turn_until(&mut l.ml, stop, || found.borrow().1.then_some(()));
        let sinks = std::mem::take(&mut found.borrow_mut().0);
        sinks.into_iter().filter(|s| !s.name.is_empty()).collect()
    }

    /// The sinks the server has now. Empty when there is no server (or it does not answer in 2 s).
    pub fn list_sinks() -> Vec<Sink> {
        let go = AtomicBool::new(false);
        let Some(mut l) = connect(None, &go) else { return vec![] };
        let found = sinks(&mut l, &go);
        l.ctx.disconnect();
        found
    }

    /// A stream to one sink, run by its own thread: it asks `render` for audio whenever
    /// the sink has room, so the sink's own clock paces it. The stream is pinned to
    /// its sink (`DONT_MOVE`): if the sink goes away the stream ends, instead of the
    /// server quietly moving it to the speakers, and `phase` says so.
    pub struct Playback {
        stop: Arc<AtomicBool>,
        phase: Arc<Mutex<Phase>>,
        gaps: Arc<AtomicU32>,
        thread: Option<JoinHandle<()>>,
    }

    impl Playback {
        /// Starts opening `sink` for interleaved f32 and returns at once. `latency_ms` is the
        /// delay it begins with; it grows by itself when the sound was cut.
        pub fn start(sink: &str, name: &str, rate: u32, channels: u8, latency_ms: u32, render: impl FnMut(&mut [f32]) + Send + 'static) -> Self {
            let (stop, phase, gaps) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(Phase::Opening)), Arc::new(AtomicU32::new(0)));
            let out = Out { sink: sink.to_owned(), name: name.to_owned(), rate, channels, latency_ms, stop: stop.clone(), phase: phase.clone(), gaps: gaps.clone() };
            let thread = std::thread::Builder::new().name("klangfunk-pulse".into()).spawn(move || {
                if let Err(why) = out.run(render) {
                    out.say(Phase::Failed(why));
                }
            });
            if let Err(e) = &thread {
                *phase.lock().unwrap_or_else(|e| e.into_inner()) = Phase::Failed(e.to_string());
            }
            Self { stop, phase, gaps, thread: thread.ok() }
        }

        pub fn phase(&self) -> Phase {
            self.phase.lock().unwrap_or_else(|e| e.into_inner()).clone()
        }

        /// How many times this output ran dry (each one was heard).
        pub fn gaps(&self) -> u32 {
            self.gaps.load(Relaxed)
        }
    }

    impl Drop for Playback {
        fn drop(&mut self) {
            self.stop.store(true, Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    /// The delay never grows past this (ms).
    const MAX_LATENCY: u32 = 150;

    struct Out {
        sink: String,
        name: String,
        rate: u32,
        channels: u8,
        latency_ms: u32,
        stop: Arc<AtomicBool>,
        phase: Arc<Mutex<Phase>>,
        gaps: Arc<AtomicU32>,
    }

    impl Out {
        fn say(&self, p: Phase) {
            *self.phase.lock().unwrap_or_else(|e| e.into_inner()) = p;
        }

        fn buffer(&self, latency_ms: u32) -> BufferAttr {
            BufferAttr { maxlength: u32::MAX, tlength: self.rate * latency_ms / 1000 * 4 * self.channels as u32, prebuf: u32::MAX, minreq: u32::MAX, fragsize: u32::MAX }
        }

        fn run(&self, mut render: impl FnMut(&mut [f32])) -> Result<(), String> {
            let sink = &self.sink;
            let mut l = connect(None, &self.stop).ok_or("the sound server does not answer")?;
            // PipeWire gives a stream that asks for a sink it does not have the *default* sink
            // (the speakers), so a missing sink has to be refused here, not left to the server
            if !sinks(&mut l, &self.stop).iter().any(|s| s.name == *sink) {
                return Err(format!("{sink} is not connected"));
            }
            let spec = Spec { format: Format::F32le, channels: self.channels, rate: self.rate };
            let mut stream = Stream::new(&mut l.ctx, &self.name, &spec, None).ok_or("no stream")?;
            let mut latency = self.latency_ms;
            stream.connect_playback(Some(sink), Some(&self.buffer(latency)), StreamFlags::DONT_MOVE | StreamFlags::ADJUST_LATENCY, None, None).map_err(|e| format!("{sink}: {e}"))?;
            let up = turn_until(&mut l.ml, &self.stop, || match stream.get_state() {
                StreamState::Ready => Some(true),
                StreamState::Failed | StreamState::Terminated => Some(false),
                _ => None,
            });
            match up {
                Some(true) => {}
                Some(false) => return Err(format!("{sink} is not available")),
                None => return Err(format!("{sink} did not open")),
            }
            let ran_dry = Rc::new(Cell::new(false));
            let flag = ran_dry.clone();
            stream.set_underflow_callback(Some(Box::new(move || flag.set(true))));
            self.say(Phase::Open);
            let mut buf = vec![0.0f32; (self.rate / 100).max(64) as usize * self.channels as usize]; // about 10 ms a turn
            let mut bytes = vec![0u8; buf.len() * 4];
            let mut grown = Instant::now();
            while !self.stop.load(Relaxed) {
                if !turn(&mut l.ml) || stream.get_state() != StreamState::Ready {
                    return Err(format!("{sink} went away"));
                }
                if ran_dry.replace(false) {
                    self.gaps.fetch_add(1, Relaxed);
                    // this computer needs more slack than that: one cut and a slightly longer delay, instead of cut after cut
                    if latency < MAX_LATENCY && grown.elapsed() > Duration::from_secs(1) {
                        latency = (latency * 3 / 2).min(MAX_LATENCY);
                        grown = Instant::now();
                        let _ = stream.set_buffer_attr(&self.buffer(latency), |_| {});
                    }
                }
                while stream.writable_size().unwrap_or(0) >= bytes.len() {
                    render(&mut buf);
                    for (b, s) in bytes.chunks_exact_mut(4).zip(&buf) {
                        b.copy_from_slice(&s.to_le_bytes());
                    }
                    stream.write(&bytes, None, 0, SeekMode::Relative).map_err(|e| format!("{sink}: {e}"))?;
                }
            }
            let _ = stream.disconnect();
            Ok(())
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_server_that_never_answers_is_given_up_in_two_seconds() {
            // it takes the call and says nothing, like a sound server that hangs
            let path = std::env::temp_dir().join(format!("klangfunk-mute-{}", std::process::id()));
            let _ = std::fs::remove_file(&path);
            let _mute = std::os::unix::net::UnixListener::bind(&path).unwrap();
            let server = format!("unix:{}", path.display());
            let start = Instant::now();
            assert!(connect(Some(&server), &AtomicBool::new(false)).is_none());
            assert!(start.elapsed() >= PATIENCE && start.elapsed() < PATIENCE * 2, "{:?}", start.elapsed());
            // and at once when the output is not wanted any more
            let start = Instant::now();
            assert!(connect(Some(&server), &AtomicBool::new(true)).is_none());
            assert!(start.elapsed() < PATIENCE / 4, "{:?}", start.elapsed());
            let _ = std::fs::remove_file(&path);
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod other {
    use super::{Phase, Sink};

    pub fn list_sinks() -> Vec<Sink> {
        vec![]
    }

    pub struct Playback;

    impl Playback {
        pub fn start(_: &str, _: &str, _: u32, _: u8, _: u32, _: impl FnMut(&mut [f32]) + Send + 'static) -> Self {
            Self
        }
        pub fn phase(&self) -> Phase {
            Phase::Failed("sound-server outputs exist only on Linux".into())
        }
        pub fn gaps(&self) -> u32 {
            0
        }
    }
}
