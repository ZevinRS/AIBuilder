//! Places where the ground does not close up against what was put on it: narrow slots between a slope
//! and a wall, and paths laid as a thin skin with air beneath.
use crate::script::firm;
use aib_core::world::{local_index, local_pos, section_of};
use aib_core::{IVec3, Registry, StateId, World};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

const SIDES: [IVec3; 4] = [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z];
/// Deeper air under a path is a bridge or a room of its own.
const UNDER: i32 = 2;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Empty,
    /// Natural ground.
    Ground,
    /// A whole block of something built.
    Wall,
    /// Fences, slabs, roof edges and other blocks that are not whole.
    Part,
    /// Doors, windows, shutters and ladders, which must stay free.
    Way,
    Liquid,
}

pub struct Slots {
    /// Slots as their cells, with the block that would fill each.
    pub gaps: Vec<Vec<(IVec3, StateId)>>,
    /// Air under paths, likewise.
    pub under: Vec<Vec<(IVec3, StateId)>>,
}

struct Look<'a> {
    world: &'a World,
    kinds: Vec<Kind>,
    /// Stone or earth that a path could be laid with.
    paving: Vec<bool>,
    dirt: StateId,
    grassy: Vec<bool>,
}

impl Look<'_> {
    fn kind(&self, p: IVec3) -> Kind {
        self.kinds[self.world.get(p).0 as usize]
    }

    fn piece(&self, p: IVec3) -> u8 {
        self.world.section(section_of(p)).map_or(0, |s| s.piece(local_index(p)))
    }

    fn empty(&self, p: IVec3) -> bool {
        self.kind(p) == Kind::Empty
    }

    /// Whether the open sky is at most a few steps away, so that players see the place from outside.
    fn outside(&self, p: IVec3) -> bool {
        let sky = |p: IVec3| (1..40).all(|y| matches!(self.kind(p + IVec3::Y * y), Kind::Empty));
        let (mut seen, mut now) = (FxHashSet::from_iter([p]), vec![p]);
        for _ in 0..5 {
            if now.iter().any(|p| sky(*p)) {
                return true;
            }
            now = now.iter().flat_map(|p| SIDES.into_iter().chain([IVec3::Y]).map(move |d| *p + d)).filter(|q| self.empty(*q) && seen.insert(*q)).collect();
        }
        false
    }

    /// The ground beside an empty cell, if a wall faces it from the other side: the way to it and the width.
    fn between(&self, p: IVec3) -> Option<(IVec3, i32)> {
        let mut best: Option<(IVec3, i32)> = None;
        for d in SIDES {
            for (a, b) in [(1, 1), (1, 2), (2, 1)] {
                let wide = a + b - 1;
                if best.is_some_and(|b| b.1 <= wide) || a == 2 && !self.empty(p + d) || b == 2 && !self.empty(p - d) {
                    continue;
                }
                if self.kind(p + d * a) == Kind::Ground && self.kind(p - d * b) == Kind::Wall && self.piece(p + d * a) != self.piece(p - d * b) {
                    best = Some((d * a, wide));
                }
            }
        }
        best
    }

    /// What belongs in a cell next to the ground at `q`: the same, with its surface on top.
    fn fill(&self, q: IVec3, top: bool) -> StateId {
        let s = self.world.get(q);
        if top {
            let up = (0..4).map(|y| q + IVec3::Y * y).take_while(|p| self.kind(*p) == Kind::Ground).last().unwrap_or(q);
            self.world.get(up)
        } else if self.grassy[s.0 as usize] {
            self.dirt
        } else {
            s
        }
    }
}

/// Looks in and next to the given sections.
pub fn find(reg: &Registry, world: &World, keys: &[IVec3]) -> Slots {
    let may = crate::terrain::natural(reg);
    let all = || (0..reg.states.len() as u16).map(StateId);
    let kinds = all()
        .map(|s| {
            let (b, i) = (reg.block(s), reg.info(s));
            if matches!(b.short(), "water" | "lava" | "bubble_column" | "kelp" | "kelp_plant" | "seagrass" | "tall_seagrass") {
                Kind::Liquid
            } else if i.air || i.replaceable || b.is("VegetationBlock") {
                Kind::Empty
            } else if i.full_cube && may.has(s) && firm(reg, s) || b.short() == "dirt_path" {
                Kind::Ground
            } else if b.short().contains("glass") || ["DoorBlock", "TrapDoorBlock", "LadderBlock", "FenceGateBlock", "IronBarsBlock"].iter().any(|c| b.is(c)) {
                Kind::Way
            } else if i.full_cube && !b.is("LeavesBlock") {
                Kind::Wall
            } else {
                Kind::Part
            }
        })
        .collect();
    let paving = all()
        .map(|s| {
            let n = reg.block(s).short();
            // Lanes climb in half steps, so slabs and stairs are part of them.
            (reg.info(s).full_cube || reg.block(s).is("SlabBlock") || reg.block(s).is("StairBlock")) && ["cobble", "stone", "gravel", "brick", "andesite", "granite", "diorite", "tuff", "dirt", "mud", "sand", "deepslate", "grass_block", "podzol", "moss_block"].iter().any(|w| n.contains(w)) || n == "dirt_path"
        })
        .collect();
    let grassy = all().map(|s| matches!(reg.block(s).short(), "grass_block" | "podzol" | "mycelium" | "dirt_path")).collect();
    let look = Look { world, kinds, paving, dirt: reg.parse_state("dirt").unwrap_or(StateId::AIR), grassy };
    Slots { gaps: gaps(&look, keys), under: under(&look, keys) }
}

fn gaps(look: &Look, keys: &[IVec3]) -> Vec<Vec<(IVec3, StateId)>> {
    let mut cells: Vec<(IVec3, (IVec3, i32))> = keys
        .par_iter()
        .filter_map(|k| Some((*k, look.world.section(*k)?)))
        .flat_map_iter(|(k, sec)| (0..4096).filter(move |i| look.kinds[sec.get(*i).0 as usize] == Kind::Ground).flat_map(move |i| SIDES.map(|d| k * 16 + local_pos(i) + d)))
        .flat_map_iter(|p| [p, p + IVec3::X, p - IVec3::X, p + IVec3::Z, p - IVec3::Z])
        .filter(|p| look.empty(*p))
        .filter_map(|p| Some((p, look.between(p)?)))
        .collect();
    cells.par_sort_unstable_by_key(|(p, _)| (p.y, p.z, p.x));
    cells.dedup_by_key(|c| c.0);
    let sides: FxHashMap<IVec3, (IVec3, i32)> = cells.iter().copied().collect();
    // Upwards from the bottom of each column, stopping below anything that needs its space.
    let mut found: FxHashMap<IVec3, StateId> = FxHashMap::default();
    let mut feet = vec![];
    for (p, (side, wide)) in &cells {
        let floor = look.kind(*p - IVec3::Y);
        if floor != Kind::Ground && (floor != Kind::Wall || *wide > 1) {
            continue;
        }
        // Steps lead somewhere at their foot, but higher up they are the edge of a roof.
        let part = |q: IVec3| SIDES.iter().any(|d| matches!(look.kind(q + *d), Kind::Way | Kind::Liquid) || q.y < p.y + 2 && look.kind(q + *d) == Kind::Part);
        let run: Vec<IVec3> = (0..24).map(|y| *p + IVec3::Y * y).take_while(|q| sides.contains_key(q)).collect();
        // Windows in the wall do not make the slot any shallower.
        let across = *p - side.signum() * (wide + 1 - side.abs().max_element());
        let deep = (0..24).take_while(|y| { let up = IVec3::Y * *y; look.empty(*p + up) && look.kind(*p + *side + up) == Kind::Ground && !look.empty(across + up) }).count() as i32;
        let run: Vec<IVec3> = run.into_iter().take_while(|q| !part(*q)).collect();
        if run.is_empty() || deep < wide + 1 || !look.outside(*run.last().unwrap()) {
            continue;
        }
        for (i, q) in run.iter().enumerate() {
            found.insert(*q, look.fill(*q + sides[q].0, i + 1 == run.len()));
        }
        feet.extend(run);
    }
    // One lone column is a nook beside a trunk or a pillar.
    group(&feet, &found).into_iter().filter(|g| g.iter().map(|c| (c.0.x, c.0.z)).collect::<FxHashSet<_>>().len() > 1).collect()
}

fn under(look: &Look, keys: &[IVec3]) -> Vec<Vec<(IVec3, StateId)>> {
    let paved = |p: IVec3| look.paving[look.world.get(p).0 as usize] && (look.empty(p + IVec3::Y) || look.paving[look.world.get(p + IVec3::Y).0 as usize] && look.kind(p + IVec3::Y) == Kind::Part) && look.empty(p + IVec3::Y * 2);
    // How far down the ground is, if it is close.
    let drop = |p: IVec3| (1..=UNDER + 1).find(|y| !look.empty(p - IVec3::Y * *y)).filter(|y| { let q = p - IVec3::Y * *y; look.kind(q) == Kind::Ground || look.kind(q) == Kind::Wall && look.paving[look.world.get(q).0 as usize] });
    let mut hung: Vec<(IVec3, i32)> = keys
        .par_iter()
        .filter_map(|k| Some((*k, look.world.section(*k)?)))
        .flat_map_iter(|(k, sec)| (0..4096).filter(move |i| look.paving[sec.get(*i).0 as usize]).map(move |i| k * 16 + local_pos(i)))
        .filter(|p| look.empty(*p - IVec3::Y) && paved(*p))
        .filter_map(|p| Some((p, drop(p)?)))
        // The lip of an overhang belongs to the ground itself.
        .filter(|(p, d)| look.piece(*p) != look.piece(*p - IVec3::Y * *d) || look.kind(*p - IVec3::Y * *d) == Kind::Wall && look.kind(*p) == Kind::Part)
        // Part of a surface that rests on the ground nearby, and not a shelf, a roof or a table.
        .filter(|(p, _)| {
            (-3..=3).flat_map(|x| (-3..=3).map(move |z| (x, z))).flat_map(|(x, z)| (-2..=2).map(move |y| IVec3::new(x, y, z))).filter(|d| { let q = *p + *d; paved(q) && !look.empty(q - IVec3::Y) && !matches!(look.kind(q - IVec3::Y), Kind::Part | Kind::Way) }).count() >= 8
        })
        .collect();
    hung.par_sort_unstable_by_key(|(p, _)| (p.y, p.z, p.x));
    let mut found = FxHashMap::default();
    let mut cells = vec![];
    for (p, d) in hung {
        // Seen from the space above it, since a slab may lie on top.
        if !look.outside(p + IVec3::Y) {
            continue;
        }
        for y in 1..d {
            let q = p - IVec3::Y * y;
            found.insert(q, look.fill(p - IVec3::Y * d, false));
            cells.push(q);
        }
    }
    group(&cells, &found)
}

fn group(cells: &[IVec3], fill: &FxHashMap<IVec3, StateId>) -> Vec<Vec<(IVec3, StateId)>> {
    let mut seen = FxHashSet::default();
    let mut out = vec![];
    for c in cells {
        if !seen.insert(*c) {
            continue;
        }
        let (mut g, mut k) = (vec![*c], 0);
        while k < g.len() {
            for d in SIDES.into_iter().chain([IVec3::Y, IVec3::NEG_Y]) {
                let q = g[k] + d;
                if fill.contains_key(&q) && seen.insert(q) {
                    g.push(q);
                }
            }
            k += 1;
        }
        out.push(g.into_iter().map(|p| (p, fill[&p])).collect());
    }
    out
}

/// Closes the ground up against what stands on it. Returns the cells filled.
pub fn fill(reg: &Registry, world: &mut World) -> Vec<IVec3> {
    let mut done = vec![];
    for _ in 0..4 {
        let keys: Vec<IVec3> = world.sections().map(|(k, _)| k).collect();
        let s = find(reg, world, &keys);
        if s.gaps.is_empty() && s.under.is_empty() {
            break;
        }
        for (p, b) in s.gaps.into_iter().chain(s.under).flatten() {
            // Belongs with the ground it joins.
            let may = [IVec3::NEG_Y].into_iter().chain(SIDES).map(|d| p + d).find(|q| world.get(*q) == b);
            if let Some(q) = may.or(Some(p - IVec3::Y)) {
                world.piece = world.section(section_of(q)).map_or(world.piece, |s| s.piece(local_index(q)));
            }
            world.set(p, b);
            done.push(p);
        }
    }
    done
}
