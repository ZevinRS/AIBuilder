//! Joins up fences, walls, panes and stairs after an edit, as the game does when blocks are placed.
use aib_core::world::{SIZE, local_pos};
use aib_core::{Block, Dir, IVec3, Registry, StateId, World};
use rayon::prelude::*;
use rustc_hash::FxHashSet;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Fence,
    Wall,
    Pane,
    Stairs,
    Gate,
}

fn kind(b: &Block) -> Option<Kind> {
    b.classes.iter().find_map(|c| {
        Some(match c.as_str() {
            "FenceBlock" => Kind::Fence,
            "WallBlock" => Kind::Wall,
            "IronBarsBlock" => Kind::Pane,
            "StairBlock" => Kind::Stairs,
            "FenceGateBlock" => Kind::Gate,
            _ => return None,
        })
    })
}

/// The state the game would give a block that joins its neighbours.
pub fn joined(reg: &Registry, w: &World, p: IVec3) -> StateId {
    let s = w.get(p);
    match kind(reg.block(s)) {
        Some(Kind::Stairs) => stairs(reg, w, p, s),
        Some(Kind::Gate) => gate(reg, w, p, s),
        Some(k) => sides(reg, w, p, s, k),
        None => s,
    }
}

/// The changed sections in or beside which `of` has a block it matters for.
fn worth(reg: &Registry, before: &World, world: &World, of: impl Fn(StateId) -> bool) -> Vec<IVec3> {
    let of: Vec<bool> = (0..reg.states.len() as u16).map(|i| of(StateId(i))).collect();
    let changed = world.changed_sections(before);
    let near: FxHashSet<IVec3> = changed.iter().flat_map(|k| Dir::ALL.map(|d| *k + d.offset()).into_iter().chain([*k])).collect();
    let has: FxHashSet<IVec3> = near.into_par_iter().filter(|k| world.section(*k).is_some_and(|s| match s.uniform() { Some(u) => of[u.0 as usize], None => (0..4096).any(|i| of[s.get(i).0 as usize]) })).collect();
    changed.into_iter().filter(|k| has.contains(k) || Dir::ALL.iter().any(|d| has.contains(&(*k + d.offset())))).collect()
}

/// Updates everything touched by the difference between `before` and `world`, except `pins`:
/// blocks whose sides were chosen by hand.
pub fn resolve(reg: &Registry, before: &World, world: &mut World, pins: &FxHashSet<IVec3>) -> usize {
    let kinds: Vec<Option<Kind>> = reg.blocks.iter().map(kind).collect();
    let mut todo: FxHashSet<IVec3> = FxHashSet::default();
    for key in worth(reg, before, world, |s| kinds[reg.info(s).block as usize].is_some()) {
        let (old, new) = (before.section(key), world.section(key));
        for i in 0..4096 {
            let (a, b) = (old.map_or(StateId::AIR, |s| s.get(i)), new.map_or(StateId::AIR, |s| s.get(i)));
            if a == b {
                continue;
            }
            let p = key * SIZE + local_pos(i);
            for q in std::iter::once(p).chain(Dir::ALL.map(|d| p + d.offset())) {
                let s = world.get(q);
                if kinds[reg.info(s).block as usize].is_none() || pins.contains(&q) {
                    continue;
                }
                // A neighbour that already differed from the game was also set by hand.
                if q == p || before.get(q) != s || joined(reg, before, q) == s {
                    todo.insert(q);
                }
            }
        }
    }
    // Walls depend on the wall above, so work from the top down.
    let mut todo: Vec<IVec3> = todo.into_iter().collect();
    todo.sort_by_key(|p| (-p.y, p.x, p.z));
    let mut changed = 0;
    for p in todo {
        let s = world.get(p);
        let next = joined(reg, world, p);
        if next != s {
            world.update(p, next);
            changed += 1;
        }
    }
    changed
}

/// The state of a block that water would fill if it were placed in the game, where it would not run
/// out the other side.
pub fn soaked(reg: &Registry, w: &World, p: IVec3) -> Option<StateId> {
    let s = w.get(p);
    if reg.get(s, "waterlogged") != Some("false") || matches!(reg.block(s).short(), "barrier" | "light") {
        return None;
    }
    let open = |s: StateId, d: Dir| reg.face_masks[reg.info(s).faces[d as usize] as usize].iter().any(|m| *m as u64 != u64::MAX);
    let source = |s: StateId| reg.get(s, "waterlogged") == Some("true") || reg.block(s).short() == "water" && reg.get(s, "level") == Some("0");
    let mut sides = 0;
    let mut under = false;
    for d in Dir::ALL.into_iter().filter(|d| open(s, *d)) {
        let n = w.get(p + d.offset());
        if source(n) && open(n, d.opposite()) {
            match d {
                Dir::Up => under = true,
                Dir::Down => {}
                _ => sides += 1,
            }
        } else if d != Dir::Up && reg.info(n).fluid.is_none() && reg.get(n, "waterlogged").is_none() && !reg.info(n).blocks_motion {
            return None;
        }
    }
    // Slabs and trapdoors at the water's edge are often a deck, meant to stay dry.
    let flat = reg.block(s).is("SlabBlock") || reg.block(s).is("TrapDoorBlock");
    (under || sides >= if flat { 2 } else { 1 }).then(|| reg.with(s, "waterlogged", "true")).flatten()
}

/// Fills changed blocks with the water around them, except those in `dry`.
pub fn soak(reg: &Registry, before: &World, world: &mut World, dry: &FxHashSet<IVec3>) -> usize {
    let mut todo = vec![];
    for key in worth(reg, before, world, |s| reg.get(s, "waterlogged").is_some()) {
        let (old, new) = (before.section(key), world.section(key));
        for i in 0..4096 {
            let (a, b) = (old.map_or(StateId::AIR, |s| s.get(i)), new.map_or(StateId::AIR, |s| s.get(i)));
            if a != b && b != StateId::AIR {
                let p = key * SIZE + local_pos(i);
                todo.push(p);
                if reg.info(b).fluid.is_some() {
                    todo.extend(Dir::ALL.map(|d| p + d.offset()));
                }
            }
        }
    }
    let mut n = 0;
    while let Some(p) = todo.pop() {
        if dry.contains(&p) {
            continue;
        }
        if let Some(s) = soaked(reg, world, p) {
            world.update(p, s);
            n += 1;
            todo.extend(Dir::ALL.map(|d| p + d.offset()));
        }
    }
    n
}

/// Solid-looking blocks that fences and panes still refuse to join.
fn never_joins(b: &Block) -> bool {
    b.is("LeavesBlock") || b.is("ShulkerBoxBlock") || matches!(b.short(), "barrier" | "carved_pumpkin" | "jack_o_lantern" | "melon" | "pumpkin")
}

fn joins(reg: &Registry, k: Kind, own: &Block, other: StateId, d: Dir) -> bool {
    let b = reg.block(other);
    let sturdy = !never_joins(b) && reg.info(other).sturdy >> d.opposite() as u8 & 1 == 1;
    let gate = || b.is("FenceGateBlock") && Dir::from_name(reg.get(other, "facing").unwrap_or("")).is_some_and(|f| f as u8 / 2 != d as u8 / 2);
    sturdy
        || match k {
            Kind::Fence => b.is("FenceBlock") && (b.short() == "nether_brick_fence") == (own.short() == "nether_brick_fence") || gate(),
            Kind::Wall => b.is("WallBlock") || b.is("IronBarsBlock") || gate(),
            Kind::Pane => b.is("IronBarsBlock") || b.is("WallBlock"),
            _ => false,
        }
}

fn sides(reg: &Registry, w: &World, p: IVec3, s: StateId, k: Kind) -> StateId {
    let own = reg.block(s);
    let on = Dir::HORIZONTAL.map(|d| joins(reg, k, own, w.get(p + d.offset()), d));
    let mut out = s;
    if k != Kind::Wall {
        for (d, on) in Dir::HORIZONTAL.into_iter().zip(on) {
            out = reg.with(out, d.name(), if on { "true" } else { "false" }).unwrap_or(out);
        }
        return out;
    }
    let above = w.get(p + IVec3::Y);
    let (ab, below_face) = (reg.block(above), reg.face_masks[reg.info(above).faces[Dir::Down as usize] as usize]);
    let sturdy_above = reg.info(above).sturdy & 1 == 1;
    // Does the block above rest on this part of the wall's top? Coordinates are sixteenths.
    let covers = |x: std::ops::Range<usize>, z: std::ops::Range<usize>| sturdy_above || z.into_iter().all(|z| x.clone().all(|x| below_face[z / 4] >> (z % 4 * 16 + x) & 1 == 1));
    let heights = [0, 1, 2, 3].map(|i| {
        let d = Dir::HORIZONTAL[i];
        if !on[i] {
            return "none";
        }
        let wall = ab.is("WallBlock") && reg.get(above, d.name()).is_some_and(|v| v != "none");
        let tall = match d {
            Dir::North => covers(7..9, 0..9),
            Dir::East => covers(7..16, 7..9),
            Dir::South => covers(7..9, 7..16),
            _ => covers(0..9, 7..9),
        };
        if wall || tall { "tall" } else { "low" }
    });
    for (d, h) in Dir::HORIZONTAL.into_iter().zip(heights) {
        out = reg.with(out, d.name(), h).unwrap_or(out);
    }
    let [n, e, so, we] = heights;
    let straight = (n == "none") == (so == "none") && (e == "none") == (we == "none") && !(n == "none" && e == "none");
    let post = if ab.is("WallBlock") && reg.get(above, "up") == Some("true") {
        true
    } else if !straight {
        true
    } else if n == "tall" && so == "tall" || e == "tall" && we == "tall" {
        false
    } else {
        let sits = ["TorchBlock", "SignBlock", "AbstractBannerBlock", "BasePressurePlateBlock"].iter().any(|c| ab.is(c)) || ab.short() == "tripwire";
        sits || covers(7..9, 7..9) || stands(reg, above)
    };
    reg.with(out, "up", if post { "true" } else { "false" }).unwrap_or(out)
}

/// Whether a small block, such as a lantern, pot, head or chain, stands on the middle of what is below it.
fn stands(reg: &Registry, s: StateId) -> bool {
    let b = reg.block(s);
    let is = |k: &str, v: &str| reg.get(s, k) == Some(v);
    let aside = is("hanging", "true") || is("type", "top") || is("open", "true") || is("half", "top") || is("axis", "x") || is("axis", "z") || b.short().contains("wall_") || ["DoorBlock", "LadderBlock"].iter().any(|c| b.is(c));
    // Small enough not to count as solid, though players still bump into them.
    let small = ["FlowerPotBlock", "SkullBlock", "PlayerHeadBlock", "CandleBlock", "EndRodBlock", "AzaleaBlock", "SeaPickleBlock", "DirtPathBlock"].iter().any(|c| b.is(c)) && !["north", "south", "east", "west"].iter().any(|d| is("facing", d));
    (reg.info(s).blocks_motion || small) && !aside
}

fn gate(reg: &Registry, w: &World, p: IVec3, s: StateId) -> StateId {
    let Some(f) = Dir::from_name(reg.get(s, "facing").unwrap_or("")) else { return s };
    let side = f.clockwise();
    let wall = |d: Dir| reg.block(w.get(p + d.offset())).is("WallBlock");
    reg.with(s, "in_wall", if wall(side) || wall(side.opposite()) { "true" } else { "false" }).unwrap_or(s)
}

fn stairs(reg: &Registry, w: &World, p: IVec3, s: StateId) -> StateId {
    let facing = |s: StateId| Dir::from_name(reg.get(s, "facing").unwrap_or("")).unwrap_or(Dir::North);
    let is_stairs = |s: StateId| reg.block(s).is("StairBlock");
    let (f, half) = (facing(s), reg.get(s, "half"));
    let differs = |d: Dir| {
        let o = w.get(p + d.offset());
        !is_stairs(o) || facing(o) != f || reg.get(o, "half") != half
    };
    let turn = |d: Dir| {
        let o = w.get(p + d.offset());
        (is_stairs(o) && reg.get(o, "half") == half).then(|| facing(o)).filter(|g| *g as u8 / 2 != f as u8 / 2)
    };
    let left = (0..3).fold(f, |d, _| d.clockwise());
    let shape = if let Some(g) = turn(f).filter(|g| differs(g.opposite())) {
        if g == left { "outer_left" } else { "outer_right" }
    } else if let Some(g) = turn(f.opposite()).filter(|g| differs(*g)) {
        if g == left { "inner_left" } else { "inner_right" }
    } else {
        "straight"
    };
    reg.with(s, "shape", shape).unwrap_or(s)
}

