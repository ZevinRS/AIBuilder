use glam::{Mat4, Vec3};

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub eye: Vec3,
    pub target: Vec3,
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
        let center = (lo + hi) / 2.0;
        let (yaw, pitch) = (yaw.to_radians(), pitch.clamp(-89.9, 89.9).to_radians());
        let back = Vec3::new(yaw.sin() * pitch.cos(), pitch.sin(), yaw.cos() * pitch.cos());
        let right = Vec3::Y.cross(back).normalize();
        let up = back.cross(right);
        let corners: Vec<Vec3> = (0..8).map(|i| Vec3::new([lo.x, hi.x][i & 1], [lo.y, hi.y][i >> 1 & 1], [lo.z, hi.z][i >> 2]) - center).collect();
        let margin = 1.06;
        if ortho {
            let h = corners.iter().map(|c| c.dot(up).abs().max(c.dot(right).abs() / aspect)).fold(0.5, f32::max) * 2.0 * margin;
            let far = (hi - lo).length() + 10.0;
            return Camera { eye: center + back * far, target: center, projection: Projection::Orthographic { height: h } };
        }
        let fov = 40.0f32;
        let t = (fov / 2.0).to_radians().tan();
        // Far enough that every corner falls inside the view.
        let d = corners.iter().map(|c| c.dot(back) + c.dot(up).abs().max(c.dot(right).abs() / aspect) * margin / t).fold(1.0, f32::max);
        Camera { eye: center + back * d, target: center, projection: Projection::Perspective { fov } }
    }

    /// Reversed depth: 1 at the near plane, 0 far away, which keeps precision on huge builds.
    pub fn matrix(&self, aspect: f32) -> Mat4 {
        let dir = (self.target - self.eye).normalize_or(Vec3::NEG_Z);
        let up = if dir.y.abs() > 0.9999 { Vec3::NEG_Z } else { Vec3::Y };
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
