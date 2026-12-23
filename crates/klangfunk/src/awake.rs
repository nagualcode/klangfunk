//! Keeps the computer awake while music plays. At a party nobody touches the keyboard for a long
//! time, and a desktop that is left alone turns its screen off, locks it, and then suspends: the end
//! of the sound in the middle of a song. The desktop is asked not to, through the portal that any
//! flatpak may use (nothing to allow, nothing to undo: it is over when the app closes).

use std::time::{Duration, Instant};
use tokio::{runtime::Handle, sync::watch};

/// How long the computer stays awake after the last song: the next one may take a while to choose.
const LINGER: Duration = Duration::from_secs(10 * 60);

pub struct Awake {
    want: watch::Sender<bool>,
    /// When a deck was last seen playing.
    last: Option<Instant>,
}

impl Awake {
    pub fn new(rt: &Handle) -> Self {
        let (want, asked) = watch::channel(false);
        #[cfg(target_os = "linux")]
        rt.spawn(portal::keep(asked));
        #[cfg(not(target_os = "linux"))]
        let _ = (rt, asked);
        Self { want, last: None }
    }

    /// Called all the time, with whether a deck plays.
    pub fn tick(&mut self, playing: bool, now: Instant) {
        if playing {
            self.last = Some(now);
        }
        let on = self.last.is_some_and(|t| now.duration_since(t) < LINGER);
        self.want.send_if_modified(|w| std::mem::replace(w, on) != on);
    }
}

#[cfg(target_os = "linux")]
mod portal {
    use super::*;
    use std::collections::HashMap;
    use tokio::time::{sleep, timeout};
    use zbus::{
        Connection,
        zvariant::{OwnedObjectPath, Value},
    };

    const DESKTOP: &str = "org.freedesktop.portal.Desktop";
    /// The portal's own numbers: do not suspend, and do not go idle (which is what turns the screen off).
    const SUSPEND: u32 = 4;
    const IDLE: u32 = 8;
    const PATIENCE: Duration = Duration::from_secs(10);

    /// Holds the computer awake for as long as `want` says so.
    pub async fn keep(mut want: watch::Receiver<bool>) {
        let mut told = false;
        while want.wait_for(|w| *w).await.is_ok() {
            let why = match timeout(PATIENCE, hold()).await {
                Ok(Ok((bus, request))) => {
                    let _ = want.wait_for(|w| !*w).await;
                    let _ = timeout(PATIENCE, bus.call_method(Some(DESKTOP), &request, Some("org.freedesktop.portal.Request"), "Close", &())).await;
                    continue;
                }
                Ok(Err(e)) => e.to_string(),
                Err(_) => "no answer".into(),
            };
            // a desktop without a portal: the music does not depend on it
            if !std::mem::replace(&mut told, true) {
                eprintln!("klangfunk: cannot keep the computer awake: {why}");
            }
            sleep(Duration::from_secs(60)).await;
        }
    }

    /// Asks. It holds until the request is closed, or the connection to the bus goes away.
    async fn hold() -> zbus::Result<(Connection, OwnedObjectPath)> {
        let bus = Connection::session().await?;
        let options = HashMap::from([("reason", Value::from("Music is playing"))]);
        let reply = bus.call_method(Some(DESKTOP), "/org/freedesktop/portal/desktop", Some("org.freedesktop.portal.Inhibit"), "Inhibit", &("", SUSPEND | IDLE, options)).await?;
        let request = reply.body().deserialize()?;
        Ok((bus, request))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_computer_stays_awake_from_the_first_song_until_well_after_the_last() {
        let (want, asked) = watch::channel(false);
        let mut a = Awake { want, last: None };
        let start = Instant::now();
        let at = |min: u64| start + Duration::from_secs(60 * min);
        a.tick(false, at(0));
        assert!(!*asked.borrow(), "nothing has played: the computer may sleep");
        a.tick(true, at(1));
        assert!(*asked.borrow());
        a.tick(false, at(10));
        assert!(*asked.borrow(), "a pause between songs");
        a.tick(true, at(11));
        a.tick(false, at(20));
        assert!(*asked.borrow(), "counted from the last song");
        a.tick(false, at(22));
        assert!(!*asked.borrow(), "the party is over");
    }
}
