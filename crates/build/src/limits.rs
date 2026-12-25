//! What a project may contain: blocks from its Minecraft version, and in survival-friendly projects
//! only those a player can obtain or create.
use aib_core::{Entity, IVec3, Registry, StateId, World, versions};
use fastnbt::Value as Nbt;
use rustc_hash::FxHashMap;

const UNOBTAINABLE: &[&str] = &[
    "barrier", "bedrock", "budding_amethyst", "chain_command_block", "command_block", "end_gateway", "end_portal", "end_portal_frame", "frosted_ice", "jigsaw", "light", "moving_piston",
    "petrified_oak_slab", "player_head", "player_wall_head", "reinforced_deepslate", "repeating_command_block", "spawner", "structure_block", "structure_void", "suspicious_gravel", "suspicious_sand",
    "test_block", "test_instance_block", "trial_spawner", "vault",
];
/// A loom stops here.
const BANNER_LAYERS: usize = 6;

#[derive(Clone, Default)]
pub struct Limits {
    pub survival: bool,
    /// The Minecraft release to build for. `None` is the latest.
    pub version: Option<String>,
    /// The user asked for blocks alone.
    pub no_entities: bool,
    /// Block, item and text displays may be used.
    pub displays: bool,
    /// Refuse blocks that would break, fall or change when they update.
    pub stable: bool,
}

impl Limits {
    /// Why a block is ruled out, if it is.
    pub fn against(&self, reg: &Registry, s: StateId) -> Option<String> {
        let b = reg.block(s).short();
        if let Some(v) = &self.version
            && let Some(added) = versions::block_added(b)
            && !versions::exists(Some(added), v)
        {
            return Some(format!("added in {added}"));
        }
        (self.survival && (UNOBTAINABLE.contains(&b) || b.starts_with("infested_"))).then(|| "not obtainable in survival".into())
    }

    pub fn against_entity(&self, e: &Entity) -> Option<String> {
        if self.no_entities {
            return Some("this project is set to use no entities".into());
        }
        if e.is_display() {
            if !self.displays {
                return Some("display entities are off; they are for when the user asks for them".into());
            }
            if self.survival {
                return Some("not obtainable in survival".into());
            }
        }
        if let Some(v) = &self.version {
            let added = versions::entity_added(&e.kind);
            if !versions::exists(added, v) {
                return Some(format!("added in {}", added.unwrap_or("a later version")));
            }
        }
        // Commands are the only way to these.
        let set = |k: &str| matches!(e.field(k), Some(Nbt::Byte(1)));
        (self.survival && ["Invisible", "Fixed", "ShowArms", "NoBasePlate", "Small", "Pose"].iter().any(|k| set(k) || (*k == "Pose" && e.field(k).is_some()))).then(|| "invisible, fixed, small or posed versions are not obtainable in survival".into())
    }

    /// What they mean for whoever is building.
    pub fn describe(&self) -> String {
        let mut s = String::new();
        if let Some(v) = &self.version {
            s += &format!(" For Minecraft {v}: newer blocks are refused.");
        }
        if self.survival {
            s += " Survival friendly: obtainable blocks only, with no change to how ambitious the design should be.";
        }
        if self.stable {
            s += " Update safe: blocks that would break, fall or change when they update are refused.";
        }
        if self.no_entities {
            s += " No entities: blocks only.";
        } else if self.displays {
            s += " Display entities are on: use them where they add detail blocks cannot.";
        }
        s
    }

    /// Blocks that break the limits, as "name: why (count, first at x, y, z)". Blocks already in
    /// `before` are ignored.
    pub fn problems(&self, reg: &Registry, before: &World, after: &World) -> Vec<String> {
        let mut found: FxHashMap<String, (usize, IVec3)> = FxHashMap::default();
        let mut known: FxHashMap<StateId, Option<String>> = FxHashMap::default();
        for k in after.changed_sections(before) {
            let Some(sec) = after.section(k) else { continue };
            for i in 0..4096 {
                let (s, p) = (sec.get(i), k * 16 + aib_core::world::local_pos(i));
                let Some(why) = known.entry(s).or_insert_with(|| self.against(reg, s)) else { continue };
                if before.get(p) != s {
                    found.entry(format!("{}: {why}", reg.block(s).short())).or_insert((0, p)).0 += 1;
                }
            }
            let old = before.section(k).map(|s| &s.entities[..]).unwrap_or(&[]);
            for e in sec.entities.iter().filter(|e| !old.contains(e)) {
                if let Some(why) = self.against_entity(e) {
                    found.entry(format!("{}: {why}", e.kind)).or_insert((0, e.cell())).0 += 1;
                }
            }
            for (i, data) in sec.block_entities.iter().filter(|_| self.survival) {
                let p = k * 16 + aib_core::world::local_pos(*i as usize);
                if let Nbt::Compound(c) = &**data
                    && let Some(Nbt::List(l)) = c.get("patterns")
                    && l.len() > BANNER_LAYERS
                    && before.block_entity(p) != Some(data)
                {
                    found.entry(format!("banner: more than {BANNER_LAYERS} patterns is not possible in survival")).or_insert((0, p)).0 += 1;
                }
            }
        }
        let mut out: Vec<String> = found.into_iter().map(|(n, (count, p))| format!("{n} ({count}, first at {}, {}, {})", p.x, p.y, p.z)).collect();
        out.sort();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stops_only_new_blocks_outside_the_limits() {
        let f = std::path::PathBuf::from(std::env::var("LOCALAPPDATA").unwrap()).join("AIBuilder/26.4.1/blocks.json");
        let reg = Registry::load(&f).unwrap();
        for n in UNOBTAINABLE {
            assert!(reg.find(n).is_some(), "{n} is not a block");
        }
        let survival = Limits { survival: true, ..Default::default() };
        let mut old = World::default();
        old.set(IVec3::ZERO, reg.parse_state("light").unwrap());
        let mut new = old.clone();
        new.set(IVec3::X, reg.parse_state("sea_lantern").unwrap());
        assert!(survival.problems(&reg, &old, &new).is_empty());
        new.set(IVec3::Y, reg.parse_state("infested_stone").unwrap());
        assert_eq!(survival.problems(&reg, &old, &new), ["infested_stone: not obtainable in survival (1, first at 0, 1, 0)"]);
        assert_eq!(survival.problems(&reg, &World::default(), &new).len(), 2);
        assert!(Limits::default().problems(&reg, &World::default(), &new).is_empty());
        new.set(IVec3::Z, reg.parse_state("red_wool_slab").unwrap());
        let older = Limits { version: Some("1.21.4".into()), ..Default::default() };
        assert_eq!(older.problems(&reg, &old, &new), ["red_wool_slab: added in 26.3 (1, first at 0, 0, 1)"]);
    }
}
