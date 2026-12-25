//! Renders a small test scene: `cargo run --example scene -- out.png`
use aib_assets::{Assets, setup};
use aib_core::{IVec3, World};
use aib_render::{Camera, Light, Renderer, mesh::Mesher, special::Special};
use rayon::prelude::*;
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let out = std::env::args().nth(1).unwrap_or("scene.png".into());
    let t = Instant::now();
    let mut a = Assets::load(setup::DEFAULT_VERSION)?;
    let mut special = Special::new(&mut a)?;
    special.plain_banners(&mut a)?;
    eprintln!("assets {:?}", t.elapsed());
    let mut w = World::default();
    let r = &a.registry;
    let s = |t: &str| r.parse_state(t).unwrap();
    w.fill(IVec3::new(0, 0, 0), IVec3::new(12, 0, 8), s("grass_block"));
    w.fill(IVec3::new(0, 1, 0), IVec3::new(12, 4, 0), s("stone_bricks"));
    for (x, z, b) in [
        (1, 2, "oak_stairs[facing=north]"), (2, 2, "oak_stairs[facing=east]"), (4, 2, "chest[facing=south]"), (6, 2, "player_head[rotation=8]"),
        (7, 2, "skeleton_skull[rotation=9]"), (8, 2, "creeper_head[rotation=7]"), (10, 2, "red_banner[rotation=0]"), (11, 2, "blue_banner[rotation=2]"),
        (1, 4, "oak_sign[rotation=0]"), (2, 4, "red_bed[facing=north,part=foot]"), (2, 3, "red_bed[facing=north,part=head]"), (4, 4, "bell[attachment=floor]"), (6, 4, "decorated_pot"), (8, 4, "purple_shulker_box"),
        (10, 4, "enchanting_table"), (1, 6, "short_grass"), (2, 6, "poppy"), (3, 6, "oak_fence[east=true]"), (4, 6, "oak_fence[west=true,east=true]"), (5, 6, "oak_fence[west=true]"),
        (7, 6, "lantern"), (8, 6, "glass"), (9, 6, "red_stained_glass"), (10, 6, "oak_leaves"), (11, 6, "copper_golem_statue"), (12, 4, "conduit"), (12, 6, "dragon_head[rotation=6]"),
    ] {
        w.set(IVec3::new(x, 1, z), s(b));
    }
    w.set(IVec3::new(5, 3, 1), s("wall_torch[facing=south]"));
    w.set(IVec3::new(3, 3, 1), s("yellow_wall_banner[facing=south]"));
    w.set(IVec3::new(8, 3, 1), s("zombie_wall_head[facing=south]"));
    let line = |t: &[&str], color: &str, glow: i8| {
        let messages = fastnbt::Value::List(t.iter().map(|l| fastnbt::Value::String(l.to_string())).collect());
        let side: std::collections::HashMap<String, fastnbt::Value> = [("messages".into(), messages), ("color".into(), fastnbt::Value::String(color.into())), ("has_glowing_text".into(), fastnbt::Value::Byte(glow))].into();
        fastnbt::Value::Compound([("front_text".to_string(), fastnbt::Value::Compound(side))].into())
    };
    for (x, y, z, b, t) in [
        (1, 1, 4, "oak_sign[rotation=0]", line(&["Welcome", "to the", "Test Scene", "\u{e9}\u{e8} 1234"], "black", 0)),
        (0, 3, 1, "spruce_wall_sign[facing=south]", line(&["", "Glowing", "text", ""], "yellow", 1)),
        (10, 3, 1, "dark_oak_wall_hanging_sign[facing=south]", line(&["Bakery", "open", "", "daily"], "red", 0)),
    ] {
        w.set(IVec3::new(x, y, z), s(b));
        w.set_block_entity(IVec3::new(x, y, z), Some(t));
    }
    // A stepped pool: two sources, water running down to a lower level, and lava behind glass.
    w.fill(IVec3::new(0, -3, 9), IVec3::new(12, 0, 16), s("stone"));
    w.fill(IVec3::new(1, -1, 10), IVec3::new(4, 0, 14), s("water"));
    w.set(IVec3::new(2, 0, 14), s("oak_stairs[facing=south,waterlogged=true]"));
    w.set(IVec3::new(3, 0, 12), s("glass"));
    for x in 5..=8 {
        w.fill(IVec3::new(x, 0, 10), IVec3::new(x, 0, 14), s(&format!("water[level={}]", x - 4)));
    }
    w.fill(IVec3::new(10, 0, 10), IVec3::new(11, 0, 14), s("lava"));
    w.set(IVec3::new(5, 0, 16), s("water[level=8]"));
    w.set(IVec3::new(5, 0, 15), s("water[level=2]"));
    let t = Instant::now();
    let light = Light::compute(r, &w);
    eprintln!("light {:?}", t.elapsed());
    let colors = aib_render::biome::BiomeColors::load(&mut a.source).unwrap();
    let mesher = Mesher::new(&a, &special, &colors, &w);
    let t = Instant::now();
    let keys: Vec<IVec3> = w.sections().map(|(k, _)| k).collect();
    let meshes: Vec<_> = keys.par_iter().map(|k| (*k, mesher.section(&w, &light, *k))).collect();
    eprintln!("mesh {:?}, {} quads", t.elapsed(), meshes.iter().map(|m| m.1.opaque.len() + m.1.translucent.len()).sum::<usize>() / 4);
    let t = Instant::now();
    let mut gpu = Renderer::new()?;
    gpu.sync_atlas(&mut a.atlas);
    gpu.set_sections(meshes);
    eprintln!("gpu start {:?} on {}", t.elapsed(), gpu.adapter);
    let t = Instant::now();
    let (lo, hi) = w.bounds().unwrap();
    let cam = Camera::orbit(lo.as_vec3(), hi.as_vec3() + 1.0, 20.0, 32.0, false, 1.6);
    gpu.render(&cam, 1280, 800, [0.62, 0.75, 1.0])?.save(&out)?;
    eprintln!("render {:?}", t.elapsed());
    // Close-ups, where text and textures are large enough to judge.
    for (name, lo, hi) in [("signs", (0, 1, 1), (2, 3, 4)), ("hanging", (10, 2, 1), (11, 3, 1)), ("water", (1, 0, 10), (8, 1, 16))] {
        let cam = Camera::orbit(IVec3::from(lo).as_vec3(), IVec3::from(hi).as_vec3() + 1.0, 8.0, if name == "water" { 40.0 } else { 12.0 }, false, 1.6);
        gpu.render(&cam, 960, 600, [0.62, 0.75, 1.0])?.save(out.replace(".png", &format!("_{name}.png")))?;
    }
    Ok(())
}
