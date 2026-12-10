//! KlangFunk: a two-deck mixer for two Spotify accounts. See `docs/DESIGN.md`.

mod accounts;
mod app;
mod art;
mod browser;
mod decks;
mod demo;
mod engine;
mod learn;
mod ledpanel;
mod leds;
mod menus;
mod midi;
mod project;
mod settings;
pub mod theme;
mod widgets;

pub use app::App;
