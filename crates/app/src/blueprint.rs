//! Draws a plan: every floor from above, and all of them from the side.
use crate::state::App;
use crate::view::{Font, line, put};
use aib_build::plan::{Built, Cell, Kind, Spot};
use anyhow::Result;
use glam::Vec2;
use image::{Rgba, RgbaImage};

pub const PAPER: [u8; 3] = [250, 249, 244];
const INK: [u8; 3] = [45, 52, 66];
const TINTS: [[u8; 3]; 8] = [[205, 222, 240], [214, 234, 208], [246, 226, 198], [236, 210, 222], [222, 214, 240], [240, 236, 196], [204, 234, 232], [232, 220, 208]];
const GRASS: [u8; 3] = [226, 238, 214];
const DOOR: [u8; 3] = [214, 120, 30];
const STEP: [u8; 3] = [150, 98, 60];
const HOLE: [u8; 3] = [190, 60, 60];

pub fn rect(img: &mut RgbaImage, x: i32, y: i32, w: i32, h: i32, c: [u8; 3]) {
    (y..y + h).for_each(|y| (x..x + w).for_each(|x| put(img, x, y, c)));
}

pub fn shade(c: [u8; 3], by: f32) -> [u8; 3] {
    c.map(|v| (v as f32 * by) as u8)
}

pub fn draw(app: &mut App, b: &Built) -> Result<RgbaImage> {
    let font = Font::new(app)?;
    let all: Vec<Cell> = b.floors.iter().flat_map(|f| f.cells.keys().copied()).collect();
    let fold = |g: fn(&Cell) -> i32| (all.iter().map(g).min().unwrap_or(0), all.iter().map(g).max().unwrap_or(0));
    let ((x1, x2), (z1, z2)) = (fold(|c| c.0), fold(|c| c.1));
    let (cols, rows) = (x2 - x1 + 1, z2 - z1 + 1);
    let n = b.floors.len() as i32 + 1;
    let across = if n == 1 { 1 } else if n <= 4 { 2 } else { 3 };
    let down = (n + across - 1) / across;
    // Room for the title and rulers around each drawing.
    let (left, top, edge) = (38, 40, 14);
    let s = ((1560 / across - left - edge) / cols).min((1560 / down - top - edge) / rows).clamp(3, 26);
    let (pw, ph) = ((cols * s + left + edge).max(240), rows * s + top + edge);
    let (ylo, yhi) = (b.floors.iter().map(|f| f.y).min().unwrap_or(0), b.floors.iter().map(|f| f.y + f.height).max().unwrap_or(0) + 1);
    let mut img = RgbaImage::from_pixel((pw * across) as u32, (ph.max((yhi - ylo + 1) * s + top + edge) * down) as u32, Rgba([PAPER[0], PAPER[1], PAPER[2], 255]));
    let ph = img.height() as i32 / down;
    let every = [1, 2, 5, 10, 20, 50, 100].into_iter().find(|g| g * s >= 30).unwrap_or(200);
    for (i, f) in b.floors.iter().enumerate() {
        let (ox, oy) = (i as i32 % across * pw + left, i as i32 / across * ph + top);
        let px = |c: Cell| (ox + (c.0 - x1) * s, oy + (c.1 - z1) * s);
        font.draw(&mut img, ox, oy - 36, &format!("{} (floor y={})", f.name, f.y), 2);
        for x in x1..=x2 {
            if x.rem_euclid(every) == 0 {
                let t = x.to_string();
                font.draw(&mut img, ox + (x - x1) * s + s / 2 - font.width(&t) / 2, oy - 12, &t, 1);
                rect(&mut img, ox + (x - x1) * s + s / 2, oy, 1, rows * s, [228, 228, 224]);
            }
        }
        for z in z1..=z2 {
            if z.rem_euclid(every) == 0 {
                let t = z.to_string();
                font.draw(&mut img, ox - font.width(&t) - 6, oy + (z - z1) * s + s / 2 - 4, &t, 1);
                rect(&mut img, ox, oy + (z - z1) * s + s / 2, cols * s, 1, [228, 228, 224]);
            }
        }
        // The floor below shows through faintly, to compare walls.
        if i > 0 {
            for (c, spot) in &b.floors[i - 1].cells {
                if *spot == Spot::Wall && !f.cells.contains_key(c) {
                    let (x, y) = px(*c);
                    rect(&mut img, x, y, s, s, [222, 222, 220]);
                }
            }
        }
        for (c, spot) in &f.cells {
            let (x, y) = px(*c);
            match spot {
                Spot::Wall => rect(&mut img, x, y, s, s, INK),
                Spot::Room(r) => {
                    let fill = if b.rooms[*r].open { GRASS } else { TINTS[r % TINTS.len()] };
                    rect(&mut img, x, y, s, s, fill);
                    if s >= 8 {
                        rect(&mut img, x, y, s, 1, shade(fill, 0.94));
                        rect(&mut img, x, y, 1, s, shade(fill, 0.94));
                    }
                }
            }
        }
        for d in b.doors.iter().filter(|d| d.level == i) {
            for c in &d.cells {
                let (x, y) = px(*c);
                rect(&mut img, x, y, s, s, DOOR);
            }
        }
        for t in &b.stairs {
            if t.upper == i {
                for c in &t.opening {
                    let (x, y) = px(*c);
                    rect(&mut img, x, y, s, s, PAPER);
                    line(&mut img, Vec2::new(x as f32, y as f32), Vec2::new((x + s - 2) as f32, (y + s - 2) as f32), HOLE);
                }
            }
            if t.lower == i {
                for (k, step) in t.steps.iter().enumerate() {
                    let (x, y) = px((step.pos[0], step.pos[2]));
                    // Lighter towards the top.
                    let up = 1.0 + 0.6 * k as f32 / t.steps.len() as f32;
                    rect(&mut img, x, y, s, s, STEP.map(|v| (v as f32 * up).min(255.0) as u8));
                    rect(&mut img, x, y, s, 1, PAPER);
                    rect(&mut img, x, y, 1, s, PAPER);
                }
                if let Some(c) = t.post {
                    let (x, y) = px(c);
                    rect(&mut img, x, y, s, s, INK);
                }
            }
            if t.lower == i || t.upper == i {
                // An arrow along the flight, in the direction that goes up.
                let mid = |c: Cell| { let (x, y) = px(c); Vec2::new(x as f32 + s as f32 / 2.0, y as f32 + s as f32 / 2.0) };
                let lanes = t.foot.len();
                let mut route: Vec<Vec2> = vec![mid(t.foot[0])];
                route.extend(t.steps.iter().step_by(if t.kind == Kind::Straight { lanes } else { 1 }).map(|p| mid((p.pos[0], p.pos[2]))));
                route.push(mid(t.head[0]));
                let c = if t.lower == i { INK } else { HOLE };
                route.windows(2).for_each(|p| line(&mut img, p[0], p[1], c));
                let end = route[route.len() - 1];
                if let Some(v) = route.iter().rev().map(|p| end - *p).find(|v| v.length() > 0.5).map(Vec2::normalize) {
                    for side in [-1.0, 1.0] {
                        line(&mut img, end, end - v * s as f32 * 0.45 + v.perp() * side * s as f32 * 0.35, c);
                    }
                }
                let (text, at) = if t.lower == i { ("up", t.foot[0]) } else { ("down", t.head[0]) };
                let (x, y) = px(at);
                font.draw(&mut img, x + s / 2 - font.width(text) / 2, y + s / 2 - 4, text, 1);
            }
        }
        for (r, room) in b.rooms.iter().enumerate().filter(|r| r.1.level == i) {
            // On the widest free row near the middle, clear of stairs.
            let mut mine: Vec<Cell> = f.cells.iter().filter(|c| *c.1 == Spot::Room(r)).map(|c| *c.0).filter(|c| !b.stairs.iter().any(|t| t.upper == i && t.opening.contains(c) || t.lower == i && t.steps.iter().any(|p| (p.pos[0], p.pos[2]) == *c))).collect();
            mine.sort_unstable_by_key(|c| (c.1, c.0));
            let middle = (room.area[1] + room.area[3]) / 2;
            let mut best: Option<((i32, i32), i32, i32, i32)> = None;
            let mut k = 0;
            while k < mine.len() {
                let mut e = k;
                while e + 1 < mine.len() && mine[e + 1] == (mine[e].0 + 1, mine[e].1) {
                    e += 1;
                }
                let run = mine[e].0 - mine[k].0 + 1;
                let score = (-(run * s).min(font.width(&room.name) + 8), (mine[k].1 - middle).abs());
                if best.is_none_or(|b| score < b.0) {
                    best = Some((score, mine[k].0, run, mine[k].1));
                }
                k = e + 1;
            }
            let Some((_, x, run, z)) = best else { continue };
            let scale = if font.width(&room.name) * 2 + 8 < run * s { 2 } else { 1 };
            let (x, y) = px((x, z));
            font.draw(&mut img, (x + run * s / 2 - font.width(&room.name) * scale / 2).max(ox), y + s / 2 - 4 * scale, &room.name, scale);
        }
    }
    // From the south, with x across and height upwards.
    let i = b.floors.len() as i32;
    let (ox, oy) = (i % across * pw + left, i / across * ph + top);
    font.draw(&mut img, ox, oy - 36, "from the south", 2);
    let row = |y: i32| oy + (yhi - y) * s;
    for r in b.rooms.iter() {
        let f = &b.floors[r.level];
        let [a, _, c, _] = r.area;
        let (x, w) = (ox + (a - x1) * s, (c - a + 1) * s);
        if !r.open {
            let y = row(f.y + f.height);
            rect(&mut img, x, y, w, f.height * s, [214, 220, 230]);
            for e in [x, x + w - 2] {
                rect(&mut img, e, y, 2, f.height * s, INK);
            }
        }
        rect(&mut img, x, row(f.y), w, s, if r.open { [150, 180, 120] } else { INK });
    }
    for t in &b.stairs {
        for p in &t.steps {
            rect(&mut img, ox + (p.pos[0] - x1) * s, row(p.pos[1]), s, s, STEP);
        }
    }
    for f in &b.floors {
        let t = f.y.to_string();
        font.draw(&mut img, ox - font.width(&t) - 6, row(f.y) + s / 2 - 4, &t, 1);
    }
    Ok(img)
}
