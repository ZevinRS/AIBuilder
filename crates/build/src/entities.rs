//! Script functions for things that are not blocks.
//!
//! Positions are in the game's own terms: the block at 3 fills 3 to 4, so fractions work.
use crate::data::{compound, namespaced, text};
use aib_core::transform::Turn;
use aib_core::{Dir, Entity, IVec3, Registry, StateId, World, entity};
use fastnbt::Value as Nbt;
use glam::{DAffine3, DMat3, DQuat, DVec3, EulerRot, Mat4, Vec3};
use mlua::{Table, Value};

/// Most shulkers one side of a piece of collision may use. Each is a living entity the server has to run.
const MOST: i32 = 16;
/// The game shrinks shulkers no further and grows them no more than this.
const CUBE: (f64, f64) = (0.0625, 3.0);

pub fn bad<T>(msg: impl Into<String>) -> mlua::Result<T> {
    Err(mlua::Error::runtime(msg.into()))
}

fn byte(b: bool) -> Nbt {
    Nbt::Byte(b as i8)
}

pub fn vector(v: &Value, what: &str) -> mlua::Result<DVec3> {
    match v {
        Value::Integer(i) => Ok(DVec3::splat(*i as f64)),
        Value::Number(n) => Ok(DVec3::splat(*n)),
        Value::Table(t) => Ok(DVec3::new(t.get(1)?, t.get(2)?, t.get(3)?)),
        _ => bad(format!("{what} must be a number or {{x, y, z}}")),
    }
}

/// Where a script's coordinates land in the world.
#[derive(Clone, Copy)]
pub struct Place {
    pub origin: IVec3,
    pub turn: Turn,
}

impl Place {
    fn axes(&self) -> DMat3 {
        let c = |v| self.turn.pos(v).as_dvec3();
        DMat3::from_cols(c(IVec3::X), c(IVec3::Y), c(IVec3::Z))
    }
    /// Blocks turn about their middles, so points do too.
    fn point(&self, p: DVec3) -> DVec3 {
        self.axes() * (p - 0.5) + 0.5 + self.origin.as_dvec3()
    }
    /// The same as `point`, to combine with other placements.
    pub fn affine(&self) -> DAffine3 {
        let a = self.axes();
        DAffine3::from_mat3_translation(a, self.origin.as_dvec3() + 0.5 - a * DVec3::splat(0.5))
    }
    fn cell(&self, p: IVec3) -> IVec3 {
        self.turn.pos(p) + self.origin
    }
    fn dir(&self, name: &str) -> mlua::Result<Dir> {
        Dir::from_name(name).map(|d| self.turn.dir(d)).ok_or_else(|| mlua::Error::runtime(format!("\"{name}\" is not a direction; use north, south, east, west, up or down")))
    }
    /// Compass angle after the turn, in the game's degrees: 0 faces south and 90 west.
    fn yaw(&self, degrees: f64) -> f64 {
        let d = if self.turn.mirror { -degrees } else { degrees };
        (d + self.turn.quarters as f64 * 90.0).rem_euclid(360.0)
    }
}

fn level(p: Place, v: &Value) -> mlua::Result<f64> {
    match v {
        Value::Nil => Ok(p.yaw(0.0)),
        Value::Integer(i) => Ok(p.yaw(*i as f64)),
        Value::Number(n) => Ok(p.yaw(*n)),
        Value::String(s) => match p.dir(&s.to_str()?)? {
            Dir::Up | Dir::Down => bad("facing must be north, south, east, west or an angle"),
            d => Ok(entity::yaw(d) as f64),
        },
        _ => bad("facing must be a direction or an angle"),
    }
}

pub fn item(name: &str) -> mlua::Result<Nbt> {
    if let Some(head) = name.strip_prefix("head:") {
        return crate::heads::item(head);
    }
    let short = name.trim_start_matches("minecraft:");
    if !entity::is_item(short) {
        return bad(format!("there is no item \"{short}\". Similar: {}", entity::similar_items(short).join(", ")));
    }
    Ok(compound([("id", text(namespaced(short))), ("count", Nbt::Int(1))]))
}

/// Moves an entity by whole blocks.
pub fn shift(e: &mut Entity, by: IVec3) {
    e.pos += by.as_dvec3();
    if let Nbt::Compound(m) = &mut e.data
        && let Some(Nbt::IntArray(p)) = m.get("block_pos")
        && let [x, y, z] = p[..]
    {
        m.insert("block_pos".into(), spot(IVec3::new(x, y, z) + by));
    }
}

/// An entity from somewhere else, moved and turned as if a script had placed it here.
pub fn turned(reg: &Registry, p: Place, e: &Entity) -> Entity {
    let mut out = e.clone();
    out.pos = p.point(e.pos);
    let Nbt::Compound(m) = &mut out.data else { return out };
    let small = |v: Option<&Nbt>| v.and_then(crate::legacy::number).map(|n| n as usize);
    if let Some(Nbt::List(l)) = m.get_mut("Rotation")
        && let Some(Nbt::Float(yaw)) = l.first_mut()
        && !e.is_display()
    {
        *yaw = p.yaw(*yaw as f64) as f32;
    }
    let cell = match m.get("block_pos") {
        Some(Nbt::IntArray(b)) if b.len() == 3 => Some(IVec3::new(b[0], b[1], b[2])),
        _ => None,
    };
    if let Some(at) = cell {
        m.insert("block_pos".into(), spot(p.cell(at)));
    }
    if let (Some(at), Some(f)) = (cell, small(m.get("Facing"))) {
        let d = p.turn.dir(Dir::ALL[f % 6]);
        m.insert("Facing".into(), Nbt::Byte(d as i8));
        out.pos = p.cell(at).as_dvec3() + 0.5 - d.offset().as_dvec3() * 0.46875;
    } else if let (Some(at), Some(f)) = (cell, small(m.get("facing"))) {
        let was = [Dir::South, Dir::West, Dir::North, Dir::East][f % 4];
        let d = p.turn.dir(was);
        let wide = crate::legacy::string(m.get("variant")).and_then(|n| entity::painting(n.trim_start_matches("minecraft:"))).map_or(1, |s| s[0]);
        // Even widths have no middle block, so the anchor changes sides when mirrored.
        let anchor = p.cell(at) - if p.turn.mirror && wide % 2 == 0 { IVec3::Y.cross(d.offset()) } else { IVec3::ZERO };
        m.insert("facing".into(), Nbt::Byte((entity::yaw(d) as f64 / 90.0) as i8));
        m.insert("block_pos".into(), spot(anchor));
        out.pos = anchor.as_dvec3() + 0.5 - d.offset().as_dvec3() * 0.46875;
    }
    if e.is_display() {
        let now = entity::transform(e);
        let axes = p.axes().as_mat3();
        let block = e.kind == "block_display";
        // A block turns by changing its state, as placed blocks do, so the shape itself is turned back by as much.
        let inner = if block {
            Mat4::from_translation(Vec3::splat(0.5)) * Mat4::from_mat3(axes.transpose()) * Mat4::from_translation(Vec3::splat(-0.5))
        } else {
            Mat4::from_scale(Vec3::new(if p.turn.mirror { -1.0 } else { 1.0 }, 1.0, 1.0))
        };
        let t = Mat4::from_mat3(axes) * now * inner;
        m.insert("transformation".into(), Nbt::List(t.transpose().to_cols_array().map(Nbt::Float).to_vec()));
        if block
            && let Some(Nbt::Compound(b)) = m.get("block_state")
            && let Some(s) = crate::legacy::string(b.get("Name")).and_then(|n| reg.parse_state(n).ok())
            && let Some(s) = Some(match b.get("Properties") {
                Some(Nbt::Compound(p)) => p.iter().fold(s, |s, (k, v)| crate::legacy::string(Some(v)).and_then(|v| reg.with(s, k, v)).unwrap_or(s)),
                _ => s,
            })
        {
            m.insert("block_state".into(), state(reg, p.turn.state(reg, s)));
        }
    }
    out
}

pub fn cushion(p: Place, at: DVec3, color: &str, facing: &Value) -> mlua::Result<Entity> {
    if !crate::data::COLORS.contains(&color) {
        return bad(format!("\"{color}\" is not a cushion color; use one of {}", crate::data::COLORS.join(", ")));
    }
    let c = p.point(at.floor() + DVec3::new(0.5, 0.5, 0.5)).floor();
    let cell = c.as_ivec3();
    let yaw = (level(p, facing)? / 90.0).round() * 90.0 % 360.0;
    Ok(Entity { piece: 0,
        kind: "cushion".into(),
        // Cushions rest on slabs and other partial blocks as well.
        pos: DVec3::new(c.x + 0.5, c.y + at.y.rem_euclid(1.0), c.z + 0.5),
        data: compound([("color", text(color)), ("block_pos", spot(cell)), ("Rotation", Nbt::List(vec![Nbt::Float(yaw as f32), Nbt::Float(0.0)]))]),
    })
}

fn spot(p: IVec3) -> Nbt {
    Nbt::IntArray(fastnbt::IntArray::new(p.to_array().to_vec()))
}

/// `at` is the block space at the painting's lower left corner, as seen from the front.
pub fn painting(p: Place, at: IVec3, facing: &str, name: &str) -> mlua::Result<Entity> {
    let name = name.trim_start_matches("minecraft:");
    let Some([w, h]) = entity::painting(name) else {
        return bad(format!("there is no painting \"{name}\". All of them: {}", entity::paintings().join(", ")));
    };
    let d = p.dir(facing)?;
    if matches!(d, Dir::Up | Dir::Down) {
        return bad("paintings face north, south, east or west");
    }
    let right = IVec3::Y.cross(d.offset());
    let mut corner = p.cell(at);
    if p.turn.mirror {
        // The mirrored left corner is the right one.
        corner -= right * (w - 1);
    }
    let anchor = corner + right * ((w - 1) / 2) + IVec3::Y * ((h - 1) / 2);
    Ok(Entity { piece: 0,
        kind: "painting".into(),
        pos: anchor.as_dvec3() + 0.5 - d.offset().as_dvec3() * 0.46875,
        data: compound([("variant", text(namespaced(name))), ("facing", Nbt::Byte((entity::yaw(d) as f64 / 90.0) as i8)), ("block_pos", spot(anchor))]),
    })
}

pub fn frame(p: Place, at: IVec3, facing: &str, what: Option<&str>, o: Option<&Table>) -> mlua::Result<Entity> {
    let flag = |k: &str| o.map_or(Ok(None), |o| o.get::<Option<bool>>(k)).map(|v| v.unwrap_or(false));
    let d = p.dir(facing)?;
    let cell = p.cell(at);
    let turns = o.map_or(Ok(None), |o| o.get::<Option<f64>>("rotate"))?.unwrap_or(0.0);
    if turns % 45.0 != 0.0 {
        return bad("rotate must be a multiple of 45");
    }
    let mut data = vec![
        ("Facing", Nbt::Byte(d as i8)),
        ("block_pos", spot(cell)),
        ("ItemRotation", Nbt::Byte((turns / 45.0).rem_euclid(8.0) as i8)),
        ("Invisible", byte(flag("invisible")?)),
        ("Fixed", byte(flag("fixed")?)),
    ];
    if let Some(i) = what {
        data.push(("Item", item(i)?));
    }
    Ok(Entity { piece: 0,
        kind: if flag("glow")? { "glow_item_frame" } else { "item_frame" }.into(),
        pos: cell.as_dvec3() + 0.5 - d.offset().as_dvec3() * 0.46875,
        data: Nbt::Compound(data.into_iter().map(|(k, v)| (k.to_string(), v)).collect()),
    })
}

pub fn armor_stand(p: Place, at: DVec3, o: Option<&Table>) -> mlua::Result<Entity> {
    let flag = |k: &str| o.map_or(Ok(None), |o| o.get::<Option<bool>>(k)).map(|v| v.unwrap_or(false));
    let yaw = level(p, &o.map_or(Ok(Value::Nil), |o| o.get("facing"))?)?;
    let mut data = vec![
        ("Rotation", Nbt::List(vec![Nbt::Float(yaw as f32), Nbt::Float(0.0)])),
        ("ShowArms", byte(flag("arms")?)),
        ("Small", byte(flag("small")?)),
        ("Invisible", byte(flag("invisible")?)),
        ("NoBasePlate", byte(o.map_or(Ok(None), |o| o.get::<Option<bool>>("base"))? == Some(false))),
    ];
    let mut worn = std::collections::HashMap::new();
    for (slot, ends) in [("head", "_helmet"), ("chest", "_chestplate"), ("legs", "_leggings"), ("feet", "_boots"), ("mainhand", ""), ("offhand", "")] {
        if let Some(name) = o.map_or(Ok(None), |o| o.get::<Option<String>>(slot))? {
            // Any head or block can be worn as a hat.
            if slot != "head" && !name.ends_with(ends) {
                return bad(format!("{slot} takes armor ending in {ends}"));
            }
            worn.insert(slot.to_string(), item(&name)?);
        }
    }
    if !worn.is_empty() {
        data.push(("equipment", Nbt::Compound(worn)));
    }
    if let Some(t) = o.map_or(Ok(None), |o| o.get::<Option<Table>>("pose"))? {
        let mut pose = std::collections::HashMap::new();
        for (key, name) in [("head", "Head"), ("body", "Body"), ("left_arm", "LeftArm"), ("right_arm", "RightArm"), ("left_leg", "LeftLeg"), ("right_leg", "RightLeg")] {
            if let v @ Value::Table(_) = t.get::<Value>(key)? {
                let v = vector(&v, key)?;
                pose.insert(name.to_string(), Nbt::List(v.to_array().map(|a| Nbt::Float(a as f32)).to_vec()));
            }
        }
        data.push(("Pose", Nbt::Compound(pose)));
    }
    Ok(Entity { piece: 0, kind: "armor_stand".into(), pos: p.point(at), data: Nbt::Compound(data.into_iter().map(|(k, v)| (k.to_string(), v)).collect()) })
}

/// A box that may be tilted: its middle, size, and which way its sides point.
#[derive(Clone, Copy)]
pub struct Tilted {
    pub middle: DVec3,
    pub size: DVec3,
    pub axes: DMat3,
}

pub struct Shown {
    pub entity: Entity,
    pub outline: Tilted,
    pub solid: bool,
}

/// `{x, y, z, block|item|text, size, rotate, solid, light}`. x, y and z are the lowest corner before
/// rotating, which happens about the middle.
pub fn display(reg: &Registry, p: Place, t: &Table, block: Option<StateId>) -> mlua::Result<Shown> {
    let need = |k: &str| t.get::<Option<f64>>(k)?.ok_or_else(|| mlua::Error::runtime(format!("display needs {k}")));
    let corner = DVec3::new(need("x")?, need("y")?, need("z")?);
    let size = match t.get::<Value>("size")? {
        Value::Nil => DVec3::ONE,
        v => vector(&v, "size")?,
    };
    if size.min_element() <= 0.0 || size.max_element() > 16.0 {
        return bad("size must be above 0 and at most 16");
    }
    let r = match t.get::<Value>("rotate")? {
        Value::Nil => DVec3::ZERO,
        v @ Value::Table(_) => vector(&v, "rotate")?,
        _ => return bad("rotate must be {x, y, z} in degrees"),
    };
    let turn = DMat3::from_quat(DQuat::from_euler(EulerRot::YXZ, r.y.to_radians(), r.x.to_radians(), r.z.to_radians()));
    let axes = p.axes();
    let middle = p.point(corner + size / 2.0);
    let (name, item_name, words): (_, Option<String>, Option<String>) = (block, t.get("item")?, t.get("text")?);
    let mut data = vec![];
    // Turning and mirroring a block changes its state, and its size with it, so the shape itself is never flipped.
    let (kind, basis, size, shift) = match (name, item_name, words) {
        (Some(s), None, None) => {
            let s = p.turn.state(reg, s);
            data.push(("block_state", state(reg, s)));
            ("block_display", axes * turn * axes.transpose(), (axes * size).abs(), DVec3::splat(-0.5))
        }
        (None, Some(i), None) => {
            data.push(("item", item(&i)?));
            ("item_display", if p.turn.mirror { axes * turn * DMat3::from_diagonal(DVec3::new(-1.0, 1.0, 1.0)) } else { axes * turn }, size, DVec3::ZERO)
        }
        (None, None, Some(w)) => {
            data.push(("text", text(w)));
            data.push(("background", Nbt::Int(if t.get::<Option<bool>>("background")?.unwrap_or(false) { 0x40000000 } else { 0 })));
            data.push(("line_width", Nbt::Int(4000)));
            ("text_display", if p.turn.mirror { axes * turn * DMat3::from_diagonal(DVec3::new(-1.0, 1.0, 1.0)) } else { axes * turn }, size, DVec3::ZERO)
        }
        _ => return bad("display needs one of block, item or text"),
    };
    let m = Mat4::from_mat3(basis.as_mat3()) * Mat4::from_scale(size.as_vec3()) * Mat4::from_translation(shift.as_vec3());
    data.push(("transformation", Nbt::List(m.transpose().to_cols_array().map(Nbt::Float).to_vec())));
    if let Some(l) = t.get::<Option<i32>>("light")? {
        let l = Nbt::Int(l.clamp(0, 15));
        data.push(("brightness", compound([("block", l.clone()), ("sky", l)])));
    }
    let solid = t.get::<Option<bool>>("solid")?.unwrap_or(false);
    if solid && kind == "text_display" {
        return bad("text cannot be solid");
    }
    Ok(Shown {
        entity: Entity { piece: 0, kind: kind.into(), pos: middle, data: Nbt::Compound(data.into_iter().map(|(k, v)| (k.to_string(), v)).collect()) },
        outline: Tilted { middle, size, axes: basis },
        solid,
    })
}

pub fn state(reg: &Registry, s: StateId) -> Nbt {
    let b = reg.block(s);
    let props = b.props.iter().map(|q| (q.name.clone(), text(reg.get(s, &q.name).unwrap_or_default()))).collect::<std::collections::HashMap<_, _>>();
    let mut out = vec![("Name", text(b.id.clone()))];
    if !props.is_empty() {
        out.push(("Properties", Nbt::Compound(props)));
    }
    Nbt::Compound(out.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

pub fn plain_box(p: Place, a: DVec3, b: DVec3) -> Tilted {
    let (a, b) = (p.point(a), p.point(b));
    Tilted { middle: (a + b) / 2.0, size: (b - a).abs(), axes: DMat3::IDENTITY }
}

/// Makes a box solid: barriers where it fills whole blocks, and shulkers for the rest.
/// Returns how many of each were added.
pub fn collide(reg: &Registry, w: &mut World, b: Tilted) -> mlua::Result<(usize, usize)> {
    let straight = b.axes.to_cols_array().iter().all(|v| v.abs() < 1e-6 || (v.abs() - 1.0).abs() < 1e-6);
    if !straight {
        let cubes = tile(-b.size / 2.0, b.size / 2.0, false);
        let n = cubes.len();
        cubes.into_iter().for_each(|(c, s)| w.add_entity(shulker(b.middle + b.axes * c, s)));
        return Ok((0, n));
    }
    let half = (b.axes * b.size).abs() / 2.0;
    let snap = |v: DVec3| (v * 1024.0).round() / 1024.0;
    let (lo, hi) = (snap(b.middle - half), snap(b.middle + half));
    let (first, last) = (lo.ceil(), hi.floor());
    let mut counts = (0, 0);
    let mut boxes = vec![];
    if first.cmplt(last).all() {
        let barrier = reg.parse_state("barrier").map_err(|e| mlua::Error::runtime(e.to_string()))?;
        for c in aib_core::world::iter_box(first.as_ivec3(), last.as_ivec3() - 1) {
            if w.get(c) == StateId::AIR {
                w.set(c, barrier);
                counts.0 += 1;
            }
        }
        // What sticks out past the whole blocks. Cubes may reach back into them, so fewer are needed.
        let (mut l, mut h) = (lo, hi);
        for a in [1, 0, 2] {
            let others = (h - l).with_axis(a, f64::MAX).min_element();
            if hi[a] > last[a] {
                let from = last[a] - (last[a] - first[a]).min((others - (hi[a] - last[a])).max(0.0));
                boxes.push((l.with_axis(a, from), h.with_axis(a, hi[a])));
            }
            if lo[a] < first[a] {
                let to = first[a] + (last[a] - first[a]).min((others - (first[a] - lo[a])).max(0.0));
                boxes.push((l.with_axis(a, lo[a]), h.with_axis(a, to)));
            }
            (l[a], h[a]) = (first[a], last[a]);
        }
    } else {
        boxes.push((lo, hi));
    }
    for (l, h) in boxes {
        for (c, s) in tile(l, h, true) {
            w.add_entity(shulker(c, s));
            counts.1 += 1;
        }
    }
    Ok(counts)
}

trait Axis {
    fn with_axis(self, a: usize, v: f64) -> Self;
}
impl Axis for DVec3 {
    fn with_axis(mut self, a: usize, v: f64) -> DVec3 {
        self[a] = v;
        self
    }
}

/// Covers a box with evenly spaced cubes that stay inside it where they can.
fn tile(lo: DVec3, hi: DVec3, flush: bool) -> Vec<(DVec3, f64)> {
    let size = hi - lo;
    let mut s = size.min_element().clamp(CUBE.0, CUBE.1);
    let count = |s: f64| (size / s - 1e-6).ceil().max(DVec3::ONE).as_ivec3();
    while count(s).element_product() > MOST && s < CUBE.1 {
        s = (s * 1.15).min(CUBE.1);
    }
    let n = count(s);
    let at = |a: usize, i: i32| {
        if n[a] == 1 {
            // A cube thicker than the box keeps its top level, since that is what gets walked on.
            return if flush && a == 1 { hi[a] - s / 2.0 } else { (lo[a] + hi[a]) / 2.0 };
        }
        lo[a] + s / 2.0 + (size[a] - s) * i as f64 / (n[a] - 1) as f64
    };
    aib_core::world::iter_box(IVec3::ZERO, n - 1).map(|i| (DVec3::new(at(0, i.x), at(1, i.y), at(2, i.z)), s)).collect()
}

/// How wide a shulker's cube is, in blocks.
pub fn shulker_size(e: &Entity) -> f64 {
    let Some(Nbt::List(l)) = e.field("attributes") else { return 1.0 };
    l.iter().find_map(|a| if let Nbt::Compound(a) = a && let Some(Nbt::Double(v)) = a.get("base") { Some(*v) } else { None }).unwrap_or(1.0)
}

/// An unseen cube of collision. Exporting seats it on an empty interaction entity, since a loose shulker snaps to the grid.
fn shulker(middle: DVec3, size: f64) -> Entity {
    let hidden = compound([("id", text("minecraft:invisibility")), ("duration", Nbt::Int(-1)), ("amplifier", Nbt::Byte(0)), ("show_particles", byte(false)), ("show_icon", byte(false))]);
    Entity { piece: 0,
        kind: "shulker".into(),
        pos: middle - DVec3::Y * size / 2.0,
        data: compound([
            ("NoAI", byte(true)),
            ("Silent", byte(true)),
            ("Invulnerable", byte(true)),
            ("PersistenceRequired", byte(true)),
            ("DeathLootTable", text("minecraft:empty")),
            ("AttachFace", Nbt::Byte(0)),
            ("Peek", Nbt::Byte(0)),
            ("active_effects", Nbt::List(vec![hidden])),
            ("attributes", Nbt::List(vec![compound([("id", text("minecraft:scale")), ("base", Nbt::Double(size))])])),
        ]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> Registry {
        Registry::load(&std::path::PathBuf::from(std::env::var("LOCALAPPDATA").unwrap()).join("AIBuilder/26.4.1/blocks.json")).unwrap()
    }

    /// The shulkers' boxes: middle and size.
    fn cubes(w: &World) -> Vec<(DVec3, f64)> {
        w.entities()
            .map(|e| {
                let Some(Nbt::List(l)) = e.field("attributes") else { panic!() };
                let Nbt::Compound(c) = &l[0] else { panic!() };
                let Nbt::Double(s) = c["base"] else { panic!() };
                (e.pos + DVec3::Y * s / 2.0, s)
            })
            .collect()
    }

    fn solid(lo: [f64; 3], hi: [f64; 3]) -> (World, usize, usize) {
        let mut w = World::default();
        let here = Place { origin: IVec3::ZERO, turn: Turn::default() };
        let (b, s) = collide(&registry(), &mut w, plain_box(here, lo.into(), hi.into())).unwrap();
        // Every point inside must be solid, and nothing may stick out above.
        let (lo, hi) = (DVec3::from(lo), DVec3::from(hi));
        let c = cubes(&w);
        for i in 0..1000 {
            let p = lo + (hi - lo) * (DVec3::new((i % 10) as f64, (i / 10 % 10) as f64, (i / 100) as f64) + 0.5) / 10.0;
            let hit = w.get(p.floor().as_ivec3()) != StateId::AIR || c.iter().any(|(m, s)| (p - *m).abs().max_element() <= s / 2.0 + 1e-6);
            assert!(hit, "{p} is not covered");
        }
        assert!(c.iter().all(|(m, s)| m.y + s / 2.0 <= hi.y + 1e-6), "collision rises above the piece");
        (w, b, s)
    }

    #[test]
    fn collision_prefers_barriers_and_few_shulkers() {
        let whole = solid([0., 0., 0.], [3., 1., 2.]);
        assert_eq!((whole.1, whole.2), (6, 0));
        let slab = solid([0., 0., 0.], [1., 0.5, 1.]);
        assert_eq!((slab.1, slab.2), (0, 4));
        let shifted = solid([0.3, 0., 0.3], [3.3, 1., 3.3]);
        assert_eq!(shifted.1, 4);
        assert!(shifted.2 <= 12, "{} shulkers", shifted.2);
        let sheet = solid([0., 0., 0.], [4., 0.1, 4.]);
        assert!(sheet.2 <= 16, "{} shulkers", sheet.2);
        let tall = solid([0.25, 0., 0.25], [0.75, 5.5, 0.75]);
        assert!(tall.2 <= 11);
    }

    #[test]
    fn turned_paintings_and_displays_land_where_blocks_would() {
        let reg = registry();
        for (mirror, quarters) in [(false, 0), (false, 1), (false, 3), (true, 0), (true, 1)] {
            let p = Place { origin: IVec3::new(5, 2, -7), turn: Turn { mirror, quarters } };
            // A 3 wide painting covers the same three block spaces its script asked for.
            let e = painting(p, IVec3::ZERO, "south", "backyard").unwrap();
            let want: Vec<IVec3> = (0..3).map(|x| p.cell(IVec3::new(x, 0, 0))).collect();
            let anchor = e.cell();
            assert!(want.contains(&(anchor - IVec3::Y)) && anchor - IVec3::Y == want[1], "{mirror} {quarters}: {anchor} {want:?}");
            let lua = mlua::Lua::new();
            let t: Table = lua.load("{x=0, y=0, z=0, size={2, 1, 0.5}}").eval().unwrap();
            let d = display(&reg, p, &t, Some(reg.parse_state("oak_stairs[facing=east]").unwrap())).unwrap();
            let (a, b) = (p.point(DVec3::ZERO), p.point(DVec3::new(2.0, 1.0, 0.5)));
            assert!((d.entity.pos - (a + b) / 2.0).length() < 1e-9 && (d.outline.size - (b - a).abs()).length() < 1e-9);
        }
    }
}
