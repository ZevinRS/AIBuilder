//! Blocks the game draws in code rather than from block models.
use crate::mesh::{Mesh, Mesher, Quad, rgb};
use crate::text::Font;
use aib_assets::{Assets, Atlas, Layer, Layers, Part, Source, SpriteId};
use aib_core::{IVec3, StateId};
use anyhow::{Context, Result, bail};
use fastnbt::Value as Nbt;
use glam::{Mat4, Vec3};
use image::RgbaImage;
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value;

pub(crate) struct Face {
    pub(crate) pos: [Vec3; 4],
    pub(crate) uv: [[f32; 2]; 4],
    shade: f32,
}

/// Skulls lie flat against walls and floors, and their open undersides show it. The game draws them
/// slightly nearer to win over the block behind, so lift them off it by a hair.
fn off_edges(faces: &mut [Face]) {
    const LIFT: f32 = 0.002;
    for v in faces.iter_mut().flat_map(|f| &mut f.pos) {
        let near = |a: f32| if a.abs() < 1e-4 { LIFT } else if (a - 1.0).abs() < 1e-4 { 1.0 - LIFT } else { a };
        *v = Vec3::new(near(v.x), near(v.y), near(v.z));
    }
}

pub(crate) struct Group {
    pub(crate) faces: Vec<Face>,
    pub(crate) texture: Texture,
    /// Drawn from behind as well.
    pub(crate) two_sided: bool,
    pub(crate) layer: Layer,
    pub(crate) glow: bool,
}

pub(crate) enum Texture {
    Fixed(SpriteId),
    /// The dyed cloth, which depends on the block's patterns.
    Banner(String),
    /// A pot side, by index into its `sherds` list.
    Sherd(usize),
    /// A skin chosen by the block's profile.
    Skin,
}

pub struct Special {
    pub(crate) models: Vec<Vec<Group>>,
    pub(crate) items: aib_assets::items::Items,
    pub(crate) skins: FxHashMap<String, SpriteId>,
    pub(crate) banners: FxHashMap<String, SpriteId>,
    sherds: FxHashMap<String, SpriteId>,
    pub(crate) pot_side: SpriteId,
    pub(crate) default_skin: SpriteId,
    pub(crate) font: Font,
}

pub const DYES: [(&str, u32); 16] = [
    ("white", 0xf9fffe),
    ("orange", 0xf9801d),
    ("magenta", 0xc74ebd),
    ("light_blue", 0x3ab3da),
    ("yellow", 0xfed83d),
    ("lime", 0x80c71f),
    ("pink", 0xf38baa),
    ("gray", 0x474f52),
    ("light_gray", 0x9d9d97),
    ("cyan", 0x169c9c),
    ("purple", 0x8932b8),
    ("blue", 0x3c44aa),
    ("brown", 0x835432),
    ("green", 0x5e7c16),
    ("red", 0xb02e26),
    ("black", 0x1d1d21),
];

fn dye(name: &str) -> u32 {
    DYES.iter().find(|(n, _)| *n == name).map_or(0xffffff, |d| d.1)
}

/// The game's two fixed lights for entity-style models.
pub(crate) fn entity_shade(n: Vec3) -> f32 {
    let (a, b) = (Vec3::new(0.2, 1.0, -0.7).normalize(), Vec3::new(-0.2, 1.0, 0.7).normalize());
    ((n.dot(a).max(0.0) + n.dot(b).max(0.0)) * 0.6 + 0.4).min(1.0)
}

pub(crate) struct Builder<'a> {
    pub(crate) layers: &'a Layers,
    pub(crate) source: &'a mut Source,
    pub(crate) atlas: &'a mut Atlas,
}

impl Builder<'_> {
    pub(crate) fn sprite(&mut self, path: &str) -> Result<SpriteId> {
        let name = format!("minecraft:{path}");
        if let Some(id) = self.atlas.find(&name) {
            return Ok(id);
        }
        let img = self.source.texture(&name)?;
        Ok(self.atlas.insert(&name, &img))
    }

    pub(crate) fn faces(&self, layer: &str, m: Mat4, pose: &dyn Fn(&str, &mut Part) -> bool) -> Result<Vec<Face>> {
        let mut faces = vec![];
        self.layers.get(layer)?.visit(m, pose, &mut |pos, uv| {
            let n = (pos[1] - pos[0]).cross(pos[2] - pos[0]);
            if n.length_squared() > 1e-12 {
                faces.push(Face { pos, uv, shade: entity_shade(n.normalize()) });
            }
        });
        // Mirroring transforms turn quads inside out, so restore the winding.
        if m.determinant() < 0.0 {
            for f in &mut faces {
                f.pos.reverse();
                f.uv.reverse();
                f.shade = entity_shade((f.pos[1] - f.pos[0]).cross(f.pos[2] - f.pos[0]).normalize());
            }
        }
        Ok(faces)
    }

    /// Faces without see-through pixels are drawn as solid. Their neighbours on the texture are often
    /// empty, and would otherwise eat into their edges and leave gaps.
    pub(crate) fn model(&mut self, v: &Value) -> Result<Vec<Group>> {
        let mut out = vec![];
        for g in self.groups(v)? {
            let Texture::Fixed(id) = g.texture else {
                out.push(g);
                continue;
            };
            let s = self.atlas.sprite(id);
            let whole = |f: &Face| {
                let ends = |i: usize, n: u32| {
                    let at = f.uv.map(|t| t[i].clamp(0.0, 1.0) * n as f32);
                    let (a, b) = (at.iter().copied().fold(f32::MAX, f32::min), at.iter().copied().fold(0.0, f32::max));
                    (a + 0.01).floor() as u32..((b - 0.01).ceil() as u32).max(1).min(n)
                };
                let (x, y) = (ends(0, s.w), ends(1, s.h));
                y.into_iter().all(|y| x.clone().all(|x| self.atlas.pixel(id, x, y)[3] == 255))
            };
            let (solid, rest): (Vec<Face>, Vec<Face>) = g.faces.into_iter().partition(whole);
            for (faces, layer) in [(solid, Layer::Solid), (rest, g.layer)] {
                if !faces.is_empty() {
                    out.push(Group { faces, texture: Texture::Fixed(id), two_sided: g.two_sided, layer, glow: g.glow });
                }
            }
        }
        Ok(out)
    }

    fn groups(&mut self, v: &Value) -> Result<Vec<Group>> {
        let v = v.get("custom").unwrap_or(v);
        let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("");
        let short = |s: &str| s.trim_start_matches("minecraft:").to_string();
        let m = match v.get("matrix").and_then(Value::as_array) {
            Some(a) => Mat4::from_cols_array(&std::array::from_fn(|i| a[i].as_f64().unwrap_or(0.0) as f32)),
            None => Mat4::IDENTITY,
        };
        let all = |_: &str, _: &mut Part| true;
        let one = |faces, texture| vec![Group { faces, texture, two_sided: false, layer: Layer::Cutout, glow: false }];
        Ok(match text("type") {
            "minecraft:chest" => {
                let (mut tex, side) = (short(text("texture")), text("chest_type"));
                let layer = if side == "left" || tex.ends_with("_left") {
                    "double_chest_left#main"
                } else if side == "right" || tex.ends_with("_right") {
                    "double_chest_right#main"
                } else {
                    "chest#main"
                };
                if matches!(side, "left" | "right") && !tex.ends_with(side) {
                    tex = format!("{tex}_{side}");
                }
                one(self.faces(layer, m, &all)?, Texture::Fixed(self.sprite(&format!("entity/chest/{tex}"))?))
            }
            "minecraft:head" | "minecraft:player_head" => {
                let (layer, tex) = match text("kind") {
                    "skeleton" => ("skeleton_skull", "skeleton/skeleton"),
                    "wither_skeleton" => ("wither_skeleton_skull", "skeleton/wither_skeleton"),
                    "zombie" => ("zombie_head", "zombie/zombie"),
                    "creeper" => ("creeper_head", "creeper/creeper"),
                    "dragon" => ("dragon_skull", "enderdragon/dragon"),
                    "piglin" => ("piglin_head", "piglin/piglin"),
                    "player" | "" => ("player_head", ""),
                    k => bail!("unknown head \"{k}\""),
                };
                let texture = if tex.is_empty() { Texture::Skin } else { Texture::Fixed(self.sprite(&format!("entity/{tex}"))?) };
                let mut faces = self.faces(&format!("{layer}#main"), m, &all)?;
                off_edges(&mut faces);
                vec![Group { faces, texture, two_sided: true, layer: Layer::Cutout, glow: false }]
            }
            "minecraft:banner" => {
                let kind = if text("attachment") == "wall" { "wall_banner" } else { "standing_banner" };
                let base = self.sprite("entity/banner/banner_base")?;
                let hang = |n: &str, p: &mut Part| {
                    if n == "flag" {
                        p.pose[3] = (-0.0125 + 0.01 * 0.5) * std::f32::consts::PI; // mid-sway
                    }
                    true
                };
                let mut g = one(self.faces(&format!("{kind}#main"), m, &all)?, Texture::Fixed(base));
                g.extend(one(self.faces(&format!("{kind}#flag"), m, &hang)?, Texture::Banner(short(text("color")))));
                g
            }
            "minecraft:shulker_box" => {
                let t = self.sprite(&format!("entity/shulker/{}", short(text("texture"))))?;
                vec![Group { faces: self.faces("shulker_box#main", m, &all)?, texture: Texture::Fixed(t), two_sided: true, layer: Layer::Cutout, glow: false }]
            }
            "minecraft:bell" => one(self.faces("bell#main", m, &all)?, Texture::Fixed(self.sprite("entity/bell/bell_body")?)),
            "minecraft:conduit" => one(self.faces("conduit#shell", m, &all)?, Texture::Fixed(self.sprite("entity/conduit/base")?)),
            "minecraft:book" => {
                let open = v.get("open_angle").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                let pose = move |n: &str, p: &mut Part| {
                    match n {
                        "left_lid" => p.pose[4] = std::f32::consts::PI + open,
                        "right_lid" => p.pose[4] = -open,
                        "left_pages" | "flip_page1" | "flip_page2" => p.pose[4] = open,
                        "right_pages" => p.pose[4] = -open,
                        _ => {}
                    }
                    true
                };
                one(self.faces("book#main", m, &pose)?, Texture::Fixed(self.sprite("entity/enchantment/enchanting_table_book")?))
            }
            "minecraft:decorated_pot" => {
                let mut g = one(self.faces("decorated_pot_base#main", m, &all)?, Texture::Fixed(self.sprite("entity/decorated_pot/decorated_pot_base")?));
                for (i, side) in ["back", "left", "right", "front"].into_iter().enumerate() {
                    g.extend(one(self.faces("decorated_pot_sides#main", m, &|n, _| n == side)?, Texture::Sherd(i)));
                }
                g
            }
            "minecraft:copper_golem_statue" => {
                let tex = short(text("texture"));
                let tex = tex.trim_start_matches("textures/").trim_end_matches(".png").to_string();
                let layer = match text("pose") {
                    "standing" => "copper_golem#main".to_string(),
                    p => format!("copper_golem_{p}#main"),
                };
                // Entity models are upside down in block space.
                let m = m * Mat4::from_translation(Vec3::new(0.0, 1.5, 0.0)) * Mat4::from_scale(Vec3::new(-1.0, -1.0, 1.0));
                one(self.faces(&layer, m, &all)?, Texture::Fixed(self.sprite(&tex)?))
            }
            "minecraft:end_cube" => {
                let t = self.sprite("entity/end_portal/end_portal")?;
                let flat = text("effect") == "portal";
                let mut faces = vec![];
                for (n, u, v) in [(Vec3::Y, Vec3::X, Vec3::NEG_Z), (Vec3::NEG_Y, Vec3::X, Vec3::Z), (Vec3::Z, Vec3::X, Vec3::Y), (Vec3::NEG_Z, Vec3::NEG_X, Vec3::Y), (Vec3::X, Vec3::NEG_Z, Vec3::Y), (Vec3::NEG_X, Vec3::Z, Vec3::Y)] {
                    if flat && n.y == 0.0 {
                        continue;
                    }
                    let at = |a: f32, b: f32| m.transform_point3((n + u * a + v * b) / 2.0 + 0.5);
                    faces.push(Face { pos: [at(-1., 1.), at(-1., -1.), at(1., -1.), at(1., 1.)], uv: [[0., 0.], [0., 0.25], [0.25, 0.25], [0.25, 0.]], shade: 1.0 });
                }
                vec![Group { faces, texture: Texture::Fixed(t), two_sided: false, layer: Layer::Solid, glow: true }]
            }
            "minecraft:shield" => one(self.faces("shield#main", m, &all)?, Texture::Fixed(self.sprite("entity/shield/shield_base_nopattern").or_else(|_| self.sprite("entity/shield_base_nopattern"))?)),
            "minecraft:trident" => one(self.faces("trident#main", m, &all)?, Texture::Fixed(self.sprite("entity/trident/trident").or_else(|_| self.sprite("entity/trident"))?)),
            t => bail!("no renderer for special model \"{t}\""),
        })
    }
}

impl Special {
    pub fn new(a: &mut Assets) -> Result<Special> {
        let font = Font::load(a)?;
        let json = a.registry.special_models.clone();
        let mut b = Builder { layers: &a.layers, source: &mut a.source, atlas: &mut a.atlas };
        let models = json.iter().map(|v| b.model(v).with_context(|| format!("special model {v}"))).collect::<Result<_>>()?;
        Ok(Special {
            models,
            items: Default::default(),
            skins: FxHashMap::default(),
            banners: FxHashMap::default(),
            sherds: FxHashMap::default(),
            pot_side: b.sprite("entity/decorated_pot/decorated_pot_side")?,
            default_skin: b.sprite("entity/player/wide/steve")?,
            font,
        })
    }

    /// Makes textures for banner patterns and pot sherds a block needs. Call before meshing it.
    pub fn prepare(&mut self, a: &mut Assets, s: StateId, data: &Nbt) -> Result<()> {
        let mut b = Builder { layers: &a.layers, source: &mut a.source, atlas: &mut a.atlas };
        for name in sherd_names(data) {
            if !self.sherds.contains_key(&name) {
                let path = match name.trim_start_matches("minecraft:").strip_suffix("_pottery_sherd") {
                    Some(p) => format!("entity/decorated_pot/{p}_pottery_pattern"),
                    None => "entity/decorated_pot/decorated_pot_side".into(),
                };
                let id = b.sprite(&path)?;
                self.sherds.insert(name, id);
            }
        }
        if a.registry.block(s).is("AbstractBannerBlock") {
            let id = a.registry.block(s).short();
            let color = id.trim_end_matches("_banner").trim_end_matches("_wall");
            let key = banner_key(color, Some(data));
            self.banner(&mut b, &key)?;
        }
        Ok(())
    }

    /// Paints a banner's cloth: the base colour, then each pattern dyed and layered on top.
    fn banner(&mut self, b: &mut Builder, key: &str) -> Result<()> {
        if self.banners.contains_key(key) {
            return Ok(());
        }
        let mut img = b.source.texture("minecraft:entity/banner/banner_base")?;
        for (i, layer) in key.split(';').enumerate() {
            let (pattern, color) = if i == 0 { ("base", layer) } else { layer.split_once('=').context("bad banner pattern")? };
            let mask = b.source.texture(&format!("minecraft:entity/banner/{}", pattern.trim_start_matches("minecraft:"))).with_context(|| format!("unknown banner pattern \"{pattern}\""))?;
            blend(&mut img, &mask, rgb(dye(color)));
        }
        let id = b.atlas.insert(&format!("banner/{key}"), &img);
        self.banners.insert(key.to_string(), id);
        Ok(())
    }

    /// Prepares plain banners of every colour, so undecorated ones need no extra data.
    pub fn plain_banners(&mut self, a: &mut Assets) -> Result<()> {
        let mut b = Builder { layers: &a.layers, source: &mut a.source, atlas: &mut a.atlas };
        DYES.iter().try_for_each(|(c, _)| self.banner(&mut b, c))
    }

    /// The faces of an item the game draws in code, such as a shield, from its description: corners, places on the sprite, and the sprite.
    pub fn item_faces(&mut self, a: &mut Assets, v: &Value) -> Result<Vec<([Vec3; 4], [[f32; 2]; 4], SpriteId)>> {
        let mut b = Builder { layers: &a.layers, source: &mut a.source, atlas: &mut a.atlas };
        let groups = b.model(v)?;
        for g in &groups {
            if let Texture::Banner(key) = &g.texture && !self.banners.contains_key(key) { self.banner(&mut b, key)? }
        }
        let mut out = vec![];
        for g in groups {
            let sprite = match &g.texture {
                Texture::Fixed(s) => *s,
                Texture::Banner(k) => self.banners.get(k).copied().context("that banner has no cloth")?,
                Texture::Sherd(_) => self.pot_side,
                Texture::Skin => self.default_skin,
            };
            out.extend(g.faces.into_iter().map(|f| (f.pos, f.uv, sprite)));
        }
        Ok(out)
    }

    /// Registers a 64x64 skin under a texture key, for player heads.
    pub fn add_skin(&mut self, atlas: &mut Atlas, key: &str, skin: &RgbaImage) {
        // Only the head is drawn, and the body would show as a line along its lower edge.
        let head = RgbaImage::from_fn(skin.width(), skin.height(), |x, y| if y < 16 { *skin.get_pixel(x, y) } else { image::Rgba([0; 4]) });
        let id = atlas.insert(&format!("skin/{key}"), &head);
        self.skins.insert(key.to_string(), id);
    }

    pub fn remove_skin(&mut self, key: &str) {
        self.skins.remove(key);
    }

    pub fn has_skin(&self, key: &str) -> bool {
        self.skins.contains_key(key)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn emit(&self, mesher: &Mesher, mesh: &mut Mesh, model: u16, _s: StateId, at: Vec3, _world: IVec3, data: Option<&Nbt>, light: [f32; 2]) {
        for g in &self.models[model as usize] {
            let sprite = match &g.texture {
                Texture::Fixed(t) => *t,
                Texture::Skin => skin_key(data).and_then(|k| self.skins.get(&k)).copied().unwrap_or(self.default_skin),
                Texture::Banner(c) => self.banners.get(&banner_key(c, data)).or_else(|| self.banners.get(c)).copied().unwrap_or(Atlas::MISSING),
                Texture::Sherd(i) => data.and_then(|d| sherd_names(d).get(*i).and_then(|n| self.sherds.get(n)).copied()).unwrap_or(self.pot_side),
            };
            for f in &g.faces {
                let mut q = Quad {
                    pos: f.pos.map(|p| p + at),
                    uv: f.uv,
                    sprite,
                    color: [[1.0; 4]; 4],
                    shade: [f.shade; 4],
                    light: [if g.glow { [15.0, 15.0] } else { light }; 4],
                    layer: g.layer,
                };
                mesh.push(mesher.atlas, &q);
                if g.two_sided {
                    q.pos.reverse();
                    q.uv.reverse();
                    mesh.push(mesher.atlas, &q);
                }
            }
        }
    }
}

fn blend(img: &mut RgbaImage, mask: &RgbaImage, tint: [f32; 3]) {
    for (x, y, p) in img.enumerate_pixels_mut() {
        let m = mask.get_pixel(x * mask.width() / 64, y * mask.height() / 64).0;
        let a = m[3] as f32 / 255.0;
        for i in 0..3 {
            p.0[i] = (p.0[i] as f32 * (1.0 - a) + m[i] as f32 * tint[i] * a).round() as u8;
        }
        p.0[3] = p.0[3].max(m[3]);
    }
}

fn field<'a>(v: &'a Nbt, k: &str) -> Option<&'a Nbt> {
    if let Nbt::Compound(c) = v { c.get(k) } else { None }
}

fn string(v: &Nbt) -> Option<&str> {
    if let Nbt::String(s) = v { Some(s) } else { None }
}

fn sherd_names(data: &Nbt) -> Vec<String> {
    match field(data, "sherds") {
        Some(Nbt::List(l)) => l.iter().filter_map(string).map(String::from).collect(),
        _ => vec![],
    }
}

/// `red;creeper=black;border=white`: the cloth colour, then patterns from the bottom up.
fn banner_key(color: &str, data: Option<&Nbt>) -> String {
    let mut key = color.to_string();
    if let Some(Nbt::List(l)) = data.and_then(|d| field(d, "patterns")) {
        for p in l {
            if let (Some(n), Some(c)) = (field(p, "pattern").and_then(string), field(p, "color").and_then(string)) {
                key += &format!(";{}={c}", n.trim_start_matches("minecraft:"));
            }
        }
    }
    key
}

/// The profile's texture value, which identifies a skin.
fn skin_key(data: Option<&Nbt>) -> Option<String> {
    profile_key(field(data?, "profile")?)
}

/// The skin an item wears, when it is a head.
pub(crate) fn item_skin(item: &Nbt) -> Option<String> {
    profile_key(field(field(item, "components")?, "minecraft:profile")?)
}

/// Texture values of every head in a world.
pub fn skins_in(world: &aib_core::World) -> FxHashSet<String> {
    let mut out = FxHashSet::default();
    for (_, s) in world.sections() {
        out.extend(s.block_entities.values().filter_map(|d| skin_key(Some(d))));
        for e in &s.entities {
            out.extend(["Item", "item"].iter().filter_map(|k| item_skin(e.field(k)?)));
            if let Some(Nbt::Compound(w)) = e.field("equipment") {
                out.extend(w.values().filter_map(item_skin));
            }
        }
    }
    out
}

fn profile_key(profile: &Nbt) -> Option<String> {
    let Nbt::List(props) = field(profile, "properties")? else { return None };
    props.iter().find(|p| field(p, "name").and_then(string) == Some("textures")).and_then(|p| field(p, "value")).and_then(string).map(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skulls_keep_off_the_block_behind() {
        let v = [Vec3::new(0.25, 0.0, 1.0), Vec3::new(0.75, 0.5, 1.000001), Vec3::new(1.016, 0.25, 0.5), Vec3::new(0.5, 0.75, 0.0)];
        let mut f = [Face { pos: v, uv: [[0.0; 2]; 4], shade: 1.0 }];
        off_edges(&mut f);
        assert!(f[0].pos[0].y > 0.001 && f[0].pos[0].z < 0.999 && f[0].pos[1].z < 0.999 && f[0].pos[3].z > 0.001);
        // Packed positions still tell the two apart, and everything else stays put.
        assert!((0.002 * crate::mesh::STEPS).round() >= 1.0);
        assert_eq!((f[0].pos[2], f[0].pos[0].x), (v[2], 0.25));
    }
}
