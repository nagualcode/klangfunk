//! Spotify via librespot: uma conta por deck, PCM direto no anel do klangfunk-core.
//!
//! Nada aqui toca o áudio por conta própria: o [`sink::RingSink`] entrega o
//! que o librespot decodifica ao anel do deck, e o mixer faz o resto (pitch,
//! EQ, crossfader). Se o librespot quebrar, só este crate precisa mudar.

pub mod account;
pub mod art;
pub mod link;
pub mod sink;
pub mod webapi;
pub mod source;

pub use account::{Account, LoginError};
pub use source::SpotifyDeck;
