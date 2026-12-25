//! Small models made of display entities, worked on by themselves in pixels (16 to a block) and then placed
//! whole.
use crate::entities::{self, Place, Tilted, bad, item, state, vector};
use crate::script;
use aib_core::transform::Turn;
use aib_core::{Entity, IVec3, Registry, World};
use anyhow::Result;
use fastnbt::Value as Nbt;
use glam::{DAffine3, DMat3, DQuat, DVec3, EulerRot, Mat4};
use mlua::{Table, Value};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;

/// Pixels in a block.
pub const PIXELS: f64 = 16.0;
const MOST: usize = 2000;
/// Gaps up to this many blocks still count as touching.
const TOUCH: f64 = 0.016;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    Block(String),
    Item(String),
    Text(String, bool),
    /// Collision alone.
    Solid,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub name: String,
    pub kind: Kind,
    /// Takes a cube one block wide around the origin to where the part is, in blocks.
    at: [f64; 12],
    pub solid: bool,
    pub light: Option<i32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Model {
    /// What made it, so it can be changed later.
    pub script: String,
    pub parts: Vec<Part>,
}

/// A model being written: the groups the script is inside, and the parts so far.
#[derive(Default)]
pub struct Bench {
    pub groups: Vec<(DAffine3, String)>,
    pub parts: Vec<Part>,
}

fn euler(r: DVec3) -> DQuat {
    DQuat::from_euler(EulerRot::YXZ, r.y.to_radians(), r.x.to_radians(), r.z.to_radians())
}

fn three(t: &Table, key: &str, or: f64) -> mlua::Result<DVec3> {
    match t.get::<Value>(key)? {
        Value::Nil => Ok(DVec3::splat(or)),
        v => vector(&v, key),
    }
}

/// A place given as `x=, y=, z=`, or as three plain numbers in front.
fn corner(t: &Table) -> mlua::Result<DVec3> {
    match t.raw_len() {
        0 => {}
        3 if !["x", "y", "z"].iter().any(|k| t.contains_key(*k).unwrap_or(false)) => return Ok(DVec3::new(t.get(1)?, t.get(2)?, t.get(3)?)),
        _ => return bad("give a place as x=, y=, z=, or as exactly three numbers"),
    }
    let n = |k: &str| t.get::<Option<f64>>(k).map(|v| v.unwrap_or(0.0));
    Ok(DVec3::new(n("x")?, n("y")?, n("z")?))
}

impl Bench {
    fn here(&self) -> (DAffine3, String) {
        self.groups.last().cloned().unwrap_or((DAffine3::IDENTITY, String::new()))
    }

    /// `group{x, y, z, rotate, scale, mirror, name}`: where its contents end up.
    pub fn enter(&mut self, t: &Table) -> mlua::Result<()> {
        if self.groups.len() >= 32 {
            return bad("groups are nested too deeply");
        }
        let scale = three(t, "scale", 1.0)?;
        if scale.min_element() <= 0.0 {
            return bad("scale must be above 0; use mirror to flip a group");
        }
        let flip = match t.get::<Option<String>>("mirror")?.as_deref() {
            None => DVec3::ONE,
            Some("x") => DVec3::new(-1.0, 1.0, 1.0),
            Some("y") => DVec3::new(1.0, -1.0, 1.0),
            Some("z") => DVec3::new(1.0, 1.0, -1.0),
            Some(_) => return bad("mirror must be \"x\", \"y\" or \"z\""),
        };
        let own = DAffine3::from_scale_rotation_translation(scale, euler(three(t, "rotate", 0.0)?), corner(t)? / PIXELS) * DAffine3::from_scale(flip);
        let (m, name) = self.here();
        let name = t.get::<Option<String>>("name")?.map_or(name.clone(), |n| if name.is_empty() { n } else { format!("{name}/{n}") });
        self.groups.push((m * own, name));
        Ok(())
    }

    fn push(&mut self, own: DAffine3, name: Option<String>, kind: Kind, solid: bool, light: Option<i32>) -> mlua::Result<()> {
        if self.parts.len() >= MOST {
            return bad(format!("a model can have up to {MOST} parts"));
        }
        let (m, group) = self.here();
        let name = match name {
            Some(n) if group.is_empty() => n,
            Some(n) => format!("{group}/{n}"),
            None => group,
        };
        self.parts.push(Part { name, kind, at: (m * own).to_cols_array(), solid, light });
        Ok(())
    }

    /// `part{x, y, z, size, block|item|text, rotate, pivot, solid, light, name}`
    pub fn part(&mut self, t: &Table, block: Option<String>) -> mlua::Result<()> {
        let size = three(t, "size", PIXELS)?;
        if size.min_element() <= 0.0 || size.max_element() > 256.0 {
            return bad("size is in pixels, above 0 and at most 256");
        }
        let words: Option<String> = t.get("text")?;
        let kind = match (block, t.get::<Option<String>>("item")?, words) {
            (Some(b), None, None) => Kind::Block(b),
            (None, Some(i), None) => {
                item(&i)?;
                Kind::Item(i)
            }
            (None, None, Some(w)) => Kind::Text(w, t.get::<Option<bool>>("background")?.unwrap_or(false)),
            _ => return bad("part needs one of block, item or text"),
        };
        let solid = t.get::<Option<bool>>("solid")?.unwrap_or(false);
        if solid && matches!(kind, Kind::Text(..)) {
            return bad("text cannot be solid");
        }
        let middle = corner(t)? + size / 2.0;
        let pivot = match t.get::<Value>("pivot")? {
            Value::Nil => middle,
            v => vector(&v, "pivot")?,
        };
        let turn = DAffine3::from_translation(pivot / PIXELS) * DAffine3::from_quat(euler(three(t, "rotate", 0.0)?)) * DAffine3::from_translation((middle - pivot) / PIXELS);
        self.push(turn * DAffine3::from_scale(size / PIXELS), t.get("name")?, kind, solid, t.get("light")?)
    }

    pub fn solid(&mut self, at: DVec3, size: DVec3) -> mlua::Result<()> {
        self.push(DAffine3::from_translation((at + size / 2.0) / PIXELS) * DAffine3::from_scale(size / PIXELS), None, Kind::Solid, true, None)
    }
}

/// Runs a model's script. Nothing but parts may come out of it.
pub fn make(reg: &Arc<Registry>, kit: &str, functions: &crate::library::Functions, heads: &std::collections::BTreeSet<String>, code: &str, limit: Duration) -> Result<(Model, String)> {
    let (parts, output) = script::bench(reg, kit, functions, heads, code, limit)?;
    let mut m = Model { script: code.into(), parts };
    m.settle(reg);
    Ok((m, output))
}

/// A part's box: its middle and half of each edge.
#[derive(Clone, Copy)]
pub struct Hull {
    pub c: DVec3,
    pub e: [DVec3; 3],
}

/// One display, for checking how it sits with others.
pub struct Piece {
    pub hull: Hull,
    pub label: String,
    /// Known to fill its box right up to its faces.
    pub full: bool,
}

/// Pairs of pieces whose boxes come near each other.
fn near(p: &[Piece]) -> Vec<(usize, usize)> {
    let r = |h: &Hull| DVec3::new(h.reach(DVec3::X), h.reach(DVec3::Y), h.reach(DVec3::Z)) + TOUCH;
    let mut order: Vec<(f64, usize, DVec3)> = p.iter().enumerate().map(|(i, p)| (p.hull.c.x - r(&p.hull).x, i, r(&p.hull))).collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = vec![];
    for (n, a) in order.iter().enumerate() {
        for b in order[n + 1..].iter().take_while(|b| b.0 <= a.0 + 2.0 * a.2.x) {
            if (p[a.1].hull.c - p[b.1].hull.c).abs().cmple(a.2 + b.2).all() {
                out.push((a.1.min(b.1), a.1.max(b.1)));
            }
        }
    }
    out
}

/// Groups of pieces that touch, largest first.
pub fn clusters(p: &[Piece]) -> Vec<Vec<usize>> {
    let mut group: Vec<usize> = (0..p.len()).collect();
    fn top(g: &mut [usize], mut i: usize) -> usize {
        while g[i] != i {
            g[i] = g[g[i]];
            i = g[i];
        }
        i
    }
    for (i, j) in near(p) {
        let (a, b) = (top(&mut group, i), top(&mut group, j));
        if a != b && p[i].hull.touches(&p[j].hull) {
            group[a] = b;
        }
    }
    let mut sets: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
    (0..p.len()).for_each(|i| sets.entry(top(&mut group, i)).or_default().push(i));
    let mut sets: Vec<Vec<usize>> = sets.into_values().collect();
    sets.sort_by_key(|s| (std::cmp::Reverse(s.len()), s[0]));
    sets
}

/// Surfaces of two different pieces in one plane, or of a piece and the blocks, that can be seen:
/// which piece to grow, along which of its edges, and the piece it shares the surface with.
fn fights(p: &[Piece], block: &dyn Fn(DVec3, DVec3) -> bool) -> Vec<(usize, usize, Option<usize>)> {
    // Middle, outward direction, and half of each side.
    let faces = |h: &Hull| -> [(DVec3, DVec3, DVec3, DVec3); 6] {
        std::array::from_fn(|f| {
            let (a, b, c) = (h.e[f / 2], h.e[(f / 2 + 1) % 3], h.e[(f / 2 + 2) % 3]);
            let n = b.cross(c).normalize_or_zero();
            let n = if n.dot(a) < 0.0 { -n } else { n };
            if f % 2 == 0 { (h.c + a, n, b, c) } else { (h.c - a, -n, b, c) }
        })
    };
    let spots = |c: DVec3, u: DVec3, v: DVec3| (0..64).map(move |q| c + u * ((q % 8) as f64 + 0.5 - 4.0) / 4.0 + v * ((q / 8) as f64 + 0.5 - 4.0) / 4.0);
    let all: Vec<_> = p.iter().map(|p| faces(&p.hull)).collect();
    let mut beside: Vec<Vec<usize>> = vec![vec![]; p.len()];
    let pairs = near(p);
    pairs.iter().for_each(|&(i, j)| {
        beside[i].push(j);
        beside[j].push(i);
    });
    let area = |f: &(DVec3, DVec3, DVec3, DVec3)| f.2.cross(f.3).length();
    let hidden = |i: usize, p1: DVec3| beside[i].iter().any(|&k| p[k].full && p[k].hull.holds(p1));
    let mut out = vec![];
    for (i, j) in pairs {
        // Parts of the same block fight too, since each stretches the texture to its own size.
        if !p[i].full || !p[j].full {
            continue;
        }
        for (f, a) in all[i].iter().enumerate() {
            for (g, b) in all[j].iter().enumerate() {
                if a.1.dot(b.1) < 0.9999 || (b.0 - a.0).dot(a.1).abs() > 0.0012 {
                    continue;
                }
                // Look over the smaller one, which is also the one to bring forward.
                let ((small, x, y), (n, of)) = if area(a) < area(b) { ((a, b, i), (f, i)) } else { ((b, a, j), (g, j)) };
                let shared = spots(small.0, small.2, small.3)
                    .filter(|q| (*q - x.0).dot(x.2).abs() < x.2.length_squared() && (*q - x.0).dot(x.3).abs() < x.3.length_squared())
                    .filter(|q| !hidden(y, *q + small.1 * 0.003) && !block(*q + small.1 * 0.003, DVec3::ZERO))
                    .count();
                if shared >= 1 {
                    out.push((of, n / 2, Some(if of == i { j } else { i })));
                }
            }
        }
    }
    for i in (0..p.len()).filter(|i| p[*i].full) {
        for (f, a) in all[i].iter().enumerate() {
            let axis = (0..3).find(|k| a.1[*k].abs() > 0.9999);
            if axis.is_some_and(|k| (a.0[k] - a.0[k].round()).abs() < 0.0012) && spots(a.0, a.2, a.3).filter(|q| block(*q, a.1) && !hidden(i, *q + a.1 * 0.003)).count() >= 1 {
                out.push((i, f / 2, None));
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Grows pieces until no surfaces fight. Returns what each edge was multiplied by.
fn settle(p: &mut [Piece], block: &dyn Fn(DVec3, DVec3) -> bool) -> Vec<[f64; 3]> {
    /// Too little to notice, but enough for the game to tell surfaces apart from a distance.
    const HAIR: f64 = 0.004;
    let mut grown = vec![[1.0; 3]; p.len()];
    for _ in 0..12 {
        let found = fights(p, block);
        if found.is_empty() {
            break;
        }
        // A piece beside one that has just grown is already clear of it.
        let mut now: Vec<(usize, usize)> = vec![];
        for (i, a, other) in found {
            if now.contains(&(i, a)) || other.is_some_and(|o| now.iter().any(|n| n.0 == o)) {
                continue;
            }
            now.push((i, a));
            let long = p[i].hull.e[a].length();
            let by = (long + HAIR) / long;
            p[i].hull.e[a] *= by;
            grown[i][a] *= by;
        }
    }
    grown
}

/// The displays in a world, with the section and place in it each is stored at.
pub fn displays(reg: &Registry, w: &World) -> Vec<((IVec3, usize), Piece)> {
    let mut out = vec![];
    for (k, sec) in w.sections() {
        for (n, e) in sec.entities.iter().enumerate() {
            let Some(Nbt::List(l)) = e.field("transformation") else { continue };
            let v: Vec<f32> = l.iter().filter_map(|v| if let Nbt::Float(f) = v { Some(*f) } else { None }).collect();
            let Ok(v) = <[f32; 16]>::try_from(v) else { continue };
            let m = Mat4::from_cols_array(&v).transpose().as_dmat4();
            let name = |key: &str, id: &str| match e.field(key) {
                Some(Nbt::Compound(c)) => match c.get(id) {
                    Some(Nbt::String(s)) => s.trim_start_matches("minecraft:").to_string(),
                    _ => String::new(),
                },
                _ => String::new(),
            };
            let (middle, label, full) = match e.kind.as_str() {
                "block_display" => {
                    let b = name("block_state", "Name");
                    let full = reg.parse_state(&b).is_ok_and(|s| reg.info(s).full_cube);
                    (DVec3::splat(0.5), b, full)
                }
                "item_display" => (DVec3::ZERO, name("item", "id"), false),
                _ => continue,
            };
            let e = [m.x_axis, m.y_axis, m.z_axis].map(|a| a.truncate() * 0.5);
            out.push(((k, n), Piece { hull: Hull { c: sec.entities[n].pos + m.transform_point3(middle), e }, label, full }));
        }
    }
    out
}

/// Stops the displays in a build from flickering against each other and the blocks. Returns how many changed.
pub fn settle_world(reg: &Registry, w: &mut World) -> usize {
    let (at, mut pieces): (Vec<_>, Vec<_>) = displays(reg, w).into_iter().unzip();
    if pieces.is_empty() {
        return 0;
    }
    let cube = |w: &World, p: DVec3| reg.info(w.get(p.floor().as_ivec3())).full_cube;
    let block = |p: DVec3, n: DVec3| if n == DVec3::ZERO { cube(w, p) } else { cube(w, p - n * 0.01) && !cube(w, p + n * 0.01) };
    let grown = settle(&mut pieces, &block);
    let mut n = 0;
    for ((k, i), g) in at.into_iter().zip(grown).filter(|(_, g)| *g != [1.0; 3]) {
        n += 1;
        w.edit_section(k, |s| {
            let mut e = (*s.entities[i]).clone();
            if let Nbt::Compound(c) = &mut e.data
                && let Some(Nbt::List(l)) = c.get_mut("transformation")
            {
                let v: Vec<f32> = l.iter().map(|v| if let Nbt::Float(f) = v { *f } else { 0.0 }).collect();
                let about = Mat4::from_translation(glam::Vec3::splat(0.5));
                let m = Mat4::from_cols_slice(&v).transpose() * about * Mat4::from_scale(DVec3::from(g).as_vec3()) * about.inverse();
                *l = m.transpose().to_cols_array().map(Nbt::Float).to_vec();
            }
            s.entities[i] = Arc::new(e);
        });
    }
    n
}

impl Hull {
    pub fn reach(&self, n: DVec3) -> f64 {
        self.e.iter().map(|e| e.dot(n).abs()).sum()
    }
    fn normals(&self) -> [DVec3; 3] {
        let [a, b, c] = self.e;
        [b.cross(c), c.cross(a), a.cross(b)].map(|n| n.normalize_or_zero())
    }
    fn touches(&self, o: &Hull) -> bool {
        let crossed = self.e.iter().flat_map(|a| o.e.iter().map(|b| a.normalize_or_zero().cross(b.normalize_or_zero())));
        self.normals().into_iter().chain(o.normals()).chain(crossed).filter(|n| n.length_squared() > 1e-6).all(|n| {
            let n = n.normalize();
            (o.c - self.c).dot(n).abs() <= self.reach(n) + o.reach(n) + TOUCH
        })
    }
    pub fn holds(&self, p: DVec3) -> bool {
        self.normals().iter().zip(self.e).all(|(n, e)| (p - self.c).dot(*n).abs() < e.dot(*n).abs() - 1e-6)
    }
}

impl Part {
    fn affine(&self) -> DAffine3 {
        DAffine3::from_cols_array(&self.at)
    }
    fn hull(&self) -> Hull {
        let m = self.affine();
        Hull { c: m.translation, e: [m.x_axis * 0.5, m.y_axis * 0.5, m.z_axis * 0.5] }
    }
    fn label(&self) -> String {
        let what = match &self.kind {
            Kind::Block(b) => b.split('[').next().unwrap_or(b).trim_start_matches("minecraft:").to_string(),
            Kind::Item(i) => i.clone(),
            Kind::Text(t, _) => format!("text \"{t}\""),
            Kind::Solid => "collision".into(),
        };
        if self.name.is_empty() { what } else { format!("{} ({what})", self.name) }
    }
}

fn pixels(p: DVec3) -> String {
    let n = |v: f64| format!("{}", (v * PIXELS * 10.0).round() / 10.0);
    format!("({}, {}, {})", n(p.x), n(p.y), n(p.z))
}

impl Model {
    pub fn corners(&self, only: Option<&str>) -> Vec<DVec3> {
        self.parts
            .iter()
            .filter(|p| p.kind != Kind::Solid && only.is_none_or(|n| p.name.split('/').any(|w| w == n)))
            .flat_map(|p| {
                let h = p.hull();
                (0..8).map(move |i| h.c + (0..3).map(|a| if i >> a & 1 == 1 { h.e[a] } else { -h.e[a] }).sum::<DVec3>())
            })
            .collect()
    }

    pub fn bounds(&self) -> Option<(DVec3, DVec3)> {
        self.corners(None).into_iter().fold(None, |b, p| Some(b.map_or((p, p), |(lo, hi): (DVec3, DVec3)| (lo.min(p), hi.max(p)))))
    }

    /// Size and make-up in one line.
    pub fn describe(&self) -> String {
        let Some((lo, hi)) = self.bounds() else { return "empty".into() };
        let solid = self.parts.iter().filter(|p| p.solid).count();
        let size = (hi - lo) * PIXELS;
        format!("{} parts, {} x {} x {} pixels, from {} to {}{}", self.parts.iter().filter(|p| p.kind != Kind::Solid).count(), size.x.round(), size.y.round(), size.z.round(), pixels(lo), pixels(hi), if solid > 0 { format!(", {solid} solid") } else { String::new() })
    }

    fn pieces(&self, reg: &Registry) -> Vec<Piece> {
        self.parts
            .iter()
            .filter(|p| !matches!(p.kind, Kind::Solid | Kind::Text(..)))
            .map(|p| Piece { hull: p.hull(), label: p.label(), full: matches!(&p.kind, Kind::Block(b) if reg.parse_state(b).is_ok_and(|s| reg.info(s).full_cube)) })
            .collect()
    }

    /// Parts that float apart from the rest.
    pub fn problems(&self, reg: &Registry) -> Vec<String> {
        let pieces = self.pieces(reg);
        let sets = clusters(&pieces);
        let mut out: Vec<String> = sets
            .iter()
            .skip(1)
            .take(6)
            .map(|s| format!("{}{} at {} touches nothing else", pieces[s[0]].label, if s.len() > 1 { format!(" and {} more", s.len() - 1) } else { String::new() }, pixels(pieces[s[0]].hull.c)))
            .collect();
        if sets.len() > 7 {
            out.push(format!("{} more groups of parts are loose too", sets.len() - 7));
        }
        out
    }

    /// Grows parts by a hair where two share a surface, which would flicker. Returns how many.
    fn settle(&mut self, reg: &Registry) -> usize {
        let mut pieces = self.pieces(reg);
        let grown = settle(&mut pieces, &|_, _| false);
        let mut k = 0;
        for p in self.parts.iter_mut().filter(|p| !matches!(p.kind, Kind::Solid | Kind::Text(..))) {
            for a in 0..3 {
                for c in 0..3 {
                    p.at[a * 3 + c] *= grown[k][a];
                }
            }
            k += 1;
        }
        grown.iter().filter(|g| **g != [1.0; 3]).count()
    }

    /// The entities it is made of, with its origin at `at`, and the boxes that need collision.
    pub fn build(&self, reg: &Registry, p: Place, at: DVec3, rotate: DVec3, scale: f64) -> mlua::Result<(Vec<Entity>, Vec<Tilted>)> {
        let whole = p.affine() * DAffine3::from_scale_rotation_translation(DVec3::splat(scale), euler(rotate), at);
        let (mut out, mut boxes) = (vec![], vec![]);
        for part in &self.parts {
            let mut m = whole * part.affine();
            let e = [m.x_axis, m.y_axis, m.z_axis];
            let size = DVec3::from(e.map(|v| v.length()));
            if part.solid {
                boxes.push(Tilted { middle: m.translation, size, axes: DMat3::from_cols(e[0] / size.x, e[1] / size.y, e[2] / size.z) });
            }
            let mut data = vec![];
            // A mirrored cube would be inside out, so flip it back and mirror the block itself instead.
            let flipped = m.matrix3.determinant() < 0.0;
            if flipped {
                m.matrix3 *= DMat3::from_diagonal(DVec3::new(-1.0, 1.0, 1.0));
            }
            let (kind, shift) = match &part.kind {
                Kind::Solid => continue,
                Kind::Block(b) => {
                    let s = reg.parse_state(b).map_err(|e| mlua::Error::runtime(e.to_string()))?;
                    let s = if flipped { Turn { mirror: true, quarters: 0 }.state(reg, s) } else { s };
                    data.push(("block_state", state(reg, s)));
                    ("block_display", DVec3::splat(-0.5))
                }
                Kind::Item(i) => {
                    data.push(("item", item(i)?));
                    ("item_display", DVec3::ZERO)
                }
                Kind::Text(t, back) => {
                    data.extend([("text", crate::data::text(t.clone())), ("background", Nbt::Int(if *back { 0x40000000 } else { 0 })), ("line_width", Nbt::Int(4000))]);
                    ("text_display", DVec3::ZERO)
                }
            };
            let t = Mat4::from_mat3(m.matrix3.as_mat3()) * Mat4::from_translation(shift.as_vec3());
            data.push(("transformation", Nbt::List(t.transpose().to_cols_array().map(Nbt::Float).to_vec())));
            if let Some(l) = part.light {
                let l = Nbt::Int(l.clamp(0, 15));
                data.push(("brightness", crate::data::compound([("block", l.clone()), ("sky", l)])));
            }
            out.push(Entity { piece: 0, kind: kind.into(), pos: m.translation, data: Nbt::Compound(data.into_iter().map(|(k, v)| (k.to_string(), v)).collect()) });
        }
        Ok((out, boxes))
    }

    /// Names of the groups and parts, in the order they were made.
    pub fn names(&self) -> Vec<&str> {
        let mut out: Vec<&str> = vec![];
        for n in self.parts.iter().flat_map(|p| p.name.split('/')).filter(|n| !n.is_empty()) {
            if !out.contains(&n) {
                out.push(n);
            }
        }
        out
    }

    /// The model alone in an empty world, with its origin at the world's.
    pub fn world(&self, reg: &Registry, scale: f64) -> World {
        let mut w = World::default();
        let here = Place { origin: IVec3::ZERO, turn: Turn::default() };
        if let Ok((l, _)) = self.build(reg, here, DVec3::ZERO, DVec3::ZERO, scale) {
            l.into_iter().for_each(|e| w.add_entity(e));
        }
        w
    }
}

/// `place_model(name, x, y, z, {rotate, scale})`
pub fn options(o: Option<&Table>) -> mlua::Result<(DVec3, f64)> {
    let Some(o) = o else { return Ok((DVec3::ZERO, 1.0)) };
    let rotate = match o.get::<Value>("rotate")? {
        Value::Nil => DVec3::ZERO,
        Value::Integer(i) => DVec3::Y * i as f64,
        Value::Number(n) => DVec3::Y * n,
        v => entities::vector(&v, "rotate")?,
    };
    let scale = o.get::<Option<f64>>("scale")?.unwrap_or(1.0);
    if !(0.05..=20.0).contains(&scale) {
        return bad("scale must be from 0.05 to 20");
    }
    Ok((rotate, scale))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg() -> Arc<Registry> {
        Arc::new(Registry::load(&std::path::PathBuf::from(std::env::var("LOCALAPPDATA").unwrap()).join("AIBuilder/26.4.1/blocks.json")).unwrap())
    }

    fn model(code: &str) -> Model {
        make(&reg(), include_str!("../../../prompts/kit.luau"), &Default::default(), &Default::default(), code, Duration::from_secs(5)).unwrap().0
    }

    #[test]
    fn loose_parts_and_flicker_are_found() {
        let ok = r#"part{x=-8,y=0,z=-8,size={16,2,16},block="oak_planks"} part{x=-1,y=2,z=-1,size={2,8,2},block="stone"}"#;
        assert!(model(ok).problems(&reg()).is_empty());
        let loose = model(&format!(r#"{ok} part{{name="knob",x=0,y=14,z=0,size=2,block="gold_block"}}"#)).problems(&reg());
        assert!(loose.len() == 1 && loose[0].contains("knob (gold_block)") && loose[0].contains("touches nothing"), "{loose:?}");
        // Surfaces in one plane are moved apart without being asked.
        let m = model(&format!(r#"{ok} part{{x=-8,y=1,z=2,size={{4,1,4}},block="gold_block"}}"#));
        assert!(m.parts[2].affine().y_axis.length() > 1.0 / 16.0 + 0.001 && m.parts[0].affine().y_axis.length() == 2.0 / 16.0);
        assert!(fights(&m.pieces(&reg()), &|_, _| false).is_empty());
    }

    #[test]
    fn crossing_parts_of_one_block_stop_flickering() {
        let rims = "part{x=-1.8,y=0,z=-1.8,size={3.6,0.5,3.6},block='gold_block'} for _, s in {-1, 1} do part{x=-2.1,y=0.3,z=s*1.9-0.25,size={4.2,0.6,0.5},block='gold_block'} part{x=s*1.9-0.25,y=0.3,z=-2.1,size={0.5,0.6,4.2},block='gold_block'} end";
        let m = model(rims);
        assert!(m.parts.iter().any(|p| p.affine().y_axis.length() > 0.6 / 16.0 + 0.001), "nothing moved");
        assert!(fights(&m.pieces(&reg()), &|_, _| false).is_empty());
    }

    #[test]
    fn places_need_no_names() {
        let make = |c: &str| make(&reg(), "", &Default::default(), &Default::default(), c, Duration::from_secs(5)).map(|m| m.0);
        let at = |c: &str| make(c).map(|m| m.corners(None).iter().fold(DVec3::INFINITY, |a, b| a.min(*b)));
        let part = "part{x=0,y=0,z=0,size=1,block=\"stone\"}";
        let named = at(&format!("group({{x=1,y=9,z=2,rotate={{0,0,90}}}}, function() {part} end)")).unwrap();
        assert_eq!(at(&format!("group({{1,9,2,rotate={{0,0,90}}}}, function() {part} end)")).unwrap(), named);
        assert!(named.y > 0.5);
        assert!(at("part{1,2,size=1,block=\"stone\"}").is_err());
    }

    #[test]
    fn groups_turn_mirror_and_scale_together() {
        let m = model(r#"for _, side in {false, "x"} do group({mirror=side or nil, name="arm"}, function() group({x=8, rotate={0,90,0}, scale=2}, function() part{x=0,y=0,z=0,size={1,2,3},block="oak_stairs[facing=east]"} end) end) end"#);
        let (lo, hi) = m.bounds().unwrap();
        assert!((lo.x + hi.x).abs() < 1e-9 && ((hi.x - 14.0 / 16.0).abs() < 1e-9) && ((hi.y - 4.0 / 16.0).abs() < 1e-9), "{lo} {hi}");
        let (l, _) = m.build(&reg(), Place { origin: IVec3::ZERO, turn: Turn::default() }, DVec3::ZERO, DVec3::ZERO, 1.0).unwrap();
        for e in &l {
            let Some(Nbt::List(t)) = e.field("transformation") else { panic!() };
            let v: Vec<f32> = t.iter().map(|v| if let Nbt::Float(f) = v { *f } else { panic!() }).collect();
            assert!(Mat4::from_cols_slice(&v).determinant() > 0.0, "inside out");
        }
        let facing = |e: &Entity| format!("{:?}", e.field("block_state"));
        assert!(facing(&l[0]).contains("east") && facing(&l[1]).contains("west"));
    }

    #[test]
    fn kit_shapes_join_up() {
        let m = model(r#"beam{from={0,0,0},to={10,10,4},size=2,block="stone"} ring{x=0,y=0,z=0,r=8,size={2,2},axis="z",block="oak_log"} tube{points={{0,0,0,3},{0,8,0,2},{6,12,0,1}},block="dirt"}"#);
        assert!(m.problems(&reg()).iter().all(|p| !p.contains("touches nothing")), "{:?}", m.problems(&reg()));
        assert!(make(&reg(), "", &Default::default(), &Default::default(), "set(0,0,0,'stone')", Duration::from_secs(5)).is_err());
    }

    #[test]
    fn displays_in_a_build_stop_flickering() {
        let limits = crate::limits::Limits { displays: true, ..Default::default() };
        let code = r#"fill(0,0,0,4,0,4,"stone") display{x=1,y=0.5,z=1,size={1,0.5,1},block="gold_block"} display{x=1.5,y=0.5,z=1.5,size={2,0.5,0.3},block="dirt"} display{x=3,y=1,z=3,size=0.5,block="dirt"}"#;
        let o = crate::run(&reg(), &World::default(), &crate::Setup { limits: limits.clone(), ..Default::default() }, code, true, Duration::from_secs(5)).unwrap();
        assert_eq!(o.settled, 2);
        let mut w = o.world;
        assert_eq!(settle_world(&reg(), &mut w), 0);
    }
}
