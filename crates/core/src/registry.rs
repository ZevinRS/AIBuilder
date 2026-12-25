//! Every block and block state, loaded from the extractor's `blocks.json`.
use anyhow::{Context, Result, anyhow, bail};
use glam::IVec3;
use rustc_hash::FxHashMap;
use serde::Deserialize;
use serde_json::{Map, Value};
use std::path::Path;

/// Raised whenever the extractor's output changes.
const FORMAT: u32 = 2;

/// Index into [`Registry::states`]. Air is always 0.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, PartialOrd, Ord)]
pub struct StateId(pub u16);

impl StateId {
    pub const AIR: StateId = StateId(0);
}

/// Same order as Minecraft's `Direction`, so ordinals and bit masks match the extracted data.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[repr(u8)]
pub enum Dir {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

impl Dir {
    pub const ALL: [Dir; 6] = [Dir::Down, Dir::Up, Dir::North, Dir::South, Dir::West, Dir::East];
    pub const HORIZONTAL: [Dir; 4] = [Dir::North, Dir::East, Dir::South, Dir::West];

    pub fn offset(self) -> IVec3 {
        match self {
            Dir::Down => IVec3::NEG_Y,
            Dir::Up => IVec3::Y,
            Dir::North => IVec3::NEG_Z,
            Dir::South => IVec3::Z,
            Dir::West => IVec3::NEG_X,
            Dir::East => IVec3::X,
        }
    }

    pub fn opposite(self) -> Dir {
        Dir::ALL[self as usize ^ 1]
    }

    pub fn name(self) -> &'static str {
        ["down", "up", "north", "south", "west", "east"][self as usize]
    }

    pub fn from_name(s: &str) -> Option<Dir> {
        Dir::ALL.into_iter().find(|d| d.name() == s)
    }

    /// Clockwise seen from above. Vertical directions are unchanged.
    pub fn clockwise(self) -> Dir {
        match self {
            Dir::North => Dir::East,
            Dir::East => Dir::South,
            Dir::South => Dir::West,
            Dir::West => Dir::North,
            d => d,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum Tint {
    Color(u32),
    Biome(String),
}

#[derive(Clone, Debug, Deserialize)]
pub struct Fluid {
    pub id: String,
    pub amount: u8,
    pub source: bool,
    pub falling: bool,
}

#[derive(Deserialize)]
struct RawState {
    p: Map<String, Value>,
    #[serde(flatten)]
    info: StateInfo,
}

#[derive(Clone, Debug, Deserialize)]
pub struct StateInfo {
    #[serde(skip)]
    pub block: u16,
    #[serde(default)]
    pub air: bool,
    #[serde(default)]
    pub invisible: bool,
    #[serde(default)]
    pub light: u8,
    /// How much light is lost passing through.
    pub damp: u8,
    #[serde(default)]
    pub sky: bool,
    #[serde(default)]
    pub shape_light: bool,
    #[serde(default, rename = "occ")]
    pub occludes: bool,
    #[serde(default, rename = "solid")]
    pub solid_render: bool,
    #[serde(default)]
    pub view_block: bool,
    #[serde(default, rename = "full")]
    pub full_cube: bool,
    #[serde(default)]
    pub emissive: bool,
    #[serde(default)]
    pub replaceable: bool,
    /// Whether fluids treat the block as a wall when working out their surface height.
    #[serde(default)]
    pub solid_material: bool,
    #[serde(default)]
    pub blocks_motion: bool,
    /// Water against this block uses its plain overlay texture.
    #[serde(default)]
    pub fluid_overlay: bool,
    /// Ambient occlusion brightness: 0.2 for solid blocks, 1.0 for open ones.
    pub ao: f32,
    #[serde(default)]
    pub offset: Option<String>,
    #[serde(default)]
    pub offset_max: f32,
    /// Bit per direction: hides the shared face between two of the same state.
    pub skip: u8,
    /// Bit per direction: that face can support attachments.
    pub sturdy: u8,
    /// Index into [`Registry::face_masks`] per direction.
    pub faces: [u16; 6],
    #[serde(default)]
    pub fluid: Option<Fluid>,
    #[serde(default)]
    pub tints: Vec<Tint>,
    /// Index into [`Registry::special_models`].
    #[serde(default)]
    pub special: Option<u16>,
}

#[derive(Clone, Debug)]
pub struct Property {
    pub name: String,
    pub values: Vec<String>,
    stride: u16,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub id: String,
    /// Java class names, most specific first. Drives connection rules.
    pub classes: Vec<String>,
    pub props: Vec<Property>,
    pub default: StateId,
    pub block_entity: Option<String>,
    pub first: u16,
    pub count: u16,
}

impl Block {
    pub fn is(&self, class: &str) -> bool {
        self.classes.iter().any(|c| c == class)
    }
    pub fn prop(&self, name: &str) -> Option<&Property> {
        self.props.iter().find(|p| p.name == name)
    }
    /// The id without `minecraft:`.
    pub fn short(&self) -> &str {
        self.id.strip_prefix("minecraft:").unwrap_or(&self.id)
    }
}

pub struct Registry {
    pub version: String,
    pub data_version: i32,
    pub blocks: Vec<Block>,
    pub states: Vec<StateInfo>,
    /// 16x16 coverage bitmaps of block faces, used to hide covered faces.
    pub face_masks: Vec<[u64; 4]>,
    pub special_models: Vec<Value>,
    by_name: FxHashMap<String, u16>,
}

#[derive(Deserialize)]
struct RawBlock {
    id: String,
    classes: Vec<String>,
    props: Map<String, Value>,
    default: u16,
    block_entity: Option<String>,
    states: Vec<RawState>,
}

#[derive(Deserialize)]
struct RawRoot {
    #[serde(default)]
    format: u32,
    version: String,
    data_version: i32,
    face_masks: Vec<String>,
    special_models: Vec<Value>,
    blocks: Vec<RawBlock>,
}

impl Registry {
    pub fn load(path: &Path) -> Result<Registry> {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        Self::parse(&bytes)
    }

    pub fn parse(json: &[u8]) -> Result<Registry> {
        let root: RawRoot = serde_json::from_slice(json).context("parsing blocks.json")?;
        if root.format != FORMAT {
            bail!("The prepared game data is from another version of AIBuilder. Run `aibuilder setup` again.");
        }
        let mut r = Registry {
            version: root.version,
            data_version: root.data_version,
            blocks: Vec::with_capacity(root.blocks.len()),
            states: Vec::new(),
            face_masks: root.face_masks.iter().map(|s| parse_mask(s)).collect::<Result<_>>()?,
            special_models: root.special_models,
            by_name: FxHashMap::default(),
        };
        for raw in root.blocks {
            let index = r.blocks.len() as u16;
            let first = u16::try_from(r.states.len()).context("too many block states")?;
            let mut props: Vec<Property> = raw
                .props
                .into_iter()
                .map(|(name, v)| Ok(Property { name, values: serde_json::from_value(v)?, stride: 0 }))
                .collect::<Result<_>>()?;
            let mut stride = 1;
            for p in props.iter_mut().rev() {
                p.stride = stride;
                stride *= p.values.len() as u16;
            }
            // Lookups compute state ids from strides, so the file must be in that exact order.
            if stride as usize != raw.states.len() {
                bail!("{}: expected {stride} states, found {}", raw.id, raw.states.len());
            }
            for (i, s) in raw.states.into_iter().enumerate() {
                for p in &props {
                    let want = &p.values[i / p.stride as usize % p.values.len()];
                    if s.p.get(&p.name).and_then(Value::as_str) != Some(want) {
                        bail!("{}: state {i} is out of order at {}", raw.id, p.name);
                    }
                }
                r.states.push(StateInfo { block: index, ..s.info });
            }
            r.by_name.insert(raw.id.clone(), index);
            let mut default = first + raw.default;
            // Leaves placed by hand never decay, and neither should those in a build.
            if let Some(p) = props.iter().find(|p| p.name == "persistent") {
                let v = |i: u16| i / p.stride % p.values.len() as u16;
                let on = p.values.iter().position(|v| v == "true").unwrap_or(0) as u16;
                default = default + on * p.stride - v(raw.default) * p.stride;
            }
            let default = StateId(default);
            r.blocks.push(Block {
                id: raw.id,
                classes: raw.classes,
                props,
                default,
                block_entity: raw.block_entity,
                first,
                count: stride,
            });
        }
        if r.blocks.first().map(|b| b.id.as_str()) != Some("minecraft:air") {
            bail!("expected air to be the first block");
        }
        Ok(r)
    }

    pub fn info(&self, s: StateId) -> &StateInfo {
        &self.states[s.0 as usize]
    }

    pub fn block(&self, s: StateId) -> &Block {
        &self.blocks[self.info(s).block as usize]
    }

    /// Looks a block up by id, with or without the namespace.
    pub fn find(&self, name: &str) -> Option<&Block> {
        let i = if name.contains(':') { self.by_name.get(name) } else { self.by_name.get(&format!("minecraft:{name}")) };
        i.map(|&i| &self.blocks[i as usize])
    }

    pub fn get<'a>(&'a self, s: StateId, prop: &str) -> Option<&'a str> {
        let b = self.block(s);
        let p = b.prop(prop)?;
        Some(&p.values[((s.0 - b.first) / p.stride) as usize % p.values.len()])
    }

    /// Returns `s` with one property changed, or `None` if the property or value does not exist.
    pub fn with(&self, s: StateId, prop: &str, value: &str) -> Option<StateId> {
        let b = self.block(s);
        let p = b.prop(prop)?;
        let new = p.values.iter().position(|v| v == value)? as u16;
        let old = (s.0 - b.first) / p.stride % p.values.len() as u16;
        Some(StateId(s.0 - old * p.stride + new * p.stride))
    }

    /// Parses `oak_stairs[facing=east,half=top]`. Unlisted properties keep their defaults.
    pub fn parse_state(&self, text: &str) -> Result<StateId> {
        let text = text.trim();
        let (name, props) = match text.split_once('[') {
            Some((n, rest)) => (n.trim(), rest.strip_suffix(']').ok_or_else(|| anyhow!("missing ']' in \"{text}\""))?),
            None => (text, ""),
        };
        let block = self.find(name).ok_or_else(|| {
            let near = self.suggest(name);
            if near.is_empty() { anyhow!("unknown block \"{name}\"") } else { anyhow!("unknown block \"{name}\"; did you mean {}?", near.join(", ")) }
        })?;
        let mut s = block.default;
        for pair in props.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let (k, v) = pair.split_once('=').ok_or_else(|| anyhow!("expected name=value, found \"{pair}\" in \"{text}\""))?;
            let (k, v) = (k.trim(), v.trim());
            s = self.with(s, k, v).ok_or_else(|| match block.prop(k) {
                Some(p) => anyhow!("{} {k} cannot be \"{v}\"; use {}", block.short(), p.values.join(", ")),
                None if block.props.is_empty() => anyhow!("{} has no properties", block.short()),
                None => {
                    let names: Vec<_> = block.props.iter().map(|p| p.name.as_str()).collect();
                    anyhow!("{} has no property \"{k}\"; it has {}", block.short(), names.join(", "))
                }
            })?;
        }
        Ok(s)
    }

    /// The full form Minecraft's file formats use, listing every property.
    pub fn format_state(&self, s: StateId) -> String {
        self.format_props(s, &self.block(s).id, |_, _| true)
    }

    /// The shortest unambiguous form: no namespace, only non-default properties.
    pub fn format_short(&self, s: StateId) -> String {
        let b = self.block(s);
        self.format_props(s, b.short(), |p, v| self.get(b.default, p) != Some(v))
    }

    fn format_props(&self, s: StateId, name: &str, keep: impl Fn(&str, &str) -> bool) -> String {
        let props: Vec<String> = self
            .block(s)
            .props
            .iter()
            .map(|p| (p.name.as_str(), self.get(s, &p.name).unwrap()))
            .filter(|(p, v)| keep(p, v))
            .map(|(p, v)| format!("{p}={v}"))
            .collect();
        if props.is_empty() { name.to_string() } else { format!("{name}[{}]", props.join(",")) }
    }

    /// Closest block names to a misspelled one.
    pub fn suggest(&self, name: &str) -> Vec<String> {
        let name = name.strip_prefix("minecraft:").unwrap_or(name).to_lowercase().replace([' ', '-'], "_");
        let mut scored: Vec<(usize, &str)> = self
            .blocks
            .iter()
            .map(|b| {
                let contains = b.short().contains(&name) || (b.short().len() > 3 && name.contains(b.short()));
                (edit_distance(&name, b.short()).saturating_sub(if contains { 3 } else { 0 }), b.short())
            })
            .filter(|(d, _)| *d <= name.len() / 2 + 1)
            .collect();
        scored.sort();
        scored.into_iter().take(4).map(|(_, n)| n.to_string()).collect()
    }
}

fn parse_mask(s: &str) -> Result<[u64; 4]> {
    let mut m = [0u64; 4];
    if s == "0" {
        return Ok(m);
    }
    for (i, c) in s.chars().enumerate() {
        let n = c.to_digit(16).context("bad face mask")? as u64;
        *m.get_mut(i / 16).context("face mask too long")? |= n << (i % 16 * 4);
    }
    Ok(m)
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diag = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let next = (diag + usize::from(ca != *cb)).min(row[j] + 1).min(row[j + 1] + 1);
            diag = std::mem::replace(&mut row[j + 1], next);
        }
    }
    row[b.len()]
}
