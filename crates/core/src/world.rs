//! Sparse block storage. Sections are shared and copied on write, so cloning a [`World`] is cheap
//! enough to use for undo history and for handing a stable snapshot to the renderer.
use crate::entity::Entity;
use crate::registry::StateId;
use fastnbt::Value;
use glam::IVec3;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::sync::Arc;

pub const SIZE: i32 = 16;
const VOLUME: usize = 4096;

#[derive(Clone)]
enum Blocks {
    Uniform(StateId),
    Dense(Box<[StateId; VOLUME]>),
}

/// A 16x16x16 cube of blocks.
#[derive(Clone)]
pub struct Section {
    blocks: Blocks,
    solid: u16,
    /// Extra data such as sign text, keyed by [`local_index`].
    pub block_entities: BTreeMap<u16, Arc<Value>>,
    pub entities: Vec<Arc<Entity>>,
}

impl Default for Section {
    fn default() -> Self {
        Section { blocks: Blocks::Uniform(StateId::AIR), solid: 0, block_entities: BTreeMap::new(), entities: vec![] }
    }
}

/// Position within a section, ordered y, z, x as in Minecraft's chunk format.
pub fn local_index(p: IVec3) -> usize {
    let l = p & (SIZE - 1);
    (l.y * 256 + l.z * 16 + l.x) as usize
}

pub fn local_pos(i: usize) -> IVec3 {
    IVec3::new(i as i32 & 15, i as i32 >> 8, i as i32 >> 4 & 15)
}

pub fn section_of(p: IVec3) -> IVec3 {
    p >> 4
}

impl Section {
    pub fn get(&self, i: usize) -> StateId {
        match &self.blocks {
            Blocks::Uniform(s) => *s,
            Blocks::Dense(d) => d[i],
        }
    }

    pub fn set(&mut self, i: usize, s: StateId) {
        let old = self.get(i);
        if old == s {
            return;
        }
        if let Blocks::Uniform(u) = self.blocks {
            self.blocks = Blocks::Dense(Box::new([u; VOLUME]));
        }
        if let Blocks::Dense(d) = &mut self.blocks {
            d[i] = s;
        }
        self.solid = self.solid + u16::from(s != StateId::AIR) - u16::from(old != StateId::AIR);
        if self.solid == 0 {
            self.blocks = Blocks::Uniform(StateId::AIR);
        }
    }

    pub fn fill(&mut self, s: StateId) {
        self.blocks = Blocks::Uniform(s);
        self.solid = if s == StateId::AIR { 0 } else { VOLUME as u16 };
        self.block_entities.clear();
    }

    /// The single state filling this section, if known.
    pub fn uniform(&self) -> Option<StateId> {
        match self.blocks {
            Blocks::Uniform(s) => Some(s),
            Blocks::Dense(_) => None,
        }
    }

    /// Number of non-air blocks.
    pub fn count(&self) -> usize {
        self.solid as usize
    }
}

#[derive(Clone, Default)]
pub struct World {
    sections: FxHashMap<IVec3, Arc<Section>>,
}

impl World {
    pub fn get(&self, p: IVec3) -> StateId {
        self.sections.get(&section_of(p)).map_or(StateId::AIR, |s| s.get(local_index(p)))
    }

    /// Places a block. Replacing a block with a different one drops its block entity.
    pub fn set(&mut self, p: IVec3, s: StateId) {
        if self.get(p) == s {
            return;
        }
        let i = local_index(p);
        self.edit_section(section_of(p), |sec| {
            sec.set(i, s);
            sec.block_entities.remove(&(i as u16));
        });
    }

    /// Changes a block's state but keeps its block entity, for connection updates.
    pub fn update(&mut self, p: IVec3, s: StateId) {
        if self.get(p) != s {
            self.edit_section(section_of(p), |sec| sec.set(local_index(p), s));
        }
    }

    pub fn block_entity(&self, p: IVec3) -> Option<&Arc<Value>> {
        self.sections.get(&section_of(p))?.block_entities.get(&(local_index(p) as u16))
    }

    pub fn set_block_entity(&mut self, p: IVec3, value: Option<Value>) {
        self.edit_section(section_of(p), |sec| {
            let i = local_index(p) as u16;
            match value {
                Some(v) => sec.block_entities.insert(i, Arc::new(v)),
                None => sec.block_entities.remove(&i),
            };
        });
    }

    /// Fills an inclusive box, handling whole sections at once.
    pub fn fill(&mut self, a: IVec3, b: IVec3, s: StateId) {
        let (lo, hi) = (a.min(b), a.max(b));
        let (slo, shi) = (section_of(lo), section_of(hi));
        for key in iter_box(slo, shi) {
            let base = key * SIZE;
            let (l, h) = (lo.max(base), hi.min(base + SIZE - 1));
            if s == StateId::AIR && !self.sections.contains_key(&key) {
                continue;
            }
            self.edit_section(key, |sec| {
                if h - l == IVec3::splat(SIZE - 1) {
                    sec.fill(s);
                    return;
                }
                for p in iter_box(l, h) {
                    let i = local_index(p);
                    if sec.get(i) != s {
                        sec.set(i, s);
                        sec.block_entities.remove(&(i as u16));
                    }
                }
            });
        }
    }

    /// Edits one section in place, removing it if it ends up empty.
    pub fn edit_section(&mut self, key: IVec3, f: impl FnOnce(&mut Section)) {
        let sec = Arc::make_mut(self.sections.entry(key).or_default());
        f(sec);
        if sec.count() == 0 && sec.block_entities.is_empty() && sec.entities.is_empty() {
            self.sections.remove(&key);
        }
    }

    pub fn section(&self, key: IVec3) -> Option<&Arc<Section>> {
        self.sections.get(&key)
    }

    pub fn sections(&self) -> impl Iterator<Item = (IVec3, &Arc<Section>)> {
        self.sections.iter().map(|(k, v)| (*k, v))
    }

    pub fn count(&self) -> usize {
        self.sections.values().map(|s| s.count()).sum()
    }

    /// Exact copies are ignored, so repeating a script does not pile them up.
    pub fn add_entity(&mut self, e: Entity) {
        if self.section(section_of(e.cell())).is_some_and(|s| s.entities.iter().any(|o| **o == e)) {
            return;
        }
        self.edit_section(section_of(e.cell()), |s| s.entities.push(Arc::new(e)));
    }

    pub fn entities(&self) -> impl Iterator<Item = &Arc<Entity>> {
        self.sections.values().flat_map(|s| &s.entities)
    }

    /// Removes entities whose position is in an inclusive box and which `matches`.
    pub fn remove_entities(&mut self, lo: IVec3, hi: IVec3, matches: impl Fn(&Entity) -> bool) -> usize {
        let gone = |e: &Entity| e.cell().cmpge(lo).all() && e.cell().cmple(hi).all() && matches(e);
        let keys: Vec<IVec3> = self.sections.iter().filter(|(_, s)| s.entities.iter().any(|e| gone(e))).map(|(k, _)| *k).collect();
        let mut n = 0;
        for k in keys {
            self.edit_section(k, |s| {
                n += s.entities.len();
                s.entities.retain(|e| !gone(e));
                n -= s.entities.len();
            });
        }
        n
    }

    /// Smallest inclusive box holding every block and entity.
    pub fn bounds(&self) -> Option<(IVec3, IVec3)> {
        let mut out: Option<(IVec3, IVec3)> = None;
        for (key, sec) in &self.sections {
            let base = *key * SIZE;
            // Skip sections that cannot extend the box.
            if out.is_some_and(|(lo, hi)| base.cmpge(lo).all() && (base + SIZE - 1).cmple(hi).all()) {
                continue;
            }
            for i in (0..VOLUME).filter(|&i| sec.get(i) != StateId::AIR) {
                let p = base + local_pos(i);
                out = Some(out.map_or((p, p), |(lo, hi)| (lo.min(p), hi.max(p))));
            }
            for p in sec.entities.iter().map(|e| e.cell()) {
                out = Some(out.map_or((p, p), |(lo, hi)| (lo.min(p), hi.max(p))));
            }
        }
        out
    }

    /// Sections that differ between two worlds. Unchanged sections are shared, so this is quick.
    pub fn changed_sections(&self, other: &World) -> FxHashSet<IVec3> {
        let differs = |k: &IVec3| match (self.sections.get(k), other.sections.get(k)) {
            (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
            (a, b) => a.is_some() != b.is_some(),
        };
        self.sections.keys().chain(other.sections.keys()).filter(|k| differs(k)).copied().collect()
    }
}

/// Every position in an inclusive box, in y, z, x order.
pub fn iter_box(lo: IVec3, hi: IVec3) -> impl Iterator<Item = IVec3> {
    (lo.y..=hi.y).flat_map(move |y| (lo.z..=hi.z).flat_map(move |z| (lo.x..=hi.x).map(move |x| IVec3::new(x, y, z))))
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: StateId = StateId(7);
    const B: StateId = StateId(9);

    #[test]
    fn negative_coordinates_and_cleanup() {
        let mut w = World::default();
        let p = IVec3::new(-1, -17, 40);
        w.set(p, A);
        assert_eq!((w.get(p), w.count(), w.bounds()), (A, 1, Some((p, p))));
        w.set(p, StateId::AIR);
        assert_eq!((w.sections().count(), w.bounds()), (0, None));
    }

    #[test]
    fn fill_matches_individual_sets() {
        let (lo, hi) = (IVec3::new(-20, 3, -5), IVec3::new(18, 40, 20));
        let (mut bulk, mut single) = (World::default(), World::default());
        bulk.fill(hi, lo, A);
        bulk.fill(IVec3::ZERO, IVec3::splat(15), B);
        iter_box(lo, hi).for_each(|p| single.set(p, A));
        iter_box(IVec3::ZERO, IVec3::splat(15)).for_each(|p| single.set(p, B));
        assert_eq!((bulk.count(), bulk.bounds()), (single.count(), single.bounds()));
        assert!(iter_box(lo - 2, hi + 2).all(|p| bulk.get(p) == single.get(p)));
    }

    #[test]
    fn snapshots_are_independent() {
        let mut w = World::default();
        w.fill(IVec3::ZERO, IVec3::splat(40), A);
        let before = w.clone();
        w.set(IVec3::splat(20), B);
        assert_eq!((before.get(IVec3::splat(20)), w.get(IVec3::splat(20))), (A, B));
        assert_eq!(w.changed_sections(&before).into_iter().collect::<Vec<_>>(), [IVec3::ONE]);
    }

    #[test]
    fn block_entities_follow_their_block() {
        let mut w = World::default();
        w.set(IVec3::ONE, A);
        w.set_block_entity(IVec3::ONE, Some(Value::Int(1)));
        w.update(IVec3::ONE, B);
        assert!(w.block_entity(IVec3::ONE).is_some());
        w.set(IVec3::ONE, A);
        assert!(w.block_entity(IVec3::ONE).is_none());
    }
}
