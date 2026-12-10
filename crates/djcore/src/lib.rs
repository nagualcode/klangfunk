//! Núcleo de áudio do DJ Shuffle: nada aqui conhece Spotify nem interface.
//!
//! Uma fonte (librespot, arquivo local) empurra PCM estéreo a 44,1 kHz num
//! [`ring`]; o [`deck::Deck`] lê dele com pitch (interpolação cúbica), passa
//! por ganho e EQ de dois shelves, e o [`mixer::Mixer`] soma os decks com o
//! crossfader. A thread de áudio nunca bloqueia nem aloca.

pub mod analyzer;
pub mod atomic;
pub mod cue_reader;
pub mod deck;
pub mod dsp;
pub mod file_source;
pub mod mixer;
pub mod ring;
pub mod wave;

/// Taxa fixa do que as fontes entregam (a do Spotify).
pub const SOURCE_RATE: u32 = 44_100;
