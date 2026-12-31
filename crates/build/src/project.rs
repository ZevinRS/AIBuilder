//! A saved build with its undo history.
use aib_core::{Entity, IVec3, Registry, StateId, World};
use anyhow::{Context, Result, bail};
use fastnbt::{IntArray, Value};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use rustc_hash::FxHashMap;
use crate::limits::Limits;
use crate::model::Model;
use crate::plan::Plan;
use serde::{Deserialize, Serialize};
use glam::DVec3;
use std::io::Write;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

const UNDO_LIMIT: usize = 200;

#[derive(Clone)]
pub struct Step {
    pub label: String,
    pub world: World,
}

/// A finding of the checks that was meant to be that way.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Intended {
    pub what: String,
    pub at: [i32; 3],
    pub why: String,
}

pub struct Project {
    pub name: String,
    pub world: World,
    pub undo: Vec<Step>,
    pub redo: Vec<Step>,
    pub checkpoints: Vec<Step>,
    /// Custom heads by name.
    pub heads: crate::heads::Heads,
    pub limits: Limits,
    /// The blueprint, if one was drawn.
    pub plan: Option<Plan>,
    /// Where everything goes, if that was planned.
    pub map: Option<crate::map::Map>,
    /// Models made of display entities, by name.
    pub models: BTreeMap<String, Model>,
    /// Functions scripts can call, by name.
    pub functions: crate::library::Functions,
    /// Pieces scripts may not change, and how far above them must stay clear.
    pub locks: BTreeMap<String, i32>,
    pub intended: Vec<Intended>,
    pub path: PathBuf,
}

/// Text of any length. The file format holds at most 65535 bytes in one string, and longer ones damage
/// everything after them, so those are saved as a list of parts.
struct Long(String);

/// Fits in any encoding, which takes six bytes for a character at most.
const PART: usize = 10_000;

impl Serialize for Long {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        if self.0.len() <= PART {
            return to.serialize_str(&self.0);
        }
        let chars: Vec<char> = self.0.chars().collect();
        to.collect_seq(chars.chunks(PART).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>())
    }
}

impl<'de> Deserialize<'de> for Long {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Long, D::Error> {
        struct Read;
        impl<'de> serde::de::Visitor<'de> for Read {
            type Value = Long;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("text, or a list of its parts")
            }
            fn visit_str<E>(self, s: &str) -> Result<Long, E> {
                Ok(Long(s.into()))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut parts: A) -> Result<Long, A::Error> {
                let mut all = String::new();
                while let Some(p) = parts.next_element::<String>()? {
                    all += &p;
                }
                Ok(Long(all))
            }
        }
        from.deserialize_any(Read)
    }
}

/// Something as JSON text.
fn json(v: &impl Serialize) -> Result<Long> {
    Ok(Long(serde_json::to_string(v)?))
}

fn from_json<T: serde::de::DeserializeOwned>(s: Option<Long>) -> Result<Option<T>> {
    s.map(|s| serde_json::from_str(&s.0)).transpose().context("damaged project file")
}

#[derive(Serialize, Deserialize)]
struct File {
    format: i32,
    minecraft: String,
    palette: Vec<String>,
    sections: Vec<FileSection>,
    /// Each as JSON.
    #[serde(default)]
    heads: HashMap<String, Long>,
    #[serde(default)]
    survival: bool,
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    no_entities: bool,
    #[serde(default)]
    displays: bool,
    #[serde(default)]
    stable: bool,
    /// Names of the pieces after the main one.
    #[serde(default)]
    pieces: Vec<String>,
    /// The blueprint as JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plan: Option<Long>,
    /// Models as JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    models: Option<Long>,
    /// The map as JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    map: Option<Long>,
    #[serde(default)]
    functions: BTreeMap<String, Long>,
    #[serde(default)]
    locks: BTreeMap<String, i32>,
    /// As JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    intended: Option<Long>,
    /// Names, the first being the one used everywhere else. Left out where all is plains.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    biomes: Vec<String>,
    /// For each chunk with its own biomes: x, z, then 16 places in the list packed four to a number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    biome_cells: Option<IntArray>,
}

#[derive(Serialize, Deserialize)]
struct FileSection {
    pos: IntArray,
    /// One entry fills the section; otherwise two blocks are packed into each number.
    blocks: IntArray,
    data: HashMap<String, Value>,
    #[serde(default)]
    entities: Vec<FileEntity>,
    /// Pieces, laid out like `blocks` but four to a number. Left out where everything is in the main one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pieces: Option<IntArray>,
}

#[derive(Serialize, Deserialize)]
struct FileEntity {
    kind: String,
    pos: Vec<f64>,
    data: Value,
    #[serde(default)]
    piece: i32,
}

/// Swaps a finished file into place, waiting briefly if the viewer is reading the old one.
pub(crate) fn replace(from: &Path, to: &Path) -> std::io::Result<()> {
    for _ in 0..40 {
        match std::fs::rename(from, to) {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => std::thread::sleep(std::time::Duration::from_millis(25)),
            r => return r,
        }
    }
    std::fs::rename(from, to)
}

pub fn valid_name(name: &str) -> Result<()> {
    let ok = !name.is_empty() && name.len() <= 64 && name.chars().all(|c| c.is_alphanumeric() || " -_".contains(c)) && name.trim() == name;
    if !ok {
        bail!("project names can use letters, numbers, spaces, - and _ (up to 64 characters)");
    }
    Ok(())
}

impl Project {
    pub fn new(dir: &Path, name: &str) -> Result<Project> {
        valid_name(name)?;
        let path = dir.join(format!("{name}.aib"));
        Ok(Project { name: name.into(), world: World::default(), undo: vec![], redo: vec![], checkpoints: vec![], heads: BTreeMap::new(), limits: Limits::default(), plan: None, map: None, models: BTreeMap::new(), functions: BTreeMap::new(), locks: BTreeMap::new(), intended: vec![], path })
    }

    /// Replaces the world, keeping the previous one for undo.
    pub fn commit(&mut self, label: &str, world: World) {
        let old = std::mem::replace(&mut self.world, world);
        self.undo.push(Step { label: label.into(), world: old });
        self.redo.clear();
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
    }

    pub fn step_back(&mut self) -> Option<String> {
        let s = self.undo.pop()?;
        let world = std::mem::replace(&mut self.world, s.world);
        self.redo.push(Step { label: s.label.clone(), world });
        Some(s.label)
    }

    pub fn step_forward(&mut self) -> Option<String> {
        let s = self.redo.pop()?;
        let world = std::mem::replace(&mut self.world, s.world);
        self.undo.push(Step { label: s.label.clone(), world });
        Some(s.label)
    }

    pub fn save(&self, reg: &Registry) -> Result<()> {
        let mut index: FxHashMap<StateId, i32> = FxHashMap::default();
        let mut palette = vec![];
        let mut id = |s: StateId| {
            *index.entry(s).or_insert_with(|| {
                palette.push(reg.format_state(s));
                palette.len() as i32 - 1
            })
        };
        let sections = self
            .world
            .sections()
            .map(|(k, s)| FileSection {
                pos: IntArray::new(k.to_array().to_vec()),
                blocks: IntArray::new(match s.uniform() {
                    Some(u) => vec![id(u)],
                    None => (0..2048).map(|i| id(s.get(i * 2)) | id(s.get(i * 2 + 1)) << 16).collect(),
                }),
                data: s.block_entities.iter().map(|(i, v)| (i.to_string(), (**v).clone())).collect(),
                entities: s.entities.iter().map(|e| FileEntity { kind: e.kind.clone(), pos: e.pos.to_array().to_vec(), data: e.data.clone(), piece: e.piece as i32 }).collect(),
                pieces: match s.only_piece() {
                    Some(0) => None,
                    Some(t) => Some(IntArray::new(vec![t as i32])),
                    None => Some(IntArray::new((0..1024).map(|i| i32::from_le_bytes(std::array::from_fn(|j| s.piece(i * 4 + j)))).collect())),
                },
            })
            .collect();
        let biomes = if self.world.has_biomes() { self.world.biome_names().to_vec() } else { vec![] };
        let cells: Vec<i32> = self.world.biome_cells().flat_map(|((x, z), c)| [x, z].into_iter().chain((0..4).map(|i| i32::from_le_bytes(std::array::from_fn(|j| c[i * 4 + j])))).collect::<Vec<_>>()).collect();
        let biome_cells = (!cells.is_empty()).then(|| IntArray::new(cells));
        let file = File { format: 1, minecraft: reg.version.clone(), sections, heads: self.heads.iter().map(|(k, h)| Ok((k.clone(), json(h)?))).collect::<Result<_>>()?, survival: self.limits.survival, target: self.limits.version.clone(), no_entities: self.limits.no_entities, displays: self.limits.displays, stable: self.limits.stable, pieces: self.world.piece_names().skip(1).map(String::from).collect(), plan: self.plan.as_ref().map(json).transpose()?, models: (!self.models.is_empty()).then(|| json(&self.models)).transpose()?, map: self.map.as_ref().map(json).transpose()?, functions: self.functions.iter().map(|(k, v)| (k.clone(), Long(v.clone()))).collect(), locks: self.locks.clone(), intended: (!self.intended.is_empty()).then(|| json(&self.intended)).transpose()?, palette, biomes, biome_cells };
        std::fs::create_dir_all(self.path.parent().context("bad project path")?)?;
        // Write beside the old file and swap, so a crash never leaves a half-written project.
        let tmp = self.path.with_extension(format!("tmp{}", std::process::id()));
        // In one piece, since the encoder touches the disk on every small write.
        let mut out = GzEncoder::new(Vec::new(), Compression::fast());
        let bytes = fastnbt::to_bytes(&file)?;
        // Never put something unreadable in the place of a good file.
        fastnbt::from_bytes::<serde::de::IgnoredAny>(&bytes).context("this project could not be saved in a readable form, so the file on disk was left as it was")?;
        out.write_all(&bytes)?;
        std::fs::write(&tmp, out.finish()?)?;
        replace(&tmp, &self.path).with_context(|| format!("saving {}", self.path.display()))
    }

    pub fn open(reg: &Registry, dir: &Path, name: &str) -> Result<Project> {
        let mut p = Project::new(dir, name)?;
        // Read in one go, so the file is not held open while another program saves it.
        let bytes = std::fs::read(&p.path).with_context(|| format!("no project named \"{name}\""))?;
        let file: File = fastnbt::from_reader(GzDecoder::new(&bytes[..])).with_context(|| format!("reading {}", p.path.display()))?;
        if file.format != 1 {
            bail!("this project was saved by a newer version of AIBuilder");
        }
        let palette: Vec<StateId> = file.palette.iter().map(|s| reg.parse_state(s)).collect::<Result<_>>()?;
        let block = |i: i32| palette.get(i as usize).copied().context("damaged project file");
        for n in &file.pieces {
            p.world.add_piece(n).context("damaged project file")?;
        }
        for s in &file.sections {
            let piece = |i: usize| match s.pieces.as_ref().map(|t| &t[..]) {
                None | Some([]) => 0,
                Some([t]) => *t as u8,
                Some(t) => t.get(i / 4).map_or(0, |v| v.to_le_bytes()[i % 4]),
            };
            let [x, y, z] = s.pos[..] else { bail!("damaged project file") };
            let mut result: Result<()> = Ok(());
            p.world.edit_section(IVec3::new(x, y, z), |sec| {
                result = (|| {
                    if s.blocks.len() == 1 {
                        let b = block(s.blocks[0])?;
                        sec.fill(b, piece(0));
                        (0..4096).for_each(|i| sec.put(i, b, piece(i)));
                    } else {
                        for (i, v) in s.blocks.iter().enumerate().take(2048) {
                            sec.put(i * 2, block(v & 0xffff)?, piece(i * 2));
                            sec.put(i * 2 + 1, block(v >> 16 & 0xffff)?, piece(i * 2 + 1));
                        }
                    }
                    for (i, v) in &s.data {
                        sec.block_entities.insert(i.parse()?, std::sync::Arc::new(v.clone()));
                    }
                    for e in &s.entities {
                        let [x, y, z] = e.pos[..] else { bail!("damaged project file") };
                        sec.entities.push(std::sync::Arc::new(Entity { kind: e.kind.clone(), pos: DVec3::new(x, y, z), data: e.data.clone(), piece: e.piece as u8 }));
                    }
                    Ok(())
                })();
            });
            result?;
        }
        if let Some(first) = file.biomes.first() {
            p.world.set_biome(first);
        }
        let mut of: BTreeMap<u8, Vec<(i32, i32)>> = BTreeMap::new();
        for c in file.biome_cells.iter().flat_map(|c| c.chunks_exact(6)) {
            for (i, b) in c[2..].iter().flat_map(|v| v.to_le_bytes()).enumerate() {
                of.entry(b).or_default().push((c[0] * 16 + i as i32 % 4 * 4, c[1] * 16 + i as i32 / 4 * 4));
            }
        }
        for (b, at) in of {
            p.world.set_biome_at(file.biomes.get(b as usize).context("damaged project file")?, at);
        }
        p.plan = from_json(file.plan)?;
        p.models = from_json(file.models)?.unwrap_or_default();
        p.heads = file.heads.into_iter().map(|(k, v)| Ok((k, serde_json::from_str(&v.0)?))).collect::<Result<_>>().context("damaged project file")?;
        p.map = from_json(file.map)?;
        p.functions = file.functions.into_iter().map(|(k, v)| (k, v.0)).collect();
        p.locks = file.locks;
        p.intended = from_json(file.intended)?.unwrap_or_default();
        p.limits = Limits { survival: file.survival, version: file.target, no_entities: file.no_entities, displays: file.displays, stable: file.stable };
        Ok(p)
    }

    pub fn list(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "aib"))
            .filter_map(|p| Some(p.file_stem()?.to_str()?.to_string()))
            .collect();
        names.sort();
        names
    }
}
