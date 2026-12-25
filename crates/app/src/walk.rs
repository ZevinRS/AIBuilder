//! Walking around a build like a player. Close to the game's movement, without copying it exactly.
use aib_core::{IVec3, Registry, StateId, World};
use glam::Vec3;
use rustc_hash::FxHashMap;

pub type Solid = (Vec3, Vec3);

const HALF: f32 = 0.3;
const TALL: f32 = 1.8;
const EYE: f32 = 1.62;
const STEP: f32 = 0.6;
const GRAVITY: f32 = 28.0;
const JUMP: f32 = 8.4;

/// What stops a player in each block state a build uses.
pub struct Shapes {
    solids: FxHashMap<StateId, Vec<Solid>>,
    climb: Vec<StateId>,
    swim: Vec<StateId>,
    /// Collision of displays, which stands apart from the grid.
    loose: Vec<Solid>,
}

impl Shapes {
    pub fn of(reg: &Registry, models: &aib_assets::BlockModels, world: &World) -> Shapes {
        let mut s = Shapes { solids: FxHashMap::default(), climb: vec![], swim: vec![], loose: vec![] };
        s.loose = world.entities().filter(|e| e.kind == "shulker").map(|e| shulker(e)).collect();
        for (_, sec) in world.sections() {
            for i in 0..4096 {
                let id = sec.get(i);
                if id != StateId::AIR && !s.solids.contains_key(&id) {
                    s.solids.insert(id, solids(reg, models, id));
                    let b = reg.block(id);
                    if ["LadderBlock", "VineBlock", "ScaffoldingBlock"].iter().any(|c| b.is(c)) {
                        s.climb.push(id);
                    }
                    if reg.info(id).fluid.is_some() {
                        s.swim.push(id);
                    }
                }
            }
        }
        s
    }

    fn near(&self, world: &World, lo: Vec3, hi: Vec3) -> Vec<Solid> {
        // Fences reach half a block above their own cell.
        let (a, b) = ((lo - Vec3::Y * 0.5).floor().as_ivec3(), hi.floor().as_ivec3());
        aib_core::world::iter_box(a, b)
            .flat_map(|p| self.solids.get(&world.get(p)).into_iter().flatten().map(move |(l, h)| (*l + p.as_vec3(), *h + p.as_vec3())))
            .chain(self.loose.iter().filter(|s| s.0.cmple(hi).all() && s.1.cmpge(lo).all()).copied())
            .collect()
    }
}

/// A shulker is a cube standing on its position, as big as its scale.
fn shulker(e: &aib_core::Entity) -> Solid {
    let size = aib_build::entities::shulker_size(e) as f32;
    let feet = e.pos.as_vec3();
    (feet - Vec3::new(size / 2.0, 0.0, size / 2.0), feet + Vec3::new(size / 2.0, size, size / 2.0))
}

pub fn solids(reg: &Registry, models: &aib_assets::BlockModels, s: StateId) -> Vec<Solid> {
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

#[derive(Default, Clone, Copy)]
pub struct Input {
    /// Where to go, level and at most 1 long.
    pub go: Vec3,
    pub jump: bool,
    pub slow: bool,
    pub fast: bool,
}

pub struct Walker {
    pub feet: Vec3,
    speed: Vec3,
    grounded: bool,
    /// Pass through walls while still standing on floors.
    pub noclip: bool,
    /// Trails behind the feet, so steps feel like slopes.
    eye: f32,
}

fn body(feet: Vec3) -> Solid {
    (feet - Vec3::new(HALF, 0.0, HALF), feet + Vec3::new(HALF, TALL, HALF))
}

/// How far a body can go along one axis. Solids it is already inside do not hold it.
fn clear(b: Solid, solids: &[Solid], axis: usize, mut by: f32) -> f32 {
    const E: f32 = 1e-4;
    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
    for s in solids {
        if b.1[u] <= s.0[u] + E || b.0[u] >= s.1[u] - E || b.1[v] <= s.0[v] + E || b.0[v] >= s.1[v] - E {
            continue;
        }
        if by > 0.0 && b.1[axis] <= s.0[axis] + E {
            by = by.min((s.0[axis] - b.1[axis]).max(0.0));
        } else if by < 0.0 && b.0[axis] >= s.1[axis] - E {
            by = by.max((s.1[axis] - b.0[axis]).min(0.0));
        }
    }
    by
}

impl Walker {
    pub fn new(feet: Vec3) -> Walker {
        Walker { feet, speed: Vec3::ZERO, grounded: false, noclip: false, eye: feet.y }
    }

    /// Whether a player fits at a place.
    pub fn fits(shapes: &Shapes, world: &World, feet: Vec3) -> bool {
        let (lo, hi) = body(feet);
        shapes.near(world, lo, hi).iter().all(|s| (hi - 1e-3).cmple(s.0).any() || (lo + 1e-3).cmpge(s.1).any())
    }

    /// Stands on a block, or on the first place above it with room.
    pub fn on(shapes: &Shapes, world: &World, block: IVec3) -> Walker {
        let mut feet = block.as_vec3() + Vec3::new(0.5, 1.0, 0.5);
        for _ in 0..512 {
            if Walker::fits(shapes, world, feet) {
                break;
            }
            feet.y += 1.0;
        }
        Walker::new(feet)
    }

    pub fn eye(&self) -> Vec3 {
        self.feet.with_y(self.eye + EYE)
    }

    /// Moves for `dt` seconds. True while anything is still moving.
    pub fn step(&mut self, shapes: &Shapes, world: &World, ground: f32, input: Input, dt: f32) -> bool {
        let before = (self.feet, self.eye);
        let n = (dt * 120.0).ceil().max(1.0);
        for _ in 0..n as u32 {
            self.tick(shapes, world, ground, input, dt / n);
        }
        self.feet.distance(before.0) > 1e-4 || (self.eye - before.1).abs() > 1e-4 || !self.grounded && self.speed.y != 0.0
    }

    fn tick(&mut self, shapes: &Shapes, world: &World, ground: f32, input: Input, dt: f32) {
        let within = |list: &[StateId], up: f32| list.contains(&world.get((self.feet + Vec3::Y * up).floor().as_ivec3()));
        let (climbing, swimming) = (within(&shapes.climb, 0.1), within(&shapes.swim, 0.4));
        let pace = if input.slow { 1.3 } else if input.fast { 7.0 } else { 4.3 } * if swimming { 0.6 } else { 1.0 };
        let want = input.go * pace;
        let ease = 1.0 - (-dt * if self.grounded { 16.0 } else { 7.0 }).exp();
        self.speed.x += (want.x - self.speed.x) * ease;
        self.speed.z += (want.z - self.speed.z) * ease;
        if input.go == Vec3::ZERO && self.speed.with_y(0.0).length() < 0.05 {
            (self.speed.x, self.speed.z) = (0.0, 0.0);
        }
        self.speed.y = (self.speed.y - GRAVITY * dt).max(-40.0);
        if swimming {
            self.speed.y = if input.jump { 3.0 } else { self.speed.y.max(if input.slow { -4.0 } else { -1.5 }) };
        } else if input.jump && self.grounded {
            self.speed.y = JUMP;
        }

        // Sideways, stepping up onto low things on the way.
        let by = self.speed.with_y(0.0) * dt;
        let reach = Vec3::new(by.x.abs(), STEP, by.z.abs()) + 0.01;
        let (lo, hi) = body(self.feet);
        let solids = shapes.near(world, lo - reach, hi + reach);
        let slide = |mut feet: Vec3| {
            for axis in [0, 2] {
                feet[axis] += clear(body(feet), &solids, axis, by[axis]);
            }
            feet
        };
        let mut to = slide(self.feet);
        let far = |f: Vec3| (f - self.feet).with_y(0.0).length_squared();
        let mut blocked = far(to) + 1e-9 < by.length_squared();
        if blocked && self.grounded {
            let up = self.feet + Vec3::Y * clear(body(self.feet), &solids, 1, STEP);
            let mut over = slide(up);
            if far(over) > far(to) + 1e-9 {
                over.y += clear(body(over), &solids, 1, self.feet.y - over.y);
                blocked = far(over) + 1e-9 < by.length_squared();
                to = over;
            }
        }
        if blocked && self.noclip {
            to.x = self.feet.x + by.x;
            to.z = self.feet.z + by.z;
        }
        self.feet = to;

        if climbing {
            self.speed.y = if input.jump || blocked && input.go != Vec3::ZERO { 2.6 } else if input.slow { 0.0 } else { self.speed.y.max(-3.0) };
        }
        let fall = self.speed.y * dt;
        let (lo, hi) = body(self.feet);
        let solids = shapes.near(world, lo - fall.abs() - 0.01, hi + fall.abs() + 0.01);
        let mut went = clear(body(self.feet), &solids, 1, fall);
        if self.feet.y + went < ground {
            went = (ground - self.feet.y).max(fall);
        }
        self.feet.y += went;
        self.grounded = fall < 0.0 && went > fall + 1e-7;
        if went != fall {
            self.speed.y = 0.0;
        }
        // Falling is followed exactly; steps are smoothed.
        self.eye += (self.feet.y - self.eye) * if self.grounded { 1.0 - (-dt * 18.0).exp() } else { 1.0 };
        if (self.eye - self.feet.y).abs() < 1e-3 {
            self.eye = self.feet.y;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walk(w: &mut Walker, shapes: &Shapes, world: &World, go: Vec3, seconds: f32) {
        for _ in 0..(seconds * 60.0) as u32 {
            w.step(shapes, world, -50.0, Input { go, ..Default::default() }, 1.0 / 60.0);
        }
    }

    #[test]
    fn walks_climbs_and_passes_through_walls() {
        let app = crate::state::App::load().unwrap();
        let reg = &app.assets.registry;
        let s = |n: &str| reg.parse_state(n).unwrap();
        let v = IVec3::new;
        let mut w = World::default();
        w.fill(v(0, 0, 0), v(30, 0, 8), s("stone"));
        // A slab, then stairs up to a platform, then a wall two high with a floor beyond it.
        w.fill(v(5, 1, 0), v(5, 1, 8), s("stone_slab"));
        w.fill(v(10, 1, 0), v(10, 1, 8), s("oak_stairs[facing=east]"));
        w.fill(v(11, 1, 0), v(11, 2, 8), s("stone"));
        w.fill(v(11, 2, 0), v(11, 2, 8), s("oak_stairs[facing=east]"));
        w.fill(v(12, 1, 0), v(30, 2, 8), s("stone"));
        w.fill(v(18, 3, 0), v(18, 5, 8), s("oak_fence[north=true,south=true]"));
        w.fill(v(25, 3, 4), v(25, 9, 4), s("stone"));
        w.fill(v(24, 3, 4), v(24, 9, 4), s("ladder[facing=west]"));
        let shapes = Shapes::of(reg, &app.assets.models, &w);
        let mut p = Walker::on(&shapes, &w, v(2, 0, 4));
        walk(&mut p, &shapes, &w, Vec3::ZERO, 0.5);
        assert!((p.feet.y - 1.0).abs() < 1e-3, "stands on the floor: {}", p.feet);
        assert!(!p.step(&shapes, &w, -50.0, Input::default(), 0.016), "rests");
        walk(&mut p, &shapes, &w, Vec3::X, 6.0);
        assert!((p.feet.y - 3.0).abs() < 1e-3 && p.feet.x > 16.0 && p.feet.x < 18.2, "climbs stairs and stops at the fence: {}", p.feet);
        p.noclip = true;
        walk(&mut p, &shapes, &w, Vec3::X, 1.0);
        p.noclip = false;
        assert!((p.feet.y - 3.0).abs() < 1e-3 && p.feet.x > 19.0, "passes through and stays on the floor: {}", p.feet);
        walk(&mut p, &shapes, &w, Vec3::X, 2.5);
        assert!(p.feet.y > 5.0, "climbs the ladder: {}", p.feet);
        // A solid display slab off the grid is stepped onto, and stood on at its real height.
        let setup = aib_build::Setup { limits: aib_build::limits::Limits { displays: true, ..Default::default() }, ..Default::default() };
        let code = r#"fill(0,0,0,12,0,6,"stone") display{x=5.3,y=1,z=1.2,size={3,0.5,3},block="gold_block",solid=true}"#;
        let d = aib_build::run(reg, &World::default(), &setup, code, true, std::time::Duration::from_secs(5)).unwrap().world;
        let ds = Shapes::of(reg, &app.assets.models, &d);
        assert!(!ds.loose.is_empty());
        let mut r = Walker::on(&ds, &d, v(2, 0, 2));
        walk(&mut r, &ds, &d, Vec3::X, 1.0);
        assert!((r.feet.y - 1.5).abs() < 1e-3 && r.feet.x > 5.3, "stands on the display: {}", r.feet);
        // Low ceilings stop a jump, and a block is too high to step onto.
        let mut q = Walker::on(&shapes, &w, v(8, 0, 4));
        w.set(v(9, 1, 4), s("stone"));
        walk(&mut q, &shapes, &w, Vec3::X, 1.0);
        assert!((q.feet.x - 8.7).abs() < 0.02, "stopped by a block: {}", q.feet);
        for i in 0..60 {
            q.step(&shapes, &w, -50.0, Input { go: Vec3::X, jump: i < 5, ..Default::default() }, 1.0 / 60.0);
        }
        assert!(q.feet.x > 9.0, "jumps onto it: {}", q.feet);
    }
}
