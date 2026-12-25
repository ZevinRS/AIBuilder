//! Draws cushions, paintings, frames, armor stands and displays.
use crate::Light;
use crate::mesh::{Mesh, Mesher, Quad, rgb};
use crate::special::{Builder, Face, Group, Special, Texture, entity_shade, item_skin};
use crate::text::plain;
use aib_assets::items::{self, Shape};
use aib_assets::{Assets, BakedQuad, Layer, Part, SpriteId};
use aib_core::{Dir, Entity, IVec3, World, entity};
use anyhow::{Context, Result};
use fastnbt::Value as Nbt;
use glam::{Mat4, Quat, Vec3};
use rustc_hash::FxHashMap;

/// Faces to add to each section, with their material.
pub type Extra = FxHashMap<IVec3, Vec<(Quad, u8)>>;

fn shift(x: f32, y: f32, z: f32) -> Mat4 {
    Mat4::from_translation(Vec3::new(x, y, z))
}
fn turn(axis: Vec3, degrees: f32) -> Mat4 {
    Mat4::from_axis_angle(axis, degrees.to_radians())
}
fn number(v: &Nbt) -> Option<f32> {
    match v {
        Nbt::Byte(n) => Some(*n as f32),
        Nbt::Short(n) => Some(*n as f32),
        Nbt::Int(n) => Some(*n as f32),
        Nbt::Float(n) => Some(*n),
        Nbt::Double(n) => Some(*n as f32),
        _ => None,
    }
}
fn list(v: Option<&Nbt>) -> Vec<f32> {
    if let Some(Nbt::List(l)) = v { l.iter().filter_map(number).collect() } else { vec![] }
}
fn field<'a>(v: &'a Nbt, k: &str) -> Option<&'a Nbt> {
    if let Nbt::Compound(c) = v { c.get(k) } else { None }
}
fn string(v: Option<&Nbt>) -> Option<&str> {
    if let Some(Nbt::String(s)) = v { Some(s.trim_start_matches("minecraft:")) } else { None }
}
fn flag(e: &Entity, k: &str) -> bool {
    matches!(e.field(k), Some(Nbt::Byte(1)))
}

struct Pen<'a> {
    special: &'a mut Special,
    a: &'a mut Assets,
    light: [f32; 2],
    material: u8,
    /// Worn by any head being drawn.
    skin: SpriteId,
    out: Vec<(Quad, u8)>,
}

impl Pen<'_> {
    fn sprite(&mut self, path: &str) -> Result<SpriteId> {
        self.builder().sprite(path)
    }

    fn builder(&mut self) -> Builder<'_> {
        Builder { layers: &self.a.layers, source: &mut self.a.source, atlas: &mut self.a.atlas }
    }

    fn face(&mut self, mut pos: [Vec3; 4], mut uv: [[f32; 2]; 4], sprite: SpriteId, color: [f32; 3], layer: Layer, flipped: bool, glow: bool) {
        if flipped {
            pos.reverse();
            uv.reverse();
        }
        let n = (pos[1] - pos[0]).cross(pos[2] - pos[0]).normalize_or(Vec3::Y);
        let color = [[color[0], color[1], color[2], 1.0]; 4];
        self.out.push((Quad { pos, uv, sprite, color, shade: [entity_shade(n); 4], light: [if glow { [15.0; 2] } else { self.light }; 4], layer }, self.material));
    }

    fn quads(&mut self, quads: &[BakedQuad], m: Mat4, tint: &dyn Fn(u8) -> [f32; 3]) {
        let flipped = m.determinant() < 0.0;
        for q in quads {
            self.face(q.pos.map(|p| m.transform_point3(p)), q.uv, q.sprite, q.tint.map_or([1.0; 3], tint), q.layer, flipped, q.emission > 0);
        }
    }

    fn groups(&mut self, groups: &[Group], m: Mat4) -> Result<()> {
        let flipped = m.determinant() < 0.0;
        for g in groups {
            let sprite = match &g.texture {
                Texture::Fixed(t) => *t,
                Texture::Skin => self.skin,
                Texture::Sherd(_) => self.special.pot_side,
                Texture::Banner(c) => self.special.banners.get(c).copied().unwrap_or(aib_assets::Atlas::MISSING),
            };
            for f in &g.faces {
                let pos = f.pos.map(|p| m.transform_point3(p));
                self.face(pos, f.uv, sprite, [1.0; 3], g.layer, flipped, g.glow);
                if g.two_sided {
                    self.face(pos, f.uv, sprite, [1.0; 3], g.layer, !flipped, g.glow);
                }
            }
        }
        Ok(())
    }

    fn item(&mut self, stack: &Nbt, context: &str, m: Mat4) -> Result<()> {
        let Some(name) = string(field(stack, "id")) else { return Ok(()) };
        self.skin = item_skin(stack).and_then(|k| self.special.skins.get(&k)).copied().unwrap_or(self.special.default_skin);
        let parts = self.special.items.get(&mut self.a.source, &mut self.a.atlas, name, context)?;
        for p in parts.iter() {
            match &p.shape {
                Shape::Quads(q) => self.quads(q, m * p.matrix, &|i| p.tints.get(i as usize).map_or([1.0; 3], |c| rgb(*c))),
                Shape::Special(v) => {
                    let g = self.builder().model(v)?;
                    self.groups(&g, m * p.matrix)?;
                }
            }
        }
        Ok(())
    }

    fn layer(&mut self, layer: &str, texture: &str, tint: [f32; 3], m: Mat4, pose: &dyn Fn(&str, &mut Part) -> bool) -> Result<()> {
        let sprite = self.sprite(texture)?;
        // Built upright first, so turning the model over does not turn its faces inside out.
        let faces: Vec<Face> = self.builder().faces(layer, Mat4::IDENTITY, pose)?;
        let flipped = m.determinant() < 0.0;
        for f in faces {
            self.face(f.pos.map(|p| m.transform_point3(p)), f.uv, sprite, tint, Layer::Cutout, flipped, false);
        }
        Ok(())
    }

    fn text(&mut self, words: &str, background: bool, m: Mat4) -> Result<()> {
        let lines: Vec<&str> = words.split('\n').collect();
        let width = lines.iter().map(|l| self.special.font.width(l)).max().unwrap_or(0) as f32;
        let height = lines.len() as f32 * 10.0 - 1.0;
        let m = m * Mat4::from_scale(Vec3::new(0.025, -0.025, 0.025)) * shift(1.0 - (width + 1.0) / 2.0, -height, 0.0);
        if background {
            let white = self.sprite("block/white_concrete")?;
            let p = [[-1.0, -1.0], [-1.0, height], [width, height], [width, -1.0]].map(|[x, y]| m.transform_point3(Vec3::new(x, y, -0.4)));
            self.out.push((Quad { pos: p, uv: [[0.5; 2]; 4], sprite: white, color: [[0.0, 0.0, 0.0, 0.25]; 4], shade: [1.0; 4], light: [self.light; 4], layer: Layer::Translucent }, self.material));
        }
        for (i, l) in lines.iter().enumerate() {
            let x = (width - self.special.font.width(l) as f32) / 2.0;
            for q in self.special.font.line(l, m * shift(x, i as f32 * 10.0, 0.0), [1.0; 3], self.light) {
                self.out.push((q, self.material));
            }
        }
        Ok(())
    }

    /// `at` is the entity's position within its section.
    fn draw(&mut self, e: &Entity, at: Vec3) -> Result<()> {
        let here = Mat4::from_translation(at);
        let yaw = list(e.field("Rotation")).first().copied().unwrap_or(0.0);
        match e.kind.as_str() {
            "cushion" => {
                let color = string(e.field("color")).unwrap_or("red").to_string();
                let m = here * turn(Vec3::Y, 180.0 - yaw) * turn(Vec3::X, 180.0) * shift(0.0, -0.25, 0.0);
                self.layer("cushion#main", &format!("entity/cushion/{color}_cushion"), [1.0; 3], m, &|_, _| true)
            }
            "painting" => self.painting(e, at),
            "item_frame" | "glow_item_frame" => {
                let glow = e.kind.starts_with("glow");
                let d = Dir::ALL[e.field("Facing").and_then(number).unwrap_or(3.0) as usize % 6];
                let (x, y) = match d {
                    Dir::Up => (-90.0, 180.0),
                    Dir::Down => (90.0, 180.0),
                    _ => (0.0, 180.0 - entity::yaw(d)),
                };
                let m = here * Mat4::from_translation(d.offset().as_vec3() * 0.46875) * turn(Vec3::X, x) * turn(Vec3::Y, y);
                let hidden = flag(e, "Invisible");
                if !hidden {
                    let q = items::model(&mut self.a.source, &mut self.a.atlas, &format!("block/{}", e.kind))?;
                    self.quads(&q, m * shift(-0.5, -0.5, -0.5), &|_| [1.0; 3]);
                }
                let Some(item) = e.field("Item") else { return Ok(()) };
                let spin = e.field("ItemRotation").and_then(number).unwrap_or(0.0) * 45.0;
                if glow {
                    self.light = [15.0; 2];
                }
                self.item(item, "fixed", m * shift(0.0, 0.0, if hidden { 0.5 } else { 0.4375 }) * turn(Vec3::Z, spin) * Mat4::from_scale(Vec3::splat(0.5)))
            }
            "armor_stand" => self.armor_stand(e, here * turn(Vec3::Y, 180.0 - yaw), yaw),
            "block_display" => {
                let v = e.field("block_state").context("no block")?;
                let mut text = string(field(v, "Name")).context("no block")?.to_string();
                if let Some(Nbt::Compound(p)) = field(v, "Properties") {
                    let p: Vec<String> = p.iter().filter_map(|(k, v)| Some(format!("{k}={}", string(Some(v))?))).collect();
                    text += &format!("[{}]", p.join(","));
                }
                let s = self.a.registry.parse_state(&text)?;
                let m = here * matrix(e);
                let info = self.a.registry.info(s).clone();
                self.material = info.light << 4;
                if info.light > 0 {
                    self.light[0] = self.light[0].max(info.light as f32);
                }
                let tints = crate::mesh::Tints::default();
                let models: Vec<_> = self.a.models.get(s).iter().filter_map(|c| c.first().map(|c| c.1.clone())).collect();
                for model in models {
                    self.quads(&model.quads, m, &|i| info.tints.get(i as usize).map_or([1.0; 3], |t| rgb(tints.color(t))));
                }
                if let Some(i) = info.special {
                    let g = std::mem::take(&mut self.special.models[i as usize]);
                    let r = self.groups(&g, m);
                    self.special.models[i as usize] = g;
                    r?;
                }
                Ok(())
            }
            "item_display" => {
                self.item(e.field("item").context("no item")?, "none", here * matrix(e) * turn(Vec3::Y, 180.0))
            }
            "text_display" => {
                let words = e.field("text").map(plain).unwrap_or_default();
                let back = e.field("background").and_then(number).unwrap_or(0.0) != 0.0;
                self.text(&words, back, here * matrix(e))
            }
            // Collision only.
            _ => Ok(()),
        }
    }

    fn painting(&mut self, e: &Entity, at: Vec3) -> Result<()> {
        let name = string(e.field("variant")).context("no painting")?.to_string();
        let [w, h] = entity::painting(&name).context("unknown painting")?;
        let d = [Dir::South, Dir::West, Dir::North, Dir::East][e.field("facing").and_then(number).unwrap_or(0.0) as usize % 4];
        let out = d.offset().as_vec3();
        let right = Vec3::Y.cross(out);
        let half = |n: i32| if n % 2 == 0 { 0.5 } else { 0.0 };
        let middle = at + right * half(w) + Vec3::Y * half(h);
        let (x, y) = (w as f32 / 2.0, h as f32 / 2.0);
        let p = |a: f32, b: f32, c: f32| middle + right * a + Vec3::Y * b + out * c / 32.0;
        let front = self.sprite(&format!("painting/{name}"))?;
        let back = self.sprite("painting/back")?;
        let whole = [[0., 0.], [0., 1.], [1., 1.], [1., 0.]];
        let white = [1.0; 3];
        self.face([p(-x, y, 1.), p(-x, -y, 1.), p(x, -y, 1.), p(x, y, 1.)], whole, front, white, Layer::Solid, false, false);
        for (i, j) in (0..w).flat_map(|i| (0..h).map(move |j| (i as f32 - x, j as f32 - y))) {
            self.face([p(i + 1., j + 1., -1.), p(i + 1., j, -1.), p(i, j, -1.), p(i, j + 1., -1.)], whole, back, white, Layer::Solid, false, false);
        }
        let t = 1.0 / 16.0;
        let strip = [[0., 0.], [0., t], [1., t], [1., 0.]];
        for i in (0..w).map(|i| i as f32 - x) {
            self.face([p(i, y, -1.), p(i, y, 1.), p(i + 1., y, 1.), p(i + 1., y, -1.)], strip, back, white, Layer::Solid, false, false);
            self.face([p(i, -y, 1.), p(i, -y, -1.), p(i + 1., -y, -1.), p(i + 1., -y, 1.)], strip, back, white, Layer::Solid, false, false);
        }
        let side = [[0., 0.], [0., 1.], [t, 1.], [t, 0.]];
        for j in (0..h).map(|j| j as f32 - y) {
            self.face([p(-x, j + 1., -1.), p(-x, j, -1.), p(-x, j, 1.), p(-x, j + 1., 1.)], side, back, white, Layer::Solid, false, false);
            self.face([p(x, j + 1., 1.), p(x, j, 1.), p(x, j, -1.), p(x, j + 1., -1.)], side, back, white, Layer::Solid, false, false);
        }
        Ok(())
    }

    fn armor_stand(&mut self, e: &Entity, base: Mat4, yaw: f32) -> Result<()> {
        let small = flag(e, "Small");
        let hidden = flag(e, "Invisible");
        let (arms, plate) = (flag(e, "ShowArms"), !flag(e, "NoBasePlate"));
        let m = base * Mat4::from_scale(Vec3::new(-1.0, -1.0, 1.0)) * shift(0.0, -1.501, 0.0);
        let pose = e.field("Pose");
        let angles = |key: &str, or: [f32; 3]| {
            let l = pose.map(|p| list(field(p, key))).unwrap_or_default();
            <[f32; 3]>::try_from(l).unwrap_or(or).map(f32::to_radians)
        };
        let (head, body) = (angles("Head", [0.0; 3]), angles("Body", [0.0; 3]));
        let (left_arm, right_arm) = (angles("LeftArm", [-10.0, 0.0, -10.0]), angles("RightArm", [-15.0, 0.0, 10.0]));
        let (left_leg, right_leg) = (angles("LeftLeg", [-1.0, 0.0, -1.0]), angles("RightLeg", [1.0, 0.0, 1.0]));
        let set = |n: &str, p: &mut Part| {
            let a = match n {
                "head" => head,
                "body" | "right_body_stick" | "left_body_stick" | "shoulder_stick" => body,
                "left_arm" => left_arm,
                "right_arm" => right_arm,
                "left_leg" => left_leg,
                "right_leg" => right_leg,
                "base_plate" => [0.0, -yaw.to_radians(), 0.0],
                _ => return true,
            };
            p.pose[3..6].copy_from_slice(&a);
            true
        };
        let size = if small { "armor_stand_small" } else { "armor_stand" };
        if !hidden {
            self.layer(&format!("{size}#main"), "entity/armorstand/armorstand", [1.0; 3], m, &|n, p| set(n, p) && (arms || !n.ends_with("_arm")) && (plate || n != "base_plate"))?;
        }
        let worn = e.field("equipment");
        let held = |slot: &str| worn.and_then(|w| field(w, slot));
        for (slot, layer) in [("feet", "boots"), ("legs", "leggings"), ("chest", "chestplate"), ("head", "helmet")] {
            let Some(item) = held(slot) else { continue };
            let name = string(field(item, "id")).unwrap_or("air");
            if slot == "head" && !name.ends_with("_helmet") {
                let Some(mut part) = find(self.a.layers.get(&format!("{size}#main"))?, "head") else { continue };
                set("head", &mut part.1);
                let head = m * part.0 * part.1.matrix();
                let (context, fit) = if name.ends_with("_head") || name.ends_with("_skull") {
                    ("none", Mat4::from_scale(Vec3::new(1.1875, -1.1875, -1.1875)) * shift(0.0, 0.5, 0.0))
                } else {
                    ("head", shift(0.0, -0.25, 0.0) * turn(Vec3::Y, 180.0) * Mat4::from_scale(Vec3::new(0.625, -0.625, -0.625)))
                };
                self.item(item, context, head * fit)?;
                continue;
            }
            let kind = match name.rsplit_once('_').map_or("", |n| n.0) {
                "golden" => "gold",
                "turtle" => "turtle_scute",
                k => k,
            };
            let folder = if slot == "legs" { "humanoid_leggings" } else { "humanoid" };
            let tint = if kind == "leather" { rgb(0xa06540) } else { [1.0; 3] };
            self.layer(&format!("{size}#{layer}"), &format!("entity/equipment/{folder}/{kind}"), tint, m, &set)?;
            if kind == "leather" {
                self.layer(&format!("{size}#{layer}"), &format!("entity/equipment/{folder}/leather_overlay"), [1.0; 3], m, &set)?;
            }
        }
        for (slot, arm, side, context) in [("mainhand", "right_arm", 1.0, "thirdperson_righthand"), ("offhand", "left_arm", -1.0, "thirdperson_lefthand")] {
            let Some(item) = held(slot) else { continue };
            let Some(mut part) = find(self.a.layers.get(&format!("{size}#main"))?, arm) else { continue };
            set(arm, &mut part.1);
            let hand = m * part.0 * part.1.matrix() * turn(Vec3::X, -90.0) * turn(Vec3::Y, 180.0) * shift(side / 16.0, 0.125, -0.625);
            // Models only describe the right hand unless the left differs.
            let context = if context.ends_with("lefthand") { "thirdperson_righthand" } else { context };
            self.item(item, context, hand)?;
        }
        Ok(())
    }
}

/// A named part with the placement of everything above it.
fn find(p: &Part, name: &str) -> Option<(Mat4, Part)> {
    let m = p.matrix();
    p.children.iter().find_map(|(n, c)| if n == name { Some((m, c.clone())) } else { find(c, name).map(|(k, c)| (m * k, c)) })
}

fn matrix(e: &Entity) -> Mat4 {
    let l = list(e.field("transformation"));
    if let Ok(m) = <[f32; 16]>::try_from(l) {
        return Mat4::from_cols_array(&m).transpose();
    }
    let Some(t) = e.field("transformation") else { return Mat4::IDENTITY };
    let three = |k: &str, or: f32| <[f32; 3]>::try_from(list(field(t, k))).map_or(Vec3::splat(or), Vec3::from);
    let quat = |k: &str| <[f32; 4]>::try_from(list(field(t, k))).map_or(Mat4::IDENTITY, |q| Mat4::from_quat(Quat::from_array(q).normalize()));
    Mat4::from_translation(three("translation", 0.0)) * quat("left_rotation") * Mat4::from_scale(three("scale", 1.0)) * quat("right_rotation")
}

impl Special {
    /// Faces for every entity, sorted by the section their middle is in.
    pub fn entities(&mut self, a: &mut Assets, world: &World, light: &Light) -> Extra {
        let mut out = Extra::default();
        for e in world.entities() {
            let cell = e.cell();
            let key: IVec3 = cell >> 4;
            let own = a.registry.info(world.get(cell)).light;
            let l = light.get(cell);
            let mut lit = [(l & 15).max(own) as f32, (l >> 4) as f32];
            if let Some(b) = e.field("brightness") {
                lit = ["block", "sky"].map(|k| field(b, k).and_then(number).unwrap_or(0.0));
            }
            let skin = self.default_skin;
            let mut pen = Pen { special: self, a, light: lit, material: 0, skin, out: vec![] };
            let at = (e.pos - (key * 16).as_dvec3()).as_vec3();
            if let Err(err) = pen.draw(e, at) {
                // One odd entity must not cost the whole picture.
                eprintln!("{} at {cell}: {err:#}", e.kind);
            }
            for (mut q, material) in pen.out {
                let middle = q.pos.iter().sum::<Vec3>() / 4.0;
                let off = (middle / 16.0).floor();
                q.pos = q.pos.map(|p| p - off * 16.0);
                out.entry(key + off.as_ivec3()).or_default().push((q, material));
            }
        }
        out
    }
}

impl Mesher<'_> {
    pub fn add(&self, mesh: &mut Mesh, extra: &[(Quad, u8)]) {
        for (q, material) in extra {
            mesh.material = *material;
            mesh.push(self.atlas, q);
        }
    }
}
