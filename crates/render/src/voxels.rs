//! A coarse copy of the build for tracing light: one average colour and density per block.
use crate::mesh::{Mesher, rgb};
use aib_assets::{Atlas, SpriteId};
use aib_core::{Dir, IVec3, StateId, World};
use rustc_hash::FxHashMap;

/// How far a light source reaches, in blocks. One section, so neighbouring cells cover it.
const REACH: i32 = 16;
/// Most lights a section considers. Crowded areas use an even share, scaled up to match.
const MOST: usize = 128;

#[derive(Default)]
pub struct Voxels {
    /// First section of the grid, one outside the build on every side.
    pub lo: IVec3,
    pub dim: IVec3,
    pub bounds: (IVec3, IVec3),
    /// Per section: 0 when empty, otherwise the brick number plus one.
    pub grid: Vec<u32>,
    /// Two block states per number.
    pub bricks: Vec<u32>,
    /// Per block state: linear colour and density, then emitted light.
    pub materials: Vec<[f32; 8]>,
    /// Per section: first entry in `light_ids`, how many, and a scale.
    pub cells: Vec<[u32; 4]>,
    pub light_ids: Vec<u32>,
    /// Block position, then colour.
    pub lights: Vec<[f32; 8]>,
}

fn linear(c: [f32; 3]) -> [f32; 3] {
    c.map(|v| v.max(0.0).powf(2.2))
}

/// The colour of a sprite's bright parts, so a torch glows like its flame and not its stick.
fn glow(atlas: &Atlas, id: SpriteId) -> [f32; 3] {
    let s = atlas.sprite(id);
    let (mut sum, mut weight) = ([0.0; 3], 1e-6);
    for (x, y) in (0..s.h).flat_map(|y| (0..s.w).map(move |x| (x, y))) {
        let p = atlas.pixel(id, x, y).map(|v| v as f32 / 255.0);
        let w = p[3] * p[0].max(p[1]).max(p[2]).powi(6);
        let c = linear([p[0], p[1], p[2]]);
        (0..3).for_each(|i| sum[i] += c[i] * w);
        weight += w;
    }
    sum.map(|c| c / weight)
}

impl Voxels {
    pub fn build(m: &Mesher, world: &World) -> Voxels {
        let Some(bounds) = world.bounds() else { return Voxels::default() };
        let (lo, hi) = (IVec3::from_array(bounds.0.to_array().map(|v| v.div_euclid(16) - 1)), IVec3::from_array(bounds.1.to_array().map(|v| v.div_euclid(16) + 1)));
        let dim = hi - lo + 1;
        let cell = |k: IVec3| ((k.y - lo.y) * dim.z * dim.x + (k.z - lo.z) * dim.x + k.x - lo.x) as usize;
        let mut v = Voxels { lo, dim, bounds, grid: vec![0; dim.element_product() as usize], ..Default::default() };
        let mut seen: FxHashMap<StateId, [f32; 8]> = FxHashMap::default();
        let mut sprites = FxHashMap::default();
        let mut near: Vec<Vec<u32>> = vec![vec![]; v.grid.len()];
        for (k, sec) in world.sections() {
            if sec.uniform() == Some(StateId::AIR) {
                continue;
            }
            v.grid[cell(k)] = (v.bricks.len() / 2048 + 1) as u32;
            for i in 0..4096 {
                let s = sec.get(i);
                if i % 2 == 0 { v.bricks.push(s.0 as u32) } else { *v.bricks.last_mut().unwrap() |= (s.0 as u32) << 16 }
                if s == StateId::AIR {
                    continue;
                }
                let mat = *seen.entry(s).or_insert_with(|| material(m, s, &mut sprites));
                let p = k * 16 + aib_core::world::local_pos(i);
                if mat[4] + mat[5] + mat[6] <= 0.0 || Dir::ALL.iter().all(|d| {
                    let n = world.get(p + d.offset());
                    n == s && m.reg.info(s).solid_render || n != s && m.reg.info(n).solid_render
                }) {
                    continue;
                }
                let id = v.lights.len() as u32;
                let at = (p - lo * 16).as_vec3();
                v.lights.push([at.x, at.y, at.z, 0.0, mat[4], mat[5], mat[6], 0.0]);
                for n in aib_core::world::iter_box((p - REACH).div_euclid(IVec3::splat(16)).max(lo), (p + REACH).div_euclid(IVec3::splat(16)).min(hi)) {
                    near[cell(n)].push(id);
                }
            }
        }
        v.materials = vec![[0.0; 8]; seen.keys().map(|s| s.0 as usize + 1).max().unwrap_or(1)];
        for (s, mat) in seen {
            v.materials[s.0 as usize] = mat;
        }
        for list in near {
            let step = list.len().div_ceil(MOST).max(1);
            let first = v.light_ids.len();
            v.light_ids.extend(list.iter().step_by(step));
            let n = v.light_ids.len() - first;
            v.cells.push([first as u32, n as u32, (list.len() as f32 / n.max(1) as f32).to_bits(), 0]);
        }
        v
    }
}

fn material(m: &Mesher, s: StateId, sprites: &mut FxHashMap<SpriteId, ([f32; 3], f32)>) -> [f32; 8] {
    let info = m.reg.info(s);
    let (mut color, mut weight, mut area, mut shine) = ([0.0; 3], 0.0, 0.0, None);
    for choice in m.models.get(s) {
        for q in choice.iter().take(1).flat_map(|c| &c.1.quads) {
            let (avg, seen) = *sprites.entry(q.sprite).or_insert_with(|| m.atlas.average(q.sprite));
            let tint = q.tint.and_then(|i| info.tints.get(i as usize)).map_or([1.0; 3], |t| rgb(m.tints.color(t)));
            let a = (q.pos[1] - q.pos[0]).cross(q.pos[3] - q.pos[0]).length() * seen;
            let c = linear(std::array::from_fn(|i| avg[i] / 255.0 * tint[i]));
            (0..3).for_each(|i| color[i] += c[i] * a);
            weight += a;
            area += a;
            if info.light > 0 && shine.is_none_or(|(_, best)| a > best) {
                shine = Some((q.sprite, a));
            }
        }
    }
    let mut color = if weight > 0.0 { color.map(|c| c / weight) } else { [0.3, 0.24, 0.18] };
    let mut density = if info.air || info.invisible && info.special.is_none() { 0.0 } else if info.solid_render { 1.0 } else if weight > 0.0 { (area / 6.0).min(0.95) } else { 0.4 };
    let mut light = shine.map_or([1.0, 0.75, 0.45], |(id, _)| glow(m.atlas, id));
    if let Some(f) = &info.fluid {
        if f.id.contains("lava") {
            (color, density, light) = ([0.8, 0.25, 0.03], 1.0, [1.0, 0.33, 0.06]);
        } else if weight == 0.0 {
            (color, density) = ([0.03, 0.1, 0.25], 0.5);
        }
    }
    let top = light[0].max(light[1]).max(light[2]).max(1e-3);
    let power = (info.light as f32 / 15.0).powi(2);
    let [r, g, b] = light.map(|c| c / top * power);
    [color[0], color[1], color[2], density, r, g, b, 0.0]
}
