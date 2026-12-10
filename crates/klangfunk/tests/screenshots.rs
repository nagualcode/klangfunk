//! Offscreen renders of the whole window (never on the person's screen).
//!   SHOT_DIR=/some/dir cargo test -p klangfunk --release --test screenshots -- --ignored --nocapture

use klangfunk::App;
use eframe::egui::{self, Vec2};
use egui_kittest::Harness;

fn shoot(name: &str, size: Vec2, dark: bool) {
    shoot_menu(name, size, dark, "");
}

fn shoot_menu(name: &str, size: Vec2, dark: bool, menu: &'static str) {
    shoot_full(name, size, dark, menu, 1.0);
}

fn shoot_full(name: &str, size: Vec2, dark: bool, menu: &'static str, ppp: f32) {
    let dir = std::env::var("SHOT_DIR").unwrap_or_else(|_| "target/shots".into());
    std::fs::create_dir_all(&dir).unwrap();
    let mut app: Option<App> = None;
    let mut h = Harness::builder().with_size(size).with_pixels_per_point(ppp).wgpu().build_ui_state(
        move |ui, app: &mut Option<App>| {
            ui.ctx().set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
            let a = app.get_or_insert_with(|| {
                let mut a = App::demo(ui.ctx());
                a.demo_menu("");
                a
            });
            if !menu.is_empty() && ui.ctx().cumulative_pass_nr() == 3 {
                a.demo_menu(menu);
            }
            a.show(ui);
        },
        std::mem::take(&mut app),
    );
    for _ in 0..10 {
        h.step();
    }
    let img = h.render().expect("render");
    img.save(format!("{dir}/{name}.png")).unwrap();
}

#[test]
#[ignore]
fn screenshots() {
    shoot("main", Vec2::new(1240.0, 800.0), false);
    shoot("main_dark", Vec2::new(1240.0, 800.0), true);
    shoot("min", Vec2::new(1200.0, 720.0), false);
    shoot_menu("playlist", Vec2::new(1240.0, 800.0), false, "playlist");
    shoot_menu("playlist_delete", Vec2::new(1240.0, 800.0), false, "playlist-delete");
    shoot_menu("playlist_rename", Vec2::new(1240.0, 800.0), true, "playlist-rename");
    shoot_menu("zoom200", Vec2::new(1240.0, 800.0), false, "zoom");
    shoot_menu("leds", Vec2::new(1240.0, 800.0), false, "leds");
    shoot_menu("learn", Vec2::new(1240.0, 800.0), false, "learn");
    shoot_menu("menu_app", Vec2::new(1240.0, 1300.0), false, "app");
    shoot_menu("menu_deck_a", Vec2::new(1240.0, 800.0), false, "deck-a");
    shoot_menu("menu_deck_b_dark", Vec2::new(1240.0, 800.0), true, "deck-b");
    shoot_full("linux_hidpi", Vec2::new(1280.0, 720.0), false, "", 2.0);
    shoot("wide", Vec2::new(1500.0, 900.0), false);
}

/// CPU cost of one UI frame (layout, no GPU): `-- --ignored --nocapture frame_cost`
#[test]
#[ignore]
fn frame_cost() {
    let mut h = Harness::builder().with_size(Vec2::new(1240.0, 800.0)).build_ui_state(
        |ui, app: &mut Option<App>| {
            let a = app.get_or_insert_with(|| {
                let mut a = App::demo(ui.ctx());
                a.demo_bulk(5000);
                a
            });
            a.show(ui);
        },
        None,
    );
    for _ in 0..20 {
        h.step();
    }
    let n = 300;
    let t = std::time::Instant::now();
    for _ in 0..n {
        h.step();
    }
    let ms = t.elapsed().as_secs_f64() * 1000.0 / n as f64;
    println!("frame: {ms:.2} ms per frame -> {:.1}% of one core at 30 fps", ms * 30.0 / 10.0);
}
