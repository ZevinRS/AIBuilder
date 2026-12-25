//! Sky and block light, spread by the game's rules.
use aib_core::world::{iter_box, local_index, section_of};
use aib_core::{Dir, IVec3, Registry, StateId, World};
use rustc_hash::FxHashMap;
use std::collections::VecDeque;

/// Light per block, packed as sky << 4 | block.
#[derive(Default, Clone)]
pub struct Light {
    sections: FxHashMap<IVec3, Box<[u8; 4096]>>,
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
        // Light travels at most 15 blocks, so cover one section beyond every column in use.
        let mut columns: FxHashMap<(i32, i32), (i32, i32)> = FxHashMap::default();
        for (k, _) in world.sections() {
            for (dx, dz) in (-1..=1).flat_map(|x| (-1..=1).map(move |z| (x, z))) {
                let c = columns.entry((k.x + dx, k.z + dz)).or_insert((k.y - 1, k.y + 1));
                *c = (c.0.min(k.y - 1), c.1.max(k.y + 1));
            }
        }
        let mut light = Light::default();
        for (&(x, z), &(lo, hi)) in &columns {
            for y in lo..=hi {
                light.sections.insert(IVec3::new(x, y, z), Box::new([0; 4096]));
            }
        }

        // Straight down from the sky, remembering where full light ends in each column.
        let mut floor: FxHashMap<(i32, i32), i32> = FxHashMap::default();
        for (&(sx, sz), &(lo, hi)) in &columns {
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
        for (key, sec) in world.sections() {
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
            let c = &mut s[local_index(p)];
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
