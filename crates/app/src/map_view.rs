//! Draws a map: what goes where, seen from above, with clashes circled.
use crate::blueprint::{PAPER, rect, shade};
use crate::state::App;
use crate::view::{Font, line, put};
use aib_build::map::{Form, Found, Item, Map, What};
use anyhow::Result;
use glam::Vec2;
use image::{Rgba, RgbaImage};

const ZONES: [[u8; 3]; 6] = [[236, 226, 196], [214, 232, 206], [240, 214, 206], [222, 216, 240], [206, 232, 230], [236, 220, 232]];
const RED: [u8; 3] = [210, 40, 40];

fn color(i: &Item, zone: usize) -> [u8; 3] {
    match i.kind {
        What::Zone => ZONES[zone % ZONES.len()],
        What::Water => [150, 196, 232],
        What::Path => [206, 176, 128],
        What::Clear => [250, 190, 180],
        What::Scenery => [120, 168, 100],
        What::Landmark => [104, 118, 150],
    }
}

pub fn draw(app: &mut App, m: &Map, found: &Found) -> Result<RgbaImage> {
    let font = Font::new(app)?;
    let forms: Vec<(&Item, Vec<Form>, [u8; 3])> = {
        let mut zone = 0;
        m.items.iter().map(|i| { zone += usize::from(i.kind == What::Zone); (i, i.forms(), color(i, zone)) }).collect()
    };
    let (lo, hi) = forms.iter().flat_map(|f| f.1.iter().map(Form::bounds)).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))).unwrap_or_default();
    let (lo, hi) = (lo.floor() - 3.0, hi.ceil() + 4.0);
    let size = hi - lo;
    let (left, top, edge) = (44, 40, 14);
    let s = (1400.0 / size.max_element()).min(24.0);
    let (w, h) = (((size.x * s) as i32).max(420), (size.y * s) as i32);
    let mut img = RgbaImage::from_pixel((w + left + edge) as u32, (h + top + edge) as u32, Rgba([PAPER[0], PAPER[1], PAPER[2], 255]));
    let px = |p: Vec2| Vec2::new(left as f32, top as f32) + (p - lo) * s;
    let hatch = |x: i32, y: i32| (x + y).rem_euclid(12) < 3;
    for (i, all, c) in &forms {
        for f in all {
            let (a, b) = f.bounds();
            let (a, b) = (px(a - 1.0).as_ivec2(), px(b + 1.0).as_ivec2());
            for y in a.y.max(top)..=b.y.min(top + h) {
                for x in a.x.max(left)..=b.x.min(left + w) {
                    let d = f.distance(lo + (Vec2::new((x - left) as f32, (y - top) as f32)) / s) * s;
                    if d < 0.0 {
                        let line = d > -2.0;
                        // What must stay clear is hatched, so what it crosses shows through.
                        if i.kind == What::Clear && !line && !hatch(x, y) {
                            continue;
                        }
                        put(&mut img, x, y, if line { shade(*c, 0.6) } else { *c });
                    }
                }
            }
        }
    }
    let every = [5, 10, 20, 25, 50, 100, 200, 500, 1000].into_iter().find(|g| *g as f32 * s >= 60.0).unwrap_or(2000);
    font.draw(&mut img, left, 6, "Map, north at the top", 2);
    let marks = |a: f32, b: f32| (a.ceil() as i32..=b.floor() as i32).filter(move |v| v.rem_euclid(every) == 0);
    for x in marks(lo.x, hi.x) {
        let (t, at) = (x.to_string(), px(Vec2::new(x as f32, lo.y)));
        font.draw(&mut img, at.x as i32 - font.width(&t) / 2, top - 12, &t, 1);
        (0..h).step_by(6).for_each(|y| rect(&mut img, at.x as i32, top + y, 1, 2, [170, 170, 166]));
    }
    for z in marks(lo.y, hi.y) {
        let (t, at) = (z.to_string(), px(Vec2::new(lo.x, z as f32)));
        font.draw(&mut img, left - font.width(&t) - 6, at.y as i32 - 4, &t, 1);
        (0..w).step_by(6).for_each(|x| rect(&mut img, left + x, at.y as i32, 2, 1, [170, 170, 166]));
    }
    for (i, all, _) in &forms {
        // The front.
        if let Some(d) = i.facing.map(|f| f.dir().offset()) {
            let d = Vec2::new(d.x as f32, d.z as f32);
            for f in all {
                let (a, b) = f.bounds();
                let tip = px(f.middle() + d * ((b - a) / 2.0 + 1.0)) + d * 10.0;
                line(&mut img, tip - d * 22.0, tip, [30, 30, 30]);
                for side in [-1.0, 1.0] {
                    line(&mut img, tip, tip - d * 8.0 + d.perp() * side * 7.0, [30, 30, 30]);
                }
            }
        }
    }
    let mut used: Vec<[i32; 4]> = vec![];
    // The most important names first, since the rest move out of their way.
    for (i, all, _) in forms.iter().rev() {
        let Some(f) = all.first() else { continue };
        let (a, b) = f.bounds();
        let scale = if i.kind == What::Zone || (b.x - a.x) * s > font.width(&i.name) as f32 * 2.0 + 8.0 { 2 } else { 1 };
        let label = if all.len() > 1 { format!("{} x{}", i.name, all.len()) } else { i.name.clone() };
        let wide = font.width(&label) * scale;
        // Zones and rings are named at their top edge, where less stands in the way.
        let ring = matches!(f, Form::Ring(_, _, inner) if *inner > 0.0);
        let at = if i.kind == What::Zone || ring { px(Vec2::new((a.x + b.x) / 2.0, a.y)) + Vec2::new(0.0, 8.0) } else { px(f.middle()) - Vec2::new(0.0, 4.0 * scale as f32) };
        let x = (at.x as i32 - wide / 2).clamp(left, (left + w - wide).max(left));
        let mut y = at.y as i32;
        while used.iter().any(|u| x < u[2] && x + wide > u[0] && y < u[3] && y + 9 * scale > u[1]) {
            y += 5;
        }
        used.push([x, y, x + wide, y + 9 * scale]);
        font.draw(&mut img, x, y, &label, scale);
    }
    for p in &found.spots {
        let c = px(*p);
        let ring: Vec<Vec2> = (0..=24).map(|i| c + Vec2::from_angle(i as f32 * std::f32::consts::TAU / 24.0) * 16.0).collect();
        ring.windows(2).for_each(|l| line(&mut img, l[0], l[1], RED));
    }
    Ok(img)
}

/// One drawing above the other.
pub fn stack(a: Option<RgbaImage>, b: Option<RgbaImage>) -> Option<RgbaImage> {
    let (Some(a), Some(b)) = (&a, &b) else { return a.or(b) };
    let mut out = RgbaImage::from_pixel(a.width().max(b.width()), a.height() + b.height() + 20, Rgba([PAPER[0], PAPER[1], PAPER[2], 255]));
    image::imageops::replace(&mut out, a, 0, 0);
    image::imageops::replace(&mut out, b, 0, a.height() as i64 + 20);
    Some(out)
}
