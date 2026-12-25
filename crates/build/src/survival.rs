//! Survival-friendly projects: which blocks a player can never obtain or create.
use aib_core::{IVec3, Registry, StateId, World};
use fastnbt::Value as Nbt;
use rustc_hash::FxHashMap;

const UNOBTAINABLE: &[&str] = &[
    "barrier", "bedrock", "budding_amethyst", "chain_command_block", "command_block", "end_gateway", "end_portal", "end_portal_frame", "frosted_ice", "jigsaw", "light", "moving_piston",
    "petrified_oak_slab", "player_head", "player_wall_head", "reinforced_deepslate", "repeating_command_block", "spawner", "structure_block", "structure_void", "suspicious_gravel", "suspicious_sand",
    "test_block", "test_instance_block", "trial_spawner", "vault",
];
/// A loom stops here.
const BANNER_LAYERS: usize = 6;

pub fn obtainable(reg: &Registry, s: StateId) -> bool {
    let b = reg.block(s).short();
    !UNOBTAINABLE.contains(&b) && !b.starts_with("infested_")
}

/// What survival players could not build, as "name (count, first at x, y, z)". Blocks already in
/// `before` are ignored.
pub fn problems(reg: &Registry, before: &World, after: &World) -> Vec<String> {
    let mut found: FxHashMap<String, (usize, IVec3)> = FxHashMap::default();
    let mut allowed: FxHashMap<StateId, bool> = FxHashMap::default();
    for k in after.changed_sections(before) {
        let Some(sec) = after.section(k) else { continue };
        for i in 0..4096 {
            let (s, p) = (sec.get(i), k * 16 + aib_core::world::local_pos(i));
            if *allowed.entry(s).or_insert_with(|| obtainable(reg, s)) || before.get(p) == s {
                continue;
            }
            found.entry(reg.block(s).short().into()).or_insert((0, p)).0 += 1;
        }
        for (i, data) in &sec.block_entities {
            let p = k * 16 + aib_core::world::local_pos(*i as usize);
            if let Nbt::Compound(c) = &**data
                && let Some(Nbt::List(l)) = c.get("patterns")
                && l.len() > BANNER_LAYERS
                && before.block_entity(p) != Some(data)
            {
                found.entry(format!("banner with more than {BANNER_LAYERS} patterns")).or_insert((0, p)).0 += 1;
            }
        }
    }
    let mut out: Vec<String> = found.into_iter().map(|(n, (count, p))| format!("{n} ({count}, first at {}, {}, {})", p.x, p.y, p.z)).collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stops_only_new_unobtainable_blocks() {
        let f = std::path::PathBuf::from(std::env::var("LOCALAPPDATA").unwrap()).join("AIBuilder/26.2/blocks.json");
        let reg = Registry::load(&f).unwrap();
        for n in UNOBTAINABLE {
            assert!(reg.find(n).is_some(), "{n} is not a block");
        }
        let mut old = World::default();
        old.set(IVec3::ZERO, reg.parse_state("light").unwrap());
        let mut new = old.clone();
        new.set(IVec3::X, reg.parse_state("sea_lantern").unwrap());
        assert!(problems(&reg, &old, &new).is_empty());
        new.set(IVec3::Y, reg.parse_state("infested_stone").unwrap());
        assert_eq!(problems(&reg, &old, &new), ["infested_stone (1, first at 0, 1, 0)"]);
        assert_eq!(problems(&reg, &World::default(), &new).len(), 2);
    }
}
