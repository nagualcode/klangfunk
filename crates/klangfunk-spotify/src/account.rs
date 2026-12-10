use librespot_core::{Session, SessionConfig, authentication::Credentials, cache::Cache};
use librespot_oauth::OAuthClientBuilder;
use std::path::Path;

/// A identidade do desktop da Spotify, a mesma com que o librespot toca.
const CLIENT_ID: &str = "65b708073fc0480ea92a077233ca87bd";
const REDIRECT: &str = "http://127.0.0.1:8898/login";

#[derive(Debug)]
pub enum LoginError {
    Cache(String),
    OAuth(String),
    Connect(String),
    /// Só Premium toca no librespot.
    NotPremium,
}

impl std::fmt::Display for LoginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cache(e) => write!(f, "pasta de credenciais: {e}"),
            Self::OAuth(e) => write!(f, "login pelo navegador: {e}"),
            Self::Connect(e) => write!(f, "conexão com o Spotify: {e}"),
            Self::NotPremium => write!(f, "a conta não é Premium"),
        }
    }
}

/// Uma conta Spotify conectada (sessão do librespot).
#[derive(Clone)]
pub struct Account {
    pub session: Session,
    pub username: String,
}

impl Account {
    /// Entra com as credenciais guardadas em `dir` (uma pasta por conta);
    /// se não houver ou forem recusadas, abre o navegador para o login OAuth.
    /// O librespot guarda as credenciais reutilizáveis em `dir` ao conectar.
    pub async fn login(dir: &Path) -> Result<Self, LoginError> {
        let cache = Cache::new(Some(dir), None, None, None).map_err(|e| LoginError::Cache(e.to_string()))?;
        if let Some(creds) = cache.credentials() {
            let session = Session::new(SessionConfig::default(), Some(cache.clone()));
            if session.connect(creds, true).await.is_ok() {
                return Self::finish(session);
            }
            // recusada: cai para o navegador com uma sessão nova
        }
        let token = OAuthClientBuilder::new(CLIENT_ID, REDIRECT, vec!["streaming"])
            .open_in_browser()
            .with_custom_message("Pronto! Pode voltar ao KlangFunk e fechar esta aba.")
            .build()
            .map_err(|e| LoginError::OAuth(e.to_string()))?
            .get_access_token_async()
            .await
            .map_err(|e| LoginError::OAuth(e.to_string()))?;
        let session = Session::new(SessionConfig::default(), Some(cache));
        session
            .connect(Credentials::with_access_token(token.access_token), true)
            .await
            .map_err(|e| LoginError::Connect(e.to_string()))?;
        Self::finish(session)
    }

    /// Reconnects with the stored credentials only: never opens the browser, so it is
    /// safe to run by itself in the middle of a set.
    pub async fn reconnect(dir: &Path) -> Result<Self, LoginError> {
        let cache = Cache::new(Some(dir), None, None, None).map_err(|e| LoginError::Cache(e.to_string()))?;
        let creds = cache.credentials().ok_or_else(|| LoginError::Connect("no saved login".into()))?;
        let session = Session::new(SessionConfig::default(), Some(cache));
        session.connect(creds, true).await.map_err(|e| LoginError::Connect(e.to_string()))?;
        Self::finish(session)
    }

    fn finish(session: Session) -> Result<Self, LoginError> {
        if session.get_user_attribute("type").is_some_and(|t| t != "premium") {
            return Err(LoginError::NotPremium);
        }
        let username = session.username();
        Ok(Self { session, username })
    }
}
