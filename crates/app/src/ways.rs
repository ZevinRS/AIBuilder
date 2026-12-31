//! Follows the ways through a build like a player: doorways that lead nowhere, rooms nobody can
//! walk into, inner walls that stop short, doors off the middle of their recess, and gaps between steps and paving.
use crate::inside::{self, Floor};
use aib_core::world::local_pos;
use aib_core::{Dir, IVec3, Registry, StateId, World};
use glam::Vec3;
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
    fn spread(&self, from: Vec<Spot>, fall: f32, seen: &mut FxHashSet<Spot>) -> Vec<Spot> {
        let mut all: Vec<Spot> = from.into_iter().filter(|s| seen.insert(*s)).collect();
        let mut i = 0;
        while i < all.len() {
            for n in self.next(all[i], fall) {
                if seen.insert(n) {
                    all.push(n);
                }
            }
            i += 1;
        }
        all
    }
    /// Everywhere that can be walked to from the largest connected place.
    fn reached(&self) -> FxHashSet<Spot> {
        let mut keys: Vec<IVec3> = self.ground.keys().copied().collect();
        keys.sort_unstable_by_key(|p| (p.y, p.z, p.x));
        let mut seen = FxHashSet::default();
        let mut best = vec![];
        for p in keys {
            if !seen.contains(&Spot::On(p)) {
                let all = self.spread(vec![Spot::On(p)], CLIMB, &mut seen);
                if all.len() > best.len() {
                    best = all;
                }
            }
        }
        let mut out = FxHashSet::default();
        self.spread(best, FALL, &mut out);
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
                // A whole block up or down with floor behind it takes a jump. Ground outside is uneven anyway.
                let floor = |p: IVec3| self.tall(p) == 1.0 && open(p + Y) && !block(p).is("StairBlock") && !aib_build::cuts::terrain(block(p).short());
                let what = if floor(beyond) && floor(beyond + ahead) || open(beyond) && self.tall(beyond - Y) == 0.0 && floor(beyond - Y * 2) && floor(beyond - Y * 2 + ahead) {
                    "doorway a whole block above or below the floor behind it, with no step".into()
                } else if !open(beyond) {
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

/// Inner walls that leave a slot of one or two blocks before the wall they run up to.
fn short_walls(reg: &Registry, world: &World, rooms: &[Floor], changed: &dyn Fn(IVec3) -> bool, out: &mut Vec<(String, IVec3)>) {
    let cube = |p: IVec3| reg.info(world.get(p)).full_cube;
    let clear = |p: IVec3| !reg.info(world.get(p)).blocks_motion;
    let wall = |p: IVec3| (0..3).all(|y| cube(p + IVec3::Y * y));
    for c in rooms.iter().flat_map(|r| &r.cells) {
        for d in Dir::HORIZONTAL {
            let (a, side) = (d.offset(), d.clockwise().offset());
            // The end of a wall one block thick, open on both sides.
            let thin = |p: IVec3| wall(p) && (0..3).all(|y| clear(p + side + IVec3::Y * y) && clear(p - side + IVec3::Y * y));
            if !thin(*c - a) || !thin(*c - a * 2) {
                continue;
            }
            // Open as high as the wall, or up to a ceiling. A lintel makes it a doorway.
            let open = (0..12).take_while(|y| clear(*c + IVec3::Y * *y)).count() as i32;
            let top = *c + IVec3::Y * open;
            let high = open.min((0..12).take_while(|y| cube(*c - a + IVec3::Y * *y)).count() as i32);
            if high < 3 || high == open && [side, -side].iter().any(|s| clear(top + *s)) {
                continue;
            }
            let gap = |p: IVec3| (0..high).all(|y| clear(p + IVec3::Y * y)) && [side, -side].iter().all(|s| (0..2).all(|y| clear(p + *s + IVec3::Y * y)));
            let Some(n) = (1..=3).find(|n| !gap(*c + a * (*n - 1))).map(|n| n - 1).filter(|n| (1..=2).contains(n)) else { continue };
            let end = *c + a * n;
            // It runs up to the face of another wall, not to the other half of an opening.
            if [end, end + side, end - side].iter().all(|p| (0..3).all(|y| !clear(*p + IVec3::Y * y))) && (-2..=n).any(|k| (0..high).any(|y| changed(*c + a * k + IVec3::Y * y))) {
                out.push((format!("inner wall stopping {n} short of the wall it runs to"), *c));
            }
        }
    }
}

/// Doors that sit to one side of the recess or porch they are in.
fn off_centre(reg: &Registry, world: &World, keys: &[IVec3], changed: &dyn Fn(IVec3) -> bool, out: &mut Vec<(String, IVec3)>) {
    const FAR: i32 = 3;
    let doors: Vec<bool> = (0..reg.states.len() as u16).map(StateId).map(|s| reg.block(s).is("DoorBlock") && reg.get(s, "half") == Some("lower")).collect();
    let door = |p: IVec3| doors[world.get(p).0 as usize];
    let wall = |p: IVec3| (0..2).all(|y| reg.info(world.get(p + IVec3::Y * y)).full_cube);
    for k in keys {
        let Some(sec) = world.section(*k) else { continue };
        for p in (0..4096).filter(|i| doors[sec.get(*i).0 as usize]).map(|i| *k * 16 + local_pos(i)) {
            let Some(f) = Dir::HORIZONTAL.into_iter().find(|d| reg.get(world.get(p), "facing") == Some(d.name())) else { continue };
            let (ahead, side) = (f.offset(), f.clockwise().offset().abs());
            if door(p - side) {
                continue;
            }
            let wide = (1..5).take_while(|n| door(p + side * *n)).count() as i32 + 1;
            let last = p + side * (wide - 1);
            let skew = [ahead, -ahead].iter().find_map(|d| {
                let mut skew = None;
                for n in 1..=8 {
                    let row = *d * n;
                    if (0..wide).any(|i| wall(p + side * i + row)) {
                        return None;
                    }
                    let room = |from: IVec3, to: IVec3| (0..=FAR).take_while(|i| !wall(from + row + to * (*i + 1))).count() as i32;
                    let (a, b) = (room(p, -side), room(last, side));
                    // Out in the open, so what came before was a recess and not a room.
                    if a > FAR || b > FAR {
                        return skew;
                    }
                    if a != b {
                        skew = Some(wide + a + b);
                    }
                }
                None
            });
            let Some(recess) = skew else { continue };
            let news = |q: IVec3| changed(q) || changed(q + IVec3::Y);
            if (-8..=8).any(|n| (-FAR - 1..wide + FAR + 1).any(|i| news(p + ahead * n + side * i))) {
                out.push((format!("door {wide} wide sitting to one side of a recess {recess} wide"), p));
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
    off_centre(reg, world, keys, &changed, &mut out);
    let area = keys.iter().fold(None, |a: Option<(IVec3, IVec3)>, k| Some(a.map_or((*k, *k), |(l, h)| (l.min(*k), h.max(*k))))).map(|(l, h)| (l * 16, h * 16 + 15));
    let mut rooms = inside::find(reg, world, area).0;
    if before.is_some() {
        rooms.retain(|r| area.is_some_and(|(lo, hi)| r.lo.cmple(hi).all() && r.hi.cmpge(lo).all()));
    }
    short_walls(reg, world, &rooms, &changed, &mut out);
    Ways::new(reg, models, world, FxHashMap::default()).doorways(&rooms, &changed, &mut out);
    out
}

/// Rooms that cannot be walked into, and buildings where some windows are glazed and others are not.
pub fn access(reg: &Registry, models: &aib_assets::BlockModels, world: &World) -> Vec<String> {
    let keys: Vec<IVec3> = world.sections().map(|(k, _)| k).collect();
    let w = Ways::new(reg, models, world, ground(reg, models, world, &keys));
    let rooms = inside::find(reg, world, None).0;
    let place = |f: &Floor| {
        let c = f.cells[f.cells.len() / 2];
        let n = world.piece_at(c - IVec3::Y);
        format!("({}, {}, {}){}", c.x, c.y, c.z, if n == aib_core::world::MAIN { String::new() } else { format!(" in \"{n}\"") })
    };
    // By piece, since a long row of houses usually shares one mistake.
    let list = |l: &[&Floor]| {
        let mut by: Vec<(&str, Vec<&Floor>)> = vec![];
        for f in l {
            let n = world.piece_at(f.cells[f.cells.len() / 2] - IVec3::Y);
            match by.iter_mut().find(|b| b.0 == n) {
                Some(b) => b.1.push(f),
                None => by.push((n, vec![f])),
            }
        }
        by.sort_by_key(|b| std::cmp::Reverse(b.1.len()));
        let more = if by.len() > 12 { format!("; and others in {} more pieces", by.len() - 12) } else { String::new() };
        let some = |b: &(&str, Vec<&Floor>)| if b.1.len() > 3 { format!("{} such as {}", b.1.len(), place(b.1[0])) } else { b.1.iter().map(|f| place(f)).collect::<Vec<_>>().join(", ") };
        by.iter().take(12).map(some).collect::<Vec<_>>().join("; ") + &more
    };
    let mut out = vec![];
    let all = w.reached();
    let mut shut: Vec<&Floor> = rooms.iter().filter(|f| !w.enters(f, &all)).collect();
    // Hollows left between the ground and what stands on it are not rooms.
    shut.retain(|f| world.piece_at(f.cells[f.cells.len() / 2] - IVec3::Y) != "island" && f.cells.iter().filter(|c| aib_build::cuts::terrain(reg.block(world.get(**c - IVec3::Y)).short())).count() * 2 < f.cells.len());
    if !shut.is_empty() {
        out.push(format!("{} rooms or lofts that nobody can walk into. Give each a door, stairs or a ladder that leads there, or leave it sealed on purpose: {}", shut.len(), list(&shut)));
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

/// Whether a player gets from the first place to each of the others, and back.
pub fn walk(reg: &Registry, models: &aib_assets::BlockModels, world: &World, stops: &[IVec3]) -> anyhow::Result<String> {
    if !(2..=40).contains(&stops.len()) {
        anyhow::bail!("walk needs the start and 1 to 39 places to go");
    }
    let keys: Vec<IVec3> = world.sections().map(|(k, _)| k).collect();
    let w = Ways::new(reg, models, world, ground(reg, models, world, &keys));
    let name = |p: IVec3| format!("({}, {}, {})", p.x, p.y, p.z);
    // The nearest spot to stand on; positions name the cell of the feet.
    let stand = |p: IVec3| {
        aib_core::world::iter_box(p - IVec3::new(2, 3, 2), p + IVec3::new(2, 1, 2))
            .filter_map(|q| w.ground.get(&q).map(|h| (q, (q.as_vec3().with_y(*h) - p.as_vec3()).length_squared())))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(q, _)| q)
    };
    let Some(start) = stand(stops[0]) else { anyhow::bail!("there is nowhere to stand near {}", name(stops[0])) };
    let mut from: FxHashMap<Spot, Spot> = FxHashMap::default();
    let mut all = vec![Spot::On(start)];
    from.insert(all[0], all[0]);
    let mut i = 0;
    while i < all.len() {
        for n in w.next(all[i], FALL) {
            if let std::collections::hash_map::Entry::Vacant(e) = from.entry(n) {
                e.insert(all[i]);
                all.push(n);
            }
        }
        i += 1;
    }
    let cell = |s: Spot| match s { Spot::On(p) => p + IVec3::Y, Spot::Climb(p) => p };
    let mut out = vec![format!("Walking from {}:", name(stops[0]))];
    for p in &stops[1..] {
        let Some(end) = stand(*p) else {
            out.push(format!("- {}: nowhere to stand there", name(*p)));
            continue;
        };
        let end = Spot::On(end);
        if !from.contains_key(&end) {
            let near = all.iter().map(|s| cell(*s)).min_by_key(|c| (c.distance_squared(*p), c.y, c.z, c.x)).unwrap();
            out.push(format!("- {}: cannot be reached. The closest a player gets is {}", name(*p), name(near)));
            continue;
        }
        let (mut at, mut steps, mut hops) = (end, 0, 0);
        while from[&at] != at {
            let last = from[&at];
            if let (Spot::On(a), Spot::On(b)) = (last, at) && w.ground[&b] - w.ground[&a] > 0.6 && !reg.block(world.get(b)).is("StairBlock") {
                hops += 1;
            }
            (at, steps) = (last, steps + 1);
        }
        let back = { let mut seen = FxHashSet::default(); w.spread(vec![end], FALL, &mut seen); seen.contains(&Spot::On(start)) };
        out.push(format!("- {}: reached in {steps} steps{}{}", name(*p), if hops > 0 { format!(", {hops} of them jumps up a full block") } else { String::new() }, if back { "" } else { ", but with no way back" }));
    }
    Ok(out.join("\n"))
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
    fn walks_say_what_can_be_reached() {
        let a = load();
        let mut w = World::default();
        let put = |w: &mut World, x: i32, y: i32, z: i32, s: &str| w.set(v(x, y, z), a.registry.parse_state(s).unwrap());
        for x in 0..12 {
            put(&mut w, x, 0, 0, "stone");
        }
        put(&mut w, 5, 1, 0, "stone");
        put(&mut w, 11, 4, 0, "stone");
        put(&mut w, 20, 0, 0, "stone");
        let s = walk(&a.registry, &a.models, &w, &[v(0, 1, 0), v(5, 2, 0), v(9, 1, 0), v(20, 1, 0)]).unwrap();
        let l: Vec<&str> = s.lines().collect();
        assert_eq!(l[1], "- (5, 2, 0): reached in 5 steps, 1 of them jumps up a full block");
        assert_eq!(l[2], "- (9, 1, 0): reached in 9 steps, 1 of them jumps up a full block");
        assert_eq!(l[3], "- (20, 1, 0): cannot be reached. The closest a player gets is (11, 1, 0)");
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
        assert_eq!(access(&a.registry, &a.models, &w), Vec::<String>::new());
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
        let shut = access(&a.registry, &a.models, &w);
        assert!(shut.len() == 1 && shut[0].starts_with("1 rooms or lofts") && shut[0].contains(", 7, "), "{shut:?}");
    }

    #[test]
    fn inner_walls_meet_outer_walls_and_floors_meet_doors() {
        let a = load();
        let s = |n: &str| a.registry.parse_state(n).unwrap();
        let mut w = World::default();
        w.fill(v(-20, 0, -20), v(20, 0, 20), s("stone"));
        w.fill(v(-7, 1, -5), v(7, 5, 5), s("oak_planks"));
        w.fill(v(-6, 1, -4), v(6, 4, 4), StateId::AIR);
        w.fill(v(0, 1, -4), v(0, 4, 4), s("spruce_planks"));
        w.fill(v(0, 1, 0), v(0, 2, 0), StateId::AIR);
        assert_eq!(all(&a, &w), []);
        let mut short = w.clone();
        short.fill(v(0, 1, 4), v(0, 4, 4), StateId::AIR);
        assert_eq!(all(&a, &short), [("inner wall stopping 1 short of the wall it runs to".into(), v(0, 1, 4))]);
        // The floor of one room a block higher.
        w.fill(v(1, 1, -4), v(6, 1, 4), s("birch_planks"));
        w.set(v(0, 3, 0), StateId::AIR);
        let l = all(&a, &w);
        assert!(l.len() == 1 && l[0].0.contains("with no step"), "{l:?}");
        w.set(v(1, 1, 0), s("oak_stairs[facing=east]"));
        assert_eq!(all(&a, &w), []);
    }

    #[test]
    fn doors_sit_in_the_middle_of_their_recess() {
        let a = load();
        let s = |n: &str| a.registry.parse_state(n).unwrap();
        // A wall three thick with a recess two deep, and doors at the back of it.
        let found = |recess: i32, from: i32, wide: i32| {
            let mut w = World::default();
            w.fill(v(-15, 0, -15), v(15, 0, 15), s("stone"));
            w.fill(v(-10, 1, 0), v(10, 6, 2), s("stone_bricks"));
            w.fill(v(0, 1, 1), v(recess - 1, 4, 2), StateId::AIR);
            for x in from..from + wide {
                let hinge = if x == from { "right" } else { "left" };
                w.set(v(x, 1, 0), s(&format!("dark_oak_door[facing=north,half=lower,hinge={hinge}]")));
                w.set(v(x, 2, 0), s(&format!("dark_oak_door[facing=north,half=upper,hinge={hinge}]")));
            }
            all(&a, &w).into_iter().map(|f| f.0).filter(|f| f.contains("recess")).collect::<Vec<_>>()
        };
        assert_eq!(found(3, 0, 2), ["door 2 wide sitting to one side of a recess 3 wide"]);
        assert_eq!([found(4, 1, 2), found(2, 0, 2), found(3, 1, 1), found(1, 0, 1)].concat(), Vec::<String>::new());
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
