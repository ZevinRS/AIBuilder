//! Choosing which block goes where: single blocks, weighted mixes and gradients.
use aib_core::{IVec3, Registry, StateId};
use anyhow::{Context, Result, bail};
use glam::Vec3;

#[derive(Clone, Debug)]
pub enum Palette {
    One(StateId),
    /// Blocks with weights, grouped into patches about `scale` blocks across. 0 picks every block
    /// by itself, which looks like static on large surfaces.
    Mix { items: Vec<(f32, Palette)>, scale: f32, cells: bool, seed: u32 },
    /// Blends through a list from one point to another. `dither` controls how ragged the bands are.
    Gradient { from: Vec3, to: Vec3, items: Vec<Palette>, dither: f32, seed: u32 },
    /// Level layers with a thickness each, repeating upwards. `wander` bends them by that many blocks.
    Bands { items: Vec<(f32, Palette)>, wander: f32, seed: u32 },
}

/// Patch size of a mix that does not give one.
pub const PATCH: f32 = 3.0;

impl Palette {
    /// Parses `stone`, `stone, andesite`, or `3 stone, 1 andesite[..]` (percent signs are fine too).
    pub fn parse(reg: &Registry, text: &str) -> Result<Palette> {
        let mut items = vec![];
        for part in split_list(text) {
            let (weight, name) = match part.split_once(char::is_whitespace) {
                Some((w, n)) if w.trim_end_matches('%').parse::<f32>().is_ok() => (w.trim_end_matches('%').parse()?, n),
                _ => (1.0, part),
            };
            if weight <= 0.0 {
                bail!("weight must be above 0 in \"{part}\"");
            }
            items.push((weight, Palette::One(reg.parse_state(name)?)));
        }
        match items.len() {
            0 => bail!("empty block name"),
            1 => Ok(items.pop().unwrap().1),
            _ => Ok(Palette::Mix { items, scale: PATCH, cells: false, seed: 0 }),
        }
    }

    pub fn pick(&self, p: IVec3) -> StateId {
        match self {
            Palette::One(s) => *s,
            Palette::Mix { items, scale, cells, seed } => {
                let total: f32 = items.iter().map(|i| i.0).sum();
                let r = match *scale > 0.0 {
                    true if *cells => voronoi(p.as_vec3() / *scale, *seed).0,
                    true => perlin(p.as_vec3() / *scale, *seed, 2),
                    false => hash(p, *seed),
                };
                let mut n = r * total;
                for (w, i) in items {
                    n -= w;
                    if n < 0.0 {
                        return i.pick(p);
                    }
                }
                items.last().unwrap().1.pick(p)
            }
            Palette::Gradient { from, to, items, dither, seed } => {
                let d = *to - *from;
                let t = (p.as_vec3() - *from).dot(d) / d.length_squared().max(1e-6);
                let i = t.clamp(0.0, 1.0) * items.len() as f32 + (perlin(p.as_vec3() / 2.5, *seed, 2) - 0.5) * dither;
                items[(i.floor().max(0.0) as usize).min(items.len() - 1)].pick(p)
            }
            Palette::Bands { items, wander, seed } => {
                let total: f32 = items.iter().map(|i| i.0).sum();
                let bend = (perlin(Vec3::new(p.x as f32, 0.0, p.z as f32) / 30.0, *seed, 2) - 0.5) * 2.0 * wander;
                let mut n = (p.y as f32 + bend + 0.5).rem_euclid(total);
                for (w, i) in items {
                    n -= w;
                    if n < 0.0 {
                        return i.pick(p);
                    }
                }
                items.last().unwrap().1.pick(p)
            }
        }
    }

    pub fn single(&self) -> Option<StateId> {
        if let Palette::One(s) = self { Some(*s) } else { None }
    }

    /// Changes every block this palette can produce.
    pub fn map(&self, f: &dyn Fn(StateId) -> StateId) -> Palette {
        match self {
            Palette::One(s) => Palette::One(f(*s)),
            Palette::Mix { items, scale, cells, seed } => Palette::Mix { items: items.iter().map(|(w, p)| (*w, p.map(f))).collect(), scale: *scale, cells: *cells, seed: *seed },
            Palette::Gradient { from, to, items, dither, seed } => Palette::Gradient { from: *from, to: *to, items: items.iter().map(|p| p.map(f)).collect(), dither: *dither, seed: *seed },
            Palette::Bands { items, wander, seed } => Palette::Bands { items: items.iter().map(|(w, p)| (*w, p.map(f))).collect(), wander: *wander, seed: *seed },
        }
    }
}

/// Splits on commas that are not inside `[...]`.
pub fn split_list(text: &str) -> Vec<&str> {
    let mut depth = 0;
    text.split(|c| {
        depth += i32::from(c == '[') - i32::from(c == ']');
        c == ',' && depth == 0
    })
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .collect()
}

/// Small plants that grow by themselves, unlike crops someone planted.
fn wild(b: &aib_core::registry::Block) -> bool {
    b.is("VegetationBlock") && !["CropBlock", "StemBlock", "AttachedStemBlock", "NetherWartBlock"].iter().any(|c| b.is(c))
}

/// Which existing blocks an operation may change.
#[derive(Clone)]
pub struct Mask(Vec<u64>);

impl Mask {
    /// `air`, `solid`, block names, `#stairs` for a kind of block, `red_wool*` for a pattern, and `!` in front
    /// to exclude. A leading `!` covers the whole list; after names without one, it takes away from them.
    pub fn parse(reg: &Registry, text: &str) -> Result<Mask> {
        let all = split_list(text);
        if !text.trim().starts_with('!') && all.iter().any(|n| n.starts_with('!')) {
            let (out, keep): (Vec<&str>, Vec<&str>) = all.into_iter().partition(|n| n.starts_with('!'));
            let mut m = Mask::parse(reg, &keep.join(","))?;
            for n in out {
                let not = Mask::parse(reg, n)?;
                m.0.iter_mut().zip(&not.0).for_each(|(a, b)| *a &= b);
            }
            return Ok(m);
        }
        let mut m = Mask(vec![0; reg.states.len().div_ceil(64)]);
        let (exclude, text) = match text.trim().strip_prefix('!') {
            Some(t) => (true, t),
            None => (false, text),
        };
        for name in split_list(text) {
            match name.strip_prefix('!').unwrap_or(name) {
                "air" => (0..reg.states.len()).filter(|&i| reg.states[i].air).for_each(|i| m.add(i)),
                "solid" => (0..reg.states.len()).filter(|&i| reg.states[i].full_cube).for_each(|i| m.add(i)),
                // Flowers and other small plants too, or they are left behind in holes in floors.
                "replaceable" => (0..reg.states.len()).filter(|&i| reg.states[i].replaceable || !reg.states[i].blocks_motion && wild(reg.block(StateId(i as u16)))).for_each(|i| m.add(i)),
                n if n.contains('*') => {
                    let (a, z) = n.trim_start_matches("minecraft:").split_once('*').unwrap();
                    let fits = |b: &str| b.len() >= a.len() + z.len() && b.starts_with(a) && b.ends_with(z);
                    let mut any = false;
                    for b in reg.blocks.iter().filter(|b| fits(b.short())) {
                        (b.first..b.first + b.count).for_each(|i| m.add(i as usize));
                        any = true;
                    }
                    if !any {
                        bail!("no block names match \"{n}\"");
                    }
                }
                n if n.starts_with('#') => {
                    let suffix = n[1..].trim_end_matches('s');
                    let mut any = false;
                    for b in reg.blocks.iter().filter(|b| b.short().trim_end_matches('s').ends_with(suffix)) {
                        (b.first..b.first + b.count).for_each(|i| m.add(i as usize));
                        any = true;
                    }
                    if !any {
                        bail!("no blocks end in \"{suffix}\"");
                    }
                }
                n if n.contains('[') => {
                    let (want, base) = (reg.parse_state(n)?, reg.find(n.split('[').next().unwrap()).unwrap());
                    let keys: Vec<&str> = n[n.find('[').unwrap() + 1..n.len() - 1].split(',').filter_map(|p| p.split_once('=')).map(|p| p.0.trim()).collect();
                    for i in base.first..base.first + base.count {
                        if keys.iter().all(|k| reg.get(StateId(i), k) == reg.get(want, k)) {
                            m.add(i as usize);
                        }
                    }
                }
                n => {
                    reg.parse_state(n)?;
                    let b = reg.find(n).context("unknown block")?;
                    (b.first..b.first + b.count).for_each(|i| m.add(i as usize));
                }
            }
        }
        if exclude {
            m.0.iter_mut().for_each(|w| *w = !*w);
        }
        Ok(m)
    }

    fn add(&mut self, i: usize) {
        self.0[i / 64] |= 1 << (i % 64);
    }

    pub fn has(&self, s: StateId) -> bool {
        self.0[s.0 as usize / 64] >> (s.0 % 64) & 1 == 1
    }
}

/// Repeatable random number from 0 up to 1 for a position.
pub fn hash(p: IVec3, seed: u32) -> f32 {
    let mut h = seed.wrapping_mul(0x9e3779b9) ^ 0x5bd1e995;
    for v in [p.x, p.y, p.z] {
        h = (h ^ v as u32).wrapping_mul(0xcc9e2d51);
        h = (h ^ h >> 15).wrapping_mul(0x1b873593);
        h ^= h >> 13;
    }
    (h >> 8) as f32 / (1 << 24) as f32
}

/// Smooth noise from 0 to 1, with features about one unit across.
pub fn noise(p: Vec3, seed: u32) -> f32 {
    let (i, f) = (p.floor(), p - p.floor());
    let f = f * f * (3.0 - 2.0 * f);
    let i = i.as_ivec3();
    let mut v = 0.0;
    for c in 0..8 {
        let o = IVec3::new(c & 1, c >> 1 & 1, c >> 2);
        let w = Vec3::select(o.cmpeq(IVec3::ONE), f, 1.0 - f);
        v += hash(i + o, seed) * w.x * w.y * w.z;
    }
    v
}

/// Turned off the block grid, so patches do not line up with it.
fn turned(p: Vec3) -> Vec3 {
    let p = Vec3::new(0.8 * p.x + 0.6 * p.z, p.y, 0.8 * p.z - 0.6 * p.x);
    Vec3::new(p.x, 0.8 * p.y + 0.6 * p.z, 0.8 * p.z - 0.6 * p.y) + 0.37
}

fn gradient_noise(p: Vec3, seed: u32) -> f32 {
    let (i, f) = (p.floor().as_ivec3(), p - p.floor());
    let w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let mut v = 0.0;
    for c in 0..8 {
        let o = IVec3::new(c & 1, c >> 1 & 1, c >> 2);
        let k = Vec3::select(o.cmpeq(IVec3::ONE), w, 1.0 - w);
        let d = f - o.as_vec3();
        // The twelve edge directions of a cube.
        let h = (hash(i + o, seed) * 12.0) as u32;
        let (a, b) = [(d.x, d.y), (d.x, d.z), (d.y, d.z)][(h / 4) as usize % 3];
        v += (if h & 1 == 0 { a } else { -a } + if h & 2 == 0 { b } else { -b }) * k.x * k.y * k.z;
    }
    v
}

fn layered(p: Vec3, seed: u32, octaves: u32) -> f32 {
    let (mut v, mut size, mut much, mut all) = (0.0, 1.0, 1.0, 0.0);
    for o in 0..octaves {
        v += gradient_noise(p * size, seed.wrapping_add(o * 101)) * much;
        all += much;
        size *= 2.0;
        much *= 0.5;
    }
    v / all
}

/// Perlin noise from 0 up to 1, with features about one unit across and finer detail for each
/// extra octave. Evened out, so a quarter of all space is below 0.25 and weights stay true.
pub fn perlin(p: Vec3, seed: u32, octaves: u32) -> f32 {
    const N: usize = 256;
    static LEVELS: [std::sync::OnceLock<Vec<f32>>; 6] = [const { std::sync::OnceLock::new() }; 6];
    let octaves = octaves.clamp(1, 6);
    let levels = LEVELS[octaves as usize - 1].get_or_init(|| {
        let mut all: Vec<f32> = (0..N as i32 * 64).map(|i| layered(Vec3::new(i as f32 * 1.37, (i % 97) as f32 * 0.73, (i % 89) as f32 * 0.61), 7, octaves)).collect();
        all.sort_by(f32::total_cmp);
        (0..=N).map(|i| all[(i * 64).min(all.len() - 1)]).collect()
    });
    let v = layered(turned(p), seed, octaves);
    let i = levels.partition_point(|&l| l <= v).clamp(1, N);
    let (a, b) = (levels[i - 1], levels[i]);
    ((i as f32 - 1.0 + ((v - a) / (b - a).max(1e-9)).clamp(0.0, 1.0)) / N as f32).min(0.9999)
}

/// Voronoi cells about one unit across: a number from 0 up to 1 that is the same throughout a cell,
/// and how far inside the cell this is, 0 at its border.
pub fn voronoi(p: Vec3, seed: u32) -> (f32, f32) {
    let p = turned(p);
    let base = p.floor().as_ivec3();
    let (mut near, mut next, mut cell) = (f32::MAX, f32::MAX, base);
    for i in 0..27 {
        let c = base + IVec3::new(i % 3, i / 3 % 3, i / 9) - 1;
        let at = c.as_vec3() + Vec3::new(hash(c, seed ^ 0x11), hash(c, seed ^ 0x22), hash(c, seed ^ 0x33));
        let d = at.distance(p);
        if d < near {
            (next, near, cell) = (near, d, c);
        } else if d < next {
            next = d;
        }
    }
    (hash(cell, seed ^ 0x44), next - near)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_keeps_shares_true_and_forms_patches() {
        let n = 48;
        let all: Vec<IVec3> = (0..n * n * n).map(|i| IVec3::new(i % n, i / n % n, i / n / n) - 20).collect();
        let kinds: [(&str, &dyn Fn(IVec3) -> f32); 3] =
            [("perlin", &|p| perlin(p.as_vec3() / 3.0, 5, 2)), ("one octave", &|p| perlin(p.as_vec3() / 3.0, 5, 1)), ("cells", &|p| voronoi(p.as_vec3() / 3.0, 5).0)];
        for (name, f) in kinds {
            for share in [0.1, 0.25, 0.5, 0.75] {
                let got = all.iter().filter(|&&p| f(p) < share).count() as f32 / all.len() as f32;
                assert!((got - share).abs() < 0.04, "{name}: {got} below {share}");
            }
            // A chosen block should usually have a neighbour of its own kind; at random, 1 in 4 would.
            let chosen: Vec<_> = all.iter().filter(|&&p| f(p) < 0.25).collect();
            let paired = chosen.iter().filter(|&&&p| f(p + IVec3::X) < 0.25).count() as f32 / chosen.len() as f32;
            assert!(paired > 0.5, "{name}: {paired}");
        }
    }
}
