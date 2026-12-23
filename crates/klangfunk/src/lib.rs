//! KlangFunk: a two-deck mixer for two Spotify accounts. See `docs/DESIGN.md`.

mod accounts;
mod app;
mod art;
mod awake;
mod browser;
mod decks;
mod demo;
#[doc(hidden)]
pub mod engine;
mod learn;
mod ledpanel;
mod leds;
mod menus;
mod midi;
mod project;
#[doc(hidden)]
pub mod pulse;
mod settings;
#[doc(hidden)]
pub mod logo;
pub mod theme;
mod widgets;

pub use app::App;
