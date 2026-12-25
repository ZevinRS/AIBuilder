//! Solid shapes as distance functions. Block centres sit on whole coordinates, so a sphere of
//! radius 5 at (0, 0, 0) is 11 blocks wide and centred on that block.
use glam::{Mat4, Vec2, Vec3, Vec3Swizzles};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub enum Shape {
    Box { lo: Vec3, hi: Vec3 },
    Ellipsoid { center: Vec3, radius: Vec3 },
    /// Upright, tapering from `r0` at the bottom to `r1` at the top.
    Cone { base: Vec3, r0: f32, r1: f32, height: f32 },
    Torus { center: Vec3, major: f32, minor: f32 },
    /// A path of points, each with its own thickness.
    Path(Vec<(Vec3, f32)>),
    /// An outline in x and z, extruded between two heights.
    Prism { points: Vec<Vec2>, y0: f32, y1: f32 },
    /// Joined, with `blend` blocks of smoothing where they meet.
    Union(Arc<Shape>, Arc<Shape>, f32),
    Subtract(Arc<Shape>, Arc<Shape>, f32),
    Intersect(Arc<Shape>, Arc<Shape>),
    /// Only the outer layer, this many blocks thick.
    Shell(Arc<Shape>, f32),
    /// A surface that bulges and recedes by `much` blocks, in lumps about `scale` blocks across.
    Rough { shape: Arc<Shape>, much: f32, scale: f32, seed: u32 },
    Transform { shape: Arc<Shape>, inverse: Mat4, forward: Mat4 },
}

impl Shape {
    /// Negative or zero inside.
    pub fn distance(&self, p: Vec3) -> f32 {
        match self {
            Shape::Box { lo, hi } => {
                let q = (p - (*lo + *hi) / 2.0).abs() - (*hi - *lo) / 2.0;
                q.max(Vec3::ZERO).length() + q.max_element().min(0.0)
            }
            Shape::Ellipsoid { center, radius } => {
                let r = *radius + 0.5;
                let d = p - *center;
                if r.x == r.y && r.y == r.z {
                    return d.length() - r.x;
                }
                let k = (d / r).length();
                let g = (d / (r * r)).length();
                if g == 0.0 { -r.min_element() } else { k * (k - 1.0) / g }
            }
            Shape::Cone { base, r0, r1, height } => {
                let t = ((p.y - base.y) / (height - 1.0).max(1.0)).clamp(0.0, 1.0);
                let radial = (p.xz() - base.xz()).length() - (r0 + (r1 - r0) * t + 0.5);
                radial.max(base.y - p.y - 0.5).max(p.y - (base.y + height) + 0.5)
            }
            Shape::Torus { center, major, minor } => {
                let d = p - *center;
                Vec2::new(d.xz().length() - major, d.y).length() - minor - 0.5
            }
            Shape::Path(points) => {
                let single = |(c, r): (Vec3, f32)| (p - c).length() - r - 0.5;
                let mut best = points.first().map_or(f32::MAX, |c| single(*c));
                for w in points.windows(2) {
                    let ((a, ra), (b, rb)) = (w[0], w[1]);
                    let ab = b - a;
                    let t = ((p - a).dot(ab) / ab.length_squared().max(1e-9)).clamp(0.0, 1.0);
                    best = best.min(single((a + ab * t, ra + (rb - ra) * t)));
                }
                best
            }
            Shape::Prism { points, y0, y1 } => {
                let q = p.xz();
                let (mut d, mut inside) = (f32::MAX, false);
                for i in 0..points.len() {
                    let (a, b) = (points[i], points[(i + 1) % points.len()]);
                    let ab = b - a;
                    let t = ((q - a).dot(ab) / ab.length_squared().max(1e-9)).clamp(0.0, 1.0);
                    d = d.min((q - a - ab * t).length());
                    if (a.y > q.y) != (b.y > q.y) && q.x < (b.x - a.x) * (q.y - a.y) / (b.y - a.y) + a.x {
                        inside = !inside;
                    }
                }
                let flat = if inside { -d } else { d - 0.5 };
                flat.max(y0 - 0.5 - p.y).max(p.y - y1 - 0.5)
            }
            Shape::Union(a, b, k) => smooth_min(a.distance(p), b.distance(p), *k),
            Shape::Subtract(a, b, k) => -smooth_min(-a.distance(p), b.distance(p) + 1e-4, *k),
            Shape::Intersect(a, b) => a.distance(p).max(b.distance(p)),
            Shape::Shell(s, t) => {
                let d = s.distance(p);
                d.max(-d - t)
            }
            Shape::Rough { shape, much, scale, seed } => {
                let d = shape.distance(p);
                if d.abs() > *much { d } else { d + (crate::palette::perlin(p / *scale, *seed, 2) - 0.5) * 2.0 * much }
            }
            Shape::Transform { shape, inverse, .. } => shape.distance(inverse.transform_point3(p)),
        }
    }

    pub fn contains(&self, p: Vec3) -> bool {
        self.distance(p) <= 1e-4
    }

    /// A box that holds the whole shape.
    pub fn bounds(&self) -> (Vec3, Vec3) {
        let around = |c: Vec3, r: Vec3| (c - r - 0.5, c + r + 0.5);
        match self {
            Shape::Box { lo, hi } => (*lo, *hi),
            Shape::Ellipsoid { center, radius } => around(*center, *radius),
            Shape::Cone { base, r0, r1, height } => {
                let r = r0.max(*r1) + 0.5;
                (*base - Vec3::new(r, 0.5, r), *base + Vec3::new(r, *height, r))
            }
            Shape::Torus { center, major, minor } => around(*center, Vec3::new(major + minor, *minor, major + minor)),
            Shape::Path(points) => join(points.iter().map(|(c, r)| around(*c, Vec3::splat(*r)))),
            Shape::Prism { points, y0, y1 } => join(points.iter().map(|p| (Vec3::new(p.x, *y0, p.y) - 0.5, Vec3::new(p.x, *y1, p.y) + 0.5))),
            Shape::Union(a, b, k) => {
                let (lo, hi) = join([a.bounds(), b.bounds()].into_iter());
                (lo - *k, hi + *k)
            }
            Shape::Subtract(a, ..) => a.bounds(),
            Shape::Intersect(a, b) => {
                let (a, b) = (a.bounds(), b.bounds());
                (a.0.max(b.0), a.1.min(b.1))
            }
            Shape::Shell(s, _) => s.bounds(),
            Shape::Rough { shape, much, .. } => {
                let (lo, hi) = shape.bounds();
                (lo - *much, hi + *much)
            }
            Shape::Transform { shape, forward, .. } => {
                let (lo, hi) = shape.bounds();
                join((0..8).map(|i| {
                    let c = forward.transform_point3(Vec3::new([lo.x, hi.x][i & 1], [lo.y, hi.y][i >> 1 & 1], [lo.z, hi.z][i >> 2]));
                    (c, c)
                }))
            }
        }
    }

    pub fn transformed(self: &Arc<Shape>, m: Mat4) -> Shape {
        Shape::Transform { shape: self.clone(), inverse: m.inverse(), forward: m }
    }
}

fn join(b: impl Iterator<Item = (Vec3, Vec3)>) -> (Vec3, Vec3) {
    b.fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |a, b| (a.0.min(b.0), a.1.max(b.1)))
}

fn smooth_min(a: f32, b: f32, k: f32) -> f32 {
    if k <= 0.0 {
        return a.min(b);
    }
    let h = (k - (a - b).abs()).max(0.0) / k;
    a.min(b) - h * h * k / 4.0
}

/// Points along a smooth curve through every given point.
pub fn smooth_path(points: &[(Vec3, f32)]) -> Vec<(Vec3, f32)> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let at = |i: isize| points[i.clamp(0, points.len() as isize - 1) as usize];
    let mut out = vec![];
    for i in 0..points.len() as isize - 1 {
        let (a, b, c, d) = (at(i - 1), at(i), at(i + 1), at(i + 2));
        let steps = ((c.0 - b.0).length() / 1.5).ceil().max(1.0) as i32;
        for s in 0..steps {
            let t = s as f32 / steps as f32;
            let p = 0.5 * (2.0 * b.0 + (c.0 - a.0) * t + (2.0 * a.0 - 5.0 * b.0 + 4.0 * c.0 - d.0) * t * t + (3.0 * b.0 - a.0 - 3.0 * c.0 + d.0) * t * t * t);
            out.push((p, b.1 + (c.1 - b.1) * t));
        }
    }
    out.push(*points.last().unwrap());
    out
}
