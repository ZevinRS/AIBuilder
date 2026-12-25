//! Things that are not blocks: cushions, paintings, frames, armor stands and displays.
use fastnbt::Value;
use crate::Dir;
use glam::{DVec3, IVec3, Mat4, Quat, Vec3};
use rustc_hash::FxHashMap;
use serde::Deserialize;
use std::sync::LazyLock;

/// How a display's content is moved, turned and stretched around its position.
pub fn transform(e: &Entity) -> Mat4 {
    fn numbers(v: Option<&Value>) -> Vec<f32> {
        let Some(Value::List(l)) = v else { return vec![] };
        l.iter().filter_map(|v| match v {
            Value::Float(n) => Some(*n),
            Value::Double(n) => Some(*n as f32),
            Value::Int(n) => Some(*n as f32),
            _ => None,
        }).collect()
    }
    let t = e.field("transformation");
    if let Ok(m) = <[f32; 16]>::try_from(numbers(t)) {
        return Mat4::from_cols_array(&m).transpose();
    }
    let Some(Value::Compound(t)) = t else { return Mat4::IDENTITY };
    let three = |k: &str, or: f32| <[f32; 3]>::try_from(numbers(t.get(k))).map_or(Vec3::splat(or), Vec3::from);
    let quat = |k: &str| <[f32; 4]>::try_from(numbers(t.get(k))).map_or(Mat4::IDENTITY, |q| Mat4::from_quat(Quat::from_array(q).normalize()));
    Mat4::from_translation(three("translation", 0.0)) * quat("left_rotation") * Mat4::from_scale(three("scale", 1.0)) * quat("right_rotation")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entity {
    /// The game's name without its namespace, such as `painting`.
    pub kind: String,
    pub pos: DVec3,
    /// The rest, in the game's own format.
    pub data: Value,
    /// The piece of the build it belongs to.
    pub piece: u8,
}

impl Entity {
    /// The block space it is in, which also decides how it is lit.
    pub fn cell(&self) -> IVec3 {
        self.pos.floor().as_ivec3()
    }

    pub fn is_display(&self) -> bool {
        // Shulkers only ever stand in for the collision of displays.
        self.kind.ends_with("_display") || self.kind == "shulker"
    }

    pub fn field(&self, key: &str) -> Option<&Value> {
        if let Value::Compound(c) = &self.data { c.get(key) } else { None }
    }
}

/// The angle the game stores for a direction: 0 faces south and 90 west.
pub fn yaw(d: Dir) -> f32 {
    match d {
        Dir::West => 90.0,
        Dir::North => 180.0,
        Dir::East => 270.0,
        _ => 0.0,
    }
}

#[derive(Deserialize)]
struct Table {
    paintings: FxHashMap<String, [i32; 2]>,
    items: Vec<String>,
}

static TABLE: LazyLock<Table> = LazyLock::new(|| serde_json::from_str(include_str!("../data/entities.json")).expect("entities.json is valid"));

/// Width and height of a painting in blocks.
pub fn painting(name: &str) -> Option<[i32; 2]> {
    TABLE.paintings.get(name).copied()
}

/// Every painting as "name WxH", smallest first.
pub fn paintings() -> Vec<String> {
    let mut v: Vec<_> = TABLE.paintings.iter().collect();
    v.sort_by_key(|(n, [w, h])| (w * h, *w, *n));
    v.into_iter().map(|(n, [w, h])| format!("{n} {w}x{h}")).collect()
}

pub fn is_item(name: &str) -> bool {
    TABLE.items.binary_search_by(|i| i.as_str().cmp(name)).is_ok()
}

/// Item names sharing a word with `name`.
pub fn similar_items(name: &str) -> Vec<&'static str> {
    TABLE.items.iter().filter(|i| name.split('_').any(|w| w.len() > 2 && i.contains(w))).take(12).map(String::as_str).collect()
}
