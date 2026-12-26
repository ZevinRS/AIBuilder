//! The paths of a map as people walk them: where to stand to look along each, and which stretches
//! have nothing beside them to look at or use.
use aib_build::map::{Map, What};
use aib_core::{Registry, World};
use glam::{IVec3, Vec2, Vec3};
use std::collections::HashSet;

pub struct Stop {
    pub path: String,
    pub eye: Vec3,
    pub to: Vec3,
}

/// A path as standing places one block apart, with the direction walked there.
fn steps(reg: &Registry, w: &World, points: &[[i32; 2]], y: Option<i32>) -> Vec<(IVec3, Vec2)> {
    let (low, high) = w.sections().fold((i32::MAX, i32::MIN), |a, (k, _)| (a.0.min(k.y * 16), a.1.max(k.y * 16 + 15)));
    let firm = |p: IVec3| reg.info(w.get(p)).blocks_motion && !reg.block(w.get(p)).is("LeavesBlock");
    let stand = |x: i32, z: i32| (low..=high).filter(move |y| firm(IVec3::new(x, y - 1, z)) && !firm(IVec3::new(x, *y, z)) && !firm(IVec3::new(x, y + 1, z)));
    let mut line: Vec<(Vec2, Vec2)> = vec![];
    for s in points.windows(2) {
        let (a, b) = (Vec2::new(s[0][0] as f32, s[0][1] as f32), Vec2::new(s[1][0] as f32, s[1][1] as f32));
        let n = a.distance(b).round().max(1.0) as i32;
        line.extend((0..n).map(|k| (a.lerp(b, k as f32 / n as f32), (b - a).normalize_or_zero())));
    }
    // Most of a path lies in the open, so its usual height is that of the highest ground.
    let mut tops: Vec<i32> = line.iter().filter_map(|(p, _)| stand(p.x.round() as i32, p.y.round() as i32).last()).collect();
    tops.sort_unstable();
    let Some(mut near) = y.map(|y| y + 1).or(tops.get(tops.len() / 2).copied()) else { return vec![] };
    let mut out = vec![];
    for (p, d) in line {
        let (x, z) = (p.x.round() as i32, p.y.round() as i32);
        if let Some(y) = stand(x, z).min_by_key(|y| (y - near).abs()).filter(|y| (y - near).abs() < 12) {
            near = y;
            out.push((IVec3::new(x, y, z), d));
        }
    }
    out
}

/// Places to look from along every path, in the order they are walked. Paths take turns, so the
/// first pages show some of each.
pub fn stops(reg: &Registry, w: &World, m: &Map) -> Vec<Stop> {
    const APART: usize = 22;
    let mut each: Vec<Vec<Stop>> = vec![];
    for i in m.items.iter().filter(|i| i.kind == What::Path) {
        let s = steps(reg, w, &i.points, i.y);
        let mut own = vec![];
        // The last stretch would only look at the end from too near.
        for at in (4..s.len().saturating_sub(6)).step_by(APART).chain((4..11).contains(&s.len()).then_some(0)) {
            let (p, _) = s[at];
            let ahead = s[(at + 14).min(s.len() - 1)].0;
            own.push(Stop { path: i.name.clone(), eye: p.as_vec3() + Vec3::new(0.5, 1.62, 0.5), to: ahead.as_vec3() + Vec3::new(0.5, 1.8, 0.5) });
        }
        each.push(own);
    }
    let mut out = vec![];
    let mut each: Vec<_> = each.into_iter().map(|e| e.into_iter()).collect();
    loop {
        let before = out.len();
        for e in &mut each {
            out.extend(e.by_ref().take(2));
        }
        if out.len() == before {
            return out;
        }
    }
}

/// Stretches of path with nothing beside them on one side: no door, window, plant, lamp, goods or
/// anything else that is more than whole blocks of ground and wall.
pub fn bare(reg: &Registry, w: &World, m: &Map) -> Vec<String> {
    const WINDOW: usize = 8;
    let entities: HashSet<IVec3> = w.entities().map(|e| e.cell()).collect();
    let thing = |p: IVec3| {
        let s = w.get(p);
        let (b, i) = (reg.block(s), reg.info(s));
        let n = b.short();
        if i.air {
            return entities.contains(&p);
        }
        // Slabs and stairs of a slope or a wall are its shape, not something in it.
        let plain = i.full_cube && !i.emissive || b.is("SlabBlock") || b.is("StairBlock") || b.is("WallBlock") || b.is("LiquidBlock") || matches!(n, "short_grass" | "grass" | "dirt_path" | "snow");
        !plain || ["_log", "_wood", "barrel", "bookshelf", "hay_block", "pumpkin", "melon", "_wool", "crafting_table", "furnace", "smoker"].iter().any(|e| n.ends_with(e))
    };
    let mut out = vec![];
    for i in m.items.iter().filter(|i| i.kind == What::Path) {
        let s = steps(reg, w, &i.points, i.y);
        let half = i.width.unwrap_or(3.0) / 2.0;
        for (side, name) in [(-1.0, "left"), (1.0, "right")] {
            // The number of things beside each step.
            let count: Vec<usize> = s
                .iter()
                .map(|(p, d)| {
                    let across = Vec2::new(-d.y, d.x) * side;
                    let cells: HashSet<IVec3> = (0..=5)
                        .flat_map(|k| {
                            let q = Vec2::new(p.x as f32, p.z as f32) + across * (half + k as f32);
                            (0..=5).map(move |y| IVec3::new(q.x.round() as i32, p.y + y, q.y.round() as i32))
                        })
                        .collect();
                    cells.into_iter().filter(|q| thing(*q)).count()
                })
                .collect();
            let empty: Vec<bool> = (0..s.len()).map(|k| count[k.saturating_sub(WINDOW / 2)..(k + WINDOW / 2).min(s.len())].iter().sum::<usize>() < 3).collect();
            let mut from = None;
            for k in 0..=s.len() {
                match (empty.get(k).copied().unwrap_or(false), from) {
                    (true, None) => from = Some(k),
                    (false, Some(f)) => {
                        if k - f >= 16 {
                            let (a, b) = (s[f].0, s[k - 1].0);
                            out.push((k - f, format!("{} blocks of \"{}\" have nothing beside them on the {name}, walking from ({}, {}, {}) to ({}, {}, {})", k - f, i.name, a.x, a.y, a.z, b.x, b.y, b.z)));
                        }
                        from = None;
                    }
                    _ => {}
                }
            }
        }
    }
    out.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
    let more = out.len().saturating_sub(6);
    let mut out: Vec<String> = out.into_iter().take(6).map(|(_, s)| s).collect();
    if more > 0 {
        out.push(format!("{more} more bare stretches"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_street_sides_are_found() {
        let a = aib_assets::Assets::load(aib_assets::setup::DEFAULT_VERSION).unwrap();
        let s = |n: &str| a.registry.parse_state(n).unwrap();
        let mut w = World::default();
        w.fill(IVec3::new(-5, 0, -20), IVec3::new(65, 9, 20), s("stone"));
        w.fill(IVec3::new(-5, 10, -20), IVec3::new(65, 10, 20), s("grass_block"));
        // A plain wall on one side; lamps, plants and barrels on the other.
        w.fill(IVec3::new(0, 11, -5), IVec3::new(60, 16, -4), s("stone_bricks"));
        for x in (0..60).step_by(4) {
            w.set(IVec3::new(x, 11, 4), s("poppy"));
            w.set(IVec3::new(x + 1, 11, 4), s("barrel"));
        }
        let m: Map = serde_json::from_str(r#"{"items":[{"name":"high street","kind":"path","points":[[0,0],[60,0]],"width":5}]}"#).unwrap();
        let l = bare(&a.registry, &w, &m);
        assert_eq!(l.len(), 1, "{l:?}");
        assert!(l[0].contains("on the left") && l[0].contains("(0, 11, 0)"), "{l:?}");
        let v = stops(&a.registry, &w, &m);
        assert!(v.len() >= 2 && v.iter().all(|s| s.eye.y == 12.62 && s.to.x > s.eye.x));
        w.fill(IVec3::new(0, 11, -3), IVec3::new(60, 11, -3), s("oak_fence"));
        assert!(bare(&a.registry, &w, &m).is_empty());
    }
}
