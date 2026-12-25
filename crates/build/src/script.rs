//! Runs Luau build scripts. Heavy work happens in Rust; scripts only describe it.
use crate::limits::Limits;
use crate::connect;
use crate::data;
use crate::entities::{self, Place};
use crate::model::{self, Bench, Model, Part};
use crate::palette::{Mask, PATCH, Palette, hash, noise, perlin, voronoi};
use crate::shape::{Shape, smooth_path};
use aib_core::transform::Turn;
use aib_core::world::{SIZE, iter_box, local_index, section_of};
use aib_core::{IVec3, Registry, StateId, World};
use anyhow::Result;
use glam::{DVec3, Mat4, Vec2, Vec3};
use mlua::{Function, Lua, MultiValue, Table, UserData, UserDataMethods, UserDataRef, Value, Variadic, VmState};
use rayon::prelude::*;
use rustc_hash::FxHashSet;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

const MAX_VOLUME: i64 = 400_000_000;

pub struct Outcome {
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

struct Ctx {
    limits: Limits,
    reg: Arc<Registry>,
    world: World,
    heads: HashMap<String, String>,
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

    /// Fills a shape given in world coordinates. Sections are worked out in parallel.
    fn place(&mut self, shape: &Shape, brush: &Palette, mask: Option<&Mask>) -> mlua::Result<u64> {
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
                        out.push((i as u16, brush.pick(p)));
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

fn mask(ctx: &Shared, opts: &Option<Table>) -> mlua::Result<Option<Mask>> {
    let Some(only) = opts.as_ref().map(|o| o.get::<Option<String>>("only")).transpose()?.flatten() else { return Ok(None) };
    Mask::parse(&ctx.borrow().reg, &only).map(Some).map_err(err)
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
            c.place(&shape, &p, mask.as_ref())
        }
        Brush::Call(f) => {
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

/// Runs a script against a copy of the world. Nothing changes if it fails. `kit` defines extra functions in the same language.
#[allow(clippy::too_many_arguments)]
pub fn run(reg: &Arc<Registry>, world: &World, heads: &HashMap<String, String>, models: &BTreeMap<String, Model>, limits: &Limits, kit: &str, code: &str, auto_connect: bool, limit: Duration) -> Result<Outcome> {
    let ctx = Rc::new(RefCell::new(Ctx { world: world.clone(), heads: heads.clone(), limits: limits.clone(), models: models.clone(), ..Ctx::new(reg) }));
    execute(&ctx, kit, code, limit)?;
    let mut c = ctx.borrow_mut();
    let mut after = std::mem::take(&mut c.world);
    after.piece = 0;
    let settled = model::settle_world(reg, &mut after);
    let connected = if auto_connect { connect::resolve(reg, world, &mut after, &c.pins) + connect::soak(reg, world, &mut after, &c.dry) } else { 0 };
    let [added, removed, barriers, shulkers, ghosts] = c.extra;
    Ok(Outcome { settled, added, removed, barriers, shulkers, ghosts, world: after, output: std::mem::take(&mut c.output), placed: c.placed, connected, bounds: c.bounds })
}

/// Runs a script that makes a model, returning its parts and anything it printed.
pub fn bench(reg: &Arc<Registry>, kit: &str, code: &str, limit: Duration) -> Result<(Vec<Part>, String)> {
    let ctx = Rc::new(RefCell::new(Ctx { bench: Some(Bench::default()), ..Ctx::new(reg) }));
    execute(&ctx, kit, code, limit)?;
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
            heads: HashMap::new(),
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
        }
    }
}

fn execute(ctx: &Shared, kit: &str, code: &str, limit: Duration) -> Result<()> {
    let lua = Lua::new();
    lua.set_memory_limit(1 << 30).ok();
    api(&lua, ctx).map_err(|e| anyhow::anyhow!("{e}"))?;
    lua.load(kit).set_name("=kit").exec().map_err(|e| anyhow::anyhow!("kit.luau has a mistake: {}", clean(&e.to_string())))?;
    lua.sandbox(true).map_err(|e| anyhow::anyhow!("{e}"))?;
    let start = Instant::now();
    lua.set_interrupt(move |_| if start.elapsed() > limit { Err(mlua::Error::runtime(format!("stopped after {} seconds; use fill and shapes instead of looping over single blocks", limit.as_secs()))) } else { Ok(VmState::Continue) });
    if let Err(e) = lua.load(code).set_name("=script").exec() {
        let output = std::mem::take(&mut ctx.borrow_mut().output);
        let msg = clean(&e.to_string());
        anyhow::bail!("{msg}{}", if output.is_empty() { String::new() } else { format!("\n\nPrinted before the error:\n{output}") });
    }
    Ok(())
}

/// Keeps the message and script line numbers, without the interpreter's internals.
fn clean(e: &str) -> String {
    let e = e.replace("runtime error: ", "").replace("syntax error: ", "");
    let (msg, trace) = e.split_once("\nstack traceback:").unwrap_or((&e, ""));
    let msg = msg.trim();
    if msg.contains("script:") {
        return msg.to_string();
    }
    let line = trace.lines().find_map(|l| l.trim().strip_prefix("script:").or_else(|| l.split_once("script:").map(|s| s.1))).and_then(|l| l.split(|c: char| !c.is_ascii_digit()).next());
    line.map_or(msg.to_string(), |l| format!("line {l}: {msg}"))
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
                data::from_options(&c.reg, s, o, &|n| c.heads.get(n).cloned())?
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
    def!(g, "get", c, move |_, (x, y, z): (f64, f64, f64)| {
        let c = c.borrow();
        let s = c.world.get(c.to_world(IVec3::new(whole(x), whole(y), whole(z))));
        // Undo the current turn, so the answer is in the script's own directions.
        let t = c.frame().turn;
        let back = Turn { mirror: t.mirror, quarters: if t.mirror { t.quarters } else { (4 - t.quarters) % 4 } };
        Ok(c.reg.format_short(back.state(&c.reg, s)))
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
    def!(g, "at", c, move |_, args: Variadic<Value>| {
        let num = |i: usize| args.get(i).and_then(number).ok_or_else(|| mlua::Error::runtime("use at(x, y, z, [{rotate=90, mirror=true}], function() ... end)"));
        let o = IVec3::new(whole(num(0)?), whole(num(1)?), whole(num(2)?));
        let mut turn = Turn::default();
        let mut f = None;
        for v in args.iter().skip(3) {
            match v {
                Value::Table(t) => {
                    let r = t.get::<Option<f64>>("rotate")?.unwrap_or(0.0);
                    if r % 90.0 != 0.0 {
                        return Err(mlua::Error::runtime("rotate must be a multiple of 90"));
                    }
                    turn = Turn { mirror: t.get::<Option<bool>>("mirror")?.unwrap_or(false), quarters: (r / 90.0).rem_euclid(4.0) as u8 };
                }
                Value::Function(g) => f = Some(g.clone()),
                _ => {}
            }
        }
        let f = f.ok_or_else(|| mlua::Error::runtime("at needs a function to run"))?;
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
    g.set("rand", lua.create_function(|_, (x, y, z, seed): (f64, f64, f64, Option<u32>)| Ok(hash(IVec3::new(whole(x), whole(y), whole(z)), seed.unwrap_or(0))))?)?;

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
