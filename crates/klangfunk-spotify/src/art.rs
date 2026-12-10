//! Album art: one small image per song, downloaded on demand.
//! The image URLs come from the Web API answers; the download itself is a plain
//! HTTPS GET on Spotify's image CDN and sends no login or Client ID.

use std::time::Duration;

/// Covers are 64 px JPEGs of a few KB; anything much bigger is not one.
const MAX_BYTES: u64 = 512 * 1024;

pub fn download_cover(url: &str) -> Result<Vec<u8>, String> {
    if !url.starts_with("https://") {
        return Err("not an https address".into());
    }
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(10))).build().into();
    let mut resp = agent.get(url).call().map_err(|e| e.to_string())?;
    resp.body_mut().with_config().limit(MAX_BYTES).read_to_vec().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_https_is_fetched() {
        assert!(super::download_cover("http://example.com/a.jpg").is_err());
        assert!(super::download_cover("file:///etc/passwd").is_err());
    }
}
