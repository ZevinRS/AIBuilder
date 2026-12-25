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
pub fn landmarks(world: &World, before: Option<&World>) -> Vec<(u8, String, Area, usize)> {
    let names: Vec<String> = world.piece_names().map(String::from).collect();
    let touched: FxHashSet<u8> = match before {
        None => (0..names.len() as u8).collect(),
        Some(b) => world.changed_sections(b).into_iter().filter_map(|k| world.section(k)).flat_map(|s| s.only_piece().map_or_else(|| (0..4096).map(|i| s.piece(i)).collect::<FxHashSet<u8>>(), |p| std::iter::once(p).collect())).collect(),
    };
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
            let p = k * 16 + local_pos(i);
            let s = spans.entry(id).or_insert((p, p, 0, 0));
            *s = (s.0.min(p), s.1.max(p), s.2 + 1, s.3 + usize::from(before.is_none_or(|b| b.get(p) != sec.get(i))));
        }
    }
    let mut out: Vec<_> = spans
        .into_iter()
        .filter(|(_, (lo, hi, n, new))| {
            let size = *hi - *lo + 1;
            let across = size.x.max(size.z);
            *n >= 300 && *new >= 150 && size.y >= 6 && (7..=90).contains(&across)
        })
        .map(|(id, (lo, hi, _, new))| (id, names[id as usize].clone(), (lo, hi), new))
        .collect();
    out.sort_by(|a, b| b.3.cmp(&a.3).then(a.1.cmp(&b.1)));
    out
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

#[cfg(test)]
mod tests {
    use super::*;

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
        let old = go(hall);
        assert!(find(&reg, &old, Some(&old)).is_empty());
    }
}
