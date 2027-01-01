//! Reads part of a world that was saved by the game. Nothing in its folder is ever written to.
use crate::import::{Imported, Reader, int, list, map};
use crate::legacy::{Map, number, string};
use aib_core::{IVec3, Registry, StateId, World, biome};
use anyhow::{Context, Result, bail};
use fastnbt::Value as Nbt;
use flate2::read::{GzDecoder, ZlibDecoder};
use glam::{DVec3, IVec2};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};

/// The widest area that can be brought in, in blocks.
pub const WIDEST: i32 = 400;
/// How far the area reaches from its middle unless told otherwise.
pub const REACH: i32 = 100;
/// Ground kept under the lowest spot of the surface.
const UNDER: i32 = 6;
/// The most one chunk may unpack to, so a damaged or hostile file cannot use up the memory.
const MOST: u64 = 64 << 20;
/// 1.13, which gave blocks the names they have now.
const NAMED: i32 = 1451;
/// 1.16, since when a number is never split over two longs.
const WHOLE: i32 = 2529;
/// Further out than any world reaches.
const EDGE: i32 = 30_000_000;

pub enum Area {
    /// Around the player, or where players start.
    Player { reach: i32 },
    Around { middle: IVec2, reach: i32 },
    /// Two opposite corners, both included.
    Box(IVec2, IVec2),
}

pub struct Saved {
    pub file: Imported,
    /// The world's own name.
    pub name: String,
    /// What the area was measured from, if it was not given.
    pub from: Option<String>,
    /// The area's corners, with the lowest and highest layer that holds anything.
    pub lo: IVec3,
    pub hi: IVec3,
    /// Chunks in the area that the game has not made yet, out of how many.
    pub missing: (usize, usize),
    /// Chunks from before 1.18, whose biomes are not read.
    pub plain: usize,
}

struct Layer {
    y: i32,
    palette: Vec<(String, Option<StateId>)>,
    /// Empty when one block fills the whole section.
    cells: Vec<u16>,
    biomes: Vec<&'static str>,
    biome_cells: Vec<u16>,
}

struct Chunk {
    at: IVec2,
    version: i32,
    layers: Vec<Layer>,
    tiles: Vec<Nbt>,
    entities: Vec<Nbt>,
}

impl Layer {
    fn get(&self, i: usize) -> usize {
        self.cells.get(i).map_or(0, |v| *v as usize)
    }
}

/// Numbers packed into longs, each the same number of bits wide.
fn unpack(longs: &[i64], bits: usize, n: usize, split: bool) -> Option<Vec<u16>> {
    let each = 64 / bits;
    if longs.len() < if split { (n * bits).div_ceil(64) } else { n.div_ceil(each) } {
        return None;
    }
    let mask = (1u64 << bits) - 1;
    let one = |i: usize| {
        let (a, off) = if split { (i * bits / 64, i * bits % 64) } else { (i / each, i % each * bits) };
        let mut v = longs[a] as u64 >> off;
        if off + bits > 64 {
            v |= (longs[a + 1] as u64) << (64 - off);
        }
        (v & mask) as u16
    };
    Some((0..n).map(one).collect())
}

fn bits(n: usize) -> usize {
    (usize::BITS - (n.max(1) - 1).leading_zeros()) as usize
}

fn longs(v: Option<&Nbt>) -> &[i64] {
    if let Some(Nbt::LongArray(a)) = v { a } else { &[] }
}

fn triple(v: Option<&Nbt>) -> Option<DVec3> {
    let v: Vec<f64> = match v? {
        Nbt::List(l) => l.iter().filter_map(number).collect(),
        Nbt::IntArray(a) => a.iter().map(|n| *n as f64).collect(),
        _ => return None,
    };
    if let [x, y, z] = v[..] { Some(DVec3::new(x, y, z)).filter(|p| p.is_finite() && p.abs().max_element() < EDGE as f64) } else { None }
}

fn compound(bytes: &[u8]) -> Result<Map> {
    let Nbt::Compound(m) = fastnbt::from_bytes(bytes)? else { bail!("not a list of fields") };
    Ok(m)
}

/// One chunk's data out of a region file, or `None` if the file has no such chunk.
fn raw(file: &[u8], at: IVec2, folder: &Path) -> Result<Option<Map>> {
    let slot = ((at.y & 31) * 32 + (at.x & 31)) as usize * 4;
    let Some(place) = file.get(slot..slot + 4) else { return Ok(None) };
    let from = u32::from_be_bytes([0, place[0], place[1], place[2]]) as usize * 4096;
    if from == 0 {
        return Ok(None);
    }
    let head = file.get(from..from + 5).context("the file ends early")?;
    let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
    let outside;
    // Chunks too large for a region file are kept beside it.
    let data = if head[4] & 128 != 0 {
        outside = std::fs::read(folder.join(format!("c.{}.{}.mcc", at.x, at.y)))?;
        &outside[..]
    } else {
        len.checked_sub(1).and_then(|n| file.get(from + 5..(from + 5).checked_add(n)?)).context("the file ends early")?
    };
    let mut out = vec![];
    match head[4] & 127 {
        1 => GzDecoder::new(data).take(MOST).read_to_end(&mut out)?,
        2 => ZlibDecoder::new(data).take(MOST).read_to_end(&mut out)?,
        3 => data.take(MOST).read_to_end(&mut out)?,
        4 => bail!("it is packed with LZ4. Set region-file-compression to deflate, and let the game save the world again"),
        n => bail!("it is packed in an unknown way ({n})"),
    };
    compound(&out).map(Some)
}

/// A file of 32x32 chunks, or `None` if it does not exist.
fn region(folder: &Path, x: i32, z: i32) -> Result<Option<Vec<u8>>> {
    let path = folder.join(format!("r.{x}.{z}.mca"));
    match std::fs::read(&path) {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

impl Reader<'_> {
    fn chunk(&self, at: IVec2, root: Map) -> Result<Option<Chunk>> {
        let version = int(&root, "DataVersion").unwrap_or(0);
        if version < NAMED {
            bail!("this world was last saved by a version before Minecraft 1.13, which stored blocks differently. Copy it, open the copy in a current version with \"Optimize World\", and import that");
        }
        // Until 1.18 everything was one level deeper.
        let old = map(root.get("Level"));
        let m = old.unwrap_or(&root);
        let status = string(m.get("status").or(m.get("Status"))).unwrap_or("full").trim_start_matches("minecraft:");
        // The others still lack their trees, or even their ground.
        if !["full", "fullchunk", "postprocessed"].contains(&status) {
            return Ok(None);
        }
        let mut layers = vec![];
        for s in list(m.get("sections").or(m.get("Sections"))) {
            let Some(s) = map(Some(s)) else { continue };
            let Some(y) = int(s, "Y").filter(|y| (-128..128).contains(y)) else { continue };
            let blocks = map(s.get("block_states"));
            let (palette, data) = match blocks {
                Some(b) => (b.get("palette"), b.get("data")),
                None => (s.get("Palette"), s.get("BlockStates")),
            };
            let names = list(palette);
            if names.is_empty() {
                continue;
            }
            if names.len() > 4096 {
                bail!("damaged palette");
            }
            let palette: Vec<(String, Option<StateId>)> = names
                .iter()
                .map(|e| {
                    // Since 26.4 a block in its usual state is only a name, wrapped in a nameless field when others in the list are not.
                    let plain = string(Some(e));
                    let e = map(Some(e));
                    let of = |a: &str, b: &str| e.and_then(|e| e.get(a).or(e.get(b)));
                    let id = plain.or(string(of("id", "Name"))).or(string(of("", ""))).unwrap_or("?").to_string();
                    let props: Vec<String> = map(of("properties", "Properties")).into_iter().flatten().filter_map(|(k, v)| Some(format!("{k}={}", string(Some(v))?))).collect();
                    let s = self.state(&format!("{id}[{}]", props.join(","))).map(|s| if self.reg.info(s).air { StateId::AIR } else { s });
                    (id, s)
                })
                .collect();
            let cells = if palette.len() == 1 { vec![] } else { unpack(longs(data), bits(palette.len()).max(4), 4096, version < WHOLE).context("damaged block data")? };
            if cells.iter().any(|c| *c as usize >= palette.len()) {
                bail!("damaged block data");
            }
            let b = map(s.get("biomes"));
            let biomes: Vec<&str> = list(b.and_then(|b| b.get("palette"))).iter().map(|n| string(Some(n)).and_then(|n| biome::find(n).ok()).unwrap_or(biome::PLAINS)).collect();
            let mut biome_cells = vec![];
            if (2..=4096).contains(&biomes.len()) {
                let (data, wide) = (longs(b.and_then(|b| b.get("data"))), bits(biomes.len()));
                // One for every block since 26.4, and for every 4-block cube before.
                let n = if data.len() >= 4096usize.div_ceil(64 / wide) { 4096 } else { 64 };
                biome_cells = unpack(data, wide, n, false).context("damaged biomes")?;
            }
            layers.push(Layer { y, palette, cells, biomes, biome_cells });
        }
        let all = |a: &str, b: &str| list(m.get(a).or(m.get(b))).to_vec();
        Ok(Some(Chunk { at, version, layers, tiles: all("block_entities", "TileEntities"), entities: all("entities", "Entities") }))
    }

    /// The highest full block of each column that is not part of a tree.
    fn surface(&self, c: &Chunk) -> [Option<i32>; 256] {
        let mut top = [None; 256];
        for l in &c.layers {
            let ground: Vec<bool> = l
                .palette
                .iter()
                .map(|(_, s)| s.is_some_and(|s| { let n = self.reg.block(s).short(); self.reg.info(s).full_cube && !n.ends_with("_leaves") && !n.ends_with("_log") }))
                .collect();
            if !ground.contains(&true) {
                continue;
            }
            for i in (0..4096).filter(|i| ground[l.get(*i)]) {
                let t = &mut top[i & 255];
                *t = (*t).max(Some(l.y * 16 + (i >> 8) as i32));
            }
        }
        top
    }
}

/// The world's folder, for a path to it or to its level.dat.
pub fn folder(path: &Path) -> Option<PathBuf> {
    let dir = if path.file_name().is_some_and(|n| n.eq_ignore_ascii_case("level.dat")) { path.parent()? } else { path };
    dir.join("level.dat").is_file().then(|| dir.into())
}

fn dat(path: &Path) -> Result<Map> {
    let mut out = vec![];
    GzDecoder::new(&std::fs::read(path)?[..]).take(MOST).read_to_end(&mut out)?;
    compound(&out)
}

/// Where a player stands, if that is in the overworld.
fn stands(m: &Map) -> Option<DVec3> {
    let here = match m.get("Dimension") {
        Some(Nbt::String(s)) => s == "minecraft:overworld",
        Some(n) => number(n) == Some(0.0),
        None => true,
    };
    triple(m.get("Pos")).filter(|_| here)
}

/// The player's position or the world's starting point, and which of the two it is.
fn middle(dir: &Path, data: &Map) -> Result<(DVec3, &'static str)> {
    if let Some(p) = map(data.get("Player")).and_then(stands) {
        return Ok((p, "the player's position"));
    }
    // Newer worlds and servers keep players in files of their own. The one saved last was playing.
    let files = ["players/data", "playerdata"].iter().filter_map(|d| std::fs::read_dir(dir.join(d)).ok()).flatten().flatten();
    let last = files.filter(|f| f.path().extension().is_some_and(|e| e == "dat")).max_by_key(|f| f.metadata().and_then(|m| m.modified()).ok());
    if let Some(p) = last.and_then(|f| dat(&f.path()).ok()).as_ref().and_then(stands) {
        return Ok((p, "the player's position"));
    }
    let old = || Some(DVec3::new(int(data, "SpawnX")? as f64, int(data, "SpawnY")? as f64, int(data, "SpawnZ")? as f64));
    let p = map(data.get("spawn")).and_then(|s| triple(s.get("pos"))).or_else(old).context("the world does not say where players start; give `center`")?;
    Ok((p, "the world's starting point"))
}

/// The blocks that have files, as text.
fn explored(land: &Path) -> String {
    let spots: Vec<IVec2> = std::fs::read_dir(land)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| {
            let name = f.file_name().into_string().ok()?;
            let mut n = name.strip_prefix("r.")?.strip_suffix(".mca")?.split('.').map(|n| n.parse::<i32>().ok().filter(|n| n.abs() < EDGE / 512));
            Some(IVec2::new(n.next()??, n.next()??))
        })
        .collect();
    match spots.iter().copied().reduce(IVec2::min).zip(spots.iter().copied().reduce(IVec2::max)) {
        Some((lo, hi)) => format!("The explored part lies within x {} to {} and z {} to {}", lo.x * 512, hi.x * 512 + 511, lo.y * 512, hi.y * 512 + 511),
        None => "The world has no explored part".into(),
    }
}

/// Reads an area of the overworld, at its own coordinates. Without `lowest`, it ends a little under the surface.
pub fn read(reg: &Registry, dir: &Path, area: &Area, lowest: Option<i32>) -> Result<Saved> {
    let level = dat(&dir.join("level.dat")).context("the world's level.dat cannot be read")?;
    let data = map(level.get("Data")).unwrap_or(&level);
    let name = string(data.get("LevelName")).unwrap_or("world").to_string();
    let mut from = None;
    let around = |m: IVec2, reach: i32| (m.saturating_sub(IVec2::splat(reach)), m.saturating_add(IVec2::splat(reach)));
    let (a, b) = match *area {
        Area::Box(a, b) => (a.min(b), a.max(b)),
        Area::Around { middle, reach } => around(middle, reach),
        Area::Player { reach } => {
            let (p, what) = middle(dir, data)?;
            let p = p.floor().as_ivec3();
            from = Some(format!("{what} ({}, {}, {})", p.x, p.y, p.z));
            around(IVec2::new(p.x, p.z), reach)
        }
    };
    if a.min_element() < -EDGE || b.max_element() > EDGE || a.cmpgt(b).any() {
        bail!("that area is outside the world");
    }
    let size = b - a + 1;
    if size.max_element() > WIDEST {
        bail!("that area is {}x{} blocks, and at most {WIDEST}x{WIDEST} can be brought in at once", size.x, size.y);
    }
    let new = dir.join("dimensions/minecraft/overworld");
    let home = if new.join("region").is_dir() { new } else { dir.to_path_buf() };
    let (land, living) = (home.join("region"), home.join("entities"));
    if !land.is_dir() {
        bail!("this world has no overworld that can be read");
    }

    let mut r = Reader { reg, out: Imported { world: World::default(), skipped: BTreeMap::new() }, version: 0 };
    let (ca, cb): (IVec2, IVec2) = (a >> 4, b >> 4);
    let spots: Vec<IVec2> = (ca.y..=cb.y).flat_map(|z| (ca.x..=cb.x).map(move |x| IVec2::new(x, z))).collect();
    let open = |folder: &Path| -> Result<HashMap<(i32, i32), Vec<u8>>> {
        let mut files = HashMap::new();
        for z in ca.y >> 5..=cb.y >> 5 {
            for x in ca.x >> 5..=cb.x >> 5 {
                if let Some(f) = region(folder, x, z)? {
                    files.insert((x, z), f);
                }
            }
        }
        Ok(files)
    };
    let find = |files: &HashMap<(i32, i32), Vec<u8>>, folder: &Path, at: IVec2| files.get(&(at.x >> 5, at.y >> 5)).map_or(Ok(None), |f| raw(f, at, folder));
    let (lands, livings) = (open(&land)?, open(&living)?);
    let chunks: Vec<Chunk> = spots
        .par_iter()
        .map(|&at| {
            let read = || -> Result<Option<Chunk>> {
                let Some(m) = find(&lands, &land, at)? else { return Ok(None) };
                let Some(mut c) = r.chunk(at, m)? else { return Ok(None) };
                if let Some(m) = find(&livings, &living, at)? {
                    c.entities.extend(list(m.get("Entities")).iter().cloned());
                }
                Ok(Some(c))
            };
            read().with_context(|| format!("the chunk at ({}, {}) cannot be read", at.x * 16, at.y * 16))
        })
        .collect::<Result<Vec<Option<Chunk>>>>()?
        .into_iter()
        .flatten()
        .collect();
    if chunks.is_empty() {
        bail!("nobody has been in that area yet, so the game has not made it. {}", explored(&land));
    }

    let inside = |x: i32, z: i32| (a.x..=b.x).contains(&x) && (a.y..=b.y).contains(&z);
    let tops: Vec<[Option<i32>; 256]> = chunks.par_iter().map(|c| r.surface(c)).collect();
    let ground = chunks.iter().zip(&tops).flat_map(|(c, t)| t.iter().enumerate().filter(|(i, _)| inside(c.at.x * 16 + *i as i32 % 16, c.at.y * 16 + *i as i32 / 16)).filter_map(|(_, y)| *y)).min();
    let low = lowest.or(ground.map(|y| y - UNDER)).unwrap_or(i32::MIN);

    let mut plain = 0;
    let mut biomes: BTreeMap<&str, Vec<(i32, i32)>> = BTreeMap::new();
    for (c, top) in chunks.iter().zip(&tops) {
        r.version = c.version;
        let base = IVec3::new(c.at.x, 0, c.at.y) * 16;
        for l in &c.layers {
            if l.palette.iter().all(|p| p.1 == Some(StateId::AIR)) || l.y * 16 + 15 < low {
                continue;
            }
            let mut unknown = vec![0; l.palette.len()];
            for i in 0..4096 {
                let p = base + IVec3::Y * l.y * 16 + aib_core::world::local_pos(i);
                if p.y < low || !inside(p.x, p.z) {
                    continue;
                }
                let n = l.get(i);
                match l.palette[n].1 {
                    None => unknown[n] += 1,
                    s => r.block(p, s),
                }
            }
            for ((name, _), n) in l.palette.iter().zip(unknown).filter(|(_, n)| *n > 0) {
                r.skip(name.clone(), n);
            }
        }
        for t in &c.tiles {
            let Nbt::Compound(t) = t else { continue };
            if let (Some(x), Some(y), Some(z)) = (int(t, "x"), int(t, "y"), int(t, "z"))
                && IVec2::new(x >> 4, z >> 4) == c.at
                && inside(x, z)
                && y >= low
            {
                r.data(IVec3::new(x, y, z), t.clone());
            }
        }
        let near: Vec<Nbt> = c
            .entities
            .iter()
            .filter(|e| map(Some(e)).and_then(|e| triple(e.get("Pos"))).is_some_and(|p| { let p = p.floor().as_ivec3(); inside(p.x, p.z) && p.y >= low }))
            .cloned()
            .collect();
        r.entities(&near, DVec3::ZERO, false);

        // Caves have biomes of their own, so go by the one at the surface.
        if c.layers.iter().all(|l| l.biomes.is_empty()) {
            plain += 1;
            continue;
        }
        for i in 0..16 {
            let (x, z) = (i % 4 * 4, i / 4 * 4);
            let y = top[(z * 16 + x) as usize].unwrap_or(64);
            let Some(l) = c.layers.iter().filter(|l| !l.biomes.is_empty()).min_by_key(|l| (l.y - (y >> 4)).abs()) else { continue };
            let y = y & 15;
            let cell = if l.biome_cells.len() == 4096 { y * 256 + z * 16 + x } else { (y >> 2) * 16 + z + (x >> 2) };
            let n = l.biome_cells.get(cell as usize).map_or(0, |v| *v as usize);
            biomes.entry(l.biomes.get(n).copied().unwrap_or(biome::PLAINS)).or_default().push((base.x + x, base.z + z));
        }
    }
    for (name, at) in biomes {
        r.out.world.set_biome_at(name, at);
    }
    let (lo, hi) = r.out.world.bounds().context("there are no blocks in that area")?;
    Ok(Saved { file: r.out, name, from, lo: IVec3::new(a.x, lo.y, a.y), hi: IVec3::new(b.x, hi.y, b.y), missing: (spots.len() - chunks.len(), spots.len()), plain })
}

/// Copies what was read into a project's world, biomes included, moved by `shift`.
pub fn place(from: &Saved, into: &mut World, shift: IVec3, piece: &str) -> Result<()> {
    let (lo, _) = from.file.world.bounds().context("there are no blocks in that area")?;
    crate::import::place(&from.file.world, into, lo + shift, Some(piece))?;
    let world = &from.file.world;
    let mut by: BTreeMap<u8, Vec<(i32, i32)>> = BTreeMap::new();
    for ((cx, cz), _) in world.biome_cells() {
        for (x, z) in (0..256).map(|i| (cx * 16 + i % 16, cz * 16 + i / 16)) {
            if (from.lo.x..=from.hi.x).contains(&x) && (from.lo.z..=from.hi.z).contains(&z) {
                by.entry(world.biome_index(x, z)).or_default().push((x + shift.x, z + shift.z));
            }
        }
    }
    for (i, at) in by {
        into.set_biome_at(&world.biome_names()[i as usize], at);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn registry() -> Arc<Registry> {
        let path = PathBuf::from(std::env::var("LOCALAPPDATA").unwrap()).join("AIBuilder/26.4.1/blocks.json");
        Arc::new(Registry::load(&path).unwrap())
    }

    /// A folder that is removed again, also when a test fails.
    struct Temp(PathBuf);
    impl Temp {
        fn new(name: &str) -> Temp {
            let dir = std::env::temp_dir().join(format!("aib-save-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            Temp(dir)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn worlds_survive_a_round_trip() {
        let reg = registry();
        let code = r#"fill(-20,60,-20,40,64,30, mix{stone=3,dirt=1,andesite=1}) fill(-20,65,-20,40,65,30,"grass_block") biome("savanna", {x=0,z=0,r=9})
            fill(0,66,0,4,70,5,"oak_stairs[facing=west,half=top]") set(6,66,0,"oak_sign",{text={"Hello"}}) set(3,63,3,"cave_air")
            painting(8,67,7,"north","backyard") fill(8,66,8,12,70,8,"bricks") armor_stand(-4,66,-4,{arms=true,head="iron_helmet"})"#;
        let w = crate::run(&reg, &World::default(), &crate::Setup::default(), code, true, std::time::Duration::from_secs(5)).unwrap().world;
        let dir = Temp::new("trip");
        let o = crate::level::Options { ground: None, spawn: Some(IVec3::new(5, 66, 6)) };
        crate::level::write(&reg, &w, "Trip", &dir.0, &o).unwrap();
        assert_eq!(folder(&dir.0.join("level.dat")), Some(dir.0.clone()));

        let s = read(&reg, &dir.0, &Area::Box(IVec2::new(50, 40), IVec2::new(-30, -30)), None).unwrap();
        assert!(s.file.skipped.is_empty(), "{:?}", s.file.skipped);
        assert_eq!((s.name.as_str(), s.plain, s.from.is_none()), ("Trip", 0, true));
        let mut back = World::default();
        place(&s, &mut back, IVec3::ZERO, "world").unwrap();
        for p in aib_core::world::iter_box(IVec3::new(-25, 60, -25), IVec3::new(45, 72, 35)) {
            let was = Some(w.get(p)).filter(|s| !reg.info(*s).air).unwrap_or(StateId::AIR);
            assert_eq!(reg.format_state(back.get(p)), reg.format_state(was), "{p}");
            assert_eq!(back.block_entity(p), w.block_entity(p), "{p}");
            if w.get(p) != StateId::AIR {
                assert_eq!(back.biome_at(p.x, p.z), w.biome_at(p.x, p.z), "{p}");
            }
        }
        let kinds = |w: &World| { let mut v: Vec<_> = w.entities().map(|e| (e.kind.clone(), (e.pos * 1000.0).round().as_i64vec3().to_array())).collect(); v.sort(); v };
        assert_eq!(kinds(&back), kinds(&w));
        assert!(back.pieces().iter().all(|p| p.0 == "world"));

        // Only what was asked for, around where players start, and moved elsewhere.
        let s = read(&reg, &dir.0, &Area::Player { reach: 3 }, Some(65)).unwrap();
        assert!(s.from.as_ref().unwrap().contains("starting point (5, 66, 6)"), "{:?}", s.from);
        assert_eq!((s.lo, s.hi), (IVec3::new(2, 65, 3), IVec3::new(8, 70, 9)));
        let mut moved = World::default();
        place(&s, &mut moved, IVec3::new(1, 2, 3), "world").unwrap();
        assert_eq!(moved.bounds().unwrap().0, IVec3::new(3, 67, 6));
        assert_eq!(moved.get(IVec3::new(4, 69, 8)), w.get(IVec3::new(3, 67, 5)));

        let fails = |a: Area| format!("{:#}", read(&reg, &dir.0, &a, None).err().unwrap());
        assert!(fails(Area::Around { middle: IVec2::new(5000, 0), reach: 20 }).contains("nobody has been"));
        assert!(fails(Area::Around { middle: IVec2::ZERO, reach: 900 }).contains("at most"));
        assert!(fails(Area::Around { middle: IVec2::ZERO, reach: -5 }).contains("outside"));
        assert!(fails(Area::Around { middle: IVec2::MAX, reach: i32::MAX }).contains("outside"));

        // Damage gives a message, or blocks that are wrong, but never a crash.
        let file = dir.0.join("dimensions/minecraft/overworld/region/r.0.0.mca");
        let good = std::fs::read(&file).unwrap();
        for i in 0..60 {
            let mut bad = good.clone();
            if i % 2 == 0 { bad.truncate(good.len() * i / 60) } else { bad.iter_mut().skip(i * 7).step_by(97 + i).for_each(|b| *b = b.wrapping_mul(31) ^ 0x5a) }
            std::fs::write(&file, bad).unwrap();
            read(&reg, &dir.0, &Area::Player { reach: 30 }, None).ok();
        }
    }

    #[test]
    fn reads_how_older_versions_packed_numbers() {
        // Five bits each: twelve fit in a long, and the thirteenth is split in the older form.
        let values: Vec<u16> = (0..64).map(|i| i * 7 % 32).collect();
        let (mut split, mut whole) = (vec![0u64; 5], vec![0u64; 6]);
        for (i, v) in values.iter().enumerate() {
            let (a, off) = (i * 5 / 64, i * 5 % 64);
            split[a] |= (*v as u64) << off;
            if off > 59 {
                split[a + 1] |= *v as u64 >> (64 - off);
            }
            whole[i / 12] |= (*v as u64) << (i % 12 * 5);
        }
        let signed = |v: Vec<u64>| v.into_iter().map(|v| v as i64).collect::<Vec<_>>();
        let (split, whole) = (signed(split), signed(whole));
        assert_eq!(unpack(&split, 5, 64, true).unwrap(), values);
        assert_eq!(unpack(&whole, 5, 64, false).unwrap(), values);
        assert!(unpack(&split[..4], 5, 64, true).is_none() && unpack(&whole[..5], 5, 64, false).is_none());
    }

    #[test]
    fn reads_blocks_stored_as_plain_names() {
        let reg = registry();
        let r = Reader { reg: &reg, out: Imported { world: World::default(), skipped: BTreeMap::new() }, version: 0 };
        let of = |v: Vec<(&str, Nbt)>| Nbt::Compound(v.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
        let text = |s: &str| Nbt::String(s.into());
        let section = |y: i8, palette: Vec<Nbt>, longs: usize| {
            let data = Nbt::LongArray(fastnbt::LongArray::new(vec![0x10; longs]));
            of(vec![("Y", Nbt::Byte(y)), ("block_states", of(vec![("palette", Nbt::List(palette)), ("data", data)]))])
        };
        let log = of(vec![("id", text("minecraft:oak_log")), ("properties", of(vec![("axis", text("x"))]))]);
        let sections = vec![section(0, vec![text("minecraft:stone"), text("minecraft:dirt")], 256), section(1, vec![of(vec![("", text("minecraft:granite"))]), log], 256)];
        let Nbt::Compound(m) = of(vec![("DataVersion", Nbt::Int(5141)), ("status", text("minecraft:full")), ("sections", Nbt::List(sections))]) else { panic!() };
        let c = r.chunk(IVec2::ZERO, m).unwrap().unwrap();
        let names: Vec<Vec<String>> = c.layers.iter().map(|l| l.palette.iter().map(|p| reg.format_state(p.1.unwrap())).collect()).collect();
        assert!(names[0][0].ends_with("stone") && names[0][1].ends_with("dirt") && names[1][0].ends_with("granite") && names[1][1].contains("axis=x"), "{names:?}");
    }

    #[test]
    fn reads_chunks_of_older_versions() {
        let reg = registry();
        let r = Reader { reg: &reg, out: Imported { world: World::default(), skipped: BTreeMap::new() }, version: 0 };
        let of = |v: Vec<(&str, Nbt)>| Nbt::Compound(v.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
        let text = |s: &str| Nbt::String(s.into());
        let section = || of(vec![("Y", Nbt::Byte(4)), ("Palette", Nbt::List(vec![of(vec![("Name", text("minecraft:grass_path"))])]))]);
        let chunk = |version: i32, status: &str| {
            let level = of(vec![("Status", text(status)), ("Sections", Nbt::List(vec![section()]))]);
            let Nbt::Compound(m) = of(vec![("DataVersion", Nbt::Int(version)), ("Level", level)]) else { panic!() };
            r.chunk(IVec2::ZERO, m)
        };
        let c = chunk(1976, "postprocessed").unwrap().unwrap();
        assert_eq!(reg.block(c.layers[0].palette[0].1.unwrap()).short(), "dirt_path");
        assert!(chunk(2586, "features").unwrap().is_none());
        assert!(format!("{:#}", chunk(1343, "full").err().unwrap()).contains("Optimize World"));
    }
}
