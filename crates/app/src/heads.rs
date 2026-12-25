//! Custom heads: getting their skins ready to draw, and showing them by themselves.
use crate::state::App;
use crate::view::{Font, SKY, camera};
use aib_assets::{setup, skins};
use aib_build::heads::{Head, Heads, LOCAL, SIDE};
use aib_core::{IVec3, World};
use anyhow::{Context, Result};
use base64::prelude::{BASE64_STANDARD, Engine};
use fastnbt::Value as Nbt;
use glam::Vec3;
use image::RgbaImage;
use rayon::prelude::*;

fn picture(h: &Head) -> RgbaImage {
    RgbaImage::from_raw(SIDE as u32, SIDE as u32, h.skin.clone()).expect("skins have a fixed size")
}

fn hash_of(value: &str) -> Result<String> {
    skins::hash(&BASE64_STANDARD.decode(value.trim()).context("this is not a texture value")?)
}

fn cache() -> Result<std::path::PathBuf> {
    Ok(setup::root()?.join("skins"))
}

/// A head that is already on Mojang's servers.
pub fn from_value(value: &str, from: String) -> Result<Head> {
    let img = skins::fetch(&hash_of(value)?, &cache()?)?;
    Ok(Head { skin: img.into_raw(), script: None, value: Some(value.trim().into()), from })
}

pub fn from_player(name: &str) -> Result<Head> {
    from_value(&skins::of_player(name)?, format!("{name}'s skin"))
}

pub fn from_file(path: &std::path::Path) -> Result<Head> {
    let img = skins::decode(&std::fs::read(path).with_context(|| format!("opening {}", path.display()))?)?;
    Ok(Head { skin: img.into_raw(), script: None, value: None, from: "a skin file".into() })
}

pub fn publish(h: &Head) -> Result<String> {
    let mut png = vec![];
    picture(h).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)?;
    let key = std::env::var("MINESKIN_API_KEY").ok().filter(|k| !k.is_empty());
    let value = skins::publish(&png, key.as_deref())?;
    hash_of(&value)?;
    Ok(value)
}

impl App {
    /// Makes the project's heads ready to draw, redoing only those that were repainted.
    pub fn wear(&mut self, heads: &Heads) {
        let gone: Vec<String> = self.worn.keys().filter(|n| !heads.contains_key(*n)).cloned().collect();
        let new: Vec<_> = heads.iter().filter(|(n, h)| self.worn.get(*n) != Some(&h.skin)).collect();
        if !gone.is_empty() || !new.is_empty() {
            self.forget_scene();
        }
        for n in gone {
            self.worn.remove(&n);
            self.special.remove_skin(&format!("{LOCAL}{n}"));
        }
        for (n, h) in new {
            self.special.add_skin(&mut self.assets.atlas, &format!("{LOCAL}{n}"), &picture(h));
            self.worn.insert(n.clone(), h.skin.clone());
        }
    }

    /// Downloads the skins of heads that came with an imported build. Ones that fail keep a default face.
    pub fn fetch_skins(&mut self, world: &World) {
        let want: Vec<String> = aib_render::special::skins_in(world).into_iter().filter(|k| !k.starts_with(LOCAL) && !self.special.has_skin(k) && !self.no_skin.contains(k)).collect();
        let Ok(cache) = cache() else { return };
        let got: Vec<_> = want.into_par_iter().map(|k| (hash_of(&k).and_then(|h| skins::fetch(&h, &cache)), k)).collect();
        for (r, k) in got {
            match r {
                Ok(img) => self.special.add_skin(&mut self.assets.atlas, &k, &img),
                Err(e) => {
                    eprintln!("a head keeps the default face: {e:#}");
                    self.no_skin.insert(k);
                }
            }
        }
    }
}

/// Heads side by side, larger than life. Every view shows all of them.
pub fn render(app: &mut App, heads: &Heads, names: &[&str], views: &[String]) -> Result<RgbaImage> {
    let reg = app.assets.registry.clone();
    let head = reg.parse_state("player_head[rotation=8]")?;
    let mut w = World::default();
    let across = (names.len() as f32).sqrt().ceil() as i32;
    let spot = |i: usize| IVec3::new(i as i32 % across * 2, 0, i as i32 / across * 2);
    for (i, n) in names.iter().enumerate() {
        let map = |k: &str, v: Nbt| Nbt::Compound([(k.to_string(), v)].into());
        let Nbt::Compound(mut p) = map("name", Nbt::String("textures".into())) else { unreachable!() };
        p.insert("value".into(), Nbt::String(format!("{LOCAL}{n}")));
        w.set(spot(i), head);
        w.set_block_entity(spot(i), Some(map("profile", map("properties", Nbt::List(vec![Nbt::Compound(p)])))));
    }
    // The open project's heads would otherwise be put back while drawing.
    let project = app.project.take();
    app.wear(heads);
    let shown = app.show(&w);
    app.project = project;
    shown?;
    let points: Vec<Vec3> = (0..names.len()).flat_map(|i| [Vec3::new(0.2, 0.0, 0.2), Vec3::new(0.8, 0.55, 0.8), Vec3::new(0.2, 0.55, 0.8), Vec3::new(0.8, 0.0, 0.2)].map(|c| spot(i).as_vec3() + c)).collect();
    let columns = (views.len() as u32).min(2);
    let (pw, ph) = (1000 / columns, 1000 / columns * 9 / 10);
    let mut out = RgbaImage::new(pw * columns, ph * (views.len() as u32).div_ceil(columns));
    let font = Font::new(app)?;
    app.shots.clear();
    for (i, v) in views.iter().enumerate() {
        let cam = camera(v, &points, pw as f32 / ph as f32)?;
        let mut img = app.gpu.as_ref().unwrap().lock().unwrap().render(&cam, pw, ph, SKY)?;
        font.draw(&mut img, 6, 6, v, 2);
        let m = cam.matrix(pw as f32 / ph as f32);
        for (i, n) in names.iter().enumerate().filter(|_| names.len() > 1) {
            if let Some(p) = crate::view::project(m, spot(i).as_vec3() + Vec3::new(0.5, 0.0, 0.9), pw, ph) {
                font.draw(&mut img, p.x as i32 - font.width(n), p.y as i32 + 2, n, 2);
            }
        }
        image::imageops::replace(&mut out, &img, (i as u32 % columns * pw) as i64, (i as u32 / columns * ph) as i64);
    }
    Ok(out)
}
