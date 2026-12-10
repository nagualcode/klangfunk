fn main() -> eframe::Result {
    // Two TLS back ends are linked in (librespot and the Web API client), so pick one.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default().with_inner_size([1240.0, 800.0]).with_min_inner_size([1200.0, 720.0]),
        ..Default::default()
    };
    eframe::run_native("DJ Shuffle", options, Box::new(|cc| Ok(Box::new(djshuffle::App::new(cc)))))
}
