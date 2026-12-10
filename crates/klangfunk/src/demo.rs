//! Made-up content for screenshots: no network, no sound card.

use crate::{
    accounts::Load,
    app::{App, View},
};
use klangfunk_library::Track;
use klangfunk_spotify::webapi::PlaylistRef;
use std::sync::atomic::Ordering::Relaxed;

const SONGS: [(&str, &str, &str, u32); 14] = [
    ("Águas de Março", "Elis Regina, Tom Jobim", "Elis & Tom", 180_000),
    ("Construção", "Chico Buarque", "Construção", 389_000),
    ("Space Oddity", "David Bowie", "Space Oddity", 315_000),
    ("Is This Love", "Bob Marley & The Wailers", "Kaya", 232_000),
    ("Come Together", "The Beatles", "Abbey Road", 259_000),
    ("Aquarela", "Toquinho", "Aquarela", 247_000),
    ("Fala", "Secos & Molhados", "Secos & Molhados", 130_000),
    ("Waterfall", "The Stone Roses", "The Stone Roses", 276_000),
    ("Atomic", "Blondie", "Eat to the Beat", 281_000),
    ("Disco Samba", "Marcos Valle", "Vento Sul", 204_000),
    ("Dança do Vento", "Jardim Sonoro", "Jardim", 211_000),
    ("Lua e Estrela", "Caetano Veloso", "Cores, Nomes", 195_000),
    ("Sunday Morning", "Maroon 5", "Songs About Jane", 244_000),
    ("Pra Não Dizer Que Não Falei das Flores", "Geraldo Vandré", "Das Flores", 262_000),
];

pub(crate) fn fill(app: &mut App) {
    app.accounts[0].demo = Some("Frederico".into());
    app.accounts[1].demo = Some("Ana".into());
    app.accounts[0].liked_total = 1204;
    let pl = |id: &str, name: &str, owner: &str, n| PlaylistRef { id: id.into(), name: name.into(), owner: owner.into(), tracks: n };
    app.accounts[0].playlists = Load::Ready(vec![pl("a1", "Sábado de manhã", "Frederico", 24), pl("a2", "Jardim", "Frederico", 58), pl("a3", "Bossa & Cia", "Frederico", 112)]);
    app.accounts[1].playlists = Load::Ready(vec![pl("b1", "Dançar na sala", "Ana", 41), pl("b2", "Anos 80", "Ana", 77)]);
    let tracks: Vec<Track> = SONGS.iter().enumerate().map(|(i, (t, a, al, d))| Track::spotify(&format!("spotify:track:demo{i:02}"), t, &[*a], al, *d)).collect();
    app.lists.insert("liked:0".into(), Load::Ready(tracks.clone()));
    for t in tracks.iter().step_by(2) {
        app.library.add_track(t.clone());
    }
    let p = app.library.create_playlist("Sunday set");
    for t in tracks.iter().take(4) {
        app.library.add_to_playlist(p, &t.id);
    }
    app.view = View::List { key: "liked:0".into(), title: "Frederico: liked songs".into() };
    app.settings.collapsed.clear();
    if let Ok(e) = &mut app.engine {
        e.demo_route(klangfunk_core::mixer::Route { master_pair: 0, cue: klangfunk_core::mixer::CueRoute::Pair(1) }, 4, "Scarlett 4i4 USB");
        e.decks[1].params.cue.store(true, Relaxed);
        e.decks[0].demo("Águas de Março", "Elis Regina, Tom Jobim", 180.0, 62.0);
        e.decks[1].demo("Disco Samba", "Marcos Valle", 204.0, 131.0);
        let (a, b) = (&e.decks[0].params, &e.decks[1].params);
        a.play.store(true, Relaxed);
        // a loop set on deck A (the audio thread publishes these; here they are set by hand)
        a.loop_a.store(180 * 44_100 / 3 - 44_100 * 20, Relaxed);
        a.loop_b.store(180 * 44_100 / 3 + 44_100 * 6, Relaxed);
        a.loop_on.store(true, Relaxed);
        b.rev.store(true, Relaxed);
        // a made-up spectrum on the main mix: a music-like slope with a hot low end
        for (i, band) in e.mixer.bands.iter().enumerate() {
            let x = i as f32;
            band.set(-14.0 - x * 0.9 + 6.0 * (x * 0.7).sin() + if i == 6 { 11.0 } else { 0.0 });
        }
        // deck A is signed in; deck B is not (its name must not show)
        e.decks[0].login = crate::engine::Login::Connected("frederico".into());
        a.volume.set(klangfunk_core::dsp::volume_fader_to_gain(0.72));
        a.pitch.set(0.032);
        a.bass_db.set(-7.0);
        a.treble_db.set(2.0);
        a.peak.set(0.62);
        b.pitch.set(-0.015);
        b.bass_db.set(2.0);
        b.treble_db.set(-60.0);
        b.trim_db.set(3.0);
        b.volume.set(0.82);
        b.peak.set(0.35);
        e.mixer.crossfader.set(-0.3);
        e.mixer.peak.set(0.55);
    }
}
