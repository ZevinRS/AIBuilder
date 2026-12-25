//! Finds objects that were placed partly through something already built, such as a statue's tail
//! taking a bite out of a pool rim.
use crate::script::firm;
use aib_core::world::{iter_box, local_pos};
use aib_core::{IVec3, Registry, StateId, World};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cut {
    pub at: IVec3,
    pub old: StateId,
    pub new: StateId,
}

/// Swapping most of what it covers is a change on purpose, such as a window in a wall.
const SHARE: f32 = 0.3;

pub fn terrain(name: &str) -> bool {
    matches!(
        name,
        "sand" | "red_sand" | "gravel" | "dirt" | "coarse_dirt" | "rooted_dirt" | "grass_block" | "podzol" | "mycelium" | "mud" | "moss_block" | "pale_moss_block" | "snow_block" | "snow" | "clay" | "stone" | "sandstone" | "red_sandstone" | "granite" | "diorite" | "andesite" | "tuff" | "deepslate" | "calcite" | "ice" | "packed_ice" | "blue_ice" | "dirt_path" | "farmland"
    )
}

/// The material a block is made of: cracked stone bricks and stone brick stairs are the same.
fn material(name: &str) -> String {
    let mut n = name;
    for p in ["waxed_", "infested_", "stripped_", "cracked_", "mossy_", "chiseled_", "smooth_", "polished_", "cut_"] {
        n = n.strip_prefix(p).unwrap_or(n);
    }
    for s in ["_stairs", "_slab", "_wall", "_fence_gate", "_fence", "_trapdoor", "_planks", "_block", "_pillar", "_log", "_wood"] {
        n = n.strip_suffix(s).unwrap_or(n);
    }
    n.trim_end_matches('s').to_string()
}

/// `any_size` is for a single object. For whole edits, large parts only count where they run into another piece.
pub fn find(reg: &Registry, was: &World, now: &World, any_size: bool) -> Vec<Cut> {
    let changed: Vec<IVec3> = now.changed_sections(was).into_iter().collect();
    // Placed over nothing, or over something of another name.
    let placed = |p: IVec3| {
        let (new, old) = (now.get(p), was.get(p));
        new != old && new != StateId::AIR && reg.block(new).id != reg.block(old).id
    };
    let cut: FxHashMap<IVec3, Cut> = changed
        .par_iter()
        .filter_map(|key| Some((*key, now.section(*key)?, was.section(*key)?)))
        .flat_map_iter(|(key, sec, before)| {
            (0..4096).filter_map(move |i| {
                let (new, old) = (sec.get(i), before.get(i));
                if new == old || new == StateId::AIR || old == StateId::AIR || reg.block(new).id == reg.block(old).id {
                    return None;
                }
                let names = (reg.block(old).short(), reg.block(new).short());
                let at = key * 16 + local_pos(i);
                // A sheet of glass stands for water, and things may float in it.
                if names.0.ends_with("stained_glass") && [IVec3::X, IVec3::Z].iter().all(|d| was.get(at + *d) == old && was.get(at - *d) == old) {
                    return None;
                }
                (firm(reg, old) && !terrain(names.0) && material(names.0) != material(names.1)).then_some((at, Cut { at, old, new }))
            })
        })
        .collect();
    if cut.is_empty() {
        return vec![];
    }
    let mut out = vec![];
    let mut starts: Vec<IVec3> = cut.keys().copied().collect();
    starts.sort_by_key(|p| (p.y, p.z, p.x));
    let mut seen: FxHashSet<IVec3> = FxHashSet::default();
    for start in starts {
        if !seen.insert(start) {
            continue;
        }
        let (mut part, mut i) = (vec![start], 0);
        // Far past the size where only its ends matter.
        while i < part.len() && part.len() < 400_000 {
            let p = part[i];
            part.extend(iter_box(p - 1, p + 1).filter(|q| placed(*q) && seen.insert(*q)));
            i += 1;
        }
        let hits: Vec<Cut> = part.iter().filter_map(|p| cut.get(p).copied()).collect();
        if hits.len() as f32 > part.len() as f32 * SHARE {
            continue;
        }
        let small = any_size || part.len() <= 300;
        // Only where some of the old thing is left beside it.
        let left = |c: &Cut| iter_box(c.at - 1, c.at + 1).any(|q| reg.block(now.get(q)).id == reg.block(c.old).id);
        out.extend(hits.into_iter().filter(|c| (small || was.piece_at(c.at) != now.piece_at(c.at)) && left(c)));
    }
    out
}
