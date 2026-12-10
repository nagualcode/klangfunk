//! Album art on the disc: fetched in the background, kept on disk, shown as a
//! texture. Nothing here blocks the interface.

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::mpsc::{Receiver, Sender, channel},
};

enum State {
    Loading,
    Ready(TextureHandle),
    Failed,
}

pub struct ArtCache {
    dir: Option<PathBuf>,
    state: HashMap<String, State>,
    tx: Sender<(String, Result<ColorImage, String>)>,
    rx: Receiver<(String, Result<ColorImage, String>)>,
}

impl ArtCache {
    pub fn new(data_dir: Option<PathBuf>) -> Self {
        let (tx, rx) = channel();
        Self { dir: data_dir.map(|d| d.join("art")), state: HashMap::new(), tx, rx }
    }

    /// The texture for `url`, starting its download the first time it is asked for.
    pub fn get(&mut self, ctx: &egui::Context, url: &str) -> Option<&TextureHandle> {
        while let Ok((u, r)) = self.rx.try_recv() {
            self.state.insert(
                u.clone(),
                match r {
                    Ok(img) => State::Ready(ctx.load_texture(format!("art-{u}"), img, TextureOptions::LINEAR)),
                    Err(_) => State::Failed,
                },
            );
            ctx.request_repaint();
        }
        if !self.state.contains_key(url) {
            self.state.insert(url.to_owned(), State::Loading);
            let (url, tx, file) = (url.to_owned(), self.tx.clone(), self.dir.as_ref().map(|d| d.join(file_name(url))));
            std::thread::spawn(move || {
                let _ = tx.send((url.clone(), fetch(&url, file)));
            });
        }
        match self.state.get(url) {
            Some(State::Ready(t)) => Some(t),
            _ => None,
        }
    }

    /// Forgets every cover, in memory and on disk.
    pub fn clear(&mut self) {
        self.state.clear();
        if let Some(d) = &self.dir {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// Puts a ready-made cover in place of a download (screenshots and tests).
    #[doc(hidden)]
    pub fn preload(&mut self, ctx: &egui::Context, url: &str, img: ColorImage) {
        self.state.insert(url.to_owned(), State::Ready(ctx.load_texture(format!("art-{url}"), img, TextureOptions::LINEAR)));
    }
}

/// A stable, harmless file name for a URL (FNV-1a).
fn file_name(url: &str) -> String {
    let h = url.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    format!("{h:016x}.jpg")
}

/// Spotify's image CDN names the three sizes of one cover by a prefix of the id:
/// `ab67616d0000b273…` is 640 px, `…00001e02…` 300 px, `…00004851…` 64 px, the same
/// hash after it. A song saved by an older version holds the big one; the small
/// one is asked for first. (The prefixes are not documented: if it is not there,
/// the saved address is used.)
pub fn smallest_url(url: &str) -> Option<String> {
    const SMALL: &str = "ab67616d00004851";
    let host = url.starts_with("https://i.scdn.co/image/");
    ["ab67616d0000b273", "ab67616d00001e02"].iter().find(|p| host && url.contains(*p)).map(|p| url.replacen(p, SMALL, 1))
}

fn fetch(url: &str, file: Option<PathBuf>) -> Result<ColorImage, String> {
    let bytes = match file.as_ref().and_then(|f| std::fs::read(f).ok()) {
        Some(b) if !b.is_empty() => b,
        _ => {
            let b = match smallest_url(url).map(|s| klangfunk_spotify::art::download_cover(&s)) {
                Some(Ok(b)) if decode(&b).is_ok() => b,
                _ => klangfunk_spotify::art::download_cover(url)?,
            };
            if let Some(f) = &file {
                if let Some(dir) = f.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(f, &b);
            }
            b
        }
    };
    decode(&bytes)
}

/// A JPEG into an image no bigger than 128 px on a side (a 640 px cover saved
/// by an older version is shrunk, so memory stays small).
fn decode(bytes: &[u8]) -> Result<ColorImage, String> {
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg).map_err(|e| e.to_string())?;
    let img = if img.width().max(img.height()) > 128 { img.resize(128, 128, image::imageops::FilterType::Triangle) } else { img };
    let rgba = img.to_rgba8();
    Ok(ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 4) as u8, (y * 4) as u8, 90]));
        let mut out = std::io::Cursor::new(vec![]);
        img.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
        out.into_inner()
    }

    #[test]
    fn a_64px_cover_decodes_as_is_and_a_big_one_is_shrunk() {
        assert_eq!(decode(&jpeg(64, 64)).unwrap().size, [64, 64]);
        assert_eq!(decode(&jpeg(640, 640)).unwrap().size, [128, 128]);
        assert!(decode(b"not an image").is_err());
    }

    #[test]
    fn an_old_big_cover_address_is_turned_into_the_64px_one_and_others_are_left_alone() {
        assert_eq!(smallest_url("https://i.scdn.co/image/ab67616d0000b273deadbeef").as_deref(), Some("https://i.scdn.co/image/ab67616d00004851deadbeef"));
        assert_eq!(smallest_url("https://i.scdn.co/image/ab67616d00001e02cafe").as_deref(), Some("https://i.scdn.co/image/ab67616d00004851cafe"));
        assert_eq!(smallest_url("https://i.scdn.co/image/ab67616d00004851cafe"), None);
        assert_eq!(smallest_url("https://example.com/ab67616d0000b273x.jpg"), None, "only Spotify's own CDN");
    }

    #[test]
    fn file_names_are_stable_and_plain() {
        let a = file_name("https://i.scdn.co/image/abc");
        assert_eq!(a, file_name("https://i.scdn.co/image/abc"));
        assert_ne!(a, file_name("https://i.scdn.co/image/abd"));
        assert!(a.chars().all(|c| c.is_ascii_hexdigit() || c == '.' || c == 'j' || c == 'p' || c == 'g'));
    }
}
