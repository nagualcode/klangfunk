//! Lists the sound outputs the way KlangFunk sees them, so a two-card setup can be
//! checked before a session.
//!
//!   cargo run --release -p klangfunk --example audio_probe
//!   cargo run --release -p klangfunk --example audio_probe -- "<master name>" "<headphone name>" [seconds] [audio file]
//!
//! With two names it opens both cards through the real engine path (the headphone
//! card fed by the queue), keeps them running and prints any stream error.
//! The decks are empty, so what is tested is that both streams open and keep running.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    println!("outputs (name, most f32 channels):");
    for o in klangfunk::engine::list_outputs() {
        println!("  {:<60} {} ch", o.name, o.max_channels);
    }
    let (Some(master), Some(phones)) = (args.first(), args.get(1)) else { return };
    let secs: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(10);
    let cfg = klangfunk::engine::AudioConfig {
        device: master.clone(),
        cue_device: phones.clone(),
        route: klangfunk_core::mixer::Route { cue: klangfunk_core::mixer::CueRoute::Device, ..Default::default() },
        ..Default::default()
    };
    let mut e = match klangfunk::engine::Engine::start(None, true, &cfg) {
        Ok(e) => e,
        Err(err) => return println!("engine failed: {err}"),
    };
    // a sound-server output opens on its own time
    for _ in 0..100 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        e.poll_outputs();
        if e.audio_error.is_some() || (e.sounding() && (e.cue_ready() || e.cue_error.is_some())) {
            break;
        }
    }
    if let Some(err) = &e.audio_error {
        return println!("master failed: {err}");
    }
    println!("master: {} ({} ch)", e.device_name, e.channels);
    match &e.cue_error {
        Some(err) => return println!("headphones failed: {err}"),
        None => println!("headphones: open (ready: {})", e.cue_ready()),
    }
    // an optional audio file: it plays on deck A, heard in the headphones only (cue on, deck down)
    if let Some(path) = args.get(3) {
        let t = klangfunk_library::Track::file(std::path::Path::new(path), "probe", &[], 0);
        match e.decks[0].load(&t) {
            Ok(()) => {
                let p = &e.decks[0].params;
                p.cue.store(true, std::sync::atomic::Ordering::Relaxed);
                p.play.store(true, std::sync::atomic::Ordering::Relaxed);
                e.mixer.crossfader.set(1.0); // away from deck A: nothing on the main mix
                println!("playing {path} in the headphones");
            }
            Err(err) => println!("could not load {path}: {err}"),
        }
    }
    // like the app: when the headphone output is down, look for it again every second
    let mut e = e;
    for sec in 0..secs {
        std::thread::sleep(std::time::Duration::from_secs(1));
        e.poll_outputs();
        if e.cue_wanted_but_down(&cfg) {
            e.retry_cue(&cfg);
            println!("t={sec}s headphones down; retry: {}", e.cue_error.clone().unwrap_or_else(|| "open again".into()));
        }
    }
    println!("done; any 'audio error' lines above are underruns or lost cards");
}
