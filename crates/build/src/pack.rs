//! Asset packs: parts saved for use in any project. Each asset is a small project file with notes beside it.
use crate::heads::{self, Heads};
use crate::legacy::split;
use crate::project::{Project, replace, valid_name};
use aib_core::{IVec3, Registry, StateId, World};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The function holding a palette's source.
const PALETTE: &str = "palette";
const OLD: &str = ".old";
const PARTS: [&str; 3] = ["aib", "json", "png"];

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Build,
    Head,
    Model,
    Function,
    Palette,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Build => "build",
            Kind::Head => "head",
            Kind::Model => "model",
            Kind::Function => "function",
            Kind::Palette => "palette",
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Notes {
    pub kind: Kind,
    pub description: String,
    #[serde(default)]
    pub tags: String,
    /// Which way its front looks.
    #[serde(default = "south")]
    pub facing: String,
    #[serde(default)]
    pub size: Option<[i32; 3]>,
    #[serde(default)]
    pub blocks: usize,
    /// Seconds since 1970.
    #[serde(default)]
    pub saved: u64,
}

fn south() -> String {
    "south".into()
}

/// An asset that can be listed without reading its blocks.
pub struct Entry {
    pub pack: String,
    pub name: String,
    pub notes: Notes,
    pub picture: PathBuf,
}

impl Entry {
    pub fn id(&self) -> String {
        format!("{}/{}", self.pack, self.name)
    }
    pub fn line(&self) -> String {
        let n = &self.notes;
        let size = n.size.map_or(String::new(), |[x, y, z]| format!(", {x}x{y}x{z}"));
        format!("{} ({}{size}): {}{}", self.id(), n.kind.name(), n.description, if n.tags.is_empty() { String::new() } else { format!(" [{}]", n.tags) })
    }
}

pub fn parse(id: &str) -> Result<(&str, &str)> {
    let (pack, name) = id.split_once('/').with_context(|| format!("\"{id}\" should be pack/name, such as \"medieval/arched window\""))?;
    check(pack)?;
    check(name)?;
    Ok((pack, name))
}

pub fn check(name: &str) -> Result<()> {
    valid_name(name).map_err(|_| anyhow::anyhow!("\"{name}\" cannot be used; pack and asset names take letters, numbers, spaces, - and _ (up to 64 characters)"))
}

fn names(dir: &Path, wanted: impl Fn(&Path) -> bool) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| wanted(p)).filter_map(|p| Some(p.file_stem()?.to_str()?.to_string())).filter(|n| valid_name(n).is_ok()).collect();
    v.sort();
    v
}

pub fn packs(root: &Path) -> Vec<String> {
    names(root, |p| p.is_dir())
}

pub fn entries(root: &Path, pack: &str) -> Vec<Entry> {
    let dir = root.join(pack);
    names(&dir, |p| p.extension().is_some_and(|e| e == "json"))
        .into_iter()
        .filter_map(|name| {
            let notes = serde_json::from_slice(&std::fs::read(dir.join(format!("{name}.json"))).ok()?).ok()?;
            Some(Entry { pack: pack.into(), picture: dir.join(format!("{name}.png")), name, notes })
        })
        .collect()
}

pub fn find(root: &Path, id: &str) -> Result<Entry> {
    let (pack, name) = parse(id)?;
    let mut all = entries(root, pack);
    let Some(i) = all.iter().position(|e| e.name == name) else {
        let known: Vec<String> = if all.is_empty() { packs(root) } else { all.iter().map(Entry::id).collect() };
        bail!("there is no asset \"{id}\"{}", if known.is_empty() { "; no packs have been made yet".into() } else { format!(". There are: {}", known.join(", ")) });
    };
    Ok(all.swap_remove(i))
}

pub fn open(reg: &Registry, root: &Path, id: &str) -> Result<(Notes, Project)> {
    let e = find(root, id)?;
    Ok((e.notes, Project::open(reg, &root.join(&e.pack), &e.name).with_context(|| format!("opening the asset \"{id}\""))?))
}

/// What to put in a pack.
pub struct New {
    pub notes: Notes,
    /// Blocks and entities, with the point it is placed by at 0, 0, 0.
    pub world: World,
    pub heads: Heads,
    pub models: std::collections::BTreeMap<String, crate::model::Model>,
    pub functions: crate::library::Functions,
    pub palette: Option<String>,
    /// A PNG file.
    pub picture: Vec<u8>,
}

fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    replace(&tmp, path).with_context(|| format!("saving {}", path.display()))
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Copies an asset aside so it can be brought back.
fn keep(dir: &Path, name: &str) -> Result<bool> {
    if !dir.join(format!("{name}.json")).exists() {
        return Ok(false);
    }
    let old = dir.join(OLD);
    std::fs::create_dir_all(&old)?;
    let stamp = (now()..).find(|n| !old.join(format!("{name}~{n}.json")).exists()).unwrap();
    for ext in PARTS {
        let from = dir.join(format!("{name}.{ext}"));
        if from.exists() {
            std::fs::copy(from, old.join(format!("{name}~{stamp}.{ext}")))?;
        }
    }
    Ok(true)
}

/// Saves an asset and tells whether it replaced one, which is kept.
pub fn save(reg: &Registry, root: &Path, id: &str, new: New) -> Result<bool> {
    let (pack, name) = parse(id)?;
    let dir = root.join(pack);
    std::fs::create_dir_all(&dir)?;
    let replaced = keep(&dir, name)?;
    let mut p = Project::new(&dir, name)?;
    (p.world, p.heads, p.models, p.functions) = (new.world, new.heads, new.models, new.functions);
    if let Some(code) = new.palette {
        p.functions.insert(PALETTE.into(), code);
    }
    p.save(reg)?;
    write(&dir.join(format!("{name}.png")), &new.picture)?;
    // The notes come last, since they are what makes an asset show up.
    write(&dir.join(format!("{name}.json")), &serde_json::to_vec_pretty(&Notes { saved: now(), ..new.notes })?)?;
    Ok(replaced)
}

pub fn remove(root: &Path, id: &str) -> Result<()> {
    let e = find(root, id)?;
    let dir = root.join(&e.pack);
    keep(&dir, &e.name)?;
    for ext in ["json", "png", "aib"] {
        let f = dir.join(format!("{}.{ext}", e.name));
        if f.exists() {
            std::fs::remove_file(f)?;
        }
    }
    Ok(())
}

/// Brings back the version before the last change. What it replaces is kept too, so doing this twice undoes it.
pub fn restore(root: &Path, id: &str) -> Result<()> {
    let (pack, name) = parse(id)?;
    let dir = root.join(pack);
    let old = dir.join(OLD);
    let last = std::fs::read_dir(&old)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| f.file_name().to_str()?.strip_suffix(".json")?.strip_prefix(&format!("{name}~"))?.parse::<u64>().ok())
        .max()
        .with_context(|| format!("there is no earlier version of \"{id}\""))?;
    keep(&dir, name)?;
    for ext in ["aib", "png", "json"] {
        let from = old.join(format!("{name}~{last}.{ext}"));
        if from.exists() {
            write(&dir.join(format!("{name}.{ext}")), &std::fs::read(&from)?)?;
            std::fs::remove_file(from)?;
        }
    }
    Ok(())
}

/// Files that make up a pack, for packing into one.
pub fn files(root: &Path, pack: &str) -> Vec<PathBuf> {
    entries(root, pack).iter().flat_map(|e| PARTS.map(|x| root.join(pack).join(format!("{}.{x}", e.name)))).filter(|p| p.exists()).collect()
}

/// Whether a file from someone else's pack is one that belongs in a pack.
pub fn belongs(file: &str) -> bool {
    file.rsplit_once('.').is_some_and(|(n, x)| PARTS.contains(&x) && valid_name(n).is_ok())
}

pub fn palette(p: &Project) -> Option<&String> {
    p.functions.get(PALETTE)
}

/// Cuts out part of a world and moves it so `anchor` is at 0, 0, 0.
pub fn lift(world: &World, lo: IVec3, hi: IVec3, piece: Option<u8>, anchor: Option<IVec3>) -> Result<(World, IVec3)> {
    let mut out = World::default();
    let mut put = vec![];
    let inside = |p: IVec3| p.cmpge(lo).all() && p.cmple(hi).all();
    for (key, s) in world.sections().filter(|(k, _)| (*k * 16 + 15).cmpge(lo).all() && (*k * 16).cmple(hi).all()) {
        for i in (0..4096).filter(|&i| s.get(i) != StateId::AIR && piece.is_none_or(|n| s.piece(i) == n)) {
            let p = key * 16 + aib_core::world::local_pos(i);
            if inside(p) {
                put.push((p, s.get(i), s.block_entities.get(&(i as u16)).cloned()));
            }
        }
    }
    let entities: Vec<_> = world.entities().filter(|e| inside(e.cell()) && piece.is_none_or(|n| e.piece == n)).cloned().collect();
    let cells = || put.iter().map(|p| p.0).chain(entities.iter().map(|e| e.cell()));
    let (Some(a), Some(b)) = (cells().reduce(IVec3::min), cells().reduce(IVec3::max)) else { bail!("there is nothing there to save") };
    let anchor = anchor.unwrap_or(IVec3::new((a.x + b.x).div_euclid(2), a.y, (a.z + b.z).div_euclid(2)));
    for (p, s, data) in put {
        out.set(p - anchor, s);
        if data.is_some() {
            out.set_block_entity(p - anchor, data.map(|d| (*d).clone()));
        }
    }
    for e in entities {
        let mut e = (*e).clone();
        e.piece = 0;
        crate::entities::shift(&mut e, -anchor);
        out.add_entity(e);
    }
    Ok((out, b - a + 1))
}

/// Heads a world needs, taken from the ones a project has.
pub fn heads_for(world: &World, all: &Heads) -> Heads {
    heads::used(world).into_iter().filter_map(|n| Some((n.clone(), all.get(&n)?.clone()))).collect()
}

/// Exchanges materials, whole families at a time: spruce for oak also changes its stairs, fences and signs.
pub fn swap(reg: &Registry, s: StateId, changes: &[(String, String)]) -> Result<StateId> {
    let full = reg.format_state(s);
    let (id, props) = split(&full);
    let id = id.trim_start_matches("minecraft:");
    let known = |n: &str| reg.parse_state(n).ok();
    let trim = |n: &str| n.strip_suffix("_planks").or_else(|| n.strip_suffix("_block")).or_else(|| n.strip_suffix('s').filter(|n| n.ends_with("brick") || n.ends_with("tile"))).unwrap_or(n).to_string();
    let mut to = None;
    for (from, into) in changes {
        let (from, into) = (from.trim_start_matches("minecraft:"), into.trim_start_matches("minecraft:"));
        if from == id {
            to = Some(known(into).with_context(|| format!("there is no block \"{into}\""))?);
            break;
        }
        let (from, into) = (trim(from), trim(into));
        // Only whole words count, so stone never touches sandstone.
        let around = format!("_{id}_");
        let new = around.replacen(&format!("_{from}_"), &format!("_{into}_"), 1);
        if new != around
            && let Some(n) = known(new.trim_matches('_'))
        {
            to = Some(n);
            break;
        }
    }
    let Some(to) = to else { return Ok(s) };
    Ok(props.into_iter().fold(to, |t, (k, v)| reg.with(t, k, v).unwrap_or(t)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Setup, run};
    use std::sync::Arc;
    use std::time::Duration;

    fn reg() -> Arc<Registry> {
        Arc::new(Registry::load(&PathBuf::from(std::env::var("LOCALAPPDATA").unwrap()).join("AIBuilder/26.4.1/blocks.json")).unwrap())
    }

    fn make(reg: &Arc<Registry>, world: &World, root: &Path, code: &str) -> Result<crate::Outcome> {
        let limits = crate::limits::Limits { displays: true, ..Default::default() };
        run(reg, world, &Setup { limits, packs: root.into(), kit: include_str!("../../../prompts/kit.luau").into(), ..Default::default() }, code, true, Duration::from_secs(10))
    }

    fn new(world: World, kind: Kind) -> New {
        New { notes: Notes { kind, description: "d".into(), tags: String::new(), facing: "south".into(), size: None, blocks: 0, saved: 0 }, world, heads: Heads::new(), models: Default::default(), functions: Default::default(), palette: None, picture: vec![1] }
    }

    #[test]
    fn assets_turn_the_same_way_as_a_script_does() {
        let reg = reg();
        let root = std::env::temp_dir().join(format!("aib-pack-{}", std::process::id()));
        let part = r#"set(0,0,0,"spruce_stairs[facing=east]") set(1,0,0,"spruce_planks") set(2,0,0,"spruce_planks") fill(0,1,0,4,3,0,"stone_bricks")
            set(3,0,1,"chest[facing=south]") painting(0,1,1,"south","backyard") painting(3,2,1,"south","pool") item_frame(4,1,1,"south","apple",{rotate=45}) cushion(1,1.5,2,"red","west")
            armor_stand(4,1,3,{facing="east"}) display{x=1,y=0,z=3,block="oak_stairs[facing=east]",size={2,1,0.5},rotate={0,30,20}} display{x=3,y=0,z=4,item="apple",size={1,1,1}} head(0,0,3,"southeast")"#;
        let empty = World::default();
        let w = make(&reg, &empty, &root, part).unwrap().world;
        let (lifted, size) = lift(&w, IVec3::splat(-20), IVec3::splat(20), None, Some(IVec3::ZERO)).unwrap();
        assert_eq!(size, IVec3::new(5, 4, 5));
        assert!(!save(&reg, &root, "test/part", new(lifted, Kind::Build)).unwrap());
        for turn in ["rotate=0", "rotate=90", "rotate=270", "mirror=true", "mirror=true,rotate=90"] {
            let a = make(&reg, &empty, &root, &format!(r#"asset(20,5,-7,"test/part",{{{turn}}})"#)).unwrap().world;
            let b = make(&reg, &empty, &root, &format!("at(20,5,-7,{{{turn}}},function() {part} end)")).unwrap().world;
            assert_eq!(a.bounds(), b.bounds(), "{turn}");
            let (lo, hi) = b.bounds().unwrap();
            for p in aib_core::world::iter_box(lo, hi) {
                assert_eq!(reg.format_state(a.get(p)), reg.format_state(b.get(p)), "{turn} at {p}");
            }
            let list = |w: &World| {
                let mut l: Vec<_> = w.entities().map(|e| (e.kind.clone(), e.pos, e.data.clone())).collect();
                l.sort_by(|a, b| (&a.0, a.1.x + a.1.z * 100.0).partial_cmp(&(&b.0, b.1.x + b.1.z * 100.0)).unwrap());
                l
            };
            for (x, y) in list(&a).iter().zip(list(&b)) {
                assert!(x.0 == y.0 && (x.1 - y.1).length() < 1e-4, "{turn}: {} {} {}", x.0, x.1, y.1);
                let (fastnbt::Value::Compound(m), fastnbt::Value::Compound(n)) = (&x.2, &y.2) else { panic!() };
                for (k, v) in n {
                    let near = match (m.get(k), v) {
                        (Some(fastnbt::Value::List(p)), fastnbt::Value::List(q)) if k == "transformation" => p.iter().zip(q).all(|(p, q)| matches!((p, q), (fastnbt::Value::Float(p), fastnbt::Value::Float(q)) if (p - q).abs() < 1e-3)),
                        (p, v) => p == Some(v),
                    };
                    assert!(near, "{turn}: {} {k}: {:?} {v:?}", x.0, m.get(k));
                }
            }
        }
        let c = make(&reg, &empty, &root, r#"asset(0,0,0,"test/part",{facing="west",swap={spruce_planks="oak_planks",stone_bricks="mossy_stone_bricks"}})"#).unwrap().world;
        let all: std::collections::BTreeSet<String> = aib_core::world::iter_box(IVec3::splat(-6), IVec3::splat(6)).map(|p| reg.block(c.get(p)).short().to_string()).collect();
        assert!(["oak_stairs", "oak_planks", "mossy_stone_bricks"].iter().all(|n| all.contains(*n)) && !all.contains("spruce_stairs"), "{all:?}");
        let e = make(&reg, &empty, &root, r#"asset(0,0,0,"test/none")"#).err().unwrap().to_string();
        assert!(e.contains("test/part"), "{e}");

        let mut p = new(World::default(), Kind::Palette);
        p.palette = Some(r#"{wall=mix{stone=1,andesite=1}, trim="oak_planks"}"#.into());
        save(&reg, &root, "test/pal", p).unwrap();
        let w = make(&reg, &empty, &root, r#"local p=palette("test/pal") fill(0,0,0,9,9,0,p.wall) set(0,20,0,p.trim)"#).unwrap().world;
        assert_eq!(reg.block(w.get(IVec3::new(0, 20, 0))).short(), "oak_planks");

        // Earlier versions come back.
        assert!(save(&reg, &root, "test/pal", New { palette: Some("{}".into()), ..new(World::default(), Kind::Palette) }).unwrap());
        restore(&root, "test/pal").unwrap();
        assert!(palette(&open(&reg, &root, "test/pal").unwrap().1).unwrap().contains("andesite"));
        remove(&root, "test/pal").unwrap();
        assert!(find(&root, "test/pal").is_err());
        restore(&root, "test/pal").unwrap();
        assert_eq!(entries(&root, "test").len(), 2);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn heads_with_a_taken_name_get_another() {
        let reg = reg();
        let root = std::env::temp_dir().join(format!("aib-pack-h-{}", std::process::id()));
        let head = |c: u8| heads::Head { skin: vec![c; heads::SIDE * heads::SIDE * 4], script: None, value: None, from: String::new() };
        let setup = |c: u8| Setup { heads: ["lamp".to_string()].into(), skins: Arc::new([("lamp".to_string(), head(c))].into()), packs: root.clone(), kit: include_str!("../../../prompts/kit.luau").into(), ..Default::default() };
        let go = |s: &Setup, code: &str| run(&reg, &World::default(), s, code, true, Duration::from_secs(5)).unwrap();
        let w = go(&setup(1), r#"head(0,0,0,"south","lamp")"#).world;
        let mut n = new(w.clone(), Kind::Build);
        n.heads = heads_for(&w, &setup(1).skins);
        save(&reg, &root, "t/h", n).unwrap();
        let same = go(&setup(1), r#"asset(0,0,0,"t/h")"#);
        assert!(same.brought.is_empty() && heads::used(&same.world).contains("lamp"));
        let other = go(&setup(2), r#"asset(0,0,0,"t/h") asset(3,0,0,"t/h") head(6,0,0,"south","lamp")"#);
        assert_eq!(other.brought.keys().collect::<Vec<_>>(), ["lamp 2"]);
        assert_eq!(heads::used(&other.world).into_iter().collect::<Vec<_>>(), ["lamp", "lamp 2"]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
