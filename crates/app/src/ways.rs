//! Follows the ways through a build like a player: doorways that lead nowhere, rooms nobody can
//! walk into, boats that do not fit under a bridge, and gaps between steps and paving.
use crate::inside::{self, Floor};
use aib_build::map::{Map, What};
use aib_core::world::local_pos;
use aib_core::{Dir, IVec3, Registry, StateId, World};
use glam::{Vec2, Vec3};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;

type Boxes = Vec<(Vec3, Vec3)>;

/// The most a player climbs by jumping.
pub const CLIMB: f32 = 1.25;
/// A fall nobody minds.
const FALL: f32 = 3.2;

/// Where a player can stand in these sections, by supporting block, and how high.
pub fn ground(reg: &Registry, models: &aib_assets::BlockModels, world: &World, keys: &[IVec3]) -> FxHashMap<IVec3, f32> {
    keys.par_iter()
        .filter_map(|k| Some((*k, world.section(*k)?)))
        .flat_map_iter(|(k, sec)| {
            let mut solid: FxHashMap<StateId, Boxes> = FxHashMap::default();
            let mut out = vec![];
            for i in 0..4096 {
                let s = sec.get(i);
                if s == StateId::AIR {
                    continue;
                }
                let p = k * 16 + local_pos(i);
                let b = reg.block(s);
                if !reg.info(s).blocks_motion || reg.info(world.get(p + IVec3::Y)).full_cube || ["FenceBlock", "WallBlock", "IronBarsBlock", "LeavesBlock"].iter().any(|c| b.is(c)) {
                    continue;
                }
                let mut of = |s: StateId| solid.entry(s).or_insert_with(|| crate::walk::solids(reg, models, s)).clone();
                let Some(top) = of(s).iter().map(|b| b.1.y).reduce(f32::max) else { continue };
                let blocked = (1..=2).any(|up| of(world.get(p + IVec3::Y * up)).iter().any(|b| b.0.y + (up as f32) < top + 1.8));
                if !blocked {
                    out.push((p, p.y as f32 + top));
                }
            }
            out
        })
        .collect()
}

/// A supporting block, or a cell with something to climb.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Spot {
    On(IVec3),
    Climb(IVec3),
}

struct Ways<'a> {
    reg: &'a Registry,
    world: &'a World,
    ground: FxHashMap<IVec3, f32>,
    /// Per state: how high it stands in the way, and whether it can be climbed.
    tall: Vec<Option<f32>>,
    climb: Vec<bool>,
}

impl<'a> Ways<'a> {
    fn new(reg: &'a Registry, models: &aib_assets::BlockModels, world: &'a World, ground: FxHashMap<IVec3, f32>) -> Ways<'a> {
        let states = || (0..reg.states.len() as u16).map(StateId);
        let tall = states().map(|s| if reg.info(s).blocks_motion { crate::walk::solids(reg, models, s).iter().map(|b| b.1.y).reduce(f32::max) } else { None }).collect();
        let climb = states().map(|s| ["LadderBlock", "VineBlock", "ScaffoldingBlock"].iter().any(|c| reg.block(s).is(c))).collect();
        Ways { reg, world, ground, tall, climb }
    }
    fn tall(&self, p: IVec3) -> f32 {
        self.tall[self.world.get(p).0 as usize].unwrap_or(0.0)
    }
    fn climbs(&self, p: IVec3) -> bool {
        self.climb[self.world.get(p).0 as usize]
    }
    fn hatch(&self, p: IVec3) -> bool {
        self.reg.block(self.world.get(p)).is("TrapDoorBlock")
    }
    fn next(&self, at: Spot, fall: f32) -> Vec<Spot> {
        let mut out = vec![];
        match at {
            Spot::On(g) => {
                let h = self.ground[&g];
                let feet = g.with_y((h + 0.01).floor() as i32);
                for d in Dir::HORIZONTAL.map(|d| d.offset()) {
                    for y in -4..=2 {
                        let q = g + d + IVec3::Y * y;
                        let Some(by) = self.ground.get(&q).map(|t| t - h) else { continue };
                        // Stepping off an edge needs an open space beside it.
                        let clear = by >= -CLIMB || (0..2).all(|u| self.tall(feet + d + IVec3::Y * u) < 0.6);
                        if by <= CLIMB && by >= -fall && clear {
                            out.push(Spot::On(q));
                        }
                    }
                }
                for d in Dir::HORIZONTAL.map(|d| d.offset()).into_iter().chain([IVec3::ZERO]) {
                    out.extend((-2..=1).map(|y| feet + d + IVec3::Y * y).filter(|c| self.climbs(*c)).map(Spot::Climb));
                }
            }
            Spot::Climb(l) => {
                out.extend([l + IVec3::Y, l - IVec3::Y].into_iter().filter(|c| self.climbs(*c) || self.hatch(*c)).map(Spot::Climb));
                for d in Dir::HORIZONTAL.map(|d| d.offset()).into_iter().chain([IVec3::ZERO]) {
                    for y in -2..=1 {
                        let q = l + d + IVec3::Y * y;
                        if self.ground.get(&q).is_some_and(|h| (h - l.y as f32).abs() <= CLIMB) {
                            out.push(Spot::On(q));
                        }
                    }
                }
            }
        }
        out
    }
    fn spread(&self, from: Vec<Spot>, fall: f32, may: &dyn Fn(IVec3) -> bool, seen: &mut FxHashSet<Spot>) -> Vec<Spot> {
        let mut all: Vec<Spot> = from.into_iter().filter(|s| seen.insert(*s)).collect();
        let mut i = 0;
        while i < all.len() {
            for n in self.next(all[i], fall) {
                let (Spot::On(p) | Spot::Climb(p)) = n;
                if may(p) && seen.insert(n) {
                    all.push(n);
                }
            }
            i += 1;
        }
        all
    }
    /// Everywhere that can be walked to from the largest connected place.
    fn reached(&self, may: &dyn Fn(IVec3) -> bool) -> FxHashSet<Spot> {
        let mut keys: Vec<IVec3> = self.ground.keys().copied().filter(|p| may(*p)).collect();
        keys.sort_unstable_by_key(|p| (p.y, p.z, p.x));
        let mut seen = FxHashSet::default();
        let mut best = vec![];
        for p in keys {
            if !seen.contains(&Spot::On(p)) {
                let all = self.spread(vec![Spot::On(p)], CLIMB, may, &mut seen);
                if all.len() > best.len() {
                    best = all;
                }
            }
        }
        let mut out = FxHashSet::default();
        self.spread(best, FALL, may, &mut out);
        out
    }
    fn enters(&self, f: &Floor, by: &FxHashSet<Spot>) -> bool {
        f.cells.iter().any(|c| [*c, *c - IVec3::Y].iter().any(|p| by.contains(&Spot::On(*p))))
    }

    /// Doorways out of rooms that open onto a drop, or into something.
    fn doorways(&self, rooms: &[Floor], changed: &dyn Fn(IVec3) -> bool, out: &mut Vec<(String, IVec3)>) {
        const Y: IVec3 = IVec3::Y;
        let block = |p: IVec3| self.reg.block(self.world.get(p));
        let open = |p: IVec3| self.tall(p) < 0.6 && self.tall(p + Y) == 0.0;
        let wall = |p: IVec3| self.tall(p) >= 1.0 && self.tall(p + Y) >= 1.0;
        let mut seen: FxHashSet<IVec3> = FxHashSet::default();
        for c in rooms.iter().flat_map(|r| &r.cells) {
            for d in Dir::HORIZONTAL {
                let (ahead, side) = (d.offset(), d.clockwise().offset());
                let o = *c + ahead;
                if !open(o) || self.tall(o - Y) < 0.5 || self.tall(o + Y * 2) == 0.0 && self.tall(o + Y * 3) == 0.0 {
                    continue;
                }
                // At most three wide, between two pieces of wall.
                let edge = |s: IVec3| (1..=3).find(|n| !open(o + s * *n)).filter(|n| wall(o + s * *n));
                let (Some(l), Some(r)) = (edge(-side), edge(side)) else { continue };
                if l + r > 4 || wall(*c - side * l) && wall(*c + side * r) {
                    continue;
                }
                let door = block(o).is("DoorBlock");
                let mut beyond = o + ahead;
                while open(beyond) && wall(beyond - side * l) && wall(beyond + side * r) && (beyond - o).abs().max_element() < 4 {
                    beyond += ahead;
                }
                if (beyond - o).abs().max_element() > 3 || (0..6).any(|y| self.climbs(beyond - Y * y)) {
                    continue;
                }
                let what = if !open(beyond) {
                    let q = if self.tall(beyond) >= 0.6 { beyond } else { beyond + Y };
                    let b = block(q);
                    // Without a door, solid blocks mean a niche or a corner.
                    if !door && !["FenceBlock", "WallBlock", "IronBarsBlock"].iter().any(|c| b.is(c)) || b.is("StairBlock") {
                        continue;
                    }
                    format!("doorway blocked by {}", b.short())
                } else {
                    let drop = (1..).take_while(|n| *n < 40 && self.tall(beyond - Y * *n) == 0.0 && self.reg.info(self.world.get(beyond - Y * *n)).fluid.is_none()).count();
                    if drop < 2 {
                        continue;
                    }
                    "doorway opening onto a drop".into()
                };
                if (-3..=2).any(|y| changed(beyond + Y * y) || changed(o + Y * y)) && seen.insert(o) {
                    out.push((what, o));
                }
            }
        }
    }
}

fn soil(n: &str) -> bool {
    matches!(n, "grass_block" | "dirt" | "coarse_dirt" | "rooted_dirt" | "podzol" | "mycelium" | "moss_block" | "sand" | "red_sand" | "snow_block")
}

/// Bare ground between the end of a flight of steps and the paving it leads to.
fn unpaved(reg: &Registry, world: &World, keys: &[IVec3], changed: &dyn Fn(IVec3) -> bool, out: &mut Vec<(String, IVec3)>) {
    let steps: Vec<bool> = (0..reg.states.len() as u16).map(StateId).map(|s| reg.block(s).is("StairBlock") && reg.get(s, "half") == Some("bottom")).collect();
    let name = |p: IVec3| reg.block(world.get(p)).short();
    for k in keys {
        let Some(sec) = world.section(*k) else { continue };
        for p in (0..4096).filter(|i| steps[sec.get(*i).0 as usize]).map(|i| *k * 16 + local_pos(i)) {
            let Some(up) = Dir::HORIZONTAL.into_iter().find(|d| reg.get(world.get(p), "facing") == Some(d.name())) else { continue };
            let side = up.clockwise().offset();
            // Two or more steps wide, so steps strewn over a slope do not count.
            if ![side, -side].iter().any(|s| steps[world.get(p + *s).0 as usize]) {
                continue;
            }
            for (first, ahead) in [(p + up.offset(), up.offset()), (p - up.offset() - IVec3::Y, -up.offset())] {
                let bare = (0..4).take_while(|n| soil(name(first + ahead * *n)) && !reg.info(world.get(first + ahead * *n + IVec3::Y)).blocks_motion).count() as i32;
                if !(1..=3).contains(&bare) {
                    continue;
                }
                let end = first + ahead * bare;
                let paved = |q: IVec3| reg.info(world.get(q)).blocks_motion && !reg.info(world.get(q + IVec3::Y)).blocks_motion && !aib_build::cuts::terrain(name(q)) || ["cobblestone", "mossy_cobblestone", "dirt_path", "stone_bricks"].contains(&name(q));
                if paved(end) && paved(end + ahead) && (0..=bare).any(|n| changed(first + ahead * n) || changed(p)) {
                    out.push((format!("{} between steps and paving", name(first)), first));
                }
            }
        }
    }
}

/// Mistakes along the ways through a build. With `before`, only where something changed.
pub fn find(reg: &Registry, models: &aib_assets::BlockModels, world: &World, before: Option<&World>, keys: &[IVec3]) -> Vec<(String, IVec3)> {
    let mut out = vec![];
    let changed = |p: IVec3| before.is_none_or(|b| b.get(p) != world.get(p));
    unpaved(reg, world, keys, &changed, &mut out);
    let area = keys.iter().fold(None, |a: Option<(IVec3, IVec3)>, k| Some(a.map_or((*k, *k), |(l, h)| (l.min(*k), h.max(*k))))).map(|(l, h)| (l * 16, h * 16 + 15));
    let mut rooms = inside::find(reg, world, area).0;
    if before.is_some() {
        rooms.retain(|r| area.is_some_and(|(lo, hi)| r.lo.cmple(hi).all() && r.hi.cmpge(lo).all()));
    }
    Ways::new(reg, models, world, FxHashMap::default()).doorways(&rooms, &changed, &mut out);
    out
}

/// Rooms that cannot be walked into, rooms entered only from outside their part of the map, and
/// buildings where some windows are glazed and others are not.
pub fn access(reg: &Registry, models: &aib_assets::BlockModels, world: &World, map: Option<&Map>) -> Vec<String> {
    let keys: Vec<IVec3> = world.sections().map(|(k, _)| k).collect();
    let w = Ways::new(reg, models, world, ground(reg, models, world, &keys));
    let rooms = inside::find(reg, world, None).0;
    let place = |f: &Floor| {
        let c = f.cells[f.cells.len() / 2];
        let n = world.piece_at(c - IVec3::Y);
        format!("({}, {}, {}){}", c.x, c.y, c.z, if n == aib_core::world::MAIN { String::new() } else { format!(" in \"{n}\"") })
    };
    let list = |l: &[&Floor]| { let more = if l.len() > 12 { format!(", and {} more", l.len() - 12) } else { String::new() }; l.iter().take(12).map(|f| place(f)).collect::<Vec<_>>().join(", ") + &more };
    let mut out = vec![];
    let all = w.reached(&|_| true);
    let (inside, mut shut): (Vec<&Floor>, Vec<&Floor>) = rooms.iter().partition(|f| w.enters(f, &all));
    // Hollows left between the ground and what stands on it are not rooms.
    shut.retain(|f| world.piece_at(f.cells[f.cells.len() / 2] - IVec3::Y) != "island" && f.cells.iter().filter(|c| aib_build::cuts::terrain(reg.block(world.get(**c - IVec3::Y)).short())).count() * 2 < f.cells.len());
    if !shut.is_empty() {
        out.push(format!("{} rooms or lofts that nobody can walk into. Give each a door, stairs or a ladder that leads there, or leave it sealed on purpose: {}", shut.len(), list(&shut)));
    }
    for z in map.iter().flat_map(|m| &m.items).filter(|i| i.kind == What::Zone) {
        let within = |p: IVec3| z.distance(Vec2::new(p.x as f32, p.z as f32)) <= 0.5;
        let mine: Vec<&Floor> = inside.iter().copied().filter(|f| f.cells.iter().any(|c| within(*c))).collect();
        if mine.len() < 4 {
            continue;
        }
        let near = w.reached(&within);
        let far: Vec<&Floor> = mine.iter().copied().filter(|f| !w.enters(f, &near)).collect();
        // Where most rooms are like that, the zone is simply open.
        if !far.is_empty() && far.len() * 3 < mine.len() {
            out.push(format!("{} rooms of \"{}\" can only be entered by leaving it first, so their doors may be on the wrong side: {}", far.len(), z.name, list(&far)));
        }
    }
    let mut windows: BTreeMap<&str, (usize, usize, IVec3)> = BTreeMap::new();
    let cells: FxHashSet<IVec3> = rooms.iter().flat_map(|f| f.cells.iter().copied()).collect();
    // A column of the room behind the wall, up to window height.
    let room = |p: IVec3| (0..5).any(|y| cells.contains(&(p - IVec3::Y * y)));
    for c in &cells {
        for d in Dir::HORIZONTAL {
            let (a, s) = (d.offset(), d.clockwise().offset());
            for y in 1..5 {
                let p = *c + a + IVec3::Y * y;
                let cube = |q: IVec3| reg.info(world.get(q)).full_cube;
                // The lowest cell of an opening one wide, with a sill under it and the open air behind.
                if !cube(p - IVec3::Y) || !cube(p - s) || !cube(p + s) || room(p + a) || w.tall(p - a) > 0.0 {
                    continue;
                }
                let tall = (0..4).take_while(|n| !cube(p + IVec3::Y * *n)).count() as i32;
                if !(1..=3).contains(&tall) {
                    continue;
                }
                let glazed = (0..tall).any(|n| (0..2).any(|k| { let b = reg.block(world.get(p + IVec3::Y * n + a * k)); b.is("IronBarsBlock") || b.short().contains("glass") || b.is("TrapDoorBlock") }));
                if !glazed && !(0..tall).all(|n| (0..2).all(|k| reg.info(world.get(p + IVec3::Y * n + a * k)).air)) {
                    continue;
                }
                let e = windows.entry(world.piece_at(p - IVec3::Y)).or_insert((0, 0, p));
                if glazed { e.0 += 1 } else { if e.1 == 0 { e.2 = p } e.1 += 1 }
            }
        }
    }
    let mixed: Vec<String> = windows.iter().filter(|(_, (g, e, _))| *g > 0 && *e > 0).map(|(n, (g, e, p))| format!("\"{n}\" {g} filled and {e} empty, such as ({}, {}, {})", p.x, p.y, p.z)).collect();
    if !mixed.is_empty() {
        out.push(format!("Windows are filled with glass, bars or shutters in some places and empty holes in others. Settle on a rule that visitors can see, and fill the rest: {}", mixed.join("; ")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load() -> aib_assets::Assets {
        aib_assets::Assets::load(aib_assets::setup::DEFAULT_VERSION).unwrap()
    }
    fn v(x: i32, y: i32, z: i32) -> IVec3 {
        IVec3::new(x, y, z)
    }
    fn all(a: &aib_assets::Assets, w: &World) -> Vec<(String, IVec3)> {
        let keys: Vec<IVec3> = w.sections().map(|(k, _)| k).collect();
        let mut l = find(&a.registry, &a.models, w, None, &keys);
        l.sort_by(|a, b| a.0.cmp(&b.0));
        l
    }

    #[test]
    fn doorways_need_somewhere_to_go() {
        let a = load();
        let s = |n: &str| a.registry.parse_state(n).unwrap();
        let mut w = World::default();
        w.fill(v(-20, 0, -20), v(20, 0, 20), s("stone"));
        // Two storeys, with a door below and a ladder between them.
        w.fill(v(-5, 1, -5), v(5, 12, 5), s("oak_planks"));
        w.fill(v(-4, 1, -4), v(4, 5, 4), StateId::AIR);
        w.fill(v(-4, 7, -4), v(4, 11, 4), StateId::AIR);
        w.fill(v(-4, 1, 0), v(-4, 6, 0), s("ladder[facing=east]"));
        w.set(v(0, 1, 5), s("oak_door[facing=north,half=lower]"));
        w.set(v(0, 2, 5), s("oak_door[facing=north,half=upper]"));
        assert_eq!(all(&a, &w), []);
        assert_eq!(access(&a.registry, &a.models, &w, None), Vec::<String>::new());
        let mut bad = w.clone();
        bad.fill(v(0, 7, 5), v(0, 8, 5), StateId::AIR);
        bad.fill(v(5, 1, 0), v(5, 2, 0), StateId::AIR);
        bad.set(v(6, 1, 0), s("oak_fence"));
        assert_eq!(all(&a, &bad), [("doorway blocked by oak_fence".into(), v(5, 1, 0)), ("doorway opening onto a drop".into(), v(0, 7, 5))]);
        // A balcony makes the upper one fine.
        bad.fill(v(-1, 6, 6), v(1, 6, 7), s("oak_planks"));
        bad.set(v(6, 1, 0), StateId::AIR);
        assert_eq!(all(&a, &bad), []);
        w.fill(v(-4, 1, 0), v(-4, 6, 0), s("oak_planks"));
        let shut = access(&a.registry, &a.models, &w, None);
        assert!(shut.len() == 1 && shut[0].starts_with("1 rooms or lofts") && shut[0].contains(", 7, "), "{shut:?}");
    }

    #[test]
    fn rooms_belong_to_their_side_of_the_wall() {
        let a = load();
        let s = |n: &str| a.registry.parse_state(n).unwrap();
        let mut w = World::default();
        w.fill(v(-60, 0, -60), v(60, 0, 60), s("stone"));
        for (lo, hi) in [(v(-30, 1, -30), v(30, 6, -30)), (v(-30, 1, 30), v(30, 6, 30)), (v(-30, 1, -30), v(-30, 6, 30)), (v(30, 1, -30), v(30, 6, 30))] {
            w.fill(lo, hi, s("bricks"));
        }
        w.fill(v(-1, 1, -30), v(1, 3, -30), StateId::AIR);
        for (i, x) in [-20, -10, 0, 10, 20].into_iter().enumerate() {
            w.fill(v(x - 3, 1, 25), v(x + 3, 6, 31), s("oak_planks"));
            w.fill(v(x - 2, 1, 26), v(x + 2, 5, 30), StateId::AIR);
            let z = if i == 3 { 31 } else { 25 };
            w.fill(v(x, 1, z), v(x, 2, z), StateId::AIR);
        }
        let mut m = Map::default();
        m.change(rmcp::serde_json::from_str(r#"[{"name":"town","kind":"zone","area":[-30,-30,30,30]}]"#).unwrap(), &[]).unwrap();
        let l = access(&a.registry, &a.models, &w, Some(&m));
        assert!(l.len() == 1 && l[0].starts_with("1 rooms of \"town\" can only be entered by leaving it first") && l[0].contains("(10, 1, "), "{l:?}");
    }

    #[test]
    fn steps_meet_paving() {
        let a = load();
        let s = |n: &str| a.registry.parse_state(n).unwrap();
        let mut w = World::default();
        w.fill(v(-9, 0, -20), v(9, 0, 20), s("grass_block"));
        w.fill(v(-9, 1, 5), v(9, 1, 20), s("grass_block"));
        w.fill(v(-2, 1, 4), v(2, 1, 4), s("stone_stairs[facing=south]"));
        w.fill(v(-2, 0, -10), v(2, 0, 3), s("cobblestone"));
        w.fill(v(-2, 1, 7), v(2, 1, 20), s("cobblestone"));
        assert_eq!(all(&a, &w).len(), 5);
        w.fill(v(-2, 1, 5), v(2, 1, 6), s("cobblestone"));
        assert_eq!(all(&a, &w), []);
    }
}
