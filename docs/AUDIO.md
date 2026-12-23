# Audio engine: decisions

## Two sound cards (main mix on one, headphones on another)

**Shape.** The main card's callback drives the mixer. It also pushes the cue bus
(pre-fader, per deck) into a lock-free queue at 44.1 kHz. The headphone card has
its own stream whose callback runs `klangfunk-core::cue_reader::CueReader`: it reads the
queue at the card's own rate. Same idea as Mixxx (a clock-reference device plus
FIFOs for the others); the difference is in how the drift is absorbed.

**Why the clocks must be handled.** Two cards have separate crystals, tens of
ppm apart. Left alone the queue fills or drains; at 44 ppm each way and a 23 ms
buffer Mixxx's developers estimate a dropout every ~26 s.

**What Mixxx does** (read in `src/soundio/sounddeviceportaudio.cpp`,
`callbackProcessDrift`): a FIFO of 3 blocks; when it runs low it duplicates one
frame, when it runs high it drops one; it waits for 3 such events in a row
before acting (to tell jitter from drift); when the engine is late it sleeps
inside the audio callback. Modes trade delay for safety (long / short / none).

**What we do instead, and why:**

| Choice | Why |
|---|---|
| Hold the queue fill by trimming playback speed, at most ±0.5% | Continuous and inaudible-by-design; no repeated or dropped frames, no sleeping in a real-time callback. Real drift is ~0.01%, so the authority is 50× what is needed. |
| Low-pass the fill estimate (τ = 0.5 s) | One callback sees the queue right after the master pushed a block, the next right before: the raw value is a sawtooth. Followed directly, it would wobble the pitch. |
| Catmull-Rom (cubic) interpolation, not linear | A 44.1 kHz queue on a 48 kHz card is a real resample. Linear dulls the highs and folds some back. |
| Short, selectable delay: Short 20 / Normal 40 (default) / Safe 80 ms | The previous fixed 60 ms was too long to beat-match by ear. The menu offers the same trade as Mixxx's three modes. |
| The delay grows ×1.25 after each underrun (cap 250 ms) | A machine or card that needs more ends up safe without a trip to the menu. The cost is one small glitch, not a stuck setting. |
| The target is never below two device buffers | A big device buffer cannot be served by a tiny target. |

**Verified** (`cargo test -p klangfunk-core cue_reader`, a simulation with two clocks):
10 simulated minutes at ±100 ppm, both directions (queue filling, queue
draining), 44.1 → 44.1 kHz and 44.1 → 48 kHz: zero underruns, the queue stays
between 500 and 4000 frames, and a 440 Hz sine comes out without a step larger
than a clean sine has. With the trim switched off, three of those tests fail,
so they do detect the problem. A target too short for the master's block size
raises itself and stops failing.

**Not verified.** Real cards (USB, built-in, PipeWire/ALSA), real jitter, and
how it sounds. On Linux under PipeWire, PipeWire may resample a device itself
(a PipeWire issue shows resync stutter with Mixxx over JACK and two clocks): if
the trim and PipeWire fight, the symptom would be slow pitch wandering on the
phones. Needs a real two-card session of ~30 minutes.

## Two cards on Linux (PipeWire / PulseAudio)

`cpal` reaches Linux sound through ALSA, where every card that the sound server
is using is hidden and only `default`, `pipewire` and `pulse` remain: three
names for one output. So the app also asks the server for its **sinks**
(`src/pulse.rs`, `libpulse`; PipeWire answers the same interface) and offers each
one by its description. A sink is saved as `pulse:<sink name>`, which survives
reboots. It works inside Flatpak with the `--socket=pulseaudio` it already has.

**How Mixxx does it** (read in `src/soundio/pipewireenumerator.cpp`, December 2026):
PortAudio by default, and an optional native PipeWire backend that creates one
filter node with a port per output and *links* it to the chosen sinks; the
graph's single clock means it needs no drift handling there. We keep our own
design (one stream per card, queue and speed trim) because it works the same
on macOS and on any sound server, and it is already tested.

| Choice | Why |
|---|---|
| One thread per sound-server output, writing when the sink has room | The sink's clock paces it; the headphone queue and its trim (above) absorb the difference between cards |
| Stream pinned to its sink (`DONT_MOVE`) | Without it the server moves the stream to the default sink when its sink disappears: the headphones would play on the speakers |
| Refuse a sink that is not in the list before opening | PipeWire gives a stream that asks for a missing sink the *default* sink, so a retry would put the headphones on the speakers |
| The headphone output retries on its own every 2 s (`Engine::retry_cue`) | The main mix is not touched: no glitch for the room while a USB card is being plugged in |
| Outputs open, and go away, on their own threads (`Playback::phase`) | A sound server that hangs takes seconds to be given up. The window used to wait for that, again and again |
| The mixer gets its end of the headphone queue only when the headphones are open | Filled before anybody reads it, the queue would put the headphones seconds behind the room |
| The main mix starts with 40 ms and asks for half as much again after each cut (up to 150 ms) | A computer that needs more slack has one cut, or two, and not one every few minutes all night |
| A `cpal` stream is taken for lost after 50 errors in a row with no audio asked for in between | On Linux `cpal` never says "device not available": a card that is gone is the same error over and over, as fast as a thread can run |
| A sound-server output is stereo, at 48 kHz | The server converts to the card's own rate |

**Verified** (`cargo run --example audio_probe -- default pulse:<sink> 20 file.wav`,
with a virtual PipeWire sink as the second card): the main mix on the default
sink and the headphones on the other at once; a tone played in the headphones
arrives at the other sink at the expected level (peak 0.184 = a 0.366 tone at
the headphone gain, -6 dB); with the sink removed there is no headphone stream
anywhere (nothing on the speakers), the retry reports "not connected" every
second, and when the sink returns the sound resumes by itself.

**Not verified.** Two real, different cards (USB interface plus the built-in
one): this machine has one. Long-run drift between two real clocks on PipeWire
(see above). The Flatpak build.

## Loop and reverse

- Each deck keeps 47 s of what it consumed (`HIST`). A loop plays from that
  history while the ring waits, so it is sample-accurate and works for Spotify
  streams, which cannot seek back cheaply. Leaving the loop resumes right after B.
- REV is a *slip* reverse: the history plays backward while the ring keeps
  running, so releasing REV jumps to where the song would have been.
- A seek is a position discontinuity: it clears the history and the loop.
- "Song" (loop the whole song) is handled by the UI thread: at the end it seeks
  to 0.

## MIDI

Messages are applied on the MIDI thread straight to the deck/mixer atomics (no
wait for a UI frame). Learn mode and the assignments follow Tonsetzer's.
Assignments are saved in the settings and in the project file.

## Waveform

720 peak bars per song, one `AtomicU8` each (lock-free: sources write, the
interface reads). Local files are scanned at once. Spotify songs fill in as the
stream decodes, and cost CPU while it does, so it is **off by default** (menu →
Display). The loop band on the disc uses the song's duration, not the waveform,
so it works with the waveform off.

## Project file

`.klangfunk`: JSON with the library, the MIDI controller and assignments, and
the sound-card choices (device names, pairs, headphone delay). Logins are not in
it. Unknown fields are ignored, so older files open in newer versions.

## Keeping a set going

What can go wrong at a party, what the app does about it, and how that was checked.
"Live" means the real program on a virtual screen with a PipeWire server and two made-up
cards, the main one being recorded; "test" means `cargo test`.

| What happens | What the app does | Checked |
|---|---|---|
| The headphones are pulled out | The main mix goes on without a cut; the headphones come back when the card does | live |
| The main card is pulled out | The song stands still where it was and goes on about a second after the card is back, also with the window hidden | live |
| The sound server is killed or restarted | The same, on a named card and on the system's default output | live |
| The sound server hangs | The window goes on working; so does starting the app | live, test |
| The computer is late with the audio (the app frozen for 60 ms, eight times) | Heard four times, each with a longer buffer; the last four not at all | live |
| The network is down for a minute | The song on the other deck without a cut, the decks "Connecting", no browser | live (no network at all), test |
| A download is cut half way | It goes on where it was, also through another connection | test (a stand-in for Spotify) |
| Spotify's link is dead and does not say so | The song's key does not come while the rest of Spotify answers: the link is closed and made again | not checked (needs the real Spotify) |
| A bug while drawing the window | The frame is lost, the sound goes on, and the window is whole again as soon as the bug is not met | live (92 failed frames in a row, on purpose) |

**Not verified.** A real Spotify account, real cards and a real controller: none of them
could be reached from where revision 14 was made. The first thing to try at home is
pulling the network cable in the middle of a download.
