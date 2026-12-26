//! What stops a body in each block state.
use crate::BlockModels;
use aib_core::{IVec3, Registry, StateId};
use glam::Vec3;

/// Lowest and highest corner of a box, with the block spanning 0..1.
pub type Solid = (Vec3, Vec3);

pub fn solids(reg: &Registry, models: &BlockModels, s: StateId) -> Vec<Solid> {
    let (info, b) = (reg.info(s), reg.block(s));
    if !info.blocks_motion || ["DoorBlock", "FenceGateBlock", "LadderBlock", "ScaffoldingBlock"].iter().any(|c| b.is(c)) {
        return vec![];
    }
    let full = vec![(Vec3::ZERO, Vec3::ONE)];
    if info.full_cube {
        return full;
    }
    if b.is("StairBlock") {
        return stairs(reg, s);
    }
    // Each part of a fence, wall or pane is one box, and most other blocks are one box in all.
    let tall = b.is("FenceBlock") || b.is("WallBlock");
    let mut out = vec![];
    for part in models.get(s) {
        let Some(choice) = part.first() else { continue };
        let mut ends: Option<Solid> = None;
        for q in &choice.1.quads {
            let n = (q.pos[1] - q.pos[0]).cross(q.pos[2] - q.pos[0]).normalize_or_zero().abs();
            if n.max_element() > 0.999 {
                for v in q.pos {
                    let v = v.clamp(Vec3::ZERO, Vec3::ONE);
                    ends = Some(ends.map_or((v, v), |(a, b)| (a.min(v), b.max(v))));
                }
            }
        }
        out.extend(ends.map(|(a, b)| (a, if tall { b.with_y(1.5) } else { b })));
    }
    if out.is_empty() { full } else { out }
}

pub fn stairs(reg: &Registry, s: StateId) -> Vec<Solid> {
    let get = |p| reg.get(s, p).unwrap_or("");
    let top = get("half") == "top";
    let (slab, step) = if top { (0.5, 0.0) } else { (0.0, 0.5) };
    let mut out = vec![(Vec3::new(0.0, slab, 0.0), Vec3::new(1.0, slab + 0.5, 1.0))];
    let ahead = match get("facing") {
        "north" => IVec3::NEG_Z,
        "south" => IVec3::Z,
        "west" => IVec3::NEG_X,
        _ => IVec3::X,
    };
    let left = IVec3::new(ahead.z, 0, -ahead.x);
    let shape = get("shape");
    for (x, z) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        let c = IVec3::new(x * 2 - 1, 0, z * 2 - 1);
        let (front, on_left) = (c.dot(ahead) > 0, c.dot(left) > 0);
        let side = if shape.ends_with("left") { on_left } else { !on_left };
        let there = match shape {
            _ if shape.starts_with("outer") => front && side,
            _ if shape.starts_with("inner") => front || side,
            _ => front,
        };
        if there {
            let lo = Vec3::new(x as f32 * 0.5, step, z as f32 * 0.5);
            out.push((lo, lo + 0.5));
        }
    }
    out
}
