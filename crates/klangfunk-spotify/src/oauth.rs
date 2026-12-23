//! The sign-in in the browser, kept out of everybody's way.
//!
//! librespot's helper waits for the browser's answer with a blocking `accept` inside an
//! async function. On the app's own runtime that takes one of its few threads for as
//! long as the person needs, and for good when the browser is closed without signing
//! in; two of those and nothing else moved any more: no downloads, no answer to
//! Spotify's pings. The port stayed taken too, so the next try could not listen on it.
//! Here the wait has a thread of its own, a limit, and a way out.

use librespot_oauth::{OAuthClientBuilder, OAuthToken};
use std::{
    io::Write,
    net::{SocketAddr, TcpStream},
    time::Duration,
};

/// How long the browser is waited for.
const PATIENCE: Duration = Duration::from_secs(300);

/// Opens the browser and waits for the person to sign in. Aborting the task that awaits
/// this (or running out of patience) frees the port again.
pub async fn sign_in(client_id: &str, redirect: &str, scopes: &[&str]) -> Result<OAuthToken, String> {
    let client = OAuthClientBuilder::new(client_id, redirect, scopes.to_vec())
        .open_in_browser()
        .with_custom_message("Pronto! Pode voltar ao KlangFunk e fechar esta aba.")
        .build()
        .map_err(|e| e.to_string())?;
    wait_aside(port_of(redirect), PATIENCE, move || client.get_access_token().map_err(|e| e.to_string())).await
}

/// `http://127.0.0.1:8898/login` -> `127.0.0.1:8898`.
fn port_of(redirect: &str) -> Option<SocketAddr> {
    redirect.strip_prefix("http://")?.split('/').next()?.parse().ok()
}

/// Runs `job`, which blocks until somebody calls at `port`, on a thread of its own.
async fn wait_aside<T: Send + 'static>(port: Option<SocketAddr>, patience: Duration, job: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("browser-login".into())
        .spawn(move || {
            let _ = tx.send(job());
        })
        .map_err(|e| e.to_string())?;
    let mut caller = Caller(port);
    let answer = tokio::time::timeout(patience, rx).await;
    if let Ok(r) = answer {
        // the thread has ended by itself: there is nobody to call off
        caller.0 = None;
        return r.unwrap_or_else(|_| Err("the sign-in stopped unexpectedly".into()));
    }
    Err("nobody signed in in the browser".into())
}

/// Calls the waiting thread off when it is dropped: it gets a visit that brings no code, and ends.
struct Caller(Option<SocketAddr>);

impl Drop for Caller {
    fn drop(&mut self) {
        if let Some(at) = self.0
            && let Ok(mut s) = TcpStream::connect_timeout(&at, Duration::from_millis(200))
        {
            let _ = s.write_all(b"GET / HTTP/1.1\r\n\r\n");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
    };

    #[test]
    fn the_port_is_read_from_the_redirect_address() {
        assert_eq!(port_of("http://127.0.0.1:8898/login"), Some(([127, 0, 0, 1], 8898).into()));
        assert_eq!(port_of("https://example.com/login"), None);
    }

    /// What librespot's helper does: takes the first visitor, whoever it is.
    fn helper(l: TcpListener) -> Result<String, String> {
        let (s, _) = l.accept().map_err(|e| e.to_string())?;
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).map_err(|e| e.to_string())?;
        line.split("code=").nth(1).map(|c| c.split(' ').next().unwrap_or("").to_owned()).ok_or("no code".into())
    }

    fn port_is_free(at: SocketAddr) -> bool {
        (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            TcpListener::bind(at).is_ok()
        })
    }

    #[tokio::test]
    async fn waiting_for_the_browser_blocks_nobody_and_giving_up_frees_the_port() {
        // one thread runs everything here: a wait that blocked it would hang the test
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap();
        let task = tokio::spawn(wait_aside(Some(at), PATIENCE, move || helper(l)));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!task.is_finished());
        // Cancel
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(port_is_free(at), "the next sign-in can listen again");
        // nobody comes
        let l = TcpListener::bind(at).unwrap();
        let r = wait_aside(Some(at), Duration::from_millis(50), move || helper(l)).await;
        assert!(r.is_err() && port_is_free(at));
        // and the one who does sign in is let in
        let l = TcpListener::bind(at).unwrap();
        let task = tokio::spawn(wait_aside(Some(at), PATIENCE, move || helper(l)));
        tokio::time::sleep(Duration::from_millis(20)).await;
        TcpStream::connect(at).unwrap().write_all(b"GET /login?code=abc HTTP/1.1\r\n\r\n").unwrap();
        assert_eq!(task.await.unwrap().unwrap(), "abc");
    }
}
