# KlangFunk: interface design

Two people, one mixer, two Spotify accounts. The interface is Bauhaus the way
Tonsetzer is: flat paper, ink, a few pigments, circles, squares, quarters and
bars. Every shape says what a control does; nothing is decoration.
Reviewed against Apple's HIG (macOS desktop; the pages cited below).

## Thesis

The screen has one job: **bring two songs together**. Its signature is that
the two accounts are two pigments *and* two shapes: **A is a petrol-blue
circle, B is a mustard square**. Everything that belongs to an account (its
deck, its playlists, its sign-in) wears that pigment and shape. Colour is never
the only carrier (`accessibility.md`): the shape repeats the meaning.

## Tokens

The colours are taken from Sanzo Wada's *Dictionary of Colour Combinations*
(`lab/wada-colours`). **Night is the default look**: a dark room, so the two
decks glow instead of sitting on paper. Day keeps the same pigments on warm paper.

| Role | Wada name | Night | Day |
| --- | --- | --- | --- |
| Room | Deep Indigo / Dark Tyrian Blue | `#0A1D33` / `#122F49` | `#F1ECD9` / `#E5E1CB` (warm paper) |
| Content | Sulpher Yellow, lightened | `#F3EDD2` | `#0F2438` |
| Content, secondary | Glaucous Green | `#A9C4BB` | `#4A5C63` |
| Account A (circle) | Benzol Green | `#00B3A6` | `#00776F` |
| Account B (square) | Yellow Orange | `#F99D1B` | `#EB6A12` |
| Clipping, errors | Carmine | `#E33A4E` (text `#F79098`) | `#CC1236` (text `#A8102D`) |

**The room listens.** The surfaces take a little of the colour of whichever deck
is sounding, in proportion to what the crossfader lets through (at most 11 % at
night, 6 % by day), easing over 0.6 s. With both decks up the room sits between
teal and orange; with none playing it is the plain palette. Text contrast is
tested at full tint (`theme::tests`). Deck B's orange on the day paper is 2.5:1
(a large shape that also carries its meaning by being a square); everything else
meets 3:1 for graphics and 4.5:1 for text.

## The name

The wordmark is drawn, not typeset (`crates/klangfunk/src/logo.rs`, one
geometry for the app and for the SVG files in `docs/logo`):

- **KLANG** stands on the line, evenly spaced: the steady beat.
- **FUNK** is syncopated: its letters sit off the line, up, down, up, down.
- **G** is a record: the groove ring, the tonearm, the spindle.
- The first **K** ends in deck A's circle and the last in deck B's square: the
  word starts on one deck and ends on the other. The icon is that K alone,
  joining the circle and the square.

Type scale (pt): 10 floor on desktop (`typography.md`: 10 minimum), 13 body,
15 list titles, 20 deck titles, 28 wordmark. Spacing on a 4 pt grid.
Controls: 28 pt minimum hit size on desktop, 44 for the transport.

## Layout (landscape, 1180 × 760 default, 900 × 600 minimum)

```
┌─ KlangFunk ─────── ● Frederico  ■ Ana ───────────────── master ▬▬ ⚙ ─┐
│                                                                        │
│   ● DECK A                    CROSSFADER              ■ DECK B         │
│  ┌────────────┐   gain  eq        ◖●────────■◗      ┌────────────┐     │
│  │  disc      │   ▮  ▮  ▮    A ▬▬▬▬▬▬▮▬▬▬▬▬▬▬▬ B    │  disc      │ ... │
│  │ (progress, │   ▮  ▮  ▮    one control, no modes   │            │     │
│  │  pitch)    │                                      └────────────┘     │
│  title / artist                                      title / artist     │
├────────────────────────────────────────────────────────────────────────┤
│ [ search: tracks, artists, or paste a playlist link            ]       │
│ ▾ Library              │  title · artist · album · time     → A  → B   │
│    All tracks          │  …                                           │
│ ▾ ● Frederico          │                                              │
│    ♥ Liked songs       │                                              │
│    ▸ Playlists (12)    │                                              │
│ ▸ ■ Ana                │                                              │
└────────────────────────────────────────────────────────────────────────┘
```

Narrower than 1000 pt the two decks stack their faders under the disc;
the browser keeps its two panes. The same controls exist at every width
(`layout.md`: layout follows the space, never the device).

## Controls: shape is function

These are the "creative controls a hardware mixer could not have". Each one
is real information, not ornament.

1. **Disc (the deck face).** A circle in the account pigment. A *sector*
   fills clockwise as the song progresses; a notch rotates at the song's real
   speed, so the **pitch fader is visible as rotation speed**. Drag around the
   rim to seek. Paused: the notch rests, the disc loses its fill to paper.
2. **Crossfader.** One classic fader, no curve menu. Under the thumb, the
   circle (A) and the square (B) are drawn at the size of their actual
   constant-power gains (`cos` and `sin`): at the centre both sit at 71 %,
   at the ends one vanishes. You *see* the mix you are hearing.
3. **Tone curve.** Bass and treble are two faders; between them a bold line
   draws the **real frequency response** of the two shelves, computed from the
   filter coefficients. A kill is a line that falls off the page.
4. **Channel fader with its meter inside.** The level fills the fader's own
   track in the account pigment; it turns terracotta only at clipping.
5. **Pitch fader.** Long, centred, ticks every 2 %, a flat detent at 0.
   Shows `+3.2 %`. Double-click returns to 0.
6. **Gain.** A quarter-circle dial (a gain *knob* is the one place a circle
   turns): sweep from −24 to +12 dB, unity marked.

## Browser: one place for everything (searchable from one field)

`searching.md`: *"Aim to make your app's content searchable through a single
location"* and *"clearly display the current scope"*. The search field takes
a song name, an artist name, or a pasted playlist/track link, with the
placeholder saying so. A link resolves instantly. Text searches the local
library at once and the Spotify catalog when the API is set up. The scope is
a title above the list ("Results for “…”").

The sidebar is an outline (`outline-views.md`): disclosure triangles,
**two levels at most**, expansion state remembered
(`outline-views.md`: *"Retain people's expansion choices"*).

- **Library**: the local library. Account-agnostic: it stores Spotify URIs and
  files, so switching accounts changes nothing.
- **One section per account**, wearing its pigment and shape, titled with the
  account's own name: *Liked songs*, *Playlists*. Both accounts are visible at
  once; nothing is separated by deck. Any track loads on either deck.
- Each track has `＋` (save to the local library). A playlist has
  "Save all to Library".

## Critique (plan vs. HIG, and against being a template)

- *Is this a template?* Cream paper plus a bold accent is a known trap
  (`SKILL.md` Lens 3). It is not arbitrary here: it is the house language of
  Tonsetzer, and the shapes carry meaning (account identity, mix gains, real
  filter response). The point of view is "two accounts = two shapes".
- *Accessibility.* Shapes repeat colour. Ink soft is 5.2:1. Mustard is never a
  text colour. Every icon-only button has a text label (VoiceOver names come
  from the label). Reduce Motion stops the disc rotation and keeps the
  progress sector (`motion.md`: motion never carries meaning alone).
- *Familiarity (`branding.md`).* Custom faders keep familiar direction:
  minimum at the bottom/left, maximum at the top/right (`sliders.md`).
  Pitch up = top. Triangles point right when closed and down when open
  (`disclosure-controls.md`).
- *Simplicity.* Removed: crossfader curves, a separate settings page for
  decks. One thing to remove next: the master fader can fold into the
  top bar as a small slider.
- *Logo.* Appears once (top bar); no splash (`branding.md`).

## Not decided yet

- Waveforms: Spotify streams cannot be analysed ahead of time, so the disc
  replaces the waveform. Local files could get one later.
- Beat matching: needs BPM per track (Spotify's audio-features endpoint is
  closed to new apps). Pitch is manual by ear.

## Menus and headphones (revision)
- The top bar holds only the logo. Clicking "KlangFunk" opens the **app menu**: sound card (output device, main-mix pair, headphone route, headphone volume), the Spotify app (Client ID) and Reset.
- The shape before each deck's name (circle A, square B) opens the **deck menu**: player login (Connect, Cancel, Disconnect, Copy login from the other deck), library login (Sign in, Sign out) and "Sign out of everything".
- Headphones: each deck has a CUE toggle (pre-fader, after trim and tone). One PHONES slider in the middle sets the volume. Route: off, a second stereo pair of the same card, or split mono (left = headphones, right = house).
- Audio is cpal only (CoreAudio on macOS, ALSA/PipeWire/JACK on Linux); no platform-specific code in the mixer.

## Revision 3: instruments, MIDI, project
- Window: 1240 × 800 default, 1100 × 720 minimum (the loop buttons need the width).
- Bass, Treble, Gain and the phones volume are **knobs** (drag, Shift = fine, double-click = neutral, arrows). Bass and Treble: noon is flat, fully left kills the band.
- The disc draws the song's **waveform** as bars around the hub (ink for what was played, soft ink for the rest). The loop is a band on the rim from A to B.
- Under the disc, in Tonsetzer's caps-button style: `A` `B` `LOOP` `CLR`, then `SONG` `REV` `🎧` `START`. The headphone button (a drawn headphone glyph) replaces the CUE text button; the Phones knob sits under the master fader.
- **MIDI learn** (Cmd+L or the app menu): a wash over the controls, a bar with DONE / CANCEL / UNASSIGN ALL, click a control then move the knob or press the button. Esc cancels.
- The app menu is now sections of short labels, no paragraphs: Sound card, Your Spotify app, Display, Project, MIDI controller, Reset. It scrolls when the window is short.
- Audio decisions are in docs/AUDIO.md.
- **Album art:** the smallest cover Spotify lists (64 px JPEG) is downloaded in the background (a plain HTTPS GET on the image CDN; the URLs come from the Web API answers made with your Client ID), cached on disk in `art/` and drawn round in the disc's hub. With a cover the hub grows (0.30 → 0.44 of the radius) so the picture is big enough to see, and the play/pause glyph sits on a small paper badge. Without a cover (local files, or songs saved without one) the hub is as before. "Clear all logins and cache" also deletes the covers.
- **Simplified mixing (revision 4):** no Gain knob and no Master fader. Each deck has one **Volume** fader (with its level meter), a Tone curve with Bass and Treble knobs, and Pitch. The master level is fixed at 0 dB (the soft clip at the output stays). Knobs: 80 px of mouse travel sweeps the whole range (Shift = 4× finer). The flat/neutral notch is part of the knob and works on the raw drag, so a slow drag always leaves it (it used to be snapped back each frame, which made the knob feel stuck at 0 dB). Old MIDI assignments to the removed controls are dropped when a project or the settings load.

## Revision 5: the record, the spectrum, playlists
- **Volume:** one fader per deck. 0.75 of the travel is unity (a notch), the top is **+12 dB** (headroom for songs mastered very quietly), the bottom is silence; ticks at +12 / +6 / 0 / -6 / -12 / -24 / -48 dB and a dB readout under it. Master level stays fixed at 0 dB.
- **Cue:** the button that went to the start of the song is called CUE (the headphone button is the icon). The SONG (loop whole song) button is gone.
- **The disc is a record:** black vinyl with fine grooves and two soft sheens; in the dark interface the record is light (inverted, so it stays a disc against the page). The waveform stands on it (played part in the deck's colour, the rest muted), a needle marks the position, the played sector is a faint tint. The centre is the play/pause button in the deck's colour, in relief like Tonsetzer's transport buttons (it sinks while pressed), with no white circle. With a cover, the cover is the record's label (a little dimmed so the button reads).
- **Names:** "DECK A / DECK B" is not written any more, nor "A" / "B" on the song rows (the shape says it). The name shows on a deck only while the account is fully connected (player up and, when the Spotify app is set up, library signed in); otherwise it reads "Not connected" in muted ink, plus "library not signed in" / "player not connected" when only one is missing. A dropped player session clears the name by itself.
- **Main mix spectrum** (where the master fader was): 28 third-octave bands, 31 Hz to 16 kHz, LED segments of 3 dB from -60 to 0 dB, the top two in the warning colour, peak hold. It listens to the main mix after the mixer, so it shows what leaves. 0 dB = a full-scale sine in that band. Fourth-order band-pass filters (a tone lights its own band and very little else); costs ~0.2% of one core and is off when nothing plays.
- **Playlists** (Library): Rename and Delete in the playlist's own header (delete asks first; its songs stay in the library), a new playlist opens already in rename. Drag a row in the sidebar to reorder (a line shows where it will land); the right-click menu has Rename, Move up/down and Delete as a keyboard-reachable alternative.
- **Album art:** always the smallest image: new songs store the 64 px address; a song saved earlier with the big address asks for the 64 px variant of the same cover first and falls back to the saved one.

## Revision 6: library zoom and the turntable pitch fader
- **Zoom of the library** (for reading song names from across a party): the same control as Tonsetzer's. A small ruler button at the right end of the top bar; a click opens the big folding mustard ruler (50% to 300%, logarithmic, marks 50 / 75 / 100 / 150 / 200 / 300, a notch at 100%); click or drag on it to choose; double-click on the button returns to 100%; Cmd + / Cmd − / Cmd 0 as well. It scales the text and the rows of the whole library (search field, sidebar, song list, headers); the decks stay as they are. The choice is saved. The library panel starts taller for each zoom step (25%), but never so tall that the decks lose their last row; its divider can still be dragged.
- **Pitch fader** drawn as the turntable's, the way Tonsetzer draws it in the clip view: a dark panel (in both appearances), a long slot, the scale on both sides (a tick per 1%, longer at 4% and 8%, labels +16 / +8 / 0 / −8 / −16), a lamp for zero that lights in the deck's colour when the cap is on it, and a wide paper cap with an ink line (and a small mark in the deck's colour). The centre clicks into place; double-click returns to zero.

## Revision 7: transport buttons, pitch fader in the interface palette
- The pitch fader uses the interface's own palette (paper panel, ink cap), no longer black.
- The PLAY button left the middle of the disc (the label now shows only the cover). Under the song info each deck has two big relief buttons, like a CDJ: CUE (square: stops and returns to the start) and PLAY / PAUSE. They sink while pressed. Loop buttons (A B LOOP CLR REV) follow in one row.
- The headphone buttons moved to the two ends of the crossfader rail.
- Minimum window width is now 1200 px; the middle column takes what is left.

## Revision 8: MIDI learn, many controls and combinations
- Learn mode now stays on until DONE: after a control is bound, the next one is chosen with another click (the controller was stuck waiting for the first control, so only one could be learned).
- Combinations: holding a button on the controller while moving a knob or pressing another button stores "button + control" (shown as "N 40 + CC 21"). The combination wins while the button is down; the plain assignment works when it is not. A control keeps one assignment.

## Revision 9: KlangFunk
- The app and project are now **KlangFunk** (was DJ Shuffle). The old data folder is renamed on first start; `.djshuffle` projects still open. The Flatpak id is `com.jardimsonoro.KlangFunk`.
- **Zoom ruler** against the right margin (button next to Search). It opens in place, follows a press or drag, and closes only on a click outside it (or Escape). The library panel takes its new height after the ruler closes.
- **PLAY** does nothing on an empty deck, from the screen or the controller.
- **Volume**: 0 dB is the middle of the fader (and of a controller knob), +12 dB at the top.
- **Crossfader**: the whole transition happens within ±60% of the travel; the last 20% of the rail at each end is one channel only. Constant power inside it.
- **The disc inside a loop** (or reversed) shows what is being heard.
- **Position wheel** (MIDI learn on the record): four turns = 1/16 of the song, with a speed setting (0.25x to 4x). Relative CC, either around 64 or two's complement. Inside a loop it moves within the loop.
- **MIDI learn**: a button pressed while learning waits; moving something else while holding it makes a combination, letting go alone binds the button. Right-click a control (or FORGET) removes its assignment.

## Revision 10: controller lights, crossfader curves, loading from the controller
- **Lights** (LED learn, in the MIDI section): each thing a light can show is listed (per deck: play, cue, headphones, loop A, loop B, loop playing, reverse; and four beat regions). Click one, press the button on the controller whose LED should show it. Right-click forgets. The number is the value sent (on a colour LED it picks the colour). Play is lit while playing and blinks while paused.
- **Beat**: the main mix's spectrum in four regions (bass 32–125 Hz, low mids 160–630, high mids 800–3150, treble 4k–16k); a region flashes when it jumps 3 dB over its own recent average. No tempo detection.
- **Protocol** (from the Mixxx mapping of the Hercules DJControl Starlight): a LED is lit by the note its button sends, 127 on and 0 off; the lights under the controller are note 0x23 on channels 2 and 3, after note 0x24 value 0 on channel 1 takes them over. The encoding of their colours is not documented.
- **Crossfader curves** in the app menu: Blend (default), Constant power, Linear, Mix (no dip), Scratch cut.
- **Loading from the controller**: the list has a selected song (click a row). MIDI learn can assign load on A, load on B (the shapes on the first song), previous song, next song and a browse wheel (boxes at the top of the list).

## Revision 11: one login by default, empty decks
- **Logins**: one login feeds both decks (deck B plays through deck A's account); "Two logins" in the KlangFunk menu (off by default) gives each deck its own. With one login the sidebar shows one account and deck B's menu only says where it plays from.
- **Loading failures are visible**: loading on a deck with no player says so in the status line instead of doing nothing. A dropped connection is retried by itself from the saved login (never opening the browser; 4 tries, 2/4/8/16 s apart).
- **Empty deck**: its wheel scrolls the song list (same step as the browse wheel); its load button (as learned for "load on deck A/B") blinks until a song is loaded. A light assigned by hand in the LED panel ("Load button") wins.

## Revision 12: Spotify songs play from memory
- **The whole song is downloaded into RAM** (`PcmStore`, ~85 MB for 4 min) as soon as it is loaded; a feeder thread copies it into the deck's ring. Seek, loop, reverse and the wheel read memory, never the network. Eject (or loading another song) frees it. A deck that is paused with a finished download depends on nothing.
- **Fewer requests**: the same song again within 2 s is ignored, another one within 0.7 s is refused; seeks no longer restart the player.
- **Reconnecting**: a load asked while the connection is coming back is kept (`pending`) and done when it is up; the deck says "Reconnecting to Spotify…". Waits are 2/4/8/16 s plus up to 1 s of jitter. The stall watcher only reloads a song whose download is not complete.
- **Search** finds songs, albums and artists (10 each). An album opens its songs; an artist opens a search of their songs.

## Revision 13: preview, and live-set hardening
- **Preview**: a third deck that is heard only in the headphones (never in the main mix, never on the crossfader). The button next to Search (and a MIDI-learnable "preview" control) plays the selected song from 10 s in (from the start when it is under 25 s); pressed again on the same song it stops. Needs the headphones set up. A Spotify song is previewed through the account of a connected deck.
- **A dropped connection does not cut the song**: the player of a song already in memory is kept (`lame`) and plays it to the end while the connection comes back by itself (quiet reconnect, 2 s growing to 30 s apart, about 14 minutes of trying). Loading or ejecting lets it go. A song whose download was not finished plays what arrived.
- **No audio-lock contention**: the interface no longer takes the audio thread's lock each frame (the headphone route is kept beside the engine), so a frame can never make the audio callback output a block of silence.
- **The sound card coming back**: if the card is unplugged, the stream is reopened by itself every 2 s until it answers.
- **Download dot**: a small dot in the middle of each disc while a Spotify song is on the deck: orange while it is still coming into memory, green once all of it is there. File songs show none.
- **CPU line** (small, under the sound card name): the app's CPU in percent of one core, and the audio load (how much of each audio block's time the mixer uses; it turns red above 70 %, and near 100 % the sound drops out).

## Revision 14: a deck shows what its song does, and nothing stops the party
- **The end of a song stops its deck**: the record stands still, PLAY goes back to a triangle, the play light on the controller blinks as on any stopped deck, and the time shows the whole length. PLAY then starts the same song from the top. A loop near the end holds the song as before.
- **The record turns only while the song moves.** With PLAY on and nothing to hear (the song has not arrived, there is no sound card) it stands still, and the line under the title, or the one in the middle, says why.
- **PLAY on an empty deck loads the selected song**, on the screen and on the controller, exactly like the load button; it does not start it. (This replaces "PLAY does nothing on an empty deck" of revision 9.)
- **A song asked for while Spotify is away waits on the deck** ("When Spotify is back: ..."). If the deck is playing by then, the song waits until it stops. Eject forgets it.
- **Downloads go on where they stopped.** A song that was cut half way by the network is completed from there, also through a new connection, while what has arrived plays. It is given up only when Spotify answers and nothing of the song can be had. (Replaces the kept player and the stall watcher of revisions 11 to 13.)
- **The way back to Spotify never ends**: the first try after 0.3 s, then 2, 4, 8 and every 15 s, always with the saved login. The browser opens only when there is no saved login or Spotify refuses it, never because the network is down. The deck's menu says which of the two it will be.
- **Starting the app signs in by itself** from the saved login, so starting it again in the middle of a party costs a few seconds.
- **The sound card may be missing at the start.** The app opens all the same, says "No sound" and looks for the card every 2 s. The meters fall to nothing instead of standing at the last thing they showed.
- **The computer stays awake** while a song plays and for ten minutes after: no suspending, no screen going dark (the desktop's Inhibit portal; it ends with the app).
- **A bug in the window costs a frame, not the music**: a panic while drawing is caught and the sound goes on.
- The tint of the played part no longer throws a beam off the record at the very start and end of a song.
