//! Sky and block light, spread by the game's rules.
use aib_core::world::{iter_box, local_index, section_of};
use aib_core::{Dir, IVec3, Registry, StateId, World};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::VecDeque;
use std::sync::Arc;

/// Light per block, packed as sky << 4 | block.
#[derive(Default, Clone)]
pub struct Light {
    sections: FxHashMap<IVec3, Arc<[u8; 4096]>>,
}

/// The lowest and highest section of each column.
type Columns = FxHashMap<(i32, i32), (i32, i32)>;

fn around(c: (i32, i32)) -> impl Iterator<Item = (i32, i32)> {
    (-1..=1).flat_map(move |x| (-1..=1).map(move |z| (c.0 + x, c.1 + z)))
}

const OPEN_SKY: u8 = 0xf0;

impl Light {
    pub fn get(&self, p: IVec3) -> u8 {
        self.sections.get(&section_of(p)).map_or(OPEN_SKY, |s| s[local_index(p)])
    }

    pub fn section(&self, key: IVec3) -> Option<&[u8; 4096]> {
        self.sections.get(&key).map(|b| &**b)
    }

    pub fn compute(reg: &Registry, world: &World) -> Light {
        Light::default().update(reg, world, &World::default())
    }

    /// The light of `world`, given this light of the older world `was`. Only columns near a change
    /// are worked out again, and sections that come out the same are shared.
    pub fn update(&self, reg: &Registry, world: &World, was: &World) -> Light {
        // Light travels at most 15 blocks, so cover one section beyond every column in use.
        let mut columns = Columns::default();
        for (k, _) in world.sections() {
            for (x, z) in around((k.x, k.z)) {
                let c = columns.entry((x, z)).or_insert((k.y - 1, k.y + 1));
                *c = (c.0.min(k.y - 1), c.1.max(k.y + 1));
            }
        }
        let stale: FxHashSet<(i32, i32)> = world.changed_sections(was).iter().flat_map(|k| around((k.x, k.z))).collect();
        const TILE: i32 = 6;
        let mut tiles: FxHashMap<(i32, i32), Vec<(i32, i32)>> = FxHashMap::default();
        for c in stale.iter().filter(|c| columns.contains_key(c)) {
            tiles.entry((c.0.div_euclid(TILE), c.1.div_euclid(TILE))).or_default().push(*c);
        }
        let fresh: Vec<_> = tiles
            .into_par_iter()
            .flat_map_iter(|(_, want)| {
                let near: Columns = want.iter().flat_map(|c| around(*c)).filter_map(|c| Some((c, *columns.get(&c)?))).collect();
                let mut l = Light::region(reg, world, &near);
                want.into_iter().flat_map(|(x, z)| (columns[&(x, z)].0..=columns[&(x, z)].1).map(move |y| IVec3::new(x, y, z))).map(|k| (k, l.sections.remove(&k).unwrap())).collect::<Vec<_>>()
            })
            .collect();
        let mut sections: FxHashMap<_, _> = self.sections.iter().filter(|(k, _)| columns.contains_key(&(k.x, k.z)) && !stale.contains(&(k.x, k.z))).map(|(k, v)| (*k, v.clone())).collect();
        for (k, new) in fresh {
            let same = self.sections.get(&k).filter(|old| **old == new);
            sections.insert(k, same.cloned().unwrap_or(new));
        }
        Light { sections }
    }

    /// Sections whose light is not the same as in `other`.
    pub fn changed_sections(&self, other: &Light) -> Vec<IVec3> {
        let differs = |k: &&IVec3| match (self.sections.get(k), other.sections.get(k)) {
            (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
            _ => true,
        };
        self.sections.keys().chain(other.sections.keys()).filter(differs).copied().collect()
    }

    /// Lights some columns on their own. Those at the edge miss light from beyond it.
    fn region(reg: &Registry, world: &World, columns: &Columns) -> Light {
        let mut light = Light::default();
        for (&(x, z), &(lo, hi)) in columns {
            for y in lo..=hi {
                light.sections.insert(IVec3::new(x, y, z), Arc::new([0; 4096]));
            }
        }

        // Straight down from the sky, remembering where full light ends in each column.
        let mut floor: FxHashMap<(i32, i32), i32> = FxHashMap::default();
        for (&(sx, sz), &(lo, hi)) in columns {
            for (x, z) in (0..16).flat_map(|x| (0..16).map(move |z| (sx * 16 + x, sz * 16 + z))) {
                let mut y = hi * 16 + 15;
                let mut above = StateId::AIR;
                while y >= lo * 16 {
                    let p = IVec3::new(x, y, z);
                    let s = world.get(p);
                    if s != above && (!reg.info(s).sky || blocked(reg, above, s, Dir::Down)) || (s != StateId::AIR && !reg.info(s).sky) {
                        break;
                    }
                    light.set(p, 4, 15);
                    above = s;
                    y -= 1;
                }
                floor.insert((x, z), y + 1);
            }
        }
        // Only cells beside a shaded neighbour, or directly above a floor, can spread further.
        let mut queue = VecDeque::new();
        for (&(x, z), &f) in &floor {
            let top = Dir::HORIZONTAL.iter().filter_map(|d| floor.get(&(x + d.offset().x, z + d.offset().z))).copied().max().unwrap_or(f);
            queue.extend((f..top.max(f + 1)).map(|y| IVec3::new(x, y, z)).filter(|p| light.level(*p, 4) == 15));
        }
        light.spread(reg, world, queue, 4);

        let mut queue = VecDeque::new();
        let used = columns.iter().flat_map(|(&(x, z), &(lo, hi))| (lo..=hi).map(move |y| IVec3::new(x, y, z)));
        for (key, sec) in used.filter_map(|k| Some((k, world.section(k)?))) {
            if sec.uniform().is_some_and(|s| reg.info(s).light == 0) {
                continue;
            }
            let base = key * 16;
            for p in iter_box(base, base + 15) {
                let l = reg.info(sec.get(local_index(p))).light;
                if l > 0 {
                    light.set(p, 0, l);
                    queue.push_back(p);
                }
            }
        }
        light.spread(reg, world, queue, 0);
        light
    }

    fn level(&self, p: IVec3, shift: u8) -> u8 {
        self.get(p) >> shift & 15
    }

    fn set(&mut self, p: IVec3, shift: u8, v: u8) {
        if let Some(s) = self.sections.get_mut(&section_of(p)) {
            let c = &mut Arc::make_mut(s)[local_index(p)];
            *c = *c & !(15 << shift) | v << shift;
        }
    }

    fn spread(&mut self, reg: &Registry, world: &World, mut queue: VecDeque<IVec3>, shift: u8) {
        while let Some(p) = queue.pop_front() {
            let level = self.level(p, shift);
            if level <= 1 {
                continue;
            }
            let from = world.get(p);
            for d in Dir::ALL {
                let q = p + d.offset();
                if !self.sections.contains_key(&section_of(q)) || self.level(q, shift) + 1 >= level {
                    continue;
                }
                let to = world.get(q);
                let next = level.saturating_sub(reg.info(to).damp.max(1));
                if next > self.level(q, shift) && !blocked(reg, from, to, d) {
                    self.set(q, shift, next);
                    queue.push_back(q);
                }
            }
        }
    }
}

/// Partial blocks such as slabs stop light through the faces they cover.
fn blocked(reg: &Registry, from: StateId, to: StateId, d: Dir) -> bool {
    let (a, b) = (reg.info(from), reg.info(to));
    if !a.shape_light && !b.shape_light {
        return false;
    }
    let mask = |i: &aib_core::StateInfo, d: Dir| if i.shape_light { reg.face_masks[i.faces[d as usize] as usize] } else { [0; 4] };
    let (m, n) = (mask(a, d), mask(b, d.opposite()));
    (0..4).all(|i| m[i] | n[i] == u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updating_matches_starting_over() {
        let data = std::env::var_os("LOCALAPPDATA").map(|d| std::path::PathBuf::from(d).join("AIBuilder").join(aib_assets::setup::DEFAULT_VERSION).join("blocks.json"));
        let Some(reg) = data.filter(|f| f.exists()).map(|f| Registry::load(&f).unwrap()) else { return };
        let b = |n: &str| reg.parse_state(n).unwrap();
        let mut w = World::default();
        for p in iter_box(IVec3::new(-150, 0, -40), IVec3::new(90, 3, 40)) {
            w.set(p, b("stone"));
        }
        for p in iter_box(IVec3::new(-20, 12, -20), IVec3::new(20, 12, 20)) {
            w.set(p, b("oak_planks"));
        }
        let mut light = Light::compute(&reg, &w);
        let steps: [&[(i32, i32, i32, &str)]; 5] = [
            &[(0, 4, 0, "glowstone"), (15, 4, 16, "torch")],
            &[(0, 12, 0, "air"), (1, 12, 0, "glass"), (2, 12, 0, "oak_slab[type=top]")],
            &[(0, 4, 0, "air"), (-149, 90, 3, "lantern")],
            &[(-149, 90, 3, "air"), (16, 4, 15, "water")],
            &[(300, 4, 0, "sea_lantern")],
        ];
        for step in steps {
            let was = w.clone();
            for (x, y, z, n) in step {
                w.set(IVec3::new(*x, *y, *z), b(n));
            }
            let next = light.update(&reg, &w, &was);
            let whole = Light::compute(&reg, &w);
            assert_eq!(next.sections.len(), whole.sections.len());
            for (k, s) in &whole.sections {
                assert!(next.sections[k] == *s, "{k} after {step:?}");
            }
            assert!(next.changed_sections(&light).len() < whole.sections.len() / 2);
            light = next;
        }
        // One region with no tiles gives the same answer.
        let all: Columns = light.sections.keys().fold(Columns::default(), |mut c, k| {
            let e = c.entry((k.x, k.z)).or_insert((k.y, k.y));
            *e = (e.0.min(k.y), e.1.max(k.y));
            c
        });
        let one = Light::region(&reg, &w, &all);
        assert!(light.sections.iter().all(|(k, s)| one.sections[k] == *s));
    }
}
