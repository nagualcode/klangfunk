//! Entende o que o usuário cola: link do app/web ou URI do Spotify.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Track,
    Playlist,
    Album,
}

/// `(tipo, id base62)` de `spotify:track:ID`, `https://open.spotify.com/track/ID?si=…`
/// (com ou sem prefixo de idioma, ex.: `/intl-pt/track/ID`).
pub fn parse(input: &str) -> Option<(Kind, String)> {
    let s = input.trim();
    let parts: Vec<&str> = if let Some(rest) = s.strip_prefix("spotify:") {
        rest.split(':').collect()
    } else {
        let rest = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://"))?;
        let rest = rest.strip_prefix("open.spotify.com/")?;
        rest.split(['?', '#']).next()?.split('/').filter(|p| !p.starts_with("intl-")).collect()
    };
    let (kind, id) = match parts.as_slice() {
        [k, id] => (*k, *id),
        // spotify:user:fulano:playlist:ID
        ["user", _, k, id] => (*k, *id),
        _ => return None,
    };
    let kind = match kind {
        "track" => Kind::Track,
        "playlist" => Kind::Playlist,
        "album" => Kind::Album,
        _ => return None,
    };
    (id.len() == 22 && id.chars().all(|c| c.is_ascii_alphanumeric())).then(|| (kind, id.to_owned()))
}

pub fn uri(kind: Kind, id: &str) -> String {
    let k = match kind {
        Kind::Track => "track",
        Kind::Playlist => "playlist",
        Kind::Album => "album",
    };
    format!("spotify:{k}:{id}")
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "4uLU6hMCjMI75M1A2tKUQC";

    #[test]
    fn parses_uris_and_links() {
        for s in [
            format!("spotify:track:{ID}"),
            format!("https://open.spotify.com/track/{ID}"),
            format!("https://open.spotify.com/track/{ID}?si=abc123"),
            format!("  https://open.spotify.com/intl-pt/track/{ID}?si=x  "),
        ] {
            assert_eq!(parse(&s), Some((Kind::Track, ID.to_owned())), "{s}");
        }
        assert_eq!(parse(&format!("spotify:user:fulano:playlist:{ID}")), Some((Kind::Playlist, ID.to_owned())));
        assert_eq!(parse(&format!("https://open.spotify.com/album/{ID}")), Some((Kind::Album, ID.to_owned())));
    }

    #[test]
    fn rejects_other_things() {
        for s in ["", "banana", "spotify:artist:4uLU6hMCjMI75M1A2tKUQC", "spotify:track:curto", "https://example.com/track/4uLU6hMCjMI75M1A2tKUQC", "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQ!"] {
            assert_eq!(parse(s), None, "{s}");
        }
    }

    #[test]
    fn builds_uri() {
        assert_eq!(uri(Kind::Playlist, ID), format!("spotify:playlist:{ID}"));
    }
}
