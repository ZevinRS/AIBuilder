//! Turns blockstate and model JSON into quads, following the game's `FaceBakery`.
use crate::atlas::{Atlas, SpriteId};
use crate::source::{Source, split_id};
use aib_core::{Block, Dir, Registry, StateId};
use anyhow::{Context, Result, anyhow, bail};
use glam::{EulerRot, Mat3, Quat, Vec3};
use rustc_hash::FxHashMap;
use serde::Deserialize;
use serde_json::{Map, Value};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum Layer {
    Solid,
    Cutout,
    Translucent,
}

#[derive(Clone, Debug)]
pub struct BakedQuad {
    /// Corner positions, with the block spanning 0..1.
    pub pos: [Vec3; 4],
    /// Texture coordinates in 0..1 of the sprite.
    pub uv: [[f32; 2]; 4],
    pub sprite: SpriteId,
    /// Nearest axis direction, which decides shading.
    pub dir: Dir,
    /// Hidden when the neighbour on this side covers the face.
    pub cull: Option<Dir>,
    pub tint: Option<u8>,
    /// Shaded as if facing this way, instead of its own direction.
    pub shade: Option<Dir>,
    pub emission: u8,
    pub layer: Layer,
}

#[derive(Debug, Default)]
pub struct BakedModel {
    pub quads: Vec<BakedQuad>,
    pub ao: bool,
}

/// Alternatives with weights; one is picked by position.
pub type Choice = Vec<(u32, Arc<BakedModel>)>;

#[derive(Clone, Copy)]
pub struct FluidSprites {
    pub still: SpriteId,
    pub flow: SpriteId,
    pub overlay: Option<SpriteId>,
}

pub struct BlockModels {
    states: Vec<Arc<Vec<Choice>>>,
    pub water: FluidSprites,
    pub lava: FluidSprites,
    /// Problems found while baking. Empty for unmodified game assets.
    pub errors: Vec<String>,
}

impl BlockModels {
    /// The parts drawn for a state; each contributes one of its alternatives.
    pub fn get(&self, s: StateId) -> &[Choice] {
        &self.states[s.0 as usize]
    }

    pub fn bake(reg: &Registry, src: &mut Source, atlas: &mut Atlas) -> Result<BlockModels> {
        let mut sprite = |id: &str| -> Result<SpriteId> {
            let img = src.texture(id)?;
            Ok(atlas.insert(id, &img))
        };
        let water = FluidSprites { still: sprite("minecraft:block/water_still")?, flow: sprite("minecraft:block/water_flow")?, overlay: Some(sprite("minecraft:block/water_overlay")?) };
        let lava = FluidSprites { still: sprite("minecraft:block/lava_still")?, flow: sprite("minecraft:block/lava_flow")?, overlay: None };
        let mut b = Baker { src, atlas, raw: FxHashMap::default(), baked: FxHashMap::default() };
        let mut out = BlockModels { states: Vec::with_capacity(reg.states.len()), water, lava, errors: vec![] };
        for block in &reg.blocks {
            match b.block(reg, block) {
                Ok(states) => out.states.extend(states),
                Err(e) => {
                    out.errors.push(format!("{}: {e:#}", block.id));
                    out.states.extend((0..block.count).map(|_| Arc::default()));
                }
            }
        }
        Ok(out)
    }
}

#[derive(Deserialize, Default)]
pub(crate) struct RawModel {
    pub(crate) parent: Option<String>,
    ambientocclusion: Option<bool>,
    #[serde(default)]
    pub(crate) textures: Map<String, Value>,
    /// Placement when shown as an item.
    #[serde(default)]
    pub(crate) display: Map<String, Value>,
    elements: Option<Vec<Element>>,
}

#[derive(Deserialize)]
struct Element {
    from: [f32; 3],
    to: [f32; 3],
    rotation: Option<Rotation>,
    shade_direction_override: Option<String>,
    #[serde(default)]
    light_emission: u8,
    faces: Map<String, Value>,
}

#[derive(Deserialize)]
struct Rotation {
    origin: [f32; 3],
    axis: Option<String>,
    #[serde(default)]
    angle: f32,
    #[serde(default)]
    rescale: bool,
    #[serde(default)]
    x: f32,
    #[serde(default)]
    y: f32,
    #[serde(default)]
    z: f32,
}

#[derive(Deserialize)]
struct Face {
    uv: Option<[f32; 4]>,
    texture: String,
    cullface: Option<String>,
    #[serde(default)]
    rotation: u32,
    #[serde(default = "no_tint")]
    tintindex: i32,
}

fn no_tint() -> i32 {
    -1
}

#[derive(Deserialize)]
struct Variant {
    model: String,
    #[serde(default)]
    x: u32,
    #[serde(default)]
    y: u32,
    #[serde(default)]
    z: u32,
    #[serde(default)]
    uvlock: bool,
    #[serde(default = "one")]
    weight: u32,
}

fn one() -> u32 {
    1
}

fn variants(v: &Value) -> Result<Vec<Variant>> {
    Ok(if v.is_array() { serde_json::from_value(v.clone())? } else { vec![serde_json::from_value(v.clone())?] })
}

pub(crate) struct Baker<'a> {
    src: &'a mut Source,
    pub(crate) atlas: &'a mut Atlas,
    raw: FxHashMap<String, Arc<RawModel>>,
    baked: FxHashMap<(String, u32, u32, u32, bool), Arc<BakedModel>>,
}

impl<'a> Baker<'a> {
    pub(crate) fn new(src: &'a mut Source, atlas: &'a mut Atlas) -> Baker<'a> {
        Baker { src, atlas, raw: FxHashMap::default(), baked: FxHashMap::default() }
    }

    fn block(&mut self, reg: &Registry, block: &Block) -> Result<Vec<Arc<Vec<Choice>>>> {
        let (ns, name) = split_id(&block.id);
        let json = self.src.json(&format!("assets/{ns}/blockstates/{name}.json"))?;
        let ids = (0..block.count).map(|i| StateId(block.first + i));
        if let Some(vars) = json.get("variants").and_then(Value::as_object) {
            let keys: Vec<(Vec<(&str, &str)>, Arc<Vec<Choice>>)> = vars
                .iter()
                .map(|(k, v)| {
                    let cond = k.split(',').filter(|s| !s.is_empty()).map(|s| s.split_once('=').ok_or_else(|| anyhow!("bad variant \"{k}\""))).collect::<Result<_>>()?;
                    Ok((cond, Arc::new(vec![self.choice(v)?])))
                })
                .collect::<Result<_>>()?;
            return ids
                .map(|s| {
                    keys.iter()
                        .find(|(c, _)| c.iter().all(|(k, v)| reg.get(s, k) == Some(v)))
                        .map(|(_, m)| m.clone())
                        .with_context(|| format!("no variant matches {}", reg.format_state(s)))
                })
                .collect();
        }
        let parts = json.get("multipart").and_then(Value::as_array).context("no variants or multipart")?;
        let parts: Vec<(Option<&Value>, Choice)> = parts.iter().map(|p| Ok((p.get("when"), self.choice(&p["apply"])?))).collect::<Result<_>>()?;
        let mut cache: FxHashMap<Vec<bool>, Arc<Vec<Choice>>> = FxHashMap::default();
        ids.map(|s| {
            let on: Vec<bool> = parts.iter().map(|(w, _)| w.map_or(Ok(true), |w| matches(reg, s, w))).collect::<Result<_>>()?;
            Ok(cache.entry(on).or_insert_with_key(|on| Arc::new(parts.iter().zip(on).filter(|(_, on)| **on).map(|((_, c), _)| c.clone()).collect())).clone())
        })
        .collect()
    }

    fn choice(&mut self, v: &Value) -> Result<Choice> {
        variants(v)?
            .into_iter()
            .map(|v| {
                let key = (v.model, v.x, v.y, v.z, v.uvlock);
                if let Some(m) = self.baked.get(&key) {
                    return Ok((v.weight, m.clone()));
                }
                let m = Arc::new(self.model(&key.0, rotation(key.1, key.2, key.3), key.4).with_context(|| format!("model {}", key.0))?);
                self.baked.insert(key, m.clone());
                Ok((v.weight, m))
            })
            .collect()
    }

    fn load(&mut self, id: &str) -> Result<Arc<RawModel>> {
        if let Some(m) = self.raw.get(id) {
            return Ok(m.clone());
        }
        let (ns, path) = split_id(id);
        let m: RawModel = serde_json::from_value(self.src.json(&format!("assets/{ns}/models/{path}.json"))?).with_context(|| format!("model {id}"))?;
        let m = Arc::new(m);
        self.raw.insert(id.to_string(), m.clone());
        Ok(m)
    }

    /// A model and its parents, child first, so the nearest definition of each field wins.
    pub(crate) fn chain(&mut self, id: &str) -> Result<Vec<Arc<RawModel>>> {
        let mut chain = vec![self.load(id)?];
        while let Some(p) = chain.last().unwrap().parent.clone().filter(|p| !p.contains("builtin/")) {
            if chain.len() > 32 {
                bail!("parent chain is too long");
            }
            chain.push(self.load(&p)?);
        }
        Ok(chain)
    }

    pub(crate) fn model(&mut self, id: &str, rot: Mat3, uvlock: bool) -> Result<BakedModel> {
        let chain = self.chain(id)?;
        let ao = chain.iter().find_map(|m| m.ambientocclusion).unwrap_or(true);
        let mut out = BakedModel { quads: vec![], ao };
        let Some(elements) = chain.iter().find_map(|m| m.elements.as_ref()) else { return Ok(out) };
        for e in elements {
            for (side, face) in &e.faces {
                let dir = Dir::from_name(side).with_context(|| format!("bad face \"{side}\""))?;
                let face = Face::deserialize(face)?;
                let (sprite, translucent) = self.texture(&chain, &face.texture)?;
                let quad = self.quad(e, &face, dir, sprite, translucent, rot, uvlock)?;
                // Flat elements have edge faces with no area, which the game leaves out.
                if (quad.pos[1] - quad.pos[0]).cross(quad.pos[2] - quad.pos[0]).length_squared() > 1e-12 {
                    out.quads.push(quad);
                }
            }
        }
        Ok(out)
    }

    /// Follows `#name` references to a sprite, and whether it is forced to blend.
    pub(crate) fn texture(&mut self, chain: &[Arc<RawModel>], name: &str) -> Result<(SpriteId, bool)> {
        // A face always refers to a texture slot, even when the '#' is left out.
        let mut name = format!("#{}", name.trim_start_matches('#'));
        let mut translucent = false;
        for _ in 0..32 {
            let Some(key) = name.strip_prefix('#') else {
                let (ns, path) = split_id(&name);
                let full = format!("{ns}:{path}");
                let id = match self.atlas.find(&full) {
                    Some(id) => id,
                    None => {
                        let img = self.src.texture(&full)?;
                        self.atlas.insert(&full, &img)
                    }
                };
                return Ok((id, translucent));
            };
            let v = chain.iter().find_map(|m| m.textures.get(key)).with_context(|| format!("texture #{key} is not defined"))?;
            name = match v {
                Value::String(s) => s.clone(),
                o => {
                    translucent |= o.get("force_translucent").and_then(Value::as_bool).unwrap_or(false);
                    o.get("sprite").and_then(Value::as_str).context("texture has no sprite")?.to_string()
                }
            };
        }
        bail!("texture reference loop at {name}")
    }

    #[allow(clippy::too_many_arguments)]
    fn quad(&self, e: &Element, f: &Face, dir: Dir, sprite: SpriteId, translucent: bool, rot: Mat3, uvlock: bool) -> Result<BakedQuad> {
        let (lo, hi) = (Vec3::from(e.from), Vec3::from(e.to));
        let uv = f.uv.unwrap_or_else(|| default_uv(lo, hi, dir));
        let element = e.rotation.as_ref().map(element_rotation).transpose()?;
        let locked = uvlock.then(|| uv_lock(rot, dir));
        let (mut pos, mut uvs) = ([Vec3::ZERO; 4], [[0.0; 2]; 4]);
        for i in 0..4 {
            let mut p = corner(dir, i, lo, hi) / 16.0;
            if let Some((m, origin)) = element {
                p = m * (p - origin) + origin;
            }
            pos[i] = rot * (p - 0.5) + 0.5;
            let j = (i + f.rotation as usize / 90) % 4;
            let t = [if j < 2 { uv[0] } else { uv[2] } / 16.0, if j == 0 || j == 3 { uv[1] } else { uv[3] } / 16.0];
            uvs[i] = locked.map_or(t, |l| l(t));
        }
        let normal = (pos[1] - pos[0]).cross(pos[2] - pos[0]).normalize_or_zero();
        let facing = nearest_dir(normal).unwrap_or(Dir::Up);
        let layer = if translucent { Layer::Translucent } else { self.transparency(sprite, uv) };
        let cull = match &f.cullface {
            Some(c) => {
                let c = Dir::from_name(if c == "bottom" { "down" } else if c == "top" { "up" } else { c }).with_context(|| format!("bad cullface \"{c}\""))?;
                nearest_dir(rot * c.offset().as_vec3())
            }
            None => None,
        };
        Ok(BakedQuad { pos, uv: uvs, sprite, dir: facing, cull, tint: u8::try_from(f.tintindex).ok(), shade: e.shade_direction_override.as_deref().and_then(Dir::from_name), emission: e.light_emission, layer })
    }

    /// Whether the used part of a texture is opaque, has holes, or blends.
    fn transparency(&self, id: SpriteId, uv: [f32; 4]) -> Layer {
        let s = self.atlas.sprite(id);
        let range = |a: f32, b: f32, n: u32| {
            let lo = (a.min(b) / 16.0 * n as f32).floor().max(0.0) as u32;
            let hi = (a.max(b) / 16.0 * n as f32).ceil() as u32;
            lo.min(n - 1)..hi.clamp(lo.min(n - 1) + 1, n)
        };
        let mut layer = Layer::Solid;
        for y in range(uv[1], uv[3], s.h) {
            for x in range(uv[0], uv[2], s.w) {
                match self.atlas.pixel(id, x, y)[3] {
                    255 => {}
                    0 => layer = layer.max(Layer::Cutout),
                    _ => return Layer::Translucent,
                }
            }
        }
        layer
    }
}

/// Blockstate rotation in degrees. Positive angles turn clockwise, as in the JSON files.
fn rotation(x: u32, y: u32, z: u32) -> Mat3 {
    let r = |d: u32| -(d as f32).to_radians();
    let m = Mat3::from_rotation_y(r(y)) * Mat3::from_rotation_x(r(x)) * Mat3::from_rotation_z(r(z));
    // Quarter turns only, so snap away rounding error.
    Mat3::from_cols(m.x_axis.round(), m.y_axis.round(), m.z_axis.round())
}

fn element_rotation(r: &Rotation) -> Result<(Mat3, Vec3)> {
    // Cosine is derived from sine as the game's maths library does. At exactly 45 degrees the
    // rounding decides which axis a face counts as pointing along, and so how it is shaded.
    let a = r.angle.to_radians();
    let sin = (a as f64).sin() as f32;
    let cos = (1.0 - sin * sin).sqrt() * if a.abs() > std::f32::consts::FRAC_PI_2 { -1.0 } else { 1.0 };
    let m = match r.axis.as_deref() {
        Some("x") => Mat3::from_cols_array(&[1., 0., 0., 0., cos, sin, 0., -sin, cos]),
        Some("y") => Mat3::from_cols_array(&[cos, 0., -sin, 0., 1., 0., sin, 0., cos]),
        Some("z") => Mat3::from_cols_array(&[cos, sin, 0., -sin, cos, 0., 0., 0., 1.]),
        None => Mat3::from_quat(Quat::from_euler(EulerRot::ZYX, r.z.to_radians(), r.y.to_radians(), r.x.to_radians())),
        Some(o) => bail!("bad rotation axis \"{o}\""),
    };
    let scale = if r.rescale {
        // Stretch each axis so the rotated element still spans the full block.
        Vec3::from_array([0, 1, 2].map(|i| 1.0 / m.col(i).abs().max_element()))
    } else {
        Vec3::ONE
    };
    Ok((m * Mat3::from_diagonal(scale), Vec3::from(r.origin) / 16.0))
}

/// Corner `i` of a box face, in the game's vertex order.
fn corner(dir: Dir, i: usize, lo: Vec3, hi: Vec3) -> Vec3 {
    // One digit per axis: 0 takes the low side, 1 the high side.
    let table: [[u8; 3]; 4] = match dir {
        Dir::Down => [[0, 0, 1], [0, 0, 0], [1, 0, 0], [1, 0, 1]],
        Dir::Up => [[0, 1, 0], [0, 1, 1], [1, 1, 1], [1, 1, 0]],
        Dir::North => [[1, 1, 0], [1, 0, 0], [0, 0, 0], [0, 1, 0]],
        Dir::South => [[0, 1, 1], [0, 0, 1], [1, 0, 1], [1, 1, 1]],
        Dir::West => [[0, 1, 0], [0, 0, 0], [0, 0, 1], [0, 1, 1]],
        Dir::East => [[1, 1, 1], [1, 0, 1], [1, 0, 0], [1, 1, 0]],
    };
    let pick = |a: usize| if table[i][a] == 1 { hi[a] } else { lo[a] };
    Vec3::new(pick(0), pick(1), pick(2))
}

fn default_uv(lo: Vec3, hi: Vec3, dir: Dir) -> [f32; 4] {
    match dir {
        Dir::Down => [lo.x, 16.0 - hi.z, hi.x, 16.0 - lo.z],
        Dir::Up => [lo.x, lo.z, hi.x, hi.z],
        Dir::North => [16.0 - hi.x, 16.0 - hi.y, 16.0 - lo.x, 16.0 - lo.y],
        Dir::South => [lo.x, 16.0 - hi.y, hi.x, 16.0 - lo.y],
        Dir::West => [lo.z, 16.0 - hi.y, hi.z, 16.0 - lo.y],
        Dir::East => [16.0 - hi.z, 16.0 - hi.y, 16.0 - lo.z, 16.0 - lo.y],
    }
}

/// Directions in which u and v grow on an unrotated face.
fn uv_axes(dir: Dir) -> (Vec3, Vec3) {
    match dir {
        Dir::Down => (Vec3::X, Vec3::NEG_Z),
        Dir::Up => (Vec3::X, Vec3::Z),
        Dir::North => (Vec3::NEG_X, Vec3::NEG_Y),
        Dir::South => (Vec3::X, Vec3::NEG_Y),
        Dir::West => (Vec3::Z, Vec3::NEG_Y),
        Dir::East => (Vec3::NEG_Z, Vec3::NEG_Y),
    }
}

/// Keeps textures aligned to the world when a model is rotated.
fn uv_lock(rot: Mat3, dir: Dir) -> impl Fn([f32; 2]) -> [f32; 2] + Copy {
    let (u, v) = uv_axes(dir);
    let (tu, tv) = uv_axes(nearest_dir(rot * dir.offset().as_vec3()).unwrap());
    let (u, v) = (rot * u, rot * v);
    move |t| {
        let p = u * (t[0] - 0.5) + v * (t[1] - 0.5);
        [p.dot(tu) + 0.5, p.dot(tv) + 0.5]
    }
}

pub fn nearest_dir(n: Vec3) -> Option<Dir> {
    let mut best = None;
    let mut score = 0.0;
    for d in Dir::ALL {
        let dot = n.dot(d.offset().as_vec3());
        if dot > score {
            (best, score) = (Some(d), dot);
        }
    }
    best
}

fn matches(reg: &Registry, s: StateId, when: &Value) -> Result<bool> {
    let o = when.as_object().context("bad multipart condition")?;
    let list = |v: &Value| -> Result<Vec<bool>> { v.as_array().context("expected a list of conditions")?.iter().map(|w| matches(reg, s, w)).collect() };
    let mut ok = true;
    for (k, v) in o {
        ok &= match k.as_str() {
            "OR" => list(v)?.into_iter().any(|b| b),
            "AND" => list(v)?.into_iter().all(|b| b),
            _ => {
                let have = reg.get(s, k).with_context(|| format!("no property \"{k}\""))?;
                let want = v.as_str().map(String::from).unwrap_or_else(|| v.to_string());
                match want.strip_prefix('!') {
                    Some(not) => !not.split('|').any(|w| w == have),
                    None => want.split('|').any(|w| w == have),
                }
            }
        };
    }
    Ok(ok)
}
