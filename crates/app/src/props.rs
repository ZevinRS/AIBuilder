//! Checks for things made of displays, and for gaps left in walls.
use aib_build::loose;
use aib_build::model::{Hull, Piece, clusters, displays};
use aib_core::world::{iter_box, local_pos};
use aib_core::{Dir, IVec3, Registry, StateId, World};
use glam::{DVec3, Vec3};
use rustc_hash::FxHashSet;

pub struct Slip {
    pub what: String,
    pub at: IVec3,
    pub area: (IVec3, IVec3),
}

/// Displays that touch each other, taken to be one object.
pub struct Prop {
    pub pieces: Vec<Piece>,
    pub lo: DVec3,
    pub hi: DVec3,
}

impl Prop {
    pub fn area(&self) -> (IVec3, IVec3) {
        ((self.lo + 0.01).floor().as_ivec3(), (self.hi - 0.01).floor().as_ivec3())
    }
    /// What most of it is made of.
    pub fn name(&self) -> String {
        let mut n: Vec<(usize, &str)> = vec![];
        for p in &self.pieces {
            match n.iter_mut().find(|k| k.1 == p.label) {
                Some(k) => k.0 += 1,
                None => n.push((1, &p.label)),
            }
        }
        let top = n.iter().max_by_key(|k| (k.0, k.1)).map_or("", |k| k.1);
        if self.pieces.len() == 1 { format!("{top} display") } else { format!("prop of {} displays, mostly {top},", self.pieces.len()) }
    }
}

fn extent(h: &Hull) -> DVec3 {
    DVec3::new(h.reach(DVec3::X), h.reach(DVec3::Y), h.reach(DVec3::Z))
}

pub fn props(reg: &Registry, w: &World) -> Vec<Prop> {
    let mut pieces: Vec<Option<Piece>> = displays(reg, w).into_iter().map(|p| Some(p.1)).collect();
    let all: Vec<Piece> = pieces.iter_mut().map(|p| p.take().unwrap()).collect();
    let sets = clusters(&all);
    let mut all: Vec<Option<Piece>> = all.into_iter().map(Some).collect();
    sets.into_iter()
        .map(|s| {
            let pieces: Vec<Piece> = s.into_iter().filter_map(|i| all[i].take()).collect();
            let lo = pieces.iter().map(|p| p.hull.c - extent(&p.hull)).fold(DVec3::INFINITY, DVec3::min);
            let hi = pieces.iter().map(|p| p.hull.c + extent(&p.hull)).fold(DVec3::NEG_INFINITY, DVec3::max);
            Prop { pieces, lo, hi }
        })
        .collect()
}

/// Points spread through a box, each standing for the same share of it.
fn points(h: &Hull) -> impl Iterator<Item = DVec3> + '_ {
    const N: i32 = 5;
    iter_box(IVec3::ZERO, IVec3::splat(N - 1)).map(|i| {
        let f = (i.as_dvec3() + 0.5) / N as f64 * 2.0 - 1.0;
        h.c + h.e[0] * f.x + h.e[1] * f.y + h.e[2] * f.z
    })
}

/// Points all over a box, ends included, no more than about a third of a block apart.
fn lattice(h: &Hull) -> impl Iterator<Item = DVec3> + '_ {
    let n = h.e.map(|e| ((e.length() * 6.0).ceil() as i32).clamp(1, 60));
    iter_box(IVec3::ZERO, IVec3::from(n)).filter(move |i| (0..3).any(|a| i[a] == 0 || i[a] == n[a])).map(move |i| h.c + (0..3).map(|a| h.e[a] * (i[a] as f64 / n[a] as f64 * 2.0 - 1.0)).sum::<DVec3>())
}

/// Props that run into blocks, hang over an edge or float.
pub fn misplaced(reg: &Registry, w: &World, solids: &mut dyn FnMut(StateId) -> Vec<(Vec3, Vec3)>) -> Vec<Slip> {
    /// Trim is often sunk this far into the wall it sits on.
    const SUNK: f64 = 0.2;
    let mut out = vec![];
    for p in props(reg, w) {
        let area = p.area();
        let mut say = |what: String, at: IVec3| out.push(Slip { what, at, area });
        // Barriers are often its own collision.
        let real = |s: StateId| loose::counts(reg, s);
        let cube = |q: DVec3| Some(w.get(q.floor().as_ivec3())).is_some_and(|s| reg.info(s).full_cube && real(s));
        // Legs and poles may stand in the ground, but nothing should run through what is beside it.
        let mut into: Option<StateId> = None;
        let mut deep = 0.0;
        for x in &p.pieces {
            let [a, b, c] = x.hull.e;
            let share = a.cross(b).dot(c).abs() * 8.0 / 125.0;
            for q in points(&x.hull).filter(|q| q.y > p.lo.y + 0.3) {
                if cube(q) && Dir::HORIZONTAL.into_iter().all(|d| cube(q + d.offset().as_dvec3() * SUNK)) && cube(q + DVec3::Y * SUNK) {
                    deep += share;
                    into = Some(w.get(q.floor().as_ivec3()));
                }
            }
        }
        if let Some(s) = into.filter(|_| deep > 0.015) {
            say(format!("{} running into {}", p.name(), reg.block(s).short()), area.0);
            continue;
        }
        let mut touches = |q: DVec3, near: f32, leaves: bool| {
            iter_box((q - near as f64).floor().as_ivec3(), (q + near as f64).floor().as_ivec3()).any(|c| {
                let s = w.get(c);
                let r = (q - c.as_dvec3()).as_vec3();
                real(s) && (leaves || !reg.block(s).is("LeavesBlock")) && solids(s).iter().any(|(a, b)| r.cmpge(*a - near).all() && r.cmple(*b + near).all())
            })
        };
        let mut within = |q: DVec3, near: f32| touches(q, near, true);
        // The spots it stands on: everything that reaches down as far as its lowest part.
        let mut feet: Vec<DVec3> = vec![];
        for x in &p.pieces {
            let e = extent(&x.hull);
            if x.hull.c.y - e.y < p.lo.y + 0.06 {
                let long = |v: DVec3| DVec3::new(v.x, 0.0, v.z);
                // Long parts rest on both of their ends.
                for v in x.hull.e.map(long).into_iter().filter(|v| v.length() > 0.4) {
                    feet.extend([1.0, -1.0].map(|s| DVec3::new(x.hull.c.x, p.lo.y, x.hull.c.z) + v * s * 0.9));
                }
                feet.push(DVec3::new(x.hull.c.x, p.lo.y, x.hull.c.z));
            }
        }
        let held = feet.iter().filter(|f| within(**f, 0.12)).count();
        if held > 0 && !feet.iter().any(|f| touches(*f, 0.12, false)) && !p.pieces.iter().any(|x| lattice(&x.hull).any(|q| touches(q, 0.05, false))) {
            say(format!("{} resting on leaves", p.name()), area.0);
            continue;
        }
        let mut within = |q: DVec3, near: f32| touches(q, near, true);
        if held == 0 {
            if p.pieces.len() > 1 && !p.pieces.iter().any(|x| lattice(&x.hull).any(|q| within(q, 0.3))) {
                say(format!("{} touching nothing", p.name()), area.0);
            }
        } else if p.pieces.len() > 1 && held < feet.len() {
            // A sign held at one end is fine, but something standing on the ground needs all of it.
            let wall = p.pieces.iter().any(|x| extent(&x.hull).y > 0.2 && points(&x.hull).any(|q| q.y > p.lo.y + 0.6 && within(q, 0.05)));
            if !wall {
                say(format!("{} standing partly over an edge", p.name()), area.0);
            }
        }
    }
    out
}

/// Long openings one block high or wide, straight through a wall that shelters something.
pub fn slits(reg: &Registry, w: &World, keys: &[IVec3]) -> Vec<Slip> {
    use rayon::prelude::*;
    // A new roof can leave a gap over a wall in the section below.
    let all: FxHashSet<IVec3> = keys.iter().flat_map(|k| [*k, *k - IVec3::Y]).collect();
    let mut out: Vec<Slip> = keys.par_iter().flat_map_iter(|k| slits_in(reg, w, *k)).collect();
    out.extend(all.into_par_iter().flat_map_iter(|k| eaves_in(reg, w, k)).collect::<Vec<_>>());
    out
}

/// Slots between the top of an outside wall and the roof over it, which let the sky into the
/// room or attic behind. They come from a roof drawn wider or higher than its walls.
fn eaves_in(reg: &Registry, w: &World, k: IVec3) -> Vec<Slip> {
    let Some(sec) = w.section(k) else { return vec![] };
    let open = |p: IVec3| reg.info(w.get(p)).air;
    let covered = |p: IVec3| (1..=48).any(|y| !open(p + IVec3::Y * y));
    let slot = |p: IVec3, d: IVec3| -> Option<i32> {
        // `p` is right on top of the wall, `d` points outdoors.
        if !reg.info(w.get(p - IVec3::Y)).full_cube || aib_build::cuts::terrain(reg.block(w.get(p - IVec3::Y)).short()) || !(open(p) && open(p + d) && open(p + d - IVec3::Y)) {
            return None;
        }
        let tall = (1..=2).find(|h| !open(p + IVec3::Y * *h))?;
        let over = reg.block(w.get(p + IVec3::Y * tall));
        if !(over.is("StairBlock") || over.is("SlabBlock")) {
            return None;
        }
        let outdoors = (1..=5).take_while(|n| open(p + d * *n - IVec3::Y)).any(|n| !covered(p + d * n - IVec3::Y));
        let sheltered = (1..=3).all(|n| open(p - d * n) && covered(p - d * n));
        (outdoors && sheltered).then_some(tall)
    };
    let mut out = vec![];
    for i in (0..4096).filter(|i| reg.info(sec.get(*i)).full_cube) {
        let p = k * 16 + local_pos(i) + IVec3::Y;
        if !open(p) {
            continue;
        }
        for d in [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z] {
            let along = IVec3::new(d.z.abs(), 0, d.x.abs());
            let Some(tall) = slot(p, d).filter(|_| slot(p - along, d).is_none()) else { continue };
            let n = (1..64).find(|n| slot(p + along * *n, d).is_none()).unwrap_or(64);
            if n >= 4 {
                out.push(Slip { what: "gap between the top of a wall and the roof".into(), at: p, area: (p, p + along * (n - 1) + IVec3::Y * (tall - 1)) });
            }
        }
    }
    out
}

fn slits_in(reg: &Registry, w: &World, k: IVec3) -> Vec<Slip> {
    let solid = |p: IVec3| {
        let s = w.get(p);
        reg.info(s).blocks_motion && loose::counts(reg, s) && !reg.block(s).is("LeavesBlock")
    };
    let cube = |p: IVec3| reg.info(w.get(p)).full_cube;
    // A lone pane does not close anything.
    let open = |p: IVec3| reg.info(w.get(p)).air || lone_pane(reg, w, p);
    let covered = |p: IVec3| (1..=12).any(|y| solid(p + IVec3::Y * y));
    let mut seen: FxHashSet<(IVec3, bool, bool)> = FxHashSet::default();
    let mut out = vec![];
    if let Some(sec) = w.section(k) {
        // Every opening has a block under it, which may be in the section below.
        for i in (0..4096).filter(|i| reg.info(sec.get(*i)).full_cube) {
            let p = k * 16 + local_pos(i) + IVec3::Y;
            if !open(p) {
                continue;
            }
            for along in [IVec3::X, IVec3::Z] {
                let out_of = IVec3::new(along.z, 0, along.x);
                let through = |q: IVec3| open(q) && open(q + out_of) && open(q - out_of);
                // Flat: a block above and below all the way, closed at both ends.
                // The wall below has an open side, unlike the ground under a deck.
                let wall = |q: IVec3| open(q + out_of) || open(q - out_of);
                let flat = |q: IVec3| through(q) && cube(q - IVec3::Y) && wall(q - IVec3::Y) && wall(q + IVec3::Y) && solid(q + IVec3::Y);
                if flat(p) && !flat(p - along) && seen.insert((p, along.x == 1, true)) {
                    let n = (1..40).find(|n| !flat(p + along * *n)).unwrap_or(40);
                    if (3..40).contains(&n) && solid(p - along) && solid(p + along * n) && (covered(p + along * (n / 2) + out_of) || covered(p + along * (n / 2) - out_of)) {
                        out.push(Slip { what: "gap one block high through a wall".into(), at: p, area: (p, p + along * (n - 1)) });
                    }
                }
                // Upright: full blocks on both sides all the way.
                let tall = |q: IVec3| through(q) && cube(q - along) && cube(q + along);
                if tall(p) && seen.insert((p, along.x == 1, false)) {
                    let n = (1..40).find(|n| !tall(p + IVec3::Y * *n)).unwrap_or(40);
                    if (4..40).contains(&n) && solid(p + IVec3::Y * n) && (covered(p + out_of) != covered(p - out_of)) {
                        out.push(Slip { what: "gap one block wide through a wall".into(), at: p, area: (p, p + IVec3::Y * (n - 1)) });
                    }
                }
            }
        }
    }
    out
}

/// Glass standing by itself as a thin post.
pub fn lone_pane(reg: &Registry, w: &World, p: IVec3) -> bool {
    let s = w.get(p);
    reg.block(s).short().ends_with("glass_pane") && ["north", "south", "east", "west"].iter().all(|d| reg.get(s, d) == Some("false"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn roofs_that_do_not_meet_let_the_sky_in() {
        let assets = aib_assets::Assets::load(aib_assets::setup::DEFAULT_VERSION).unwrap();
        let reg = &assets.registry;
        let kit = include_str!("../../../prompts/kit.luau");
        let holes = |code: &str| {
            let base = r#"fill(-3,0,-6,16,0,16,"stone") fill(0,1,0,12,5,8,"white_concrete") fill(1,1,1,11,5,7,"air")
                roof{x1=0,x2=12,z1=0,z2=8,y=5,stairs="spruce_stairs",gable="oak_planks",ridge="x"} "#;
            let w = aib_build::run(reg, &World::default(), &aib_build::Setup { kit: kit.into(), ..Default::default() }, &format!("{base}{code}"), true, Duration::from_secs(5)).unwrap().world;
            crate::inside::roof_holes(reg, &assets.models, &w, &crate::inside::find(reg, &w, None).0)
        };
        assert_eq!(holes(""), []);
        assert_eq!(holes(r#"set(6,8,6,"air")"#).len(), 1);
        for facing in ["south", "north"] {
            let z = if facing == "south" { 8 } else { 0 };
            for (width, height) in [(3, 1), (3, 2), (5, 2)] {
                assert_eq!(holes(&format!(r#"dormer{{x=6,z={z},y=6,facing="{facing}",block="spruce",wall="white_concrete",width={width},height={height}}}"#)), [], "{facing} {width} {height}");
            }
        }
        // A side left open is a porch, not a leak.
        assert_eq!(holes(r#"fill(0,1,8,12,5,8,"air") fill(0,6,5,12,9,9,"air")"#), []);
    }

    #[test]
    fn finds_misplaced_props_and_gaps() {
        let assets = aib_assets::Assets::load(aib_assets::setup::DEFAULT_VERSION).unwrap();
        let reg = &assets.registry;
        let limits = aib_build::limits::Limits { displays: true, ..Default::default() };
        let run = |code: &str| {
            let base = r#"fill(0,0,0,40,0,20,"stone")
                function chair(x,y,z)
                    for i=0,1 do for j=0,1 do display{x=x+i*1.4,y=y,z=z+j*0.6,size={0.1,0.4,0.1},block="oak_planks"} end end
                    display{x=x-0.1,y=y+0.4,z=z-0.1,size={1.6,0.1,0.8},block="red_wool"}
                end "#;
            aib_build::run(reg, &World::default(), &aib_build::Setup { limits: limits.clone(), ..Default::default() }, &format!("{base}{code}"), true, Duration::from_secs(5)).unwrap().world
        };
        let slips = |w: &World| -> Vec<String> { misplaced(reg, w, &mut |s| crate::walk::solids(reg, &assets.models, s)).into_iter().map(|s| s.what).collect() };
        assert_eq!(slips(&run(r#"chair(5,1,5) fill(9,1,4,9,1,8,"stone") chair(10.2,1,5) display{x=9,y=1.5,z=9,size={1,1,0.3},block="oak_planks"}"#)), [] as [String; 0]);
        let bad = slips(&run(r#"chair(5,1,5) fill(6,1,5,8,2,8,"iron_block")"#));
        assert!(matches!(&bad[..], [s] if s.ends_with("running into iron_block")), "{bad:?}");
        let bad = slips(&run(r#"fill(0,1,0,5,1,10,"stone") chair(5.2,2,5)"#));
        assert!(matches!(&bad[..], [s] if s.ends_with("standing partly over an edge")), "{bad:?}");
        let bad = slips(&run("chair(5,6,5)"));
        assert!(matches!(&bad[..], [s] if s.ends_with("touching nothing")), "{bad:?}");

        // A house with a door and a glazed window, then with a missing row and a missing column.
        let house = r#"fill(5,1,5,15,6,15,"oak_planks") fill(6,1,6,14,5,14,"air") fill(9,1,5,9,2,5,"air") fill(5,2,9,5,3,11,"glass_pane")"#;
        let gaps = |code: &str| -> Vec<(String, IVec3)> {
            let w = run(&format!("{house} {code}"));
            let keys: Vec<IVec3> = w.sections().map(|s| s.0).collect();
            slits(reg, &w, &keys).into_iter().map(|s| (s.what, s.area.1 - s.area.0)).collect()
        };
        assert_eq!(gaps(""), []);
        // A roof that fits its walls, and one drawn a block too wide and too high.
        let roof = |over: i32| format!(r#"fill(6,6,6,14,6,14,"air") roof{{x1=5,x2=15,z1={},z2={},y={},stairs="spruce_stairs",ridge="x",gable="oak_planks"}}"#, 5 - over, 15 + over, 6 + over);
        assert_eq!(gaps(&roof(0)), []);
        let wide = gaps(&roof(1));
        assert!(wide.len() == 2 && wide.iter().all(|g| g.0 == "gap between the top of a wall and the roof"), "{wide:?}");
        assert_eq!(gaps(r#"fill(7,4,15,13,4,15,"air")"#), [("gap one block high through a wall".to_string(), IVec3::new(6, 0, 0))]);
        assert_eq!(gaps(r#"fill(15,1,8,15,5,8,"air") fill(15,2,8,15,3,8,"red_stained_glass_pane[north=false,south=false,east=false,west=false]")"#), [("gap one block wide through a wall".to_string(), IVec3::new(0, 4, 0))]);
    }
}
