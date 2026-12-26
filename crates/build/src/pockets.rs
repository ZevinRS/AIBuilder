//! Holes in water: air that a sea, river or pool should have run into.
use glam::IVec3;
use aib_core::world::{local_index, local_pos, section_of};
use aib_core::{Registry, StateId, World};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

const SIDES: [IVec3; 4] = [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z];
/// Anything wider is a space of its own rather than a hole.
const MOST: usize = 600;

/// Each hole as its cells, one level at a time. Looks in and next to the given sections.
pub fn find(reg: &Registry, world: &World, keys: &[IVec3]) -> Vec<Vec<IVec3>> {
    let kinds: Vec<u8> = (0..reg.states.len() as u16)
        .map(StateId)
        .map(|s| if reg.block(s).short() == "water" { 1 } else if reg.info(s).air || reg.info(s).replaceable && !matches!(reg.block(s).short(), "lava" | "fire" | "soul_fire" | "bubble_column" | "seagrass" | "tall_seagrass") { 2 } else { 0 })
        .collect();
    let kind = |p: IVec3| kinds[world.get(p).0 as usize];
    let mut seeds: Vec<IVec3> = keys
        .par_iter()
        .filter_map(|k| Some((*k, world.section(*k)?)))
        .flat_map_iter(|(k, sec)| {
            let kinds = &kinds;
            (0..4096).filter(move |&i| kinds[sec.get(i).0 as usize] == 1).flat_map(move |i| SIDES.map(|d| k * 16 + local_pos(i) + d))
        })
        .filter(|p| kind(*p) == 2)
        .collect();
    seeds.par_sort_unstable_by_key(|p| (p.y, p.z, p.x));
    seeds.dedup();
    let mut seen: FxHashMap<IVec3, usize> = FxHashMap::default();
    let mut out = vec![];
    for (id, seed) in seeds.into_iter().enumerate() {
        if seen.contains_key(&seed) {
            continue;
        }
        seen.insert(seed, id);
        let (mut cells, mut k, mut wet, mut edge, mut open) = (vec![seed], 0, 0, 0, false);
        while k < cells.len() {
            for d in SIDES {
                let q = cells[k] + d;
                match kind(q) {
                    1 => (wet, edge) = (wet + 1, edge + 1),
                    2 => match seen.insert(q, id) {
                        // Reached from a space already found too wide.
                        Some(other) => open |= other != id,
                        None => cells.push(q),
                    },
                    _ => edge += 1,
                }
            }
            k += 1;
            if cells.len() > MOST {
                open = true;
                break;
            }
        }
        // A waterfall in a cave or a fountain in a yard only touches a little of the space around it.
        if !open && wet * 4 >= edge {
            out.push(cells);
        }
    }
    out
}

/// Lets the water in. Holes can open onto others once filled, so it goes on until none are left.
pub fn fill(reg: &Registry, world: &mut World) -> Vec<IVec3> {
    let Ok(water) = reg.parse_state("water") else { return vec![] };
    let mut done = vec![];
    for _ in 0..8 {
        let keys: Vec<IVec3> = world.sections().map(|(k, _)| k).collect();
        let holes = find(reg, world, &keys);
        if holes.is_empty() {
            break;
        }
        for p in holes.into_iter().flatten() {
            // Belongs with the water it joins.
            if let Some(q) = SIDES.iter().map(|d| p + *d).find(|q| world.get(*q) == water) {
                world.piece = world.section(section_of(q)).map_or(world.piece, |s| s.piece(local_index(q)));
            }
            world.set(p, water);
            done.push(p);
        }
    }
    done
}
