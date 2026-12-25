//! Joins up fences, walls, panes and stairs after an edit, as the game does when blocks are placed.
use aib_core::world::{SIZE, local_pos};
use aib_core::{Block, Dir, IVec3, Registry, StateId, World};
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

/// Updates everything touched by the difference between `before` and `world`, except `pins`:
/// blocks whose sides were chosen by hand.
pub fn resolve(reg: &Registry, before: &World, world: &mut World, pins: &FxHashSet<IVec3>) -> usize {
    let kinds: Vec<Option<Kind>> = reg.blocks.iter().map(kind).collect();
    let mut todo: FxHashSet<IVec3> = FxHashSet::default();
    for key in world.changed_sections(before) {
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
        sits || covers(7..9, 7..9)
    };
    reg.with(out, "up", if post { "true" } else { "false" }).unwrap_or(out)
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

