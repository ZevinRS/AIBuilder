//! Runs Luau build scripts. Heavy work happens in Rust; scripts only describe it.
use crate::heads::{Head, Heads};
use crate::pack;
use crate::library::{self, Functions};
use crate::limits::Limits;
use crate::locks::Guard;
use crate::connect;
use crate::cuts::{self, Cut};
use crate::data;
use crate::entities::{self, Place};
use crate::model::{self, Bench, Model, Part};
use crate::palette::{Mask, PATCH, Palette, hash, noise, perlin, voronoi};
use crate::shape::{Shape, smooth_path};
use crate::terrain::{self, Area, Cover, Form, Land, Site};
use aib_core::transform::Turn;
use aib_core::world::{SIZE, iter_box, local_index, section_of};
use aib_core::{IVec3, Registry, StateId, World, biome};
use anyhow::Result;
use glam::{DMat3, DVec3, Mat4, Vec2, Vec3};
use mlua::{Function, Lua, MultiValue, Table, UserData, UserDataMethods, UserDataRef, Value, Variadic, VmState};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

const MAX_VOLUME: i64 = 400_000_000;

/// What a project brings to its scripts.
#[derive(Default, Clone)]
pub struct Setup {
    pub heads: BTreeSet<String>,
    /// The project's heads, to tell whether an asset's heads differ from them.
    pub skins: Arc<Heads>,
    /// Folder holding the asset packs.
    pub packs: PathBuf,
    pub models: BTreeMap<String, Model>,
    pub limits: Limits,
    /// Defines extra functions in the same language.
    pub kit: String,
    pub functions: Functions,
    /// Locked pieces, and how many blocks above them must stay clear.
    pub locks: BTreeMap<String, i32>,
}

pub struct Outcome {
    /// Heads that came with assets and are new to the project.
    pub brought: Heads,
    pub locks: BTreeMap<String, i32>,
    /// Things worth knowing about how it went.
    pub notes: Vec<String>,
    /// Built blocks that objects were placed through.
    pub cuts: Vec<Cut>,
    pub world: World,
    pub output: String,
    pub placed: u64,
    pub connected: usize,
    /// Entities added and removed, and what making displays solid took.
    pub added: usize,
    pub removed: usize,
    pub barriers: usize,
    pub shulkers: usize,
    /// Sizeable displays players would walk through.
    pub ghosts: usize,
    /// Displays grown by a hair so they do not flicker.
    pub settled: usize,
    pub bounds: Option<(IVec3, IVec3)>,
}

struct Frame {
    origin: IVec3,
    turn: Turn,
}

/// Shapes keep their exact form when turned, so they are drawn a second time at their final angle.
/// Everything else is turned block by block from the straight copy.
struct Spin {
    m: DMat3,
    turned: World,
    /// The straight copy when the turned one last matched it.
    synced: World,
}

struct Ctx {
    limits: Limits,
    reg: Arc<Registry>,
    world: World,
    heads: BTreeSet<String>,
    skins: Arc<Heads>,
    packs: PathBuf,
    assets: HashMap<String, Rc<(pack::Notes, crate::Project)>>,
    brought: Heads,
    frames: Vec<Frame>,
    output: String,
    placed: u64,
    bounds: Option<(IVec3, IVec3)>,
    /// Entities added and removed, barriers, shulkers, displays without collision.
    extra: [usize; 5],
    /// Blocks whose sides or shape the script chose itself.
    pins: FxHashSet<IVec3>,
    /// Whether the block being placed is one of those.
    pinning: bool,
    /// Blocks written with waterlogged=false, which stay dry.
    dry: FxHashSet<IVec3>,
    drying: bool,
    /// Models that can be placed.
    models: BTreeMap<String, Model>,
    /// Set while making a model instead of building.
    bench: Option<Bench>,
    guards: Vec<Guard>,
    /// How deep inside turns that are not a multiple of 90 degrees.
    free: usize,
    /// The turned copy of what is being made, inside such a turn.
    spin: Option<Spin>,
    /// Lowest and highest y that may hold blocks.
    tall: Option<(i32, i32)>,
    masks: HashMap<String, Rc<Mask>>,
    /// The world right after land was built, with the plants on it.
    grown: Option<World>,
    /// Block names that were replaced, and where.
    swapped: Vec<(String, IVec3, IVec3)>,
    /// How deep inside objects, and how many there were.
    objects: (usize, usize),
    cuts: Vec<Cut>,
}

type Shared = Rc<RefCell<Ctx>>;

impl Ctx {
    fn frame(&self) -> &Frame {
        self.frames.last().unwrap()
    }
    fn to_world(&self, p: IVec3) -> IVec3 {
        let f = self.frame();
        f.turn.pos(p) + f.origin
    }
    fn matrix(&self) -> Mat4 {
        let t = self.frame().turn;
        let col = |v: IVec3| t.pos(v).as_vec3().extend(0.0);
        Mat4::from_cols(col(IVec3::X), col(IVec3::Y), col(IVec3::Z), self.frame().origin.as_vec3().extend(1.0))
    }
    fn spot(&self) -> Place {
        Place { origin: self.frame().origin, turn: self.frame().turn }
    }
    fn add(&mut self, e: aib_core::Entity) -> mlua::Result<()> {
        if self.extra[0] >= 50_000 {
            return Err(mlua::Error::runtime("too many entities for one script"));
        }
        let c = e.cell();
        self.extra[0] += 1;
        self.touch(c, c, 1);
        self.placed -= 1;
        self.world.add_entity(e);
        Ok(())
    }
    /// An asset by name, read from its pack once.
    fn asset(&mut self, id: &str) -> mlua::Result<Rc<(pack::Notes, crate::Project)>> {
        if let Some(a) = self.assets.get(id) {
            return Ok(a.clone());
        }
        let a = Rc::new(pack::open(&self.reg, &self.packs, id).map_err(err)?);
        self.assets.insert(id.into(), a.clone());
        Ok(a)
    }
    /// Copies an asset into the build here.
    fn place_asset(&mut self, id: &str, swaps: &[(String, String)]) -> mlua::Result<()> {
        if self.bench.is_some() {
            return Err(mlua::Error::runtime("assets go in the build tool, not in a model"));
        }
        let a = self.asset(id)?;
        if a.1.world.count() == 0 && a.1.world.entities().next().is_none() {
            return Err(mlua::Error::runtime(format!("\"{id}\" is a {}, which is not placed. Look it up with the pack tool to see how it is used", a.0.kind.name())));
        }
        // Heads keep their look even when the project has a different one by the same name.
        let mut names = HashMap::new();
        for (n, h) in &a.1.heads {
            let same = |other: &Head| other.skin == h.skin;
            let spare = std::iter::once(n.clone()).chain((2..).map(|i| format!("{n} {i}"))).find(|n| self.skins.get(n).or(self.brought.get(n)).is_none_or(same)).unwrap();
            if !self.skins.contains_key(&spare) {
                self.brought.insert(spare.clone(), h.clone());
            }
            if spare != *n {
                names.insert(n.clone(), spare);
            }
        }
        let world = if names.is_empty() { a.1.world.clone() } else { crate::heads::renamed(&a.1.world, &names) };
        let mut swapped: FxHashMap<StateId, StateId> = FxHashMap::default();
        for (key, s) in world.sections() {
            for i in (0..4096).filter(|&i| s.get(i) != StateId::AIR) {
                let was = s.get(i);
                let now = match swapped.get(&was) {
                    Some(n) => *n,
                    None => {
                        let n = pack::swap(&self.reg, was, swaps).map_err(err)?;
                        swapped.insert(was, n);
                        n
                    }
                };
                self.set(key * SIZE + aib_core::world::local_pos(i), now, s.block_entities.get(&(i as u16)).map(|d| (**d).clone()));
            }
        }
        let spot = self.spot();
        world.entities().try_for_each(|e| self.add(entities::turned(&self.reg.clone(), spot, e)))
    }
    fn solid(&mut self, b: entities::Tilted) -> mlua::Result<()> {
        let (barriers, shulkers) = entities::collide(&self.reg, &mut self.world, b)?;
        self.extra[2] += barriers;
        self.extra[3] += shulkers;
        Ok(())
    }
    fn pin(&mut self, p: IVec3) {
        if self.pinning {
            self.pins.insert(p);
        } else if !self.pins.is_empty() {
            self.pins.remove(&p);
        }
        if self.drying {
            self.dry.insert(p);
        } else if !self.dry.is_empty() {
            self.dry.remove(&p);
        }
    }
    fn pins_matter(&self) -> bool {
        self.pinning || self.drying || !self.pins.is_empty() || !self.dry.is_empty()
    }
    fn touch(&mut self, lo: IVec3, hi: IVec3, n: u64) {
        if n > 0 {
            self.placed += n;
            self.tall = self.tall.map(|(a, b)| (a.min(lo.y), b.max(hi.y)));
            self.bounds = Some(self.bounds.map_or((lo, hi), |(a, b)| (a.min(lo), b.max(hi))));
        }
    }
    fn set(&mut self, p: IVec3, s: StateId, nbt: Option<fastnbt::Value>) {
        let (q, s) = (self.to_world(p), self.frame().turn.state(&self.reg, s));
        self.world.set(q, s);
        self.pin(q);
        if nbt.is_some() {
            self.world.set_block_entity(q, nbt);
        }
        self.touch(q, q, 1);
    }

    /// Brings the turned copy up to date.
    fn sync_spin(&mut self) -> mlua::Result<()> {
        let Some(s) = &mut self.spin else { return Ok(()) };
        self.world.piece_names().for_each(|n| {
            s.turned.add_piece(n);
        });
        s.turned.piece = self.world.piece;
        turn_blocks(&self.world, &s.synced, &mut s.turned, s.m)?;
        s.synced = self.world.clone();
        Ok(())
    }

    fn place(&mut self, shape: &Arc<Shape>, brush: &Palette, mask: Option<&Mask>) -> mlua::Result<u64> {
        // Flat sides look the same either way, and single blocks must not fall between two places.
        let flat = |s: &Shape| matches!(s, Shape::Box { .. });
        let boxy = flat(shape) || matches!(&**shape, Shape::Transform { shape, .. } if flat(shape));
        if self.spin.is_none() || boxy {
            return self.carve(shape, brush, mask, None);
        }
        self.sync_spin()?;
        let n = self.carve(shape, brush, mask, None)?;
        let mut spin = self.spin.take().unwrap();
        let kept = (self.bounds, self.placed, self.tall, std::mem::take(&mut self.pins), std::mem::take(&mut self.dry));
        std::mem::swap(&mut self.world, &mut spin.turned);
        let turned = shape.transformed(Mat4::from_mat3(spin.m.as_mat3()));
        let r = self.carve(&turned, brush, mask, Some(spin.m.transpose()));
        std::mem::swap(&mut self.world, &mut spin.turned);
        (self.bounds, self.placed, self.tall, self.pins, self.dry) = kept;
        spin.synced = self.world.clone();
        self.spin = Some(spin);
        r.map(|_| n)
    }

    /// Fills a shape given in world coordinates. Sections are worked out in parallel. `back` turns
    /// positions to where the block is looked up.
    fn carve(&mut self, shape: &Shape, brush: &Palette, mask: Option<&Mask>, back: Option<DMat3>) -> mlua::Result<u64> {
        let (lo, hi) = shape.bounds();
        if !(lo.is_finite() && hi.is_finite()) || lo.cmpgt(hi).any() {
            return Ok(0);
        }
        let (lo, hi) = (lo.floor().as_ivec3(), hi.ceil().as_ivec3());
        let size = (hi - lo + 1).as_i64vec3();
        if size.x * size.y * size.z > MAX_VOLUME {
            return Err(mlua::Error::runtime(format!("that shape spans {}x{}x{} blocks, which is too large for one call", size.x, size.y, size.z)));
        }
        let keys: Vec<IVec3> = iter_box(section_of(lo), section_of(hi)).collect();
        let world = &self.world;
        let done: Vec<(IVec3, Vec<(u16, StateId)>)> = keys
            .par_iter()
            .filter_map(|&key| {
                let base = key * SIZE;
                // Skip sections entirely outside. Distances may be overestimated a little by scaled shapes.
                if shape.distance(base.as_vec3() + 7.5) > 40.0 {
                    return None;
                }
                let sec = world.section(key);
                let mut out = vec![];
                for p in iter_box(lo.max(base), hi.min(base + SIZE - 1)) {
                    if !shape.contains(p.as_vec3()) {
                        continue;
                    }
                    let i = local_index(p);
                    if mask.is_none_or(|m| m.has(sec.map_or(StateId::AIR, |s| s.get(i)))) {
                        out.push((i as u16, brush.pick(back.map_or(p, |b| (b * p.as_dvec3()).round().as_ivec3()))));
                    }
                }
                (!out.is_empty()).then_some((key, out))
            })
            .collect();
        let (mut n, piece) = (0, self.world.piece);
        for (key, cells) in done {
            n += cells.len() as u64;
            if self.pins_matter() {
                cells.iter().for_each(|(i, _)| self.pin(key * SIZE + aib_core::world::local_pos(*i as usize)));
            }
            self.world.edit_section(key, |sec| {
                for (i, s) in cells {
                    if sec.get(i as usize) != s {
                        sec.block_entities.remove(&i);
                    }
                    sec.put(i as usize, s, piece);
                }
            });
        }
        self.touch(lo, hi, n);
        Ok(n)
    }
}

fn err(e: anyhow::Error) -> mlua::Error {
    mlua::Error::runtime(format!("{e:#}"))
}

#[derive(Clone)]
struct LuaShape(Arc<Shape>);

impl UserData for LuaShape {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        type Other = UserDataRef<LuaShape>;
        m.add_method("union", |_, s, (o, blend): (Other, Option<f32>)| Ok(LuaShape(Arc::new(Shape::Union(s.0.clone(), o.0.clone(), blend.unwrap_or(0.0))))));
        m.add_method("subtract", |_, s, (o, blend): (Other, Option<f32>)| Ok(LuaShape(Arc::new(Shape::Subtract(s.0.clone(), o.0.clone(), blend.unwrap_or(0.0))))));
        m.add_method("intersect", |_, s, o: Other| Ok(LuaShape(Arc::new(Shape::Intersect(s.0.clone(), o.0.clone())))));
        m.add_method("shell", |_, s, t: Option<f32>| Ok(LuaShape(Arc::new(Shape::Shell(s.0.clone(), t.unwrap_or(1.0) - 0.01)))));
        m.add_method("rough", |_, s, (much, scale, seed): (f32, Option<f32>, Option<u32>)| {
            let much = much.clamp(0.0, 30.0);
            Ok(LuaShape(Arc::new(Shape::Rough { shape: s.0.clone(), much, scale: scale.unwrap_or(much * 3.0 + 2.0).max(1.0), seed: seed.unwrap_or(0) })))
        });
        m.add_method("move", |_, s, (x, y, z): (f32, f32, f32)| Ok(LuaShape(Arc::new(s.0.transformed(Mat4::from_translation(Vec3::new(x, y, z)))))));
        m.add_method("rotate", |_, s, (axis, degrees, x, y, z): (String, f32, Option<f32>, Option<f32>, Option<f32>)| {
            let a = degrees.to_radians();
            let r = match axis.as_str() {
                "x" => Mat4::from_rotation_x(a),
                "y" => Mat4::from_rotation_y(a),
                "z" => Mat4::from_rotation_z(a),
                _ => return Err(mlua::Error::runtime("axis must be \"x\", \"y\" or \"z\"")),
            };
            let (lo, hi) = s.0.bounds();
            let mid = (lo + hi) / 2.0;
            let c = Vec3::new(x.unwrap_or(mid.x), y.unwrap_or(mid.y), z.unwrap_or(mid.z));
            Ok(LuaShape(Arc::new(s.0.transformed(Mat4::from_translation(c) * r * Mat4::from_translation(-c)))))
        });
        m.add_method("bounds", |_, s, ()| {
            let (lo, hi) = s.0.bounds();
            Ok((lo.x.ceil(), lo.y.ceil(), lo.z.ceil(), hi.x.floor(), hi.y.floor(), hi.z.floor()))
        });
    }
}

struct LuaLand {
    ctx: Shared,
    land: Land,
    may: Rc<Mask>,
}

fn opt<T: mlua::FromLua>(t: &Table, k: &str, or: T) -> mlua::Result<T> {
    Ok(t.get::<Option<T>>(k)?.unwrap_or(or))
}

fn flat_points(t: &Table) -> mlua::Result<Option<Vec<Vec2>>> {
    let Some(list) = t.get::<Option<Table>>("points")? else { return Ok(None) };
    let points: Vec<Vec2> = list.sequence_values::<Table>().map(|p| { let p = p?; Ok(Vec2::new(p.get(1)?, p.get(2)?)) }).collect::<mlua::Result<_>>()?;
    if points.len() < 2 {
        return Err(mlua::Error::runtime("points needs at least two positions of {x, z}"));
    }
    Ok(Some(points))
}

/// A smooth line through points on the ground.
fn bend(points: &[Vec2]) -> Vec<Vec2> {
    smooth_path(&points.iter().map(|p| (Vec3::new(p.x, 0.0, p.y), 0.0)).collect::<Vec<_>>()).into_iter().map(|(p, _)| Vec2::new(p.x, p.z)).collect()
}

/// Reads where a brush works. `soft` is how much of it fades by default, 1 being all of it.
fn area(t: &Table, soft: f32) -> mlua::Result<Area> {
    let has = |k: &str| t.contains_key(k);
    let form = if let Some(points) = flat_points(t)? {
        match t.get::<Option<f32>>("width")? {
            Some(width) => Form::Path { points: bend(&points), width: width.max(1.0) },
            None if points.len() < 3 => return Err(mlua::Error::runtime("two points make a line, so give it a width; an outline needs three or more")),
            None => Form::Outline(points),
        }
    } else if has("r")? {
        let r = t.get::<f32>("r")?;
        let (Some(x), Some(z)) = (t.get::<Option<f32>>("x")?, t.get::<Option<f32>>("z")?) else { return Err(mlua::Error::runtime("a round area needs x, z and r")) };
        Form::Oval { at: Vec2::new(x, z), r: Vec2::new(r, opt(t, "rz", r)?).max(Vec2::splat(0.5)), turn: opt(t, "turn", 0.0f32)?.to_radians() }
    } else if has("x1")? || has("z1")? {
        let (a, b) = (Vec2::new(t.get("x1")?, t.get("z1")?), Vec2::new(t.get("x2")?, t.get("z2")?));
        Form::Box { lo: a.min(b), hi: a.max(b) }
    } else if has("x")? || has("z")? {
        return Err(mlua::Error::runtime("a round area needs x, z and r"));
    } else if t.raw_len() > 0 {
        return Err(mlua::Error::runtime("an area needs names: {x1=,z1=,x2=,z2=} for a box, {x=,z=,r=} for a circle, or {points={{x,z},...}}"));
    } else {
        Form::All
    };
    let mut a = Area { form, fade: 0.0, rough: opt(t, "rough", 0.0f32)?.clamp(0.0, 60.0), seed: opt(t, "seed", 0)? };
    a.fade = opt(t, "fade", a.reach() * soft)?.max(0.0);
    Ok(a)
}

impl UserData for LuaLand {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_method_mut("raise", |_, s, t: Table| {
            let (a, much) = (area(&t, 1.0)?, t.get::<Option<f32>>("height")?.ok_or_else(|| mlua::Error::runtime("raise needs a height; a negative one lowers"))?);
            s.land.brush(&a, |_, h, k| h + much * k);
            Ok(())
        });
        m.add_method_mut("level", |_, s, t: Table| {
            let a = area(&t, 0.3)?;
            let y = match t.get::<Option<f32>>("y")? {
                Some(y) => y,
                None => {
                    let all: Vec<f32> = (0..s.land.h.len()).filter(|&i| s.land.h[i].is_finite() && a.depth(s.land.point(i)) > 0.0).map(|i| s.land.h[i]).collect();
                    (all.iter().sum::<f32>() / all.len().max(1) as f32).round()
                }
            };
            s.land.brush(&a, |_, h, k| h + (y - h) * k);
            Ok(y)
        });
        m.add_method_mut("noise", |_, s, t: Table| {
            let a = area(&t, 0.5)?;
            let (much, scale, octaves, ridged, seed) = (opt(&t, "height", 6.0f32)?, opt(&t, "scale", 40.0f32)?.max(2.0), opt(&t, "octaves", 4u32)?, opt(&t, "ridged", false)?, opt(&t, "seed", 0u32)?);
            s.land.brush(&a, |p, h, k| {
                let n = perlin(Vec3::new(p.x / scale, p.y / scale, 0.25), seed, octaves);
                h + k * much * if ridged { (1.0 - (2.0 * n - 1.0).abs()).powi(2) } else { 2.0 * n - 1.0 }
            });
            Ok(())
        });
        m.add_method_mut("terrace", |_, s, t: Table| {
            s.land.terrace(&area(&t, 0.0)?, opt(&t, "step", 5.0)?, opt(&t, "flat", 0.85)?, opt(&t, "wander", 0.5)?, opt(&t, "seed", 0)?);
            Ok(())
        });
        m.add_method_mut("smooth", |_, s, t: Option<Table>| {
            let (a, r) = t.map_or(Ok((Area::all(), 3)), |t| Ok::<_, mlua::Error>((area(&t, 0.3)?, opt(&t, "radius", 3)?)))?;
            s.land.smooth(&a, r);
            Ok(())
        });
        m.add_method_mut("erode", |_, s, t: Option<Table>| {
            let (a, much, seed) = t.map_or(Ok((Area::all(), 1.0, 0)), |t| Ok::<_, mlua::Error>((area(&t, 0.3)?, opt(&t, "strength", 1.0)?, opt(&t, "seed", 0)?)))?;
            s.land.erode(&a, much, seed);
            Ok(())
        });
        m.add_method_mut("river", |_, s, t: Table| {
            let points = flat_points(&t)?.ok_or_else(|| mlua::Error::runtime("river needs points={{x,z}, ...}, from its source to its mouth"))?;
            let width = opt(&t, "width", 7.0f32)?.max(2.0);
            Ok(s.land.river(&bend(&points), width, opt(&t, "depth", 3.0)?, opt(&t, "bank", width)?, opt(&t, "seed", 0)?))
        });
        m.add_method_mut("path", |_, s, t: Table| {
            let points = flat_points(&t)?.ok_or_else(|| mlua::Error::runtime("path needs points={{x,z}, ...}"))?;
            let (points, width) = (bend(&points), opt(&t, "width", 3.0f32)?.max(1.0));
            s.land.path(&points, width, opt(&t, "fade", width + 1.0)?);
            if let v @ (Value::String(_) | Value::UserData(_)) = t.get::<Value>("block")? {
                let b = fixed(&s.ctx, &v)?;
                let a = Area { form: Form::Path { points, width }, fade: 0.0, rough: opt(&t, "rough", 0.6)?, seed: opt(&t, "seed", 0)? };
                s.land.paint(&a, b, (f32::MIN, f32::MAX), (f32::MIN, f32::MAX));
            }
            Ok(())
        });
        m.add_method_mut("water", |_, s, t: Table| {
            let y = t.get::<Option<f32>>("y")?.ok_or_else(|| mlua::Error::runtime("water needs y, its surface"))?;
            Ok(s.land.flood(&area(&t, 0.0)?, y))
        });
        m.add_method_mut("island", |_, s, t: Table| {
            let a = area(&t, 0.0)?;
            let depth = opt(&t, "depth", a.reach() * 0.9)?;
            if matches!(a.form, Form::All) {
                return Err(mlua::Error::runtime("island needs an outline: x, z and r, or points"));
            }
            s.land.island(&a, depth, opt(&t, "seed", 0)?);
            Ok(())
        });
        m.add_method_mut("paint", |_, s, t: Table| {
            let b = fixed(&s.ctx, &t.get::<Value>("block")?)?;
            let pair = |a: &str, b: &str| Ok::<_, mlua::Error>((opt(&t, a, f32::MIN)?, opt(&t, b, f32::MAX)?));
            s.land.paint(&area(&t, 0.0)?, b, pair("above", "below")?, pair("steeper", "flatter")?);
            Ok(())
        });
        m.add_method_mut("each", |_, s, f: Function| {
            for i in 0..s.land.h.len() {
                let (p, h) = (s.land.point(i), s.land.h[i]);
                if let Some(v) = f.call::<Option<f32>>((p.x, p.y, h.is_finite().then_some(h)))?.filter(|v| v.is_finite()) {
                    s.land.h[i] = v;
                }
            }
            Ok(())
        });
        // Used by blend: the site is a list of x, z, x, z and so on.
        m.add_method_mut("meet", |_, s, (columns, y, reach, seed): (Vec<i32>, f32, Option<f32>, u32)| {
            let site: FxHashSet<(i32, i32)> = columns.as_chunks::<2>().0.iter().map(|c| (c[0], c[1])).collect();
            let n = s.land.meet(&|x, z| site.contains(&(x, z)), y, reach, seed);
            let c = s.ctx.borrow();
            s.land.keep_skin(&c.reg, &c.world, &|p| c.to_world(p));
            Ok(n)
        });
        m.add_method("height", |_, s, (x, z): (f64, f64)| Ok(s.land.height(whole(x), whole(z)).map(|h| h.round())));
        m.add_method("slope", |_, s, (x, z): (f64, f64)| Ok(s.land.index(whole(x), whole(z)).map(|i| s.land.slope(i))));
        m.add_method("build", |lua, s, t: Option<Table>| {
            let t = t.map_or_else(|| lua.create_table(), Ok)?;
            let mut skinned = None;
            if let Value::Function(f) = t.get::<Value>("top")? {
                let mut land = s.land.clone();
                for i in (0..land.h.len()).filter(|&i| s.land.h[i].is_finite()) {
                    let p = land.point(i);
                    let v: Value = f.call((p.x, p.y, land.h[i].round()))?;
                    if !v.is_nil() {
                        let at = s.ctx.borrow().to_world(IVec3::new(p.x as i32, land.h[i].round() as i32, p.y as i32));
                        land.skin[i] = fixed(&s.ctx, &v)?.pick(at);
                    }
                }
                skinned = Some(land);
            }
            let steps = opt(&t, "bed_steps", false)?;
            let mut land = skinned.unwrap_or_else(|| s.land.clone());
            if !steps {
                land.ease_bed();
            }
            let land = &land;
            let block = |k: &str, or: &str| -> mlua::Result<Palette> {
                match t.get::<Value>(k)? {
                    Value::Function(_) if k == "top" => Palette::parse(&s.ctx.borrow().reg, or).map_err(err),
                    Value::Nil => Palette::parse(&s.ctx.borrow().reg, or).map_err(err),
                    v => fixed(&s.ctx, &v),
                }
            };
            let mut above = vec![];
            if let Some(list) = t.get::<Option<Table>>("above")? {
                for v in list.sequence_values::<Table>() {
                    let v = v?;
                    above.push((v.get::<f32>(1)?, fixed(&s.ctx, &v.get::<Value>(2)?)?));
                }
                above.sort_by(|a, b| a.0.total_cmp(&b.0));
            }
            let plants = match t.get::<Value>("plants")? {
                Value::Nil => None,
                v => Some(fixed(&s.ctx, &v)?),
            };
            let cover = Cover {
                top: block("top", "grass_block")?,
                soil: block("soil", "dirt")?,
                rock: block("rock", "stone")?,
                bed: block("shore", "sand")?,
                deep: opt(&t, "depth", 3.0f32)?.clamp(0.0, 40.0),
                steep: opt(&t, "steep", 1.4)?,
                bottom: t.get("bottom")?,
                overhang: opt(&t, "overhang", 0.0)?,
                above,
                shore: opt(&t, "beach", 3.0)?,
                plants,
                density: opt(&t, "density", 0.25)?,
                snow: match t.get::<Value>("snow")? {
                    Value::Nil | Value::Boolean(false) => None,
                    Value::Boolean(true) => Some(f32::MIN),
                    v => Some(number(&v).ok_or_else(|| mlua::Error::runtime("snow is true, or the height it starts from"))? as f32),
                },
                seed: opt(&t, "seed", 0)?,
            };
            let mut c = s.ctx.borrow_mut();
            (c.pinning, c.drying) = (false, false);
            let (reg, origin, turn) = (c.reg.clone(), c.frame().origin, c.frame().turn);
            let site = Site { reg: &reg, origin, turn, may: &s.may };
            let Some((n, lo, hi)) = land.build(&mut c.world, &site, &cover) else { return Ok(0) };
            c.touch(lo, hi, n);
            c.grown = Some(c.world.clone());
            Ok(n)
        });
    }
}

struct LuaPalette(Palette);
impl UserData for LuaPalette {}

/// A block argument: a name, a palette, or a function of position.
enum Brush {
    Fixed(Palette),
    Call(Function),
}

fn brush(ctx: &Shared, v: &Value) -> mlua::Result<Brush> {
    // Spelling out a side or shape, as in glass_pane[east=false], means it should stay that way.
    ctx.borrow_mut().pinning = matches!(v, Value::String(s) if s.to_str().is_ok_and(|s| ["north=", "south=", "east=", "west=", "up=", "shape=", "in_wall="].iter().any(|p| s.contains(p))));
    ctx.borrow_mut().drying = matches!(v, Value::String(s) if s.to_str().is_ok_and(|s| s.contains("waterlogged=false")));
    match v {
        Value::String(s) => Ok(Brush::Fixed(Palette::parse(&ctx.borrow().reg, &s.to_str()?).map_err(err)?)),
        Value::UserData(u) => Ok(Brush::Fixed(u.borrow::<LuaPalette>().map_err(|_| mlua::Error::runtime("expected a block or palette"))?.0.clone())),
        Value::Function(f) => Ok(Brush::Call(f.clone())),
        Value::Nil => Err(mlua::Error::runtime("missing block name")),
        o => Err(mlua::Error::runtime(format!("expected a block name, got {}", o.type_name()))),
    }
}

fn fixed(ctx: &Shared, v: &Value) -> mlua::Result<Palette> {
    match brush(ctx, v)? {
        Brush::Fixed(p) => Ok(p),
        Brush::Call(_) => Err(mlua::Error::runtime("a function cannot be used here")),
    }
}

fn mask(ctx: &Shared, opts: &Option<Table>) -> mlua::Result<Option<Rc<Mask>>> {
    let Some(only) = opts.as_ref().map(|o| o.get::<Option<String>>("only")).transpose()?.flatten() else { return Ok(None) };
    if let Some(m) = ctx.borrow().masks.get(&only) {
        return Ok(Some(m.clone()));
    }
    let m = Rc::new(Mask::parse(&ctx.borrow().reg, &only).map_err(err)?);
    ctx.borrow_mut().masks.insert(only, m.clone());
    Ok(Some(m))
}

/// Fills a shape given in script coordinates, honouring `at` and the `only` option.
fn place(ctx: &Shared, shape: Arc<Shape>, block: &Value, opts: Option<Table>) -> mlua::Result<u64> {
    let mask = mask(ctx, &opts)?;
    match brush(ctx, block)? {
        Brush::Fixed(p) => {
            let mut c = ctx.borrow_mut();
            let (turn, reg) = (c.frame().turn, c.reg.clone());
            let shape = if turn == Turn::default() && c.frame().origin == IVec3::ZERO { shape } else { Arc::new(shape.transformed(c.matrix())) };
            let p = if turn == Turn::default() { p } else { p.map(&|s| turn.state(&reg, s)) };
            c.place(&shape, &p, mask.as_deref())
        }
        Brush::Call(f) => {
            // Blocks chosen one at a time are turned with the rest, block by block.
            let (lo, hi) = shape.bounds();
            let mut n = 0;
            for p in iter_box(lo.floor().as_ivec3(), hi.ceil().as_ivec3()) {
                if !shape.contains(p.as_vec3()) {
                    continue;
                }
                let at = ctx.borrow().to_world(p);
                if mask.as_ref().is_some_and(|m| !m.has(ctx.borrow().world.get(at))) {
                    continue;
                }
                let v: Value = f.call((p.x, p.y, p.z))?;
                if v.is_nil() {
                    continue;
                }
                let s = fixed(ctx, &v)?.pick(at);
                ctx.borrow_mut().set(p, s, None);
                n += 1;
            }
            Ok(n)
        }
    }
}

fn point(v: &Value) -> mlua::Result<Vec3> {
    if let Value::Table(t) = v {
        return Ok(Vec3::new(t.get(1)?, t.get(2)?, t.get(3)?));
    }
    Err(mlua::Error::runtime("expected a point such as {x, y, z}"))
}

fn whole(v: f64) -> i32 {
    v.round().clamp(-30_000_000.0, 30_000_000.0) as i32
}

fn cube(a: [f64; 6]) -> (IVec3, IVec3) {
    let (p, q) = (IVec3::new(whole(a[0]), whole(a[1]), whole(a[2])), IVec3::new(whole(a[3]), whole(a[4]), whole(a[5])));
    (p.min(q), p.max(q))
}

fn block_box(lo: IVec3, hi: IVec3) -> Arc<Shape> {
    Arc::new(Shape::Box { lo: lo.as_vec3() - 0.5, hi: hi.as_vec3() + 0.5 })
}

/// Runs a script against a copy of the world. Nothing changes if it fails.
pub fn run(reg: &Arc<Registry>, world: &World, setup: &Setup, code: &str, auto_connect: bool, limit: Duration) -> Result<Outcome> {
    let guards = setup.locks.iter().map(|(n, above)| Guard { name: n.clone(), above: *above, was: world.clone() }).collect();
    let ctx = Rc::new(RefCell::new(Ctx { world: world.clone(), heads: setup.heads.clone(), skins: setup.skins.clone(), packs: setup.packs.clone(), limits: setup.limits.clone(), models: setup.models.clone(), guards, ..Ctx::new(reg) }));
    let t0 = Instant::now();
    let tick = |n: &str| if std::env::var_os("AIB_TIME").is_some() { eprintln!("{n}: {:?}", t0.elapsed()) };
    execute(&ctx, &setup.kit, &setup.functions, code, limit)?;
    tick("script");
    let mut c = ctx.borrow_mut();
    let mut after = std::mem::take(&mut c.world);
    after.piece = 0;
    let mut notes: Vec<String> = c.guards.iter().filter_map(|g| g.enforce(&mut after)).collect();
    notes.extend(leftovers(reg, &after, &c.swapped));
    {
        // Sculpted land has steps of its own, so only long ones count there.
        let banks = crate::seams::find(reg, world, &after, if c.grown.is_some() { 20 } else { 6 });
        let sculpted = c.grown.is_some();
        if let Some(b) = banks.first() {
            let more = if banks.len() > 1 { format!(", and {} more like it", banks.len() - 1) } else { String::new() };
            notes.push(format!("The ground ends in a straight bank {} long and {} tall at {}{more}, so it looks cut out or pasted in. Ease it into its surroundings with blend{{...}}, or cover it with a wall or rocks if it is meant.{}", b.long, b.tall, b.at, if sculpted { " In land:each, a hard condition such as `if x>10 then h=34 end` cuts like this; fade the change over 10 or more blocks instead. A moat or canal needs a bent course and uneven banks: see banks{}." } else { "" }));
        }
    }
    let mut cuts = std::mem::take(&mut c.cuts);
    cuts.extend(cuts::find(reg, world, &after, false));
    tick("cuts");
    let mut seen = FxHashSet::default();
    cuts.retain(|c| after.get(c.at) == c.new && seen.insert(c.at));
    cuts.sort_by_key(|c| (c.at.y, c.at.z, c.at.x));
    let locks = c.guards.iter().map(|g| (g.name.clone(), g.above)).collect();
    // Grass and flowers go when something takes the ground from under them, as in the game.
    let green = c.grown.take();
    let mut dead = vec![];
    for was in [Some(world), green.as_ref()].into_iter().flatten() {
        let keys: Vec<IVec3> = after.changed_sections(was).into_iter().flat_map(|k| [k, k + IVec3::Y]).collect::<FxHashSet<_>>().into_iter().collect();
        dead.extend(keys.par_iter().filter_map(|k| Some((*k, was.section(*k)?, after.section(*k)?))).flat_map_iter(|(k, a, b)| {
            let after = &after;
            (0..4096).filter(move |&i| a.get(i) == b.get(i) && reg.block(a.get(i)).is("VegetationBlock")).map(move |i| k * SIZE + aib_core::world::local_pos(i)).filter(move |p| after.get(*p - IVec3::Y) != was.get(*p - IVec3::Y) && crate::loose::trouble(reg, after, *p).is_some())
        }).collect::<Vec<_>>());
    }
    for p in dead {
        after.set(p, StateId::AIR);
        if after.get(p + IVec3::Y) != StateId::AIR && reg.get(after.get(p + IVec3::Y), "half") == Some("upper") {
            after.set(p + IVec3::Y, StateId::AIR);
        }
    }
    let settled = model::settle_world(reg, &mut after);
    let connected = if auto_connect { connect::resolve(reg, world, &mut after, &c.pins) + connect::soak(reg, world, &mut after, &c.dry) } else { 0 };
    tick("connect");
    let [added, removed, barriers, shulkers, ghosts] = c.extra;
    Ok(Outcome { brought: std::mem::take(&mut c.brought), locks, notes, cuts, settled, added, removed, barriers, shulkers, ghosts, world: after, output: std::mem::take(&mut c.output), placed: c.placed, connected, bounds: c.bounds })
}

/// Runs a script that makes a model, returning its parts and anything it printed.
pub fn bench(reg: &Arc<Registry>, kit: &str, functions: &Functions, heads: &BTreeSet<String>, code: &str, limit: Duration) -> Result<(Vec<Part>, String)> {
    let ctx = Rc::new(RefCell::new(Ctx { bench: Some(Bench::default()), heads: heads.clone(), ..Ctx::new(reg) }));
    execute(&ctx, kit, functions, code, limit)?;
    let mut c = ctx.borrow_mut();
    if c.placed > 0 || c.extra[0] > 0 {
        anyhow::bail!("a model is made of part{{}}, beam{{}}, tube{{}} and ring{{}}, in pixels. Blocks and other entities belong in the build tool.");
    }
    let parts = c.bench.take().unwrap().parts;
    if parts.is_empty() {
        anyhow::bail!("the script made no parts");
    }
    Ok((parts, std::mem::take(&mut c.output)))
}

impl Ctx {
    fn new(reg: &Arc<Registry>) -> Ctx {
        Ctx {
            reg: reg.clone(),
            world: World::default(),
            heads: BTreeSet::new(),
            skins: Default::default(),
            packs: PathBuf::new(),
            assets: HashMap::new(),
            brought: Heads::new(),
            limits: Limits::default(),
            models: BTreeMap::new(),
            bench: None,
            frames: vec![Frame { origin: IVec3::ZERO, turn: Turn::default() }],
            output: String::new(),
            placed: 0,
            bounds: None,
            extra: [0; 5],
            pins: FxHashSet::default(),
            pinning: false,
            dry: FxHashSet::default(),
            drying: false,
            guards: vec![],
            free: 0,
            spin: None,
            tall: None,
            masks: HashMap::new(),
            swapped: vec![],
            grown: None,
            objects: (0, 0),
            cuts: vec![],
        }
    }
}

/// Stairs, slabs and the like that a replaced block's name does not cover.
fn leftovers(reg: &Registry, world: &World, swapped: &[(String, IVec3, IVec3)]) -> Option<String> {
    const KINDS: [&str; 9] = ["stairs", "slab", "wall", "fence", "fence_gate", "carpet", "trapdoor", "button", "pressure_plate"];
    let mut found: BTreeMap<&str, FxHashSet<IVec3>> = BTreeMap::new();
    for (name, lo, hi) in swapped {
        let base = name.strip_suffix("_planks").or_else(|| name.strip_suffix("_block")).or_else(|| name.strip_suffix('s').filter(|n| n.ends_with("brick") || n.ends_with("tile"))).unwrap_or(name);
        // Wool makes carpets, which are named after the dye alone.
        let bases = [Some(base), name.strip_suffix("_wool")];
        let kin: Vec<_> = reg.blocks.iter().filter(|b| b.short() != name && bases.iter().flatten().any(|n| b.short().strip_prefix(n).and_then(|r| r.strip_prefix('_')).is_some_and(|k| KINDS.contains(&k)))).collect();
        for (key, sec) in world.sections().filter(|(k, _)| k.cmpge(section_of(*lo)).all() && k.cmple(section_of(*hi)).all()) {
            for p in iter_box((*lo).max(key * SIZE), (*hi).min(key * SIZE + SIZE - 1)) {
                let s = sec.get(local_index(p));
                if let Some(b) = kin.iter().find(|b| s != StateId::AIR && (b.first..b.first + b.count).contains(&s.0)) {
                    found.entry(b.short()).or_default().insert(p);
                }
            }
        }
    }
    let list: Vec<String> = found.iter().map(|(n, at)| format!("{} {n}", at.len())).collect();
    let (first, _) = found.iter().next()?;
    let p = found[first].iter().min_by_key(|p| (p.y, p.z, p.x)).unwrap();
    Some(format!("replace matches exact names, so it left {}, such as the one at ({}, {}, {}). Name them too, or use a pattern such as \"{}*\".", list.join(" and "), p.x, p.y, p.z, swapped[0].0))
}

fn execute(ctx: &Shared, kit: &str, functions: &Functions, code: &str, limit: Duration) -> Result<()> {
    let _known = crate::heads::allow(ctx.borrow().heads.clone());
    let lua = Lua::new();
    lua.set_memory_limit(1 << 30).ok();
    api(&lua, ctx).map_err(|e| anyhow::anyhow!("{e}"))?;
    let fixed = lua.globals().pairs::<Value, Value>().filter_map(|p| p.ok()?.0.as_string()?.to_str().ok().map(|s| s.to_string())).collect();
    lua.load(kit).set_name("=kit").exec().map_err(|e| anyhow::anyhow!("kit.luau has a mistake: {}", clean(&e.to_string())))?;
    let known: Vec<String> = lua.globals().pairs::<Value, Value>().filter_map(|p| { let (k, v) = p.ok()?; v.is_function().then(|| k.as_string()?.to_str().ok().map(|s| s.to_string()))? }).collect();
    let start = Instant::now();
    lua.set_interrupt(move |_| if start.elapsed() > limit { Err(mlua::Error::runtime(format!("stopped after {} seconds; use fill and shapes instead of looping over single blocks", limit.as_secs()))) } else { Ok(VmState::Continue) });
    library::load(&lua, functions, &fixed, |f| {
        let c = ctx.clone();
        lua.create_function(move |_, args: MultiValue| object(&c, || f.call(args)))
    })?;
    lua.sandbox(true).map_err(|e| anyhow::anyhow!("{e}"))?;
    if let Err(e) = lua.load(code).set_name("=script").exec() {
        let output = std::mem::take(&mut ctx.borrow_mut().output);
        let mut msg = clean(&e.to_string());
        let line = msg.split_once("script:").or_else(|| msg.split_once("line ")).and_then(|(_, r)| r.split(|c: char| !c.is_ascii_digit()).next()?.parse::<usize>().ok());
        if let Some(l) = line.and_then(|n| code.lines().nth(n.checked_sub(1)?)) {
            let l: String = l.trim().chars().take(200).collect();
            msg += &format!("\nThat line: {l}");
        }
        // A local such as `rock` hides the function of that name, and the error does not say so.
        let hidden: Vec<&String> = known.iter().filter(|n| code.lines().any(|l| l.split(';').flat_map(|l| l.split("local ").skip(1)).any(|d| !d.starts_with("function") && d.split('=').next().unwrap_or("").split(',').any(|v| v.trim() == n.as_str())))).collect();
        if msg.contains("attempt to call") && !hidden.is_empty() {
            msg += &format!("\nThe script has variables named {}, which hide the built-in functions of the same name. Rename them.", hidden.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "));
        }
        anyhow::bail!("{msg}{}", if output.is_empty() { String::new() } else { format!("\n\nPrinted before the error:\n{output}") });
    }
    Ok(())
}

/// Keeps the message and script line numbers, without the interpreter's internals.
pub(crate) fn clean(e: &str) -> String {
    let e = e.replace("runtime error: ", "").replace("syntax error: ", "");
    let (msg, trace) = e.split_once("\nstack traceback:").unwrap_or((&e, ""));
    let msg = msg.trim();
    if msg.contains("script:") {
        return msg.to_string();
    }
    let line = trace.lines().find_map(|l| l.trim().strip_prefix("script:").or_else(|| l.split_once("script:").map(|s| s.1))).and_then(|l| l.split(|c: char| !c.is_ascii_digit()).next());
    line.map_or(msg.to_string(), |l| format!("line {l}: {msg}"))
}

/// Something to stand or build on, rather than a plant, a tree or water.
pub(crate) fn firm(reg: &Registry, s: StateId) -> bool {
    let b = reg.block(s);
    let n = b.short();
    reg.info(s).blocks_motion
        && !b.is("LeavesBlock")
        && !["_log", "_wood", "_stem", "_hyphae", "_mushroom_block"].iter().any(|e| n.ends_with(e))
        && !matches!(n, "barrier" | "bamboo" | "cactus" | "mangrove_roots" | "bee_nest" | "melon" | "pumpkin" | "cocoa")
}

/// Runs something that places one object, and notes what it was placed through.
fn object(ctx: &Shared, f: impl FnOnce() -> mlua::Result<MultiValue>) -> mlua::Result<MultiValue> {
    let was = {
        let mut c = ctx.borrow_mut();
        let watch = c.bench.is_none() && c.free == 0 && c.objects.0 < 2 && c.objects.1 < 600;
        c.objects.0 += 1;
        c.objects.1 += usize::from(watch);
        watch.then(|| c.world.clone())
    };
    let r = f();
    let mut c = ctx.borrow_mut();
    c.objects.0 -= 1;
    if let Some(was) = was.filter(|_| r.is_ok() && c.cuts.len() < 2000) {
        let found = cuts::find(&c.reg, &was, &c.world, true);
        c.cuts.extend(found);
    }
    r
}

/// Copies what changed between two grids into the turned one, block by block.
fn turn_blocks(made: &World, synced: &World, turned: &mut World, m: DMat3) -> mlua::Result<()> {
    let keys = made.changed_sections(synced);
    let Some((lo, hi)) = keys.iter().map(|k| (*k, *k)).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))).map(|(a, b)| (a * SIZE, b * SIZE + SIZE - 1)) else { return Ok(()) };
    let back = m.transpose();
    let near = |v: DVec3| (v + 0.5).floor().as_ivec3();
    let ends: Vec<DVec3> = [lo.x, hi.x].into_iter().flat_map(|x| [lo.z, hi.z].map(|z| m * DVec3::new(x as f64, 0.0, z as f64))).collect();
    let a = near(ends.iter().copied().reduce(DVec3::min).unwrap()) - IVec3::new(1, 0, 1);
    let b = near(ends.iter().copied().reduce(DVec3::max).unwrap()) + IVec3::new(1, 0, 1);
    let size = (b - a + 1).as_i64vec3();
    if size.x * size.z * (hi.y - lo.y + 1) as i64 > 60_000_000 {
        return Err(mlua::Error::runtime("that is too large to turn by an angle that is not a multiple of 90"));
    }
    let changed = |q: IVec3| made.get(q) != synced.get(q);
    // Look up each target column, so nothing has holes.
    let mut stamp: Vec<(IVec3, IVec3)> = vec![];
    let mut taken: FxHashMap<(i32, i32), IVec3> = FxHashMap::default();
    let mut used: FxHashSet<(i32, i32)> = FxHashSet::default();
    for t in iter_box(a.with_y(0), b.with_y(0)) {
        let q = near(back * t.as_dvec3());
        if q.x >= lo.x && q.x <= hi.x && q.z >= lo.z && q.z <= hi.z {
            taken.insert((t.x, t.z), q);
            used.insert((q.x, q.z));
            stamp.extend((lo.y..=hi.y).map(|y| IVec3::new(q.x, y, q.z)).filter(|q| changed(*q)).map(|q| (IVec3::new(t.x, q.y, t.z), q)));
        }
    }
    let mut count: FxHashMap<StateId, u32> = FxHashMap::default();
    for (_, sec) in made.sections() {
        (0..4096).map(|i| sec.get(i)).filter(|s| *s != StateId::AIR).for_each(|s| *count.entry(s).or_default() += 1);
    }
    // Columns that were missed may hold an eye, a post or a tip. Those matter more than what is around them.
    for q in iter_box(lo.with_y(0), hi.with_y(0)).filter(|q| !used.contains(&(q.x, q.z))) {
        let t = near(m * q.as_dvec3());
        let there = taken.get(&(t.x, t.z));
        for y in lo.y..=hi.y {
            let q = IVec3::new(q.x, y, q.z);
            let s = made.get(q);
            if s == StateId::AIR || !changed(q) {
                continue;
            }
            let other = there.map_or(StateId::AIR, |o| made.get(IVec3::new(o.x, y, o.z)));
            let beside = [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z].iter().filter(|d| made.get(q + **d) != StateId::AIR).count();
            if if other == StateId::AIR { beside < 2 } else { count[&s] < count[&other] } {
                stamp.push((IVec3::new(t.x, y, t.z), q));
            }
        }
    }
    let piece = turned.piece;
    for (t, q) in stamp {
        turned.piece = made.section(section_of(q)).map_or(piece, |s| s.piece(local_index(q)));
        turned.set(t, made.get(q));
        if let Some(v) = made.block_entity(q) {
            turned.set_block_entity(t, Some((**v).clone()));
        }
    }
    turned.piece = piece;
    Ok(())
}

/// Runs `f` on an empty grid, then turns what it placed by any angle and adds it to the build.
fn free_turn(ctx: &Shared, o: IVec3, turn: Turn, degrees: f64, f: &Function) -> mlua::Result<MultiValue> {
    let (world, frames, bounds, placed, pins, dry, tall, spin) = {
        let mut c = ctx.borrow_mut();
        if c.bench.is_some() {
            return Err(mlua::Error::runtime("at places blocks; in a model use group{rotate=...}"));
        }
        if c.free > 3 {
            return Err(mlua::Error::runtime("at is nested too deeply"));
        }
        c.free += 1;
        let blank = c.world.blank();
        let outer = c.frame().turn;
        let col = |v: IVec3| outer.pos(v).as_dvec3();
        let (sin, cos) = degrees.to_radians().sin_cos();
        let spin = DMat3::from_cols(DVec3::new(cos, 0.0, sin), DVec3::Y, DVec3::new(-sin, 0.0, cos));
        let flip = DMat3::from_diagonal(DVec3::new(if turn.mirror { -1.0 } else { 1.0 }, 1.0, 1.0));
        let m = DMat3::from_cols(col(IVec3::X), col(IVec3::Y), col(IVec3::Z)) * spin * flip;
        let spin = c.spin.replace(Spin { m, turned: blank.clone(), synced: blank.clone() });
        let frame = vec![Frame { origin: IVec3::ZERO, turn: Turn::default() }];
        (std::mem::replace(&mut c.world, blank), std::mem::replace(&mut c.frames, frame), c.bounds.take(), c.placed, std::mem::take(&mut c.pins), std::mem::take(&mut c.dry), c.tall.take(), spin)
    };
    let r = f.call::<MultiValue>(());
    let mut c = ctx.borrow_mut();
    let synced = c.sync_spin();
    let made = std::mem::replace(&mut c.world, world);
    let turned = std::mem::replace(&mut c.spin, spin).unwrap().turned;
    c.free -= 1;
    (c.frames, c.bounds, c.placed, c.pins, c.dry, c.tall) = (frames, bounds, placed, pins, dry, tall);
    (c.pinning, c.drying) = (false, false);
    let r = r?;
    synced?;
    if made.entities().next().is_some() {
        return Err(mlua::Error::runtime("entities cannot go inside a turn that is not a multiple of 90. Place them outside at(); place_model takes any angle itself"));
    }
    let outer = c.frame().turn;
    let base = c.to_world(o);
    let reg = c.reg.clone();
    let whole = outer.after(turn);
    // Signs, banners and heads turn in finer steps.
    let quarter = (degrees / 90.0).round() * 90.0;
    let fine = ((degrees - quarter) / 22.5).round() as i32 * if outer.mirror { -1 } else { 1 };
    let names: Vec<String> = turned.piece_names().map(String::from).collect();
    let ids: Vec<u8> = names.iter().map(|n| c.world.add_piece(n).unwrap_or(0)).collect();
    let piece = c.world.piece;
    let mut keys: Vec<IVec3> = turned.sections().map(|(k, _)| k).collect();
    keys.sort_by_key(|k| (k.y, k.z, k.x));
    for q in keys.into_iter().flat_map(|k| (0..4096).map(move |i| k * SIZE + aib_core::world::local_pos(i))) {
        if turned.get(q) == StateId::AIR {
            continue;
        }
        let t = q + base;
        let mut s = whole.state(&reg, turned.get(q));
        let old = c.world.get(t);
        if reg.block(s).is("LeavesBlock") && old != StateId::AIR && !reg.info(old).replaceable {
            continue;
        }
        if let Some(v) = reg.get(s, "rotation").and_then(|v| v.parse::<i32>().ok()) {
            s = reg.with(s, "rotation", &(v + fine).rem_euclid(16).to_string()).unwrap_or(s);
        }
        c.world.piece = turned.section(section_of(q)).map_or(piece, |sec| ids[sec.piece(local_index(q)) as usize]);
        c.world.set(t, s);
        c.pin(t);
        if let Some(v) = turned.block_entity(q) {
            c.world.set_block_entity(t, Some((**v).clone()));
        }
        c.touch(t, t, 1);
    }
    c.world.piece = piece;
    Ok(r)
}

fn no_bench() -> mlua::Error {
    mlua::Error::runtime("part and group make models; use them in the model tool, then place_model here")
}

fn api(lua: &Lua, ctx: &Shared) -> mlua::Result<()> {
    let g = lua.globals();
    macro_rules! def {
        ($t:expr, $name:literal, $c:ident, $f:expr) => {{
            let $c = ctx.clone();
            $t.set($name, lua.create_function($f)?)?;
        }};
    }

    def!(g, "print", c, move |_, args: MultiValue| {
        let line: Vec<String> = args.iter().map(|v| v.to_string()).collect::<mlua::Result<_>>()?;
        let mut c = c.borrow_mut();
        if c.output.len() < 8000 {
            c.output += &(line.join(" ") + "\n");
        }
        Ok(())
    });
    def!(g, "set", c, move |_, (x, y, z, b, o): (f64, f64, f64, Value, Option<Table>)| {
        let p = IVec3::new(whole(x), whole(y), whole(z));
        let at = c.borrow().to_world(p);
        let s = fixed(&c, &b)?.pick(at);
        let nbt = match &o {
            Some(o) => {
                let c = c.borrow();
                data::from_options(&c.reg, s, o)?
            }
            None => None,
        };
        c.borrow_mut().set(p, s, nbt);
        Ok(())
    });
    // Leaves what is there alone. A quicker `only="air"` for single blocks.
    def!(g, "set_air", c, move |_, (x, y, z, b): (f64, f64, f64, Value)| {
        let p = IVec3::new(whole(x), whole(y), whole(z));
        let at = c.borrow().to_world(p);
        if c.borrow().world.get(at) == StateId::AIR {
            let s = fixed(&c, &b)?.pick(at);
            c.borrow_mut().set(p, s, None);
        }
        Ok(())
    });
    def!(g, "exists", c, move |_, name: String| {
        // Ready-made parts ask this, so they never reach for blocks the project rules out.
        let c = c.borrow();
        Ok(c.reg.parse_state(&name).is_ok_and(|s| c.limits.against(&c.reg, s).is_none()))
    });
    def!(g, "get", c, move |_, (x, y, z, full): (f64, f64, f64, Option<bool>)| {
        let c = c.borrow();
        let s = c.world.get(c.to_world(IVec3::new(whole(x), whole(y), whole(z))));
        // Undo the current turn, so the answer is in the script's own directions.
        let t = c.frame().turn;
        let back = Turn { mirror: t.mirror, quarters: if t.mirror { t.quarters } else { (4 - t.quarters) % 4 } };
        let s = back.state(&c.reg, s);
        Ok(if full == Some(true) { c.reg.format_state(s) } else { c.reg.format_short(s) })
    });
    type Six = (f64, f64, f64, f64, f64, f64, Value, Option<Table>);
    def!(g, "fill", c, move |_, (a, b, d, e, f, h, block, o): Six| {
        let (lo, hi) = cube([a, b, d, e, f, h]);
        let plain = matches!(brush(&c, &block)?, Brush::Fixed(Palette::One(_))) && o.is_none() && !c.borrow().pins_matter();
        if !plain {
            return place(&c, block_box(lo, hi), &block, o);
        }
        // Whole sections of one block are filled at once.
        let s = fixed(&c, &block)?.single().unwrap();
        let mut c = c.borrow_mut();
        let (p, q, s) = (c.to_world(lo), c.to_world(hi), c.frame().turn.state(&c.reg, s));
        let (lo, hi) = (p.min(q), p.max(q));
        let n = (hi - lo + 1).as_i64vec3();
        if n.x * n.y * n.z > MAX_VOLUME {
            return Err(mlua::Error::runtime("that box is too large for one call"));
        }
        c.world.fill(lo, hi, s);
        c.touch(lo, hi, (n.x * n.y * n.z) as u64);
        Ok((n.x * n.y * n.z) as u64)
    });
    def!(g, "walls", c, move |_, (a, b, d, e, f, h, block, o): Six| {
        let (lo, hi) = cube([a, b, d, e, f, h]);
        let outer = block_box(lo, hi);
        if hi.x - lo.x < 2 || hi.z - lo.z < 2 {
            return place(&c, outer, &block, o);
        }
        let inner = block_box(lo + IVec3::new(1, 0, 1), hi - IVec3::new(1, 0, 1));
        place(&c, Arc::new(Shape::Subtract(outer, inner, 0.0)), &block, o)
    });
    def!(g, "hollow", c, move |_, (a, b, d, e, f, h, block, o): Six| {
        let (lo, hi) = cube([a, b, d, e, f, h]);
        let outer = block_box(lo, hi);
        if (hi - lo).min_element() < 2 {
            return place(&c, outer, &block, o);
        }
        place(&c, Arc::new(Shape::Subtract(outer, block_box(lo + 1, hi - 1), 0.0)), &block, o)
    });
    def!(g, "replace", c, move |_, (a, b, d, e, f, h, from, to): (f64, f64, f64, f64, f64, f64, String, Value)| {
        let (lo, hi) = cube([a, b, d, e, f, h]);
        // Same kind of block keeps its direction: replacing oak stairs with stone stairs leaves them facing the same way.
        let reg = c.borrow().reg.clone();
        let m = Mask::parse(&reg, &from).map_err(err)?;
        let to = fixed(&c, &to)?;
        let mut c = c.borrow_mut();
        let (p, q) = (c.to_world(lo), c.to_world(hi));
        let (lo, hi) = (p.min(q), p.max(q));
        // A mix is usually weathering, where the rest is meant to stay.
        if to.single().is_some() && c.free == 0 && !from.contains('!') && c.swapped.len() < 100 {
            c.swapped.extend(from.split(',').map(|n| n.trim().trim_start_matches("minecraft:")).filter(|n| !n.contains(['*', '#', '[']) && reg.find(n).is_some()).map(|n| (n.to_string(), lo, hi)));
        }
        let mut n = 0;
        let keys: Vec<IVec3> = c.world.sections().map(|(k, _)| k).filter(|k| k.cmpge(section_of(lo)).all() && k.cmple(section_of(hi)).all()).collect();
        for key in keys {
            for p in iter_box(lo.max(key * SIZE), hi.min(key * SIZE + SIZE - 1)) {
                let old = c.world.get(p);
                if !m.has(old) {
                    continue;
                }
                let mut s = to.pick(p);
                if reg.block(s).default == s {
                    for prop in &reg.block(old).props {
                        s = reg.with(s, &prop.name, reg.get(old, &prop.name).unwrap()).unwrap_or(s);
                    }
                }
                // Swapping a material does not move blocks to another piece.
                let piece = c.world.piece;
                c.world.piece = c.world.section(key).map_or(0, |sec| sec.piece(local_index(p)));
                c.world.set(p, s);
                c.world.piece = piece;
                c.pin(p);
                c.touch(p, p, 1);
                n += 1;
            }
        }
        Ok(n)
    });
    def!(g, "place", c, move |_, (s, b, o): (UserDataRef<LuaShape>, Value, Option<Table>)| place(&c, s.0.clone(), &b, o));
    def!(g, "line", c, move |_, (a, b, block, r, o): (Value, Value, Value, Option<f32>, Option<Table>)| {
        let (a, b, r) = (point(&a)?, point(&b)?, r.unwrap_or(0.0));
        if r > 0.0 {
            return place(&c, Arc::new(Shape::Path(vec![(a, r), (b, r)])), &block, o);
        }
        // One block per step along the longest side, so thin slanted lines have no holes.
        let steps = (b - a).abs().max_element().ceil().clamp(1.0, 100_000.0) as i32;
        let mut cells: Vec<IVec3> = (0..=steps).map(|i| (a.lerp(b, i as f32 / steps as f32) + 0.5).floor().as_ivec3()).collect();
        cells.dedup();
        let mut n = 0;
        for p in cells {
            n += place(&c, block_box(p, p), &block, o.clone())?;
        }
        Ok(n)
    });
    // Behind asset() in the kit, which moves and turns it first.
    def!(g, "place_asset", c, move |_, (id, swap): (String, Option<Table>)| {
        let mut swaps = vec![];
        for p in swap.iter().flat_map(|t| t.pairs::<String, String>()) {
            swaps.push(p?);
        }
        // The longest names first, so a particular block wins over its family.
        swaps.sort_by_key(|(a, _)| (std::cmp::Reverse(a.len()), a.clone()));
        c.borrow_mut().place_asset(&id, &swaps)
    });
    // Degrees that make an asset's front look some way.
    def!(g, "asset_turn", c, move |_, (id, facing): (String, String)| {
        let a = c.borrow_mut().asset(&id)?;
        let yaw = |n: &str| aib_core::Dir::from_name(n).filter(|d| d.offset().y == 0).map(|d| aib_core::entity::yaw(d) as f64).ok_or_else(|| mlua::Error::runtime(format!("\"{n}\" is not a side; use north, south, east or west")));
        Ok((yaw(&facing)? - yaw(&a.0.facing)?).rem_euclid(360.0))
    });
    def!(g, "palette", c, move |lua, id: String| {
        let a = c.borrow_mut().asset(&id)?;
        let code = pack::palette(&a.1).ok_or_else(|| mlua::Error::runtime(format!("\"{id}\" is a {}, not a palette", a.0.kind.name())))?;
        lua.load(format!("return {code}")).set_name("=palette").eval::<Value>()
    });
    def!(g, "at", c, move |_, args: Variadic<Value>| {
        let num = |i: usize| args.get(i).and_then(number).ok_or_else(|| mlua::Error::runtime("use at(x, y, z, [{rotate=90, mirror=true}], function() ... end)"));
        let o = IVec3::new(whole(num(0)?), whole(num(1)?), whole(num(2)?));
        let mut turn = Turn::default();
        let mut odd = None;
        let mut f = None;
        for v in args.iter().skip(3) {
            match v {
                Value::Table(t) => {
                    let r = t.get::<Option<f64>>("rotate")?.unwrap_or(0.0);
                    if !r.is_finite() {
                        return Err(mlua::Error::runtime("rotate must be a number of degrees"));
                    }
                    odd = (r % 90.0 != 0.0).then_some(r);
                    turn = Turn { mirror: t.get::<Option<bool>>("mirror")?.unwrap_or(false), quarters: (r / 90.0).round().rem_euclid(4.0) as u8 };
                }
                Value::Function(g) => f = Some(g.clone()),
                _ => {}
            }
        }
        let f = f.ok_or_else(|| mlua::Error::runtime("at needs a function to run"))?;
        object(&c, || {
        if let Some(degrees) = odd {
            return free_turn(&c, o, turn, degrees, &f);
        }
        {
            let mut c = c.borrow_mut();
            let frame = Frame { origin: c.to_world(o), turn: c.frame().turn.after(turn) };
            if c.frames.len() > 64 {
                return Err(mlua::Error::runtime("at is nested too deeply"));
            }
            c.frames.push(frame);
        }
        let r = f.call::<MultiValue>(());
        c.borrow_mut().frames.pop();
        r
        })
    });
    def!(g, "ground", c, move |_, (x, z, o): (f64, f64, Option<Table>)| {
        let only = mask(&c, &o)?;
        let from = o.map(|o| o.get::<Option<f64>>("from")).transpose()?.flatten();
        let mut c = c.borrow_mut();
        if c.free > 0 {
            return Err(mlua::Error::runtime("ground cannot see the build inside a turn that is not a multiple of 90; call it before at()"));
        }
        if c.tall.is_none() {
            c.tall = c.world.sections().map(|(k, _)| (k.y * SIZE, k.y * SIZE + SIZE - 1)).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
        }
        let Some((low, high)) = c.tall else { return Ok((None, None)) };
        let p = c.to_world(IVec3::new(whole(x), 0, whole(z)));
        let top = from.map_or(high, |y| (p.y + whole(y)).min(high));
        for y in (low..=top).rev() {
            let s = c.world.get(IVec3::new(p.x, y, p.z));
            if s != StateId::AIR && only.as_ref().map_or_else(|| firm(&c.reg, s), |m| m.has(s)) {
                return Ok((Some(y - p.y), Some(c.reg.block(s).short().to_string())));
            }
        }
        Ok((None, None))
    });
    // Columns in which a piece has blocks between two heights.
    def!(g, "columns_of", c, move |_, (name, low, high): (String, i32, i32)| {
        let mut c = c.borrow_mut();
        if c.free > 0 || c.frame().turn != Turn::default() || c.frame().origin != IVec3::ZERO {
            return Err(mlua::Error::runtime("use this outside at()"));
        }
        let c = &mut *c;
        let id = c.world.find_piece(&name).ok_or_else(|| mlua::Error::runtime(format!("there is no piece \"{name}\"")))?;
        let mut out: Vec<(i32, i32)> = c.world.sections().filter(|(k, _)| k.y * SIZE <= high && k.y * SIZE + 15 >= low).flat_map(|(k, s)| {
            (0..4096).filter(move |&i| s.get(i) != StateId::AIR && s.piece(i) == id).map(move |i| k * SIZE + aib_core::world::local_pos(i))
        }).filter(|p| p.y >= low && p.y <= high).map(|p| (p.x, p.z)).collect();
        out.sort_unstable();
        out.dedup();
        Ok(out.into_iter().flat_map(|(x, z)| [x, z]).collect::<Vec<i32>>())
    });
    def!(g, "tidy", c, move |_, t: Table| {
        let only = mask(&c, &Some(t.clone()))?;
        let passes = opt(&t, "passes", 3u32)?.clamp(1, 8);
        let mut c = c.borrow_mut();
        let c = &mut *c;
        let piece = t.get::<Option<String>>("piece")?.map(|n| c.world.find_piece(&n).ok_or_else(|| mlua::Error::runtime(format!("there is no piece \"{n}\"")))).transpose()?;
        let area = if t.contains_key("x1")? {
            let v = |k: &str| t.get::<f64>(k);
            let (a, b) = cube([v("x1")?, v("y1")?, v("z1")?, v("x2")?, v("y2")?, v("z2")?]);
            let (a, b) = (c.to_world(a), c.to_world(b));
            Some((a.min(b), a.max(b)))
        } else {
            None
        };
        if piece.is_none() && area.is_none() {
            return Err(mlua::Error::runtime("tidy needs piece=\"name\", or x1,y1,z1,x2,y2,z2"));
        }
        let (n, lo, hi) = crate::tidy::tidy(&c.reg, &mut c.world, piece, area, only.as_deref(), passes);
        c.touch(lo, hi, n);
        Ok(n)
    });
    def!(g, "settle_water", c, move |_, ()| {
        let mut c = c.borrow_mut();
        let c = &mut *c;
        let piece = c.world.piece;
        let done = crate::pockets::fill(&c.reg, &mut c.world);
        c.world.piece = piece;
        if let Some(first) = done.first() {
            let (lo, hi) = done.iter().fold((*first, *first), |(a, b), p| (a.min(*p), b.max(*p)));
            c.touch(lo, hi, done.len() as u64);
        }
        Ok(done.len())
    });
    def!(g, "settle_ground", c, move |_, ()| {
        let mut c = c.borrow_mut();
        let c = &mut *c;
        let piece = c.world.piece;
        let done = crate::slots::fill(&c.reg, &mut c.world);
        c.world.piece = piece;
        if let Some(first) = done.first() {
            let (lo, hi) = done.iter().fold((*first, *first), |(a, b), p| (a.min(*p), b.max(*p)));
            c.touch(lo, hi, done.len() as u64);
        }
        Ok(done.len())
    });
    // Takes a piece away, or puts it somewhere else with everything in it.
    let shift = |c: &mut Ctx, name: &str, by: Option<IVec3>| -> mlua::Result<usize> {
        if c.free > 0 || c.frame().turn != Turn::default() || c.frame().origin != IVec3::ZERO {
            return Err(mlua::Error::runtime("use this outside at()"));
        }
        let id = c.world.find_piece(name).ok_or_else(|| mlua::Error::runtime(format!("there is no piece \"{name}\"")))?;
        let mut blocks = vec![];
        for (k, s) in c.world.sections() {
            blocks.extend((0..4096).filter(|&i| s.get(i) != StateId::AIR && s.piece(i) == id).map(|i| (k * SIZE + aib_core::world::local_pos(i), s.get(i), s.block_entities.get(&(i as u16)).cloned())));
        }
        let entities: Vec<_> = c.world.entities().filter(|e| e.piece == id).cloned().collect();
        c.world = c.world.without(|p| p == id);
        let cells = || blocks.iter().map(|b| b.0).chain(entities.iter().map(|e| e.cell()));
        let Some((lo, hi)) = cells().fold(None, |a: Option<(IVec3, IVec3)>, p| Some(a.map_or((p, p), |(l, h)| (l.min(p), h.max(p))))) else { return Ok(0) };
        c.touch(lo, hi, blocks.len() as _);
        if let Some(by) = by {
            c.touch(lo + by, hi + by, 0);
            let was = std::mem::replace(&mut c.world.piece, id);
            for (p, s, data) in &blocks {
                c.world.set(*p + by, *s);
                if let Some(d) = data {
                    c.world.set_block_entity(*p + by, Some((**d).clone()));
                }
            }
            for e in &entities {
                let mut e = (**e).clone();
                entities::shift(&mut e, by);
                c.world.add_entity(e);
            }
            c.world.piece = was;
        }
        Ok(blocks.len())
    };
    def!(g, "clear_piece", c, move |_, name: String| {
        // Often the first line of a script that may run again, so there may be nothing yet.
        let mut c = c.borrow_mut();
        if c.world.find_piece(&name).is_none() { Ok(0) } else { shift(&mut c, &name, None) }
    });
    def!(g, "move_piece", c, move |_, (name, x, y, z): (String, f64, f64, f64)| shift(&mut c.borrow_mut(), &name, Some(IVec3::new(whole(x), whole(y), whole(z)))));
    def!(g, "lock", c, move |_, (name, o): (String, Option<Table>)| {
        let above = o.map(|o| o.get::<Option<i32>>("above")).transpose()?.flatten().unwrap_or(0).clamp(0, 64);
        let mut c = c.borrow_mut();
        if c.free > 0 {
            return Err(mlua::Error::runtime("call lock outside at()"));
        }
        let Some(name) = c.world.find_piece(&name).and_then(|i| c.world.piece_names().nth(i as usize)).map(String::from) else {
            return Err(mlua::Error::runtime(format!("there is no piece \"{name}\". Put blocks in one with piece() or to_piece(), then lock it")));
        };
        let was = c.world.clone();
        c.guards.retain(|g| g.name != name);
        c.guards.push(Guard { name, above, was });
        Ok(())
    });
    def!(g, "unlock", c, move |_, name: String| {
        c.borrow_mut().guards.retain(|g| !g.name.eq_ignore_ascii_case(name.trim()));
        Ok(())
    });
    let whole3 = |x, y, z| IVec3::new(whole(x), whole(y), whole(z));
    def!(g, "cushion", c, move |_, (x, y, z, color, facing): (f64, f64, f64, String, Value)| {
        let mut c = c.borrow_mut();
        let e = entities::cushion(c.spot(), DVec3::new(x, y, z), &color, &facing)?;
        c.add(e)
    });
    def!(g, "painting", c, move |_, (x, y, z, facing, name): (f64, f64, f64, String, String)| {
        let mut c = c.borrow_mut();
        let e = entities::painting(c.spot(), whole3(x, y, z), &facing, &name)?;
        c.add(e)
    });
    def!(g, "item_frame", c, move |_, (x, y, z, facing, item, o): (f64, f64, f64, String, Option<String>, Option<Table>)| {
        let mut c = c.borrow_mut();
        let e = entities::frame(c.spot(), whole3(x, y, z), &facing, item.as_deref(), o.as_ref())?;
        c.add(e)
    });
    def!(g, "armor_stand", c, move |_, (x, y, z, o): (f64, f64, f64, Option<Table>)| {
        let mut c = c.borrow_mut();
        // Whole numbers mean the middle of that block.
        let mid = |v: f64| if v.fract() == 0.0 { v + 0.5 } else { v };
        let e = entities::armor_stand(c.spot(), DVec3::new(mid(x), y, mid(z)), o.as_ref())?;
        c.add(e)
    });
    def!(g, "display", c, move |_, t: Table| {
        let block = match t.get::<Value>("block")? {
            Value::Nil => None,
            v => Some(fixed(&c, &v)?.pick(whole3(t.get::<Option<f64>>("x")?.unwrap_or(0.0), t.get::<Option<f64>>("y")?.unwrap_or(0.0), t.get::<Option<f64>>("z")?.unwrap_or(0.0)))),
        };
        let mut c = c.borrow_mut();
        let d = entities::display(&c.reg.clone(), c.spot(), &t, block)?;
        if d.solid {
            c.solid(d.outline)?;
        } else if d.entity.kind == "block_display" && d.outline.size.to_array().iter().filter(|v| **v >= 0.75).count() >= 2 {
            c.extra[4] += 1;
        }
        c.add(d.entity)
    });
    def!(g, "part", c, move |_, t: Table| {
        let block = match t.get::<Value>("block")? {
            Value::Nil => None,
            v => {
                let s = fixed(&c, &v)?.pick(IVec3::ZERO);
                Some(c.borrow().reg.format_state(s))
            }
        };
        c.borrow_mut().bench.as_mut().ok_or_else(no_bench)?.part(&t, block)
    });
    def!(g, "group", c, move |_, (t, f): (Table, Function)| {
        c.borrow_mut().bench.as_mut().ok_or_else(no_bench)?.enter(&t)?;
        let r = f.call::<MultiValue>(());
        c.borrow_mut().bench.as_mut().ok_or_else(no_bench)?.groups.pop();
        r
    });
    def!(g, "place_model", c, move |_, (name, x, y, z, o): (String, f64, f64, f64, Option<Table>)| {
        let (rotate, scale) = model::options(o.as_ref())?;
        let mut c = c.borrow_mut();
        let Some(m) = c.models.get(&name).cloned() else {
            let known: Vec<&str> = c.models.keys().map(String::as_str).collect();
            return Err(mlua::Error::runtime(format!("there is no model \"{name}\". {}", if known.is_empty() { "Make it with the model tool first".into() } else { format!("There are: {}", known.join(", ")) })));
        };
        let (entities, boxes) = m.build(&c.reg.clone(), c.spot(), DVec3::new(x, y, z), rotate, scale)?;
        boxes.into_iter().try_for_each(|b| c.solid(b))?;
        entities.into_iter().try_for_each(|e| c.add(e))
    });
    def!(g, "collision", c, move |_, (x, y, z, w, h, d): (f64, f64, f64, f64, f64, f64)| {
        if w.min(h).min(d) <= 0.0 || w.max(h).max(d) > 256.0 {
            return Err(mlua::Error::runtime("collision needs x, y, z, then a width, height and depth above 0"));
        }
        let mut c = c.borrow_mut();
        let (a, s) = (DVec3::new(x, y, z), DVec3::new(w, h, d));
        if let Some(b) = &mut c.bench {
            return b.solid(a, s);
        }
        let b = entities::plain_box(c.spot(), a, a + s);
        c.solid(b)
    });
    def!(g, "remove_entities", c, move |_, (a, b, d, e, f, h, kind): (f64, f64, f64, f64, f64, f64, Option<String>)| {
        let (lo, hi) = cube([a, b, d, e, f, h]);
        let mut c = c.borrow_mut();
        let (p, q) = (c.to_world(lo), c.to_world(hi));
        let (lo, hi) = (p.min(q), p.max(q));
        let displays = matches!(kind.as_deref(), None | Some("display"));
        let n = c.world.remove_entities(lo, hi, |e| match kind.as_deref() {
            None => true,
            Some("display") => e.is_display(),
            Some(k) => e.kind == k,
        });
        // Their collision goes with them.
        if displays && n > 0 {
            let cells: Vec<IVec3> = iter_box(lo, hi).filter(|p| c.reg.block(c.world.get(*p)).short() == "barrier").collect();
            cells.into_iter().for_each(|p| c.world.set(p, StateId::AIR));
        }
        c.extra[1] += n;
        Ok(n)
    });
    def!(g, "piece", c, move |_, (name, f): (String, Option<Function>)| {
        let bad = || mlua::Error::runtime("piece names need 1 to 40 characters, and a build can have up to 255");
        let before = c.borrow().world.piece;
        let new = c.borrow_mut().world.add_piece(&name).ok_or_else(bad)?;
        c.borrow_mut().world.piece = new;
        let Some(f) = f else { return Ok(MultiValue::new()) };
        let r = f.call::<MultiValue>(());
        c.borrow_mut().world.piece = before;
        r
    });
    type Assign = (f64, f64, f64, f64, f64, f64, String, Option<Table>);
    def!(g, "to_piece", c, move |_, (a, b, d, e, f, h, name, o): Assign| {
        let (lo, hi) = cube([a, b, d, e, f, h]);
        let mask = mask(&c, &o)?;
        let mut c = c.borrow_mut();
        let (p, q) = (c.to_world(lo), c.to_world(hi));
        let (lo, hi) = (p.min(q), p.max(q));
        let piece = c.world.add_piece(&name).ok_or_else(|| mlua::Error::runtime("piece names need 1 to 40 characters, and a build can have up to 255"))?;
        let mut n = c.world.assign(lo, hi, piece, |s| mask.as_ref().is_none_or(|m| m.has(s)));
        if mask.is_none() {
            n += c.world.assign_entities(lo, hi, piece);
        }
        Ok(n)
    });
    def!(g, "roof", c, move |_, t: Table| roof(&c, t));
    def!(g, "terrain", c, move |_, t: Table| {
        let n = |k: &str| t.get::<Option<f64>>(k)?.map(whole).ok_or_else(|| mlua::Error::runtime(format!("terrain needs x1, z1, x2 and z2; {k} is missing")));
        let (x1, z1, x2, z2) = (n("x1")?, n("z1")?, n("x2")?, n("z2")?);
        let y = t.get::<Option<f32>>("y")?;
        let may = mask(&c, &Some(t))?;
        let c2 = c.borrow();
        let may = may.unwrap_or_else(|| Rc::new(terrain::natural(&c2.reg)));
        let mut land = Land::new((x1.min(x2), z1.min(z2)), (x1.max(x2), z1.max(z2)), y).map_err(err)?;
        if y.is_none() {
            if c2.free > 0 {
                return Err(mlua::Error::runtime("terrain cannot read the ground inside a turn that is not a multiple of 90"));
            }
            let (turn, origin) = (c2.frame().turn, c2.frame().origin);
            land.read(&c2.reg, &c2.world, &may, &move |p| turn.pos(p) + origin);
            if land.h.iter().all(|h| h.is_nan()) {
                return Err(mlua::Error::runtime("there is no natural ground here to reshape. Give y to start new flat land"));
            }
        }
        Ok(LuaLand { ctx: c.clone(), land, may })
    });
    def!(g, "mix", c, move |_, t: Table| {
        let mut items = vec![];
        for p in t.clone().pairs::<Value, Value>() {
            match p? {
                (Value::String(k), Value::Integer(_) | Value::Number(_)) if matches!(&*k.to_str()?, "scale" | "seed") => {}
                (Value::String(k), Value::Boolean(_)) if &*k.to_str()? == "cells" => {}
                (k @ Value::String(_), v) => items.push((number(&v).unwrap_or(1.0) as f32, fixed(&c, &k)?)),
                (_, v) => items.push((1.0, fixed(&c, &v)?)),
            }
        }
        if items.is_empty() {
            return Err(mlua::Error::runtime("mix needs blocks, such as mix{stone=3, andesite=1}"));
        }
        // Table order is not fixed in Lua, so sort to keep results repeatable.
        items.sort_by_key(|(_, p)| p.pick(IVec3::ZERO));
        Ok(LuaPalette(Palette::Mix { items, scale: t.get::<Option<f32>>("scale")?.unwrap_or(PATCH), cells: t.get::<Option<bool>>("cells")?.unwrap_or(false), seed: t.get::<Option<u32>>("seed")?.unwrap_or(0) }))
    });
    def!(g, "bands", c, move |_, t: Table| {
        let mut items = vec![];
        for v in t.clone().sequence_values::<Table>() {
            let v = v?;
            let thick: f32 = v.get(1)?;
            if !(thick > 0.0) {
                return Err(mlua::Error::runtime("each band needs a thickness above 0"));
            }
            items.push((thick, fixed(&c, &v.get::<Value>(2)?)?));
        }
        if items.is_empty() {
            return Err(mlua::Error::runtime("bands needs layers from the bottom up, such as bands{{4,\"brown_terracotta\"}, {1,\"white_terracotta\"}}"));
        }
        Ok(LuaPalette(Palette::Bands { items, wander: opt(&t, "wander", 1.0)?, seed: opt(&t, "seed", 0)? }))
    });
    def!(g, "biome", c, move |_, (name, t): (String, Option<Table>)| {
        let name = biome::find(&name).map_err(err)?;
        let Some(t) = t else {
            c.borrow_mut().world.set_biome(name);
            return Ok(());
        };
        let a = area(&t, 0.0)?;
        let Some((lo, hi)) = a.bounds() else {
            c.borrow_mut().world.set_biome(name);
            return Ok(());
        };
        if (hi - lo).max_element() > 6000.0 {
            return Err(mlua::Error::runtime("that area is too large; biome(name) on its own covers everything"));
        }
        let mut c = c.borrow_mut();
        let mut at = vec![];
        // Every second block, so turned areas leave no square out.
        for z in (lo.y.floor() as i32..=hi.y.ceil() as i32).step_by(2) {
            for x in (lo.x.floor() as i32..=hi.x.ceil() as i32).step_by(2) {
                if a.depth(Vec2::new(x as f32, z as f32)) > 0.0 {
                    let w = c.to_world(IVec3::new(x, 0, z));
                    at.push((w.x, w.z));
                }
            }
        }
        c.world.set_biome_at(name, at);
        Ok(())
    });
    def!(g, "gradient", c, move |_, t: Table| {
        let items: Vec<Palette> = t.get::<Table>("blocks")?.sequence_values::<Value>().map(|v| fixed(&c, &v?)).collect::<mlua::Result<_>>()?;
        if items.is_empty() {
            return Err(mlua::Error::runtime("gradient needs a list of blocks"));
        }
        let m = c.borrow().matrix();
        let end = |k: &str| -> mlua::Result<Vec3> {
            // A plain number is a height.
            let v: Value = t.get(k)?;
            let p = number(&v).map_or_else(|| point(&v), |y| Ok(Vec3::new(0.0, y as f32, 0.0)))?;
            Ok(m.transform_point3(p))
        };
        Ok(LuaPalette(Palette::Gradient { from: end("from")?, to: end("to")?, items, dither: t.get::<Option<f32>>("dither")?.unwrap_or(1.0), seed: t.get::<Option<u32>>("seed")?.unwrap_or(0) }))
    });
    type At = (f32, f32, Option<f32>, Option<u32>);
    g.set("perlin", lua.create_function(|_, (x, y, z, seed, octaves): (f32, f32, Option<f32>, Option<u32>, Option<u32>)| Ok(perlin(Vec3::new(x, y, z.unwrap_or(0.0)), seed.unwrap_or(0), octaves.unwrap_or(3))))?)?;
    g.set("voronoi", lua.create_function(|_, (x, y, z, seed): At| Ok(voronoi(Vec3::new(x, y, z.unwrap_or(0.0)), seed.unwrap_or(0))))?)?;
    g.set("noise", lua.create_function(|_, (x, y, z, seed): (f32, f32, Option<f32>, Option<u32>)| Ok(noise(Vec3::new(x, y, z.unwrap_or(0.0)), seed.unwrap_or(0))))?)?;
    g.set("rand", lua.create_function(|_, (x, y, z, seed): (Option<f64>, Option<f64>, Option<f64>, Option<u32>)| {
        let (Some(x), Some(y), Some(z)) = (x, y, z) else {
            return Err(mlua::Error::runtime("rand(x, y, z, [seed]) gives a repeatable 0 to 1 for a position. For a random number in a range, use math.random(1, 5)"));
        };
        Ok(hash(IVec3::new(whole(x), whole(y), whole(z)), seed.unwrap_or(0)))
    })?)?;

    let s = lua.create_table()?;
    let shape = |s: Shape| Ok(LuaShape(Arc::new(s)));
    s.set("box", lua.create_function(|_, (a, b, c, d, e, f): (f64, f64, f64, f64, f64, f64)| {
        let (lo, hi) = cube([a, b, c, d, e, f]);
        Ok(LuaShape(block_box(lo, hi)))
    })?)?;
    s.set("sphere", lua.create_function(move |_, (x, y, z, r): (f32, f32, f32, f32)| shape(Shape::Ellipsoid { center: Vec3::new(x, y, z), radius: Vec3::splat(r) }))?)?;
    s.set("ellipsoid", lua.create_function(move |_, (x, y, z, a, b, c): (f32, f32, f32, f32, f32, f32)| shape(Shape::Ellipsoid { center: Vec3::new(x, y, z), radius: Vec3::new(a, b, c) }))?)?;
    s.set("dome", lua.create_function(move |_, (x, y, z, r, h): (f32, f32, f32, f32, Option<f32>)| {
        let h = h.unwrap_or(r);
        let ball = Shape::Ellipsoid { center: Vec3::new(x, y, z), radius: Vec3::new(r, h, r) };
        let top = Shape::Box { lo: Vec3::new(x - r - 1.0, y - 0.5, z - r - 1.0), hi: Vec3::new(x + r + 1.0, y + h + 1.0, z + r + 1.0) };
        shape(Shape::Intersect(Arc::new(ball), Arc::new(top)))
    })?)?;
    s.set("cylinder", lua.create_function(move |_, (x, y, z, r, h): (f32, f32, f32, f32, f32)| shape(Shape::Cone { base: Vec3::new(x, y, z), r0: r, r1: r, height: h }))?)?;
    s.set("cone", lua.create_function(move |_, (x, y, z, r0, h, r1): (f32, f32, f32, f32, f32, Option<f32>)| shape(Shape::Cone { base: Vec3::new(x, y, z), r0, r1: r1.unwrap_or(0.0), height: h }))?)?;
    s.set("torus", lua.create_function(move |_, (x, y, z, major, minor): (f32, f32, f32, f32, f32)| shape(Shape::Torus { center: Vec3::new(x, y, z), major, minor }))?)?;
    let path = |smooth: bool| {
        move |_: &Lua, (t, r): (Table, Option<f32>)| {
            let pts: Vec<(Vec3, f32)> = t.sequence_values::<Value>().map(|v| {
                let v = v?;
                let own = v.as_table().map(|t| t.get::<Option<f32>>(4)).transpose()?.flatten();
                Ok((point(&v)?, own.or(r).unwrap_or(0.0)))
            }).collect::<mlua::Result<_>>()?;
            if pts.is_empty() {
                return Err(mlua::Error::runtime("a path needs points"));
            }
            Ok(LuaShape(Arc::new(Shape::Path(if smooth { smooth_path(&pts) } else { pts }))))
        }
    };
    s.set("path", lua.create_function(path(false))?)?;
    s.set("curve", lua.create_function(path(true))?)?;
    s.set("prism", lua.create_function(move |_, (t, y0, y1): (Table, f32, f32)| {
        let points: Vec<Vec2> = t.sequence_values::<Table>().map(|p| { let p = p?; Ok(Vec2::new(p.get(1)?, p.get(2)?)) }).collect::<mlua::Result<_>>()?;
        if points.len() < 3 {
            return Err(mlua::Error::runtime("a prism needs at least 3 points of {x, z}"));
        }
        shape(Shape::Prism { points, y0: y0.min(y1), y1: y0.max(y1) })
    })?)?;
    g.set("shape", s)?;
    Ok(())
}

/// Pitched roofs from stairs, with matching slabs on the ridge and filled gable ends.
fn roof(ctx: &Shared, t: Table) -> mlua::Result<()> {
    let n = |k: &str| t.get::<Option<f64>>(k)?.map(whole).ok_or_else(|| mlua::Error::runtime(format!("roof needs {k}")));
    let over = t.get::<Option<i32>>("overhang")?.unwrap_or(1);
    let (x1, x2, z1, z2, y) = (n("x1")?, n("x2")?, n("z1")?, n("z2")?, n("y")?);
    let (x1, x2, z1, z2) = (x1.min(x2), x1.max(x2), z1.min(z2), z1.max(z2));
    let hip = match t.get::<Option<String>>("style")?.as_deref() {
        None | Some("gable") => false,
        Some("hip") => true,
        Some(o) => return Err(mlua::Error::runtime(format!("roof style must be \"gable\" or \"hip\", not \"{o}\""))),
    };
    let reg = ctx.borrow().reg.clone();
    let stairs = fixed(ctx, &t.get::<Value>("stairs")?)?;
    let base = reg.block(stairs.pick(IVec3::ZERO)).short().trim_end_matches("_stairs").to_string();
    let slab = match t.get::<Value>("slab")? {
        Value::Nil => Palette::One(reg.parse_state(&format!("{base}_slab")).map_err(err)?),
        v => fixed(ctx, &v)?,
    };
    let gable = match t.get::<Value>("gable")? {
        Value::Nil => None,
        v => Some(fixed(ctx, &v)?),
    };
    // The ridge runs along x or z; by default along the longer side.
    let along_x = match t.get::<Option<String>>("ridge")?.as_deref() {
        Some("x") => true,
        Some("z") => false,
        _ => x2 - x1 >= z2 - z1,
    };
    let face = |s: StateId, d: &str| reg.with(s, "facing", d).unwrap_or(s);
    let mut c = ctx.borrow_mut();
    // Works in (along, across) coordinates and maps back when placing.
    let (a1, a2, b1, b2) = if along_x { (x1, x2, z1, z2) } else { (z1, z2, x1, x2) };
    let pos = |a: i32, h: i32, b: i32| if along_x { IVec3::new(a, h, b) } else { IVec3::new(b, h, a) };
    let (lo_dir, hi_dir) = if along_x { ("south", "north") } else { ("east", "west") };
    let (end_lo, end_hi) = if along_x { ("east", "west") } else { ("south", "north") };
    let (b1o, b2o, a1o, a2o) = (b1 - over, b2 + over, a1 - over, a2 + over);
    if b2 - b1 >= 13 && !c.output.contains("roof{} makes one even slope") {
        c.output.push_str("roof{} makes one even slope with a flat gable, which looks plain on a span this wide. Prefer curved_roof{trim=..., gable=..., ribs=...} with a mix of materials, or add dormers, trim, a crest and a recessed gable.\n");
    }
    let mut step = 0;
    loop {
        let (lo, hi, h) = (b1o + step, b2o - step, y - over + step + 1);
        if lo > hi {
            break;
        }
        let (alo, ahi) = if hip { (a1o + step, a2o - step) } else { (a1o, a2o) };
        if alo > ahi {
            break;
        }
        for a in alo..=ahi {
            if lo == hi {
                let p = pos(a, h, lo);
                let s = slab.pick(p);
                c.set(p, s, None);
            } else {
                for (b, d) in [(lo, lo_dir), (hi, hi_dir)] {
                    let p = pos(a, h, b);
                    let s = face(stairs.pick(p), d);
                    c.set(p, s, None);
                }
            }
        }
        if hip {
            for b in lo + 1..hi {
                for (a, d) in [(alo, end_lo), (ahi, end_hi)] {
                    let p = pos(a, h, b);
                    let s = face(stairs.pick(p), d);
                    c.set(p, s, None);
                }
            }
        } else if let Some(g) = &gable {
            for b in (lo + 1).max(b1)..=(hi - 1).min(b2) {
                for a in [a1, a2] {
                    let p = pos(a, h, b);
                    let s = g.pick(p);
                    c.set(p, s, None);
                }
            }
        }
        step += 1;
    }
    Ok(())
}

/// mlua keeps whole numbers apart from fractions, and `as_f64` only accepts the latter.
fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Integer(i) => Some(*i as f64),
        Value::Number(n) => Some(*n),
        _ => None,
    }
}
