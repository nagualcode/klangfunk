//! Web API do Spotify com o app (Client ID) do próprio usuário.
//!
//! A identidade do librespot recebe 429 em toda chamada da Web API, então
//! buscas precisam de um app registrado no dashboard de desenvolvedores. Um
//! login serve ao app inteiro: a busca de catálogo não depende de qual conta
//! entrou. O refresh token fica num arquivo local só do usuário.

use crate::oauth;
use klangfunk_library::Track;
use librespot_oauth::OAuthClientBuilder;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Precisa estar registrado exatamente assim no app do usuário.
pub const REDIRECT_URI: &str = "http://127.0.0.1:8989/login";
/// Só leitura: playlists (próprias e colaborativas) e músicas curtidas.
pub const SCOPES: &[&str] = &["playlist-read-private", "playlist-read-collaborative", "user-library-read"];
/// O Spotify limita a busca em apps novos; 10 é aceito em qualquer caso.
pub const SEARCH_LIMIT: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebError {
    NotConfigured,
    NotLoggedIn,
    Login(String),
    /// Esperar tantos segundos (cabeçalho Retry-After).
    RateLimited(u64),
    /// 403: the app may not read this (a playlist that belongs to someone else, in development mode).
    Forbidden,
    Http(String),
}

impl std::fmt::Display for WebError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotConfigured => write!(f, "enter the Client ID of your Spotify app"),
            Self::NotLoggedIn => write!(f, "sign in to the library first"),
            Self::Login(e) => write!(f, "signing in: {e}"),
            Self::RateLimited(s) => write!(f, "Spotify asks for a wait of {s} s"),
            Self::Forbidden => write!(f, "the Spotify app is not allowed to read this playlist"),
            Self::Http(e) => write!(f, "{e}"),
        }
    }
}

/// O Client ID do dashboard: 32 caracteres hexadecimais.
pub fn valid_client_id(id: &str) -> bool {
    let id = id.trim();
    id.len() == 32 && id.chars().all(|c| c.is_ascii_hexdigit())
}

#[derive(Serialize, Deserialize, Clone)]
struct Stored {
    client_id: String,
    /// Escopos concedidos; um login com escopos diferentes dos atuais é descartado.
    #[serde(default)]
    scopes: Vec<String>,
    /// Nome da conta no Spotify (`/v1/me`), para mostrar na interface.
    #[serde(default)]
    name: String,
    refresh_token: String,
    access_token: String,
    /// Segundos desde 1970.
    expires_at: u64,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Renova com folga de um minuto.
fn needs_refresh(expires_at: u64, now: u64) -> bool {
    expires_at < now + 60
}

pub struct WebApi {
    client_id: String,
    path: PathBuf,
    state: Mutex<Option<Stored>>,
    /// Held while the token is renewed. Spotify may answer with a new refresh token and void the old
    /// one: two renewals at once (playlists and likes are read together) could leave the void one on
    /// file, and the library would ask for the browser again.
    renewing: tokio::sync::Mutex<()>,
}

impl WebApi {
    /// `path`: onde guardar o login. Um login de outro Client ID é descartado.
    pub fn new(client_id: &str, path: &Path) -> Self {
        let client_id = client_id.trim().to_owned();
        let stored = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Stored>(&b).ok())
            .filter(|s| s.client_id == client_id && !s.refresh_token.is_empty() && s.scopes.iter().map(String::as_str).eq(SCOPES.iter().copied()));
        Self { client_id, path: path.to_owned(), state: Mutex::new(stored), renewing: Default::default() }
    }

    pub fn is_logged_in(&self) -> bool {
        self.lock().is_some()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Stored>> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn persist(&self, s: &Stored) {
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = self.path.with_extension("json.tmp");
        if let Ok(bytes) = serde_json::to_vec(s) {
            if std::fs::write(&tmp, bytes).is_ok() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
                }
                let _ = std::fs::rename(tmp, &self.path);
            }
        }
    }

    /// Abre o navegador para autorizar o app (uma vez).
    pub async fn login(&self) -> Result<(), WebError> {
        if !valid_client_id(&self.client_id) {
            return Err(WebError::NotConfigured);
        }
        let t = oauth::sign_in(&self.client_id, REDIRECT_URI, SCOPES).await.map_err(WebError::Login)?;
        let s = Stored {
            client_id: self.client_id.clone(),
            scopes: SCOPES.iter().map(|s| s.to_string()).collect(),
            name: String::new(),
            refresh_token: t.refresh_token,
            access_token: t.access_token,
            expires_at: now() + t.expires_at.saturating_duration_since(std::time::Instant::now()).as_secs(),
        };
        self.persist(&s);
        *self.lock() = Some(s);
        // o nome é só um enfeite útil: se falhar, a conta continua conectada
        let _ = self.me().await;
        Ok(())
    }

    /// Nome da conta (cache do login; consulta o Spotify se ainda não tem).
    pub fn name(&self) -> Option<String> {
        self.lock().as_ref().map(|s| s.name.clone()).filter(|n| !n.is_empty())
    }

    /// Consulta `/v1/me` e guarda o nome para as próximas aberturas.
    pub async fn me(&self) -> Result<String, WebError> {
        let json = self.get("https://api.spotify.com/v1/me", &[]).await?;
        let name = parse_me(&json);
        let updated = {
            let mut g = self.lock();
            g.as_mut().map(|s| {
                s.name = name.clone();
                s.clone()
            })
        };
        if let Some(s) = updated {
            self.persist(&s);
        }
        Ok(name)
    }

    /// Esquece o login guardado.
    pub fn logout(&self) {
        *self.lock() = None;
        let _ = std::fs::remove_file(&self.path);
    }

    async fn token(&self) -> Result<String, WebError> {
        let _turn = self.renewing.lock().await;
        let cur = self.lock().clone().ok_or(WebError::NotLoggedIn)?;
        if !needs_refresh(cur.expires_at, now()) {
            return Ok(cur.access_token);
        }
        let client = OAuthClientBuilder::new(&self.client_id, REDIRECT_URI, SCOPES.to_vec()).build().map_err(|e| WebError::Login(e.to_string()))?;
        // (the others wait for this one, so it may not wait without end)
        let t = tokio::time::timeout(Duration::from_secs(15), client.refresh_token_async(&cur.refresh_token))
            .await
            .map_err(|_| WebError::Http("Spotify did not answer".into()))?
            .map_err(|e| WebError::Login(e.to_string()))?;
        let s = Stored {
            client_id: self.client_id.clone(),
            scopes: cur.scopes.clone(),
            name: cur.name.clone(),
            // o Spotify nem sempre devolve um refresh token novo
            refresh_token: if t.refresh_token.is_empty() { cur.refresh_token } else { t.refresh_token },
            access_token: t.access_token.clone(),
            expires_at: now() + t.expires_at.saturating_duration_since(std::time::Instant::now()).as_secs(),
        };
        self.persist(&s);
        *self.lock() = Some(s);
        Ok(t.access_token)
    }

    async fn get(&self, url: &str, query: &[(&str, &str)]) -> Result<Value, WebError> {
        let token = self.token().await?;
        let url = url.to_owned();
        let query: Vec<(String, String)> = query.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        tokio::task::spawn_blocking(move || {
            let q: Vec<(&str, &str)> = query.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            get_json(&url, &token, &q)
        })
        .await
        .map_err(|e| WebError::Http(e.to_string()))?
    }

    /// Busca faixas, álbuns e artistas no catálogo.
    pub async fn search_all(&self, query: &str) -> Result<Found, WebError> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(Found::default());
        }
        let json = self.get("https://api.spotify.com/v1/search", &[("q", query), ("type", "track,album,artist"), ("limit", &SEARCH_LIMIT.to_string())]).await?;
        Ok(parse_found(&json))
    }

    /// As faixas de um álbum (com o nome e a capa do álbum).
    pub async fn album_tracks(&self, id: &str) -> Result<Vec<Track>, WebError> {
        let json = self.get(&format!("https://api.spotify.com/v1/albums/{id}"), &[]).await?;
        Ok(parse_album(&json))
    }

    /// As faixas mais tocadas de um artista: uma busca pelo nome, que não depende de
    /// endpoints que o Spotify tira de apps novos.
    pub async fn artist_tracks(&self, name: &str) -> Result<Vec<Track>, WebError> {
        let q = format!("artist:\"{}\"", name.replace('"', ""));
        let json = self.get("https://api.spotify.com/v1/search", &[("q", &q), ("type", "track"), ("limit", &SEARCH_LIMIT.to_string())]).await?;
        Ok(parse_search(&json).into_iter().filter(|t| t.artists.iter().any(|a| a.eq_ignore_ascii_case(name))).collect())
    }

    /// Busca faixas no catálogo.
    pub async fn search(&self, query: &str) -> Result<Vec<Track>, WebError> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(vec![]);
        }
        let json = self.get("https://api.spotify.com/v1/search", &[("q", query), ("type", "track"), ("limit", &SEARCH_LIMIT.to_string())]).await?;
        Ok(parse_search(&json))
    }

    /// Playlists da conta (próprias, seguidas e colaborativas).
    pub async fn playlists(&self) -> Result<Vec<PlaylistRef>, WebError> {
        let mut out = Vec::new();
        let mut url = "https://api.spotify.com/v1/me/playlists?limit=50".to_owned();
        for _ in 0..20 {
            let json = self.get(&url, &[]).await?;
            let (mut page, next) = parse_playlists(&json);
            out.append(&mut page);
            match next {
                Some(n) => url = n,
                None => break,
            }
        }
        Ok(out)
    }

    /// Uma página de músicas curtidas. `total` é o tamanho da coleção inteira.
    pub async fn liked(&self, offset: usize) -> Result<Page, WebError> {
        let json = self.get("https://api.spotify.com/v1/me/tracks", &[("limit", "50"), ("offset", &offset.to_string())]).await?;
        Ok(parse_tracks_page(&json, "track"))
    }

    /// Todas as faixas de uma playlist, até `max`.
    pub async fn playlist_tracks(&self, id: &str, max: usize) -> Result<Vec<Track>, WebError> {
        let mut out = Vec::new();
        // Spotify renamed `/tracks` to `/items`; try the new one when the old one is refused.
        let mut url = format!("https://api.spotify.com/v1/playlists/{id}/tracks?limit=100");
        let mut tried_items = false;
        while out.len() < max {
            let json = match self.get(&url, &[]).await {
                Err(WebError::Forbidden | WebError::Http(_)) if !tried_items && out.is_empty() => {
                    tried_items = true;
                    url = format!("https://api.spotify.com/v1/playlists/{id}/items?limit=100");
                    self.get(&url, &[]).await?
                }
                r => r?,
            };
            let page = parse_tracks_page(&json, "track");
            out.extend(page.tracks);
            match page.next {
                Some(n) => url = n,
                None => break,
            }
        }
        out.truncate(max);
        Ok(out)
    }
}

/// Uma playlist na lista de uma conta.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistRef {
    pub id: String,
    pub name: String,
    pub owner: String,
    pub tracks: u32,
}

/// Uma página de faixas, com o link da próxima.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub tracks: Vec<Track>,
    pub next: Option<String>,
    pub total: usize,
}

fn get_json(url: &str, token: &str, query: &[(&str, &str)]) -> Result<Value, WebError> {
    let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(Duration::from_secs(15))).build().into();
    let mut req = agent.get(url).header("Authorization", &format!("Bearer {token}"));
    for (k, v) in query {
        req = req.query(k, v);
    }
    let mut resp = req.call().map_err(|e| WebError::Http(e.to_string()))?;
    match resp.status().as_u16() {
        200 => resp.body_mut().read_json::<Value>().map_err(|e| WebError::Http(e.to_string())),
        429 => {
            let wait = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()).unwrap_or(30);
            Err(WebError::RateLimited(wait))
        }
        401 => Err(WebError::NotLoggedIn),
        403 => Err(WebError::Forbidden),
        code => Err(WebError::Http(format!("o Spotify respondeu {code}"))),
    }
}

pub fn parse_me(json: &Value) -> String {
    json["display_name"].as_str().filter(|n| !n.is_empty()).or_else(|| json["id"].as_str()).unwrap_or("").to_owned()
}

pub fn parse_playlists(json: &Value) -> (Vec<PlaylistRef>, Option<String>) {
    let items = json["items"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    Some(PlaylistRef {
                        id: p["id"].as_str()?.to_owned(),
                        name: p["name"].as_str()?.to_owned(),
                        owner: p["owner"]["display_name"].as_str().unwrap_or("").to_owned(),
                        // o Spotify chama o total de `tracks` e, em versões novas, `items`
                        tracks: p["tracks"]["total"].as_u64().or_else(|| p["items"]["total"].as_u64()).unwrap_or(0) as u32,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    (items, json["next"].as_str().map(str::to_owned))
}

/// Página de `/me/tracks` ou `/playlists/{id}/tracks`: cada item guarda a
/// faixa em `track` (ou `item`, nome mais novo). Episódios, faixas locais e
/// itens nulos ficam de fora.
pub fn parse_tracks_page(json: &Value, key: &str) -> Page {
    let tracks = json["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|it| {
                    let t = if it[key].is_object() { &it[key] } else { &it["item"] };
                    if t["is_local"].as_bool() == Some(true) {
                        return None;
                    }
                    track_from(t)
                })
                .collect()
        })
        .unwrap_or_default();
    Page { tracks, next: json["next"].as_str().map(str::to_owned), total: json["total"].as_u64().unwrap_or(0) as usize }
}

fn track_from(t: &Value) -> Option<Track> {
    let uri = t["uri"].as_str().filter(|u| u.starts_with("spotify:track:"))?;
    let artists: Vec<&str> = t["artists"].as_array()?.iter().filter_map(|a| a["name"].as_str()).collect();
    let mut track = Track::spotify(uri, t["name"].as_str()?, &artists, t["album"]["name"].as_str().unwrap_or(""), t["duration_ms"].as_u64().unwrap_or(0) as u32);
    track.cover_url = smallest_cover(&t["album"]["images"]);
    Some(track)
}

/// Resposta de `/v1/search?type=track` → faixas da biblioteca. Itens sem URI
/// ou nulos (o Spotify às vezes manda `null`) são ignorados.
pub fn parse_search(json: &Value) -> Vec<Track> {
    json["tracks"]["items"].as_array().map(|items| items.iter().filter_map(track_from).collect()).unwrap_or_default()
}

/// Um álbum ou artista achado na busca.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub id: String,
    pub name: String,
    /// Do álbum: o artista; do artista: vazio.
    pub by: String,
}

/// O que uma busca achou.
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub tracks: Vec<Track>,
    pub albums: Vec<Hit>,
    pub artists: Vec<Hit>,
}

fn hits(json: &Value, key: &str) -> Vec<Hit> {
    json[key]["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|a| {
                    let by = a["artists"].as_array().map(|x| x.iter().filter_map(|a| a["name"].as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
                    Some(Hit { id: a["id"].as_str()?.to_owned(), name: a["name"].as_str()?.to_owned(), by })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Resposta de `/v1/search?type=track,album,artist`.
pub fn parse_found(json: &Value) -> Found {
    Found { tracks: parse_search(json), albums: hits(json, "albums"), artists: hits(json, "artists") }
}

/// Resposta de `/v1/albums/{id}`: as faixas, com o álbum posto em cada uma.
pub fn parse_album(json: &Value) -> Vec<Track> {
    let album = json["name"].as_str().unwrap_or("");
    let cover = smallest_cover(&json["images"]);
    json["tracks"]["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|t| {
                    let uri = t["uri"].as_str().filter(|u| u.starts_with("spotify:track:"))?;
                    let artists: Vec<&str> = t["artists"].as_array()?.iter().filter_map(|a| a["name"].as_str()).collect();
                    let mut track = Track::spotify(uri, t["name"].as_str()?, &artists, album, t["duration_ms"].as_u64().unwrap_or(0) as u32);
                    track.cover_url = cover.clone();
                    Some(track)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The URL of the smallest album image (Spotify lists 640, 300 and 64 px; the
/// deck only needs the 64 px one). Without widths the last one is taken.
fn smallest_cover(images: &Value) -> Option<String> {
    images.as_array()?.iter().rev().filter(|i| i["url"].is_string()).min_by_key(|i| i["width"].as_u64().unwrap_or(u64::MAX)).and_then(|i| i["url"].as_str()).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn client_id_must_be_32_hex() {
        assert!(valid_client_id("65b708073fc0480ea92a077233ca87bd"));
        assert!(valid_client_id("  65B708073FC0480EA92A077233CA87BD \n"));
        for bad in ["", "abc", "65b708073fc0480ea92a077233ca87b", "65b708073fc0480ea92a077233ca87bz", "65b708073fc0480ea92a077233ca87bd0"] {
            assert!(!valid_client_id(bad), "{bad}");
        }
    }

    #[test]
    fn parses_search_and_skips_broken_items() {
        let j = json!({"tracks": {"items": [
            {"uri": "spotify:track:1", "name": "Águas de Março", "duration_ms": 180000,
             "artists": [{"name": "Elis Regina"}, {"name": "Tom Jobim"}],
             "album": {"name": "Elis & Tom", "images": [{"url": "https://i/1.jpg"}, {"url": "https://i/2.jpg"}]}},
            null,
            {"uri": "spotify:episode:9", "name": "Podcast", "artists": [], "album": {}},
            {"uri": "spotify:track:3", "name": "Sem álbum", "artists": [{"name": "X"}], "album": {}}
        ]}});
        let t = parse_search(&j);
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].title, "Águas de Março");
        assert_eq!(t[0].artist_line(), "Elis Regina, Tom Jobim");
        assert_eq!(t[0].album, "Elis & Tom");
        assert_eq!(t[0].duration_ms, 180_000);
        assert_eq!(t[0].cover_url.as_deref(), Some("https://i/2.jpg"));
        let sized = json!([{"url": "big", "width": 640}, {"url": "small", "width": 64}, {"url": "mid", "width": 300}]);
        assert_eq!(smallest_cover(&sized).as_deref(), Some("small"));
        assert_eq!(smallest_cover(&json!([])), None);
        assert_eq!(t[1].id, "spotify:track:3");
        assert!(parse_search(&json!({})).is_empty());
    }

    #[test]
    fn parses_account_name_playlists_and_saved_tracks() {
        assert_eq!(parse_me(&json!({"display_name": "Frederico", "id": "f"})), "Frederico");
        assert_eq!(parse_me(&json!({"display_name": "", "id": "ana123"})), "ana123");

        let (pl, next) = parse_playlists(&json!({"items": [
            {"id": "p1", "name": "Sábado", "owner": {"display_name": "Ana"}, "tracks": {"total": 42}},
            null,
            {"id": "p2", "name": "Novo formato", "owner": {}, "items": {"total": 7}}
        ], "next": "https://api.spotify.com/v1/me/playlists?offset=50"}));
        assert_eq!(pl.len(), 2);
        assert_eq!((pl[0].name.as_str(), pl[0].owner.as_str(), pl[0].tracks), ("Sábado", "Ana", 42));
        assert_eq!(pl[1].tracks, 7);
        assert!(next.is_some());

        let t = |uri: &str, name: &str| json!({"uri": uri, "name": name, "duration_ms": 1000, "artists": [{"name": "X"}], "album": {"name": "Y"}});
        let page = parse_tracks_page(&json!({"total": 300, "next": null, "items": [
            {"track": t("spotify:track:1", "Curtida")},
            {"item": t("spotify:track:2", "Nome novo")},
            {"track": null},
            {"track": {"is_local": true, "uri": "spotify:local:a:b:c:1", "name": "Local", "artists": [], "album": {}}},
            {"track": {"uri": "spotify:episode:9", "name": "Ep", "artists": [], "album": {}}}
        ]}), "track");
        assert_eq!(page.tracks.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["Curtida", "Nome novo"]);
        assert_eq!((page.total, page.next), (300, None));
    }

    #[test]
    fn refresh_has_a_minute_of_slack() {
        assert!(needs_refresh(1000, 1000));
        assert!(needs_refresh(1059, 1000));
        assert!(!needs_refresh(1061, 1000));
    }

    #[test]
    fn login_of_another_client_id_is_dropped_and_logout_forgets() {
        let dir = std::env::temp_dir().join(format!("djweb-{}", std::process::id()));
        let path = dir.join("webapi.json");
        let id = "65b708073fc0480ea92a077233ca87bd";
        let api = WebApi::new(id, &path);
        assert!(!api.is_logged_in());
        api.persist(&Stored { client_id: id.into(), scopes: SCOPES.iter().map(|s| s.to_string()).collect(), name: "Ana".into(), refresh_token: "r".into(), access_token: "a".into(), expires_at: 1 });
        assert!(WebApi::new(id, &path).is_logged_in());
        assert!(!WebApi::new("00000000000000000000000000000000", &path).is_logged_in());
        assert_eq!(WebApi::new(id, &path).name().as_deref(), Some("Ana"));
        // um login de antes dos escopos novos não vale
        api.persist(&Stored { client_id: id.into(), scopes: vec![], name: "x".into(), refresh_token: "r".into(), access_token: "a".into(), expires_at: 1 });
        assert!(!WebApi::new(id, &path).is_logged_in());
        let api = WebApi::new(id, &path);
        api.persist(&Stored { client_id: id.into(), scopes: SCOPES.iter().map(|s| s.to_string()).collect(), name: "Ana".into(), refresh_token: "r".into(), access_token: "a".into(), expires_at: 1 });
        let api = WebApi::new(id, &path);
        api.logout();
        assert!(!path.exists() && !api.is_logged_in());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn parses_albums_artists_and_album_tracks() {
        let j = json!({"tracks": {"items": []},
            "albums": {"items": [{"id": "a1", "name": "Elis & Tom", "artists": [{"name": "Elis Regina"}, {"name": "Tom Jobim"}]}, {"name": "no id"}]},
            "artists": {"items": [{"id": "r1", "name": "Elis Regina"}]}});
        let f = parse_found(&j);
        assert_eq!(f.albums, vec![Hit { id: "a1".into(), name: "Elis & Tom".into(), by: "Elis Regina, Tom Jobim".into() }]);
        assert_eq!(f.artists[0].name, "Elis Regina");
        let album = json!({"name": "Elis & Tom", "images": [{"url": "https://i/1.jpg", "width": 64}],
            "tracks": {"items": [{"uri": "spotify:track:9", "name": "Águas", "duration_ms": 1000, "artists": [{"name": "Elis Regina"}]}]}});
        let t = parse_album(&album);
        assert_eq!((t[0].album.as_str(), t[0].cover_url.as_deref()), ("Elis & Tom", Some("https://i/1.jpg")));
    }
}
