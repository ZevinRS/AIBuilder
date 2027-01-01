//! Reads .schem (versions 1 to 3) and .litematic files.
use crate::legacy::{Map, modernise, number, split, string};
use aib_core::{Dir, Entity, IVec3, Registry, StateId, World, biome, entity};
use anyhow::{Context, Result, bail};
use fastnbt::Value as Nbt;
use flate2::read::GzDecoder;
use glam::DVec3;
use std::collections::BTreeMap;
use std::io::Read;

/// Blocks a file may hold, so a damaged or hostile one cannot use up the computer's memory.
const MOST: i64 = 1_000_000_000;

pub struct Imported {
    /// Pieces hold one region each when a file has several.
    pub world: World,
    /// Things that could not be read, with how many.
    pub skipped: BTreeMap<String, usize>,
}

pub(crate) struct Reader<'a> {
    pub reg: &'a Registry,
    pub out: Imported,
    pub version: i32,
}

pub(crate) fn map(v: Option<&Nbt>) -> Option<&Map> {
    if let Some(Nbt::Compound(m)) = v { Some(m) } else { None }
}

pub(crate) fn list(v: Option<&Nbt>) -> &[Nbt] {
    if let Some(Nbt::List(l)) = v { l } else { &[] }
}

pub(crate) fn int(m: &Map, k: &str) -> Option<i32> {
    m.get(k).and_then(number).map(|n| n as i32)
}

fn xyz(v: Option<&Nbt>) -> Option<IVec3> {
    let m = map(v)?;
    Some(IVec3::new(int(m, "x")?, int(m, "y")?, int(m, "z")?))
}

fn triple(v: Option<&Nbt>) -> Option<IVec3> {
    if let Some(Nbt::IntArray(a)) = v && let [x, y, z] = a[..] { Some(IVec3::new(x, y, z)) } else { None }
}

fn volume(size: IVec3) -> Result<usize> {
    let v = size.as_i64vec3();
    if size.min_element() < 1 || size.max_element() > 65535 || v.element_product() > MOST {
        bail!("the file says it is {}x{}x{}, which cannot be read", size.x, size.y, size.z);
    }
    Ok(v.element_product() as usize)
}

fn cell(i: usize, size: IVec3) -> IVec3 {
    let (x, z) = (size.x as usize, size.z as usize);
    IVec3::new((i % x) as i32, (i / (x * z)) as i32, (i / x % z) as i32)
}

impl Reader<'_> {
    pub fn skip(&mut self, what: String, n: usize) {
        *self.out.skipped.entry(what).or_insert(0) += n;
    }

    /// The closest current state, or `None` for a block that is not known.
    pub fn state(&self, name: &str) -> Option<StateId> {
        let (id, props) = split(name);
        let short = id.trim_start_matches("minecraft:");
        let level = props.iter().find(|p| p.0 == "level").map(|p| p.1);
        let new = match short {
            "sign" => "oak_sign",
            "wall_sign" => "oak_wall_sign",
            "grass_path" => "dirt_path",
            "grass" => "short_grass",
            "chain" => "iron_chain",
            "cauldron" if level.is_some_and(|l| l != "0") => "water_cauldron",
            s => s,
        };
        let mut s = self.reg.find(new).or_else(|| self.reg.find(&format!("minecraft:{new}")))?.default;
        for (k, v) in props {
            let v = match v {
                "true" if new.ends_with("_wall") && k != "up" && k != "waterlogged" => "low",
                "false" if new.ends_with("_wall") && k != "up" && k != "waterlogged" => "none",
                v => v,
            };
            s = self.reg.with(s, k, v).unwrap_or(s);
        }
        Some(s)
    }

    pub fn block(&mut self, p: IVec3, s: Option<StateId>) {
        if let Some(s) = s.filter(|s| *s != StateId::AIR) {
            self.out.world.set(p, s);
        }
    }

    pub fn data(&mut self, p: IVec3, mut m: Map) {
        m.retain(|k, _| !matches!(k.as_str(), "x" | "y" | "z" | "id" | "Id" | "Pos" | "keepPacked"));
        if !m.is_empty() && self.reg.block(self.out.world.get(p)).block_entity.is_some() {
            self.out.world.set_block_entity(p, Some(Nbt::Compound(modernise(m, self.version))));
        }
    }

    fn entity(&mut self, id: &str, pos: DVec3, mut m: Map) {
        let kind = id.trim_start_matches("minecraft:").to_string();
        // Collision made by this app rides something invisible.
        let riders = m.remove("Passengers");
        for r in list(riders.as_ref()) {
            if let Nbt::Compound(r) = r
                && let Some(id) = string(r.get("id"))
            {
                self.entity(id, pos, r.clone());
            }
        }
        // Files for FastAsyncWorldEdit list each seat just before the shulker meant for it.
        let ours = matches!(m.get("Tags"), Some(Nbt::List(l)) if l.iter().any(|t| matches!(t, Nbt::String(t) if t.starts_with("aib_seat_"))));
        if kind == "interaction" && (riders.is_some() || ours) {
            return;
        }
        if ours {
            m.remove("Tags");
        }
        if !["cushion", "painting", "item_frame", "glow_item_frame", "armor_stand", "block_display", "item_display", "text_display", "shulker"].contains(&&*kind) || !pos.is_finite() {
            return self.skip(format!("{kind} (entity)"), 1);
        }
        m.retain(|k, _| !matches!(k.as_str(), "id" | "Id" | "Pos" | "UUID" | "UUIDMost" | "UUIDLeast" | "Motion" | "OnGround" | "TileX" | "TileY" | "TileZ" | "block_pos" | "WorldUUIDMost" | "WorldUUIDLeast"));
        let mut m = modernise(m, self.version);
        let mut e = Entity { piece: 0, kind, pos, data: Nbt::Compound(Map::new()) };
        // Files disagree about where these are measured from, so work the anchor out from the position.
        let anchor = match e.kind.as_str() {
            "painting" => {
                let facing = m.get("facing").or(m.get("Facing")).and_then(number).unwrap_or(0.0) as usize % 4;
                let Some([w, h]) = string(m.get("variant")).and_then(|n| entity::painting(n.trim_start_matches("minecraft:"))) else {
                    return self.skip("painting with an unknown picture (entity)".into(), 1);
                };
                let left = [Dir::East, Dir::South, Dir::West, Dir::North][facing].offset().as_dvec3();
                let half = |n: i32| if n % 2 == 0 { 0.5 } else { 0.0 };
                Some((pos - left * half(w) - DVec3::Y * half(h)).floor().as_ivec3())
            }
            "cushion" | "item_frame" | "glow_item_frame" => Some(e.cell()),
            _ => None,
        };
        if let Some(a) = anchor {
            m.insert("block_pos".into(), Nbt::IntArray(fastnbt::IntArray::new(a.to_array().to_vec())));
        }
        e.data = Nbt::Compound(m);
        self.out.world.add_entity(e);
    }

    pub fn entities(&mut self, l: &[Nbt], base: DVec3, nested: bool) {
        for e in l {
            let Nbt::Compound(e) = e else { continue };
            let pos: Vec<f64> = list(e.get("Pos")).iter().filter_map(number).collect();
            let (Some(id), &[x, y, z]) = (string(e.get("Id").or(e.get("id"))), &pos[..]) else { continue };
            let m = if nested { map(e.get("Data")).cloned().unwrap_or_default() } else { e.clone() };
            self.entity(id, base + DVec3::new(x, y, z), m);
        }
    }

    fn schem(&mut self, m: &Map) -> Result<()> {
        let v3 = int(m, "Version") == Some(3);
        let side = |k| int(m, k).map(|v| v as i16 as u16 as i32).with_context(|| format!("the file has no {k}"));
        let size = IVec3::new(side("Width")?, side("Height")?, side("Length")?);
        let n = volume(size)?;
        let blocks = if v3 { map(m.get("Blocks")).context("the file has no blocks")? } else { m };
        let palette = map(blocks.get("Palette")).context("the file has no palette")?;
        let mut states: BTreeMap<u32, (&str, Option<StateId>)> = BTreeMap::new();
        for (name, i) in palette {
            states.insert(number(i).context("damaged palette")? as u32, (name, self.state(name)));
        }
        let Some(Nbt::ByteArray(bytes)) = blocks.get(if v3 { "Data" } else { "BlockData" }) else { bail!("the file has no blocks") };
        let mut bytes = bytes.iter().map(|b| *b as u8);
        let mut unknown: BTreeMap<&str, usize> = BTreeMap::new();
        for i in 0..n {
            let (mut v, mut shift) = (0u32, 0);
            loop {
                let b = bytes.next().context("the file ends early")?;
                v |= (b as u32 & 127) << shift;
                shift += 7;
                if b < 128 {
                    break;
                }
                if shift > 28 {
                    bail!("damaged block data");
                }
            }
            let (name, s) = states.get(&v).context("damaged block data")?;
            if s.is_none() {
                *unknown.entry(name).or_insert(0) += 1;
            }
            if s.is_none_or(|s| self.reg.block(s).short() != "structure_void") {
                self.block(cell(i, size), *s);
            }
        }
        unknown.into_iter().for_each(|(k, n)| self.skip(split(k).0.into(), n));
        for t in list(blocks.get("BlockEntities").or(blocks.get("TileEntities"))) {
            if let Nbt::Compound(t) = t
                && let Some(p) = triple(t.get("Pos"))
            {
                self.data(p, if v3 { map(t.get("Data")).cloned().unwrap_or_default() } else { t.clone() });
            }
        }
        // Before version 3, entities were measured from where the build was copied.
        let base = if v3 { IVec3::ZERO } else { -triple(m.get("Offset")).unwrap_or_default() };
        self.entities(list(m.get("Entities")), base.as_dvec3(), v3);
        // The lowest layer stands for the whole height.
        let (names, ids) = if v3 { let b = map(m.get("Biomes")); (b.and_then(|b| map(b.get("Palette"))), b.and_then(|b| b.get("Data"))) } else { (map(m.get("BiomePalette")), m.get("BiomeData")) };
        if let (Some(names), Some(Nbt::ByteArray(ids))) = (names, ids)
            && names.len() < 128
        {
            for (name, id) in names {
                let Ok(name) = biome::find(name) else { continue };
                let at: Vec<(i32, i32)> = ids.iter().take((size.x * size.z) as usize).enumerate().filter(|(_, b)| number(id) == Some(**b as f64)).map(|(i, _)| (i as i32 % size.x, i as i32 / size.x)).collect();
                if name != biome::PLAINS && !at.is_empty() {
                    self.out.world.set_biome_at(name, at);
                }
            }
        }
        Ok(())
    }

    fn litematic(&mut self, m: &Map) -> Result<()> {
        let regions = map(m.get("Regions")).context("the file has no regions")?;
        let mut names: Vec<&String> = regions.keys().collect();
        names.sort();
        for name in names {
            let r = map(regions.get(name)).context("damaged region")?;
            let (at, span) = (xyz(r.get("Position")).context("damaged region")?, xyz(r.get("Size")).context("damaged region")?);
            let size = span.abs();
            let n = volume(size)?;
            // A negative size runs back from the position.
            let lo = at + (span + 1).min(IVec3::ZERO);
            if regions.len() > 1 {
                self.out.world.piece = self.out.world.add_piece(name).unwrap_or(0);
            }
            let states: Vec<(String, Option<StateId>)> = list(r.get("BlockStatePalette"))
                .iter()
                .map(|e| {
                    let e = map(Some(e));
                    let id = e.and_then(|e| string(e.get("Name"))).unwrap_or("?").to_string();
                    let props: Vec<String> = e.and_then(|e| map(e.get("Properties"))).into_iter().flatten().filter_map(|(k, v)| Some(format!("{k}={}", string(Some(v))?))).collect();
                    let s = self.state(&format!("{id}[{}]", props.join(",")));
                    (id, s)
                })
                .collect();
            let Some(Nbt::LongArray(longs)) = r.get("BlockStates") else { bail!("a region has no blocks") };
            let bits = (32 - (states.len().max(1) as u32 - 1).leading_zeros()).max(2) as usize;
            if longs.len() < (n * bits).div_ceil(64) {
                bail!("the file ends early");
            }
            let mut unknown = vec![0; states.len()];
            for i in 0..n {
                let (a, off) = (i * bits / 64, i * bits % 64);
                let mut v = longs[a] as u64 >> off;
                if off + bits > 64 {
                    v |= (longs[a + 1] as u64) << (64 - off);
                }
                let v = (v & ((1 << bits) - 1)) as usize;
                let (_, s) = states.get(v).context("damaged block data")?;
                match s {
                    None => unknown[v] += 1,
                    Some(s) if self.reg.block(*s).short() == "structure_void" => {}
                    s => self.block(lo + cell(i, size), *s),
                }
            }
            states.into_iter().zip(unknown).filter(|(_, n)| *n > 0).for_each(|((k, _), n)| self.skip(k, n));
            for t in list(r.get("TileEntities")) {
                if let Some(p) = xyz(Some(t)) {
                    self.data(lo + p, map(Some(t)).cloned().unwrap_or_default());
                }
            }
            self.entities(list(r.get("Entities")), at.as_dvec3(), false);
        }
        self.out.world.piece = 0;
        Ok(())
    }
}

pub fn read(reg: &Registry, bytes: &[u8]) -> Result<Imported> {
    let mut raw = vec![];
    GzDecoder::new(bytes).take(4 << 30).read_to_end(&mut raw).context("this is not a schematic file")?;
    let Nbt::Compound(root) = fastnbt::from_bytes(&raw).context("this is not a schematic file")? else { bail!("this is not a schematic file") };
    let mut r = Reader { reg, out: Imported { world: World::default(), skipped: BTreeMap::new() }, version: 0 };
    let m = map(root.get("Schematic")).unwrap_or(&root);
    r.version = int(m, "DataVersion").or(int(m, "MinecraftDataVersion")).unwrap_or(1343);
    if m.contains_key("Regions") {
        r.litematic(m)?;
    } else if m.contains_key("Materials") {
        bail!("this is an old .schematic file from before Minecraft 1.13. Open it in WorldEdit on a current version and save it again as .schem");
    } else {
        r.schem(m)?;
    }
    Ok(r.out)
}

/// Copies an imported build into another world, with its lowest corner at `at`.
/// Air is not copied. Everything goes in `piece`, unless the file has pieces of its own.
pub fn place(from: &World, into: &mut World, at: IVec3, piece: Option<&str>) -> Result<usize> {
    let Some((lo, _)) = from.bounds() else { bail!("the file has no blocks this app knows") };
    let shift = at - lo;
    let several = from.pieces().len() > 1;
    let mut numbers = vec![];
    for n in from.piece_names() {
        let name = if several && n != aib_core::world::MAIN { n } else { piece.unwrap_or(aib_core::world::MAIN) };
        numbers.push(into.add_piece(name).with_context(|| format!("\"{name}\" cannot be a piece name; use 1 to 40 characters"))?);
    }
    let before = into.piece;
    for (key, s) in from.sections() {
        for i in (0..4096).filter(|&i| s.get(i) != StateId::AIR) {
            let p = key * 16 + aib_core::world::local_pos(i) + shift;
            into.piece = numbers[s.piece(i) as usize];
            into.set(p, s.get(i));
            into.set_block_entity(p, s.block_entities.get(&(i as u16)).map(|v| (**v).clone()));
        }
        for e in &s.entities {
            let mut e = (**e).clone();
            into.piece = numbers[e.piece as usize];
            e.pos += shift.as_dvec3();
            if let Nbt::Compound(m) = &mut e.data
                && let Some(p) = triple(m.get("block_pos"))
            {
                m.insert("block_pos".into(), Nbt::IntArray(fastnbt::IntArray::new((p + shift).to_array().to_vec())));
            }
            into.add_entity(e);
        }
    }
    into.piece = before;
    Ok(from.count())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::{Format, write};
    use std::sync::Arc;

    #[test]
    fn builds_survive_a_round_trip() {
        let path = std::path::PathBuf::from(std::env::var("LOCALAPPDATA").unwrap()).join("AIBuilder/26.4.1/blocks.json");
        let reg = Arc::new(Registry::load(&path).unwrap());
        let code = r#"piece("island", function() fill(-9,-2,-9,9,0,9, mix{grass_block=3,dirt=1,coarse_dirt=1}) end)
            fill(0,1,0,4,4,5,"oak_stairs[facing=west,half=top]") fill(1,1,1,3,3,4,"air")
            set(6,1,0,"oak_sign",{text={"Hello","\"you\""}}) set(7,1,0,"white_banner",{patterns={{"stripe_top","red"}}})
            painting(0,1,-1,"north","backyard") painting(-1,2,2,"west","pool") item_frame(5,3,3,"east","apple") cushion(2,1,2,"red","west")
            armor_stand(-4,1,-4,{arms=true,head="iron_helmet"}) display{x=-3,y=1,z=3.5,block="dirt",size={1,0.5,1},solid=true}"#;
        let limits = crate::limits::Limits { displays: true, ..Default::default() };
        let w = crate::run(&reg, &World::default(), &crate::Setup { limits: limits.clone(), ..Default::default() }, code, true, std::time::Duration::from_secs(5)).unwrap().world;
        let (lo, hi) = w.bounds().unwrap();
        let origin = IVec3::new(2, 1, 0);
        for (format, version) in [(Format::Schem, None), (Format::Fawe, None), (Format::Litematic, None), (Format::Schem, Some("1.21.4")), (Format::Litematic, Some("1.21.1"))] {
            // Cushions are newer than those releases, so they are left out and reported.
            let f = write(&reg, &w, "test", format, origin, version).unwrap();
            assert_eq!(f.lost.len(), version.is_some() as usize, "{:?}", f.lost);
            // FAWE never finishes reading a file with its fields in some other orders.
            if format != Format::Litematic {
                let mut raw = vec![];
                std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&f.bytes[..]), &mut raw).unwrap();
                let at = |k: &str| {
                    let k = [&(k.len() as u16).to_be_bytes()[..], k.as_bytes()].concat();
                    raw.windows(k.len()).position(|w| w == k).unwrap()
                };
                let order = ["Version", "DataVersion", "Width", "Height", "Length", "Offset", "Blocks", "Palette", "Entities"].map(at);
                assert!(order.is_sorted(), "{order:?}");
            }
            if format != Format::Litematic {
                // What WorldEdit's reader insists on.
                let root: Nbt = fastnbt::from_reader(flate2::read::GzDecoder::new(&f.bytes[..])).unwrap();
                let Nbt::Compound(root) = &root else { panic!() };
                let Nbt::Compound(s) = &root["Schematic"] else { panic!() };
                let Nbt::List(l) = &s["Entities"] else { panic!() };
                let loose = if format == Format::Fawe { w.entities().filter(|e| e.kind == "shulker").count() } else { 0 };
                assert_eq!((l.len(), f.commands.is_empty()), (f.entities + loose, loose == 0));
                assert!(f.commands.iter().all(|c| c.len() < 256), "too long for chat");
                for e in l {
                    let Nbt::Compound(e) = e else { panic!() };
                    let Nbt::Compound(d) = &e["Data"] else { panic!() };
                    assert!(matches!(&d["Rotation"], Nbt::List(r) if matches!(r[..], [Nbt::Float(_), Nbt::Float(_)])), "{e:?}");
                    // Renamed in 26.4; the game shows nothing if this is wrong.
                    if let Some(Nbt::Compound(b)) = d.get("block_state") {
                        assert!(b.contains_key(if version.is_none() { "id" } else { "Name" }), "{b:?}");
                    }
                }
            }
            let r = read(&reg, &f.bytes).unwrap();
            assert!(r.skipped.is_empty(), "{:?}", r.skipped);
            let mut back = World::default();
            place(&r.world, &mut back, lo, None).unwrap();
            for p in aib_core::world::iter_box(lo, hi) {
                assert_eq!(reg.format_state(back.get(p)), reg.format_state(w.get(p)), "{format:?} {p}");
                assert_eq!(back.block_entity(p), w.block_entity(p), "{format:?} {p}");
            }
            let all = |w: &World| {
                let mut v: Vec<(String, [i64; 3], Option<Nbt>, Option<Nbt>)> =
                    w.entities().filter(|e| version.is_none() || e.kind != "cushion").map(|e| (e.kind.clone(), (e.pos * 1000.0).round().as_i64vec3().to_array(), e.field("block_pos").cloned(), e.field("equipment").cloned())).collect();
                v.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
                v
            };
            assert_eq!(all(&back), all(&w), "{format:?}");
            if format == Format::Litematic {
                assert_eq!(back.pieces().iter().map(|p| (&p.0, p.1)).collect::<Vec<_>>(), w.pieces().iter().map(|p| (&p.0, p.1)).collect::<Vec<_>>());
            }
        }
        assert!(read(&reg, b"nonsense").is_err());
    }
}
