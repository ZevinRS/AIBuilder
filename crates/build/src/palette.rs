//! Choosing which block goes where: single blocks, weighted mixes and gradients.
use aib_core::{IVec3, Registry, StateId};
use anyhow::{Context, Result, bail};
use glam::Vec3;

#[derive(Clone, Debug)]
pub enum Palette {
    One(StateId),
    /// Blocks with weights. `scale` above 0 groups them into patches that size.
    Mix { items: Vec<(f32, Palette)>, scale: f32, seed: u32 },
    /// Blends through a list from one point to another. `dither` controls how ragged the bands are.
    Gradient { from: Vec3, to: Vec3, items: Vec<Palette>, dither: f32, seed: u32 },
}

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
            _ => Ok(Palette::Mix { items, scale: 0.0, seed: 0 }),
        }
    }

    pub fn pick(&self, p: IVec3) -> StateId {
        match self {
            Palette::One(s) => *s,
            Palette::Mix { items, scale, seed } => {
                let total: f32 = items.iter().map(|i| i.0).sum();
                let r = if *scale > 0.0 { spread(noise(p.as_vec3() / *scale, *seed)) } else { hash(p, *seed) };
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
                let i = t.clamp(0.0, 1.0) * items.len() as f32 + (hash(p, *seed) - 0.5) * dither;
                items[(i.floor().max(0.0) as usize).min(items.len() - 1)].pick(p)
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
            Palette::Mix { items, scale, seed } => Palette::Mix { items: items.iter().map(|(w, p)| (*w, p.map(f))).collect(), scale: *scale, seed: *seed },
            Palette::Gradient { from, to, items, dither, seed } => Palette::Gradient { from: *from, to: *to, items: items.iter().map(|p| p.map(f)).collect(), dither: *dither, seed: *seed },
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

/// Which existing blocks an operation may change.
#[derive(Clone)]
pub struct Mask(Vec<u64>);

impl Mask {
    /// `air`, `solid`, block names, `#stairs` for a kind of block, and `!` in front to exclude.
    pub fn parse(reg: &Registry, text: &str) -> Result<Mask> {
        let mut m = Mask(vec![0; reg.states.len().div_ceil(64)]);
        let (exclude, text) = match text.trim().strip_prefix('!') {
            Some(t) => (true, t),
            None => (false, text),
        };
        for name in split_list(text) {
            match name {
                "air" => (0..reg.states.len()).filter(|&i| reg.states[i].air).for_each(|i| m.add(i)),
                "solid" => (0..reg.states.len()).filter(|&i| reg.states[i].full_cube).for_each(|i| m.add(i)),
                "replaceable" => (0..reg.states.len()).filter(|&i| reg.states[i].replaceable).for_each(|i| m.add(i)),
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

/// Smooth noise bunches around the middle; this evens it out so weights stay meaningful.
fn spread(n: f32) -> f32 {
    let t = ((n - 0.5) * 1.9 + 0.5).clamp(0.0, 0.9999);
    t * t * (3.0 - 2.0 * t) * 0.35 + t * 0.65
}
