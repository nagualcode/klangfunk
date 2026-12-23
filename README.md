# KlangFunk

Two decks, one crossfader, and your Spotify. 

![KlangFunk](docs/screenshot.png)

## What it does

- **Two decks** with pitch, bass and treble, loops, reverse, a headphone cue and a crossfader with five curves.
- **Plays Spotify songs and local files** side by side. Spotify songs come down into memory as soon as you load them, so scratching, looping and jumping around never wait for the network, and a dropped connection does not cut the song.
- **Preview in the headphones** before it goes anywhere near the speakers.
- **Search** songs, albums and artists, or paste a playlist link.
- **MIDI controllers**: teach it any knob, fader or button with MIDI learn (jog wheels, combinations and lights included). It was grown around the Hercules DJControl Starlight and Compact.
- **Small things that matter**: an empty deck's jog wheel scrolls the song list, its load button blinks until there is a song and PLAY loads the selected one, a small dot on the disc tells you if the song is all in memory, and a quiet line shows how hard the audio is working.



## Good to know

You need a Spotify **Premium** account 

- It plays through [librespot](https://github.com/librespot-org/librespot), which is not an official Spotify client. This is a personal project and has nothing to do with Spotify. Keep to their terms and use it for your own listening.
- The design notes (why the circle and the square, why the paper colour) are in `docs/DESIGN.md`; the audio decisions are in `docs/AUDIO.md`.

## Hack on it

```sh
cargo test
```

The code is a small workspace: `klangfunk-core` (the mixer and the audio), `klangfunk-spotify` (login, search, streaming), `klangfunk-library` (your songs and playlists) and `klangfunk` (the app). There is also an LED probe for controllers: `cargo run --example led_probe -- "DJControl Compact"`.

MIT licensed.
