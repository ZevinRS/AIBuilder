//! How items look when shown in frames, hands and displays.
use crate::bake::{Baker, RawModel};
use crate::{Atlas, BakedQuad, Layer, Source, SpriteId};
use aib_core::Dir;
use anyhow::{Context, Result, bail};
use glam::{EulerRot, Mat3, Mat4, Quat, Vec3};
use rustc_hash::FxHashMap;
use serde_json::Value;
use std::sync::Arc;

pub enum Shape {
    Quads(Vec<BakedQuad>),
    /// Drawn in code; the description is the same kind block states use.
    Special(Value),
}

pub struct ItemPart {
    pub shape: Shape,
    /// Applied to a model whose block spans 0..1.
    pub matrix: Mat4,
    /// Colours by tint number, as 0xRRGGBB.
    pub tints: Vec<u32>,
}

/// Bakes a single model file, such as `block/item_frame`.
pub fn model(src: &mut Source, atlas: &mut Atlas, id: &str) -> Result<Vec<BakedQuad>> {
    Ok(Baker::new(src, atlas).model(id, Mat3::IDENTITY, false)?.quads)
}

/// Everything drawn for an item. `context` is where it is shown, such as `fixed` in item frames.
pub fn item(src: &mut Source, atlas: &mut Atlas, name: &str, context: &str) -> Result<Vec<ItemPart>> {
    let v = src.json(&format!("assets/minecraft/items/{name}.json"))?;
    let mut out = vec![];
    collect(&mut Baker::new(src, atlas), &v["model"], context, Mat4::IDENTITY, &mut out).with_context(|| format!("item {name}"))?;
    Ok(out)
}

fn short(v: &Value) -> &str {
    v.as_str().unwrap_or("").trim_start_matches("minecraft:")
}

/// `outer` is what the nodes around this one do to it.
fn collect(b: &mut Baker, v: &Value, context: &str, outer: Mat4, out: &mut Vec<ItemPart>) -> Result<()> {
    let outer = outer * transformation(&v["transformation"]);
    match short(&v["type"]) {
        "model" => {
            let id = v["model"].as_str().context("item has no model")?;
            let chain = b.chain(id)?;
            let tints = v["tints"].as_array().into_iter().flatten().map(tint).collect();
            let shape = if chain.last().is_some_and(|m| m.parent.as_deref().is_some_and(|p| p.ends_with("builtin/generated"))) { flat(b, &chain)? } else { b.model(id, Mat3::IDENTITY, false)?.quads };
            out.push(ItemPart { shape: Shape::Quads(shape), matrix: shown(&chain, context) * outer, tints });
        }
        "composite" => {
            for m in v["models"].as_array().into_iter().flatten() {
                collect(b, m, context, outer, out)?;
            }
        }
        "special" => {
            let chain = b.chain(v["base"].as_str().context("item has no base model")?)?;
            let m = shown(&chain, context) * outer;
            out.push(ItemPart { shape: Shape::Special(v["model"].clone()), matrix: m, tints: vec![] });
        }
        "select" => {
            let is = |w: &Value| w.as_str() == Some(context) || w.as_array().is_some_and(|l| l.iter().any(|x| x.as_str() == Some(context)));
            let case = (short(&v["property"]) == "display_context").then(|| v["cases"].as_array()?.iter().find(|c| is(&c["when"]))).flatten();
            let m = case.map_or(&v["fallback"], |c| &c["model"]);
            let m = if m.is_null() { &v["cases"][0]["model"] } else { m };
            collect(b, m, context, outer, out)?;
        }
        "condition" => collect(b, &v["on_false"], context, outer, out)?,
        "range_dispatch" => {
            let m = if v["fallback"].is_null() { &v["entries"][0]["model"] } else { &v["fallback"] };
            collect(b, m, context, outer, out)?;
        }
        "empty" | "bundle/selected_item" => {}
        t => bail!("unknown item model type \"{t}\""),
    }
    Ok(())
}

fn tint(v: &Value) -> u32 {
    let n = |k: &str| v[k].as_i64().map(|c| c as u32 & 0xffffff);
    match short(&v["type"]) {
        "constant" => n("value"),
        "grass" => Some(0x7cbd6b),
        _ => n("default"),
    }
    .unwrap_or(0xffffff)
}

fn floats<const N: usize>(v: &Value, or: [f32; N]) -> [f32; N] {
    std::array::from_fn(|i| v[i].as_f64().map_or(or[i], |f| f as f32))
}

fn transformation(v: &Value) -> Mat4 {
    if let Some(m) = v.as_array() {
        // Sixteen numbers, row by row.
        return Mat4::from_cols_array(&std::array::from_fn(|i| m.get(i).and_then(Value::as_f64).unwrap_or(0.0) as f32)).transpose();
    }
    let q = |k: &str| Mat4::from_quat(Quat::from_array(floats(&v[k], [0.0, 0.0, 0.0, 1.0])).normalize());
    Mat4::from_translation(floats(&v["translation"], [0.0; 3]).into()) * q("left_rotation") * Mat4::from_scale(floats(&v["scale"], [1.0; 3]).into()) * q("right_rotation")
}

/// The model's own placement for a context, including moving its middle to the origin.
fn shown(chain: &[Arc<RawModel>], context: &str) -> Mat4 {
    let middle = Mat4::from_translation(Vec3::splat(-0.5));
    let left = context.ends_with("_lefthand");
    let given = |c: &str| chain.iter().find_map(|m| m.display.get(c));
    // Without a place of its own in the left hand, an item goes where it does in the right one.
    let Some(t) = given(context).or_else(|| given(&context.replace("_lefthand", "_righthand"))) else { return middle };
    let side = if left { -1.0 } else { 1.0 };
    let r = floats(&t["rotation"], [0.0; 3]).map(f32::to_radians);
    let mv = Vec3::from(floats(&t["translation"], [0.0; 3])).clamp(Vec3::splat(-80.0), Vec3::splat(80.0)) / 16.0;
    let scale = Vec3::from(floats(&t["scale"], [1.0; 3])).clamp(Vec3::splat(-4.0), Vec3::splat(4.0));
    Mat4::from_scale_rotation_translation(scale, Quat::from_euler(EulerRot::XYZ, r[0], r[1] * side, r[2] * side), mv * Vec3::new(side, 1.0, 1.0)) * middle
}

/// Gives flat item textures their one-pixel thickness.
fn flat(b: &mut Baker, chain: &[Arc<RawModel>]) -> Result<Vec<BakedQuad>> {
    let mut out = vec![];
    for i in 0..5u8 {
        let name = format!("layer{i}");
        if !chain.iter().any(|m| m.textures.contains_key(&name)) {
            break;
        }
        let (sprite, _) = b.texture(chain, &name)?;
        edges(b.atlas, sprite, i, &mut out);
    }
    Ok(out)
}

fn edges(atlas: &Atlas, sprite: SpriteId, layer: u8, out: &mut Vec<BakedQuad>) {
    let s = atlas.sprite(sprite);
    let (w, h) = (s.w as i32, s.h as i32);
    let filled = |x: i32, y: i32| x >= 0 && y >= 0 && x < w && y < h && atlas.pixel(sprite, x as u32, y as u32)[3] > 25;
    let clear = (0..h).any(|y| (0..w).any(|x| (26..230).contains(&atlas.pixel(sprite, x as u32, y as u32)[3])));
    let (z0, z1) = (7.5 / 16.0, 8.5 / 16.0);
    let mut quad = |dir: Dir, pos: [[f32; 3]; 4], uv: [[f32; 2]; 4]| {
        out.push(BakedQuad { pos: pos.map(Vec3::from), uv, sprite, dir, cull: None, tint: Some(layer), shade: None, emission: 0, layer: if clear { Layer::Translucent } else { Layer::Cutout } });
    };
    quad(Dir::South, [[0., 1., z1], [0., 0., z1], [1., 0., z1], [1., 1., z1]], [[0., 0.], [0., 1.], [1., 1.], [1., 0.]]);
    quad(Dir::North, [[1., 1., z0], [1., 0., z0], [0., 0., z0], [0., 1., z0]], [[1., 0.], [1., 1.], [0., 1.], [0., 0.]]);
    let (fw, fh) = (w as f32, h as f32);
    // One strip for each unbroken run of pixels along an edge.
    let runs = |n: i32, on: &dyn Fn(i32) -> bool| {
        let (mut v, mut start) = (vec![], None);
        for i in 0..=n {
            match (i < n && on(i), start) {
                (true, None) => start = Some(i),
                (false, Some(a)) => {
                    v.push((a as f32, i as f32));
                    start = None;
                }
                _ => {}
            }
        }
        v
    };
    for y in 0..h {
        let (top, bottom, v) = (1.0 - y as f32 / fh, 1.0 - (y + 1) as f32 / fh, (y as f32 + 0.5) / fh);
        for (a, b) in runs(w, &|x| filled(x, y) && !filled(x, y - 1)) {
            let (a, b) = (a / fw, b / fw);
            quad(Dir::Up, [[a, top, z0], [a, top, z1], [b, top, z1], [b, top, z0]], [[a, v], [a, v], [b, v], [b, v]]);
        }
        for (a, b) in runs(w, &|x| filled(x, y) && !filled(x, y + 1)) {
            let (a, b) = (a / fw, b / fw);
            quad(Dir::Down, [[a, bottom, z1], [a, bottom, z0], [b, bottom, z0], [b, bottom, z1]], [[a, v], [a, v], [b, v], [b, v]]);
        }
    }
    for x in 0..w {
        let (left, right, u) = (x as f32 / fw, (x + 1) as f32 / fw, (x as f32 + 0.5) / fw);
        for (a, b) in runs(h, &|y| filled(x, y) && !filled(x - 1, y)) {
            let (a, b) = (a / fh, b / fh);
            quad(Dir::West, [[left, 1. - a, z0], [left, 1. - b, z0], [left, 1. - b, z1], [left, 1. - a, z1]], [[u, a], [u, b], [u, b], [u, a]]);
        }
        for (a, b) in runs(h, &|y| filled(x, y) && !filled(x + 1, y)) {
            let (a, b) = (a / fh, b / fh);
            quad(Dir::East, [[right, 1. - a, z1], [right, 1. - b, z1], [right, 1. - b, z0], [right, 1. - a, z0]], [[u, a], [u, b], [u, b], [u, a]]);
        }
    }
}

/// Parsed item looks, kept because the same few are used many times.
#[derive(Default)]
pub struct Items(FxHashMap<(String, String), Arc<Vec<ItemPart>>>);

impl Items {
    pub fn get(&mut self, src: &mut Source, atlas: &mut Atlas, name: &str, context: &str) -> Result<Arc<Vec<ItemPart>>> {
        let key = (name.to_string(), context.to_string());
        if let Some(v) = self.0.get(&key) {
            return Ok(v.clone());
        }
        let v = Arc::new(item(src, atlas, name, context)?);
        self.0.insert(key, v.clone());
        Ok(v)
    }
}
