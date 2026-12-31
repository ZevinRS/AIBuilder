//! The viewer window. It runs as its own program and watches the save files, so it works beside
//! any number of agents, or none.
use crate::files;
use crate::state::{App, data_dir, raycast};
use crate::update;
use crate::view::{SKY, clip, outline};
use crate::walk::{Input, Shapes, Walker};
use aib_build::export::Format;
use aib_build::level::Options;
use aib_core::{IVec3, StateId, World};
use aib_render::gpu::Target;
use aib_render::{Camera, Look, Water, Renderer, camera::Projection};
use anyhow::{Context as _, Result, anyhow};
use eframe::egui::{self, Color32, Key, PointerButton, Pos2, Rect, Sense, Stroke, Vec2};
use glam::{Mat4, Vec3};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

const FOV: f32 = 55.0;
const WALK_FOV: f32 = 70.0;
/// Width of the controls beside the picture.
const PANEL: f32 = 230.0;

/// How far in each side of the build is cut away: lowest x, y, z shown, then highest.
type Cuts = [Option<i32>; 6];

#[derive(Clone, Default, PartialEq)]
struct Want {
    project: Option<String>,
    cuts: Cuts,
    /// Names of pieces left out.
    hidden: Vec<String>,
    /// Kinds of entity left out.
    without: Vec<String>,
    /// Prepare shader mode too.
    lit: bool,
    /// Show this model by itself instead of the build.
    model: Option<String>,
}

struct Scene {
    name: String,
    model: Option<String>,
    /// Names of the project's models.
    models: Vec<String>,
    /// The drawn blueprint, if there is one.
    plan: Option<Arc<image::RgbaImage>>,
    /// The build after cutting, which clicks are tested against.
    shown: World,
    shown_bounds: Option<(IVec3, IVec3)>,
    bounds: Option<(IVec3, IVec3)>,
    points: Vec<Vec3>,
    blocks: usize,
    pieces: Vec<(String, usize, usize)>,
    /// How many entities there are of each kind.
    kinds: std::collections::BTreeMap<String, usize>,
    lit: bool,
    names: Arc<dyn Fn(StateId) -> String + Send + Sync>,
    /// Without hidden pieces and entities but not cut, as it would be exported.
    whole: World,
    reg: Arc<aib_core::Registry>,
    version: Option<String>,
    heads: Arc<aib_build::heads::Heads>,
    /// Height of each floor inside, where feet stand.
    floors: Vec<i32>,
    shapes: Shapes,
}

enum News {
    Scene(Box<Scene>),
    Projects(Vec<(String, SystemTime)>),
    Problem(String),
}

/// A kind of entity as the panel names it: "armor_stand" becomes "Armor stands".
fn entity_label(kind: &str) -> String {
    if kind == "shulker" {
        return "Collision boxes".into();
    }
    let s = kind.replace('_', " ");
    s[..1].to_uppercase() + &s[1..] + "s"
}

fn projects(dir: &Path) -> Vec<(String, SystemTime)> {
    let mut v: Vec<(String, SystemTime)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "aib"))
        .filter_map(|e| Some((e.path().file_stem()?.to_str()?.to_string(), e.metadata().ok()?.modified().ok()?)))
        .collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v
}

/// Shader settings as text, one per line. The sun is left out, since it depends on the build.
fn tuning(l: &Look) -> String {
    let water = match l.water { Water::Reflections => "reflections", Water::Plain => "plain", Water::Smooth => "smooth" };
    format!("water {water}\nglow {}\nlamps {}\nbloom {}\nbrightness {}\ncolor {}\nhaze {}\nclouds {}\n", l.glow, l.lamps, l.bloom, l.brightness, l.color, l.haze, l.clouds)
}

/// Puts saved settings on a look. Anything missing or unreadable stays as it was.
fn tuned(text: &str, mut l: Look) -> Look {
    for (name, value) in text.lines().filter_map(|t| t.split_once(' ')) {
        let slot = match name {
            "water" => {
                l.water = match value { "plain" => Water::Plain, "smooth" => Water::Smooth, _ => Water::Reflections };
                continue;
            }
            "glow" => &mut l.glow, "lamps" => &mut l.lamps, "bloom" => &mut l.bloom, "brightness" => &mut l.brightness,
            "color" => &mut l.color, "haze" => &mut l.haze, "clouds" => &mut l.clouds,
            _ => continue,
        };
        if let Ok(v) = value.trim().parse::<f32>() && v.is_finite() {
            *slot = v.clamp(0.0, 2.0);
        }
    }
    l
}

/// Loads projects and prepares scenes away from the window, so it never stutters.
fn work(gpu: Arc<Mutex<Renderer>>, dir: PathBuf, want: Receiver<Want>, news: Sender<News>, ctx: egui::Context) {
    let tell = |n| {
        let ok = news.send(n).is_ok();
        ctx.request_repaint();
        ok
    };
    let mut app = match App::load() {
        Ok(a) => a,
        Err(e) => {
            tell(News::Problem(format!("{e:#}")));
            return;
        }
    };
    app.gpu = Some(gpu);
    let mut now = Want::default();
    let mut listed = vec![];
    let mut loaded: Option<(String, SystemTime)> = None;
    let mut world = World::default();
    let mut version = None;
    let mut floors = vec![];
    let mut models = std::collections::BTreeMap::new();
    let mut heads = Arc::default();
    let mut plan: Option<Arc<image::RgbaImage>> = None;
    let mut drawn: Option<Want> = None;
    loop {
        match want.recv_timeout(Duration::from_millis(250)) {
            Ok(w) => now = want.try_iter().last().unwrap_or(w), // only the newest request matters
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let list = projects(&dir);
        if list != listed {
            listed = list;
            if !tell(News::Projects(listed.clone())) {
                return;
            }
        }
        let Some(entry) = now.project.as_ref().and_then(|n| listed.iter().find(|p| p.0 == *n)) else { continue };
        if loaded.as_ref() != Some(entry) {
            match aib_build::Project::open(&app.assets.registry, &dir, &entry.0) {
                Ok(p) => {
                    world = p.world;
                    version = p.limits.version;
                    models = p.models;
                    heads = Arc::new(p.heads);
                    app.wear(&heads);
                    let map = p.map.filter(|m| !m.items.is_empty()).and_then(|m| crate::map_view::draw(&mut app, &m, &m.check()).ok());
                    let rooms = p.plan.filter(|l| !l.floors.is_empty()).and_then(|l| match crate::blueprint::draw(&mut app, &l.build()) {
                        Ok(i) => Some(i),
                        Err(e) => {
                            tell(News::Problem(format!("drawing the blueprint: {e:#}")));
                            None
                        }
                    });
                    plan = crate::map_view::stack(map, rooms).map(Arc::new);
                    let mut sizes = std::collections::BTreeMap::<i32, usize>::new();
                    for f in crate::inside::find(&app.assets.registry, &world, None).0 {
                        *sizes.entry(f.y).or_default() += f.cells.len();
                    }
                    // Landings and odd corners are not floors of their own.
                    let most = sizes.values().copied().max().unwrap_or(0);
                    floors = sizes.into_iter().filter(|(_, n)| n * 6 >= most).map(|(y, _)| y).collect();
                    drawn = None;
                }
                Err(e) => _ = tell(News::Problem(format!("{e:#}"))),
            }
            loaded = Some(entry.clone());
        }
        if drawn.as_ref() == Some(&now) {
            continue;
        }
        drawn = Some(now.clone());
        let model = now.model.as_ref().and_then(|n| models.get(n));
        let source = model.map(|m| crate::modeling::bench(&app.assets.registry, m));
        let world = source.as_ref().unwrap_or(&world);
        let bounds = world.bounds();
        let pieces = now.hidden.iter().filter_map(|n| world.find_piece(n)).collect();
        let mut shown = crate::view::Hidden { pieces, kinds: now.without.clone() }.leave_out(world);
        let whole = shown.clone();
        if let Some((lo, hi)) = bounds
            && now.cuts.iter().any(Option::is_some)
        {
            let side = |i: usize, all: IVec3| IVec3::from_array(std::array::from_fn(|a| now.cuts[i + a].unwrap_or(all[a])));
            shown = clip(&shown, side(0, lo), side(3, hi));
        }
        if let Err(e) = if now.lit { app.show_lit(&shown) } else { app.show(&shown) } {
            tell(News::Problem(format!("{e:#}")));
            continue;
        }
        let reg = app.assets.registry.clone();
        let shapes = Shapes::of(&reg, &app.assets.models, &shown);
        let scene = Scene {
            name: entry.0.clone(),
            model: now.model.clone().filter(|n| models.contains_key(n)),
            models: models.keys().cloned().collect(),
            plan: plan.clone(),
            shown_bounds: shown.bounds(),
            points: outline(&shown),
            blocks: world.count(),
            pieces: world.pieces(),
            kinds: world.entity_kinds(),
            lit: now.lit,
            shown,
            bounds,
            reg: reg.clone(),
            names: Arc::new(move |s| reg.format_short(s)),
            whole,
            version: version.clone(),
            heads: heads.clone(),
            floors: if model.is_some() { vec![] } else { floors.clone() },
            shapes,
        };
        if !tell(News::Scene(Box::new(scene))) {
            return;
        }
    }
}

/// A newer release, and how far installing it has come.
#[derive(Default)]
struct Update {
    looking: Option<Receiver<update::Release>>,
    found: Option<update::Release>,
    installing: Option<Receiver<Result<Vec<String>, String>>>,
    /// Said once it is done or has failed.
    note: String,
    done: bool,
}

struct Viewer {
    update: Update,
    gpu: Arc<Mutex<Renderer>>,
    want: Sender<Want>,
    news: Receiver<News>,
    asked: Want,
    projects: Vec<(String, SystemTime)>,
    /// Switch to whichever project changed last.
    follow: bool,
    scene: Option<Scene>,
    problem: Option<String>,
    pivot: Vec3,
    yaw: f32,
    pitch: f32,
    distance: f32,
    target: Option<(Target, egui::TextureId)>,
    fullbright: bool,
    drawn: Option<(Mat4, u32, u32, bool, Option<Look>)>,
    /// Shader mode, when it is on.
    look: Option<Look>,
    /// Its settings from before it was switched off.
    last_look: Option<Look>,
    /// The shader settings as saved.
    tuned: String,
    /// Shader mode is still working out its light.
    settling: bool,
    selected: Option<(IVec3, StateId)>,
    /// The block exports are pasted from, once chosen.
    origin: Option<IVec3>,
    exporting: Option<Receiver<String>>,
    exported: String,
    /// What happened to the last picture taken.
    photo: String,
    screenshot: Option<PathBuf>,
    frames: u32,
    /// Walking around as a player, instead of flying.
    walk: Option<Walker>,
    /// Where the eye is while flying like a spectator.
    spectator: Option<Vec3>,
    /// Blocks a second as a spectator. Scrolling changes it.
    speed: f32,
    /// The mouse is hidden and held, for looking around.
    captured: bool,
    /// When the mouse was last taken hold of, and how often.
    grabbed: (f64, u32),
    /// The blueprint is showing instead of the build.
    planning: bool,
    /// The blueprint on the graphics card, how much it is enlarged, and where its middle is.
    sheet: Option<(Arc<image::RgbaImage>, egui::TextureHandle)>,
    zoom: f32,
    shift: Vec2,
}

impl Viewer {
    fn plan(&self) -> Option<&Arc<image::RgbaImage>> {
        self.scene.as_ref()?.plan.as_ref()
    }

    /// Switches between the build, its blueprint and its models.
    fn sources(&mut self, ui: &mut egui::Ui) {
        let Some(s) = &self.scene else { return };
        if s.plan.is_none() && s.models.is_empty() {
            return;
        }
        let (models, has_plan) = (s.models.clone(), s.plan.is_some());
        let mut pick = None;
        ui.horizontal_wrapped(|ui| {
            if ui.selectable_label(!self.planning && self.asked.model.is_none(), "Build").clicked() {
                pick = Some((false, None));
            }
            if has_plan && ui.selectable_label(self.planning, "Blueprint").on_hover_text("B").clicked() {
                pick = Some((true, self.asked.model.clone()));
            }
            for m in &models {
                if ui.selectable_label(!self.planning && self.asked.model.as_ref() == Some(m), m).on_hover_text("Model made of display entities").clicked() {
                    pick = Some((false, Some(m.clone())));
                }
            }
        });
        if let Some((planning, model)) = pick {
            self.show_source(planning, model);
        }
    }

    fn show_source(&mut self, planning: bool, model: Option<String>) {
        self.planning = planning;
        if planning {
            self.leave();
        }
        if self.asked.model != model {
            self.leave();
            self.selected = None;
            self.asked = Want { cuts: [None; 6], model, ..self.asked.clone() };
            _ = self.want.send(self.asked.clone());
        }
    }

    fn draw_plan(&mut self, ui: &mut egui::Ui) {
        let Some(img) = self.plan().cloned() else { return };
        let (rect, r) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        if self.sheet.as_ref().is_none_or(|(i, _)| !Arc::ptr_eq(i, &img)) {
            let pixels = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], &img);
            self.sheet = Some((img.clone(), ui.ctx().load_texture("blueprint", pixels, egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear)))));
        }
        self.shift += r.drag_delta();
        if r.double_clicked() {
            (self.zoom, self.shift) = (1.0, Vec2::ZERO);
        }
        if let Some(at) = r.hover_pos() {
            let (scroll, zoom) = ui.input(|i| (i.smooth_scroll_delta().y, i.zoom_delta()));
            let to = (self.zoom * (scroll * 0.003).exp() * zoom).clamp(0.5, 12.0);
            // Keep whatever is under the pointer where it is.
            let from = at - rect.center();
            self.shift = from - (from - self.shift) * (to / self.zoom);
            self.zoom = to;
        }
        let size = Vec2::new(img.width() as f32, img.height() as f32);
        let fit = ((rect.width() - 20.0) / size.x).min((rect.height() - 20.0) / size.y);
        let place = Rect::from_center_size(rect.center() + self.shift, size * fit * self.zoom);
        let paint = ui.painter_at(rect);
        paint.rect_filled(rect, 0.0, Color32::from_gray(200));
        paint.image(self.sheet.as_ref().unwrap().1.id(), place, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    }

    fn camera(&self) -> Camera {
        if let Some(eye) = self.walk.as_ref().map(|w| w.eye()).or(self.spectator) {
            return Camera { eye, target: eye - Camera::back(self.yaw, self.pitch), up: Camera::up(self.yaw, self.pitch), projection: Projection::Perspective { fov: WALK_FOV } };
        }
        Camera { eye: self.pivot + Camera::back(self.yaw, self.pitch) * self.distance, target: self.pivot, up: Camera::up(self.yaw, self.pitch), projection: Projection::Perspective { fov: FOV } }
    }

    fn look_from(&mut self, yaw: f32, pitch: f32, aspect: f32) {
        (self.walk, self.spectator) = (None, None);
        (self.yaw, self.pitch) = (yaw, pitch);
        let Some(points) = self.scene.as_ref().map(|s| &s.points).filter(|p| !p.is_empty()) else { return };
        let c = Camera::fit(points, yaw, pitch, false, aspect);
        // The fitted view is narrower than this window's, so stand proportionally closer.
        let Projection::Perspective { fov } = c.projection else { return };
        self.pivot = c.target;
        self.distance = c.eye.distance(c.target) * (fov / 2.0).to_radians().tan() / (FOV / 2.0).to_radians().tan();
    }

    fn listen(&mut self, aspect: f32) {
        while let Ok(n) = self.news.try_recv() {
            match n {
                News::Scene(s) => {
                    let new = self.scene.as_ref().is_none_or(|o| o.name != s.name || o.model != s.model || o.points.is_empty());
                    // A plan is all there is to see until the first blocks go down.
                    let started = |s: &Scene| s.blocks > 0 || s.plan.is_none();
                    let old = self.scene.as_ref().filter(|o| o.name == s.name && o.model.is_none());
                    let redrawn = self.scene.as_ref().is_none_or(|o| o.name != s.name || o.plan.as_ref().map(Arc::as_ptr) != s.plan.as_ref().map(Arc::as_ptr));
                    if s.model.is_none() {
                        if !started(&s) {
                            self.planning |= redrawn;
                        } else if old.is_some_and(|o| !started(o)) {
                            self.planning = false;
                        }
                    }
                    self.planning &= s.plan.is_some();
                    self.scene = Some(*s);
                    self.problem = None;
                    self.drawn = None;
                    if new {
                        self.look_from(35.0, 25.0, aspect);
                    }
                    let shown = &self.scene.as_ref().unwrap().shown;
                    self.selected = self.selected.map(|(p, _)| (p, shown.get(p))).filter(|(_, s)| *s != StateId::AIR);
                }
                News::Projects(p) => self.projects = p,
                News::Problem(e) => self.problem = Some(e),
            }
        }
        if (self.follow || self.asked.project.is_none())
            && let Some((name, _)) = self.projects.first()
            && self.asked.project.as_ref() != Some(name)
        {
            self.open(name.clone());
        }
    }

    fn open(&mut self, name: String) {
        self.asked = Want { project: Some(name), cuts: [None; 6], hidden: vec![], without: vec![], lit: self.look.is_some(), model: None };
        self.planning = false;
        (self.zoom, self.shift) = (1.0, Vec2::ZERO);
        self.selected = None;
        self.origin = None;
        self.exported.clear();
        _ = self.want.send(self.asked.clone());
    }

    fn panel(&mut self, ui: &mut egui::Ui, aspect: f32) {
        ui.add_space(6.0);
        let current = self.asked.project.clone().unwrap_or("No projects yet".into());
        let mut pick = None;
        egui::ComboBox::from_id_salt("project").width(ui.available_width()).selected_text(&current).show_ui(ui, |ui| {
            for (name, _) in &self.projects {
                if ui.selectable_label(*name == current, name).clicked() {
                    pick = Some(name.clone());
                }
            }
        });
        if let Some(name) = pick {
            self.follow = false;
            self.open(name);
        }
        ui.checkbox(&mut self.follow, "Follow agent").on_hover_text("Switch to whichever project changed last");
        if let Some((lo, hi)) = self.scene.as_ref().and_then(|s| s.bounds) {
            let size = hi - lo + 1;
            if self.asked.model.is_none() {
                ui.weak(format!("{} x {} x {}, {} blocks", size.x, size.y, size.z, self.scene.as_ref().unwrap().blocks));
            }
        }
        self.sources(ui);
        if self.planning {
            self.picture_controls(ui);
            ui.separator();
            ui.weak("Drag to move, scroll to zoom, double-click to fit. B: back to the build");
            return;
        }

        ui.separator();
        ui.strong("View");
        let mut go = None;
        ui.horizontal_wrapped(|ui| {
            for (name, yaw, pitch) in [("Corner", 35.0, 25.0), ("South", 0.0, 8.0), ("East", 90.0, 8.0), ("North", 180.0, 8.0), ("West", 270.0, 8.0), ("Top", 0.0, 89.9)] {
                if ui.button(name).clicked() {
                    go = Some((yaw, pitch));
                }
            }
        });
        if let Some((yaw, pitch)) = go {
            self.look_from(yaw, pitch, aspect);
        }
        let mut spectating = self.spectator.is_some();
        if ui.checkbox(&mut spectating, "Spectator (V)").on_hover_text("Mouse looks around, scroll changes speed").changed() {
            self.toggle_spectator();
        }
        let mut walking = self.walk.is_some();
        if ui.checkbox(&mut walking, "Walk around (F)").on_hover_text("Starts on the selected block, or wherever you are looking").changed() {
            self.toggle_walk();
        }
        if let Some(w) = &mut self.walk {
            ui.checkbox(&mut w.noclip, "Walk through walls (N)");
        }

        ui.separator();
        ui.strong("Style");
        let mut style = self.look.map(|l| l.studio);
        ui.horizontal(|ui| {
            for (name, value) in [("Game", None), ("Sunny", Some(false)), ("Studio", Some(true))] {
                ui.selectable_value(&mut style, value, name);
            }
        });
        self.restyle(style);
        if let Some(look) = &mut self.look {
            ui.spacing_mut().slider_width = (ui.available_width() - 110.0).max(60.0);
            ui.horizontal(|ui| {
                ui.label("Sun");
                ui.add(egui::Slider::new(&mut look.sun[0], -180.0..=180.0).fixed_decimals(0).suffix("°"));
            });
            ui.horizontal(|ui| {
                ui.label("Height").on_hover_text("Below 0 is night");
                ui.add(egui::Slider::new(&mut look.sun[1], -40.0..=85.0).fixed_decimals(0).suffix("°"));
            });
            ui.horizontal(|ui| {
                ui.label("Water");
                for (name, value, about) in [("Mirror", Water::Reflections, "Reflects what is around it. Uses the most graphics power"), ("Plain", Water::Plain, "No reflections"), ("Smooth", Water::Smooth, "Pale shallows, deep blue further out, soft waves")] {
                    ui.selectable_value(&mut look.water, value, name).on_hover_text(about);
                }
            });
            for (name, value, about) in [
                ("Glow", &mut look.glow, "How bright light sources look"),
                ("Lamps", &mut look.lamps, "How much light sources light up their surroundings"),
                ("Bloom", &mut look.bloom, "The soft halo around bright things"),
                ("Bright", &mut look.brightness, "Brightness of the whole picture"),
                ("Color", &mut look.color, "How strong colors are"),
                ("Haze", &mut look.haze, "How much the distance fades into the sky"),
                ("Clouds", &mut look.clouds, "How cloudy the sky is"),
            ] {
                ui.horizontal(|ui| {
                    ui.label(name).on_hover_text(about);
                    ui.add(egui::Slider::new(value, 0.0..=2.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)).custom_parser(|t| t.trim_end_matches('%').trim().parse::<f64>().ok().map(|v| v / 100.0)));
                });
            }
            let usual = Look::new(look.studio, look.sun);
            if ui.add_enabled(*look != usual, egui::Button::new("Reset")).on_hover_text("Back to the usual look. Keeps the sun where it is").clicked() {
                *look = usual;
            }
            // Kept for next time, once a slider is let go.
            let now = tuning(look);
            if now != self.tuned && self.screenshot.is_none() && !ui.input(|i| i.pointer.any_down()) {
                if let Ok(d) = data_dir() {
                    _ = std::fs::write(d.join("look.txt"), &now);
                }
                self.tuned = now;
            }
        }

        if let Some(pieces) = self.scene.as_ref().map(|s| &s.pieces).filter(|p| p.len() > 1) {
            ui.separator();
            ui.strong("Pieces");
            let mut hidden = self.asked.hidden.clone();
            for (name, blocks, entities) in pieces {
                let mut on = !hidden.contains(name);
                if ui.checkbox(&mut on, name).on_hover_text(format!("{blocks} blocks, {entities} entities")).changed() {
                    hidden.retain(|n| n != name);
                    if !on {
                        hidden.push(name.clone());
                    }
                }
            }
            if hidden != self.asked.hidden {
                self.asked.hidden = hidden;
                _ = self.want.send(self.asked.clone());
            }
        }

        if let Some(kinds) = self.scene.as_ref().map(|s| &s.kinds).filter(|k| !k.is_empty()) {
            ui.separator();
            ui.strong("Entities");
            let mut without = self.asked.without.clone();
            for (kind, n) in kinds {
                let mut on = !without.contains(kind);
                let about = if kind == "shulker" { format!("{n} invisible shulkers that make display entities solid") } else { format!("{n} in this build") };
                if ui.checkbox(&mut on, entity_label(kind)).on_hover_text(about).changed() {
                    without.retain(|k| k != kind);
                    if !on {
                        without.push(kind.clone());
                    }
                }
            }
            if without != self.asked.without {
                self.asked.without = without;
                _ = self.want.send(self.asked.clone());
            }
        }

        ui.separator();
        ui.strong("Cut away");
        if let Some((lo, hi)) = self.scene.as_ref().and_then(|s| s.bounds) {
            let mut cuts = self.asked.cuts;
            ui.spacing_mut().slider_width = (ui.available_width() - 110.0).max(60.0);
            for (name, side, axis) in [("Top", 3, 1), ("Bottom", 0, 1), ("West", 0, 0), ("East", 3, 0), ("North", 0, 2), ("South", 3, 2)] {
                let i = side + axis;
                let all = if side == 0 { lo[axis] } else { hi[axis] };
                let (a, b) = (cuts[axis].unwrap_or(lo[axis]).max(lo[axis]), cuts[3 + axis].unwrap_or(hi[axis]).min(hi[axis]));
                let range = if side == 0 { lo[axis]..=b.max(lo[axis]) } else { a.min(hi[axis])..=hi[axis] };
                let mut v = cuts[i].unwrap_or(all);
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(Vec2::new(50.0, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.set_min_width(50.0);
                        ui.label(name);
                    });
                    if range.start() < range.end() && ui.add(egui::Slider::new(&mut v, range)).changed() {
                        cuts[i] = (v != all).then_some(v);
                    }
                });
            }
            let floors = self.scene.as_ref().map_or(&[][..], |s| &s.floors);
            let mut plan = false;
            if !floors.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Floor").on_hover_text("Shows one floor from above, cut at head height");
                    for (i, y) in floors.iter().enumerate() {
                        if ui.selectable_label(cuts[4] == Some(y + 1), format!("{}", i + 1)).on_hover_text(format!("y={}", y - 1)).clicked() {
                            cuts[4] = Some(y + 1);
                            plan = true;
                        }
                    }
                });
            }
            if plan {
                self.look_from(0.0, 89.9, aspect);
            }
            if ui.add_enabled(cuts != [None; 6], egui::Button::new("Show everything")).clicked() {
                cuts = [None; 6];
            }
            ui.input(|i| {
                let step = i.key_pressed(Key::PageUp) as i32 - i.key_pressed(Key::PageDown) as i32;
                if step != 0 {
                    let v = (cuts[4].unwrap_or(hi.y) + step).clamp(cuts[1].unwrap_or(lo.y), hi.y);
                    cuts[4] = (v != hi.y).then_some(v);
                }
            });
            if cuts != self.asked.cuts {
                self.asked.cuts = cuts;
                _ = self.want.send(self.asked.clone());
            }
        }

        ui.separator();
        ui.strong("Selected block");
        match (self.selected, &self.scene) {
            (Some((p, s)), Some(scene)) => {
                let text = format!("{} at ({}, {}, {})", (scene.names)(s), p.x, p.y, p.z);
                ui.add(egui::Label::new(&text).wrap());
                if scene.pieces.len() > 1 {
                    ui.weak(format!("Piece: {}", scene.shown.piece_at(p)));
                }
                if ui.button("Copy for chat").clicked() {
                    ui.ctx().copy_text(format!("In \"{}\": {text}", scene.name));
                }
            }
            _ => _ = ui.weak("Click a block"),
        }

        self.picture_controls(ui);
        if self.asked.model.is_none() {
            self.export_controls(ui);
        }

        ui.separator();
        egui::CollapsingHeader::new("Controls").show(ui, |ui| {
        egui::Grid::new("help").num_columns(2).show(ui, |ui| {
            for (a, b) in [("Drag", "Orbit"), ("Right-drag", "Look around"), ("Middle-drag", "Slide"), ("Scroll", "Zoom"), ("W A S D", "Fly"), ("Space / Shift", "Up / down"), ("Ctrl", "Faster"), ("Double-click", "Orbit that block"), ("Page Up / Down", "Top layer"), ("H", "Fullbright"), ("G", "Next style"), ("F2", "Copy picture"), ("V", "Spectator"), ("F", "Walk"), ("N", "Walk through walls"), ("B", "Blueprint")] {
                ui.weak(a);
                ui.weak(b);
                ui.end_row();
            }
        });
        });
    }

    fn picture_controls(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.strong("Picture");
        ui.horizontal_wrapped(|ui| {
            let (label, about) = if self.planning { ("Take blueprint picture", "The whole drawing. Copies it to the clipboard and saves it") } else { ("Take 1920x1080 picture", "From where you are now, in the style you are using. Copies it to the clipboard and saves it") };
            if ui.add_enabled(self.scene.is_some(), egui::Button::new(label)).on_hover_text(about).clicked() {
                self.take_photo(Some(ui.ctx()));
            }
            if ui.button("Open folder").clicked()
                && let Err(e) = files::pictures().and_then(|d| files::open_folder(&d))
            {
                self.photo = format!("Could not open the folder: {e:#}");
            }
        });
        if !self.photo.is_empty() {
            ui.add(egui::Label::new(&self.photo).wrap());
        }
    }

    fn export_controls(&mut self, ui: &mut egui::Ui) {
        let Some(scene) = &self.scene else { return };
        ui.separator();
        ui.strong("Export");
        match self.origin {
            Some(p) => ui.label(format!("Pastes from ({}, {}, {})", p.x, p.y, p.z)),
            None => ui.weak("Pastes from the middle of the base"),
        };
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(self.selected.is_some(), egui::Button::new("Use selected block")).on_hover_text("This block lands where you stand when you paste").clicked() {
                self.origin = self.selected.map(|(p, _)| p);
            }
            if self.origin.is_some() && ui.button("Reset").clicked() {
                self.origin = None;
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (label, format, about) in [(".schem", Some(Format::Schem), "For WorldEdit"), ("FAWE", Some(Format::Fawe), "A .schem for FastAsyncWorldEdit servers"), (".litematic", Some(Format::Litematic), "For Litematica"), ("World", None, "A new world with only this build in it")] {
                if ui.add_enabled(self.exporting.is_none() && scene.whole.count() > 0, egui::Button::new(label)).on_hover_text(format!("{about}. Hidden pieces are left out.")).clicked() {
                    let (tell, hear) = channel();
                    let (world, heads, reg, name, origin, version) = (scene.whole.clone(), scene.heads.clone(), scene.reg.clone(), scene.name.clone(), self.origin, scene.version.clone());
                    let ctx = ui.ctx().clone();
                    std::thread::spawn(move || {
                        let Some(format) = format else {
                            let r = files::export_world(&reg, &world, &heads, &name, &Options { ground: None, spawn: None }, version.as_deref(), None);
                            _ = tell.send(r.map_or_else(|e| format!("Not exported: {e:#}"), |(path, how)| format!("Saved {}\n{how}", path.file_name().unwrap_or_default().to_string_lossy())));
                            ctx.request_repaint();
                            return;
                        };
                        let r = files::export(&reg, &world, &heads, &name, format, origin, version.as_deref(), None);
                        _ = tell.send(match r {
                            Ok((path, _, e)) => format!("Saved {}\n{}", path.file_name().unwrap_or_default().to_string_lossy(), files::how(&path, format, &e, files::breaking(&reg, &world))),
                            Err(e) => format!("Not exported: {e:#}"),
                        });
                        ctx.request_repaint();
                    });
                    self.exporting = Some(hear);
                    self.exported = "Exporting...".into();
                }
            }
            if ui.button("Open folder").clicked()
                && let Err(e) = files::folder().and_then(|d| files::open_folder(&d))
            {
                self.exported = format!("Could not open the folder: {e:#}");
            }
        });
        if let Some(done) = self.exporting.as_ref().and_then(|r| r.try_recv().ok()) {
            self.exported = done;
            self.exporting = None;
        }
        if !self.exported.is_empty() {
            ui.add(egui::Label::new(&self.exported).wrap());
        }
    }

    fn restyle(&mut self, style: Option<bool>) {
        if style == self.look.map(|l| l.studio) {
            return;
        }
        let sun = self.look.or(self.last_look).map_or([(self.yaw - 50.0 + 180.0).rem_euclid(360.0) - 180.0, 36.0], |l| l.sun);
        let kept = self.look.or(self.last_look).unwrap_or(tuned(&self.tuned, Look::new(false, sun)));
        self.last_look = Some(kept);
        self.look = style.map(|studio| Look { studio, sun, ..kept });
        if self.look.is_some() && !self.asked.lit {
            self.asked.lit = true;
            _ = self.want.send(self.asked.clone());
        }
    }

    /// Goes back to orbiting, with the eye where it is.
    fn leave(&mut self) {
        if self.walk.is_some() || self.spectator.is_some() {
            self.pivot = self.camera().eye - Camera::back(self.yaw, self.pitch) * self.distance;
            (self.walk, self.spectator) = (None, None);
        }
    }

    fn toggle_spectator(&mut self) {
        let eye = self.camera().eye;
        let on = self.spectator.is_none() && self.scene.is_some();
        self.leave();
        self.spectator = on.then_some(eye);
    }

    /// Level flight whatever the pitch, through blocks, stopping the moment the keys are let go.
    fn spectate(&mut self, ui: &egui::Ui) {
        let (motion, go, scroll, dt, leave) = ui.input(|i| {
            let key = |k| i.key_down(k) as i32 as f32;
            let back = Camera::back(self.yaw, 0.0);
            let right = Vec3::Y.cross(back);
            let level = (right * (key(Key::D) - key(Key::A)) - back * (key(Key::W) - key(Key::S))).normalize_or_zero();
            let go = level + Vec3::Y * (key(Key::Space) - i.modifiers.shift as i32 as f32);
            // Shift turns scrolling sideways, and Ctrl turns it into a zoom gesture.
            let scroll = (i.smooth_scroll_delta().x + i.smooth_scroll_delta().y) * 0.003 + i.zoom_delta().ln();
            let leave = i.key_pressed(Key::Escape);
            (i.pointer.motion().unwrap_or_default(), go * if i.modifiers.ctrl { 3.0 } else { 1.0 }, scroll, i.stable_dt.min(0.1), leave)
        });
        if leave {
            return self.leave();
        }
        if self.captured {
            self.yaw -= motion.x * 0.12;
            self.pitch = (self.pitch + motion.y * 0.12).clamp(-89.9, 89.9);
        }
        self.speed = (self.speed * scroll.exp()).clamp(1.0, 200.0);
        if let Some(eye) = &mut self.spectator
            && go != Vec3::ZERO
        {
            *eye += go * self.speed * dt;
            ui.ctx().request_repaint();
        }
    }

    fn toggle_walk(&mut self) {
        if self.walk.is_some() {
            return self.leave();
        }
        let Some(s) = &self.scene else { return };
        let Some((lo, hi)) = s.shown_bounds else { return };
        let eye = self.camera().eye;
        let here = eye - Vec3::Y * 1.62;
        let inside = eye.cmpge(lo.as_vec3()).all() && eye.cmple(hi.as_vec3() + 1.0).all();
        self.walk = Some(if let Some((p, _)) = self.selected {
            Walker::on(&s.shapes, &s.shown, p)
        } else if inside && Walker::fits(&s.shapes, &s.shown, here) {
            Walker::new(here)
        } else {
            let seen = raycast(&s.shown, (lo, hi), eye, -Camera::back(self.yaw, self.pitch));
            Walker::on(&s.shapes, &s.shown, seen.map_or(IVec3::new((lo.x + hi.x) / 2, lo.y, (lo.z + hi.z) / 2), |(p, _)| p))
        });
        self.spectator = None;
        // Look ahead rather than at the floor.
        self.pitch = self.pitch.clamp(-20.0, 20.0);
    }

    fn walk(&mut self, ui: &egui::Ui) {
        let (motion, keys, dt, leave) = ui.input(|i| {
            let key = |k| i.key_down(k) as i32 as f32;
            let back = Camera::back(self.yaw, 0.0);
            let right = Vec3::Y.cross(back);
            let go = (right * (key(Key::D) - key(Key::A)) - back * (key(Key::W) - key(Key::S))).normalize_or_zero();
            let keys = Input { go, jump: i.key_down(Key::Space), slow: i.modifiers.shift, fast: i.modifiers.ctrl };
            (i.pointer.motion().unwrap_or_default(), keys, i.stable_dt.min(0.05), i.key_pressed(Key::Escape))
        });
        if leave {
            self.toggle_walk();
            return;
        }
        if self.captured {
            self.yaw -= motion.x * 0.12;
            self.pitch = (self.pitch + motion.y * 0.12).clamp(-89.9, 89.9);
        }
        let (Some(w), Some(s)) = (&mut self.walk, &self.scene) else { return };
        w.noclip ^= ui.input(|i| i.key_pressed(Key::N));
        let ground = s.bounds.map_or(0.0, |b| b.0.y as f32);
        if w.step(&s.shapes, &s.shown, ground, keys, dt) || keys.go != Vec3::ZERO || keys.jump {
            ui.ctx().request_repaint();
        }
    }

    fn navigate(&mut self, ui: &egui::Ui, r: &egui::Response) {
        let typing = ui.ctx().memory(|m| m.focused().is_some());
        if !typing && ui.input(|i| i.key_pressed(Key::F)) {
            self.toggle_walk();
        }
        if !typing && ui.input(|i| i.key_pressed(Key::V)) {
            self.toggle_spectator();
        }
        if !typing {
            self.switches(ui);
        }
        if self.spectator.is_some() {
            return self.spectate(ui);
        }
        if self.walk.is_some() {
            return self.walk(ui);
        }
        let look = 0.25;
        let d = r.drag_delta();
        if r.dragged_by(PointerButton::Primary) {
            self.yaw -= d.x * look;
            self.pitch = (self.pitch + d.y * look).clamp(-89.9, 89.9);
        }
        if r.dragged_by(PointerButton::Secondary) {
            let eye = self.camera().eye;
            self.yaw -= d.x * look;
            self.pitch = (self.pitch + d.y * look).clamp(-89.9, 89.9);
            self.pivot = eye - Camera::back(self.yaw, self.pitch) * self.distance;
        }
        let back = Camera::back(self.yaw, self.pitch);
        let right = Vec3::Y.cross(back).normalize();
        if r.dragged_by(PointerButton::Middle) {
            let scale = 2.0 * self.distance * (FOV / 2.0).to_radians().tan() / r.rect.height();
            self.pivot += (back.cross(right) * d.y - right * d.x) * scale;
        }
        if r.hovered() {
            // Holding Shift turns scrolling sideways and holding Ctrl turns it into a zoom gesture.
            let (scroll, zoom) = ui.input(|i| (i.smooth_scroll_delta().x + i.smooth_scroll_delta().y, i.zoom_delta()));
            self.distance = (self.distance * (-scroll * 0.003).exp() / zoom).clamp(0.5, 20_000.0);
        }
        // Typing in a control must not move the camera.
        if !typing {
            let (go, dt) = ui.input(|i| {
                let key = |k| i.key_down(k) as i32 as f32;
                let ahead = Vec3::new(-back.x, 0.0, -back.z).normalize_or_zero();
                let go = ahead * (key(Key::W) - key(Key::S)) + right * (key(Key::D) - key(Key::A)) + Vec3::Y * (key(Key::Space) - i.modifiers.shift as i32 as f32);
                (go.normalize_or_zero() * if i.modifiers.ctrl { 40.0 } else { 12.0 }, i.stable_dt.min(0.1))
            });
            if go != Vec3::ZERO {
                self.pivot += go * dt;
                ui.ctx().request_repaint();
            }
        }
    }

    /// Saves what the window shows, without the panel or markers, and copies it when there is a clipboard to use.
    fn take_photo(&mut self, copy: Option<&egui::Context>) {
        self.photo = match self.photo_file() {
            Ok((p, img)) => {
                if let Some(ctx) = copy {
                    ctx.copy_image(egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw()));
                }
                format!("{} {}", if copy.is_some() { "Copied, and saved as" } else { "Saved" }, p.file_name().unwrap_or_default().to_string_lossy())
            }
            Err(e) => format!("Not saved: {e:#}"),
        };
    }

    fn photo_file(&mut self) -> Result<(PathBuf, image::RgbaImage)> {
        const SIZE: (u32, u32) = (1920, 1080);
        let scene = self.scene.as_ref().context("no project is open")?;
        if let (true, Some(plan)) = (self.planning, &scene.plan) {
            return Ok((files::save_picture(plan, &format!("{} blueprint", scene.name))?, (**plan).clone()));
        }
        let mut camera = self.camera();
        // A window wider than the picture would lose its sides, so widen the view to keep them.
        if let (Projection::Perspective { fov }, Some((_, w, h, ..))) = (&mut camera.projection, self.drawn) {
            let wider = (w as f32 / h as f32) / (SIZE.0 as f32 / SIZE.1 as f32);
            *fov = 2.0 * ((*fov / 2.0).to_radians().tan() * wider.max(1.0)).atan().to_degrees();
        }
        let mut gpu = self.gpu.lock().unwrap();
        let img = match self.look.filter(|_| scene.lit) {
            Some(look) => {
                let target = gpu.target(SIZE.0, SIZE.1);
                while gpu.draw_live(&camera, &look, &target)? {}
                gpu.picture(&target)?
            }
            None => gpu.render_lit(&camera, SIZE.0, SIZE.1, SKY, self.fullbright)?,
        };
        Ok((files::save_picture(&img, &scene.name)?, img))
    }

    fn switches(&mut self, ui: &egui::Ui) {
        if ui.input(|i| i.key_pressed(Key::F2)) {
            self.take_photo(Some(ui.ctx()));
        }
        self.fullbright ^= ui.input(|i| i.key_pressed(Key::H));
        if ui.input(|i| i.key_pressed(Key::G)) {
            self.restyle(match self.look.map(|l| l.studio) {
                None => Some(false),
                Some(false) => Some(true),
                Some(true) => None,
            });
        }
    }

    /// Holds the mouse while walking or spectating, and lets go afterwards.
    fn hold_mouse(&mut self, ctx: &egui::Context, middle: Pos2) {
        // The self-test must not take the mouse away from whoever is using the computer.
        // In another window the mouse is free, and coming back takes hold of it again.
        let here = ctx.input(|i| i.viewport().focused != Some(false));
        let want = here && (self.walk.is_some() || self.spectator.is_some()) && self.screenshot.is_none();
        if want {
            // Without this egui shows its own cursor again whenever the mouse comes back.
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }
        // Movement only arrives once the window has noticed the mouse in it, which can fail when
        // coming back from another window. Take hold again until it has.
        let now = ctx.input(|i| i.time);
        let missing = want && !ctx.input(|i| i.pointer.has_pointer());
        let lost = missing && now - self.grabbed.0 > 0.1;
        if missing {
            ctx.request_repaint();
        }
        if want == self.captured && !lost {
            return;
        }
        self.captured = want;
        use egui::{CursorGrab, ViewportCommand::{CursorGrab as Grab, CursorPosition, CursorVisible}};
        if want {
            self.grabbed = (now, self.grabbed.1 + 1);
            // The mouse cannot be placed while it is held, and only a new place counts as moving.
            ctx.send_viewport_cmd(Grab(CursorGrab::None));
            ctx.send_viewport_cmd(CursorPosition(middle + Vec2::splat((self.grabbed.1 % 5) as f32 * 3.0)));
        }
        ctx.send_viewport_cmd(Grab(if want { CursorGrab::Locked } else { CursorGrab::None }));
        ctx.send_viewport_cmd(CursorVisible(!want));
    }

    fn block_at(&self, at: Pos2, rect: Rect, m: Mat4) -> Option<(IVec3, StateId)> {
        let s = self.scene.as_ref()?;
        let n = (at - rect.min) / rect.size() * 2.0 - Vec2::splat(1.0);
        let eye = self.camera().eye;
        let far = m.inverse().project_point3(Vec3::new(n.x, -n.y, 0.001));
        raycast(&s.shown, s.shown_bounds?, eye, (far - eye).normalize())
    }

    fn picture(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) -> Result<()> {
        let (rect, r) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        self.navigate(ui, &r);
        self.hold_mouse(ui.ctx(), rect.center());
        let aspect = rect.width() / rect.height().max(1.0);
        let m = self.camera().matrix(aspect);
        if self.walk.is_some() || self.spectator.is_some() {
            if self.captured && ui.input(|i| i.pointer.primary_pressed()) {
                self.selected = self.block_at(rect.center(), rect, m);
            }
        } else if let Some(at) = r.interact_pointer_pos()
            && (r.clicked() || r.double_clicked())
        {
            self.selected = self.block_at(at, rect, m);
            if let (true, Some((p, _))) = (r.double_clicked(), self.selected) {
                let eye = self.camera().eye;
                self.pivot = p.as_vec3() + 0.5;
                let back = eye - self.pivot;
                self.distance = back.length().max(0.5);
                let back = back.normalize_or(Vec3::Z);
                self.pitch = back.y.clamp(-1.0, 1.0).asin().to_degrees();
                self.yaw = back.x.atan2(back.z).to_degrees();
            }
        }
        if self.scene.is_none() {
            let text = self.problem.clone().unwrap_or(if self.projects.is_empty() { "Loading Minecraft's blocks...".into() } else { "Opening the project...".into() });
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, text, egui::FontId::proportional(18.0), ui.visuals().text_color());
            return Ok(());
        }
        let look = self.look.filter(|_| self.scene.as_ref().is_some_and(|s| s.lit));
        // Twice the window's resolution, averaged down when shown. Shader mode smooths edges itself.
        let scale = (ui.ctx().pixels_per_point() * if look.is_some() { 1.0 } else { 2.0 }).min(8192.0 / rect.width().max(rect.height()).max(1.0));
        let (w, h) = (((rect.width() * scale) as u32).max(2), ((rect.height() * scale) as u32).max(2));
        let state = frame.wgpu_render_state().context("the window has no graphics device")?;
        let mut gpu = self.gpu.lock().unwrap();
        if self.target.as_ref().is_none_or(|(t, _)| (t.width, t.height) != (w, h)) {
            let t = gpu.target(w, h);
            let view = t.color.create_view(&Default::default());
            let mut ui_gpu = state.renderer.write();
            let id = match &self.target {
                Some((_, id)) => {
                    ui_gpu.update_egui_texture_from_wgpu_texture(&gpu.device, &view, wgpu::FilterMode::Linear, *id);
                    *id
                }
                None => ui_gpu.register_native_texture(&gpu.device, &view, wgpu::FilterMode::Linear),
            };
            self.target = Some((t, id));
        }
        let (target, id) = self.target.as_ref().unwrap();
        let m = self.camera().matrix(w as f32 / h as f32);
        let now = Some((m, w, h, self.fullbright, look));
        let camera = self.camera();
        if let Some(look) = look {
            if self.drawn != now || self.settling {
                let start = std::time::Instant::now();
                self.settling = gpu.draw_live(&camera, &look, target)?;
                if self.settling {
                    ui.ctx().request_repaint();
                }
                if self.screenshot.is_some() {
                    gpu.device.poll(eframe::wgpu::PollType::wait_indefinitely())?;
                    eprintln!("shader frame {w}x{h}: {:.1} ms{}", start.elapsed().as_secs_f32() * 1000.0, if self.settling { ", settling" } else { "" });
                }
            }
        } else if self.drawn != now {
            gpu.draw(&camera, target, SKY, self.fullbright)?;
        }
        self.drawn = now;
        drop(gpu);
        ui.painter().image(*id, rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        if let Some((p, _)) = self.selected {
            self.outline_block(&ui.painter_at(rect), rect, m, p);
        }
        let hint = match (&self.walk, self.spectator) {
            (Some(w), _) if w.noclip => Some("Walking through walls. N: stop at walls, F or Esc: orbit".to_string()),
            (Some(_), _) => Some("Walking. N: go through walls, F or Esc: orbit".to_string()),
            (_, Some(_)) => Some(format!("Spectator, {:.0} blocks a second. Scroll: speed, V or Esc: orbit", self.speed)),
            _ => None,
        };
        if let Some(text) = hint {
            let paint = ui.painter_at(rect);
            for (width, color) in [(3.0, Color32::BLACK), (1.0, Color32::WHITE)] {
                for d in [Vec2::X, Vec2::Y] {
                    paint.line_segment([rect.center() - d * 7.0, rect.center() + d * 7.0], Stroke::new(width, color));
                }
            }
            let at = rect.center_bottom() - Vec2::Y * 14.0;
            let font = egui::FontId::proportional(14.0);
            paint.text(at + Vec2::splat(1.0), egui::Align2::CENTER_BOTTOM, &text, font.clone(), Color32::BLACK);
            paint.text(at, egui::Align2::CENTER_BOTTOM, text, font, Color32::WHITE);
        }
        Ok(())
    }

    fn outline_block(&self, painter: &egui::Painter, rect: Rect, m: Mat4, p: IVec3) {
        let at = |i: usize| {
            let c = m * (p.as_vec3() + Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2) as f32)).extend(1.0);
            (c.w > 0.05).then(|| rect.min + Vec2::new((c.x / c.w + 1.0) / 2.0 * rect.width(), (1.0 - c.y / c.w) / 2.0 * rect.height()))
        };
        for a in 0..8usize {
            for b in [1, 2, 4].map(|bit| a | bit).into_iter().filter(|b| *b != a) {
                if let (Some(a), Some(b)) = (at(a), at(b)) {
                    painter.line_segment([a, b], Stroke::new(3.0, Color32::BLACK));
                    painter.line_segment([a, b], Stroke::new(1.5, Color32::WHITE));
                }
            }
        }
    }
}

impl eframe::App for Viewer {
    /// The self-test clicks like a person would, so the whole path from mouse to block is checked.
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        if self.screenshot.is_none() {
            return;
        }
        match self.frames {
            175 | 185 => input.events.push(egui::Event::ModifiersChanged(egui::Modifiers { shift: self.frames == 175, ..Default::default() })),
            190 | 200 => input.events.push(egui::Event::Key { key: Key::Space, physical_key: None, pressed: self.frames == 190, repeat: false, modifiers: Default::default() }),
            220 | 222 => input.events.push(egui::Event::Key { key: Key::G, physical_key: None, pressed: self.frames == 220, repeat: false, modifiers: Default::default() }),
            486 | 498 => input.events.push(egui::Event::Key { key: Key::V, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }),
            488 | 492 => input.events.push(egui::Event::Key { key: Key::W, physical_key: None, pressed: self.frames == 488, repeat: false, modifiers: Default::default() }),
            448 | 480 => input.events.push(egui::Event::Key { key: if self.frames == 448 { Key::F } else { Key::N }, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }),
            449 | 478 => input.events.push(egui::Event::Key { key: Key::W, physical_key: None, pressed: self.frames == 449, repeat: false, modifiers: Default::default() }),
            207 => input.events.push(egui::Event::Key { key: Key::H, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }),
            _ => {}
        }
        if !(150..=156).contains(&self.frames) {
            return;
        }
        let all = ctx.content_rect();
        let pos = Pos2::new((all.left() + PANEL + all.right()) / 2.0, all.center().y);
        input.events.push(egui::Event::PointerMoved(pos));
        if let 153 | 155 = self.frames {
            input.events.push(egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: self.frames == 153, modifiers: Default::default() });
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let width = PANEL;
        let all = ui.max_rect();
        let aspect = ((all.width() - width) / all.height().max(1.0)).max(0.1);
        self.listen(aspect);
        egui::Panel::left("panel").exact_size(width).resizable(false).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.panel(ui, aspect));
        });
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
            if !ui.ctx().memory(|m| m.focused().is_some()) && ui.input(|i| i.key_pressed(Key::B)) && self.plan().is_some() {
                self.show_source(!self.planning, self.asked.model.clone());
            }
            if self.planning {
                if ui.input(|i| i.key_pressed(Key::F2)) {
                    self.take_photo(Some(ui.ctx()));
                }
                self.hold_mouse(ui.ctx(), Pos2::ZERO);
                self.draw_plan(ui);
            } else if let Err(e) = self.picture(ui, frame) {
                self.problem = Some(format!("{e:#}"));
            }
            if let (Some(e), Some(_)) = (&self.problem, &self.scene) {
                ui.painter().text(ui.max_rect().left_top() + Vec2::splat(8.0), egui::Align2::LEFT_TOP, e, egui::FontId::proportional(14.0), Color32::DARK_RED);
            }
        });
        self.offer_update(ui.ctx());
        self.save_screenshot(ui.ctx());
    }
}

impl Viewer {
    /// Shows that a new version is out, with buttons to install or skip it.
    fn offer_update(&mut self, ctx: &egui::Context) {
        let project = self.asked.project.clone();
        let u = &mut self.update;
        if let Some(r) = u.looking.as_ref().and_then(|l| l.try_recv().ok()) {
            u.found = Some(r);
        }
        let Some(r) = u.found.clone() else { return };
        let dir = update::folder();
        if let Some(result) = u.installing.as_ref().and_then(|i| i.try_recv().ok()) {
            u.installing = None;
            match result {
                Ok(kept) if kept.is_empty() => {
                    let opened = dir.as_ref().map(|d| update::restart(d, project.as_deref()));
                    if let Some(Ok(())) = opened {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    u.done = true;
                    u.note = "Installed. Open AIBuilder again to use it.".into();
                }
                Ok(kept) => {
                    u.done = true;
                    u.note = format!("Installed. You have edited {}, so your version was kept. The new one is beside it in the prompts folder, with \"new-\" in front of its name.", kept.join(" and "));
                }
                Err(e) => u.note = format!("The update failed: {e}"),
            }
        }
        let mut close = false;
        egui::Window::new(format!("AIBuilder {} is available", r.version)).anchor(egui::Align2::RIGHT_TOP, [-12.0, 12.0]).collapsible(false).resizable(false).default_width(300.0).show(ctx, |ui| {
            ui.set_max_width(300.0);
            if u.installing.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Installing...");
                });
                return;
            }
            if !u.note.is_empty() {
                ui.label(&u.note);
            }
            if u.done {
                ui.horizontal(|ui| {
                    if ui.button("Restart").clicked() {
                        match dir.as_ref().map(|d| update::restart(d, project.as_deref())) {
                            Some(Err(e)) => u.note = format!("Could not restart: {e}"),
                            _ => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                        }
                    }
                    close = ui.button("Later").clicked();
                });
                return;
            }
            if u.note.is_empty() {
                ui.label(if dir.is_some() { "Restart your AI apps afterwards so they use it too." } else { "This copy was built from source. Pull and build again to update." });
            }
            ui.horizontal(|ui| {
                let install = ui.add_enabled(dir.is_some(), egui::Button::new("Install")).clicked();
                // Lets a test go through the whole update without a mouse.
                #[cfg(debug_assertions)]
                let install = install || u.note.is_empty() && std::env::var_os("AIBUILDER_UPDATE_NOW").is_some();
                if let Some(d) = &dir && install {
                    let (tell, heard) = channel();
                    let (r, d, ctx) = (r.clone(), d.clone(), ctx.clone());
                    std::thread::spawn(move || {
                        _ = tell.send(update::install(&r, &d).map_err(|e| format!("{e:#}")));
                        ctx.request_repaint();
                    });
                    u.installing = Some(heard);
                }
                if ui.button("What's new").clicked() && let Err(e) = crate::files::open(r.page.as_ref()) {
                    u.note = format!("Could not open the page: {e}");
                }
                if ui.button("Skip this update").clicked() {
                    match data_dir().and_then(|d| update::skip(&d, &r)) {
                        Ok(()) => close = true,
                        Err(e) => u.note = format!("Could not save that: {e}"),
                    }
                }
                close |= ui.button("Later").clicked();
            });
        });
        if close {
            u.found = None;
        }
    }

    /// For checking the window itself: saves a picture of it, then one with the top half cut
    /// away and the middle of the view clicked. Then flies down and up, and closes.
    fn save_screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = self.screenshot.clone() else { return };
        ctx.request_repaint();
        self.frames += self.scene.is_some() as u32;
        let save = |path: PathBuf| {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |s| {
                let bytes: Vec<u8> = s.pixels().iter().flat_map(|p| p.to_array()).collect();
                let saved = image::RgbaImage::from_raw(s.resolution()[0] as u32, s.resolution()[1] as u32, bytes).map(|i| i.save(&path));
                eprintln!("{}: {saved:?}", path.display());
            })));
        };
        match self.frames {
            20 => save(path),
            40 => {
                if let Some((lo, hi)) = self.scene.as_ref().and_then(|s| s.bounds) {
                    self.asked.cuts[4] = Some((lo.y + hi.y) / 2);
                    _ = self.want.send(self.asked.clone());
                }
            }
            // Fit what is left, so the click below lands on it.
            140 => {
                if let Some((_, w, h, ..)) = self.drawn {
                    self.look_from(35.0, 25.0, w as f32 / h as f32);
                }
            }
            170 => save(path.with_extension("cut.png")),
            174 | 188 | 205 => eprintln!("height {}", self.pivot.y),
            212 => save(path.with_extension("bright.png")),
            // Turning all the way round shows what a moving view costs.
            301..=330 => self.yaw += 12.0,
            // Pictures in both styles, only when checking away from the user's own folder.
            214 | 342 if std::env::var_os("AIBUILDER_DATA").is_some() => {
                self.take_photo(None);
                eprintln!("photo: {}", self.photo);
            }
            340 => save(path.with_extension("sunny.png")),
            350 => self.distance *= 3.0,
            360 => save(path.with_extension("far.png")),
            362 => self.look = None,
            372 => save(path.with_extension("far_game.png")),
            380 => {
                self.distance /= 3.0;
                self.look = Some(Look::new(true, [-35.0, 40.0]));
            }
            400 => save(path.with_extension("studio.png")),
            402 => self.look = Some(Look::new(false, [-35.0, -30.0])),
            422 => save(path.with_extension("night.png")),
            424 => self.look = Some(Look::new(false, [60.0, 8.0])),
            444 => save(path.with_extension("golden.png")),
            446 => self.look = None,
            450 | 479 | 484 => eprintln!("walking {:?}", self.walk.as_ref().map(|w| (w.feet, w.noclip))),
            482 => save(path.with_extension("walk.png")),
            // Flies ahead at one height, then stays put once the key is up.
            487 | 493 | 497 | 499 => eprintln!("spectating {:?}, eye {}", self.spectator.is_some(), self.camera().eye),
            495 => save(path.with_extension("spectate.png")),
            // The blueprint and the first model, where the project has them.
            500 if self.plan().is_some() => self.show_source(true, None),
            512 if self.planning => save(path.with_extension("plan.png")),
            514 => {
                let model = self.scene.as_ref().and_then(|s| s.models.first().cloned());
                self.show_source(false, model);
            }
            580 if self.asked.model.is_some() => save(path.with_extension("model.png")),
            600 => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            _ => {}
        }
    }
}

/// Hides the console Windows opens when the program is started by double-clicking it.
#[cfg(windows)]
fn hide_own_console() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
        fn FreeConsole() -> i32;
    }
    let mut list = [0u32; 2];
    // SAFETY: the list is valid for the length passed, and neither call has other requirements.
    unsafe {
        if GetConsoleProcessList(list.as_mut_ptr(), 2) == 1 {
            FreeConsole();
        }
    }
}

pub fn run(project: Option<String>, screenshot: Option<PathBuf>) -> Result<()> {
    #[cfg(windows)]
    hide_own_console();
    let gpu = Renderer::new()?;
    let setup = egui_wgpu::WgpuSetup::Existing(egui_wgpu::WgpuSetupExisting { instance: gpu.instance.clone(), adapter: gpu.gpu.clone(), device: gpu.device.clone(), queue: gpu.queue.clone() });
    let gpu = Arc::new(Mutex::new(gpu));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("AIBuilder").with_inner_size([1280.0, 800.0]),
        wgpu_options: egui_wgpu::WgpuConfiguration { wgpu_setup: setup, ..Default::default() },
        ..Default::default()
    };
    let dir = data_dir()?.join("projects");
    eframe::run_native(
        "AIBuilder",
        options,
        Box::new(move |cc| {
            let ((want, wanted), (news, heard)) = (channel(), channel());
            let (ctx, shared) = (cc.egui_ctx.clone(), gpu.clone());
            std::thread::spawn(move || work(shared, dir, wanted, news, ctx));
            let asked = Want { project, cuts: [None; 6], hidden: vec![], without: vec![], lit: false, model: None };
            want.send(asked.clone()).ok();
            update::clean();
            let look = screenshot.is_none() || cfg!(debug_assertions) && std::env::var_os("AIBUILDER_UPDATE_URL").is_some();
            let looking = look.then(|| {
                let (tell, heard) = channel();
                let ctx = cc.egui_ctx.clone();
                // Being offline is no reason to bother anyone.
                std::thread::spawn(move || {
                    if let Some(r) = data_dir().and_then(|d| update::check(&d)).ok().flatten() {
                        _ = tell.send(r);
                        ctx.request_repaint();
                    }
                });
                heard
            });
            Ok(Box::new(Viewer {
                update: Update { looking, ..Default::default() },
                gpu,
                want,
                news: heard,
                follow: asked.project.is_none(),
                asked,
                projects: vec![],
                scene: None,
                problem: None,
                pivot: Vec3::ZERO,
                yaw: 35.0,
                pitch: 25.0,
                distance: 30.0,
                target: None,
                fullbright: false,
                drawn: None,
                look: None,
                last_look: None,
                tuned: if screenshot.is_some() { String::new() } else { data_dir().ok().and_then(|d| std::fs::read_to_string(d.join("look.txt")).ok()).unwrap_or_default() },
                settling: false,
                selected: None,
            origin: None,
            exporting: None,
            exported: String::new(),
            photo: String::new(),
                screenshot,
                frames: 0,
                walk: None, spectator: None, speed: 12.0,
                captured: false,
                grabbed: (0.0, 0),
                planning: false,
                sheet: None,
                zoom: 1.0,
                shift: Vec2::ZERO,
            }))
        }),
    )
    .map_err(|e| anyhow!("opening the window: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Moves smoothly past the build and saves the frames where part of the picture flashes.
    /// Run with AIB_FLICKER set to "folder|project".
    #[test]
    #[ignore]
    fn nothing_flashes_while_moving() {
        let place = std::env::var("AIB_FLICKER").unwrap();
        let (dir, name) = place.split_once('|').unwrap();
        let mut app = App::load().unwrap();
        let world = aib_build::Project::open(&app.assets.registry, Path::new(dir), name).unwrap().world;
        app.show_lit(&world).unwrap();
        let (lo, hi) = world.bounds().unwrap();
        let (mid, size) = ((lo + hi).as_vec3() / 2.0, (hi - lo).as_vec3());
        let mut gpu = app.gpu.as_ref().unwrap().lock().unwrap();
        let (w, h, cell) = (960usize, 600usize, 24usize);
        let t = gpu.target(w as u32, h as u32);
        for (sun, studio) in [(36.0, false), (-40.0, false)] {
            let look = Look::new(studio, [-110.0, sun]);
            for (label, away, pitch) in [("far", 1.1, 22.0), ("near", 0.55, 12.0), ("low", 0.7, 3.0), ("inside", 0.12, 5.0)] {
                let mut frames: Vec<(image::RgbaImage, Vec<f32>)> = vec![];
                let (mut worst, mut flashes) = ((0.0f32, 0, 0), 0);
                for i in 0..160 {
                    let yaw = 20.0 + i as f32 * 0.15;
                    let c = Camera { eye: mid + Camera::back(yaw, pitch) * size.length() * away, target: mid, up: Camera::up(yaw, pitch), projection: Projection::Perspective { fov: FOV } };
                    while gpu.draw_live(&c, &look, &t).unwrap() {}
                    let img = gpu.picture(&t).unwrap();
                    let mut cells = vec![0.0f32; (w / cell) * (h / cell)];
                    for (x, y, p) in img.enumerate_pixels() {
                        cells[y as usize / cell * (w / cell) + x as usize / cell] += p.0[..3].iter().map(|v| *v as f32).sum::<f32>() / (3 * cell * cell) as f32;
                    }
                    frames.push((img, cells));
                    if frames.len() > 3 { frames.remove(0); }
                    if let [a, b, c] = &frames[..] {
                        for k in 0..b.1.len() {
                            // Up and straight back down, or the other way round.
                            let (u, v) = (b.1[k] - a.1[k], b.1[k] - c.1[k]);
                            let jump = if u * v > 0.0 { u.abs().min(v.abs()) } else { 0.0 };
                            flashes += (jump > 4.0) as usize;
                            if jump > worst.0 {
                                worst = (jump, i, k);
                                if jump > 4.0 {
                                    for (n, f) in [("a", a), ("b", b)] { f.0.save(Path::new(dir).join(format!("flash_{label}_{sun}_{n}.png"))).unwrap(); }
                                }
                            }
                        }
                    }
                }
                println!("sun {sun} {label}: {flashes} flashes, worst {:.1} at frame {} ({}, {})", worst.0, worst.1, worst.2 % (w / cell) * cell, worst.2 / (w / cell) * cell);
            }
        }
    }

    #[test]
    fn shader_settings_are_kept() {
        let l = Look { water: Water::Smooth, haze: 0.4, color: 1.3, ..Look::new(true, [1.0, 2.0]) };
        assert_eq!(tuned(&tuning(&l), Look::new(true, [1.0, 2.0])), l);
        assert_eq!(tuned("haze nonsense\nold 3\nglow 99", Look::new(false, [0.0, 0.0])), Look { glow: 2.0, ..Look::new(false, [0.0, 0.0]) });
    }

    /// What shader mode asks of the graphics card: time for each frame, power at 60 frames a second,
    /// and the work of settling light. Run with AIB_BENCH set to "folder|project|label"; it saves
    /// a picture of every view to compare.
    #[test]
    #[ignore]
    fn shader_cost() {
        let place = std::env::var("AIB_BENCH").unwrap();
        let [dir, name, label] = place.split('|').collect::<Vec<_>>()[..] else { panic!("folder|project|label") };
        let smi = |what: &str| {
            let o = std::process::Command::new("nvidia-smi").args([&format!("--query-gpu={what}"), "--format=csv,noheader,nounits"]).output();
            o.ok().and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<f32>().ok()).unwrap_or(f32::NAN)
        };
        let mut app = App::load().unwrap();
        let world = aib_build::Project::open(&app.assets.registry, Path::new(dir), name).unwrap().world;
        app.show_lit(&world).unwrap();
        let (lo, hi) = world.bounds().unwrap();
        let (mid, size) = ((lo + hi).as_vec3() / 2.0, (hi - lo).as_vec3());
        let mut gpu = app.gpu.as_ref().unwrap().lock().unwrap();
        let wait = |g: &Renderer| _ = g.device.poll(eframe::wgpu::PollType::wait_indefinitely()).unwrap();
        let t = gpu.target(1920, 1080);
        // The label can end in a kind of water, such as after-smooth.
        let look = tuned(&format!("water {}", label.rsplit('-').next().unwrap()), Look::new(false, [-110.0, 36.0]));
        let view = |yaw: f32, pitch: f32, away: f32| Camera { eye: mid + Camera::back(yaw, pitch) * size.length() * away, target: mid, up: Camera::up(yaw, pitch), projection: Projection::Perspective { fov: FOV } };
        let (start, mut frames) = (std::time::Instant::now(), 1);
        while gpu.draw_live(&view(20.0, 22.0, 0.9), &look, &t).unwrap() {
            wait(&gpu);
            frames += 1;
        }
        wait(&gpu);
        println!("{label} {name}: light settles in {frames} frames, {:.0} ms of work", start.elapsed().as_secs_f32() * 1000.0);
        println!("  idle {:.0} W", smi("power.draw"));
        for (at, pitch, away) in [("far", 22.0, 0.9), ("near", 14.0, 0.35), ("low", 4.0, 0.2)] {
            let c = view(20.0, pitch, away);
            gpu.draw_live(&c, &look, &t).unwrap();
            gpu.picture(&t).unwrap().save(Path::new(dir).join(format!("{name}_{at}_{label}.png"))).unwrap();
            let (start, mut cpu) = (std::time::Instant::now(), 0.0);
            for i in 0..150 {
                let one = std::time::Instant::now();
                gpu.draw_live(&view(20.0 + i as f32 * 0.2, pitch, away), &look, &t).unwrap();
                cpu += one.elapsed().as_secs_f32();
                wait(&gpu);
            }
            let ms = start.elapsed().as_secs_f32() * 1000.0 / 150.0;
            let (start, mut watts) = (std::time::Instant::now(), vec![]);
            for i in 0..240 {
                gpu.draw_live(&view(20.0 + i as f32 * 0.2, pitch, away), &look, &t).unwrap();
                if i % 40 == 39 && i > 90 {
                    watts.push(smi("power.draw"));
                }
                std::thread::sleep(std::time::Duration::from_secs_f32((i as f32 + 1.0) / 60.0).saturating_sub(start.elapsed()));
            }
            // At a tiny size only the geometry is left.
            let small = gpu.target(64, 36);
            let start = std::time::Instant::now();
            for i in 0..100 {
                gpu.draw_live(&view(20.0 + i as f32 * 0.2, pitch, away), &look, &small).unwrap();
                wait(&gpu);
            }
            println!("  geometry alone: {:.2} ms", start.elapsed().as_secs_f32() * 10.0);
            println!("  {at}: {ms:.2} ms a frame, of which {:.2} preparing; {:.0} W at 60 a second, {:.0} MHz", cpu * 1000.0 / 150.0, watts.iter().sum::<f32>() / watts.len() as f32, smi("clocks.gr"));
        }
    }

    /// Turns slowly on the spot and reports how much the sky's brightness jumps between frames.
    /// Run with AIB_FLICKER set to "folder|project".
    #[test]
    #[ignore]
    fn sky_stays_steady_while_turning() {
        let place = std::env::var("AIB_FLICKER").unwrap();
        let (dir, name) = place.split_once('|').unwrap();
        let mut app = App::load().unwrap();
        let world = aib_build::Project::open(&app.assets.registry, Path::new(dir), name).unwrap().world;
        app.show_lit(&world).unwrap();
        let (lo, hi) = world.bounds().unwrap();
        let (mid, size) = ((lo + hi).as_vec3() / 2.0, (hi - lo).as_vec3());
        let mut gpu = app.gpu.as_ref().unwrap().lock().unwrap();
        let t = gpu.target(960, 600);
        let reg = app.assets.registry.clone();
        if let Some((p, s)) = aib_core::world::iter_box(lo, hi).map(|p| (p, world.get(p))).find(|(_, s)| reg.block(*s).short() == "smoker") {
            let front = aib_core::Dir::from_name(reg.get(s, "facing").unwrap()).unwrap().offset().as_vec3();
            let at = p.as_vec3() + 0.5;
            for (name, glow) in [("full", 1.0), ("dim", 0.25)] {
                let c = Camera { eye: at + front * 2.6 + Vec3::Y * 1.6 + front.cross(Vec3::Y) * 0.8, target: at + front * 0.7 - Vec3::Y * 0.4, up: Vec3::Y, projection: Projection::Perspective { fov: FOV } };
                let look = Look { glow, ..Look::new(false, [-110.0, -40.0]) };
                while gpu.draw_live(&c, &look, &t).unwrap() {}
                gpu.picture(&t).unwrap().save(Path::new(dir).join(format!("furnace_{name}.png"))).unwrap();
            }
            let c = Camera { eye: at + front * 2.6 + Vec3::Y * 1.6 + front.cross(Vec3::Y) * 0.8, target: at + front * 0.7 - Vec3::Y * 0.4, up: Vec3::Y, projection: Projection::Perspective { fov: FOV } };
            gpu.render_shaded(&c, &Look::new(false, [-110.0, -40.0]), 960, 600, 128).unwrap().save(Path::new(dir).join("furnace_still.png")).unwrap();
        }
        for sun in [36.0, -40.0] {
            let look = Look::new(false, [-110.0, sun]);
            for (label, away) in [("near", 0.7), ("edge", 1.4)] {
                let mut sky = vec![];
                for i in 0..120 {
                    let yaw = 40.0 + i as f32 * 0.4;
                    let eye = mid + Camera::back(35.0, 5.0) * size.length() * away;
                    let back = Camera::back(yaw, -14.0);
                    let c = Camera { eye, target: eye - back, up: Camera::up(yaw, -14.0), projection: Projection::Perspective { fov: FOV } };
                    while gpu.draw_live(&c, &look, &t).unwrap() {}
                    let img = gpu.picture(&t).unwrap();
                    let row: f64 = (0..20).flat_map(|y| (0..960).map(move |x| (x, y))).map(|(x, y)| img.get_pixel(x, y).0[..3].iter().map(|v| *v as f64).sum::<f64>()).sum();
                    sky.push(row / (960.0 * 20.0 * 3.0));
                }
                // Steady change is fine; a jump there and back is flicker.
                let jumps: Vec<f64> = sky.windows(3).map(|w| (w[0] - 2.0 * w[1] + w[2]).abs()).collect();
                println!("sun {sun} {label}: brightness {:.1}..{:.1}, jump mean {:.3} max {:.3}", sky.iter().copied().fold(f64::MAX, f64::min), sky.iter().copied().fold(0.0, f64::max), jumps.iter().sum::<f64>() / jumps.len() as f64, jumps.iter().copied().fold(0.0, f64::max));
            }
        }
    }
}
