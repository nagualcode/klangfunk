use crate::oauth;
use librespot_core::{Session, SessionConfig, authentication::Credentials, cache::Cache, error::ErrorKind};
use std::{path::Path, time::Duration};

/// A identidade do desktop da Spotify, a mesma com que o librespot toca.
const CLIENT_ID: &str = "65b708073fc0480ea92a077233ca87bd";
const REDIRECT: &str = "http://127.0.0.1:8898/login";
/// How long one attempt to connect may take. librespot sets no limit on Spotify's answer, so a
/// connection that dies half way through the sign-in would be waited for without end.
const ATTEMPT: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub enum LoginError {
    Cache(String),
    OAuth(String),
    /// The network, or Spotify, did not answer: the saved login still stands.
    Connect(String),
    /// Spotify answered, and does not take the saved login any more: only the browser can make a new one.
    Refused(String),
    /// Só Premium toca no librespot.
    NotPremium,
}

impl std::fmt::Display for LoginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cache(e) => write!(f, "the folder of the login: {e}"),
            Self::OAuth(e) => write!(f, "signing in with the browser: {e}"),
            Self::Connect(e) => write!(f, "Spotify did not answer ({e})"),
            Self::Refused(e) => write!(f, "Spotify does not take the saved login any more ({e})"),
            Self::NotPremium => write!(f, "this account is not Premium"),
        }
    }
}

/// Tells "no" from "no answer". Only an access point that refuses the credentials themselves says
/// "Bad credentials"; anything else (no network, a busy access point, "try another") may pass.
fn classify(e: librespot_core::Error) -> LoginError {
    let text = e.to_string();
    if e.kind == ErrorKind::PermissionDenied && text.contains("Bad credentials") { LoginError::Refused(text) } else { LoginError::Connect(text) }
}

/// Uma conta Spotify conectada (sessão do librespot).
#[derive(Clone)]
pub struct Account {
    pub session: Session,
    pub username: String,
}

impl Account {
    /// Entra com as credenciais guardadas em `dir` (uma pasta por conta). The browser opens
    /// only when there are none, or when Spotify refuses them: with the network down it would
    /// not help, and in the middle of a set it is the last thing one wants to see.
    /// O librespot guarda as credenciais reutilizáveis em `dir` ao conectar.
    pub async fn login(dir: &Path) -> Result<Self, LoginError> {
        let cache = open(dir)?;
        if let Some(creds) = cache.credentials() {
            match Self::enter(creds, &cache).await {
                Err(LoginError::Refused(_)) => {}
                r => return r,
            }
        }
        let token = oauth::sign_in(CLIENT_ID, REDIRECT, &["streaming"]).await.map_err(LoginError::OAuth)?;
        // one bad moment of the network must not cost another round in the browser
        let mut tries = 0;
        loop {
            tries += 1;
            match Self::enter(Credentials::with_access_token(&token.access_token), &cache).await {
                Err(LoginError::Connect(_)) if tries < 3 => tokio::time::sleep(Duration::from_secs(2)).await,
                r => return r,
            }
        }
    }

    /// Reconnects with the stored credentials only: never opens the browser, so it is
    /// safe to run by itself in the middle of a set.
    pub async fn reconnect(dir: &Path) -> Result<Self, LoginError> {
        let cache = open(dir)?;
        let creds = cache.credentials().ok_or_else(|| LoginError::Connect("no saved login".into()))?;
        Self::enter(creds, &cache).await
    }

    /// Tests only: an account that counts as connected, with nobody at the other end.
    /// (Call it inside the async runtime; `session.shutdown()` drops it.)
    #[doc(hidden)]
    pub fn stub(username: &str) -> Self {
        Self { session: Session::new(SessionConfig::default(), None), username: username.to_owned() }
    }

    async fn enter(creds: Credentials, cache: &Cache) -> Result<Self, LoginError> {
        let session = Session::new(SessionConfig::default(), Some(cache.clone()));
        match tokio::time::timeout(ATTEMPT, session.connect(creds, true)).await {
            Err(_) => return Err(LoginError::Connect(format!("not in {} s", ATTEMPT.as_secs()))),
            Ok(Err(e)) => return Err(classify(e)),
            Ok(Ok(())) => {}
        }
        if session.get_user_attribute("type").is_some_and(|t| t != "premium") {
            return Err(LoginError::NotPremium);
        }
        let username = session.username();
        Ok(Self { session, username })
    }
}

fn open(dir: &Path) -> Result<Cache, LoginError> {
    Cache::new(Some(dir), None, None, None).map_err(|e| LoginError::Cache(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use librespot_core::Error;

    #[test]
    fn only_a_refusal_of_the_login_itself_calls_for_the_browser() {
        // the words are librespot's own (connection/mod.rs)
        assert!(matches!(classify(Error::permission_denied("Login failed with reason: Bad credentials")), LoginError::Refused(_)));
        for e in [
            Error::permission_denied("Login failed with reason: Try another access point"),
            Error::permission_denied("Login failed with reason: Could not validate credentials"),
            Error::unavailable("Connection refused (os error 111)"),
            Error::from(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "Permission denied (os error 13)")),
            Error::from(std::io::Error::new(std::io::ErrorKind::TimedOut, "deadline has elapsed")),
        ] {
            let text = e.to_string();
            assert!(matches!(classify(e), LoginError::Connect(_)), "{text}");
        }
    }
}
