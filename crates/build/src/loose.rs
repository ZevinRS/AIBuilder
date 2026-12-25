//! Finds blocks that would break, fall or change as soon as they update, and bits left floating.
use aib_core::support::{self, Trouble};
use aib_core::world::local_pos;
use aib_core::{Dir, IVec3, Registry, StateId, World};
use rayon::prelude::*;
use rustc_hash::FxHashSet;
use std::collections::BTreeMap;

/// Groups this small that touch nothing are taken for leftovers.
const LEFTOVER: usize = 6;

#[derive(Clone, Debug, PartialEq)]
pub struct Loose {
    /// Such as "ladder on iron_bars".
    pub what: String,
    /// Whether it goes wrong when it updates. Otherwise it only looks like a mistake.
    pub breaks: bool,
    pub places: Vec<IVec3>,
}

fn wet(reg: &Registry, s: StateId) -> bool {
    reg.block(s).short() == "water" || reg.get(s, "waterlogged") == Some("true")
}

/// What is wrong with the block at a position, if anything.
fn trouble(reg: &Registry, world: &World, p: IVec3) -> Option<String> {
    let s = world.get(p);
    let b = reg.block(s);
    let at = |d: Dir| world.get(p + d.offset());
    let name = |d: Dir| reg.block(at(d)).short().to_string();
    let air = |d: Dir| reg.info(at(d)).air;
    match support::check(s, at) {
        // Buried ones turn to dirt where nobody sees it.
        Some(Trouble::Blocked(_)) if Dir::HORIZONTAL.into_iter().all(|d| reg.info(at(d)).blocks_motion) => {}
        Some(Trouble::Blocked(d)) => return Some(format!("{} covered by {}, which turns it to dirt", b.short(), name(d))),
        Some(Trouble::Unsupported(sides)) => {
            if b.is("FallingBlock") || b.is("BrushableBlock") {
                return Some(format!("{} with nothing under it, so it falls", b.short()));
            }
            return Some(match sides.iter().find(|d| !air(**d)) {
                None => format!("{} attached to nothing", b.short()),
                Some(d) => format!("{} {} {}", b.short(), match d { Dir::Down => "on", Dir::Up => "under", _ => "against" }, name(*d)),
            });
        }
        None => {}
    }
    let partner = |d: Dir, prop: &str, value: &str| reg.block(at(d)).id == b.id && reg.get(at(d), prop) == Some(value);
    if b.is("DoorBlock") || b.is("DoublePlantBlock") {
        let ok = if reg.get(s, "half") == Some("lower") { partner(Dir::Up, "half", "upper") } else { partner(Dir::Down, "half", "lower") };
        return (!ok).then(|| format!("{} missing its other half", b.short()));
    }
    if b.is("BedBlock") {
        let d = Dir::from_name(reg.get(s, "facing")?)?;
        let ok = if reg.get(s, "part") == Some("foot") { partner(d, "part", "head") } else { partner(d.opposite(), "part", "foot") };
        return (!ok).then(|| format!("{} missing its other half", b.short()));
    }
    if ["CoralBlock", "CoralPlantBlock", "CoralFanBlock", "CoralWallFanBlock"].iter().any(|c| b.is(c)) {
        return (!wet(reg, s) && !Dir::ALL.into_iter().any(|d| wet(reg, at(d)))).then(|| format!("{} out of water, so it dies", b.short()));
    }
    if crate::connect::joined(reg, world, p) != s {
        return Some(format!("{} joined or shaped unlike in the game, which resets it", b.short()));
    }
    // Fully oxidised copper has nothing left to turn into.
    if b.short().contains("copper") || b.short().contains("lightning_rod") {
        let waxed = format!("minecraft:waxed_{}", b.short());
        return (!b.short().starts_with("oxidized_") && reg.find(&waxed).is_some()).then(|| format!("{} that will oxidize; use waxed_{0}", b.short()));
    }
    if b.is("LeavesBlock") {
        return (reg.get(s, "persistent") == Some("false") && reg.get(s, "distance") == Some("7")).then(|| format!("{} that will decay; use persistent=true", b.short()));
    }
    None
}

/// The material a block is made of, so planks, stairs and slabs of one wood count as the same.
fn material(name: &str) -> &str {
    let n = name.strip_prefix("stripped_").unwrap_or(name);
    ["_planks", "_stairs", "_slab", "_log", "_wood", "_stem", "_hyphae"].iter().find_map(|s| n.strip_suffix(s)).unwrap_or(n).trim_end_matches('s')
}

/// Things that hold up but look like slips: a post showing through a roof, or a pane with a stray side.
fn slip(reg: &Registry, world: &World, p: IVec3) -> Option<String> {
    let s = world.get(p);
    let b = reg.block(s);
    let get = |q: IVec3| world.get(q);
    if b.is("IronBarsBlock") {
        let on = |d: Dir| reg.get(s, d.name()) == Some("true");
        let solid = |d: Dir| on(d) && !reg.block(get(p + d.offset())).is("IronBarsBlock");
        for (a, c) in [(Dir::North, Dir::East), (Dir::East, Dir::South)] {
            if on(a) && on(a.opposite()) && on(c) != on(c.opposite()) {
                let d = if on(c) { c } else { c.opposite() };
                return solid(d).then(|| format!("{} with a stray side joined to {}", b.short(), reg.block(get(p + d.offset())).short()));
            }
        }
        return None;
    }
    // Stone is often mixed on purpose, but timber in a roof of something else is a post that came through.
    let timber = ["_log", "_wood", "_planks", "_stem", "_hyphae"].iter().any(|e| b.short().ends_with(e));
    if !timber || get(p - IVec3::Y) != s {
        return None;
    }
    let own = material(b.short());
    let name = |q: IVec3| reg.block(get(q)).short();
    let sloped = |q: IVec3| reg.block(get(q)).is("StairBlock") || reg.block(get(q)).is("SlabBlock");
    for d in [Dir::Up].into_iter().chain(Dir::HORIZONTAL) {
        let out = p + d.offset();
        if !reg.info(get(out)).air {
            continue;
        }
        let around: Vec<IVec3> = if d == Dir::Up { Dir::HORIZONTAL.map(|h| p + h.offset()).to_vec() } else { vec![p + IVec3::Y, p + d.clockwise().offset(), p - d.clockwise().offset(), out - IVec3::Y] };
        for q in &around {
            let m = material(name(*q));
            let same: Vec<&IVec3> = around.iter().filter(|r| get(**r) != StateId::AIR && material(name(**r)) == m).collect();
            if m != own && !reg.info(get(*q)).air && same.len() >= 3 && same.iter().any(|r| sloped(**r)) {
                return Some(format!("{} showing through {}", b.short(), name(**same.iter().find(|r| sloped(***r)).unwrap())));
            }
        }
    }
    None
}

fn counts(reg: &Registry, s: StateId) -> bool {
    let i = reg.info(s);
    !i.air && !matches!(reg.block(s).short(), "water" | "lava" | "light" | "barrier" | "structure_void" | "fire" | "soul_fire" | "bubble_column")
}

/// The small group a block belongs to, if it touches nothing else, not even at a corner. A barrier
/// beside it means someone put it there on purpose.
fn leftover(reg: &Registry, world: &World, p: IVec3) -> Option<Vec<IVec3>> {
    let mut group = vec![p];
    let mut i = 0;
    while i < group.len() {
        for d in aib_core::world::iter_box(-IVec3::ONE, IVec3::ONE) {
            let q = group[i] + d;
            if d.abs().element_sum() == 1 && reg.block(world.get(q)).short() == "barrier" {
                return None;
            }
            if !group.contains(&q) && counts(reg, world.get(q)) {
                if group.len() == LEFTOVER {
                    return None;
                }
                group.push(q);
            }
        }
        i += 1;
    }
    Some(group)
}

/// Everything loose in `world`. With `before`, only what was not already so.
pub fn find(reg: &Registry, world: &World, before: Option<&World>) -> Vec<Loose> {
    if support::states() != reg.states.len() {
        return vec![];
    }
    let keys: Vec<IVec3> = match before {
        // Removing a block can loosen one in the next section.
        Some(b) => world.changed_sections(b).into_iter().flat_map(|k| Dir::ALL.map(|d| k + d.offset()).into_iter().chain([k])).collect::<FxHashSet<_>>().into_iter().collect(),
        None => world.sections().map(|(k, _)| k).collect(),
    };
    let alone = world.count() <= LEFTOVER;
    let mut found: Vec<(String, bool, IVec3)> = keys
        .par_iter()
        .filter_map(|k| Some((k, world.section(*k)?)))
        .flat_map_iter(|(k, sec)| {
            let mut out = vec![];
            for i in 0..4096 {
                let s = sec.get(i);
                if s == StateId::AIR {
                    continue;
                }
                let p = *k * 16 + local_pos(i);
                if let Some(what) = trouble(reg, world, p) {
                    if before.is_none_or(|b| b.get(p) != s || trouble(reg, b, p).as_ref() != Some(&what)) {
                        out.push((what, true, p));
                    }
                } else if let Some(what) = slip(reg, world, p) {
                    if before.is_none_or(|b| slip(reg, b, p).as_ref() != Some(&what)) {
                        out.push((what, false, p));
                    }
                } else if !alone && counts(reg, s) {
                    let Some(group) = leftover(reg, world, p) else { continue };
                    let first = group.iter().min_by_key(|q| (q.y, q.z, q.x)) == Some(&p);
                    if first && !group.iter().any(|q| trouble(reg, world, *q).is_some()) && before.is_none_or(|b| b.get(p) != s || leftover(reg, b, p).is_none()) {
                        let more = group.len() - 1;
                        out.push((format!("{}{} touching nothing", reg.block(s).short(), if more > 0 { format!(" and {more} more") } else { String::new() }), false, p));
                    }
                }
            }
            out
        })
        .collect();
    found.sort_by_key(|(_, _, p)| (p.y, p.z, p.x));
    let mut groups: BTreeMap<String, Loose> = BTreeMap::new();
    for (what, breaks, p) in found {
        groups.entry(what.clone()).or_insert(Loose { what, breaks, places: vec![] }).places.push(p);
    }
    let mut out: Vec<Loose> = groups.into_values().collect();
    out.sort_by_key(|l| (!l.breaks, std::cmp::Reverse(l.places.len())));
    out
}

/// Where a single barrier in open air would hold each of these up, with what it holds.
pub fn barriers(reg: &Registry, world: &World, loose: &[Loose]) -> Vec<(IVec3, String)> {
    let Some(barrier) = reg.find("barrier").map(|b| b.default) else { return vec![] };
    let holds = |p: IVec3| {
        let at = |d: Dir| world.get(p + d.offset());
        let Some(Trouble::Unsupported(_)) = support::check(world.get(p), at) else { return None };
        let with = |side: Dir| support::check(world.get(p), |d| if d == side { barrier } else { at(d) }).is_none();
        Dir::ALL.into_iter().find(|d| reg.info(at(*d)).air && with(*d)).map(|d| (p + d.offset(), reg.block(world.get(p)).short().to_string()))
    };
    loose.iter().filter(|l| l.breaks).flat_map(|l| &l.places).filter_map(|p| holds(*p)).collect()
}

/// One line for each kind, such as "ladder on iron_bars: 3, at (1, 2, 3), (1, 3, 3)".
pub fn lines(l: &[Loose]) -> Vec<String> {
    let most = 25;
    let mut out: Vec<String> = l
        .iter()
        .take(most)
        .map(|l| {
            let at: Vec<String> = l.places.iter().take(4).map(|p| format!("({}, {}, {})", p.x, p.y, p.z)).collect();
            format!("- {}: {}, at {}{}", l.what, l.places.len(), at.join(", "), if l.places.len() > at.len() { ", ..." } else { "" })
        })
        .collect();
    if l.len() > most {
        out.push(format!("- and {} other kinds", l.len() - most));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_would_break_or_float() {
        let reg = Registry::load(&std::path::PathBuf::from(std::env::var("LOCALAPPDATA").unwrap()).join("AIBuilder/26.4.1/blocks.json")).unwrap();
        assert_eq!(support::states(), reg.states.len(), "support.json is from another Minecraft version");
        let mut w = World::default();
        let mut set = |x: i32, y: i32, z: i32, s: &str| w.set(IVec3::new(x, y, z), reg.parse_state(s).unwrap());
        for x in 0..60 {
            set(x, 0, 0, "stone");
            set(x, 0, 1, "grass_block");
        }
        // Fine as they are.
        for (x, y, z, s) in [
            (0, 1, 0, "lantern"), (1, 1, 0, "torch"), (2, 1, 1, "poppy"), (3, 1, 0, "sand"), (4, 1, 0, "oak_door[half=lower]"), (4, 2, 0, "oak_door[half=upper]"),
            (5, 1, 1, "oak_leaves"), (6, 1, 0, "stone"), (6, 1, 1, "ladder[facing=south]"), (7, 1, 0, "red_bed[part=foot,facing=east]"), (8, 1, 0, "red_bed[part=head,facing=east]"),
            (9, 1, 0, "red_carpet"), (10, 1, 0, "oak_fence"), (10, 2, 0, "lantern"), (11, 1, 0, "tube_coral_block"), (11, 2, 0, "water"), (12, 1, 0, "rail"), (13, 1, 0, "waxed_cut_copper"), (14, 1, 0, "oxidized_copper"),
        ] {
            set(x, y, z, s);
        }
        crate::connect::resolve(&reg, &World::default(), &mut w, &Default::default());
        assert_eq!(find(&reg, &w, None), []);
        let before = w.clone();
        let mut set = |x: i32, y: i32, z: i32, s: &str| w.set(IVec3::new(x, y, z), reg.parse_state(s).unwrap());
        for (x, y, z, s) in [
            (20, 5, 0, "lantern[hanging=true]"),
            (22, 3, 0, "oak_stairs[half=top]"), (22, 2, 0, "lantern[hanging=true]"), (22, 1, 0, "stone"), (23, 1, 0, "stone"), (23, 2, 0, "stone"),
            (25, 1, 0, "iron_bars"), (25, 1, 1, "ladder[facing=south]"),
            (27, 1, 0, "poppy"),
            (29, 1, 0, "oak_fence"), (30, 1, 0, "stone"), (30, 2, 0, "stone"), (29, 3, 0, "sand"), (30, 3, 0, "stone"),
            (32, 1, 0, "oak_door[half=lower]"),
            (34, 1, 0, "oak_leaves[persistent=false]"),
            (36, 1, 0, "tube_coral_block"),
            (38, 0, 1, "dirt_path"), (38, 1, 1, "stone"),
            (45, 1, 0, "stone"), (46, 1, 0, "glass_pane"), (47, 1, 0, "stone"), (46, 1, 1, "bricks"),
            (50, 1, 0, "oak_log"), (50, 2, 0, "oak_log"), (49, 2, 0, "mangrove_stairs"), (51, 2, 0, "mangrove_planks"), (50, 3, 0, "mangrove_stairs"), (50, 1, 1, "mangrove_stairs"), (49, 1, 0, "mangrove_planks"), (51, 1, 0, "mangrove_planks"),
            (54, 1, 0, "cut_copper_stairs"),
            (42, 9, 0, "oak_planks"), (43, 9, 0, "oak_planks"),
        ] {
            set(x, y, z, s);
        }
        crate::connect::resolve(&reg, &before, &mut w, &Default::default());
        let got = find(&reg, &w, Some(&before));
        let mut names: Vec<(&str, bool)> = got.iter().map(|l| (l.what.as_str(), l.breaks)).collect();
        names.sort();
        assert_eq!(
            names,
            [
                ("cut_copper_stairs that will oxidize; use waxed_cut_copper_stairs", true),
                ("dirt_path covered by stone, which turns it to dirt", true),
                ("glass_pane with a stray side joined to bricks", false),
                ("ladder against iron_bars", true),
                ("lantern attached to nothing", true),
                ("lantern under oak_stairs", true),
                ("oak_door missing its other half", true),
                ("oak_leaves that will decay; use persistent=true", true),
                ("oak_log showing through mangrove_stairs", false),
                ("oak_planks and 1 more touching nothing", false),
                ("poppy on stone", true),
                ("sand with nothing under it, so it falls", true),
                ("tube_coral_block out of water, so it dies", true),
            ]
        );
        assert!(find(&reg, &w, Some(&w)).is_empty());
        // Barriers hold what has open air on the right side, and nothing is loose afterwards.
        let held = barriers(&reg, &w, &got);
        assert_eq!(held, [(IVec3::new(20, 6, 0), "lantern".into())].into_iter().chain(held.iter().filter(|h| h.1 != "lantern").cloned()).collect::<Vec<_>>());
        assert!(held.iter().all(|h| ["lantern", "sand"].contains(&h.1.as_str())), "{held:?}");
        let mut fixed = w.clone();
        held.iter().for_each(|(p, _)| fixed.set(*p, reg.find("barrier").unwrap().default));
        let left = find(&reg, &fixed, Some(&before));
        assert!(!left.iter().any(|l| l.what == "lantern attached to nothing" || l.what.starts_with("lantern and") || l.what == "lantern touching nothing"), "{left:?}");
        // Taking away a support is noticed too.
        let mut less = before.clone();
        less.set(IVec3::ZERO, StateId::AIR);
        assert_eq!(find(&reg, &less, Some(&before))[0].what, "lantern attached to nothing");
    }
}
