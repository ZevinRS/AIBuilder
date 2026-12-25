use glam::{Mat4, Vec3};

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub eye: Vec3,
    pub target: Vec3,
    /// Which way is up in the picture.
    pub up: Vec3,
    pub projection: Projection,
}

#[derive(Clone, Copy, Debug)]
pub enum Projection {
    /// Vertical field of view in degrees.
    Perspective { fov: f32 },
    /// Visible height in blocks.
    Orthographic { height: f32 },
}

impl Camera {
    /// Frames a box from a direction. Yaw 0 looks from the south, 90 from the east; pitch is
    /// degrees above the horizon.
    pub fn orbit(lo: Vec3, hi: Vec3, yaw: f32, pitch: f32, ortho: bool, aspect: f32) -> Camera {
        let corners: Vec<Vec3> = (0..8).map(|i| Vec3::new([lo.x, hi.x][i & 1], [lo.y, hi.y][i >> 1 & 1], [lo.z, hi.z][i >> 2])).collect();
        Camera::fit(&corners, yaw, pitch, ortho, aspect)
    }

    /// The closest view from a direction that shows every point, centred on what is visible.
    pub fn fit(points: &[Vec3], yaw: f32, pitch: f32, ortho: bool, aspect: f32) -> Camera {
        let back = Camera::back(yaw, pitch);
        let up = Camera::up(yaw, pitch);
        let right = up.cross(back);
        let margin = 1.06;
        // Largest value of each expression over all points.
        let top = |f: &dyn Fn(&Vec3) -> f32| points.iter().map(f).fold(f32::MIN, f32::max);
        let near = top(&|p| p.dot(back));
        if ortho {
            let (r, l, u, d) = (top(&|p| p.dot(right)), top(&|p| -p.dot(right)), top(&|p| p.dot(up)), top(&|p| -p.dot(up)));
            let height = ((u + d).max((r + l) / aspect) * margin).max(1.0);
            let deep = near + top(&|p| -p.dot(back));
            let target = right * (r - l) / 2.0 + up * (u - d) / 2.0 + back * (near - deep / 2.0);
            return Camera { eye: target + back * (deep + 10.0), target, up, projection: Projection::Orthographic { height } };
        }
        let fov = 40.0f32;
        let ty = (fov / 2.0).to_radians().tan() / margin;
        let tx = ty * aspect;
        // Each edge of the view is a plane through the eye that must clear every point. Balancing
        // opposite edges gives the sideways position, and the tighter pair sets the distance.
        let (r, l) = (top(&|p| p.dot(right) + tx * p.dot(back)), top(&|p| -p.dot(right) + tx * p.dot(back)));
        let (u, d) = (top(&|p| p.dot(up) + ty * p.dot(back)), top(&|p| -p.dot(up) + ty * p.dot(back)));
        let depth = ((r + l) / 2.0 / tx).max((u + d) / 2.0 / ty).max(near + 1.0);
        let eye = right * (r - l) / 2.0 + up * (u - d) / 2.0 + back * depth;
        let far = -top(&|p| -p.dot(back));
        Camera { eye, target: eye - back * (depth - (near + far) / 2.0), up, projection: Projection::Perspective { fov } }
    }

    /// Direction from the target towards a camera at these angles.
    pub fn back(yaw: f32, pitch: f32) -> Vec3 {
        let (yaw, pitch) = (yaw.to_radians(), pitch.clamp(-89.9, 89.9).to_radians());
        Vec3::new(yaw.sin() * pitch.cos(), pitch.sin(), yaw.cos() * pitch.cos())
    }

    /// Up for a camera at these angles. It follows the yaw even when looking straight down.
    pub fn up(yaw: f32, pitch: f32) -> Vec3 {
        let (yaw, pitch) = (yaw.to_radians(), pitch.clamp(-89.9, 89.9).to_radians());
        Vec3::new(-yaw.sin() * pitch.sin(), pitch.cos(), -yaw.cos() * pitch.sin())
    }

    /// Reversed depth: 1 at the near plane, 0 far away, which keeps precision on huge builds.
    pub fn matrix(&self, aspect: f32) -> Mat4 {
        let dir = (self.target - self.eye).normalize_or(Vec3::NEG_Z);
        let up = if dir.cross(self.up).length() < 1e-3 { Vec3::NEG_Z } else { self.up };
        let view = glam::camera::rh::view::look_to_mat4(self.eye, dir, up);
        let proj = match self.projection {
            Projection::Perspective { fov } => glam::camera::rh::proj::directx::perspective_infinite_reverse(fov.to_radians(), aspect, 0.05),
            Projection::Orthographic { height } => {
                let far = (self.target - self.eye).length() * 2.0 + 100.0;
                glam::camera::rh::proj::directx::orthographic(-height * aspect / 2.0, height * aspect / 2.0, -height / 2.0, height / 2.0, far, -100.0)
            }
        };
        proj * view
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning_works_when_looking_straight_down() {
        for pitch in [-89.9, 0.0, 89.9] {
            for yaw in [0.0, 90.0, 200.0] {
                let (back, up) = (Camera::back(yaw, pitch), Camera::up(yaw, pitch));
                let c = Camera { eye: back * 20.0, target: Vec3::ZERO, up, projection: Projection::Perspective { fov: 50.0 } };
                let right = Vec3::new(yaw.to_radians().cos(), 0.0, -yaw.to_radians().sin());
                let seen = c.matrix(1.0).project_point3(right);
                assert!(seen.x > 0.05 && seen.y.abs() < 1e-3, "{yaw} {pitch}: {seen}");
            }
        }
    }

    #[test]
    fn fit_shows_everything_and_fills_the_view() {
        let points: Vec<Vec3> = [[0, 0, 0], [30, 0, 0], [0, 0, 20], [30, 0, 20], [5, 25, 3], [90, 1, 4]].iter().map(|p| Vec3::from(p.map(|v| v as f32))).collect();
        for (yaw, pitch, ortho, aspect) in [(35.0, 30.0, false, 1.25), (-145.0, 12.0, false, 0.6), (0.0, 0.0, true, 1.0), (0.0, 90.0, true, 2.0), (70.0, 80.0, false, 1.6)] {
            let m = Camera::fit(&points, yaw, pitch, ortho, aspect).matrix(aspect);
            let seen: Vec<Vec3> = points.iter().map(|p| m.project_point3(*p)).collect();
            let most = |f: &dyn Fn(&Vec3) -> f32| seen.iter().map(f).fold(f32::MIN, f32::max);
            let (x, y) = (most(&|p| p.x.abs()), most(&|p| p.y.abs()));
            assert!(x < 1.0 && y < 1.0 && x.max(y) > 0.9, "{yaw} {pitch}: {x} {y}");
            assert!(seen.iter().all(|p| p.z > 0.0 && p.z <= 1.0));
        }
    }
}
