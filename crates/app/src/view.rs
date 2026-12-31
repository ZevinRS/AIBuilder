//! Composes pictures: several views in one image, with coordinates drawn on.
use crate::state::{App, raycast};
use aib_core::{IVec3, StateId, World};
use aib_render::{Camera, Look};
use anyhow::{Context, Result, bail};
use glam::{Mat4, Vec2, Vec3};
use image::{Rgba, RgbaImage};

/// Where one view sits in the picture.
pub struct Shot {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    matrix: Mat4,
    world: World,
    bounds: (IVec3, IVec3),
}

/// What to leave out of a picture or an export.
#[derive(Default)]
pub struct Hidden {
    pub pieces: Vec<u8>,
    /// Kinds of entity, by the game's names.
    pub kinds: Vec<String>,
}

impl Hidden {
    /// Reads the names of pieces and kinds of entity in a build. A piece wins over an entity of the same name.
    pub fn parse(world: &World, names: &[String]) -> Result<Hidden> {
        let kinds = world.entity_kinds();
        let mut out = Hidden::default();
        for n in names {
            let kind = n.trim_start_matches("minecraft:");
            if let Some(p) = world.find_piece(n) {
                out.pieces.push(p);
            } else if kinds.contains_key(kind) {
                out.kinds.push(kind.into());
            } else {
                let mut has = format!("no piece or kind of entity named \"{n}\"; this build has the pieces {}", world.pieces().into_iter().map(|p| p.0).collect::<Vec<_>>().join(", "));
                if !kinds.is_empty() {
                    has += &format!(" and the entities {}", kinds.into_keys().collect::<Vec<_>>().join(", "));
                }
                bail!(has);
            }
        }
        Ok(out)
    }

    pub fn leave_out(&self, world: &World) -> World {
        let world = if self.pieces.is_empty() { world.clone() } else { world.without(|p| self.pieces.contains(&p)) };
        if self.kinds.is_empty() { world } else { world.without_entities(|e| self.kinds.contains(&e.kind)) }
    }
}

pub struct Options {
    pub views: Vec<String>,
    /// Pieces to leave out, by number.
    pub hidden: Hidden,
    /// Pieces to frame, by number. The rest is still shown.
    pub focus: Vec<u8>,
    pub region: Option<(IVec3, IVec3)>,
    pub cut: Option<(char, bool, i32)>,
    pub width: u32,
    pub height: u32,
    /// Coordinate rulers. Left to itself, game style has them except at eye level, where they cross the build.
    pub labels: Option<bool>,
    /// Shader mode, instead of how the game looks: whether it is the studio, and where the sun is.
    pub look: Option<(bool, Option<[f32; 2]>)>,
}

/// Samples per pixel in shader mode.
const SAMPLES: u32 = 320;

pub const SKY: [f32; 3] = [0.62, 0.75, 1.0];

/// Keeps only the blocks inside a box.
pub fn clip(world: &World, lo: IVec3, hi: IVec3) -> World {
    let mut out = world.clone();
    let keys: Vec<IVec3> = world.sections().map(|(k, _)| k).collect();
    for k in keys {
        let base = k * 16;
        if base.cmpge(lo).all() && (base + 15).cmple(hi).all() {
            continue;
        }
        out.edit_section(k, |s| {
            for i in 0..4096 {
                let p = base + aib_core::world::local_pos(i);
                if p.cmplt(lo).any() || p.cmpgt(hi).any() {
                    s.set(i, StateId::AIR);
                    s.block_entities.remove(&(i as u16));
                }
            }
            s.entities.retain(|e| e.cell().cmpge(lo).all() && e.cell().cmple(hi).all());
        });
    }
    out
}

fn numbers<const N: usize>(text: &str) -> Result<[f32; N]> {
    let v: Vec<f32> = text.split(',').map(|n| n.trim().parse::<f32>()).collect::<Result<_, _>>().with_context(|| format!("expected {N} numbers, found \"{text}\""))?;
    v.try_into().map_err(|_| anyhow::anyhow!("expected {N} numbers, found \"{text}\""))
}

fn cells_with(cells: &mut [Option<(IVec3, IVec3)>; 8], s: &aib_core::world::Section, k: IVec3) {
    for e in &s.entities {
        let p = e.cell() - k * 16;
        let c = &mut cells[((p.x >> 3) | (p.y >> 3) << 1 | (p.z >> 3) << 2) as usize];
        *c = Some(c.map_or((p, p), |(a, b)| (a.min(p), b.max(p))));
    }
}

/// Corners of the occupied 8-block cells: enough to frame a build closely without visiting
/// every block for every view.
pub fn outline(world: &World) -> Vec<Vec3> {
    let mut out = vec![];
    for (k, s) in world.sections() {
        let mut cells = [None::<(IVec3, IVec3)>; 8];
        for i in (0..4096).filter(|i| s.get(*i) != StateId::AIR) {
            let p = aib_core::world::local_pos(i);
            let c = &mut cells[((p.x >> 3) | (p.y >> 3) << 1 | (p.z >> 3) << 2) as usize];
            *c = Some(c.map_or((p, p), |(a, b)| (a.min(p), b.max(p))));
        }
        cells_with(&mut cells, s, k);
        for (a, b) in cells.into_iter().flatten() {
            let (a, b) = ((k * 16 + a).as_vec3(), (k * 16 + b).as_vec3() + 1.0);
            out.extend((0..8).map(|i| Vec3::new([a.x, b.x][i & 1], [a.y, b.y][i >> 1 & 1], [a.z, b.z][i >> 2])));
        }
    }
    out
}

pub fn camera(view: &str, points: &[Vec3], aspect: f32) -> Result<Camera> {
    let (name, args) = view.split_once(':').unwrap_or((view, ""));
    let orbit = |yaw, pitch, ortho| Ok(Camera::fit(points, yaw, pitch, ortho, aspect));
    match name.trim() {
        "iso" | "southeast" => orbit(35.0, 30.0, false),
        "southwest" => orbit(-35.0, 30.0, false),
        "northeast" => orbit(145.0, 30.0, false),
        "northwest" => orbit(-145.0, 30.0, false),
        "south" => orbit(0.0, 0.0, true),
        "east" => orbit(90.0, 0.0, true),
        "north" => orbit(180.0, 0.0, true),
        "west" => orbit(270.0, 0.0, true),
        "top" => orbit(0.0, 90.0, true),
        "bottom" => orbit(0.0, -90.0, true),
        "orbit" => {
            // A third number comes closer: 2 shows things twice as large.
            let (yaw, pitch, zoom) = match args.split(',').count() {
                3 => numbers::<3>(args).map(|[y, p, z]| (y, p, z))?,
                _ => numbers::<2>(args).map(|[y, p]| (y, p, 1.0))?,
            };
            if !(0.2..=20.0).contains(&zoom) {
                bail!("the zoom in orbit:yaw,pitch,zoom goes from 0.2 to 20");
            }
            let mut c = Camera::fit(points, yaw, pitch, false, aspect);
            c.eye = c.target + (c.eye - c.target) / zoom;
            Ok(c)
        }
        "eye" => {
            let (from, to) = args.split_once('>').context("use eye:x,y,z>x,y,z")?;
            let eye = Vec3::from(numbers::<3>(from)?);
            let target = Vec3::from(numbers::<3>(to)?);
            if eye.distance(target) < 0.01 {
                bail!("the eye and target are in the same place");
            }
            Ok(Camera { eye, target, up: glam::Vec3::Y, projection: aib_render::camera::Projection::Perspective { fov: 70.0 } })
        }
        o => bail!("unknown view \"{o}\"; use iso, southwest, northeast, northwest, north, south, east, west, top, bottom, orbit:yaw,pitch, orbit:yaw,pitch,zoom or eye:x,y,z>x,y,z"),
    }
}

pub fn render(app: &mut App, o: &Options) -> Result<RgbaImage> {
    let world = app.project()?.world.clone();
    let mut shown = o.hidden.leave_out(&world);
    let Some((mut lo, mut hi)) = shown.bounds() else { bail!("there is nothing to show") };
    if let Some((a, b)) = o.region {
        (lo, hi) = (lo.max(a), hi.min(b));
    }
    if let Some((axis, above, at)) = o.cut {
        let i = "xyz".find(axis).context("cut axis must be x, y or z")?;
        if above { hi[i] = hi[i].min(at) } else { lo[i] = lo[i].max(at) }
    }
    if lo.cmpgt(hi).any() {
        bail!("there are no blocks in that area");
    }
    if o.region.is_some() || o.cut.is_some() {
        shown = clip(&shown, lo, hi);
        (lo, hi) = shown.bounds().context("there are no blocks in that area")?;
    }
    if o.look.is_some() { app.show_lit(&shown)? } else { app.show(&shown)? }
    let n = o.views.len() as u32;
    let columns = match n {
        1 => 1,
        2..=4 => 2,
        _ => 3,
    };
    let rows = n.div_ceil(columns);
    let (w, h) = (o.width / columns, o.height / rows);
    let mut out = RgbaImage::from_pixel(w * columns, h * rows, Rgba([255; 4]));
    let font = Font::new(app)?;
    app.shots.clear();
    let ruled = |v: &str| o.labels.unwrap_or(o.look.is_none() && !v.trim_start().starts_with("eye"));
    let mut points = outline(&shown);
    if !o.focus.is_empty() {
        points = outline(&shown.without(|p| !o.focus.contains(&p)));
        if points.is_empty() {
            bail!("there is nothing in the pieces to focus on");
        }
    }
    if o.focus.is_empty() && o.views.iter().any(|v| ruled(v)) {
        // Leave room for the rulers around the base.
        let (l, u) = (lo.as_vec3(), hi.as_vec3() + 1.0);
        points.extend([Vec3::new(l.x, l.y, l.z), Vec3::new(u.x, l.y, l.z), Vec3::new(l.x, l.y, u.z), Vec3::new(u.x, l.y, u.z)]);
    }
    for (i, v) in o.views.iter().enumerate() {
        let cam = camera(v, &points, w as f32 / h as f32)?;
        let gpu = app.gpu.as_ref().unwrap().lock().unwrap();
        let mut img = match &o.look {
            Some((studio, sun)) => {
                let back = cam.eye - cam.target;
                // From beside the camera, so both lit and shaded sides show.
                let sun = sun.unwrap_or([back.x.atan2(back.z).to_degrees() - 50.0, 36.0]);
                gpu.render_shaded(&cam, &Look::new(*studio, sun), w, h, SAMPLES)?
            }
            None => gpu.render_lit(&cam, w, h, SKY, app.fullbright)?,
        };
        drop(gpu);
        let matrix = cam.matrix(w as f32 / h as f32);
        if ruled(v) {
            axes(&mut img, &font, matrix, lo, hi);
        }
        if o.look.is_none() || ruled(v) {
            font.draw(&mut img, 6, 6, v, 2);
        }
        let (x, y) = (i as u32 % columns * w, i as u32 / columns * h);
        image::imageops::replace(&mut out, &img, x as i64, y as i64);
        app.shots.push(Shot { x, y, w, h, matrix, world: shown.clone(), bounds: (lo, hi) });
    }
    Ok(out)
}

/// A row for each floor: its plan from straight above, cut at head height; the same at an angle; then
/// standing in its largest room, and looking up from there.
pub fn interior(app: &mut App, floors: &[crate::inside::Floor]) -> Result<RgbaImage> {
    let (w, h) = (500, 400);
    let mut out = RgbaImage::new(w * 4, h * floors.len() as u32);
    let bright = app.fullbright;
    let mut shots = vec![];
    for (row, f) in floors.iter().enumerate() {
        let y = row as u32 * h;
        let around = (f.lo - IVec3::ONE, f.hi + IVec3::new(1, 2, 1));
        // Nothing below is drawn in the plan, so a hole shows as sky.
        let plan = (f.lo - IVec3::new(2, 1, 2), f.hi + IVec3::new(2, 1, 2));
        for (x, view, region) in [(0, "top".to_string(), Some(plan)), (w, "orbit:20,62".to_string(), Some(around)), (w * 2, f.eye.clone(), None), (w * 3, look_up(&f.eye), None)] {
            let labels = Some(region.is_some());
            // Ceilings are the darkest part of a room, so they are always shown fully lit.
            app.fullbright = bright || x == w * 3;
            let img = render(app, &Options { views: vec![view], hidden: Hidden::default(), focus: vec![], region, cut: None, width: w, height: h, labels, look: None });
            app.fullbright = bright;
            let img = img?;
            image::imageops::replace(&mut out, &img, x as i64, y as i64);
            shots.extend(app.shots.drain(..).map(|s| Shot { x: s.x + x, y: s.y + y, ..s }));
        }
        Font::new(app)?.draw(&mut out, w as i32 * 3 + 6, y as i32 + 28, "ceiling, fully lit", 2);
        Font::new(app)?.draw(&mut out, w as i32 * 2 + 6, y as i32 + 28, "standing, looking straight ahead", 2);
        // Short marks at the edges, at the height of the eyes.
        for x in (w * 2..w * 2 + 14).chain(w * 3 - 14..w * 3) {
            (0..2).for_each(|d| out.put_pixel(x, y + h / 2 - 1 + d, image::Rgba([255, 60, 60, 255])));
        }
        Font::new(app)?.draw(&mut out, 6, y as i32 + 28, &format!("floor y={}", f.y - 1), 2);
    }
    app.shots = shots;
    Ok(out)
}

/// The same standing view, turned up to the ceiling.
fn look_up(eye: &str) -> String {
    let n: Vec<f32> = eye.trim_start_matches("eye:").split(['>', ',']).filter_map(|n| n.trim().parse().ok()).collect();
    let [x, y, z, a, _, c] = n[..] else { return eye.into() };
    let d = Vec3::new(a - x, 0.0, c - z).normalize_or(Vec3::X) * 5.0;
    format!("eye:{x},{y},{z}>{},{},{}", x + d.x, y + 6.0, z + d.z)
}

/// A picture, taken again with full light when it comes out too dark to judge, and a note on that.
fn lit(app: &App, cam: &Camera, w: u32, h: u32) -> Result<(RgbaImage, &'static str)> {
    let gpu = app.gpu.as_ref().unwrap().lock().unwrap();
    let img = gpu.render_lit(cam, w, h, SKY, app.fullbright)?;
    let dark = img.pixels().step_by(7).filter(|p| p.0[..3].iter().all(|c| *c < 26)).count() * 7;
    if app.fullbright || dark * 4 < (w * h) as usize * 3 {
        return Ok((img, ""));
    }
    Ok((gpu.render_lit(cam, w, h, SKY, true)?, " (very dark; shown fully lit)"))
}

/// A landmark to picture: its name, bounds, front, and where someone on a path stands to see it.
pub struct Portrait {
    pub name: String,
    pub area: (IVec3, IVec3),
    pub front: Option<aib_build::plan::Side>,
    pub path: Option<Vec3>,
}

/// One landmark to a row: by itself from the front, then in place from where players see it.
pub fn portraits(app: &mut App, world: &World, l: &[Portrait]) -> Result<RgbaImage> {
    let (w, h) = (760, 580);
    let mut out = RgbaImage::new(w * 2, h * l.len() as u32);
    let font = Font::new(app)?;
    let mut shots = vec![];
    app.show(world)?;
    let bounds = world.bounds().context("there is nothing to show")?;
    for (i, p) in l.iter().enumerate() {
        let Some(eye) = p.path else { continue };
        let (a, b) = (p.area.0.as_vec3(), p.area.1.as_vec3() + 1.0);
        // Players look up at tall things, but not at their tips from close by.
        let mut target = (a + b) / 2.0;
        target.y = target.y.min(eye.y + (target - eye).with_y(0.0).length() * 0.6);
        let cam = Camera { eye, target, up: Vec3::Y, projection: aib_render::camera::Projection::Perspective { fov: 70.0 } };
        let mut img = lit(app, &cam, w, h)?;
        font.draw(&mut img.0, 6, 6, &format!("{} from the path{}", p.name, img.1), 2);
        let y = i as u32 * h;
        image::imageops::replace(&mut out, &img.0, w as i64, y as i64);
        shots.push(Shot { x: w, y, w, h, matrix: cam.matrix(w as f32 / h as f32), world: world.clone(), bounds });
    }
    for (i, Portrait { name, area, front: side, .. }) in l.iter().enumerate() {
        // Without what stands around it, which could hide it.
        let shown = clip(world, area.0 - IVec3::new(4, 1, 4), area.1 + IVec3::splat(4));
        let bounds = shown.bounds().context("there is nothing to show")?;
        app.show(&shown)?;
        let cam = crate::plain::portrait(*area, *side, w as f32 / h as f32);
        let (mut img, dark) = lit(app, &cam, w, h)?;
        font.draw(&mut img, 6, 6, &format!("{name}{dark}"), 2);
        let (x, y) = (0, i as u32 * h);
        image::imageops::replace(&mut out, &img, x as i64, y as i64);
        shots.push(Shot { x, y, w, h, matrix: cam.matrix(w as f32 / h as f32), world: shown, bounds });
    }
    app.shots = shots;
    Ok(out)
}

/// Objects in their surroundings, two to a row, each marked with a box.
pub fn together(app: &mut App, world: &World, l: &[&crate::plain::Object]) -> Result<RgbaImage> {
    let (w, h) = (720, 540);
    let mut out = RgbaImage::new(w * (l.len() as u32).min(2), h * (l.len() as u32).div_ceil(2));
    let font = Font::new(app)?;
    let reg = app.assets.registry.clone();
    let map = app.project()?.map.clone();
    let mut shots = vec![];
    let mut whole = false;
    for (i, o) in l.iter().enumerate() {
        let front = map.as_ref().and_then(|m| m.items.iter().find(|i| i.name.eq_ignore_ascii_case(&o.name))).and_then(|i| i.facing);
        let (cam, clear) = crate::plain::setting(&reg, world, o.area, front, w as f32 / h as f32);
        let shown = if clear {
            world.clone()
        } else {
            // In a cave or under a roof: without what hangs over it.
            clip(world, o.area.0 - IVec3::new(48, 12, 48), o.area.1 + IVec3::new(48, 3, 48))
        };
        if !clear || !whole {
            app.show(&shown)?;
            whole = clear;
        }
        let bounds = shown.bounds().context("there is nothing to show")?;
        let (mut img, dark) = lit(app, &cam, w, h)?;
        let matrix = cam.matrix(w as f32 / h as f32);
        for (p, q) in edges(&[(o.area.0, o.area.1)]) {
            if let (Some(p), Some(q)) = (project(matrix, p.as_vec3(), w, h), project(matrix, q.as_vec3(), w, h)) {
                line(&mut img, p, q, [255, 210, 40]);
            }
        }
        font.draw(&mut img, 6, 6, &format!("{}. {}{dark}", i + 1, o.name), 2);
        let (x, y) = (i as u32 % 2 * w, i as u32 / 2 * h);
        image::imageops::replace(&mut out, &img, x as i64, y as i64);
        shots.push(Shot { x, y, w, h, matrix, world: shown, bounds });
    }
    app.shots = shots;
    Ok(out)
}

/// The edges of the shape that boxes make together, so blocks side by side share one outline.
fn edges(marks: &[(IVec3, IVec3)]) -> Vec<(IVec3, IVec3)> {
    let mut cells = std::collections::HashSet::new();
    let mut out = vec![];
    for (a, b) in marks {
        let size = (*b - *a + 1).as_i64vec3();
        if size.element_product() > 30_000 {
            // Too large to go through block by block.
            let corner = |i: i32| *a + IVec3::new(i & 1, i >> 1 & 1, i >> 2) * (*b - *a + 1);
            out.extend((0..8).flat_map(|i| [1, 2, 4].into_iter().filter(move |d| i & d == 0).map(move |d| (i, i | d))).map(|(i, j)| (corner(i), corner(j))));
        } else {
            cells.extend(aib_core::world::iter_box(*a, *b));
        }
    }
    let mut seen = std::collections::HashSet::new();
    for c in &cells {
        for (along, u, v) in [(IVec3::X, IVec3::Y, IVec3::Z), (IVec3::Y, IVec3::X, IVec3::Z), (IVec3::Z, IVec3::X, IVec3::Y)] {
            for p in [*c, *c + u, *c + v, *c + u + v] {
                if !seen.insert((p, along)) {
                    continue;
                }
                // The four blocks around this edge. Two side by side make a flat face, which needs no line.
                let [a, b, c, d] = [p, p - u, p - v, p - u - v].map(|q| cells.contains(&q));
                if (a ^ b ^ c ^ d) || (a && d && !b && !c) || (b && c && !a && !d) {
                    out.push((p, p + along));
                }
            }
        }
    }
    out
}

/// Close views of single spots, three to a row, with the flagged ones outlined.
pub fn closeups(app: &mut App, world: &World, spots: &[crate::checks::Spot]) -> Result<RgbaImage> {
    let (w, h) = (480, 360);
    let columns = (spots.len() as u32).clamp(1, 3);
    app.show(world)?;
    let bounds = world.bounds().context("there is nothing to show")?;
    let mut out = RgbaImage::new(w * columns, h * (spots.len() as u32).div_ceil(columns).max(1));
    let font = Font::new(app)?;
    app.shots.clear();
    for (i, s) in spots.iter().enumerate() {
        let (a, b) = (s.area.0.as_vec3(), s.area.1.as_vec3() + 1.0);
        let cam = Camera { eye: s.eye, target: (a + b) / 2.0, up: Vec3::Y, projection: aib_render::camera::Projection::Perspective { fov: 65.0 } };
        let (mut img, dark) = lit(app, &cam, w, h)?;
        let matrix = cam.matrix(w as f32 / h as f32);
        for (p, q) in edges(&s.marks) {
            if let (Some(p), Some(q)) = (project(matrix, p.as_vec3(), w, h), project(matrix, q.as_vec3(), w, h)) {
                line(&mut img, p, q, [255, 40, 40]);
            }
        }
        let p = s.marks.first().unwrap_or(&s.area).0;
        // Several slips in one picture get a line each.
        for (n, t) in s.text.split("; ").enumerate() {
            let t = if n == 0 { format!("{t} at {}, {}, {}{dark}", p.x, p.y, p.z) } else { t.to_string() };
            font.draw(&mut img, 6, 6 + n as i32 * 11, &t, 1);
        }
        let (x, y) = (i as u32 % columns * w, i as u32 / columns * h);
        image::imageops::replace(&mut out, &img, x as i64, y as i64);
        app.shots.push(Shot { x, y, w, h, matrix, world: world.clone(), bounds });
    }
    Ok(out)
}

/// Small versions of several pictures with their names, three to a row.
pub fn sheet(app: &mut App, pictures: &[(String, image::DynamicImage)]) -> Result<RgbaImage> {
    let (w, h) = (460, 300);
    let n = pictures.len() as u32;
    let mut out = RgbaImage::from_pixel(w * n.clamp(1, 3), h * n.div_ceil(3).max(1), Rgba([30, 30, 30, 255]));
    let font = Font::new(app)?;
    for (i, (name, img)) in pictures.iter().enumerate() {
        let small = img.thumbnail(w - 4, h - 24).to_rgba8();
        let (x, y) = (i as u32 % 3 * w, i as u32 / 3 * h);
        image::imageops::replace(&mut out, &small, (x + (w - small.width()) / 2) as i64, y as i64 + 20);
        font.draw(&mut out, x as i32 + 6, y as i32 + 6, name, 1);
    }
    Ok(out)
}

/// The block shown at a pixel of the last picture.
pub fn pick(app: &App, x: u32, y: u32) -> Result<Option<(IVec3, StateId)>> {
    let s = app.shots.iter().find(|s| (s.x..s.x + s.w).contains(&x) && (s.y..s.y + s.h).contains(&y)).context("that pixel is outside the last picture")?;
    let ndc = Vec2::new((x - s.x) as f32 + 0.5, (y - s.y) as f32 + 0.5) / Vec2::new(s.w as f32, s.h as f32) * 2.0 - 1.0;
    let inv = s.matrix.inverse();
    let near = inv.project_point3(Vec3::new(ndc.x, -ndc.y, 1.0));
    let far = inv.project_point3(Vec3::new(ndc.x, -ndc.y, 0.001));
    Ok(raycast(&s.world, s.bounds, near, (far - near).normalize()))
}

pub fn project(m: Mat4, p: Vec3, w: u32, h: u32) -> Option<Vec2> {
    let c = m * p.extend(1.0);
    (c.w > 0.01).then(|| Vec2::new((c.x / c.w + 1.0) / 2.0 * w as f32, (1.0 - c.y / c.w) / 2.0 * h as f32))
}

/// Ruled edges around the base of the build, plus one for height.
fn axes(img: &mut RgbaImage, font: &Font, m: Mat4, lo: IVec3, hi: IVec3) {
    let (w, h) = img.dimensions();
    let (l, u) = (lo.as_vec3(), hi.as_vec3() + 1.0);
    let at = |p: Vec3| project(m, p, w, h);
    let middle = at((l + u) / 2.0).unwrap_or(Vec2::new(w as f32, h as f32) / 2.0);
    let dist = |p: Vec3| at(p).map_or(f32::MIN, |q| q.distance(middle));
    let low = |x: f32, z: f32| Vec3::new(x, l.y, z);
    // Use whichever parallel edge is drawn lower on screen, so labels stay clear of the build.
    let below = |a: (Vec3, Vec3), b: (Vec3, Vec3)| {
        let y = |e: (Vec3, Vec3)| at((e.0 + e.1) / 2.0).map_or(f32::MIN, |p| p.y);
        if y(a) >= y(b) { a } else { b }
    };
    let ex = below((low(l.x, u.z), low(u.x, u.z)), (low(l.x, l.z), low(u.x, l.z)));
    let ez = below((low(u.x, l.z), low(u.x, u.z)), (low(l.x, l.z), low(l.x, u.z)));
    let corner = [low(l.x, u.z), low(u.x, u.z), low(l.x, l.z), low(u.x, l.z)].into_iter().filter(|c| at(*c).is_some()).max_by(|a, b| dist(*a).total_cmp(&dist(*b)).then(a.x.total_cmp(&b.x))).unwrap_or(l);
    let ey = (corner, Vec3::new(corner.x, u.y, corner.z));
    for (axis, (a, b), color) in [(0, ex, [200, 40, 40]), (1, ey, [30, 130, 30]), (2, ez, [40, 60, 210])] {
        let (Some(pa), Some(pb)) = (at(a), at(b)) else { continue };
        let length = pa.distance(pb);
        if length < 24.0 {
            continue;
        }
        line(img, pa, pb, color);
        let blocks = (u[axis] - l[axis]) as i32;
        let gap = [1, 2, 5, 10, 20, 50, 100, 200, 500, 1000, 5000].into_iter().find(|g| length / blocks as f32 * *g as f32 >= 34.0).unwrap_or(10000);
        let out = ((pa + pb) / 2.0 - middle).normalize_or(Vec2::Y);
        for v in (lo[axis]..=hi[axis]).filter(|v| v.rem_euclid(gap) == 0) {
            let mut p = a;
            p[axis] = v as f32 + 0.5; // centre of the block with this coordinate
            let Some(q) = at(p) else { continue };
            line(img, q, q + out * 6.0, color);
            let text = v.to_string();
            let t = q + out * 15.0 - Vec2::new(font.width(&text) as f32 / 2.0, 4.0);
            font.draw(img, t.x as i32, t.y as i32, &text, 1);
        }
        let name = ["x", "y", "z"][axis];
        if let Some(q) = at(b) {
            let t = q + (pb - pa).normalize_or_zero() * 14.0 - 6.0;
            font.draw(img, t.x as i32, t.y as i32, name, 2);
        }
    }
}

pub fn line(img: &mut RgbaImage, a: Vec2, b: Vec2, color: [u8; 3]) {
    let n = (b - a).abs().max_element().ceil().clamp(1.0, 8000.0);
    for i in 0..=n as i32 {
        let p = a + (b - a) * (i as f32 / n);
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            put(img, p.x as i32 + dx, p.y as i32 + dy, color);
        }
    }
}

pub fn put(img: &mut RgbaImage, x: i32, y: i32, c: [u8; 3]) {
    if x >= 0 && y >= 0 && (x as u32) < img.width() && (y as u32) < img.height() {
        img.put_pixel(x as u32, y as u32, Rgba([c[0], c[1], c[2], 255]));
    }
}

/// Minecraft's own text font.
pub struct Font {
    sheet: RgbaImage,
}

impl Font {
    pub fn new(app: &mut App) -> Result<Font> {
        Ok(Font { sheet: app.assets.source.texture("minecraft:font/ascii")? })
    }
    fn on(&self, c: char, x: u32, y: u32) -> bool {
        let c = if c.is_ascii() { c as u32 } else { '?' as u32 };
        self.sheet.get_pixel(c % 16 * 8 + x, c / 16 * 8 + y).0[3] > 0
    }
    fn advance(&self, c: char) -> i32 {
        if c == ' ' { 4 } else { (0..8).rev().find(|x| (0..8).any(|y| self.on(c, *x, y))).map_or(4, |x| x as i32 + 2) }
    }
    pub fn width(&self, s: &str) -> i32 {
        s.chars().map(|c| self.advance(c)).sum()
    }
    pub fn draw(&self, img: &mut RgbaImage, x: i32, y: i32, s: &str, scale: i32) {
        // A white outline keeps dark text readable on any background.
        for (pass, color) in [(true, [255; 3]), (false, [20; 3])] {
            let mut cx = x;
            for c in s.chars() {
                for (px, py) in (0..8).flat_map(|px| (0..8).map(move |py| (px, py))).filter(|(px, py)| self.on(c, *px, *py)) {
                    let (gx, gy) = (cx + px as i32 * scale, y + py as i32 * scale);
                    let r = if pass { -1..scale + 1 } else { 0..scale };
                    for (dx, dy) in r.clone().flat_map(|dx| r.clone().map(move |dy| (dx, dy))) {
                        put(img, gx + dx, gy + dy, color);
                    }
                }
                cx += self.advance(c) * scale;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orbit_takes_a_zoom() {
        let box_ = [Vec3::ZERO, Vec3::splat(10.0)];
        let far = |v: &str| { let c = camera(v, &box_, 1.5).unwrap(); c.eye.distance(c.target) };
        assert!((far("orbit:30,20") / far("orbit:30,20,2") - 2.0).abs() < 0.01);
        assert!(camera("orbit:30,20,0", &box_, 1.5).is_err());
    }

    #[test]
    fn neighbours_share_an_outline() {
        let one = |x: i32, y: i32| (IVec3::new(x, y, 0), IVec3::new(x, y, 0));
        assert_eq!(edges(&[one(0, 0)]).len(), 12);
        // Two in a row: a 2x1x1 box, its long edges in two pieces each.
        assert_eq!(edges(&[one(0, 0), one(1, 0)]).len(), 16);
        assert_eq!(edges(&[one(0, 0), one(5, 0)]).len(), 24);
        // An L keeps its inner corner.
        assert_eq!(edges(&[one(0, 0), one(1, 0), one(0, 1)]).len(), 22);
    }
}
