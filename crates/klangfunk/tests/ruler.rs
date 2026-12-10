//! The zoom ruler, driven with the mouse in an offscreen window.

use klangfunk::App;
use eframe::egui::{self, Pos2, Vec2, pos2};
use egui_kittest::{Harness, kittest::Queryable};

fn press(h: &mut Harness<'_, Option<App>>, at: Pos2, down: bool) {
    h.event(egui::Event::PointerMoved(at));
    h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: down, modifiers: Default::default() });
    h.step();
    h.step();
}

#[test]
fn the_ruler_sits_at_the_right_margin_follows_a_drag_and_closes_only_outside() {
    let mut h = Harness::builder().with_size(Vec2::new(1240.0, 800.0)).build_ui_state(
        |ui, app: &mut Option<App>| {
            app.get_or_insert_with(|| App::demo(ui.ctx())).show(ui);
        },
        None,
    );
    let zoom = |h: &Harness<'_, Option<App>>| h.state().as_ref().unwrap().library_zoom();
    let settle = |h: &mut Harness<'_, Option<App>>| {
        for _ in 0..4 {
            h.step();
        }
    };
    settle(&mut h);
    let button = h.get_by_label_contains("Zoom of the library").rect();
    assert!(button.right() > 1240.0 - 24.0, "the button is at the right margin: {button:?}");
    press(&mut h, button.center(), true);
    press(&mut h, button.center(), false);
    settle(&mut h);
    let ruler = h.get_by_label("Zoom ruler").rect();
    assert!(ruler.right() > 1240.0 - 8.0 && ruler.right() <= 1240.0, "{ruler:?}");
    // drag from the middle upwards: the zoom follows, and the ruler does not move
    let x = ruler.center().x;
    press(&mut h, pos2(x, ruler.center().y), true);
    let mid = zoom(&h);
    let mut last = mid;
    for k in 1..=8 {
        h.event(egui::Event::PointerMoved(pos2(x, ruler.center().y - k as f32 * 15.0)));
        h.step();
        h.step();
        assert!(zoom(&h) >= last - 1e-4, "step {k}: {} after {last}", zoom(&h));
        last = zoom(&h);
        assert_eq!(h.get_by_label("Zoom ruler").rect(), ruler, "the ruler holds still during the drag");
    }
    assert!(last > mid * 1.5, "dragged from {mid} to {last}");
    press(&mut h, pos2(x, ruler.center().y - 120.0), false);
    settle(&mut h);
    assert!(h.query_by_label("Zoom ruler").is_some(), "letting go keeps it open");
    // a click on it keeps it open
    press(&mut h, ruler.center(), true);
    press(&mut h, ruler.center(), false);
    settle(&mut h);
    assert!(h.query_by_label("Zoom ruler").is_some(), "a click on it keeps it open");
    if let Ok(dir) = std::env::var("SHOT_DIR") {
        if let Ok(img) = h.render() {
            img.save(format!("{dir}/ruler_open.png")).unwrap();
        }
    }
    // a click outside closes it
    press(&mut h, pos2(300.0, 200.0), true);
    press(&mut h, pos2(300.0, 200.0), false);
    settle(&mut h);
    assert!(h.query_by_label("Zoom ruler").is_none(), "a click outside closes it");
}
