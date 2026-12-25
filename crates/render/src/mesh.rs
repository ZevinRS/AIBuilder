//! Builds the triangles for one section, with the game's face culling and smooth lighting.
use crate::light::Light;
use crate::special::Special;
use aib_assets::{Atlas, BakedModel, BakedQuad, BlockModels, Layer, SpriteId, atlas::PAGE};
use crate::biome::Columns;
use aib_core::world::{local_index, local_pos};
use aib_core::{Dir, IVec3, Registry, StateId, World, registry::Tint};
use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use rustc_hash::FxHashMap;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct Vertex {
    /// Position within the section, scaled so -8..24 fills the range. The last value is the
    /// atlas page, plus flags.
    pub pos: [u16; 4],
    pub uv: [u16; 2],
    pub color: [u8; 4],
    /// Block light, sky light, material (see [`material`]), and the shading already in `color`.
    pub light: [u8; 4],
}

pub const FLAG_CUTOUT: u16 = 0x100;

#[derive(Default)]
pub struct Mesh {
    pub opaque: Vec<Vertex>,
    pub translucent: Vec<Vertex>,
    /// Given to every face pushed from now on.
    pub material: u8,
}

/// Extra facts for shader mode: emitted light in the high half, kind of surface in the low half.
pub mod material {
    pub const WATER: u8 = 1;
    pub const GLASS: u8 = 2;
    /// Floating words, which cast no shadow.
    pub const TEXT: u8 = 3;
    pub const PLANT: u8 = 4;
}

/// One quad ready to be packed.
pub struct Quad {
    pub pos: [Vec3; 4],
    pub uv: [[f32; 2]; 4],
    pub sprite: SpriteId,
    pub color: [[f32; 4]; 4],
    /// The game's fixed shading, which shader mode replaces.
    pub shade: [f32; 4],
    /// Block and sky light, each 0..=15.
    pub light: [[f32; 2]; 4],
    pub layer: Layer,
}

impl Mesh {
    pub fn push(&mut self, atlas: &Atlas, q: &Quad) {
        let s = atlas.sprite(q.sprite);
        // The shader needs the size of the square the sprite sits in, to stay inside it.
        let slot = s.w.max(s.h).max(16).next_power_of_two().ilog2() as u16;
        let page = s.page as u16 | slot << 9 | if q.layer == Layer::Cutout { FLAG_CUTOUT } else { 0 };
        let out = if q.layer == Layer::Translucent { &mut self.translucent } else { &mut self.opaque };
        for i in 0..4 {
            let p = pack(q.pos[i]);
            // Pull in slightly so edges never sample the neighbouring sprite.
            let uv = |t: f32, at: u32, n: u32| {
                let px = (t.clamp(0.0, 1.0) * n as f32).clamp(0.02, n as f32 - 0.02);
                ((at as f32 + px) / PAGE as f32 * 65535.0).round() as u16
            };
            out.push(Vertex {
                pos: [p.x as u16, p.y as u16, p.z as u16, page],
                uv: [uv(q.uv[i][0], s.x, s.w), uv(q.uv[i][1], s.y, s.h)],
                color: std::array::from_fn(|c| ((q.color[i][c] * if c < 3 { q.shade[i] } else { 1.0 }).clamp(0.0, 1.0) * 255.0).round() as u8),
                light: [(q.light[i][0] * 17.0).round() as u8, (q.light[i][1] * 17.0).round() as u8, self.material, (q.shade[i].clamp(0.0, 1.0) * 255.0).round() as u8],
            });
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Tints {
    pub grass: u32,
    pub foliage: u32,
    pub dry_foliage: u32,
    pub water: u32,
}

impl Default for Tints {
    /// Plains.
    fn default() -> Self {
        Tints { grass: 0x91bd59, foliage: 0x77ab2f, dry_foliage: 0xa37546, water: 0x3f76e4 }
    }
}

impl Tints {
    pub(crate) fn color(&self, t: &Tint) -> u32 {
        match t {
            Tint::Color(c) => *c,
            Tint::Biome(b) => match b.as_str() {
                "grass" => self.grass,
                "foliage" => self.foliage,
                "dry_foliage" => self.dry_foliage,
                "water" => self.water,
                _ => 0xffffff,
            },
        }
    }
}

pub fn rgb(c: u32) -> [f32; 3] {
    [16, 8, 0].map(|s| (c >> s & 255) as f32 / 255.0)
}

/// Shading by face direction in the overworld.
pub fn cardinal(d: Dir) -> f32 {
    [0.5, 1.0, 0.8, 0.8, 0.6, 0.6][d as usize]
}

pub struct Mesher<'a> {
    pub reg: &'a Registry,
    pub models: &'a BlockModels,
    pub atlas: &'a Atlas,
    pub special: &'a Special,
    /// Of the commonest biome, for things that have no position.
    pub tints: Tints,
    biomes: Vec<Tints>,
}

impl<'a> Mesher<'a> {
    pub fn new(assets: &'a aib_assets::Assets, special: &'a Special, colors: &crate::biome::BiomeColors, world: &World) -> Mesher<'a> {
        let biomes = colors.of(world);
        Mesher { reg: &assets.registry, models: &assets.models, atlas: &assets.atlas, special, tints: biomes[crate::biome::commonest(world)], biomes }
    }
}

/// A section plus a one-block border, so lookups during meshing are plain array reads.
pub(crate) struct Pad {
    states: [StateId; 5832],
    light: [u8; 5832],
    pub(crate) tints: Columns,
}

fn pad_index(p: IVec3) -> usize {
    ((p.y + 1) * 324 + (p.z + 1) * 18 + p.x + 1) as usize
}

impl Pad {
    fn new(world: &World, light: &Light, key: IVec3) -> Box<Pad> {
        let mut pad = Box::new(Pad { states: [StateId::AIR; 5832], light: [0xf0; 5832], tints: Columns::Same(Tints::default()) });
        for n in aib_core::world::iter_box(IVec3::NEG_ONE, IVec3::ONE) {
            let (sec, lit) = (world.section(key + n), light.section(key + n));
            if sec.is_none() && lit.is_none() {
                continue;
            }
            let lo = (n * 16).max(IVec3::NEG_ONE);
            let hi = (n * 16 + 15).min(IVec3::splat(16));
            for p in aib_core::world::iter_box(lo, hi) {
                let (i, j) = (pad_index(p), local_index(p));
                if let Some(s) = sec {
                    pad.states[i] = s.get(j);
                }
                if let Some(l) = lit {
                    pad.light[i] = l[j];
                }
            }
        }
        pad
    }
    pub fn state(&self, p: IVec3) -> StateId {
        // Smooth lighting can look two blocks out; treat anything past the border as open.
        if p.cmplt(IVec3::NEG_ONE).any() || p.cmpgt(IVec3::splat(16)).any() { StateId::AIR } else { self.states[pad_index(p)] }
    }
    fn light(&self, p: IVec3) -> u8 {
        self.light[pad_index(p.clamp(IVec3::NEG_ONE, IVec3::splat(16)))]
    }
}

impl Mesher<'_> {
    pub fn section(&self, world: &World, light: &Light, key: IVec3) -> Mesh {
        let mut mesh = Mesh::default();
        let Some(sec) = world.section(key) else { return mesh };
        let mut pad = Pad::new(world, light, key);
        pad.tints = Columns::new(world, &self.biomes, key);
        let mut surfaces = FxHashMap::default();
        for i in 0..4096 {
            let s = sec.get(i);
            let info = self.reg.info(s);
            if info.air {
                continue;
            }
            let p = local_pos(i);
            let world_pos = key * 16 + p;
            let surface = *surfaces.entry(s).or_insert_with(|| self.surface(s));
            mesh.material = surface;
            if !info.invisible {
                self.block(&pad, &mut mesh, s, p, world_pos);
            }
            if let Some(f) = &info.fluid {
                mesh.material = if f.id.contains("lava") { 15 << 4 } else { material::WATER };
                self.fluid(&pad, &mut mesh, s, f, p);
            }
            if let Some(data) = sec.block_entities.get(&(i as u16))
                && self.reg.block(s).is("SignBlock")
            {
                mesh.material = 0;
                self.sign(&mut mesh, s, p.as_vec3(), data, split(self.light_at(&pad, p)));
            }
            if let Some(m) = info.special {
                mesh.material = surface;
                let l = pad.light(p);
                let own = [(l & 15) as f32, (l >> 4) as f32];
                self.special.emit(self, &mut mesh, m, s, p.as_vec3(), world_pos, sec.block_entities.get(&(i as u16)).map(|v| &**v), own);
            }
        }
        mesh
    }

    fn surface(&self, s: StateId) -> u8 {
        let info = self.reg.info(s);
        let name = self.reg.block(s).short();
        let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
        let kind = if name.ends_with("glass") || name.ends_with("glass_pane") || has(&["ice", "slime_block", "honey_block"]) {
            material::GLASS
        } else if info.offset.is_some() {
            material::PLANT
        } else {
            0
        };
        info.light << 4 | kind
    }

    fn block(&self, pad: &Pad, mesh: &mut Mesh, s: StateId, p: IVec3, world_pos: IVec3) {
        let parts = self.models.get(s);
        if parts.is_empty() {
            return;
        }
        let info = self.reg.info(s);
        let mut anchor = world_pos;
        if self.reg.get(s, "half") == Some("upper") {
            anchor.y -= 1; // both halves of tall plants share a random choice
        }
        let seed = position_seed(anchor);
        let offset = match info.offset.as_deref() {
            Some(kind) => {
                let l = position_seed(IVec3::new(world_pos.x, 0, world_pos.z));
                let part = |shift: i64| ((l >> shift & 15) as f32 / 15.0 - 0.5) * 0.5;
                let y = if kind == "xyz" { ((l >> 4 & 15) as f32 / 15.0 - 1.0) * 0.2 } else { 0.0 };
                Vec3::new(part(0).clamp(-info.offset_max, info.offset_max), y, part(8).clamp(-info.offset_max, info.offset_max))
            }
            None => Vec3::ZERO,
        };
        for choice in parts {
            let model = pick(choice, seed, parts.len() > 1);
            for q in &model.quads {
                if let Some(d) = q.cull
                    && !self.visible(s, pad.state(p + d.offset()), d)
                {
                    continue;
                }
                let mut tint = [1.0; 3];
                if let Some(i) = q.tint {
                    tint = info.tints.get(i as usize).map_or([1.0; 3], |t| rgb(pad.tints.at(p).color(t)));
                }
                let shade = cardinal(q.shade.unwrap_or(q.dir));
                let lit = if model.ao && info.light == 0 { self.smooth(pad, s, p, q) } else { self.flat(pad, s, p, q) };
                let emission = q.emission.max(if info.emissive { 15 } else { 0 }) as f32;
                mesh.push(self.atlas, &Quad {
                    pos: q.pos.map(|v| keep_gap(v) + p.as_vec3() + offset),
                    uv: q.uv,
                    sprite: q.sprite,
                    color: [[tint[0], tint[1], tint[2], 1.0]; 4],
                    shade: lit.map(|l| shade * l.0),
                    light: lit.map(|(_, l)| l.map(|v| v.max(emission))),
                    layer: q.layer,
                });
            }
        }
    }

    /// Whether the face of `s` towards `d` can be seen past its neighbour.
    pub fn visible(&self, s: StateId, neighbour: StateId, d: Dir) -> bool {
        let (a, b) = (self.reg.info(s), self.reg.info(neighbour));
        if b.solid_render {
            return false;
        }
        if a.block == b.block && a.skip >> d as u8 & 1 == 1 {
            return false;
        }
        if !b.occludes {
            return true;
        }
        let theirs = self.reg.face_masks[b.faces[d.opposite() as usize] as usize];
        let ours = self.reg.face_masks[a.faces[d as usize] as usize];
        if theirs == [0; 4] || ours == [0; 4] {
            return theirs != [u64::MAX; 4];
        }
        (0..4).any(|i| ours[i] & !theirs[i] != 0)
    }

    fn on_boundary(&self, s: StateId, q: &BakedQuad) -> bool {
        let axis = q.dir as usize / 2;
        let a = [1, 2, 0][axis];
        let edge = if q.dir as usize % 2 == 1 { 1.0 } else { 0.0 };
        q.pos.iter().all(|v| (v[a] - edge).abs() < 1e-4) || (self.reg.info(s).full_cube && q.cull == Some(q.dir))
    }

    fn flat(&self, pad: &Pad, s: StateId, p: IVec3, q: &BakedQuad) -> [(f32, [f32; 2]); 4] {
        let at = if self.on_boundary(s, q) { p + q.dir.offset() } else { p };
        [(1.0, split(self.light_at(pad, at))); 4]
    }

    pub(crate) fn light_at(&self, pad: &Pad, p: IVec3) -> u8 {
        let l = pad.light(p);
        let own = self.reg.info(pad.state(p)).light;
        l & 0xf0 | (l & 15).max(own)
    }

    /// The game's smooth lighting: each corner blends the four cells touching it.
    fn smooth(&self, pad: &Pad, s: StateId, p: IVec3, q: &BakedQuad) -> [(f32, [f32; 2]); 4] {
        let d = q.dir;
        // The two axes across the face, as pairs of opposite directions.
        let (ua, ub, va, vb) = match d {
            Dir::Down | Dir::Up => (Dir::West, Dir::East, Dir::North, Dir::South),
            Dir::North | Dir::South => (Dir::West, Dir::East, Dir::Down, Dir::Up),
            Dir::West | Dir::East => (Dir::North, Dir::South, Dir::Down, Dir::Up),
        };
        let boundary = self.on_boundary(s, q);
        let base = if boundary { p + d.offset() } else { p };
        let cell = |at: IVec3| (self.reg.info(pad.state(at)).ao, self.light_at(pad, at));
        let open = |at: IVec3| {
            let i = self.reg.info(pad.state(at));
            !i.view_block || i.damp == 0
        };
        let front = pad.state(p + d.offset());
        let center_light = if boundary || !self.reg.info(front).solid_render { self.light_at(pad, p + d.offset()) } else { self.light_at(pad, p) };
        let center = (cell(base).0, split(center_light));
        let edges = [ua, ub, va, vb].map(|e| {
            let at = base + e.offset();
            (cell(at), open(at + d.offset()))
        });
        let corner = |u: usize, v: usize| {
            let (eu, ev) = (edges[u], edges[2 + v]);
            // A corner hidden behind two blocks takes its light from the edge instead.
            let c = if eu.1 || ev.1 { cell(base + [ua, ub][u].offset() + [va, vb][v].offset()) } else { eu.0 };
            let ao = (eu.0.0 + ev.0.0 + c.0 + center.0) / 4.0;
            let part = |l: u8| if l == 0 { center.1 } else { split(l) };
            let (a, b, c) = (part(eu.0.1), part(ev.0.1), part(c.1));
            (ao, [0, 1].map(|i| (a[i] + b[i] + c[i] + center.1[i]) / 4.0))
        };
        let grid = [[corner(0, 0), corner(0, 1)], [corner(1, 0), corner(1, 1)]];
        let (ui, vi) = match d {
            Dir::Down | Dir::Up => (0, 2),
            Dir::North | Dir::South => (0, 1),
            Dir::West | Dir::East => (2, 1),
        };
        q.pos.map(|v| {
            let (u, v) = (v[ui].clamp(0.0, 1.0), v[vi].clamp(0.0, 1.0));
            let mix = |f: &dyn Fn(&(f32, [f32; 2])) -> f32| {
                let row = |r: &[(f32, [f32; 2]); 2]| f(&r[0]) * (1.0 - v) + f(&r[1]) * v;
                row(&grid[0]) * (1.0 - u) + row(&grid[1]) * u
            };
            (mix(&|c| c.0), [mix(&|c| c.1[0]), mix(&|c| c.1[1])])
        })
    }
}

pub(crate) fn split(l: u8) -> [f32; 2] {
    [(l & 15) as f32, (l >> 4) as f32]
}

/// The game's per-position random seed.
pub fn position_seed(p: IVec3) -> i64 {
    let l = (p.x.wrapping_mul(3129871)) as i64 ^ (p.z as i64).wrapping_mul(116129781) ^ p.y as i64;
    l.wrapping_mul(l).wrapping_mul(42317861).wrapping_add(l.wrapping_mul(11)) >> 16
}

/// Java's `Random`, so random block variants match the game.
struct JavaRandom(i64);

impl JavaRandom {
    fn new(seed: i64) -> Self {
        JavaRandom((seed ^ 0x5DEECE66D) & ((1 << 48) - 1))
    }
    fn next(&mut self, bits: u32) -> i32 {
        self.0 = self.0.wrapping_mul(0x5DEECE66D).wrapping_add(11) & ((1 << 48) - 1);
        (self.0 >> (48 - bits)) as i32
    }
    fn next_long(&mut self) -> i64 {
        ((self.next(32) as i64) << 32).wrapping_add(self.next(32) as i64)
    }
    fn next_int(&mut self, bound: i32) -> i32 {
        if bound & (bound - 1) == 0 {
            return ((bound as i64 * self.next(31) as i64) >> 31) as i32;
        }
        loop {
            let v = self.next(31);
            let r = v % bound;
            if v.wrapping_sub(r).wrapping_add(bound - 1) >= 0 {
                return r;
            }
        }
    }
}

fn pick(choice: &[(u32, std::sync::Arc<BakedModel>)], seed: i64, multipart: bool) -> &BakedModel {
    if choice.len() == 1 {
        return &choice[0].1;
    }
    let mut r = JavaRandom::new(seed);
    if multipart {
        r = JavaRandom::new(r.next_long());
    }
    let mut n = r.next_int(choice.iter().map(|c| c.0 as i32).sum());
    for (w, m) in choice {
        n -= *w as i32;
        if n < 0 {
            return m;
        }
    }
    &choice[0].1
}

/// Positions are stored as steps of 1/2048 block, starting 8 blocks before the section. Whole
/// blocks and pixels must be exact, or cracks open between neighbouring sections.
pub const STEPS: f32 = 2048.0;

fn pack(v: Vec3) -> Vec3 {
    ((v + 8.0) * STEPS).round().clamp(Vec3::ZERO, Vec3::splat(65535.0))
}

/// Some models float a face a thousandth of a pixel off the block's edge so it does not flicker
/// against the neighbour. Packed positions are too coarse for that, so widen such gaps to survive.
fn keep_gap(v: Vec3) -> Vec3 {
    const GAP: f32 = 0.001;
    let edge = (v * 16.0).round() / 16.0;
    let off = v - edge;
    // Smaller differences are rounding noise from turning the model.
    let tiny = off.abs().cmpgt(Vec3::splat(2e-5)) & off.abs().cmplt(Vec3::splat(3e-4));
    Vec3::select(tiny, edge + off.signum() * GAP, v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_meet_exactly() {
        for px in 0..=256 {
            let v = Vec3::splat(px as f32 / 16.0);
            assert_eq!(pack(v) / STEPS - 8.0, v);
        }
    }

    #[test]
    fn tiny_gaps_survive_packing() {
        for block in 0..16 {
            let b = block as f32;
            for px in [0.001, 0.002] {
                let v = keep_gap(Vec3::new(px / 16.0, 1.0 - px / 16.0, 0.5)) + b;
                let (lo, hi) = (pack(Vec3::splat(b)), pack(Vec3::splat(b + 1.0)));
                assert!(pack(v).x > lo.x && pack(v).y < hi.y, "block {block}, {px}: {v}");
                assert_eq!(v.z, 0.5 + b);
            }
        }
        let same = Vec3::new(1e-6, 1.0 - 1e-6, 0.01 / 16.0);
        assert_eq!(keep_gap(same), same);
    }
}
