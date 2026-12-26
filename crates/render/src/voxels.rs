//! A coarse copy of the build for tracing light: one average colour and density per block.
use crate::mesh::{Mesher, rgb};
use aib_assets::{Atlas, SpriteId, atlas::PAGE};
use aib_core::{Dir, IVec3, StateId, World};
use rustc_hash::FxHashMap;

/// How far a light source reaches, in blocks. One section, so neighbouring cells cover it.
const REACH: i32 = 16;
/// Numbers kept for each section.
const BRICK: usize = 2050;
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
    /// Per section, two entries of `materials` per number, 0 for air, then a bit for each
    /// 4x4x4 part that has anything in it.
    pub bricks: Vec<u32>,
    /// Every kind of block used, then the flat faces they are made of. See `Material` in the shader.
    pub materials: Vec<[f32; 16]>,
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
        let mut seen: FxHashMap<StateId, u32> = FxHashMap::default();
        let mut faces: Vec<[f32; 16]> = vec![];
        v.materials.push([0.0; 16]); // air
        let mut sprites = FxHashMap::default();
        let mut near: Vec<Vec<u32>> = vec![vec![]; v.grid.len()];
        for (k, sec) in world.sections() {
            if sec.uniform() == Some(StateId::AIR) {
                continue;
            }
            v.grid[cell(k)] = (v.bricks.len() / BRICK + 1) as u32;
            let mut parts = 0u64;
            for i in 0..4096 {
                let s = sec.get(i);
                let id = if s == StateId::AIR { 0 } else {
                    *seen.entry(s).or_insert_with(|| {
                        let mut mat = material(m, s, &mut sprites);
                        let own = flat_faces(m, s);
                        (mat[8], mat[9]) = (faces.len() as f32, own.len() as f32);
                        faces.extend(own);
                        v.materials.push(mat);
                        v.materials.len() as u32 - 1
                    })
                };
                if i % 2 == 0 { v.bricks.push(id) } else { *v.bricks.last_mut().unwrap() |= id << 16 }
                if id == 0 {
                    continue;
                }
                let l = aib_core::world::local_pos(i) / 4;
                parts |= 1 << (l.y * 16 + l.z * 4 + l.x);
                let mat = v.materials[id as usize];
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
            v.bricks.extend([parts as u32, (parts >> 32) as u32]);
        }
        let blocks = v.materials.len() as f32;
        v.materials.iter_mut().for_each(|mat| mat[8] += blocks);
        v.materials.extend(faces);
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

/// The faces of a block that lie square to the grid, for reflections to look at.
fn flat_faces(m: &Mesher, s: StateId) -> Vec<[f32; 16]> {
    let info = m.reg.info(s);
    if info.invisible {
        return vec![];
    }
    let mut out = vec![];
    for q in m.models.get(s).iter().flat_map(|c| c.iter().take(1)).flat_map(|c| &c.1.quads) {
        let normal = (q.pos[1] - q.pos[0]).cross(q.pos[2] - q.pos[0]).normalize_or_zero();
        let Some(axis) = (0..3).find(|a| normal[*a].abs() > 0.999) else { continue };
        let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
        let sprite = m.atlas.sprite(q.sprite);
        let uv = q.uv.map(|t| [(sprite.x as f32 + t[0] * sprite.w as f32) / PAGE as f32, (sprite.y as f32 + t[1] * sprite.h as f32) / PAGE as f32]);
        // How the texture moves along each side of the face.
        let mut per = [[0.0f32; 2]; 2];
        let mut square = true;
        for to in [1, 3] {
            let e = q.pos[to] - q.pos[0];
            let along = if e[a].abs() > e[b].abs() { 0 } else { 1 };
            let (len, off) = if along == 0 { (e[a], e[b]) } else { (e[b], e[a]) };
            square &= off.abs() < 1e-3 && len.abs() > 1e-4;
            per[along] = std::array::from_fn(|i| (uv[to][i] - uv[0][i]) / len);
        }
        if !square {
            continue;
        }
        let ends = |i: usize| (q.pos.iter().map(|p| p[i]).fold(f32::MAX, f32::min), q.pos.iter().map(|p| p[i]).fold(f32::MIN, f32::max));
        let ((a0, a1), (b0, b1)) = (ends(a), ends(b));
        let at: [f32; 2] = std::array::from_fn(|i| uv[0][i] - per[0][i] * q.pos[0][a] - per[1][i] * q.pos[0][b]);
        let slot = sprite.w.max(sprite.h).max(16).next_power_of_two().ilog2();
        let tint = q.tint.and_then(|i| info.tints.get(i as usize)).map_or([1.0; 3], |t| rgb(m.tints.color(t)));
        let code = axis as f32 * 2.0 + (normal[axis] > 0.0) as u8 as f32;
        out.push([a0, b0, a1, b1, at[0], at[1], per[0][0], per[0][1], per[1][0], per[1][1], (sprite.page | slot << 9) as f32, code, q.pos[0][axis], tint[0], tint[1], tint[2]]);
    }
    out
}

fn material(m: &Mesher, s: StateId, sprites: &mut FxHashMap<SpriteId, ([f32; 3], f32)>) -> [f32; 16] {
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
    let mut out = [0.0; 16];
    out[..8].copy_from_slice(&[color[0], color[1], color[2], density, r, g, b, info.light as f32 / 15.0]);
    out
}
