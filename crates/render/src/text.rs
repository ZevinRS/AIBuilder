//! Sign text in the game's own font.
use crate::mesh::{Mesh, Mesher, Quad, rgb};
use aib_assets::{Assets, Layer, SpriteId};
use aib_core::StateId;
use anyhow::{Context, Result};
use fastnbt::Value as Nbt;
use glam::{Mat4, Vec3};
use rustc_hash::FxHashMap;

struct Glyph {
    sprite: SpriteId,
    /// Corners within the sprite.
    uv: [f32; 4],
    size: [f32; 2],
    /// Distance from the top of the line.
    top: f32,
    advance: i32,
}

#[derive(Default)]
pub struct Font {
    glyphs: FxHashMap<char, Glyph>,
    spaces: FxHashMap<char, i32>,
}

impl Font {
    pub fn load(a: &mut Assets) -> Result<Font> {
        let mut f = Font::default();
        for file in ["space", "default"] {
            let v = a.source.json(&format!("assets/minecraft/font/include/{file}.json"))?;
            for p in v["providers"].as_array().context("bad font")? {
                match p["type"].as_str() {
                    Some("space") => {
                        for (c, w) in p["advances"].as_object().context("bad font spaces")? {
                            f.spaces.extend(c.chars().next().map(|c| (c, w.as_f64().unwrap_or(0.0) as i32)));
                        }
                    }
                    Some("bitmap") => f.bitmap(a, p)?,
                    _ => {}
                }
            }
        }
        Ok(f)
    }

    fn bitmap(&mut self, a: &mut Assets, p: &serde_json::Value) -> Result<()> {
        let file = p["file"].as_str().context("font has no file")?.trim_end_matches(".png").to_string();
        let img = a.source.texture(&file)?;
        let sprite = a.atlas.insert(&file, &img);
        let rows: Vec<Vec<char>> = p["chars"].as_array().context("font has no characters")?.iter().map(|r| r.as_str().unwrap_or("").chars().collect()).collect();
        let columns = rows.first().map_or(1, |r| r.len().max(1)) as u32;
        let (cw, ch) = (img.width() / columns, img.height() / rows.len() as u32);
        let height = p["height"].as_f64().unwrap_or(8.0) as f32;
        let ascent = p["ascent"].as_f64().unwrap_or(7.0) as f32;
        let scale = height / ch as f32;
        for (y, row) in rows.iter().enumerate() {
            for (x, c) in row.iter().enumerate().filter(|(_, c)| **c != '\0') {
                let (x0, y0) = (x as u32 * cw, y as u32 * ch);
                let used = (0..cw).rev().find(|x| (0..ch).any(|y| img.get_pixel(x0 + x, y0 + y).0[3] != 0)).map_or(0, |x| x + 1);
                let (w, h) = (img.width() as f32, img.height() as f32);
                self.glyphs.entry(*c).or_insert(Glyph {
                    sprite,
                    uv: [x0 as f32 / w, y0 as f32 / h, (x0 + cw) as f32 / w, (y0 + ch) as f32 / h],
                    size: [cw as f32 * scale, height],
                    top: 7.0 - ascent,
                    advance: (0.5 + used as f32 * scale) as i32 + 1,
                });
            }
        }
        Ok(())
    }

    fn advance(&self, c: char) -> i32 {
        self.spaces.get(&c).copied().or_else(|| self.glyphs.get(&c).or_else(|| self.glyphs.get(&'?')).map(|g| g.advance)).unwrap_or(0)
    }

    pub fn width(&self, s: &str) -> i32 {
        s.chars().map(|c| self.advance(c)).sum()
    }

    /// The letters of one line, starting at the origin of `m`.
    pub(crate) fn line(&self, line: &str, m: Mat4, color: [f32; 3], light: [f32; 2]) -> Vec<Quad> {
        let mut out = vec![];
        let mut x = 0.0;
        for c in line.chars() {
            if !self.spaces.contains_key(&c)
                && let Some(g) = self.glyphs.get(&c).or_else(|| self.glyphs.get(&'?'))
            {
                let [u0, v0, u1, v1] = g.uv;
                let (x1, y0, y1) = (x + g.size[0], g.top, g.top + g.size[1]);
                out.push(Quad {
                    pos: [[x, y0], [x, y1], [x1, y1], [x1, y0]].map(|[x, y]| m.transform_point3(Vec3::new(x, y, 0.0))),
                    uv: [[u0, v0], [u0, v1], [u1, v1], [u1, v0]],
                    sprite: g.sprite,
                    color: [[color[0], color[1], color[2], 1.0]; 4],
                    shade: [1.0; 4],
                    light: [light; 4],
                    layer: Layer::Cutout,
                });
            }
            x += self.advance(c) as f32;
        }
        out
    }

    /// What the game shows of a line too wide for its sign: the part before the wrap.
    fn fit<'a>(&self, s: &'a str, max: i32) -> &'a str {
        let mut w = 0;
        for (i, c) in s.char_indices() {
            w += self.advance(c);
            if w > max && i > 0 {
                return &s[..if c == ' ' { i } else { s[..i].rfind(' ').unwrap_or(i) }];
            }
        }
        s
    }
}

fn text_color(name: &str) -> u32 {
    match name {
        "white" => 0xffffff,
        "orange" => 0xff681f,
        "magenta" => 0xff00ff,
        "light_blue" => 0x9ac0cd,
        "yellow" => 0xffff00,
        "lime" => 0xbfff00,
        "pink" => 0xff69b4,
        "gray" => 0x808080,
        "light_gray" => 0xd3d3d3,
        "cyan" => 0x00ffff,
        "purple" => 0xa020f0,
        "blue" => 0x0000ff,
        "brown" => 0x8b4513,
        "green" => 0x00ff00,
        "red" => 0xff0000,
        _ => 0,
    }
}

/// The words of a text component, without its styling.
pub(crate) fn plain(v: &Nbt) -> String {
    match v {
        Nbt::String(s) => s.clone(),
        Nbt::Compound(c) => {
            let mut s = c.get("text").map(plain).unwrap_or_default();
            if let Some(Nbt::List(l)) = c.get("extra") {
                s.extend(l.iter().map(plain));
            }
            s
        }
        _ => String::new(),
    }
}

impl Mesher<'_> {
    pub(crate) fn sign(&self, mesh: &mut Mesh, s: StateId, at: Vec3, data: &Nbt, light: [f32; 2]) {
        let Nbt::Compound(data) = data else { return };
        let b = self.reg.block(s);
        let hanging = b.is("CeilingHangingSignBlock") || b.is("WallHangingSignBlock");
        let turn = match self.reg.get(s, "rotation").and_then(|r| r.parse::<f32>().ok()) {
            Some(r) => r * 22.5,
            None => match self.reg.get(s, "facing") {
                Some("west") => 90.0,
                Some("north") => 180.0,
                Some("east") => 270.0,
                _ => 0.0,
            },
        };
        let turn = Mat4::from_rotation_y(-f32::to_radians(turn));
        let mv = |x, y, z| Mat4::from_translation(Vec3::new(x, y, z));
        let (base, offset, scale, line_height, max) = if hanging {
            (mv(0.5, 0.9375, 0.5) * turn * mv(0.0, -0.3125, 0.0), mv(0.0, -0.32, 0.073), 0.0140625, 9, 60)
        } else {
            let wall = if b.is("WallSignBlock") { mv(0.0, -0.3125, -0.4375) } else { Mat4::IDENTITY };
            (mv(0.5, 0.5, 0.5) * turn * wall, mv(0.0, 1.0 / 3.0, 0.046666667), 0.010416667, 10, 90)
        };
        for (key, flip) in [("front_text", 0.0), ("back_text", std::f32::consts::PI)] {
            let Some(Nbt::Compound(side)) = data.get(key) else { continue };
            let Some(Nbt::List(lines)) = side.get("messages") else { continue };
            let color = if let Some(Nbt::String(c)) = side.get("color") { text_color(c) } else { 0 };
            let glow = matches!(side.get("has_glowing_text"), Some(Nbt::Byte(1)));
            let bright = rgb(color);
            let dark = if color == 0 && glow { rgb(0xf0ebcc) } else { bright.map(|c| c * 0.4) };
            let light = if glow { [15.0, 15.0] } else { light };
            let m = Mat4::from_translation(at) * base * Mat4::from_rotation_y(flip) * offset * Mat4::from_scale(Vec3::new(scale, -scale, scale));
            for (i, line) in lines.iter().take(4).enumerate() {
                let line = plain(line);
                let line = self.special.font.fit(&line, max);
                let x = -self.special.font.width(line) / 2;
                let y = i as i32 * line_height - 2 * line_height;
                if glow {
                    for (dx, dy) in (-1..=1).flat_map(|dx| (-1..=1).map(move |dy| (dx, dy))).filter(|d| *d != (0, 0)) {
                        self.special.font.line(line, m * mv((x + dx) as f32, (y + dy) as f32, 0.0), dark, light).iter().for_each(|q| mesh.push(self.atlas, q));
                    }
                }
                self.special.font.line(line, m * mv(x as f32, y as f32, if glow { 0.2 } else { 0.0 }), if glow { bright } else { dark }, light).iter().for_each(|q| mesh.push(self.atlas, q));
            }
        }
    }
}
