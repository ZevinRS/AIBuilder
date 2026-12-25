//! Water and lava, following the game's own surface heights, flow directions and texture choices.
use crate::mesh::{Mesh, Mesher, Pad, Quad, cardinal, rgb, split};
use aib_assets::{Layer, SpriteId};
use aib_core::{Dir, IVec3, StateId, registry::Fluid};
use glam::Vec3;

const INSET: f32 = 0.001;
const FULL: f32 = 8.0 / 9.0;

fn is_water(f: &Fluid) -> bool {
    f.id.ends_with("water")
}

impl Mesher<'_> {
    pub(crate) fn fluid(&self, pad: &Pad, mesh: &mut Mesh, s: StateId, f: &Fluid, p: IVec3) {
        let water = is_water(f);
        let same = |at: IVec3| self.reg.info(pad.state(at)).fluid.as_ref().is_some_and(|o| is_water(o) == water);
        let own = |at: IVec3| self.reg.info(pad.state(at)).fluid.as_ref().map_or(0.0, |o| o.amount as f32 / 9.0);
        let shows = |d: Dir| !same(p + d.offset()) && !self.covered(s, d, 1.0, false);
        let up = !same(p + IVec3::Y);
        let down = shows(Dir::Down) && !self.covered(pad.state(p - IVec3::Y), Dir::Up, FULL, false);
        let sides = [Dir::North, Dir::South, Dir::West, Dir::East].map(|d| (d, shows(d)));
        if !up && !down && sides.iter().all(|x| !x.1) {
            return;
        }

        let height = |at: IVec3| {
            if same(at) {
                if same(at + IVec3::Y) { 1.0 } else { own(at) }
            } else if self.reg.info(pad.state(at)).solid_material {
                -1.0
            } else {
                0.0
            }
        };
        let here = height(p);
        let corner = |a: Dir, b: Dir| {
            let (ha, hb) = (height(p + a.offset()), height(p + b.offset()));
            if here >= 1.0 || ha >= 1.0 || hb >= 1.0 {
                return 1.0;
            }
            let (mut sum, mut weight) = (0.0, 0.0);
            let mut add = |h: f32| {
                let w = if h >= 0.8 { 10.0 } else if h >= 0.0 { 1.0 } else { 0.0 };
                sum += h * w;
                weight += w;
            };
            if ha > 0.0 || hb > 0.0 {
                let h = height(p + a.offset() + b.offset());
                if h >= 1.0 {
                    return 1.0;
                }
                add(h);
            }
            [here, ha, hb].into_iter().for_each(&mut add);
            sum / weight
        };
        let (mut nw, mut ne) = (corner(Dir::North, Dir::West), corner(Dir::North, Dir::East));
        let (mut sw, mut se) = (corner(Dir::South, Dir::West), corner(Dir::South, Dir::East));

        let sprites = if water { self.models.water } else { self.models.lava };
        let layer = if water { Layer::Translucent } else { Layer::Solid };
        let tint = if water { rgb(pad.tints.at(p).water) } else { [1.0; 3] };
        let light = |at: IVec3| {
            let (a, b) = (split(self.light_at(pad, at)), split(self.light_at(pad, at + IVec3::Y)));
            [a[0].max(b[0]), a[1].max(b[1])]
        };
        let base = p.as_vec3();
        let mut face = |pos: [Vec3; 4], uv: [[f32; 2]; 4], sprite: SpriteId, shade: f32, light: [f32; 2], both: bool| {
            let mut q = Quad {
                pos: pos.map(|v| v + base),
                uv,
                sprite,
                color: [[tint[0], tint[1], tint[2], 1.0]; 4],
                shade: [shade; 4],
                light: [light; 4],
                layer,
            };
            mesh.push(self.atlas, &q);
            if both {
                q.pos.reverse();
                q.uv.reverse();
                mesh.push(self.atlas, &q);
            }
        };

        if up && !self.covered(pad.state(p + IVec3::Y), Dir::Down, nw.min(sw).min(se).min(ne), true) {
            for h in [&mut nw, &mut ne, &mut sw, &mut se] {
                *h -= INSET;
            }
            let flow = Dir::HORIZONTAL.into_iter().fold(Vec3::ZERO, |sum, d| {
                let at = p + d.offset();
                let info = self.reg.info(pad.state(at));
                if info.fluid.is_some() && !same(at) {
                    return sum;
                }
                let (h, below) = (own(at), at - IVec3::Y);
                let drop = if h > 0.0 {
                    own(p) - h
                } else if !info.blocks_motion && same(below) {
                    own(p) - (own(below) - FULL)
                } else {
                    0.0
                };
                sum + d.offset().as_vec3() * drop
            });
            let (sprite, uv) = if flow.x == 0.0 && flow.z == 0.0 {
                (sprites.still, [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]])
            } else {
                let (s, c) = (flow.z.atan2(flow.x) - std::f32::consts::FRAC_PI_2).sin_cos();
                let (s, c) = (s * 0.25, c * 0.25);
                (sprites.flow, [[-c - s, s - c], [s - c, c + s], [c + s, c - s], [c - s, -c - s]].map(|uv| uv.map(|t| t + 0.5)))
            };
            // Seen from below too, unless everything above the surface is solid or more fluid.
            let open = (-1..=1).any(|x| (-1..=1).any(|z| {
                let at = p + IVec3::new(x, 1, z);
                !same(at) && !self.reg.info(pad.state(at)).solid_render
            }));
            let pos = [Vec3::new(0.0, nw, 0.0), Vec3::new(0.0, sw, 1.0), Vec3::new(1.0, se, 1.0), Vec3::new(1.0, ne, 0.0)];
            face(pos, uv, sprite, cardinal(Dir::Up), light(p), open);
        }

        let floor = if down { INSET } else { 0.0 };
        if down {
            let pos = [Vec3::new(0.0, floor, 0.0), Vec3::new(1.0, floor, 0.0), Vec3::new(1.0, floor, 1.0), Vec3::new(0.0, floor, 1.0)];
            face(pos, [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]], sprites.still, cardinal(Dir::Down), light(p - IVec3::Y), false);
        }

        let side_light = light(p);
        for (d, shown) in sides {
            let (h0, h1, a, b) = match d {
                Dir::North => (nw, ne, [0.0, INSET], [1.0, INSET]),
                Dir::South => (se, sw, [1.0, 1.0 - INSET], [0.0, 1.0 - INSET]),
                Dir::West => (sw, nw, [INSET, 1.0], [INSET, 0.0]),
                _ => (ne, se, [1.0 - INSET, 0.0], [1.0 - INSET, 1.0]),
            };
            let neighbour = pad.state(p + d.offset());
            if !shown || self.covered(neighbour, d.opposite(), h0.max(h1), false) {
                continue;
            }
            let overlay = sprites.overlay.filter(|_| self.reg.info(neighbour).fluid_overlay);
            let pos = [Vec3::new(a[0], h0, a[1]), Vec3::new(b[0], h1, b[1]), Vec3::new(b[0], floor, b[1]), Vec3::new(a[0], floor, a[1])];
            let uv = [[0.0, (1.0 - h0) * 0.5], [0.5, (1.0 - h1) * 0.5], [0.5, 0.5], [0.0, 0.5]];
            face(pos, uv, overlay.unwrap_or(sprites.flow), cardinal(d), side_light, overlay.is_none());
        }
    }

    /// Whether `s`'s face on side `d` hides fluid that reaches `height`. A fluid's surface sits
    /// below the block above it, so that one only hides fluid filling its whole block.
    fn covered(&self, s: StateId, d: Dir, height: f32, above: bool) -> bool {
        let info = self.reg.info(s);
        if !info.occludes {
            return false;
        }
        let mask = self.reg.face_masks[info.faces[d as usize] as usize];
        if mask == [u64::MAX; 4] {
            return !above || height >= 1.0;
        }
        if above || d == Dir::Up || d == Dir::Down || mask == [0; 4] {
            return false;
        }
        // Side masks are stored in rows from the bottom up, four to a value.
        let rows = (height * 16.0).ceil().clamp(0.0, 16.0) as usize;
        (0..rows).all(|r| mask[r / 4] >> (16 * (r % 4)) & 0xffff == 0xffff)
    }
}
