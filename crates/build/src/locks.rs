//! Pieces a script may not change.
use aib_core::world::{SIZE, iter_box, local_pos, section_of};
use aib_core::{IVec3, StateId, World};
use std::sync::Arc;

/// A locked piece as it was when it was locked, and how far above it must stay clear.
pub struct Guard {
    pub name: String,
    pub above: i32,
    pub was: World,
}

impl Guard {
    /// Puts back whatever changed, and says so.
    pub fn enforce(&self, now: &mut World) -> Option<String> {
        let id = self.was.find_piece(&self.name)?;
        let changed = now.changed_sections(&self.was);
        if changed.is_empty() {
            return None;
        }
        let (mut back, mut cleared, mut first) = (0, 0, None);
        let current = now.piece;
        now.piece = id;
        for (key, sec) in self.was.sections() {
            let near = iter_box(key, section_of(key * SIZE + SIZE - 1 + IVec3::Y * self.above)).any(|k| changed.contains(&k));
            if !near || sec.only_piece().is_some_and(|p| p != id) && !sec.entities.iter().any(|e| e.piece == id) {
                continue;
            }
            for i in (0..4096).filter(|&i| sec.piece(i) == id && sec.get(i) != StateId::AIR) {
                let p = key * SIZE + local_pos(i);
                if now.get(p) != sec.get(i) {
                    now.set(p, sec.get(i));
                    now.set_block_entity(p, self.was.block_entity(p).map(|v| (**v).clone()));
                    back += 1;
                    first = first.or(Some(p));
                }
                for q in (1..=self.above).map(|y| p + IVec3::Y * y).take_while(|q| self.was.get(*q) == StateId::AIR) {
                    if now.get(q) != StateId::AIR {
                        now.set(q, StateId::AIR);
                        cleared += 1;
                        first = first.or(Some(q));
                    }
                }
            }
            for e in sec.entities.iter().filter(|e| e.piece == id) {
                if !now.section(key).is_some_and(|s| s.entities.iter().any(|n| Arc::ptr_eq(n, e))) {
                    now.add_entity((**e).clone());
                    back += 1;
                    first = first.or(Some(e.cell()));
                }
            }
        }
        now.piece = current;
        let p = first?;
        let what: Vec<String> = [(back, "put back"), (cleared, "cleared from above it")].iter().filter(|w| w.0 > 0).map(|(n, w)| format!("{n} {w}")).collect();
        Some(format!("\"{}\" is locked, so it stayed as it was ({}, the first at ({}, {}, {})). Work around it, or call unlock(\"{}\") first.", self.name, what.join(", "), p.x, p.y, p.z, self.name))
    }
}
