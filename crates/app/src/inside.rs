//! Finds the floors inside a build, so interiors get pictured and holes in floors get reported
//! without anyone having to look for them.
use aib_core::{IVec3, Registry, StateId, World};
use rustc_hash::{FxHashMap, FxHashSet};

const SOLID: u8 = 1;
/// Counts as a ceiling. Leaves do not, or every tree would be a room.
const COVER: u8 = 2;
const FLUID: u8 = 4;
/// How far a wall can be from a spot that still counts as indoors.
const REACH: i32 = 24;
/// Smaller patches are table tops and ledges.
const SMALLEST: usize = 12;
/// Bigger areas would take too long to search after every build.
const LARGEST: i64 = 60_000_000;

/// Connected walkable space at one height. `y` is where feet are; the floor is one below.
pub struct Floor {
    pub y: i32,
    pub lo: IVec3,
    pub hi: IVec3,
    pub cells: Vec<IVec3>,
    /// Cells in the largest single room, when several were joined.
    room: usize,
    /// A standing view of as much of that room as possible.
    pub eye: String,
}

/// A gap in a floor with a drop below and nothing to climb.
pub struct Opening {
    pub lo: IVec3,
    pub hi: IVec3,
    pub size: usize,
}

struct Grid<'a> {
    reg: &'a Registry,
    world: &'a World,
    lo: IVec3,
    size: IVec3,
    cells: Vec<u8>,
    /// How many of the eight directions may be open indoors.
    gaps: u8,
}

impl Grid<'_> {
    fn at(&self, p: IVec3) -> u8 {
        let q = p - self.lo;
        if q.cmplt(IVec3::ZERO).any() || q.cmpge(self.size).any() {
            return 0;
        }
        self.cells[((q.y * self.size.z + q.z) * self.size.x + q.x) as usize]
    }
    fn solid(&self, p: IVec3) -> bool {
        self.at(p) & SOLID != 0
    }
    /// Under a ceiling, with walls in most directions.
    fn indoors(&self, p: IVec3) -> bool {
        let top = self.lo.y + self.size.y;
        if !(p.y + 1..top).any(|y| self.at(IVec3::new(p.x, y, p.z)) & COVER != 0) {
            return false;
        }
        let mut open = 0;
        for d in [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (-1, 1), (1, -1), (-1, -1)] {
            let d = IVec3::new(d.0, 0, d.1);
            // Head height sees over tables and beds.
            open += u8::from(!(1..=REACH).any(|n| self.solid(p + IVec3::Y + d * n)));
            if open > self.gaps {
                return false;
            }
        }
        true
    }
    fn eye(&self, cells: &[IVec3]) -> String {
        // The most open view: how far a fan of lines gets, so it neither faces a corner nor hugs a wall.
        let mut best = (0.0, cells[0], glam::Vec3::X);
        let clear = |c: IVec3, turn: f32| {
            let (z, x) = turn.to_radians().sin_cos();
            let (from, d) = (c.as_vec3() + glam::Vec3::new(0.5, 1.5, 0.5), glam::Vec3::new(x, 0.0, z));
            (1..=REACH * 2).take_while(|n| !self.solid((from + d * *n as f32 * 0.5).floor().as_ivec3())).count() as f32 * 0.5
        };
        for c in cells.iter().step_by(cells.len().div_ceil(300)) {
            let runs: Vec<f32> = (0..24).map(|i| clear(*c, i as f32 * 15.0)).collect();
            for i in 0..24 {
                let fan = [-3, -2, -1, 0, 1, 2, 3].map(|o: i32| runs[(i + o).rem_euclid(24) as usize]);
                let score = fan.iter().map(|r| r.min(14.0)).sum::<f32>() + 4.0 * fan.iter().copied().fold(3.0, f32::min);
                if score > best.0 {
                    let (z, x) = (i as f32 * 15.0).to_radians().sin_cos();
                    best = (score, *c, glam::Vec3::new(x, 0.0, z));
                }
            }
        }
        let from = best.1.as_vec3() + glam::Vec3::new(0.5, 1.62, 0.5);
        // Level, so whatever is above the middle of the picture is above a player's eyes.
        let to = from + best.2 * 6.0;
        format!("eye:{:.1},{:.2},{:.1}>{:.1},{:.2},{:.1}", from.x, from.y, from.z, to.x, to.y, to.z)
    }
    fn climbable(&self, cells: &[IVec3]) -> bool {
        let mut steps = FxHashSet::default();
        for c in cells {
            for y in c.y - 4..c.y {
                let b = self.reg.block(self.world.get(IVec3::new(c.x, y, c.z)));
                if b.is("LadderBlock") || b.is("ScaffoldingBlock") || b.is("VineBlock") {
                    return true;
                }
                if b.is("StairBlock") || b.is("SlabBlock") {
                    steps.insert(y);
                }
            }
        }
        // One height could be a chair; a staircase has several.
        steps.len() > 1
    }
}

const SIDES: [IVec3; 4] = [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z];

fn spread(start: IVec3, mut take: impl FnMut(IVec3) -> bool) -> Vec<IVec3> {
    let mut out = vec![start];
    let mut i = 0;
    while i < out.len() {
        for d in SIDES {
            let n = out[i] + d;
            if take(n) {
                out.push(n);
            }
        }
        i += 1;
    }
    out
}

fn bounds(cells: &[IVec3]) -> (IVec3, IVec3) {
    cells.iter().fold((cells[0], cells[0]), |(a, b), c| (a.min(*c), b.max(*c)))
}

/// Floors from the lowest up, and suspicious openings in them. `area` limits the search.
pub fn find(reg: &Registry, world: &World, area: Option<(IVec3, IVec3)>) -> (Vec<Floor>, Vec<Opening>) {
    search(reg, world, area, 1)
}

/// Places under a roof that are open to several sides, such as stalls.
pub fn sheltered(reg: &Registry, world: &World, area: Option<(IVec3, IVec3)>) -> Vec<Floor> {
    search(reg, world, area, 6).0
}

fn search(reg: &Registry, world: &World, area: Option<(IVec3, IVec3)>, gaps: u8) -> (Vec<Floor>, Vec<Opening>) {
    let Some((mut lo, mut hi)) = world.bounds() else { return Default::default() };
    if let Some((a, b)) = area {
        let margin = IVec3::new(REACH, 0, REACH);
        lo = IVec3::new((a - margin).x.max(lo.x), lo.y, (a - margin).z.max(lo.z));
        hi = IVec3::new((b + margin).x.min(hi.x), hi.y, (b + margin).z.min(hi.z));
    }
    let size = hi - lo + 1;
    if size.cmple(IVec3::ZERO).any() || size.as_i64vec3().element_product() > LARGEST {
        return Default::default();
    }
    let mut g = Grid { reg, world, lo, size, cells: vec![0; size.element_product() as usize], gaps };
    let mut kinds: FxHashMap<StateId, u8> = FxHashMap::default();
    for (k, s) in world.sections() {
        for i in 0..4096 {
            let p = k * 16 + aib_core::world::local_pos(i) - lo;
            if p.cmplt(IVec3::ZERO).any() || p.cmpge(size).any() {
                continue;
            }
            let state = s.get(i);
            g.cells[((p.y * size.z + p.z) * size.x + p.x) as usize] = *kinds.entry(state).or_insert_with(|| {
                if reg.block(state).is("LiquidBlock") {
                    FLUID
                } else if !reg.states[state.0 as usize].blocks_motion {
                    0
                } else if reg.block(state).is("LeavesBlock") {
                    SOLID
                } else {
                    SOLID | COVER
                }
            });
        }
    }
    let stands = |p: IVec3| g.at(p) & (SOLID | FLUID) == 0 && !g.solid(p + IVec3::Y) && g.solid(p - IVec3::Y) && g.indoors(p);
    let mut seen = FxHashSet::default();
    let mut floors = vec![];
    for p in aib_core::world::iter_box(lo + IVec3::Y, hi) {
        if seen.contains(&p) || !stands(p) {
            continue;
        }
        seen.insert(p);
        let cells = spread(p, |n| stands(n) && seen.insert(n));
        if cells.len() >= SMALLEST {
            let (lo, hi) = bounds(&cells);
            floors.push(Floor { y: p.y, lo, hi, room: cells.len(), eye: g.eye(&cells), cells });
        }
    }
    let gap = |p: IVec3| (0..3).all(|d| g.at(p - IVec3::Y * d) & (SOLID | FLUID) == 0) && g.indoors(p);
    let mut seen = FxHashSet::default();
    let mut openings = vec![];
    for f in &floors {
        for p in f.cells.iter().flat_map(|c| SIDES.map(|d| *c + d)) {
            if seen.contains(&p) || !gap(p) {
                continue;
            }
            seen.insert(p);
            let cells = spread(p, |n| gap(n) && seen.insert(n));
            if !g.climbable(&cells) {
                let (lo, hi) = bounds(&cells);
                openings.push(Opening { lo, hi, size: cells.len() });
            }
        }
    }
    (floors, openings)
}

/// Rooms at the same height, close enough to share a picture.
pub fn storeys(floors: Vec<Floor>) -> Vec<Floor> {
    let mut out: Vec<Floor> = vec![];
    for mut f in floors {
        while let Some(i) = out.iter().position(|o| o.y == f.y && (o.lo - 3).cmple(f.hi).all() && (o.hi + 3).cmpge(f.lo).all()) {
            let mut o = out.swap_remove(i);
            // The largest room stays first, since that is where the eye-level view stands.
            if o.room < f.room {
                std::mem::swap(&mut o, &mut f);
            }
            (o.lo, o.hi) = (o.lo.min(f.lo), o.hi.max(f.hi));
            o.cells.extend(f.cells);
            f = o;
        }
        out.push(f);
    }
    out.sort_by_key(|f| (f.y, f.lo.x, f.lo.z));
    out
}

/// Small openings between a room, or the attic over it, and the sky, next to blocks a roof is made
/// of. Everything is looked at from above door height, and a side left open on purpose is far larger.
pub fn roof_holes(reg: &Registry, models: &aib_assets::BlockModels, world: &World, floors: &[Floor]) -> Vec<(IVec3, IVec3, usize)> {
    /// More open cells than this is a ruin, a porch or a shed without a wall.
    const WIDE: usize = 24;
    const LIMIT: usize = 300_000;
    // Which eighths of its block each state fills, since light gets in through the notches of stairs.
    let mut known: FxHashMap<StateId, u8> = FxHashMap::default();
    let mut filled = |s: StateId| -> u8 {
        *known.entry(s).or_insert_with(|| {
            let b = reg.block(s);
            if !reg.info(s).blocks_motion {
                return 0;
            }
            if !(b.is("StairBlock") || b.is("SlabBlock")) {
                return 255;
            }
            let parts = crate::walk::solids(reg, models, s);
            (0..8).filter(|i| { let q = glam::Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2) as f32) * 0.5 + 0.25; parts.iter().any(|(a, b)| q.cmpge(*a).all() && q.cmple(*b).all()) }).fold(0, |m, i| m | 1 << i)
        })
    };
    // Positions are in half blocks from here on.
    let block = |p: IVec3| p.div_euclid(IVec3::splat(2));
    let mut open = |p: IVec3| { let i = p.rem_euclid(IVec3::splat(2)); filled(world.get(block(p))) >> (i.x + i.y * 2 + i.z * 4) & 1 == 0 };
    let sloped = |p: IVec3| { let b = reg.block(world.get(p)); b.is("StairBlock") || b.is("SlabBlock") };
    let mut out: Vec<(IVec3, IVec3, usize)> = vec![];
    let mut seen: FxHashSet<IVec3> = FxHashSet::default();
    for f in floors {
        let low = (f.y + 3) * 2;
        let mut next: Vec<IVec3> = vec![];
        for c in &f.cells {
            let q = *c * 2 + IVec3::Y * 6;
            if (2..=6).all(|y| open(*c * 2 + IVec3::Y * y)) && (1..=96).any(|y| !open(q + IVec3::Y * y)) && seen.insert(q) {
                next.push(q);
            }
        }
        let mut leaks: FxHashSet<IVec3> = FxHashSet::default();
        let mut n = 0;
        while let Some(p) = next.pop() {
            n += 1;
            if n > LIMIT || leaks.len() > WIDE {
                break;
            }
            for d in SIDES.into_iter().chain([IVec3::Y, IVec3::NEG_Y]) {
                let q = p + d;
                if q.y < low || seen.contains(&q) || !open(q) {
                    continue;
                }
                if (1..=96).any(|y| !open(q + IVec3::Y * y)) {
                    seen.insert(q);
                    next.push(q);
                } else {
                    leaks.insert(block(q));
                }
            }
        }
        if n > LIMIT || leaks.len() > WIDE {
            continue;
        }
        while let Some(p) = leaks.iter().min_by_key(|p| (p.y, p.z, p.x)).copied() {
            leaks.remove(&p);
            let mut group = vec![p];
            let mut i = 0;
            while i < group.len() {
                for q in aib_core::world::iter_box(group[i] - 1, group[i] + 1) {
                    if leaks.remove(&q) {
                        group.push(q);
                    }
                }
                i += 1;
            }
            let roof = group.iter().any(|p| SIDES.into_iter().chain([IVec3::NEG_Y, IVec3::ZERO]).filter(|d| sloped(*p + *d)).count() >= 2);
            // Steps that lead down to the floor of the room are a way up onto a flat top, not a hole.
            let way_up = group.iter().flat_map(|p| [*p, *p - IVec3::Y]).filter(|p| sloped(*p)).any(|p| {
                let mut steps = vec![p];
                let mut i = 0;
                while i < steps.len() && i < 200 {
                    if steps[i].y <= f.y + 1 {
                        return true;
                    }
                    for d in SIDES {
                        let q = steps[i] + d - IVec3::Y;
                        if sloped(q) && !steps.contains(&q) {
                            steps.push(q);
                        }
                    }
                    i += 1;
                }
                false
            });
            let (lo, hi) = bounds(&group);
            if roof && !way_up && !out.iter().any(|o| o.0 == lo) {
                out.push((lo, hi, group.len()));
            }
        }
    }
    out
}

/// Whether anything changed in or right around a floor.
pub fn touched(f: &Floor, before: &World, after: &World) -> bool {
    let (lo, hi) = (f.lo - 1, f.hi + IVec3::new(1, 3, 1));
    after.changed_sections(before).into_iter().any(|k| {
        let (a, b) = (lo.max(k * 16), hi.min(k * 16 + 15));
        a.cmple(b).all() && aib_core::world::iter_box(a, b).any(|p| after.get(p) != before.get(p))
    })
}

pub fn describe(openings: &[Opening]) -> Option<String> {
    if openings.is_empty() {
        return None;
    }
    let mut s = String::from("Openings in upper floors with no stairs or ladder below. Fill any that are not deliberate:");
    for o in openings.iter().take(8) {
        s += &format!("\n- floor y={}: x {} to {}, z {} to {} ({} blocks)", o.lo.y - 1, o.lo.x, o.hi.x, o.lo.z, o.hi.z, o.size);
    }
    if openings.len() > 8 {
        s += &format!("\n- and {} more", openings.len() - 8);
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_floors_and_holes() {
        let reg = Registry::load(&aib_assets::setup::Paths::new(aib_assets::setup::DEFAULT_VERSION).unwrap().blocks()).unwrap();
        let s = |n: &str| reg.parse_state(n).unwrap();
        let v = IVec3::new;
        let mut w = World::default();
        // Two storeys: floors at y 0 and 5, ceiling at y 10.
        w.fill(v(0, 0, 0), v(12, 10, 12), s("stone"));
        w.fill(v(1, 1, 1), v(11, 4, 11), StateId::AIR);
        w.fill(v(1, 6, 1), v(11, 9, 11), StateId::AIR);
        let (floors, openings) = find(&reg, &w, None);
        assert_eq!((floors.iter().map(|f| f.y).collect::<Vec<_>>(), openings.len()), (vec![1, 6], 0));
        let whole = w.clone();
        w.fill(v(1, 5, 3), v(2, 5, 6), StateId::AIR);
        let (floors, openings) = find(&reg, &w, None);
        assert_eq!((openings.len(), openings[0].lo, openings[0].hi, openings[0].size), (1, v(1, 6, 3), v(2, 6, 6), 8));
        assert_eq!(floors.iter().map(|f| touched(f, &whole, &w)).collect::<Vec<_>>(), [false, true]);
        // A ladder makes it a way up; a single stair block below is only a chair.
        let mut chair = w.clone();
        chair.set(v(1, 2, 4), s("oak_stairs"));
        assert_eq!(find(&reg, &chair, None).1.len(), 1);
        w.fill(v(1, 1, 3), v(1, 5, 3), s("ladder[facing=east]"));
        assert_eq!(find(&reg, &w, None).1.len(), 0);
    }
}
