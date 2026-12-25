//! Geometry the game defines in code: chests, heads, banners, bells and so on.
use anyhow::{Context, Result};
use glam::{EulerRot, Mat4, Quat, Vec3};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Part {
    /// x, y, z, xRot, yRot, zRot, xScale, yScale, zScale
    #[serde(default = "identity")]
    pub pose: [f32; 9],
    /// Four vertices of x, y, z, u, v. Positions are in sixteenths of a block, UVs in 0..1.
    #[serde(default)]
    pub quads: Vec<[f32; 20]>,
    #[serde(default)]
    pub children: BTreeMap<String, Part>,
}

fn identity() -> [f32; 9] {
    [0., 0., 0., 0., 0., 0., 1., 1., 1.]
}

pub struct Layers(BTreeMap<String, Part>);

impl Layers {
    pub fn load(path: &Path) -> Result<Layers> {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        Ok(Layers(serde_json::from_slice(&bytes).context("parsing layers.json")?))
    }

    /// Looks up a model such as `chest#main`.
    pub fn get(&self, name: &str) -> Result<&Part> {
        self.0.get(name).with_context(|| format!("no model layer named {name}"))
    }
}

impl Part {
    pub fn matrix(&self) -> Mat4 {
        let p = self.pose;
        Mat4::from_scale_rotation_translation(
            Vec3::new(p[6], p[7], p[8]),
            Quat::from_euler(EulerRot::ZYX, p[5], p[4], p[3]),
            Vec3::new(p[0], p[1], p[2]) / 16.0,
        )
    }

    /// Visits every quad as world-space corners and UVs. `pose` can adjust or hide named parts.
    pub fn visit(&self, m: Mat4, pose: &dyn Fn(&str, &mut Part) -> bool, f: &mut dyn FnMut([Vec3; 4], [[f32; 2]; 4])) {
        let m = m * self.matrix();
        for q in &self.quads {
            let v = |i: usize| m.transform_point3(Vec3::new(q[i * 5], q[i * 5 + 1], q[i * 5 + 2]) / 16.0);
            let t = |i: usize| [q[i * 5 + 3], q[i * 5 + 4]];
            f([v(0), v(1), v(2), v(3)], [t(0), t(1), t(2), t(3)]);
        }
        for (name, child) in &self.children {
            let mut c = child.clone();
            if pose(name, &mut c) {
                c.visit(m, pose, f);
            }
        }
    }
}
