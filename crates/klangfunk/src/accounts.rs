//! What the app knows about each account's library (playlists, likes).
//! Nothing here is persisted: it is read again from Spotify.

use klangfunk_spotify::webapi::{PlaylistRef, WebApi};
use std::sync::Arc;

pub enum Load<T> {
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

impl<T> Load<T> {
    pub fn ready(&self) -> Option<&T> {
        match self {
            Load::Ready(t) => Some(t),
            _ => None,
        }
    }
}

pub struct AccountLib {
    pub web: Option<Arc<WebApi>>,
    pub playlists: Load<Vec<PlaylistRef>>,
    /// Total songs the account has liked (known after the first page).
    pub liked_total: usize,
    /// Screenshots only: a signed-in account with this name and no network.
    #[doc(hidden)]
    pub demo: Option<String>,
}

impl Default for AccountLib {
    fn default() -> Self {
        Self { web: None, playlists: Load::Idle, liked_total: 0, demo: None }
    }
}

impl AccountLib {
    pub fn signed_in(&self) -> bool {
        self.demo.is_some() || self.web.as_ref().is_some_and(|w| w.is_logged_in())
    }
    pub fn name(&self) -> Option<String> {
        self.demo.clone().or_else(|| self.web.as_ref().and_then(|w| w.name()))
    }
}
