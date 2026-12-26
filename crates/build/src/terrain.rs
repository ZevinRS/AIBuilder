//! Land as a height map: sculpted as a whole, then turned into blocks.
use crate::palette::{Mask, Palette, hash, perlin};
use aib_core::transform::Turn;
use aib_core::world::{SIZE, Section, local_index, local_pos, section_of};
use aib_core::{IVec3, Registry, StateId, World};
use anyhow::{Result, bail};
use glam::{Vec2, Vec3};
use rayon::prelude::*;

/// Most columns in one piece of land.
const MOST: i64 = 6_000_000;

/// Natural ground, which reshaping may change. Anything else is taken for something built.
pub fn natural(reg: &Registry) -> Mask {
    const NAMES: &str = "stone granite diorite andesite tuff calcite dripstone_block deepslate sandstone red_sandstone terracotta basalt smooth_basalt blackstone netherrack end_stone obsidian magma_block ice packed_ice blue_ice \
        grass_block dirt coarse_dirt rooted_dirt podzol mycelium mud clay gravel sand red_sand moss_block pale_moss_block snow_block snow powder_snow soul_sand soul_soil dirt_path water lava \
        white_terracotta orange_terracotta yellow_terracotta brown_terracotta red_terracotta light_gray_terracotta gray_terracotta coal_ore iron_ore copper_ore";
    let known: Vec<&str> = NAMES.split_whitespace().filter(|n| reg.find(n).is_some()).collect();
    Mask::parse(reg, &format!("air, replaceable, {}", known.join(", "))).unwrap()
}

/// Where a brush works, and how softly.
#[derive(Clone, Debug)]
pub struct Area {
    pub form: Form,
    /// Blocks from the edge until the brush has its full effect.
    pub fade: f32,
    /// Blocks by which the outline wanders.
    pub rough: f32,
    pub seed: u32,
}

#[derive(Clone, Debug)]
pub enum Form {
    All,
    Oval { at: Vec2, r: Vec2, turn: f32 },
    Box { lo: Vec2, hi: Vec2 },
    Outline(Vec<Vec2>),
    Path { points: Vec<Vec2>, width: f32 },
}

/// The distance to a line through points, and how far along it the nearest spot is.
fn along(points: &[Vec2], p: Vec2) -> (f32, f32) {
    let (mut best, mut at) = (points.first().map_or(f32::MAX, |a| a.distance(p)), 0.0);
    for (i, w) in points.windows(2).enumerate() {
        let ab = w[1] - w[0];
        let t = ((p - w[0]).dot(ab) / ab.length_squared().max(1e-9)).clamp(0.0, 1.0);
        let d = (w[0] + ab * t).distance(p);
        if d < best {
            (best, at) = (d, i as f32 + t);
        }
    }
    (best, at)
}

impl Area {
    pub fn all() -> Area {
        Area { form: Form::All, fade: 0.0, rough: 0.0, seed: 0 }
    }

    /// Half the narrowest width, for brushes that should peak in the middle.
    pub fn reach(&self) -> f32 {
        match &self.form {
            Form::All => 0.0,
            Form::Oval { r, .. } => r.min_element(),
            Form::Box { lo, hi } => (*hi - *lo).min_element() / 2.0,
            Form::Outline(p) => {
                let (lo, hi) = p.iter().fold((Vec2::MAX, Vec2::MIN), |a, p| (a.0.min(*p), a.1.max(*p)));
                (hi - lo).min_element() / 2.0
            }
            Form::Path { width, .. } => width / 2.0,
        }
    }

    /// A box around the area, unless it is everywhere.
    pub fn bounds(&self) -> Option<(Vec2, Vec2)> {
        let around = |p: &[Vec2], by: f32| p.iter().fold((Vec2::MAX, Vec2::MIN), |a, p| (a.0.min(*p - by), a.1.max(*p + by)));
        let (lo, hi) = match &self.form {
            Form::All => return None,
            Form::Oval { at, r, .. } => around(&[*at], r.max_element()),
            Form::Box { lo, hi } => (*lo, *hi),
            Form::Outline(p) => around(p, 0.0),
            Form::Path { points, width } => around(points, width / 2.0),
        };
        Some((lo - self.rough - 1.0, hi + self.rough + 1.0))
    }

    /// Blocks inside the edge, negative outside.
    pub fn depth(&self, p: Vec2) -> f32 {
        let d = match &self.form {
            Form::All => return f32::MAX,
            Form::Oval { at, r, turn } => {
                let q = Vec2::from_angle(-turn).rotate(p - *at);
                let r = *r + 0.5;
                let (k, g) = ((q / r).length(), (q / (r * r)).length());
                if g == 0.0 { r.min_element() } else { k * (1.0 - k) / g }
            }
            Form::Box { lo, hi } => {
                let q = (p - (*lo + *hi) / 2.0).abs() - (*hi - *lo) / 2.0 - 0.5;
                -(q.max(Vec2::ZERO).length() + q.max_element().min(0.0))
            }
            Form::Outline(points) => {
                let mut inside = false;
                let mut d = f32::MAX;
                for i in 0..points.len() {
                    let (a, b) = (points[i], points[(i + 1) % points.len()]);
                    d = d.min(along(&[a, b], p).0);
                    if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
                        inside = !inside;
                    }
                }
                if inside { d + 0.5 } else { 0.5 - d }
            }
            Form::Path { points, width } => width / 2.0 - along(points, p).0,
        };
        if self.rough > 0.0 { d + (wobble(p, 6.0 + self.rough * 2.5, self.seed) - 0.5) * 2.0 * self.rough } else { d }
    }

    /// 0 at the edge, 1 where the brush has its full effect.
    pub fn weight(&self, p: Vec2) -> f32 {
        let d = self.depth(p);
        if d <= 0.0 {
            return 0.0;
        }
        let t = if self.fade > 0.0 { (d / self.fade).min(1.0) } else { 1.0 };
        t * t * (3.0 - 2.0 * t)
    }
}

fn wobble(p: Vec2, scale: f32, seed: u32) -> f32 {
    perlin(Vec3::new(p.x / scale, p.y / scale, 0.5), seed, 2)
}

#[derive(Clone)]
pub struct Land {
    pub x: i32,
    pub z: i32,
    pub w: usize,
    pub d: usize,
    /// Top of the ground, or NaN where there is none.
    pub h: Vec<f32>,
    /// Ground that was already there.
    was: Vec<f32>,
    /// Columns that something built stands on.
    held: Vec<bool>,
    water: Vec<f32>,
    /// Lowest block, where the land hangs in the air.
    under: Vec<f32>,
    paint: Vec<u16>,
    paints: Vec<Palette>,
    /// Surface blocks chosen column by column, or air for the usual one.
    pub skin: Vec<StateId>,
}

/// How to turn land into blocks.
pub struct Cover {
    pub top: Palette,
    pub soil: Palette,
    pub rock: Palette,
    pub bed: Palette,
    /// Soil thickness.
    pub deep: f32,
    /// Rise per block from which rock shows.
    pub steep: f32,
    /// Lowest layer of new land.
    pub bottom: Option<i32>,
    /// Blocks by which cliffs bulge and recede.
    pub overhang: f32,
    /// Surface blocks from a height upwards, highest last.
    pub above: Vec<(f32, Palette)>,
    /// Width of beaches.
    pub shore: f32,
    pub plants: Option<Palette>,
    pub density: f32,
    /// Height from which snow lies, in layers that smooth the steps of a slope.
    pub snow: Option<f32>,
    pub seed: u32,
}

/// What `build` needs to know about where the script is working.
pub struct Site<'a> {
    pub reg: &'a Registry,
    pub origin: IVec3,
    pub turn: Turn,
    pub may: &'a Mask,
}

impl Land {
    pub fn new(lo: (i32, i32), hi: (i32, i32), y: Option<f32>) -> Result<Land> {
        let (w, d) = ((hi.0 - lo.0 + 1) as i64, (hi.1 - lo.1 + 1) as i64);
        if w * d > MOST {
            bail!("{w} by {d} is too large for one piece of land; stay under about 2400 by 2400 and join several");
        }
        let n = (w * d) as usize;
        Ok(Land {
            x: lo.0,
            z: lo.1,
            w: w as usize,
            d: d as usize,
            h: vec![y.unwrap_or(f32::NAN); n],
            was: vec![f32::NAN; n],
            held: vec![false; n],
            water: vec![f32::NAN; n],
            under: vec![f32::NAN; n],
            paint: vec![0; n],
            paints: vec![],
            skin: vec![StateId::AIR; n],
        })
    }

    /// Takes the ground that is already built. `place` maps script positions to world positions.
    pub fn read(&mut self, reg: &Registry, world: &World, may: &Mask, place: &(dyn Fn(IVec3) -> IVec3 + Sync)) {
        let Some((lo, hi)) = world.bounds() else { return };
        let wet = |s: StateId| matches!(reg.block(s).short(), "water" | "lava");
        let (x0, z0, w) = (self.x, self.z, self.w);
        let shift = place(IVec3::ZERO).y;
        let all: Vec<(f32, bool, f32)> = (0..self.h.len())
            .into_par_iter()
            .map(|i| {
                let (mut held, mut water) = (false, f32::NAN);
                let c = place(IVec3::new(x0 + (i % w) as i32, 0, z0 + (i / w) as i32));
                let mut y = hi.y;
                while y >= lo.y {
                    let p = IVec3::new(c.x, y, c.z);
                    let Some(sec) = world.section(section_of(p)) else {
                        y = (y >> 4) * SIZE - 1;
                        continue;
                    };
                    let s = sec.get(local_index(p));
                    if wet(s) && water.is_nan() && reg.block(s).short() == "water" {
                        water = (y - shift) as f32;
                    } else if s != StateId::AIR && !wet(s) && crate::script::firm(reg, s) {
                        if may.has(s) {
                            return ((y - shift) as f32, held, water);
                        }
                        held = true;
                    }
                    y -= 1;
                }
                (f32::NAN, held, f32::NAN)
            })
            .collect();
        for (i, (h, held, water)) in all.into_iter().enumerate() {
            (self.h[i], self.was[i], self.held[i], self.water[i]) = (h, h, held, water);
        }
    }

    /// Eases the ground around a site to height `y`. `site` says which columns belong to it; those are
    /// left alone, and so is everything out of reach. Without `reach` it depends on the climb.
    pub fn meet(&mut self, site: &(dyn Fn(i32, i32) -> bool + Sync), y: f32, reach: Option<f32>, seed: u32) -> usize {
        let (w, d) = (self.w as i32, self.d as i32);
        let inside: Vec<bool> = (0..self.h.len()).into_par_iter().map(|i| site(self.x + i as i32 % w, self.z + i as i32 / w)).collect();
        // The nearest column of the site, passed on from neighbour to neighbour.
        let mut near: Vec<Option<IVec3>> = (0..self.h.len()).map(|i| inside[i].then(|| IVec3::new(i as i32 % w, 0, i as i32 / w))).collect();
        let far = |x: i32, z: i32, n: IVec3| (n - IVec3::new(x, 0, z)).length_squared();
        for back in [false, true, false, true] {
            for k in 0..self.h.len() {
                let i = if back { self.h.len() - 1 - k } else { k };
                let (x, z) = (i as i32 % w, i as i32 / w);
                let s = if back { 1 } else { -1 };
                for (dx, dz) in [(s, 0), (0, s), (s, s), (-s, s)] {
                    let (a, b) = (x + dx, z + dz);
                    if a >= 0 && b >= 0 && a < w && b < d && let Some(n) = near[(b * w + a) as usize] && near[i].is_none_or(|m| far(x, z, n) < far(x, z, m)) {
                        near[i] = Some(n);
                    }
                }
            }
        }
        let away = |i: usize| near[i].map(|n| (far(i as i32 % w, i as i32 / w, n) as f32).sqrt());
        let reach = reach.unwrap_or_else(|| {
            let climb = (0..self.h.len()).filter(|&i| !inside[i] && self.was[i].is_finite() && away(i).is_some_and(|a| a < 6.0)).map(|i| (self.h[i] - y).abs()).fold(0.0, f32::max);
            (climb * 2.2).clamp(5.0, 40.0)
        });
        let old = self.h.clone();
        for i in 0..old.len() {
            let Some(a) = away(i).filter(|_| !inside[i] && self.was[i].is_finite()) else {
                self.h[i] = f32::NAN;
                continue;
            };
            if self.held[i] {
                continue;
            }
            let p = self.point(i);
            let t = ((a - 1.0) / (reach * (0.7 + 0.6 * wobble(p, reach.max(6.0) * 0.8, seed)))).clamp(0.0, 1.0);
            let k = t * t * (3.0 - 2.0 * t);
            // Small rises and dips keep the slope from looking machined, but not right at the edge.
            let rough = (wobble(p, 6.0, seed ^ 11) - 0.5) * 2.4 * (4.0 * k * (1.0 - k));
            self.h[i] = y + (old[i] - y) * k + rough;
        }
        // Untouched columns stay exactly as they are.
        let mut n = 0;
        for i in 0..old.len() {
            if self.h[i].round() == old[i].round() {
                self.h[i] = f32::NAN;
            } else if self.h[i].is_finite() {
                n += 1;
            }
        }
        n
    }

    /// Takes over the blocks the ground is covered with now.
    pub fn keep_skin(&mut self, reg: &Registry, world: &World, place: &dyn Fn(IVec3) -> IVec3) {
        for i in 0..self.h.len() {
            if self.was[i].is_finite() && self.h[i].is_finite() {
                let p = self.point(i);
                let s = world.get(place(IVec3::new(p.x as i32, self.was[i] as i32, p.y as i32)));
                if reg.info(s).full_cube && !reg.block(s).is("LiquidBlock") {
                    self.skin[i] = s;
                }
            }
        }
    }

    pub fn index(&self, x: i32, z: i32) -> Option<usize> {
        let (x, z) = (x - self.x, z - self.z);
        (x >= 0 && z >= 0 && (x as usize) < self.w && (z as usize) < self.d).then(|| z as usize * self.w + x as usize)
    }

    pub fn point(&self, i: usize) -> Vec2 {
        Vec2::new((self.x + (i % self.w) as i32) as f32, (self.z + (i / self.w) as i32) as f32)
    }

    pub fn height(&self, x: i32, z: i32) -> Option<f32> {
        self.index(x, z).map(|i| self.h[i]).filter(|h| h.is_finite())
    }

    /// Changes heights where the area reaches. `f` gets the position, height and weight.
    pub fn brush(&mut self, area: &Area, f: impl Fn(Vec2, f32, f32) -> f32 + Sync) {
        let (w, x0, z0) = (self.w, self.x, self.z);
        self.h.par_chunks_mut(w).zip(self.held.par_chunks(w)).enumerate().for_each(|(z, (row, held))| {
            for x in 0..w {
                if held[x] || !row[x].is_finite() {
                    continue;
                }
                let p = Vec2::new((x0 + x as i32) as f32, (z0 + z as i32) as f32);
                let k = area.weight(p);
                if k > 0.0 {
                    let v = f(p, row[x], k);
                    if v.is_finite() {
                        row[x] = v.clamp(-2000.0, 4000.0);
                    }
                }
            }
        });
    }

    pub fn terrace(&mut self, area: &Area, step: f32, flat: f32, wander: f32, seed: u32) {
        let step = step.max(1.0);
        let flat = flat.clamp(0.0, 0.98);
        self.brush(area, |p, h, k| {
            let t = (h + (wobble(p, step * 5.0, seed) - 0.5) * 2.0 * wander * step) / step;
            let rise = ((t.fract().rem_euclid(1.0) - flat) / (1.0 - flat)).clamp(0.0, 1.0);
            h + (step * (t.floor() + rise) - h) * k
        });
    }

    /// Averages each column with those around it.
    pub fn smooth(&mut self, area: &Area, radius: usize) {
        for _ in 0..2 {
            let soft = self.blurred(radius.clamp(1, 32));
            let (w, x0, z0) = (self.w, self.x, self.z);
            self.brush(area, |p, h, k| {
                let v = soft[(p.y as i32 - z0) as usize * w + (p.x as i32 - x0) as usize];
                h + (v - h) * k
            });
        }
    }

    fn blurred(&self, r: usize) -> Vec<f32> {
        let pass = |src: &[f32], n: usize, stride: usize, lines: usize, line: usize| -> Vec<f32> {
            let rows: Vec<Vec<f32>> = (0..lines)
                .into_par_iter()
                .map(|l| {
                    let at = |i: usize| src[l * line + i * stride];
                    let (mut sum, mut many) = (0.0f64, 0u32);
                    let mut add = |v: f32, sign: i32| {
                        if v.is_finite() {
                            sum += v as f64 * sign as f64;
                            many = (many as i32 + sign) as u32;
                        }
                        (sum, many)
                    };
                    (0..r.min(n)).for_each(|i| {
                        add(at(i), 1);
                    });
                    (0..n)
                        .map(|i| {
                            if i + r < n {
                                add(at(i + r), 1);
                            }
                            let (sum, many) = if i > r { add(at(i - r - 1), -1) } else { add(f32::NAN, 1) };
                            if many == 0 { f32::NAN } else { (sum / many as f64) as f32 }
                        })
                        .collect()
                })
                .collect();
            rows.concat()
        };
        let across = pass(&self.h, self.w, 1, self.d, self.w);
        let down = pass(&across, self.d, self.w, self.w, 1);
        // Turned on its side by the second pass.
        (0..self.h.len()).into_par_iter().map(|i| down[(i % self.w) * self.d + i / self.w]).collect()
    }

    /// Rain running downhill: cuts gullies, and drops what it carries where the ground flattens.
    pub fn erode(&mut self, area: &Area, strength: f32, seed: u32) {
        let (w, d) = (self.w as i32, self.d as i32);
        if w < 4 || d < 4 {
            return;
        }
        let strength = strength.clamp(0.0, 4.0);
        let old = self.h.clone();
        let drops = (self.h.len() as f32 * 0.55 * strength.min(1.5)) as i32;
        let h = &mut self.h;
        let sample = |h: &[f32], p: Vec2| -> Option<(f32, Vec2)> {
            let c = p.floor();
            if c.x < 0.0 || c.y < 0.0 || c.x as i32 >= w - 1 || c.y as i32 >= d - 1 {
                return None;
            }
            let (i, f) = (c.y as usize * w as usize + c.x as usize, p - c);
            let [a, b, e, g] = [h[i], h[i + 1], h[i + w as usize], h[i + w as usize + 1]];
            let v = (a * (1.0 - f.x) + b * f.x) * (1.0 - f.y) + (e * (1.0 - f.x) + g * f.x) * f.y;
            v.is_finite().then(|| (v, Vec2::new((b - a) * (1.0 - f.y) + (g - e) * f.y, (e - a) * (1.0 - f.x) + (g - b) * f.x)))
        };
        for n in 0..drops {
            let mut p = Vec2::new(hash(IVec3::new(n, 1, 0), seed) * (w - 1) as f32, hash(IVec3::new(n, 2, 0), seed) * (d - 1) as f32);
            let (mut dir, mut speed, mut wet, mut load) = (Vec2::ZERO, 1.0f32, 1.0f32, 0.0f32);
            for _ in 0..40 {
                let Some((v, slope)) = sample(h, p) else { break };
                dir = (dir * 0.15 - slope * 0.85).normalize_or_zero();
                if dir == Vec2::ZERO {
                    break;
                }
                let c = p.floor();
                let (i, f) = (c.y as usize * w as usize + c.x as usize, p - c);
                let next = p + dir;
                let Some((v2, _)) = sample(h, next) else { break };
                let fall = v2 - v;
                let room = (-fall).max(0.01) * speed * wet * 4.0;
                let change = if load > room || fall > 0.0 {
                    let put = if fall > 0.0 { fall.min(load) } else { (load - room) * 0.3 };
                    load -= put;
                    put
                } else {
                    let take = ((room - load) * 0.25).min(-fall) * strength.min(1.0);
                    load += take;
                    -take
                };
                for (j, k) in [(0, (1.0 - f.x) * (1.0 - f.y)), (1, f.x * (1.0 - f.y)), (w as usize, (1.0 - f.x) * f.y), (w as usize + 1, f.x * f.y)] {
                    h[i + j] += change * k;
                }
                speed = (speed * speed - fall * 2.0).max(0.05).sqrt().min(4.0);
                wet *= 0.97;
                p = next;
            }
        }
        // Keep it to the area, and off anything held.
        let worn = std::mem::replace(&mut self.h, old);
        // Spread what each drop did over its neighbours, or gullies turn into pits and spikes.
        let before = std::mem::replace(&mut self.h, vec![]);
        self.h = worn.par_iter().zip(&before).map(|(a, b)| a - b).collect();
        let spread = self.blurred(1);
        let worn: Vec<f32> = before.par_iter().zip(spread).map(|(a, b)| a + b).collect();
        self.h = before;
        // Loose rock slides until no face is much steeper than it can hold, which rounds off needles.
        let mut worn = worn;
        for _ in 0..12 {
            let (w, d, src) = (self.w as i32, self.d as i32, &worn);
            worn = (0..src.len()).into_par_iter().map(|i| {
                let (x, z, h) = (i as i32 % w, i as i32 / w, src[i]);
                let flow: f32 = [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().filter(|(a, b)| x + a >= 0 && z + b >= 0 && x + a < w && z + b < d).map(|(a, b)| {
                    let n = src[((z + b) * w + x + a) as usize] - h;
                    if n.is_finite() { n.signum() * (n.abs() - 2.2).max(0.0) } else { 0.0 }
                }).sum();
                h + flow * 0.2
            }).collect();
        }
        let (w, x0, z0) = (self.w, self.x, self.z);
        self.brush(area, |p, h, k| h + (worn[(p.y as i32 - z0) as usize * w + (p.x as i32 - x0) as usize] - h) * k);
    }

    fn near(&self, p: Vec2) -> Option<f32> {
        self.height(p.x.round() as i32, p.y.round() as i32)
    }

    /// A line through the points with a height at each, evened out along the way.
    fn course(&self, points: &[Vec2], spacing: f32, soften: usize) -> (Vec<Vec2>, Vec<f32>) {
        let mut line = vec![];
        for w in points.windows(2) {
            let n = (w[0].distance(w[1]) / spacing).ceil().max(1.0) as usize;
            line.extend((0..n).map(|i| w[0].lerp(w[1], i as f32 / n as f32)));
        }
        line.extend(points.last());
        let raw: Vec<Option<f32>> = line.iter().map(|p| self.near(*p)).collect();
        let first = raw.iter().flatten().next().copied().unwrap_or(0.0);
        let mut last = first;
        let known: Vec<f32> = raw.into_iter().map(|h| { last = h.unwrap_or(last); last }).collect();
        let level = (0..known.len()).map(|i| { let s = &known[i.saturating_sub(soften)..(i + soften + 1).min(known.len())]; s.iter().sum::<f32>() / s.len() as f32 }).collect();
        (line, level)
    }

    /// Flowing water from the first point to the last, always level or falling. Returns where it ends.
    pub fn river(&mut self, points: &[Vec2], width: f32, depth: f32, bank: f32, seed: u32) -> Option<f32> {
        let (line, mut level) = self.course(points, 2.0, 3);
        // Water lies just below the lowest ground beside it, and never climbs.
        let side = width / 2.0 + 1.0;
        for (i, p) in line.iter().enumerate() {
            let ahead = line[(i + 1).min(line.len() - 1)] - line[i.saturating_sub(1)];
            let out = ahead.normalize_or_zero().perp() * side;
            let low = [Vec2::ZERO, out, -out].iter().filter_map(|o| self.near(*p + *o)).fold(level[i], f32::min);
            level[i] = (low - 1.0).floor();
            if i > 0 {
                level[i] = level[i].min(level[i - 1]);
            }
        }
        let bank = bank.max(1.0);
        let shape: Vec<(f32, f32)> = (0..self.h.len())
            .into_par_iter()
            .map(|i| {
                let p = self.point(i);
                let (d, t) = along(&line, p);
                if d > width + bank + 2.0 {
                    return (f32::MAX, 0.0);
                }
                let half = width / 2.0 * (0.75 + 0.5 * wobble(p, 14.0, seed));
                (d - half, level[(t.round() as usize).min(level.len() - 1)])
            })
            .collect();
        for (i, (d, level)) in shape.into_iter().enumerate() {
            if d == f32::MAX || self.held[i] || !self.h[i].is_finite() {
                continue;
            }
            if d <= 0.0 {
                let t = (-d / (width / 2.0)).min(1.0);
                self.h[i] = level - 1.0 - (depth - 1.0).max(0.0) * t.sqrt();
                self.water[i] = level;
            } else if d < bank {
                let t = d / bank;
                let t = t * t * (3.0 - 2.0 * t);
                // At least level with the water, so it does not spill.
                self.h[i] = ((level + 0.4) * (1.0 - t) + self.h[i] * t).max(if d < 2.0 { level } else { f32::MIN });
            }
        }
        level.last().copied()
    }

    /// Levels a walkable way across the land.
    pub fn path(&mut self, points: &[Vec2], width: f32, fade: f32) {
        let (line, level) = self.course(points, 1.0, 6);
        let half = width / 2.0;
        let area = Area { form: Form::Path { points: points.to_vec(), width: width + fade * 2.0 }, fade, rough: 0.0, seed: 0 };
        self.brush(&area, |p, h, _| {
            let (d, t) = along(&line, p);
            let i = (t.floor() as usize).min(level.len() - 1);
            let y = level[i] + (level[(i + 1).min(level.len() - 1)] - level[i]) * t.fract();
            let k = 1.0 - ((d - half) / fade.max(0.01)).clamp(0.0, 1.0);
            h + (y - h) * k * k * (3.0 - 2.0 * k)
        });
    }

    /// Fills everything lower than `y`, or only the area.
    pub fn flood(&mut self, area: &Area, y: f32) -> usize {
        let mut n = 0;
        for i in 0..self.h.len() {
            if self.h[i].is_finite() && self.h[i].round() < y.floor() && !self.held[i] && area.depth(self.point(i)) > 0.0 {
                self.water[i] = y.floor();
                n += 1;
            }
        }
        n
    }

    /// Slopes the bed where shallow water meets deeper water, and fills small pits in it.
    pub fn ease_bed(&mut self) {
        // Steeper than this, two depths were put side by side without joining them.
        const STEP: f32 = 2.0;
        const SLOPE: f32 = 0.4;
        let (w, d) = (self.w as i32, self.d as i32);
        let ring = |i: usize| {
            let (x, z) = (i as i32 % w, i as i32 / w);
            [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)].into_iter().filter(move |(a, b)| (0..w).contains(&(x + a)) && (0..d).contains(&(z + b))).map(move |(a, b)| (((z + b) * w + x + a) as usize, if a * b == 0 { 1.0 } else { std::f32::consts::SQRT_2 }))
        };
        let wet: Vec<bool> = (0..self.h.len()).map(|i| self.water[i].is_finite() && self.h[i].is_finite() && self.h[i].round() < self.water[i]).collect();
        let mut seen = vec![false; self.h.len()];
        for i in (0..self.h.len()).filter(|&i| wet[i]) {
            if seen[i] || !ring(i).any(|(j, _)| self.h[j] - self.h[i] > STEP - 0.5) {
                continue;
            }
            let (mut pit, mut k, mut rim) = (vec![i], 0, f32::MAX);
            while k < pit.len() && pit.len() <= 8 {
                for (j, _) in ring(pit[k]) {
                    if !wet[j] {
                        rim = f32::MIN;
                    } else if self.h[j] < self.h[i] + STEP - 0.5 {
                        if !pit.contains(&j) { pit.push(j) }
                    } else {
                        rim = rim.min(self.h[j]);
                    }
                }
                k += 1;
            }
            if pit.len() <= 8 && rim > f32::MIN && rim < f32::MAX {
                for j in pit {
                    seen[j] = true;
                    if !self.held[j] { self.h[j] = rim }
                }
            }
        }
        // From the foot of every step, the bed climbs no faster than the slope.
        let mut next: Vec<usize> = (0..self.h.len()).filter(|&i| wet[i] && ring(i).any(|(j, _)| wet[j] && self.h[j] - self.h[i] >= STEP)).collect();
        while let Some(i) = next.pop() {
            for (j, far) in ring(i) {
                let most = self.h[i] + SLOPE * far;
                if wet[j] && !self.held[j] && self.h[j] > most + 0.01 {
                    self.h[j] = most;
                    next.push(j);
                }
            }
        }
    }

    /// Cuts the land out along the area's edge and tapers it underneath.
    pub fn island(&mut self, area: &Area, depth: f32, seed: u32) {
        let reach = area.reach().max(1.0);
        for i in 0..self.h.len() {
            let p = self.point(i);
            let d = area.depth(p);
            if d <= 0.0 {
                self.h[i] = f32::NAN;
                self.water[i] = f32::NAN;
                continue;
            }
            let t = (d / reach).min(1.0);
            // Broad lobes that come to uneven points, shallow at the rim.
            let lobes = wobble(p, reach * 0.45 + 3.0, seed);
            let points = perlin(Vec3::new(p.x / 3.5, p.y / 3.5, 9.5), seed ^ 0x55, 1);
            let hang = depth * t.powf(0.8) * (0.45 + 0.75 * lobes) + points * points * depth * 0.22 * t.sqrt();
            self.under[i] = self.h[i] - 1.0 - hang;
        }
    }

    /// Paints the surface where the area reaches and the ground suits.
    pub fn paint(&mut self, area: &Area, block: Palette, heights: (f32, f32), slopes: (f32, f32)) {
        self.paints.push(block);
        let n = self.paints.len() as u16;
        for i in 0..self.h.len() {
            let h = self.h[i];
            if h.is_finite() && h >= heights.0 && h <= heights.1 && area.depth(self.point(i)) > 0.0 && (slopes == (f32::MIN, f32::MAX) || { let s = self.slope(i); s >= slopes.0 && s <= slopes.1 }) {
                self.paint[i] = n;
            }
        }
    }

    fn around(&self, i: usize) -> impl Iterator<Item = f32> + '_ {
        let (x, z) = ((i % self.w) as i32 + self.x, (i / self.w) as i32 + self.z);
        [(1, 0), (-1, 0), (0, 1), (0, -1)].into_iter().filter_map(move |(a, b)| self.height(x + a, z + b))
    }

    /// Rise per block to the steepest neighbour.
    pub fn slope(&self, i: usize) -> f32 {
        self.around(i).map(|n| (n - self.h[i]).abs()).fold(0.0, f32::max)
    }

    /// Part of a cliff face. The flat ground at its head and foot is not.
    fn sheer(&self, i: usize, limit: f32) -> bool {
        let (up, down) = self.around(i).fold((0.0f32, 0.0f32), |a, n| (a.0.max(n - self.h[i]), a.1.max(self.h[i] - n)));
        up.min(down) > limit
    }

    /// Writes the land into the world and returns how many blocks changed and the box they are in.
    /// The water level of each column once bulging has worn some ground away. What was dry land but
    /// now lies open beside water, below its level, takes that water in.
    fn reach(&self, solid: &dyn Fn(usize, IVec3) -> bool) -> Vec<f32> {
        let mut level = self.water.clone();
        let low = |i: usize| self.h[i].round() as i32;
        let (w, d) = (self.w as i32, self.d as i32);
        let mut next: Vec<usize> = (0..level.len()).filter(|&i| level[i].is_finite() && self.h[i].is_finite()).collect();
        while let Some(i) = next.pop() {
            let (x, z) = (i as i32 % w, i as i32 / w);
            let top = level[i] as i32;
            for (a, b) in [(x + 1, z), (x - 1, z), (x, z + 1), (x, z - 1)] {
                if a < 0 || b < 0 || a >= w || b >= d {
                    continue;
                }
                let j = (b * w + a) as usize;
                // Ground shaped below the level and left dry was meant to be dry.
                if level[j].is_finite() || !self.h[j].is_finite() || self.held[j] || low(j) < top {
                    continue;
                }
                let open = |c: usize, x: i32, z: i32, y: i32| !solid(c, IVec3::new(self.x + x, y, self.z + z));
                let from = (top - 24).min(low(i));
                if (from..=top).any(|y| open(i, x, z, y) && open(j, a, b, y)) {
                    level[j] = level[i];
                    next.push(j);
                }
            }
        }
        level
    }

    pub fn build(&self, world: &mut World, site: &Site, cover: &Cover) -> Option<(u64, IVec3, IVec3)> {
        let some = |v: &[f32]| v.iter().copied().filter(|v| v.is_finite()).fold((f32::MAX, f32::MIN), |a, v| (a.0.min(v), a.1.max(v)));
        let (low, high) = some(&self.h);
        if low > high {
            return None;
        }
        let deep = cover.deep.max(0.0).ceil() as i32 + 1;
        let bulge = cover.overhang.clamp(0.0, 12.0);
        let bottom = cover.bottom.unwrap_or(low.floor() as i32 - deep - 3);
        // The lowest and highest ground a bulge can bring to each column.
        let (floor, roof) = self.spread(bulge.ceil() as usize);
        let sheer: Vec<bool> = (0..self.h.len()).into_par_iter().map(|i| self.h[i].is_finite() && self.sheer(i, cover.steep)).collect();
        let wet = self.wet(cover.shore);
        let first = |i: usize| -> i32 {
            if self.under[i].is_finite() {
                self.under[i].round() as i32
            } else if self.was[i].is_finite() {
                // Only the part that changes, and enough of the old ground to cover it again.
                floor[i].min(self.was[i]).round() as i32 - deep
            } else {
                bottom
            }
        };
        let tops = some(&self.was).1.max(high + 2.0).max(some(&self.water).1);
        let lowest = (0..self.h.len()).filter(|&i| self.h[i].is_finite()).map(first).min()?;
        let raw = |i: usize, p: IVec3| -> bool {
            let y = p.y as f32;
            let q = Vec3::new(p.x as f32, y * 1.3, p.z as f32) / (bulge * 3.5 + 6.0);
            let shift = Vec2::new(perlin(q, cover.seed ^ 0x71, 1) - 0.5, perlin(q + 40.0, cover.seed ^ 0x72, 1) - 0.5) * 2.0 * bulge;
            let at = Vec2::new(p.x as f32, p.z as f32) + shift;
            self.near(at).or_else(|| self.h[i].is_finite().then_some(self.h[i])).is_some_and(|h| y <= h.round())
        };
        let bulged = if bulge > 0.0 { self.bulged(&floor, &roof, &raw) } else { vec![] };
        let solid = |i: usize, p: IVec3| -> bool {
            if p.y as f32 <= floor[i].round() {
                return true;
            }
            if p.y as f32 > roof[i].round() {
                return false;
            }
            if bulge == 0.0 {
                return p.y as f32 <= self.h[i].round();
            }
            bulged[i][(p.y - floor[i].round() as i32 - 1) as usize]
        };
        let level = if bulge > 0.0 { self.reach(&solid) } else { self.water.clone() };
        let reg = site.reg;
        let turned = |p: &Palette| if site.turn == Turn::default() { p.clone() } else { p.map(&|s| site.turn.state(reg, s)) };
        let [top, soil, rock, bed] = [&cover.top, &cover.soil, &cover.rock, &cover.bed].map(turned);
        let paints: Vec<Palette> = self.paints.iter().map(turned).collect();
        let above: Vec<(f32, Palette)> = cover.above.iter().map(|(y, p)| (*y, turned(p))).collect();
        let plants = cover.plants.as_ref().map(turned);
        let water = reg.parse_state("water").ok()?;
        let layers: Vec<StateId> = (1..=8).filter_map(|n| reg.parse_state(&format!("snow[layers={n}]")).ok()).collect();
        let snowed = |i: usize, p: IVec3, y: i32| cover.snow.is_some_and(|from| y as f32 + (wobble(Vec2::new(p.x as f32, p.z as f32), 7.0, cover.seed ^ 3) - 0.5) * 8.0 >= from) && !sheer[i] && !level[i].is_finite();

        let at = |p: IVec3| site.turn.pos(p) + site.origin;
        let a = at(IVec3::new(self.x, lowest, self.z));
        let b = at(IVec3::new(self.x + self.w as i32 - 1, tops.ceil() as i32 + 1, self.z + self.d as i32 - 1));
        let (lo, hi) = (a.min(b), a.max(b));
        let back = Turn { mirror: site.turn.mirror, quarters: if site.turn.mirror { site.turn.quarters } else { (4 - site.turn.quarters) % 4 } };
        let piece = world.piece;
        let keys: Vec<IVec3> = aib_core::world::iter_box(section_of(lo), section_of(hi)).collect();
        let shared = &*world;
        let done: Vec<(IVec3, Section, u64)> = keys
            .par_iter()
            .filter_map(|&key| {
                let old = shared.section(key);
                let base = key * SIZE;
                let ys = base.y - site.origin.y;
                let columns: Vec<Option<(usize, IVec3)>> = (0..256)
                    .map(|n| {
                        let p = back.pos(base + local_pos(n) - site.origin);
                        self.index(p.x, p.z).filter(|&i| self.h[i].is_finite()).map(|i| (i, p))
                    })
                    .collect();
                if columns.iter().all(Option::is_none) {
                    return None;
                }
                // Deep underground every block is the same.
                if let (None, Some(s)) = (old, rock.single())
                    && columns.iter().all(|c| c.is_some_and(|(i, _)| first(i) <= ys && floor[i].round() as i32 - deep > ys + 15))
                {
                    let mut sec = Section::default();
                    sec.fill(s, piece);
                    return Some((key, sec, 4096));
                }
                let mut sec = old.map_or_else(Section::default, |s| (**s).clone());
                let mut n = 0;
                for (c, column) in columns.iter().enumerate() {
                    let Some((i, p)) = *column else { continue };
                    let from = first(i);
                    let crown = roof[i].round() as i32;
                    let last = crown.max(level[i].max(self.was[i]).max(crown as f32) as i32) + 2;
                    if ys > last || ys + 15 < from {
                        continue;
                    }
                    let is: Vec<bool> = (0..16 + deep + 1).map(|dy| solid(i, IVec3::new(p.x, ys + dy, p.z))).collect();
                    let below = |dy: i32| if dy >= 0 { is[dy as usize] } else { solid(i, IVec3::new(p.x, ys + dy, p.z)) };
                    let thick = (cover.deep * (0.4 + 1.2 * wobble(Vec2::new(p.x as f32, p.z as f32), 5.0, cover.seed))).round().clamp(0.0, deep as f32 - 1.0) as i32;
                    // How far soil shows over the edge of a drop.
                    let drip = (thick as f32 * 0.7 * wobble(Vec2::new(p.x as f32, p.z as f32), 3.0, cover.seed ^ 5)).round() as i32;
                    let beside: Vec<(usize, IVec3)> = [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().filter_map(|(a, b)| self.index(p.x + a, p.z + b).filter(|&j| self.h[j].is_finite()).map(|j| (j, IVec3::new(p.x + a, 0, p.z + b)))).collect();
                    let held = self.held[i];
                    for dy in 0..16 {
                        let y = ys + dy;
                        if y < from || y > last {
                            continue;
                        }
                        let slot = c + dy as usize * 256;
                        let now = sec.get(slot);
                        if !site.may.has(now) || held {
                            continue;
                        }
                        let w = base + local_pos(slot);
                        let mut s = if is[dy as usize] {
                            let depth = (1..=deep).take_while(|k| is[(dy + k) as usize]).count() as i32;
                            let drowned = level[i] >= y as f32 + 1.0;
                            if self.was[i].is_finite() && depth >= deep && now != StateId::AIR && !reg.info(now).replaceable && y as f32 <= self.was[i] {
                                continue;
                            }
                            if depth > thick || sheer[i] && !drowned || depth > drip && !drowned && beside.iter().any(|(j, q)| !solid(*j, IVec3::new(q.x, y, q.z)) && level[*j].max(f32::MIN) < y as f32) {
                                rock.pick(w)
                            } else if drowned || wet[i] {
                                bed.pick(w)
                            } else if depth > 0 {
                                soil.pick(w)
                            } else if self.skin[i] != StateId::AIR {
                                self.skin[i]
                            } else if self.paint[i] > 0 {
                                paints[self.paint[i] as usize - 1].pick(w)
                            } else {
                                // Uneven edges where one height gives way to the next.
                                let blur = (wobble(Vec2::new(p.x as f32, p.z as f32), 7.0, cover.seed ^ 3) - 0.5) * 8.0;
                                let s = above.iter().rev().find(|(from, _)| y as f32 + blur >= *from).map_or_else(|| top.pick(w), |(_, b)| b.pick(w));
                                if snowed(i, p, y) { reg.with(s, "snowy", "true").unwrap_or(s) } else { s }
                            }
                        } else if level[i] >= y as f32 {
                            water
                        } else {
                            let grows = |under: i32| {
                                !sheer[i] && !wet[i] && self.paint[i] == 0 && below(under) && !level[i].is_finite() && y - 1 >= from && above.first().is_none_or(|a| (y as f32) < a.0 - 4.0) && {
                                    let k = wobble(Vec2::new(p.x as f32, p.z as f32), 9.0, cover.seed ^ 9);
                                    hash(IVec3::new(p.x, 3, p.z), cover.seed) < cover.density * 2.0 * k
                                }
                            };
                            let plant = plants.as_ref().map(|m| m.pick(at(IVec3::new(p.x, 0, p.z))));
                            match plant {
                                _ if y > from && self.paint[i] == 0 && below(dy - 1) && snowed(i, p, y - 1) && !layers.is_empty() => {
                                    // What rounding took off the height, in eighths of a block.
                                    let rest = if y - 1 == self.h[i].round() as i32 { self.h[i] - self.h[i].round() + 0.5 } else { 0.0 };
                                    layers[((rest * 8.0) as usize).min(layers.len() - 1)]
                                }
                                Some(s) if grows(dy - 1) => s,
                                Some(s) if dy >= 1 - deep && reg.get(s, "half") == Some("lower") && !below(dy - 1) && grows(dy - 2) => reg.with(s, "half", "upper").unwrap_or(s),
                                _ if self.was[i].is_finite() && y as f32 <= self.was[i] => StateId::AIR,
                                _ => continue,
                            }
                        };
                        // Sand and gravel need something under them.
                        if reg.block(s).is("FallingBlock") && (!below(dy - 1) || y == from && self.under[i].is_finite()) {
                            s = rock.pick(w);
                        }
                        if s != now {
                            sec.block_entities.remove(&(slot as u16));
                            sec.put(slot, s, piece);
                            n += 1;
                        }
                    }
                }
                (n > 0).then_some((key, sec, n))
            })
            .collect();
        let total = done.iter().map(|d| d.2).sum();
        for (key, sec, _) in done {
            world.edit_section(key, |s| *s = sec);
        }
        Some((total, lo, hi))
    }

    /// The part of each column between the lowest and highest ground a bulge can bring, from the
    /// bottom up. Pushing jagged heights about leaves pillars and ledges one block thick with
    /// hollows behind them, so those are worn off or filled in.
    fn bulged(&self, floor: &[f32], roof: &[f32], raw: &(dyn Fn(usize, IVec3) -> bool + Sync)) -> Vec<Vec<bool>> {
        /// Ledges thinner than this break off, and slots lower than this close.
        const THIN: usize = 3;
        let (w, d) = (self.w as i32, self.d as i32);
        let from: Vec<i32> = floor.iter().map(|f| if f.is_finite() { f.round() as i32 + 1 } else { 0 }).collect();
        let mut now: Vec<Vec<bool>> = (0..self.h.len())
            .into_par_iter()
            .map(|i| {
                if !self.h[i].is_finite() {
                    return vec![];
                }
                let (x, z) = (self.x + i as i32 % w, self.z + i as i32 / w);
                (from[i]..=roof[i].round() as i32).map(|y| raw(i, IVec3::new(x, y, z))).collect()
            })
            .collect();
        let square = |i: usize, r: i32| {
            let (x, z) = (i as i32 % w, i as i32 / w);
            (-r..=r).flat_map(move |b| (-r..=r).map(move |a| (x + a, z + b))).map(move |(a, b)| (a >= 0 && b >= 0 && a < w && b < d).then_some((b * w + a) as usize))
        };
        let sides = |i: usize| square(i, 1);
        let get = |now: &[Vec<bool>], j: usize, y: i32| y < from[j] || now[j].get((y - from[j]) as usize).copied().unwrap_or(false);
        // The wide pass takes off ribs two blocks across, the narrow one tidies what it leaves.
        for r in [2, 1] {
            now = (0..now.len())
                .into_par_iter()
                .map(|i| {
                    let near: Vec<Option<usize>> = square(i, r).map(|j| j.filter(|&j| self.h[j].is_finite())).collect();
                    let mut col: Vec<bool> = (0..now[i].len())
                        .map(|k| {
                            let y = from[i] + k as i32;
                            // Beyond the edge of the land counts as more of the same.
                            near.iter().filter(|j| j.map_or(now[i][k], |j| get(&now, j, y))).count() * 2 > near.len()
                        })
                        .collect();
                    // Slots first, so a ledge just over solid ground joins it instead of breaking off.
                    for fill in [true, false] {
                        let mut k = 0;
                        while k < col.len() {
                            let n = col[k..].iter().take_while(|c| **c == col[k]).count();
                            let on_ground = !fill && k == 0;
                            let open_top = fill && k + n == col.len();
                            if col[k] != fill && n < THIN && !on_ground && !open_top {
                                col[k..k + n].fill(fill);
                            }
                            k += n;
                        }
                    }
                    col
                })
                .collect();
        }
        // Whatever no longer hangs on to the ground falls away.
        let mut kept: Vec<Vec<bool>> = now.iter().map(|c| vec![false; c.len()]).collect();
        let mut next: Vec<(usize, usize)> = vec![];
        for i in 0..now.len() {
            for k in 0..now[i].len() {
                let y = from[i] + k as i32;
                let rooted = k == 0 || sides(i).enumerate().any(|(n, j)| n % 2 == 1 && j.is_some_and(|j| self.h[j].is_finite() && y < from[j]));
                if now[i][k] && rooted && !kept[i][k] {
                    kept[i][k] = true;
                    next.push((i, k));
                }
            }
        }
        while let Some((i, k)) = next.pop() {
            let y = from[i] + k as i32;
            let around = sides(i).enumerate().filter(|(n, _)| n % 2 == 1).filter_map(|(_, j)| j.map(|j| (j, y)));
            for (j, y) in around.chain([(i, y - 1), (i, y + 1)]) {
                let Ok(k) = usize::try_from(y - from[j]) else { continue };
                if now[j].get(k) == Some(&true) && !kept[j][k] {
                    kept[j][k] = true;
                    next.push((j, k));
                }
            }
        }
        kept
    }

    /// The lowest and highest ground within `r` columns.
    fn spread(&self, r: usize) -> (Vec<f32>, Vec<f32>) {
        if r == 0 {
            return (self.h.clone(), self.h.clone());
        }
        let r = r as i32;
        let row = |src: &[f32], x: i32, z: i32, dx: i32, dz: i32, f: fn(f32, f32) -> f32| -> f32 {
            (-r..=r).filter_map(|k| { let (a, b) = (x + dx * k, z + dz * k); (a >= 0 && b >= 0 && a < self.w as i32 && b < self.d as i32).then(|| src[b as usize * self.w + a as usize]) }).fold(f32::NAN, f)
        };
        let pass = |f: fn(f32, f32) -> f32| -> Vec<f32> {
            let each = |src: &[f32], dx, dz| -> Vec<f32> { (0..self.h.len()).into_par_iter().map(|i| row(src, (i % self.w) as i32, (i / self.w) as i32, dx, dz, f)).collect() };
            let half = each(&self.h, 1, 0);
            each(&half, 0, 1)
        };
        (pass(f32::min), pass(f32::max))
    }

    /// Ground close enough to water, in distance and height, to be a beach.
    fn wet(&self, shore: f32) -> Vec<bool> {
        if shore <= 0.0 || self.water.iter().all(|w| w.is_nan()) {
            return vec![false; self.h.len()];
        }
        let r = shore.min(16.0).ceil() as i32;
        (0..self.h.len())
            .into_par_iter()
            .map(|i| {
                let h = self.h[i];
                if !h.is_finite() || self.water[i].is_finite() {
                    return false;
                }
                let p = self.point(i);
                let reach = shore * (0.4 + 1.2 * wobble(p, 8.0, 77));
                (-r..=r).any(|dz| {
                    (-r..=r).any(|dx| {
                        ((dx * dx + dz * dz) as f32) <= reach * reach
                            && self.index(p.x as i32 + dx, p.y as i32 + dz).is_some_and(|j| self.water[j].is_finite() && h - self.water[j] <= 1.5 && h >= self.water[j] - 0.5)
                    })
                })
            })
            .collect()
    }
}
