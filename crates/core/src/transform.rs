//! Rotating and mirroring block states, so a turned build keeps its stairs and signs facing right.
use crate::registry::{Dir, Registry, StateId};
use glam::IVec3;

/// Quarter turns clockwise seen from above, after an optional mirror across the x axis (west-east).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Turn {
    pub mirror: bool,
    pub quarters: u8,
}

impl Turn {
    pub fn dir(self, d: Dir) -> Dir {
        let d = if self.mirror && matches!(d, Dir::West | Dir::East) { d.opposite() } else { d };
        (0..self.quarters % 4).fold(d, |d, _| d.clockwise())
    }

    pub fn pos(self, p: IVec3) -> IVec3 {
        let p = if self.mirror { IVec3::new(-p.x, p.y, p.z) } else { p };
        (0..self.quarters % 4).fold(p, |p, _| IVec3::new(-p.z, p.y, p.x))
    }

    /// The single turn equal to applying `inner` first and then `self`.
    pub fn after(self, inner: Turn) -> Turn {
        // A mirror reverses the direction of rotations applied before it.
        let q = if self.mirror { 4 - inner.quarters % 4 } else { inner.quarters };
        Turn { mirror: self.mirror ^ inner.mirror, quarters: (self.quarters + q) % 4 }
    }

    pub fn state(self, reg: &Registry, s: StateId) -> StateId {
        let b = reg.block(s);
        if self == Turn::default() || b.props.is_empty() {
            return s;
        }
        let mut out = s;
        for p in &b.props {
            let v = reg.get(s, &p.name).unwrap();
            let new = match p.name.as_str() {
                "axis" if self.quarters % 2 == 1 => match v {
                    "x" => "z".into(),
                    "z" => "x".into(),
                    o => o.to_string(),
                },
                "rotation" => {
                    let r: i32 = v.parse().unwrap_or(0);
                    ((if self.mirror { 16 - r } else { r }) + self.quarters as i32 * 4).rem_euclid(16).to_string()
                }
                "hinge" if self.mirror => if v == "left" { "right" } else { "left" }.into(),
                "type" if self.mirror && matches!(v, "left" | "right") => if v == "left" { "right" } else { "left" }.into(),
                "shape" if self.mirror && v.ends_with("_left") => v.replace("_left", "_right"),
                "shape" if self.mirror && v.ends_with("_right") => v.replace("_right", "_left"),
                // Rails name both ends; crafters name the front and the top.
                "shape" | "orientation" => self.words(b, &p.name, v),
                "facing" | "facing_direction" => Dir::from_name(v).map_or(v.into(), |d| self.dir(d).name().into()),
                // Sides such as fence connections: the value moves to the turned side.
                name if Dir::from_name(name).is_some() => {
                    let to = self.dir(Dir::from_name(name).unwrap());
                    out = reg.with(out, to.name(), v).unwrap_or(out);
                    continue;
                }
                _ => continue,
            };
            out = reg.with(out, &p.name, &new).unwrap_or(out);
        }
        out
    }

    fn words(self, b: &crate::Block, prop: &str, v: &str) -> String {
        let mut words: Vec<&str> = v.split('_').map(|w| Dir::from_name(w).map_or(w, |d| self.dir(d).name())).collect();
        let ok = |w: &[&str]| b.prop(prop).is_some_and(|p| p.values.contains(&w.join("_")));
        if !ok(&words) {
            words.reverse(); // north_south has no south_north twin
        }
        if ok(&words) { words.join("_") } else { v.to_string() }
    }
}
