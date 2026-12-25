//! Shows models by themselves on a grid of blocks, for working on their detail.
use crate::state::App;
use crate::view::{Font, SKY, camera, project};
use aib_build::model::{Model, PIXELS, make};
use aib_core::{Registry, World};
use anyhow::{Result, bail};
use glam::{DVec3, Vec3};
use image::RgbaImage;
use std::sync::Arc;
use std::time::Duration;

/// Shown larger than life, since cameras are made for things the size of buildings.
pub const SCALE: f64 = 4.0;

fn reach(m: &Model) -> (DVec3, DVec3) {
    let (lo, hi) = m.bounds().unwrap_or_default();
    ((lo + 0.001).floor(), (hi - 0.001).ceil())
}

/// The model with lines under it, one block apart.
pub fn bench(reg: &Arc<Registry>, m: &Model) -> World {
    let mut w = m.world(reg, SCALE);
    let (lo, hi) = reach(m);
    let (lo, hi) = (lo * PIXELS, hi * PIXELS);
    let lines = format!(
        r#"for x={x1},{x2},16 do part{{x=x-0.2,y=-0.3,z={z1},size={{0.4,0.2,{dz}}},block="gray_concrete"}} end
        for z={z1},{z2},16 do part{{x={x1},y=-0.31,z=z-0.2,size={{{dx},0.2,0.4}},block="gray_concrete"}} end"#,
        x1 = lo.x, x2 = hi.x, z1 = lo.z, z2 = hi.z, dx = hi.x - lo.x, dz = hi.z - lo.z
    );
    if let Ok((grid, _)) = make(reg, "", &Default::default(), &Default::default(), &lines, Duration::from_secs(2)) {
        grid.world(reg, SCALE).entities().for_each(|e| w.add_entity((**e).clone()));
    }
    w
}

pub fn render(app: &mut App, m: &Model, views: &[String], focus: Option<&str>) -> Result<RgbaImage> {
    let points: Vec<Vec3> = m.corners(focus).into_iter().map(|p| (p * SCALE).as_vec3()).collect();
    if points.is_empty() {
        bail!("no group or part is named \"{}\"; there are {}", focus.unwrap_or_default(), m.names().join(", "));
    }
    let reg = app.assets.registry.clone();
    app.show(&bench(&reg, m))?;
    let columns = (views.len() as u32).min(2);
    let (w, h) = (1400 / columns, 1400 / columns * 4 / 5);
    let mut out = RgbaImage::new(w * columns, h * (views.len() as u32).div_ceil(columns));
    let font = Font::new(app)?;
    let (lo, hi) = reach(m);
    let top = m.bounds().map_or(0.0, |b| b.1.y);
    // Rulers in pixels along two edges of the grid and up one corner.
    let mut marks: Vec<(DVec3, String)> = vec![];
    let count = |a: f64, b: f64, step: f64| (0..=((b - a) / step) as i32).map(move |i| a + i as f64 * step);
    let step = |a: f64, b: f64| if b - a > 4.0 { 2.0 } else if b - a > 1.0 { 1.0 } else { 0.5 };
    marks.extend(count(lo.x, hi.x, step(lo.x, hi.x)).map(|x| (DVec3::new(x, 0.0, hi.z), format!("x{}", x * PIXELS))));
    marks.extend(count(lo.z, hi.z, step(lo.z, hi.z)).filter(|z| *z < hi.z).map(|z| (DVec3::new(hi.x, 0.0, z), format!("z{}", z * PIXELS))));
    marks.extend(count(0.0, top, step(0.0, top)).skip(1).map(|y| (DVec3::new(lo.x, y, hi.z), format!("y{}", y * PIXELS))));
    app.shots.clear();
    for (i, v) in views.iter().enumerate() {
        let cam = camera(v, &points, w as f32 / h as f32)?;
        let mut img = app.gpu.as_ref().unwrap().lock().unwrap().render(&cam, w, h, SKY)?;
        let matrix = cam.matrix(w as f32 / h as f32);
        for (p, t) in &marks {
            if let Some(p) = project(matrix, (*p * SCALE).as_vec3(), w, h) {
                font.draw(&mut img, p.x as i32 - font.width(t), p.y as i32 + 3, t, 2);
            }
        }
        font.draw(&mut img, 6, 6, v, 2);
        image::imageops::replace(&mut out, &img, (i as u32 % columns * w) as i64, (i as u32 / columns * h) as i64);
    }
    Ok(out)
}
