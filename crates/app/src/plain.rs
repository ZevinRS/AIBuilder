//! Finds the least worked parts of a build: large flat walls and single-material roof slopes.
//! The other checks look for mistakes, and close-ups pick the richest spots, so without this
//! nothing ever draws attention to a part that is merely dull.
use crate::checks::Spot;
use aib_core::world::local_pos;
use aib_core::{IVec3, Registry, StateId, World};
use aib_render::Camera;
use glam::Vec3;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

type Area = (IVec3, IVec3);

#[derive(Debug, Clone)]
pub struct Plain {
    pub text: String,
    pub area: Area,
    pub out: IVec3,
    pub roof: bool,
    score: f32,
}

const SIDES: [IVec3; 4] = [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z];
/// The smallest flat square worth mentioning, in one material and in several.
const ONE: i32 = 7;
const MANY: i32 = 10;

/// 1 for a wall block, 2 for a roof step, with the way it faces.
fn kinds(reg: &Registry) -> Vec<(u8, Option<IVec3>)> {
    (0..reg.states.len() as u16)
        .map(StateId)
        .map(|s| {
            let b = reg.block(s);
            let n = b.short();
            if b.is("StairBlock") && reg.get(s, "half") == Some("bottom") {
                // Stairs face up the slope, so the open side is behind them.
                let out = match reg.get(s, "facing") {
                    Some("east") => IVec3::NEG_X,
                    Some("west") => IVec3::X,
                    Some("south") => IVec3::NEG_Z,
                    _ => IVec3::Z,
                };
                return (2, Some(out));
            }
            let skip = aib_build::cuts::terrain(n) || b.is("LeavesBlock") || n.contains("glass") || n == "barrier" || n == "bedrock" || ["_log", "_wood", "_wart_block", "_mushroom_block"].iter().any(|e| n.ends_with(e));
            (u8::from(reg.info(s).full_cube && !skip), None)
        })
        .collect()
}

/// Plainest first. With `before`, only parts that an edit made.
pub fn find(reg: &Registry, world: &World, before: Option<&World>) -> Vec<Plain> {
    let kinds = kinds(reg);
    let keys: Vec<IVec3> = before.map_or_else(|| world.sections().map(|(k, _)| k).collect(), |b| world.changed_sections(b).into_iter().collect());
    // Every flat plane: what it is, the way it faces and how far out it lies.
    type Plane = (u8, IVec3, i32);
    let cells: Vec<(Plane, (i32, i32), StateId)> = keys
        .par_iter()
        .filter_map(|k| Some((*k, world.section(*k)?)))
        .flat_map_iter(|(k, sec)| {
            let kinds = &kinds;
            (0..4096).flat_map(move |i| {
                let s = sec.get(i);
                let (kind, out) = kinds[s.0 as usize];
                let p = k * 16 + local_pos(i);
                SIDES.into_iter().filter_map(move |d| {
                    if kind == 0 || out.is_some_and(|o| o != d) || world.get(p + d) != StateId::AIR || kind == 2 && world.get(p + IVec3::Y) != StateId::AIR {
                        return None;
                    }
                    let along = p.dot(d);
                    let across = if d.x != 0 { p.z } else { p.x };
                    Some(((kind, d, if kind == 2 { p.y + along } else { along }), (p.y, across), s))
                })
            })
        })
        .collect();
    let mut planes: FxHashMap<Plane, FxHashMap<(i32, i32), StateId>> = FxHashMap::default();
    for (plane, at, s) in cells {
        planes.entry(plane).or_default().insert(at, s);
    }
    let mut out: Vec<Plain> = planes
        .into_par_iter()
        .filter(|(_, c)| c.len() >= (ONE * ONE) as usize)
        .flat_map_iter(|((kind, d, depth), mut cells)| {
            let mut found = vec![];
            for _ in 0..3 {
                let Some((y1, y2, a1, a2)) = largest(&cells) else { break };
                let (tall, wide) = (y2 - y1 + 1, a2 - a1 + 1);
                let mut counts: FxHashMap<u16, usize> = FxHashMap::default();
                for (y, a) in (y1..=y2).flat_map(|y| (a1..=a2).map(move |a| (y, a))) {
                    *counts.entry(reg.info(cells[&(y, a)]).block).or_default() += 1;
                }
                let (id, n) = counts.into_iter().max_by_key(|c| (c.1, c.0)).unwrap();
                // A roof hangs over its lowest edge, while a staircase starts from a floor.
                if kind == 2 {
                    let feet = (a1..=a2).filter(|a| { let along = (depth - y1) * (d.x + d.z); let p = if d.x != 0 { IVec3::new(along, y1, *a) } else { IVec3::new(*a, y1, along) }; (1..=3).any(|h| reg.info(world.get(p + d - IVec3::Y * h)).blocks_motion) }).count();
                    if feet as i32 * 2 > wide {
                        cells.retain(|(y, a), _| !(y1..=y2).contains(y) || !(a1..=a2).contains(a));
                        continue;
                    }
                }
                let one = n as f32 >= 0.75 * (tall * wide) as f32;
                if tall.min(wide) < if one { ONE } else { MANY } {
                    // The rest is smaller still.
                    break;
                }
                let place = |y: i32, a: i32| {
                    let along = (if kind == 2 { depth - y } else { depth }) * (d.x + d.z);
                    if d.x != 0 { IVec3::new(along, y, a) } else { IVec3::new(a, y, along) }
                };
                let (p, q) = (place(y1, a1), place(y2, a2));
                let area = (p.min(q), p.max(q));
                let name = reg.blocks[id as usize].short();
                let what = if kind == 2 { "roof slope" } else { "flat wall" };
                let stuff = if one { format!("almost all {name}") } else { "with nothing standing out from it".into() };
                // A floor above or a roof overhead makes it a lesser concern than an outside wall.
                let front = place((y1 + y2) / 2, (a1 + a2) / 2) + d * 2;
                let covered = (1..64).any(|h| reg.info(world.get(front + IVec3::Y * h)).full_cube);
                let score = (tall * wide).min(500) as f32 * if one { 1.0 } else { 0.7 } * if covered { 0.35 } else { 1.0 };
                let new = before.is_none_or(|b| {
                    let all = (tall * wide) as usize;
                    (y1..=y2).flat_map(|y| (a1..=a2).map(move |a| (y, a))).filter(|(y, a)| b.get(place(*y, *a)) != cells[&(*y, *a)]).count() * 2 > all
                });
                if new {
                    found.push(Plain { text: format!("{what} {wide} wide and {tall} tall, {stuff}"), area, out: d, roof: kind == 2, score });
                }
                cells.retain(|(y, a), _| !(y1 - 2..=y2 + 2).contains(y) || !(a1 - 2..=a2 + 2).contains(a));
            }
            found
        })
        .collect();
    out.sort_by(|a, b| b.score.total_cmp(&a.score).then((a.area.0.to_array(), a.out.to_array()).cmp(&(b.area.0.to_array(), b.out.to_array()))));
    // Repeats side by side are one thing to fix.
    let mut kept: Vec<Plain> = vec![];
    for p in out {
        let m = (p.area.0 + p.area.1) / 2;
        if !kept.iter().any(|k| ((k.area.0 + k.area.1) / 2).distance_squared(m) < 144 && (k.out == p.out || k.text == p.text)) {
            kept.push(p);
        }
    }
    kept
}

/// The largest full square, grown into a rectangle: low and high row, low and high column.
fn largest(cells: &FxHashMap<(i32, i32), StateId>) -> Option<(i32, i32, i32, i32)> {
    let mut order: Vec<(i32, i32)> = cells.keys().copied().collect();
    order.sort_unstable();
    let mut size: FxHashMap<(i32, i32), i32> = FxHashMap::default();
    let mut best = (0, (0, 0));
    for (y, a) in order {
        let n = |k: (i32, i32)| size.get(&k).copied().unwrap_or(0);
        let s = 1 + n((y - 1, a)).min(n((y, a - 1))).min(n((y - 1, a - 1)));
        size.insert((y, a), s);
        if s > best.0 {
            best = (s, (y, a));
        }
    }
    let (s, (y, a)) = best;
    if s < ONE {
        return None;
    }
    let (mut y1, mut y2, mut a1, mut a2) = (y - s + 1, y, a - s + 1, a);
    let row = |y: i32, a1: i32, a2: i32| (a1..=a2).all(|a| cells.contains_key(&(y, a)));
    let column = |a: i32, y1: i32, y2: i32| (y1..=y2).all(|y| cells.contains_key(&(y, a)));
    while column(a1 - 1, y1, y2) {
        a1 -= 1;
    }
    while column(a2 + 1, y1, y2) {
        a2 += 1;
    }
    while row(y1 - 1, a1, a2) {
        y1 -= 1;
    }
    while row(y2 + 1, a1, a2) {
        y2 += 1;
    }
    Some((y1, y2, a1, a2))
}

pub fn lines(l: &[Plain], most: usize) -> Vec<String> {
    l.iter().take(most).map(|p| { let m = (p.area.0 + p.area.1) / 2; format!("- {} at ({}, {}, {})", p.text, m.x, m.y, m.z) }).collect()
}

/// Close views, from straight in front with the surroundings in sight.
pub fn spots(world: &World, l: &[Plain]) -> Vec<Spot> {
    l.iter()
        .map(|p| {
            let (a, b) = (p.area.0.as_vec3(), p.area.1.as_vec3() + 1.0);
            let m = (a + b) / 2.0;
            let size = (b - a).max_element();
            let side = Vec3::new(p.out.z as f32, 0.0, -p.out.x as f32) * 0.35;
            let dir = (p.out.as_vec3() + side + Vec3::Y * if p.roof { 0.7 } else { 0.2 }).normalize();
            // As far back as there is open air, up to where all of it fits.
            let start = m + p.out.as_vec3() * 1.5 + if p.roof { Vec3::Y * 1.5 } else { Vec3::ZERO };
            let far = (1..=(size * 1.25 + 4.0) as i32).take_while(|n| world.get((start + dir * *n as f32).floor().as_ivec3()) == StateId::AIR).last().unwrap_or(1);
            Spot { text: format!("plain: {}", p.text), area: p.area, eye: start + dir * far as f32, marks: vec![], }
        })
        .collect()
}

/// Pieces that are one thing each, rather than ground or scattered scenery, with their bounds
/// and how many of their blocks an edit changed.
pub fn landmarks(reg: &Registry, world: &World, before: Option<&World>) -> Vec<(u8, String, Area, usize)> {
    let names: Vec<String> = world.piece_names().map(String::from).collect();
    let touched: FxHashSet<u8> = match before {
        None => (0..names.len() as u8).collect(),
        Some(b) => world.changed_sections(b).into_iter().filter_map(|k| world.section(k)).flat_map(|s| s.only_piece().map_or_else(|| (0..4096).map(|i| s.piece(i)).collect::<FxHashSet<u8>>(), |p| std::iter::once(p).collect())).collect(),
    };
    let land: Vec<bool> = (0..reg.states.len() as u16).map(StateId).map(|s| aib_build::cuts::terrain(reg.block(s).short())).collect();
    let mut soil: FxHashMap<u8, usize> = FxHashMap::default();
    let mut columns: FxHashMap<u8, FxHashSet<(i32, i32)>> = FxHashMap::default();
    let mut spans: FxHashMap<u8, (IVec3, IVec3, usize, usize)> = FxHashMap::default();
    for (k, sec) in world.sections() {
        if sec.only_piece().is_some_and(|p| p == 0 || !touched.contains(&p)) {
            continue;
        }
        for i in (0..4096).filter(|i| sec.get(*i) != StateId::AIR) {
            let id = sec.piece(i);
            if id == 0 || !touched.contains(&id) {
                continue;
            }
            *soil.entry(id).or_default() += usize::from(land[sec.get(i).0 as usize]);
            let p = k * 16 + local_pos(i);
            columns.entry(id).or_default().insert((p.x, p.z));
            let s = spans.entry(id).or_insert((p, p, 0, 0));
            *s = (s.0.min(p), s.1.max(p), s.2 + 1, s.3 + usize::from(before.is_none_or(|b| b.get(p) != sec.get(i))));
        }
    }
    // Roads, scattered trees and rows of posts reach far but cover little, so there is no front to look at.
    let sparse = |id: &u8, size: IVec3, n: usize| {
        let c = columns.get(id).map_or(0, |c| c.len());
        let share = c as f32 / (size.x * size.z) as f32;
        size.x.max(size.z) > 24 && (share < 0.12 || share < 0.35 && n < c * 4)
    };
    let mut out: Vec<_> = spans
        .into_iter()
        .filter(|(id, (lo, hi, n, new))| {
            let size = *hi - *lo + 1;
            let across = size.x.max(size.z);
            !sparse(id, size, *n) && *n >= 300 && *new >= 150 && size.y >= 6 && ((7..=90).contains(&across) || across <= 200 && soil[id] * 10 < *n * 6)
        })
        .map(|(id, (lo, hi, _, new))| (id, names[id as usize].clone(), (lo, hi), new))
        .collect();
    out.sort_by(|a, b| b.3.cmp(&a.3).then(a.1.cmp(&b.1)));
    out
}

/// One object standing somewhere, such as one of several boats or towers built in the same piece.
pub struct Object {
    pub name: String,
    pub area: Area,
    /// How many of its blocks an edit changed.
    pub new: usize,
}

/// Every object, with the copies in one piece told apart. Ground, walls around a town and
/// scattered plants are not objects.
pub fn objects(reg: &Registry, world: &World, before: Option<&World>) -> Vec<Object> {
    let names: Vec<String> = world.piece_names().map(String::from).collect();
    let land: Vec<bool> = (0..reg.states.len() as u16).map(StateId).map(|s| aib_build::cuts::terrain(reg.block(s).short()) || reg.info(s).fluid.is_some()).collect();
    // A small piece may be made of stone, such as a statue. In a wide one, stone and soil are the ground.
    let mut spans: FxHashMap<u8, (IVec3, IVec3)> = FxHashMap::default();
    for (k, sec) in world.sections().filter(|(_, s)| s.only_piece() != Some(0)) {
        let ids: FxHashSet<u8> = sec.only_piece().map_or_else(|| (0..4096).filter(|i| sec.get(*i) != StateId::AIR).map(|i| sec.piece(i)).collect(), |p| std::iter::once(p).collect());
        for id in ids {
            let s = spans.entry(id).or_insert((k, k));
            *s = (s.0.min(k), s.1.max(k));
        }
    }
    let small = |id: u8| names[id as usize] != "island" && spans.get(&id).is_some_and(|(a, b)| (*b - *a).with_y(0).max_element() < 5);
    // For each column of a piece: lowest, highest, blocks, new blocks.
    let mut columns: FxHashMap<(u8, i32, i32), (i32, i32, usize, usize)> = FxHashMap::default();
    for (k, sec) in world.sections() {
        if sec.only_piece() == Some(0) {
            continue;
        }
        for i in (0..4096).filter(|i| sec.piece(*i) != 0 && sec.get(*i) != StateId::AIR && (!land[sec.get(*i).0 as usize] || reg.info(sec.get(*i)).fluid.is_none() && small(sec.piece(*i)))) {
            let p = k * 16 + local_pos(i);
            let new = usize::from(before.is_some_and(|b| b.get(p) != sec.get(i)));
            let c = columns.entry((sec.piece(i), p.x, p.z)).or_insert((p.y, p.y, 0, 0));
            *c = (c.0.min(p.y), c.1.max(p.y), c.2 + 1, c.3 + new);
        }
    }
    let mut keys: Vec<_> = columns.keys().copied().collect();
    keys.sort_unstable();
    let mut seen: FxHashSet<(u8, i32, i32)> = FxHashSet::default();
    let mut out = vec![];
    for start in keys {
        if !seen.insert(start) {
            continue;
        }
        let (mut all, mut i) = (vec![start], 0);
        let (mut lo, mut hi, mut n, mut new) = (IVec3::MAX, IVec3::MIN, 0, 0);
        while i < all.len() {
            let (id, x, z) = all[i];
            let c = columns[&all[i]];
            (lo, hi) = (lo.min(IVec3::new(x, c.0, z)), hi.max(IVec3::new(x, c.1, z)));
            (n, new, i) = (n + c.2, new + c.3, i + 1);
            for (a, b) in (-2..=2).flat_map(|a| (-2..=2).map(move |b| (a, b))) {
                let q = (id, x + a, z + b);
                if columns.contains_key(&q) && seen.insert(q) {
                    all.push(q);
                }
            }
        }
        let size = hi - lo + 1;
        if n >= 150 && size.y >= 4 && size.x.max(size.z) <= 90 {
            out.push(Object { name: names[start.0 as usize].clone(), area: (lo, hi), new });
        }
    }
    out
}

/// What stands around an object, nearest first, with the way to it.
pub fn around(o: &Object, all: &[Object], map: Option<&aib_build::map::Map>) -> String {
    use aib_build::map::What;
    let mid = |a: Area| (a.0 + a.1).as_vec3() / 2.0;
    let way = |d: Vec3| ["east", "southeast", "south", "southwest", "west", "northwest", "north", "northeast"][((d.z.atan2(d.x).to_degrees() / 45.0).round() as i32).rem_euclid(8) as usize];
    let m = mid(o.area);
    let mut near: Vec<(f32, String, &str)> = vec![];
    for p in all.iter().filter(|p| p.area != o.area) {
        let gap = (p.area.0 - o.area.1).max(o.area.0 - p.area.1).max(IVec3::ZERO).as_vec3().with_y(0.0).length();
        near.push((gap, p.name.clone(), way(mid(p.area) - m)));
    }
    for i in map.iter().flat_map(|m| &m.items).filter(|i| matches!(i.kind, What::Path | What::Water)) {
        let half = (o.area.1 - o.area.0).as_vec3().with_y(0.0).max_element() / 2.0;
        let flat = glam::Vec2::new(m.x, m.z);
        near.push(((i.distance(flat) - half).max(0.0), i.name.clone(), ""));
    }
    near.retain(|n| n.0 <= 45.0);
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut named: Vec<String> = vec![];
    let mut out = vec![];
    for (gap, n, way) in near {
        if out.len() < 5 && !named.contains(&n) {
            out.push(if gap < 2.0 { format!("{n} right beside{}", if way.is_empty() { String::new() } else { format!(" to the {way}") }) } else { format!("{n} {} {}", gap.round(), if way.is_empty() { "away" } else { way }) });
            named.push(n);
        }
    }
    if out.is_empty() { "nothing within 45 blocks".into() } else { out.join(", ") }
}

/// A view of an object with the land around it, and whether something is in the way of it.
pub fn setting(reg: &Registry, world: &World, area: Area, front: Option<aib_build::plan::Side>, aspect: f32) -> (Camera, bool) {
    use aib_build::plan::Side;
    let yaw = match front {
        Some(Side::North) => 180.0,
        Some(Side::East) => 90.0,
        Some(Side::West) => 270.0,
        _ => 0.0,
    };
    let (a, b) = (area.0.as_vec3(), area.1.as_vec3() + 1.0);
    let wide = ((b - a).with_y(0.0).max_element() * 0.6).clamp(14.0, 30.0);
    let grow = Vec3::new(wide, 0.0, wide);
    let view = |turn: f32| Camera::orbit(a - grow, b + grow, yaw + turn, 32.0, false, aspect);
    // Points on it that should be in sight, and one just above it.
    let m = (a + b) / 2.0;
    let q = (b - a) * Vec3::new(0.3, 0.2, 0.3);
    let points = [m.with_y(b.y + 1.0), m, m + q * Vec3::new(1.0, 1.0, 1.0), m + q * Vec3::new(-1.0, 1.0, 1.0), m + q * Vec3::new(1.0, 1.0, -1.0), m + q * Vec3::new(-1.0, 1.0, -1.0)];
    let seen = |c: &Camera| {
        points
            .iter()
            .filter(|p| {
                let d = c.eye - **p;
                (0..d.length() as i32).map(|n| **p + d.normalize() * n as f32).all(|p| p.cmpge(a - 0.5).all() && p.cmple(b + 0.5).all() || !reg.info(world.get(p.floor().as_ivec3())).full_cube)
            })
            .count()
    };
    let mut best = (0, view(25.0));
    for turn in [25.0, -25.0, 65.0, -65.0, 115.0, -115.0, 155.0] {
        let c = view(turn);
        let n = seen(&c);
        if n > best.0 {
            best = (n, c);
        }
    }
    (best.1, best.0 >= 3)
}

/// A close view of a landmark's front, a little to one side and above.
pub fn portrait(area: Area, front: Option<aib_build::plan::Side>, aspect: f32) -> Camera {
    use aib_build::plan::Side;
    let yaw = match front {
        Some(Side::North) => 180.0,
        Some(Side::East) => 90.0,
        Some(Side::West) => 270.0,
        Some(Side::South) | None => 0.0,
    };
    let (a, b) = (area.0.as_vec3(), area.1.as_vec3() + 1.0);
    Camera::orbit(a, b, yaw + 18.0, 10.0, false, aspect)
}

/// Where someone on a path, or on the ground around it if there are none, sees a landmark best
/// from the distance it is made to be seen from. The flag tells whether any of it is in sight.
pub fn seen_from(reg: &Registry, world: &World, map: Option<&aib_build::map::Map>, area: Area) -> Option<(Vec3, bool)> {
    use aib_build::map::What;
    use glam::Vec2;
    let (lo, hi) = (area.0.as_vec3(), area.1.as_vec3() + 1.0);
    let (m, size) = ((lo + hi) / 2.0, hi - lo);
    let flat = Vec2::new(m.x, m.z);
    let ideal = size.x.max(size.z).max(size.y) * 0.8 + 4.0;
    let off = |p: Vec2| (Vec2::new(lo.x, lo.z) - p).max(p - Vec2::new(hi.x, hi.z)).max(Vec2::ZERO).length();
    let mut spots: Vec<(Vec2, Option<i32>)> = vec![];
    for i in map.iter().flat_map(|m| &m.items).filter(|i| i.kind == What::Path) {
        for s in i.points.windows(2) {
            let (a, b) = (Vec2::new(s[0][0] as f32, s[0][1] as f32), Vec2::new(s[1][0] as f32, s[1][1] as f32));
            let n = (a.distance(b) / 3.0).ceil().max(1.0) as i32;
            spots.extend((0..=n).map(|k| (a.lerp(b, k as f32 / n as f32), i.y)));
        }
    }
    spots.retain(|(p, _)| (2.0..ideal * 2.5 + 20.0).contains(&off(*p)));
    if spots.is_empty() {
        for (turn, far) in (0..24).flat_map(|t| [0.6, 1.0, 1.5].map(|f| (t as f32 * 15.0, f))) {
            let r = Vec2::new(size.x, size.z).length() / 2.0 + ideal * far;
            spots.push((flat + Vec2::from_angle(turn.to_radians()) * r, None));
        }
    }
    let solid = |p: IVec3| reg.info(world.get(p)).blocks_motion;
    let wet = |p: IVec3| reg.block(world.get(p)).is("LiquidBlock");
    let seen: Vec<Vec3> = [0.25, 0.5, 0.75].into_iter().flat_map(|x| [0.35, 0.6, 0.9].map(|y| Vec3::new(lo.x + size.x * x, lo.y + size.y * y, m.z))).collect();
    let mut best: Option<(f32, Vec3, bool)> = None;
    for (p, y) in spots {
        let (x, z) = (p.x.round() as i32, p.y.round() as i32);
        let near = y.unwrap_or(area.0.y);
        let Some(feet) = (0..if y.is_some() { 8 } else { 30 }).flat_map(|d| [near + d, near - d]).find(|y| { let q = IVec3::new(x, *y, z); solid(q - IVec3::Y) && !solid(q) && !solid(q + IVec3::Y) && !wet(q) }) else { continue };
        let eye = Vec3::new(x as f32 + 0.5, feet as f32 + 1.62, z as f32 + 0.5);
        let clear = seen
            .iter()
            .filter(|t| {
                let way = **t - eye;
                let step = way.normalize_or_zero() * 0.5;
                (1..(way.length() * 2.0) as i32).map(|n| eye + step * n as f32).take_while(|q| q.cmplt(lo).any() || q.cmpgt(hi).any()).all(|q| !solid(q.floor().as_ivec3()))
            })
            .count();
        let score = clear as f32 / 4.0 - ((off(p) + 2.0) / (ideal + 2.0)).ln().abs() - (feet - near).abs() as f32 * 0.05;
        if best.is_none_or(|b| score > b.0) {
            best = Some((score, eye, clear > 0));
        }
    }
    best.map(|b| (b.1, b.2))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Copies built in one piece are looked at one by one, each with its own neighbours.
    #[test]
    fn copies_are_separate_objects() {
        let a = aib_assets::Assets::load(aib_assets::setup::DEFAULT_VERSION).unwrap();
        let s = |n: &str| a.registry.parse_state(n).unwrap();
        let mut w = World::default();
        w.fill(IVec3::new(-40, 0, -40), IVec3::new(40, 0, 40), s("grass_block"));
        w.piece = w.add_piece("huts").unwrap();
        for x in [-30, 0] {
            w.fill(IVec3::new(x, 1, 0), IVec3::new(x + 6, 6, 6), s("oak_planks"));
        }
        w.piece = w.add_piece("well").unwrap();
        w.fill(IVec3::new(14, 1, 0), IVec3::new(19, 6, 6), s("cobblestone"));
        let l = objects(&a.registry, &w, None);
        assert_eq!(l.iter().map(|o| o.name.as_str()).collect::<Vec<_>>(), ["huts", "huts", "well"]);
        assert_eq!(around(&l[1], &l, None), "well 8 east, huts 24 west");
        assert!(setting(&a.registry, &w, l[0].area, None, 1.3).1);
    }

    #[test]
    fn plain_parts_are_found_and_worked_ones_are_not() {
        let assets = aib_assets::Assets::load(aib_assets::setup::DEFAULT_VERSION).unwrap();
        let reg = std::sync::Arc::clone(&assets.registry);
        let go = |code: &str| aib_build::run(&reg, &World::default(), &Default::default(), code, true, std::time::Duration::from_secs(5)).unwrap().world;
        let text = |w: &World| find(&reg, w, None).into_iter().map(|p| p.text).collect::<Vec<_>>();
        let hall = "fill(0,0,0,20,8,24,'deepslate_bricks') roof{x1=0,x2=20,z1=0,z2=24,y=8,stairs='deepslate_tile_stairs',ridge='z',gable='deepslate_bricks'}";
        let l = text(&go(hall));
        assert!(l.iter().any(|t| t.starts_with("roof slope") && t.contains("almost all deepslate_tile_stairs")), "{l:?}");
        assert!(l.iter().any(|t| t.starts_with("flat wall") && t.contains("almost all deepslate_bricks")), "{l:?}");
        // Posts every few blocks give a wall depth.
        let worked = format!("{} for x=0,20,5 do fill(x,0,25,x,20,25,'polished_blackstone') end", "fill(0,0,24,20,12,24,'deepslate_bricks')");
        let w = go(&worked);
        assert!(!find(&reg, &w, None).iter().any(|p| p.out == IVec3::Z), "{:?}", text(&w));
        // Land is meant to be land, and only new work counts after an edit.
        assert!(text(&go("fill(0,0,0,30,30,30,'stone')")).is_empty());
        assert!(text(&go("fill(-5,0,-5,20,0,30,'oak_planks') for i=0,11 do fill(0,i+1,10+i,14,i+1,10+i,'stone_brick_stairs[facing=south]') end")).iter().all(|t| !t.starts_with("roof")));
        // Someone on the path sees the tower, unless a wall is in the way.
        let map: aib_build::map::Map = rmcp::serde_json::from_str(r#"{"items":[{"name":"road","kind":"path","points":[[-30,40],[30,40]]}]}"#).unwrap();
        let area = (IVec3::new(-5, 1, -5), IVec3::new(5, 20, 5));
        let yard = "fill(-40,0,-40,40,0,50,'grass_block') fill(-5,1,-5,5,20,5,'bricks')";
        let (eye, seen) = seen_from(&reg, &go(yard), Some(&map), area).unwrap();
        assert!(seen && eye.z == 40.5 && (eye.y - 2.62).abs() < 0.01, "{eye}");
        assert!(!seen_from(&reg, &go(&format!("{yard} fill(-40,1,30,40,40,30,'stone')")), Some(&map), area).unwrap().1);
        let old = go(hall);
        assert!(find(&reg, &old, Some(&old)).is_empty());
    }
}
