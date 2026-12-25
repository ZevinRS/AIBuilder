//! Writes a build as a world folder that Minecraft opens by itself. The layout follows what the
//! newest supported release saves; older ones store worlds differently.
use crate::data::{compound, text};
use crate::export::entity;
use crate::legacy::{Map, data_in, split};
use aib_core::{IVec3, Registry, StateId, World, versions};
use anyhow::{Context, Result, bail};
use fastnbt::{IntArray, LongArray, Value as Nbt};
use flate2::{Compression, write::{GzEncoder, ZlibEncoder}};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;

/// The overworld's lowest and highest layer.
const LOW: i32 = -64;
const HIGH: i32 = 319;

pub struct Options {
    /// Height of flat grass around the build. Without it, the build stands in an empty void.
    pub ground: Option<i32>,
    /// Where players start, in the build's own coordinates.
    pub spawn: Option<IVec3>,
}

pub struct Written {
    /// How far the build was moved up or down to fit the world's height.
    pub shift: i32,
    /// Where players start, in the world.
    pub spawn: IVec3,
    pub chunks: usize,
}

type Files = Vec<((i32, i32), Vec<u8>)>;

fn list(v: Vec<Nbt>) -> Nbt {
    Nbt::List(v)
}

fn long_array(values: impl Iterator<Item = usize>, bits: usize) -> Nbt {
    // Numbers never run over from one long to the next.
    let each = 64 / bits;
    let (mut out, mut now, mut n) = (vec![], 0u64, 0);
    for v in values {
        now |= (v as u64) << (n * bits);
        n += 1;
        if n == each {
            out.push(now as i64);
            (now, n) = (0, 0);
        }
    }
    if n > 0 {
        out.push(now as i64);
    }
    Nbt::LongArray(LongArray::new(out))
}

fn bits(n: usize) -> usize {
    (usize::BITS - (n.max(1) - 1).leading_zeros()) as usize
}

fn state(reg: &Registry, s: StateId) -> Nbt {
    let name = reg.format_state(s);
    let (id, props) = split(&name);
    let mut m = vec![("id", text(id))];
    if !props.is_empty() {
        m.push(("properties", Nbt::Compound(props.into_iter().map(|(k, v)| (k.to_string(), text(v))).collect())));
    }
    compound(m)
}

/// Blocks of flat ground: bedrock, stone, a little dirt and grass.
struct Ground {
    top: i32,
    bedrock: StateId,
    stone: StateId,
    dirt: StateId,
    grass: StateId,
}

impl Ground {
    fn at(&self, y: i32) -> StateId {
        match self.top - y {
            _ if y == LOW => self.bedrock,
            0 => self.grass,
            1..=3 => self.dirt,
            _ => self.stone,
        }
    }
}

/// Packs chunks into one region file: a table of 4 KB blocks, then each chunk compressed.
fn region(chunks: Vec<((i32, i32), Nbt)>) -> Result<Vec<u8>> {
    let packed: Vec<((i32, i32), Vec<u8>)> = chunks
        .into_par_iter()
        .map(|(at, v)| {
            let mut z = ZlibEncoder::new(vec![], Compression::fast());
            fastnbt::to_writer(&mut z, &v)?;
            Ok((at, z.finish()?))
        })
        .collect::<Result<_>>()?;
    let mut out = vec![0u8; 8192];
    for ((x, z), data) in packed {
        let slot = ((z & 31) * 32 + (x & 31)) as usize * 4;
        let (from, len) = (out.len() / 4096, (data.len() + 5).div_ceil(4096));
        if len > 255 {
            bail!("the chunk at ({}, {}) holds too much data for a world file", x * 16, z * 16);
        }
        out[slot..slot + 4].copy_from_slice(&((from as u32) << 8 | len as u32).to_be_bytes());
        out.write_all(&(data.len() as u32 + 1).to_be_bytes())?;
        out.push(2);
        out.write_all(&data)?;
        out.resize((from + len) * 4096, 0);
    }
    Ok(out)
}

fn regions(chunks: Vec<((i32, i32), Nbt)>) -> Result<Files> {
    let mut by: BTreeMap<(i32, i32), Vec<((i32, i32), Nbt)>> = BTreeMap::new();
    for c in chunks {
        by.entry((c.0.0 >> 5, c.0.1 >> 5)).or_default().push(c);
    }
    by.into_iter().map(|(k, v)| Ok((k, region(v)?))).collect()
}

/// The first spot with room to stand, as near as possible to the middle of the south side.
fn standing(reg: &Registry, world: &World, lo: IVec3, hi: IVec3) -> IVec3 {
    let goal = IVec3::new((lo.x + hi.x) / 2, 0, hi.z);
    let free = |p: IVec3| {
        let i = reg.info(world.get(p));
        i.air || i.replaceable && i.fluid.is_none()
    };
    let mut best: Option<(i32, IVec3)> = None;
    let step = ((hi.x - lo.x).max(hi.z - lo.z) / 200).max(1) as usize;
    for z in (lo.z..=hi.z).rev().step_by(step) {
        for x in (lo.x..=hi.x).step_by(step) {
            let far = (x - goal.x).abs() + (z - goal.z).abs();
            if best.is_some_and(|b| b.0 <= far) {
                continue;
            }
            let Some(y) = (lo.y..=hi.y).rev().find(|y| !free(IVec3::new(x, *y, z))) else { continue };
            if reg.info(world.get(IVec3::new(x, y, z))).full_cube && !reg.block(world.get(IVec3::new(x, y, z))).short().ends_with("_leaves") {
                best = Some((far, IVec3::new(x, y + 1, z)));
            }
        }
    }
    best.map_or(IVec3::new(goal.x, hi.y + 1, goal.z), |b| b.1)
}

/// Writes the world into `dir`, which must not exist yet.
pub fn write(reg: &Registry, world: &World, name: &str, dir: &Path, o: &Options) -> Result<Written> {
    let version = versions::latest();
    let number = versions::data_version(version).context("unknown Minecraft version")?;
    let (lo, hi) = world.bounds().context("there is nothing to export")?;
    let (low, high) = (lo.y.min(o.ground.unwrap_or(lo.y)), hi.y.max(o.ground.unwrap_or(hi.y)));
    if high - low > HIGH - LOW {
        bail!("the build is {} blocks tall, and a world holds {}", high - low + 1, HIGH - LOW + 1);
    }
    let shift = (LOW - low).max(0) + (HIGH - high).min(0);
    let block = |n: &str| reg.parse_state(n);
    let ground = o.ground.map(|y| Ok::<_, anyhow::Error>(Ground { top: y + shift, bedrock: block("bedrock")?, stone: block("stone")?, dirt: block("dirt")?, grass: block("grass_block")? })).transpose()?;
    let air = StateId::AIR;

    let columns: BTreeSet<(i32, i32)> = world.sections().map(|(k, _)| (k.x, k.z)).collect();
    let biomes: Vec<String> = world.biome_names().iter().map(|n| format!("minecraft:{n}")).collect();
    let chunks: Vec<((i32, i32), Nbt)> = columns
        .par_iter()
        .map(|&(cx, cz)| {
            // Ground goes under the build but not into its cellars.
            let floor: Option<Vec<i32>> = ground.as_ref().map(|g| {
                (0..256)
                    .map(|i| {
                        let (x, z) = (cx * 16 + i % 16, cz * 16 + i / 16);
                        (lo.y..=hi.y.min(g.top - shift)).find(|y| world.get(IVec3::new(x, *y, z)) != air).map_or(g.top + 1, |y| y + shift)
                    })
                    .collect()
            });
            // Since 26.4 a chunk keeps a biome for every block, not for every 4-block cube.
            let used: Vec<u8> = (0..16).map(|i| world.biome_index(cx * 16 + i % 4 * 4, cz * 16 + i / 4 * 4)).collect();
            let mut kinds = used.clone();
            kinds.sort();
            kinds.dedup();
            let mut biome = vec![("palette", list(kinds.iter().map(|b| text(&biomes[*b as usize])).collect()))];
            if kinds.len() > 1 {
                biome.push(("data", long_array((0..4096).map(|i| kinds.iter().position(|k| *k == used[(i >> 6 & 3) * 4 + (i >> 2 & 3)]).unwrap()), bits(kinds.len()))));
            }
            let biome = compound(biome);
            let sections = (LOW >> 4..=HIGH >> 4)
                .map(|sy| {
                    let mut names = vec![];
                    let mut index: FxHashMap<StateId, usize> = FxHashMap::default();
                    let cells: Vec<usize> = (0..4096)
                        .map(|i| {
                            let (x, y, z) = (i & 15, sy * 16 + (i >> 8), i >> 4 & 15);
                            let mut s = world.get(IVec3::new(cx * 16 + x, y - shift, cz * 16 + z));
                            if let (true, Some(g), Some(f)) = (s == air, &ground, &floor)
                                && y < f[(z * 16 + x) as usize]
                            {
                                s = g.at(y);
                            }
                            *index.entry(s).or_insert_with(|| {
                                names.push(state(reg, s));
                                names.len() - 1
                            })
                        })
                        .collect();
                    let n = names.len();
                    let mut blocks = vec![("palette", list(names))];
                    if n > 1 {
                        blocks.push(("data", long_array(cells.into_iter(), bits(n).max(4))));
                    }
                    compound([("Y", Nbt::Byte(sy as i8)), ("block_states", compound(blocks)), ("biomes", biome.clone())])
                })
                .collect();
            let mut tiles = vec![];
            for sy in lo.y >> 4..=hi.y >> 4 {
                let Some(sec) = world.section(IVec3::new(cx, sy, cz)) else { continue };
                // Every chest or pot needs an entry, with or without data, or the game leaves it out.
                for i in 0..4096 {
                    let p = IVec3::new(cx, sy, cz) * 16 + aib_core::world::local_pos(i);
                    let Some(id) = reg.block(world.get(p)).block_entity.clone() else { continue };
                    let m = match sec.block_entities.get(&(i as u16)).map(|v| &**v) {
                        Some(Nbt::Compound(m)) => m.clone(),
                        _ => Map::new(),
                    };
                    let mut m = data_in(m, version);
                    m.insert("id".into(), text(if id.contains(':') { id } else { format!("minecraft:{id}") }));
                    m.insert("keepPacked".into(), Nbt::Byte(0));
                    for (k, v) in [("x", p.x), ("y", p.y + shift), ("z", p.z)] {
                        m.insert(k.into(), Nbt::Int(v));
                    }
                    tiles.push(Nbt::Compound(m));
                }
            }
            let chunk = compound([
                ("DataVersion", Nbt::Int(number)),
                ("xPos", Nbt::Int(cx)),
                ("yPos", Nbt::Int(LOW >> 4)),
                ("zPos", Nbt::Int(cz)),
                ("status", text("minecraft:full")),
                ("LastUpdate", Nbt::Long(0)),
                ("InhabitedTime", Nbt::Long(0)),
                // The game works out light and height maps when it first loads the chunk.
                ("isLightOn", Nbt::Byte(0)),
                ("sections", list(sections)),
                ("block_entities", list(tiles)),
                ("block_ticks", list(vec![])),
                ("fluid_ticks", list(vec![])),
                ("structures", compound([("References", Nbt::Compound(Map::new())), ("starts", Nbt::Compound(Map::new()))])),
            ]);
            ((cx, cz), chunk)
        })
        .collect();
    let count = chunks.len();

    let mut living: BTreeMap<(i32, i32), Vec<Nbt>> = BTreeMap::new();
    for e in world.entities() {
        let (id, mut m) = entity(e, IVec3::Y * shift, version);
        let at = e.pos + glam::DVec3::Y * shift as f64;
        let pos = Nbt::List(at.to_array().map(Nbt::Double).to_vec());
        if let Some(Nbt::List(riders)) = m.get_mut("Passengers") {
            for r in riders {
                if let Nbt::Compound(r) = r {
                    r.insert("Pos".into(), pos.clone());
                }
            }
        }
        m.insert("id".into(), text(id));
        m.insert("Pos".into(), pos);
        living.entry((at.x.floor() as i32 >> 4, at.z.floor() as i32 >> 4)).or_default().push(Nbt::Compound(m));
    }
    let living = living.into_iter().map(|((x, z), v)| ((x, z), compound([("DataVersion", Nbt::Int(number)), ("Position", Nbt::IntArray(IntArray::new(vec![x, z]))), ("Entities", list(v))]))).collect();

    let spawn = match (o.spawn, &ground) {
        (Some(p), _) => p + IVec3::Y * shift,
        (None, Some(g)) => IVec3::new((lo.x + hi.x) / 2, g.top + 1, hi.z + 8),
        (None, None) => standing(reg, world, lo, hi) + IVec3::Y * shift,
    };
    if spawn.y <= LOW || spawn.y > HIGH {
        bail!("the starting point is outside the world's height");
    }

    // Everything is worked out before the first file is written.
    let (land, living) = (regions(chunks)?, regions(living)?);
    std::fs::create_dir(dir).with_context(|| format!("making {}", dir.display()))?;
    let home = dir.join("dimensions/minecraft/overworld");
    for (kind, files) in [("region", land), ("entities", living)] {
        std::fs::create_dir_all(home.join(kind))?;
        for ((x, z), bytes) in files {
            std::fs::write(home.join(kind).join(format!("r.{x}.{z}.mca")), bytes)?;
        }
    }
    let data = dir.join("data/minecraft");
    std::fs::create_dir_all(&data)?;
    let save = |path: &Path, v: Nbt| -> Result<()> {
        let mut z = GzEncoder::new(std::fs::File::create(path)?, Compression::default());
        fastnbt::to_writer(&mut z, &v)?;
        z.finish()?;
        Ok(())
    };
    let kept = |v: Nbt| compound([("DataVersion", Nbt::Int(number)), ("data", v)]);
    let layer = |b: &str, n: i32| compound([("block", text(format!("minecraft:{b}"))), ("height", Nbt::Int(n))]);
    let layers = match &ground {
        None => vec![layer("air", 1)],
        Some(g) => {
            let deep = g.top - LOW;
            [("bedrock", 1), ("stone", deep - 4), ("dirt", 3.min(deep - 1)), ("grass_block", 1)].into_iter().filter(|(_, n)| *n > 0).map(|(b, n)| layer(b, n)).collect()
        }
    };
    let flat = compound([("type", text("minecraft:flat")), ("settings", compound([("features", Nbt::Byte(0)), ("lakes", Nbt::Byte(0)), ("biome", text(&biomes[0])), ("layers", list(layers)), ("structure_overrides", list(vec![]))]))]);
    let noise = |preset: &str, source: Nbt| compound([("type", text("minecraft:noise")), ("settings", text(preset)), ("biome_source", source)]);
    let dimension = |kind: &str, generator: Nbt| compound([("type", text(kind)), ("generator", generator)]);
    let nether = noise("minecraft:nether", compound([("type", text("minecraft:multi_noise")), ("preset", text("minecraft:nether"))]));
    let end = noise("minecraft:end", compound([("type", text("minecraft:the_end"))]));
    let settings = compound([
        ("seed", Nbt::Long(0)),
        ("generate_structures", Nbt::Byte(0)),
        ("bonus_chest", Nbt::Byte(0)),
        ("dimensions", compound([("minecraft:overworld", dimension("minecraft:overworld", flat)), ("minecraft:the_nether", dimension("minecraft:the_nether", nether)), ("minecraft:the_end", dimension("minecraft:the_end", end))])),
    ]);
    save(&data.join("world_gen_settings.dat"), kept(settings))?;
    // Nothing changes by itself: no weather, mobs, night or growth.
    let rules = [("advance_time", 0), ("advance_weather", 0), ("spawn_mobs", 0)].map(|(k, v)| (format!("minecraft:{k}"), Nbt::Byte(v)));
    let mut rules: Map = rules.into_iter().collect();
    for k in ["random_tick_speed", "respawn_radius", "fire_spread_radius_around_player"] {
        rules.insert(format!("minecraft:{k}"), Nbt::Int(0));
    }
    save(&data.join("game_rules.dat"), kept(Nbt::Compound(rules)))?;
    save(&data.join("world_clocks.dat"), kept(compound([("minecraft:overworld", compound([("total_ticks", Nbt::Long(6000))]))])))?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let level = compound([
        ("DataVersion", Nbt::Int(number)),
        ("version", Nbt::Int(19133)),
        ("Version", compound([("Id", Nbt::Int(number)), ("Name", text(version)), ("Series", text("main")), ("Snapshot", Nbt::Byte(0))])),
        ("LevelName", text(name)),
        ("GameType", Nbt::Int(1)),
        ("allowCommands", Nbt::Byte(1)),
        ("initialized", Nbt::Byte(1)),
        ("WasModded", Nbt::Byte(0)),
        ("LastPlayed", Nbt::Long(now)),
        ("Time", Nbt::Long(0)),
        // Peaceful would remove the shulkers that give displays their collision.
        ("difficulty_settings", compound([("difficulty", text("easy")), ("hardcore", Nbt::Byte(0)), ("locked", Nbt::Byte(0))])),
        ("spawn", compound([("dimension", text("minecraft:overworld")), ("pos", Nbt::IntArray(IntArray::new(spawn.to_array().to_vec()))), ("yaw", Nbt::Float(180.0)), ("pitch", Nbt::Float(0.0))])),
        ("DataPacks", compound([("Enabled", list(vec![text("vanilla")])), ("Disabled", list(vec![]))])),
    ]);
    // Last, because the game takes a folder with this file for a world.
    save(&dir.join("level.dat"), compound([("Data", level)]))?;
    Ok(Written { shift, spawn, chunks: count })
}
