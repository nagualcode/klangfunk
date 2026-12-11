//! The name, drawn instead of typeset: each letter is built from bars and arcs
//! on one grid, so the shapes can carry the meaning of the word. One source of
//! truth: the app paints it with egui, `examples/logo_svg.rs` writes the same
//! geometry as SVG for the icon and the README.
//!
//! * **KLANG** stands on the line, evenly spaced: the steady beat.
//! * **FUNK** is syncopated: its letters sit off the line, up, down, up, down.
//! * **G** is a record: a groove ring, the tonearm running to a spindle.
//! * **A** is a peak, **U** a cup (a speaker, a cradle for the low end).
//! * The first **K** ends in the circle of deck A, the last in the square of deck B:
//!   the word starts on one deck and finishes on the other.

use crate::theme::Pal;
use eframe::egui::{Color32, Painter, Pos2, Shape, Stroke, pos2};
use std::f32::consts::PI;

/// Cap height of every letter, in grid units.
pub const CAP: f32 = 7.0;
/// Stroke weight.
const W: f32 = 1.7;
/// Space between letters, and between the two words.
const GAP: f32 = 1.5;
const WORD_GAP: f32 = 3.6;
/// How far the letters of FUNK leave the line.
const SYNC: f32 = 0.85;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Ink,
    A,
    B,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Prim {
    /// An open path with a stroke weight (flat ends).
    Line { pts: Vec<(f32, f32)>, w: f32, role: Role },
    Disc { c: (f32, f32), r: f32, role: Role },
    Square { c: (f32, f32), s: f32, role: Role },
    /// A filled polygon: a diagonal bar with horizontal ends, as in type.
    Poly { pts: Vec<(f32, f32)>, role: Role },
}

fn line(pts: &[(f32, f32)]) -> Prim {
    Prim::Line { pts: pts.to_vec(), w: W, role: Role::Ink }
}

/// A diagonal bar of the stroke weight whose ends are cut horizontally.
fn diag(x1: f32, y1: f32, x2: f32, y2: f32) -> Prim {
    let (dx, dy) = (x2 - x1, y2 - y1);
    let e = W * (dx * dx + dy * dy).sqrt() / dy.abs() / 2.0;
    Prim::Poly { pts: vec![(x1 - e, y1), (x1 + e, y1), (x2 + e, y2), (x2 - e, y2)], role: Role::Ink }
}

/// An arm of the K: it leaves the stem at (`sx`, `sy`) with a vertical edge
/// (hidden inside the stem) and ends on the line `y = ey` with a horizontal cut.
fn arm(sx: f32, sy: f32, ex: f32, ey: f32) -> Prim {
    let (dx, dy) = (ex - sx, ey - sy);
    let hv = W * (dx * dx + dy * dy).sqrt() / dx / 2.0;
    let m = dy / dx;
    // the two edges are the centre line moved up and down by `hv`; each meets the cut line `y = ey`
    let (x_top, x_bottom) = (sx + (ey - sy + hv) / m, sx + (ey - sy - hv) / m);
    Prim::Poly { pts: vec![(sx, sy - hv), (x_top, ey), (x_bottom, ey), (sx, sy + hv)], role: Role::Ink }
}

/// Points along an arc (angles in degrees, y down, 0° = right, 90° = down).
fn arc(c: (f32, f32), r: f32, from: f32, to: f32) -> Vec<(f32, f32)> {
    let n = ((to - from).abs() / 6.0).ceil().max(2.0) as usize;
    (0..=n).map(|i| from + (to - from) * i as f32 / n as f32).map(|d| (c.0 + r * (d * PI / 180.0).cos(), c.1 + r * (d * PI / 180.0).sin())).collect()
}

fn shift(prims: Vec<Prim>, dx: f32, dy: f32) -> Vec<Prim> {
    prims
        .into_iter()
        .map(|p| match p {
            Prim::Line { pts, w, role } => Prim::Line { pts: pts.into_iter().map(|(x, y)| (x + dx, y + dy)).collect(), w, role },
            Prim::Disc { c, r, role } => Prim::Disc { c: (c.0 + dx, c.1 + dy), r, role },
            Prim::Square { c, s, role } => Prim::Square { c: (c.0 + dx, c.1 + dy), s, role },
            Prim::Poly { pts, role } => Prim::Poly { pts: pts.into_iter().map(|(x, y)| (x + dx, y + dy)).collect(), role },
        })
        .collect()
}

/// One letter: its shapes and its advance width. `tip` tells a K whether its
/// arms end in the circle (A) and the square (B).
fn letter(ch: char, tip: (Option<Role>, Option<Role>)) -> (Vec<Prim>, f32) {
    let h = W / 2.0;
    match ch {
        'K' => {
            let mut v = vec![line(&[(h, 0.0), (h, CAP)])];
            // the upper arm may end in deck A's circle, the lower one in deck B's square
            match tip.0 {
                Some(Role::A) => {
                    v.push(line(&[(1.0, 3.9), (4.9, 1.15)]));
                    v.push(Prim::Disc { c: (4.9, 1.15), r: 1.15, role: Role::A });
                }
                _ => v.push(arm(1.0, 3.9, 5.0, 0.0)),
            }
            match tip.1 {
                Some(Role::B) => {
                    v.push(line(&[(1.9, 3.3), (4.9, CAP - 1.15)]));
                    v.push(Prim::Square { c: (4.9, CAP - 1.15), s: 2.3, role: Role::B });
                }
                _ => v.push(arm(1.9, 3.3, 5.0, CAP)),
            }
            (v, 6.2)
        }
        'L' => (vec![line(&[(h, 0.0), (h, CAP)]), line(&[(0.0, CAP - h), (4.2, CAP - h)])], 4.2),
        'A' => (vec![diag(0.9, CAP, 2.9, 0.0), diag(4.9, CAP, 2.9, 0.0), line(&[(1.4, 4.9), (4.4, 4.9)])], 5.8),
        'N' => (vec![line(&[(h, 0.0), (h, CAP)]), line(&[(4.7, 0.0), (4.7, CAP)]), diag(h + 0.1, 0.0, 4.7 - 0.1, CAP)], 5.55),
        // a record: the groove, the tonearm to the spindle
        'G' => {
            let c = (CAP / 2.0, CAP / 2.0);
            let gw = 1.45;
            let r = CAP / 2.0 - gw / 2.0;
            let ring = Prim::Line { pts: arc(c, r, -34.0, -360.0), w: gw, role: Role::Ink };
            let arm = Prim::Line { pts: vec![(c.0 + r, c.1), (c.0 + 1.35, c.1)], w: 1.15, role: Role::Ink };
            (vec![ring, arm, Prim::Disc { c, r: 0.62, role: Role::Ink }], CAP)
        }
        'F' => (vec![line(&[(h, 0.0), (h, CAP)]), line(&[(0.0, h), (4.6, h)]), line(&[(0.0, 3.5), (3.5, 3.5)])], 4.6),
        'U' => {
            let r = 2.1;
            let (l, rt, cy) = (h, h + 2.0 * r, CAP - r - h);
            let mut path = vec![(l, 0.0)];
            path.extend(arc(((l + rt) / 2.0, cy), r, 180.0, 0.0));
            path.push((rt, 0.0));
            (vec![line(&path)], rt + h)
        }
        _ => (vec![], 4.0),
    }
}

/// The whole word on one line, in grid units: shapes and total width.
pub fn wordmark() -> (Vec<Prim>, f32) {
    let mut out = vec![];
    let mut x = 0.0;
    let mut place = |ch: char, tip: (Option<Role>, Option<Role>), dy: f32, x: &mut f32, gap: f32| {
        let (p, w) = letter(ch, tip);
        out.extend(shift(p, *x, dy));
        *x += w + gap;
    };
    for (i, ch) in "KLANG".chars().enumerate() {
        place(ch, (if i == 0 { Some(Role::A) } else { None }, None), 0.0, &mut x, GAP);
    }
    x += WORD_GAP - GAP;
    for (i, ch) in "FUNK".chars().enumerate() {
        let dy = if i % 2 == 0 { -SYNC } else { SYNC };
        place(ch, (None, if i == 3 { Some(Role::B) } else { None }), dy, &mut x, GAP);
    }
    (out, x - GAP)
}

/// The icon: the K that joins the two decks (circle above, square below).
/// Its box is `CAP` units tall and `ICON_W` wide.
pub fn icon_k() -> Vec<Prim> {
    letter('K', (Some(Role::A), Some(Role::B))).0
}

pub const ICON_W: f32 = 6.2;

pub fn color(p: &Pal, r: Role) -> Color32 {
    match r {
        Role::Ink => p.ink,
        Role::A => p.a,
        Role::B => p.b,
    }
}

/// Paints the wordmark with its left-centre at `at`, `height` points tall
/// (the cap height, without the syncopation). Returns its width.
pub fn paint(p: &Painter, pal: &Pal, at: Pos2, height: f32) -> f32 {
    let (prims, width) = wordmark();
    let s = height / CAP;
    let o = pos2(at.x, at.y - height / 2.0);
    let at = |(x, y): (f32, f32)| pos2(o.x + x * s, o.y + y * s);
    for prim in prims {
        match prim {
            Prim::Line { pts, w, role } => {
                let pts: Vec<Pos2> = pts.into_iter().map(at).collect();
                p.add(Shape::line(pts, Stroke::new(w * s, color(pal, role))));
            }
            Prim::Disc { c, r, role } => {
                p.circle_filled(at(c), r * s, color(pal, role));
            }
            Prim::Poly { pts, role } => {
                p.add(Shape::convex_polygon(pts.into_iter().map(at).collect(), color(pal, role), Stroke::NONE));
            }
            Prim::Square { c, s: side, role } => {
                p.rect_filled(eframe::egui::Rect::from_center_size(at(c), eframe::egui::vec2(side * s, side * s)), 0.0, color(pal, role));
            }
        }
    }
    width * s
}

/// The wordmark as SVG, `ink`, `a` and `b` as hex colours. Width and height in units.
pub fn svg_group(prims: &[Prim], ink: &str, a: &str, b: &str) -> String {
    let c = |r: Role| match r {
        Role::Ink => ink,
        Role::A => a,
        Role::B => b,
    };
    let mut s = String::new();
    for p in prims {
        match p {
            Prim::Line { pts, w, role } => {
                let d: Vec<String> = pts.iter().enumerate().map(|(i, (x, y))| format!("{}{:.2} {:.2}", if i == 0 { "M" } else { "L" }, x, y)).collect();
                s += &format!("<path d=\"{}\" fill=\"none\" stroke=\"{}\" stroke-width=\"{w}\" stroke-linejoin=\"round\"/>\n", d.join(" "), c(*role));
            }
            Prim::Poly { pts, role } => {
                let d: Vec<String> = pts.iter().map(|(x, y)| format!("{x:.2},{y:.2}")).collect();
                s += &format!("<polygon points=\"{}\" fill=\"{}\"/>\n", d.join(" "), c(*role));
            }
            Prim::Disc { c: (x, y), r, role } => s += &format!("<circle cx=\"{x:.2}\" cy=\"{y:.2}\" r=\"{r}\" fill=\"{}\"/>\n", c(*role)),
            Prim::Square { c: (x, y), s: side, role } => s += &format!("<rect x=\"{:.2}\" y=\"{:.2}\" width=\"{side}\" height=\"{side}\" fill=\"{}\"/>\n", x - side / 2.0, y - side / 2.0, c(*role)),
        }
    }
    s
}
