//! Cleans up surfaces: fills grooves one block wide and removes single ridges and bumps, which is
//! what makes turned or freehand shapes look ragged.
use crate::palette::Mask;
use aib_core::world::{SIZE, local_index, local_pos, section_of};
use aib_core::{IVec3, Registry, StateId, World};
use rayon::prelude::*;

const DYES: [&str; 16] = ["light_blue", "light_gray", "white", "orange", "magenta", "yellow", "lime", "pink", "gray", "cyan", "purple", "blue", "brown", "green", "red", "black"];

/// Wool and concrete of one colour belong to one surface.
fn family(name: &str) -> &str {
    let dyed = ["_wool", "_concrete", "_terracotta", "_concrete_powder", "_glazed_terracotta"].iter().any(|e| name.ends_with(e));
    DYES.iter().find(|d| dyed && name.starts_with(**d)).copied().unwrap_or(name)
}

/// Returns how many blocks changed and the box they are in.
pub fn tidy(reg: &Registry, world: &mut World, piece: Option<u8>, area: Option<(IVec3, IVec3)>, only: Option<&Mask>, passes: u32) -> (u64, IVec3, IVec3) {
    let (mut n, mut lo, mut hi) = (0, IVec3::MAX, IVec3::MIN);
    for _ in 0..passes {
        let was = n;
        // Filling first keeps rows of ridges and grooves from trading places.
        for fill in [true, false] {
            let w = &*world;
            let full = |s: StateId| reg.info(s).full_cube && only.is_none_or(|m| m.has(s));
            let alike = |a: StateId, b: StateId| full(a) && full(b) && (only.is_some() || family(reg.block(a).short()) == family(reg.block(b).short()));
            let within = |p: IVec3| area.is_none_or(|(a, b)| p.cmpge(a).all() && p.cmple(b).all());
            let id = |p: IVec3| w.section(section_of(p)).map_or(0, |s| s.piece(local_index(p)));
            let own = |p: IVec3| piece.is_none_or(|i| id(p) == i);
            let axes = [IVec3::X, IVec3::Y, IVec3::Z];
            let new = |p: IVec3| -> Option<(StateId, IVec3)> {
                let s = w.get(p);
                if (s == StateId::AIR) != fill || !fill && (!full(s) || !own(p)) {
                    return None;
                }
                for (a, b) in axes.iter().flat_map(|a| axes.iter().filter(move |b| *b != a).flat_map(move |b| [(*a, *b), (*a, -*b)])) {
                    let (left, right, under) = (w.get(p + a), w.get(p - a), w.get(p + b));
                    if w.get(p - b) != StateId::AIR || !full(under) || !own(p + b) {
                        continue;
                    }
                    if fill && alike(left, right) && alike(left, under) && own(p + a) {
                        return Some((under, p + b));
                    }
                    // Only on something wider, so thin walls and posts stay.
                    if !fill && left == StateId::AIR && right == StateId::AIR && alike(s, under) && alike(under, w.get(p + b + a)) && alike(under, w.get(p + b - a)) {
                        return Some((StateId::AIR, p));
                    }
                }
                None
            };
            let keys: Vec<IVec3> = w.sections().map(|(k, _)| k).filter(|k| area.is_none_or(|(a, b)| k.cmpge(section_of(a)).all() && k.cmple(section_of(b)).all())).collect();
            let done: Vec<(IVec3, StateId, u8)> = keys
                .par_iter()
                .flat_map_iter(|k| (0..4096).map(move |i| k * SIZE + local_pos(i)))
                .filter(|p| within(*p))
                .filter_map(|p| new(p).map(|(s, from)| (p, s, id(from))))
                .collect();
            let kept = world.piece;
            for (p, s, i) in done {
                world.piece = i;
                world.set(p, s);
                (n, lo, hi) = (n + 1, lo.min(p), hi.max(p));
            }
            world.piece = kept;
        }
        if n == was {
            break;
        }
    }
    (n, lo, hi)
}
