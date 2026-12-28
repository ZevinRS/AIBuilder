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

/// Which piece of the build each block belongs to. Meaningless where there is air.
#[derive(Clone)]
enum Tags {
    Uniform(u8),
    Dense(Box<[u8; VOLUME]>),
}

/// A 16x16x16 cube of blocks.
#[derive(Clone)]
pub struct Section {
    blocks: Blocks,
    tags: Tags,
    solid: u16,
    /// Extra data such as sign text, keyed by [`local_index`].
    pub block_entities: BTreeMap<u16, Arc<Value>>,
    pub entities: Vec<Arc<Entity>>,
}

impl Default for Section {
    fn default() -> Self {
        Section { blocks: Blocks::Uniform(StateId::AIR), tags: Tags::Uniform(0), solid: 0, block_entities: BTreeMap::new(), entities: vec![] }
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

    /// Places a block as part of a piece.
    pub fn put(&mut self, i: usize, s: StateId, piece: u8) {
        self.set(i, s);
        if s == StateId::AIR || self.piece(i) == piece {
            return;
        }
        if self.solid == 1 {
            self.tags = Tags::Uniform(piece);
            return;
        }
        if let Tags::Uniform(t) = self.tags {
            self.tags = Tags::Dense(Box::new([t; VOLUME]));
        }
        if let Tags::Dense(d) = &mut self.tags {
            d[i] = piece;
        }
    }

    pub fn piece(&self, i: usize) -> u8 {
        match &self.tags {
            Tags::Uniform(t) => *t,
            Tags::Dense(d) => d[i],
        }
    }

    /// The piece every block here belongs to, if there is only one.
    pub fn only_piece(&self) -> Option<u8> {
        if let Tags::Uniform(t) = self.tags { Some(t) } else { None }
    }

    pub fn fill(&mut self, s: StateId, piece: u8) {
        self.tags = Tags::Uniform(piece);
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

/// Biomes in squares of 4 blocks, the size the game uses, the same from top to bottom.
#[derive(Clone, PartialEq)]
struct Biomes {
    /// The first one is everywhere that has no square of its own.
    names: Vec<String>,
    /// By chunk, ordered z, x.
    cells: FxHashMap<(i32, i32), [u8; 16]>,
}

impl Default for Biomes {
    fn default() -> Self {
        Biomes { names: vec![crate::biome::PLAINS.into()], cells: FxHashMap::default() }
    }
}

#[derive(Clone, Default)]
pub struct World {
    sections: FxHashMap<IVec3, Arc<Section>>,
    biomes: Arc<Biomes>,
    /// Names of the pieces after the main one, which is number 0.
    names: Arc<Vec<String>>,
    /// The piece that blocks placed from now on belong to.
    pub piece: u8,
}

/// The piece everything belongs to unless a script says otherwise.
pub const MAIN: &str = "main";

impl World {
    pub fn piece_names(&self) -> impl Iterator<Item = &str> {
        std::iter::once(MAIN).chain(self.names.iter().map(String::as_str))
    }

    /// Names of the biomes in use. The first is the one found wherever nothing else was set.
    pub fn biome_names(&self) -> &[String] {
        &self.biomes.names
    }

    /// The place in [`World::biome_names`] of the biome at a column.
    pub fn biome_index(&self, x: i32, z: i32) -> u8 {
        self.biomes.cells.get(&(x >> 4, z >> 4)).map_or(0, |c| c[((z >> 2 & 3) * 4 + (x >> 2 & 3)) as usize])
    }

    pub fn biome_at(&self, x: i32, z: i32) -> &str {
        &self.biomes.names[self.biome_index(x, z) as usize]
    }

    /// Whether there is anything but plains.
    pub fn has_biomes(&self) -> bool {
        *self.biomes != Biomes::default()
    }

    /// Chunks with biomes of their own, ordered z, x.
    pub fn biome_cells(&self) -> impl Iterator<Item = ((i32, i32), &[u8; 16])> {
        self.biomes.cells.iter().map(|(k, v)| (*k, v))
    }

    /// Makes one biome cover everything.
    pub fn set_biome(&mut self, name: &str) {
        self.biomes = Arc::new(Biomes { names: vec![name.into()], cells: FxHashMap::default() });
    }

    /// Sets the biome of the 4-block squares holding these columns.
    pub fn set_biome_at(&mut self, name: &str, columns: impl IntoIterator<Item = (i32, i32)>) {
        let b = Arc::make_mut(&mut self.biomes);
        let i = b.names.iter().position(|n| n == name).unwrap_or_else(|| {
            b.names.push(name.into());
            b.names.len() - 1
        }) as u8;
        for (x, z) in columns {
            b.cells.entry((x >> 4, z >> 4)).or_insert([0; 16])[((z >> 2 & 3) * 4 + (x >> 2 & 3)) as usize] = i;
        }
    }

    /// Whether both worlds would look the same.
    pub fn looks_like(&self, other: &World) -> bool {
        self.same_biomes(other) && self.changed_sections(other).is_empty()
    }

    pub fn same_biomes(&self, other: &World) -> bool {
        Arc::ptr_eq(&self.biomes, &other.biomes) || self.biomes == other.biomes
    }

    /// An empty world with the same pieces and biomes.
    pub fn blank(&self) -> World {
        World { names: self.names.clone(), biomes: self.biomes.clone(), piece: self.piece, ..World::default() }
    }

    pub fn find_piece(&self, name: &str) -> Option<u8> {
        self.piece_names().position(|n| n.eq_ignore_ascii_case(name.trim())).map(|i| i as u8)
    }

    /// The number of a piece, which is created if it is new.
    pub fn add_piece(&mut self, name: &str) -> Option<u8> {
        let name = name.trim();
        if let Some(i) = self.find_piece(name) {
            return Some(i);
        }
        if name.is_empty() || name.len() > 40 || self.names.len() >= 254 {
            return None;
        }
        Arc::make_mut(&mut self.names).push(name.into());
        Some(self.names.len() as u8)
    }

    pub fn piece_at(&self, p: IVec3) -> &str {
        let i = self.sections.get(&section_of(p)).map_or(0, |s| s.piece(local_index(p)));
        self.piece_names().nth(i as usize).unwrap_or(MAIN)
    }

    /// Blocks and entities in each piece that has any.
    pub fn pieces(&self) -> Vec<(String, usize, usize)> {
        let mut n = [(0, 0); 256];
        for s in self.sections.values() {
            match s.only_piece() {
                Some(t) => n[t as usize].0 += s.count(),
                None => (0..VOLUME).filter(|&i| s.get(i) != StateId::AIR).for_each(|i| n[s.piece(i) as usize].0 += 1),
            }
            s.entities.iter().for_each(|e| n[e.piece as usize].1 += 1);
        }
        self.piece_names().zip(n).filter(|(_, (b, e))| b + e > 0).map(|(name, (b, e))| (name.into(), b, e)).collect()
    }

    /// A copy without the pieces for which `hide` is true. Untouched sections stay shared.
    pub fn without(&self, hide: impl Fn(u8) -> bool) -> World {
        let mut out = self.clone();
        for (key, s) in &self.sections {
            let blocks = match s.only_piece() {
                Some(t) => s.count() > 0 && hide(t),
                None => (0..VOLUME).any(|i| s.get(i) != StateId::AIR && hide(s.piece(i))),
            };
            if !blocks && !s.entities.iter().any(|e| hide(e.piece)) {
                continue;
            }
            out.edit_section(*key, |o| {
                for i in (0..VOLUME).filter(|&i| blocks && s.get(i) != StateId::AIR && hide(s.piece(i))) {
                    o.set(i, StateId::AIR);
                    o.block_entities.remove(&(i as u16));
                }
                o.entities.retain(|e| !hide(e.piece));
            });
        }
        out
    }

    /// A copy without the entities for which `hide` is true.
    pub fn without_entities(&self, hide: impl Fn(&Entity) -> bool) -> World {
        let mut out = self.clone();
        for (key, _) in self.sections.iter().filter(|(_, s)| s.entities.iter().any(|e| hide(e))) {
            out.edit_section(*key, |o| o.entities.retain(|e| !hide(e)));
        }
        out
    }

    /// How many entities there are of each kind, by the game's names.
    pub fn entity_kinds(&self) -> std::collections::BTreeMap<String, usize> {
        let mut out = std::collections::BTreeMap::new();
        self.entities().for_each(|e| *out.entry(e.kind.clone()).or_default() += 1);
        out
    }

    /// Moves everything in an inclusive box that `matches` to another piece.
    pub fn assign(&mut self, lo: IVec3, hi: IVec3, piece: u8, matches: impl Fn(StateId) -> bool) -> usize {
        let keys: Vec<IVec3> = self.sections.keys().filter(|k| k.cmpge(section_of(lo)).all() && k.cmple(section_of(hi)).all()).copied().collect();
        let mut n = 0;
        for key in keys {
            let base = key * SIZE;
            self.edit_section(key, |s| {
                for p in iter_box(lo.max(base), hi.min(base + SIZE - 1)) {
                    let i = local_index(p);
                    let b = s.get(i);
                    if b != StateId::AIR && s.piece(i) != piece && matches(b) {
                        s.put(i, b, piece);
                        n += 1;
                    }
                }
            });
        }
        n
    }

    /// Moves every entity in an inclusive box to another piece.
    pub fn assign_entities(&mut self, lo: IVec3, hi: IVec3, piece: u8) -> usize {
        let moves = |e: &Entity| e.piece != piece && e.cell().cmpge(lo).all() && e.cell().cmple(hi).all();
        let keys: Vec<IVec3> = self.sections.iter().filter(|(_, s)| s.entities.iter().any(|e| moves(e))).map(|(k, _)| *k).collect();
        let mut n = 0;
        for k in keys {
            self.edit_section(k, |s| {
                for e in s.entities.iter_mut().filter(|e| moves(e)) {
                    Arc::make_mut(e).piece = piece;
                    n += 1;
                }
            });
        }
        n
    }

    pub fn get(&self, p: IVec3) -> StateId {
        self.sections.get(&section_of(p)).map_or(StateId::AIR, |s| s.get(local_index(p)))
    }

    /// Places a block. Replacing a block with a different one drops its block entity.
    pub fn set(&mut self, p: IVec3, s: StateId) {
        let (i, piece) = (local_index(p), self.piece);
        let old = self.sections.get(&section_of(p)).map_or((StateId::AIR, 0), |sec| (sec.get(i), sec.piece(i)));
        if old.0 == s && (s == StateId::AIR || old.1 == piece) {
            return;
        }
        self.edit_section(section_of(p), |sec| {
            sec.put(i, s, piece);
            if old.0 != s {
                sec.block_entities.remove(&(i as u16));
            }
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
        let piece = self.piece;
        for key in iter_box(slo, shi) {
            let base = key * SIZE;
            let (l, h) = (lo.max(base), hi.min(base + SIZE - 1));
            if s == StateId::AIR && !self.sections.contains_key(&key) {
                continue;
            }
            self.edit_section(key, |sec| {
                if h - l == IVec3::splat(SIZE - 1) {
                    sec.fill(s, piece);
                    return;
                }
                for p in iter_box(l, h) {
                    let i = local_index(p);
                    if sec.get(i) != s {
                        sec.block_entities.remove(&(i as u16));
                    }
                    sec.put(i, s, piece);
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
    pub fn add_entity(&mut self, mut e: Entity) {
        e.piece = self.piece;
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
    fn biomes_cover_squares_of_four() {
        let mut w = World::default();
        w.set(IVec3::ZERO, A);
        let before = w.clone();
        w.set_biome_at("desert", [(-1, -1), (5, 0)]);
        assert_eq!((w.biome_at(-4, -4), w.biome_at(-5, -1), w.biome_at(0, 0), w.biome_at(7, 3)), ("desert", "plains", "plains", "desert"));
        assert!(w.has_biomes() && !w.looks_like(&before) && w.changed_sections(&before).is_empty());
        w.set_biome("jungle");
        assert_eq!((w.biome_at(-1, -1), w.biome_names().len()), ("jungle", 1));
    }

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
    fn pieces_can_be_hidden_and_reassigned() {
        let mut w = World::default();
        w.piece = w.add_piece("island").unwrap();
        w.fill(IVec3::ZERO, IVec3::new(31, 15, 15), A);
        w.piece = 0;
        w.set(IVec3::ONE, A); // the same block, now part of the build
        w.set(IVec3::new(0, 16, 0), B);
        assert_eq!(w.pieces(), [("main".into(), 2, 0), ("island".into(), 8191, 0)]);
        assert_eq!((w.piece_at(IVec3::ONE), w.piece_at(IVec3::ZERO)), ("main", "island"));
        let island = w.find_piece("Island").unwrap();
        let build = w.without(|p| p == island);
        assert_eq!((build.count(), build.get(IVec3::ONE), build.get(IVec3::ZERO)), (2, A, StateId::AIR));
        // Sections with nothing hidden are not copied.
        assert!(!w.without(|p| p == island).changed_sections(&w).contains(&IVec3::Y));
        assert_eq!(w.assign(IVec3::ZERO, IVec3::splat(3), 0, |s| s == A), 63);
        assert_eq!(w.without(|p| p == 0).count(), 8191 - 63);
    }

    #[test]
    fn kinds_of_entity_can_be_hidden() {
        let mut w = World::default();
        w.set(IVec3::ONE, A);
        for (kind, x) in [("armor_stand", 1.5), ("cushion", 2.5), ("armor_stand", 40.5)] {
            w.add_entity(Entity { kind: kind.into(), pos: glam::DVec3::new(x, 1.0, 1.5), data: Value::Int(0), piece: 0 });
        }
        let less = w.without_entities(|e| e.kind == "armor_stand");
        assert_eq!((w.entity_kinds()["armor_stand"], less.entity_kinds().into_iter().collect::<Vec<_>>()), (2, vec![("cushion".to_string(), 1)]));
        assert_eq!(less.count(), 1);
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
