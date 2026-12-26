//! Finds banks of soil that were left straight and sheer around something, so it looks pasted in.
use crate::script::firm;
use aib_core::world::local_pos;
use aib_core::{IVec3, Registry, StateId, World};
use rustc_hash::FxHashMap;

/// A straight bank: one end of its foot, how many blocks long and how tall it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bank {
    pub at: IVec3,
    pub long: usize,
    pub tall: i32,
}

const TALL: i32 = 3;

pub fn find(reg: &Registry, was: &World, now: &World, least: usize) -> Vec<Bank> {
    let may = crate::terrain::natural(reg);
    let ground = |s: StateId| s != StateId::AIR && firm(reg, s) && may.has(s);
    let soil = |s: StateId| matches!(reg.block(s).short(), "sand" | "red_sand" | "gravel" | "dirt" | "coarse_dirt" | "rooted_dirt" | "grass_block" | "podzol" | "mycelium" | "mud" | "moss_block" | "pale_moss_block" | "snow_block" | "clay" | "dirt_path");
    let open = |s: StateId| !firm(reg, s) && !matches!(reg.block(s).short(), "water" | "lava");
    let dirs = [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z];
    // New faces between ground and open space, by column and side: lowest and highest.
    let mut faces: FxHashMap<(IVec3, usize), (i32, i32, i32)> = FxHashMap::default();
    let bare = |w: &World, q: IVec3, d: IVec3| ground(w.get(q)) && open(w.get(q + d));
    for k in now.changed_sections(was) {
        for p in (0..4096).map(|i| k * 16 + local_pos(i)).filter(|p| now.get(*p) != was.get(*p)) {
            for (i, d) in dirs.iter().enumerate() {
                for q in [p, p - *d] {
                    // The other side may have changed too; count the face once, from the ground's side.
                    if q != p && now.get(q) != was.get(q) || !bare(now, q, *d) || bare(was, q, *d) {
                        continue;
                    }
                    let f = faces.entry((q.with_y(0), i)).or_insert((i32::MAX, i32::MIN, 0));
                    *f = (f.0.min(q.y), f.1.max(q.y), f.2 + 1);
                }
            }
        }
    }
    faces.retain(|(c, i), (lo, hi, n)| {
        let mut top = c.with_y(*hi);
        while top.y - *hi < 40 && ground(now.get(top + IVec3::Y)) {
            top.y += 1;
        }
        let side = *c + dirs[*i];
        // The edge of the whole build is not a cut.
        if (*lo - 40..*lo).all(|y| now.get(side.with_y(y)) == StateId::AIR) {
            return false;
        }
        *n >= TALL && *n * 2 > *hi - *lo && soil(now.get(top)) && open(now.get(top + IVec3::Y)) && (*lo..*hi + 30).all(|y| open(now.get(side.with_y(y))))
    });
    let mut out = vec![];
    for (&(c, i), &(lo, _, tall)) in &faces {
        let along = IVec3::new(dirs[i].z.abs(), 0, dirs[i].x.abs());
        if faces.contains_key(&(c - along, i)) {
            continue;
        }
        let row: Vec<i32> = (0..).map_while(|n| faces.get(&(c + along * n, i))).map(|f| f.2).collect();
        if row.len() >= least {
            out.push(Bank { at: c.with_y(lo), long: row.len(), tall: row.into_iter().max().unwrap_or(tall) });
        }
    }
    out.sort_by_key(|b| (std::cmp::Reverse(b.long as i32 * b.tall), b.at.x, b.at.z));
    out
}
