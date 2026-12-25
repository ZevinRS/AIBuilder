//! Writes builds as WorldEdit (.schem) and Litematica (.litematic) files.
use crate::data::{compound, text};
use crate::legacy::{Map, data_in, split, state_in};
use aib_core::world::iter_box;
use aib_core::{Entity, IVec3, Registry, StateId, World, biome, versions};
use anyhow::{Context, Result, bail};
use fastnbt::{ByteArray, IntArray, LongArray, Value as Nbt};
use flate2::{Compression, write::GzEncoder};
use glam::DVec3;
use rustc_hash::FxHashMap;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Format {
    Schem,
    /// A .schem for FastAsyncWorldEdit, which leaves out anything riding an entity.
    Fawe,
    Litematic,
}

impl Format {
    pub fn extension(self) -> &'static str {
        if self == Format::Litematic { "litematic" } else { "schem" }
    }
}

pub struct Exported {
    pub bytes: Vec<u8>,
    pub size: IVec3,
    pub entities: usize,
    /// Anything the chosen release cannot hold.
    pub lost: Vec<String>,
    /// To run once after pasting, so collision off the block grid ends up in place.
    pub commands: Vec<String>,
}

/// Names shulkers of one size and the seats made for them.
fn seat_tag(data: &Nbt) -> String {
    let size = |m: &Map| match m.get("attributes") {
        Some(Nbt::List(l)) => l.iter().find_map(|a| if let Nbt::Compound(a) = a && let Some(Nbt::Double(v)) = a.get("base") { Some(*v) } else { None }),
        _ => None,
    };
    let size = if let Nbt::Compound(m) = data { size(m) } else { None };
    format!("aib_seat_{}", (size.unwrap_or(1.0) * 1000.0).round())
}

/// Puts loose shulkers of one size on the nearest free seats. Short enough to type in chat.
fn seating(tag: &str) -> String {
    format!("/execute as @e[type=shulker,tag={tag}] at @s run ride @s mount @e[type=interaction,tag={tag},nbt=!{{Passengers:[{{}}]}},sort=nearest,limit=1]")
}

const MOST: i64 = 1_000_000_000;

fn ints(p: IVec3) -> Nbt {
    Nbt::IntArray(IntArray::new(p.to_array().to_vec()))
}

fn doubles(p: DVec3) -> Nbt {
    Nbt::List(p.to_array().map(Nbt::Double).to_vec())
}

fn xyz(p: IVec3) -> Nbt {
    compound([("x", Nbt::Int(p.x)), ("y", Nbt::Int(p.y)), ("z", Nbt::Int(p.z))])
}

/// The block a build is pasted from unless another is chosen: the middle of its lowest layer.
pub fn default_origin(world: &World) -> Option<IVec3> {
    world.bounds().map(|(lo, hi)| IVec3::new((lo.x + hi.x).div_euclid(2), lo.y, (lo.z + hi.z).div_euclid(2)))
}

/// An entity's name and data, with its anchor block moved by `shift`.
pub(crate) fn entity(e: &Entity, shift: IVec3, version: &str) -> (String, Map) {
    let mut m = if let Nbt::Compound(m) = &e.data { m.clone() } else { Map::new() };
    if let Some(Nbt::IntArray(p)) = m.get("block_pos")
        && let [x, y, z] = p[..]
    {
        m.insert("block_pos".into(), ints(IVec3::new(x, y, z) + shift));
    }
    let mut m = data_in(m, version);
    // WorldEdit refuses the whole file if any entity has no rotation.
    let still = || Nbt::List(vec![Nbt::Float(0.0); 2]);
    m.entry("Rotation".into()).or_insert_with(still);
    if e.kind != "shulker" {
        return (format!("minecraft:{}", e.kind), m);
    }
    // A shulker on its own snaps to the block grid. Riding something invisible keeps it where it belongs.
    let mut rider = m;
    rider.insert("id".into(), text("minecraft:shulker"));
    let Nbt::Compound(mount) = compound([("Rotation", still()), ("width", Nbt::Float(0.0)), ("height", Nbt::Float(0.0)), ("Passengers", Nbt::List(vec![Nbt::Compound(rider)]))]) else { unreachable!() };
    ("minecraft:interaction".into(), mount)
}

pub fn write(reg: &Registry, world: &World, name: &str, format: Format, origin: IVec3, version: Option<&str>) -> Result<Exported> {
    let version = version.unwrap_or(versions::latest());
    let number = versions::data_version(version).context("unknown Minecraft version")?;
    let (lo, hi) = world.bounds().context("there is nothing to export")?;
    let size = hi - lo + 1;
    if size.max_element() > 65535 || size.as_i64vec3().element_product() > MOST {
        bail!("{}x{}x{} is too large for one file; export it piece by piece", size.x, size.y, size.z);
    }
    let mut lost = vec![];
    let fits = |e: &Entity| versions::exists(versions::entity_added(&e.kind), version) && (e.kind != "shulker" || versions::exists(Some("1.20.5"), version));
    let gone = world.entities().filter(|e| !fits(e)).count();
    if gone > 0 {
        lost.push(format!("{gone} entities, because {version} does not have them"));
    }
    if !versions::exists(Some("1.20.5"), version) && world.sections().any(|(_, s)| s.block_entities.values().any(|v| matches!(&**v, Nbt::Compound(m) if m.contains_key("patterns")))) {
        lost.push(format!("banner patterns, because {version} stores them differently"));
    }
    let entities: Vec<&Entity> = world.entities().map(|e| &**e).filter(|e| fits(e)).collect();
    let count = entities.len();
    let seats: std::collections::BTreeSet<String> = entities.iter().filter(|e| format == Format::Fawe && e.kind == "shulker").map(|e| seat_tag(&e.data)).collect();
    let commands = seats.iter().map(|t| seating(t)).collect();
    let root = match format {
        Format::Schem | Format::Fawe => schem(reg, world, name, lo, size, origin, &entities, version, number, format == Format::Fawe),
        Format::Litematic => litematic(reg, world, name, size, origin, version, number, &fits),
    };
    let mut out = GzEncoder::new(vec![], Compression::default());
    fastnbt::to_writer(&mut out, &Ordered(&root))?;
    Ok(Exported { bytes: out.finish()?, size, entities: count, lost, commands })
}

/// Writes fields in the order WorldEdit does. FAWE reads files in one pass, and never finishes when
/// some fields, such as the entities, come before others.
struct Ordered<'a>(&'a Nbt);

impl serde::Serialize for Ordered<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        const ORDER: [&str; 13] = ["Version", "DataVersion", "Metadata", "Width", "Height", "Length", "Offset", "Blocks", "Biomes", "Palette", "Data", "BlockEntities", "Entities"];
        let Nbt::Compound(m) = self.0 else { return self.0.serialize(s) };
        let mut l: Vec<_> = m.iter().collect();
        l.sort_by_key(|(k, _)| (ORDER.iter().position(|o| o == k).unwrap_or(ORDER.len()), *k));
        s.collect_map(l.into_iter().map(|(k, v)| (k, Ordered(v))))
    }
}

/// Block data by position.
fn data(world: &World, lo: IVec3, hi: IVec3) -> impl Iterator<Item = (IVec3, &Nbt)> {
    world
        .sections()
        .flat_map(|(k, s)| s.block_entities.iter().map(move |(i, v)| (k * 16 + aib_core::world::local_pos(*i as usize), &**v)))
        .filter(move |(p, _)| p.cmpge(lo).all() && p.cmple(hi).all())
}

fn block_data(reg: &Registry, world: &World, p: IVec3, v: &Nbt, version: &str) -> Option<(String, Map)> {
    let id = reg.block(world.get(p)).block_entity.clone()?;
    let Nbt::Compound(m) = v else { return None };
    let id = if id.contains(':') { id } else { format!("minecraft:{id}") };
    Some((id, data_in(m.clone(), version)))
}

#[allow(clippy::too_many_arguments)]
fn schem(reg: &Registry, world: &World, name: &str, lo: IVec3, size: IVec3, origin: IVec3, entities: &[&Entity], version: &str, number: i32, loose: bool) -> Nbt {
    let hi = lo + size - 1;
    // Several states can end up with one name in an older release.
    let mut names: FxHashMap<String, u32> = FxHashMap::default();
    let mut index: FxHashMap<StateId, u32> = FxHashMap::default();
    let mut blocks = Vec::with_capacity(size.element_product() as usize);
    for p in iter_box(lo, hi) {
        let s = world.get(p);
        let mut i = *index.entry(s).or_insert_with(|| {
            let n = names.len() as u32;
            *names.entry(state_in(&reg.format_state(s), version)).or_insert(n)
        });
        while i > 127 {
            blocks.push((i & 127 | 128) as u8 as i8);
            i >>= 7;
        }
        blocks.push(i as i8);
    }
    let palette = names.into_iter().map(|(k, v)| (k, Nbt::Int(v as i32))).collect();
    let tiles = data(world, lo, hi).filter_map(|(p, v)| block_data(reg, world, p, v, version).map(|(id, m)| compound([("Pos", ints(p - lo)), ("Id", text(id)), ("Data", Nbt::Compound(m))]))).collect();
    // Anchor blocks are read relative to the paste point, but positions relative to the lowest corner.
    let entities = entities
        .iter()
        .flat_map(|e| {
            let (id, mut m) = entity(e, -origin, version);
            let made = |id: String, m: Map| compound([("Pos", doubles(e.pos - lo.as_dvec3())), ("Id", text(id)), ("Data", Nbt::Compound(m))]);
            let rider = match m.remove("Passengers") {
                Some(Nbt::List(mut l)) if loose => match l.pop() {
                    Some(Nbt::Compound(mut r)) => {
                        let tags = Nbt::List(vec![text(seat_tag(&e.data))]);
                        m.insert("Tags".into(), tags.clone());
                        r.insert("Tags".into(), tags);
                        Some(made("minecraft:shulker".into(), r))
                    }
                    _ => None,
                },
                Some(l) => {
                    m.insert("Passengers".into(), l);
                    None
                }
                None => None,
            };
            [Some(made(id, m)), rider].into_iter().flatten()
        })
        .collect();
    let short = |v: i32| Nbt::Short(v as u16 as i16);
    let mut out = compound([(
        "Schematic",
        compound([
            ("Version", Nbt::Int(3)),
            ("DataVersion", Nbt::Int(number)),
            ("Metadata", compound([("Name", text(name))])),
            ("Width", short(size.x)),
            ("Height", short(size.y)),
            ("Length", short(size.z)),
            ("Offset", ints(lo - origin)),
            ("Blocks", compound([("Palette", Nbt::Compound(palette)), ("Data", Nbt::ByteArray(ByteArray::new(blocks))), ("BlockEntities", Nbt::List(tiles))])),
            ("Entities", Nbt::List(entities)),
        ]),
    )]);
    if world.has_biomes()
        && let Nbt::Compound(m) = &mut out
        && let Some(Nbt::Compound(m)) = m.get_mut("Schematic")
    {
        let mut names: Vec<&str> = vec![];
        let ids: Vec<i8> = world
            .biome_names()
            .iter()
            .map(|n| {
                let n = biome::name_in(n, version);
                names.iter().position(|o| *o == n).unwrap_or_else(|| {
                    names.push(n);
                    names.len() - 1
                }) as i8
            })
            .collect();
        let layer: Vec<i8> = (lo.z..=hi.z).flat_map(|z| (lo.x..=hi.x).map(move |x| (x, z))).map(|(x, z)| ids[world.biome_index(x, z) as usize]).collect();
        let palette = names.iter().enumerate().map(|(i, n)| (format!("minecraft:{n}"), Nbt::Int(i as i32))).collect();
        m.insert("Biomes".into(), compound([("Palette", Nbt::Compound(palette)), ("Data", Nbt::ByteArray(ByteArray::new(layer.repeat(size.y as usize))))]));
    }
    out
}

fn palette_entry(state: &str) -> Nbt {
    let (name, props) = split(state);
    if props.is_empty() {
        return compound([("Name", text(name))]);
    }
    compound([("Name", text(name)), ("Properties", Nbt::Compound(props.into_iter().map(|(k, v)| (k.to_string(), text(v))).collect()))])
}

#[allow(clippy::too_many_arguments)]
fn litematic(reg: &Registry, whole: &World, name: &str, size: IVec3, origin: IVec3, version: &str, number: i32, fits: &dyn Fn(&Entity) -> bool) -> Nbt {
    let mut regions = Map::new();
    let mut volume = 0i64;
    // One region for each piece, so they can be switched on and off in Litematica as well.
    for (piece, _, _) in whole.pieces() {
        let number = whole.find_piece(&piece).unwrap();
        let world = whole.without(|p| p != number);
        let Some((lo, hi)) = world.bounds() else { continue };
        let size = hi - lo + 1;
        let count = size.as_i64vec3().element_product();
        volume += count;
        let air = "minecraft:air".to_string();
        let mut names: FxHashMap<String, u64> = [(air.clone(), 0)].into_iter().collect();
        let mut order = vec![air];
        let mut id = |state: String| {
            *names.entry(state).or_insert_with_key(|k| {
                order.push(k.clone());
                order.len() as u64 - 1
            })
        };
        let mut index: FxHashMap<StateId, u64> = FxHashMap::default();
        let cells: Vec<u32> = iter_box(lo, hi)
            .map(|p| {
                let s = world.get(p);
                // Litematica skips structure voids, so regions that overlap leave each other alone.
                if s == StateId::AIR && whole.get(p) != StateId::AIR {
                    return id("minecraft:structure_void".into()) as u32;
                }
                *index.entry(s).or_insert_with(|| id(state_in(&reg.format_state(s), version))) as u32
            })
            .collect();
        let bits = (32 - (order.len() as u32 - 1).leading_zeros()).max(2) as usize;
        let mut packed = vec![0u64; (cells.len() * bits).div_ceil(64)];
        for (i, v) in cells.iter().enumerate() {
            let (at, off) = (i * bits / 64, i * bits % 64);
            packed[at] |= (*v as u64) << off;
            if off + bits > 64 {
                packed[at + 1] |= *v as u64 >> (64 - off);
            }
        }
        let tiles = data(&world, lo, hi)
            .filter_map(|(p, v)| {
                let (id, mut m) = block_data(reg, &world, p, v, version)?;
                let q = p - lo;
                m.extend([("id".to_string(), text(id)), ("x".into(), Nbt::Int(q.x)), ("y".into(), Nbt::Int(q.y)), ("z".into(), Nbt::Int(q.z))]);
                Some(Nbt::Compound(m))
            })
            .collect();
        let entities = world
            .entities()
            .filter(|e| fits(e))
            .map(|e| {
                let (id, mut m) = entity(e, -lo, version);
                m.extend([("id".to_string(), text(id)), ("Pos".into(), doubles(e.pos - lo.as_dvec3()))]);
                Nbt::Compound(m)
            })
            .collect();
        regions.insert(
            piece,
            compound([
                ("Position", xyz(lo - origin)),
                ("Size", xyz(size)),
                ("BlockStatePalette", Nbt::List(order.iter().map(|s| palette_entry(s)).collect())),
                ("BlockStates", Nbt::LongArray(LongArray::new(packed.into_iter().map(|v| v as i64).collect()))),
                ("TileEntities", Nbt::List(tiles)),
                ("Entities", Nbt::List(entities)),
                ("PendingBlockTicks", Nbt::List(vec![])),
                ("PendingFluidTicks", Nbt::List(vec![])),
            ]),
        );
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let meta = compound([
        ("Name", text(name)),
        ("Author", text("AIBuilder")),
        ("Description", text("")),
        ("RegionCount", Nbt::Int(regions.len() as i32)),
        ("TimeCreated", Nbt::Long(now)),
        ("TimeModified", Nbt::Long(now)),
        ("TotalBlocks", Nbt::Int(whole.count() as i32)),
        ("TotalVolume", Nbt::Int(volume.min(i32::MAX as i64) as i32)),
        ("EnclosingSize", xyz(size)),
    ]);
    // Items were stored differently before 1.20.5, which is what the older number tells Litematica.
    let format = if versions::exists(Some("1.20.5"), version) { 7 } else { 6 };
    compound([("MinecraftDataVersion", Nbt::Int(number)), ("Version", Nbt::Int(format)), ("SubVersion", Nbt::Int(1)), ("Metadata", meta), ("Regions", Nbt::Compound(regions))])
}
