//! Writes the logo files from the geometry in `logo.rs`:
//!
//!   cargo run -p klangfunk --example logo_svg -- <output dir>
//!
//! icon.svg (the K on the night room), wordmark-night.svg and wordmark-day.svg.

use klangfunk::logo::{CAP, ICON_W, icon_k, svg_group, wordmark};

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| ".".into()));
    std::fs::create_dir_all(&dir).unwrap();
    let night = (klangfunk::theme::hex(klangfunk::theme::DARK.paper), klangfunk::theme::hex(klangfunk::theme::DARK.ink), klangfunk::theme::hex(klangfunk::theme::DARK.a), klangfunk::theme::hex(klangfunk::theme::DARK.b));
    let day = (klangfunk::theme::hex(klangfunk::theme::LIGHT.paper), klangfunk::theme::hex(klangfunk::theme::LIGHT.ink), klangfunk::theme::hex(klangfunk::theme::LIGHT.a), klangfunk::theme::hex(klangfunk::theme::LIGHT.b));

    // icon: 128 x 128, the K at 78 % of the height, centred
    let s = 128.0 * 0.62 / CAP;
    let (ox, oy) = ((128.0 - ICON_W * s) / 2.0, (128.0 - CAP * s) / 2.0);
    let body = svg_group(&icon_k(), &night.1, &night.2, &night.3);
    let icon = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"128\" height=\"128\" viewBox=\"0 0 128 128\">\n<rect width=\"128\" height=\"128\" fill=\"{}\"/>\n<g transform=\"translate({ox:.2} {oy:.2}) scale({s:.4})\">\n{body}</g>\n</svg>\n", night.0);
    std::fs::write(dir.join("icon.svg"), icon).unwrap();

    for (name, c) in [("wordmark-night.svg", &night), ("wordmark-day.svg", &day)] {
        let (prims, w) = wordmark();
        let pad = 2.0;
        let body = svg_group(&prims, &c.1, &c.2, &c.3);
        let (vw, vh) = (w + 2.0 * pad, CAP + 2.0 * pad + 1.7);
        let svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{:.0}\" height=\"{:.0}\" viewBox=\"0 0 {vw:.2} {vh:.2}\">\n<rect width=\"100%\" height=\"100%\" fill=\"{}\"/>\n<g transform=\"translate({pad} {:.2})\">\n{body}</g>\n</svg>\n", vw * 16.0, vh * 16.0, c.0, pad + 0.85);
        std::fs::write(dir.join(name), svg).unwrap();
    }
}
