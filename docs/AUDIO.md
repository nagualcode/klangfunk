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
