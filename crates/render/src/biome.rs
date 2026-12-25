//! The colours each biome gives grass, leaves and water, worked out as the game does.
use crate::mesh::Tints;
use aib_assets::Source;
use aib_core::{IVec3, World};
use anyhow::Result;
use serde_json::Value;
use std::collections::HashMap;

pub struct BiomeColors(HashMap<String, Tints>);

impl BiomeColors {
    pub fn load(source: &mut Source) -> Result<BiomeColors> {
        const DIR: &str = "data/minecraft/worldgen/biome/";
        let maps = [source.texture("colormap/grass")?, source.texture("colormap/foliage")?, source.texture("colormap/dry_foliage")?];
        let mut out = HashMap::new();
        for path in source.list(DIR) {
            let v = source.json(&path)?;
            let number = |k: &str| v[k].as_f64().unwrap_or(0.5).clamp(0.0, 1.0) as f32;
            let (heat, rain) = (number("temperature"), number("downfall") * number("temperature"));
            let set = |k: &str| match &v["effects"][k] {
                Value::String(s) => u32::from_str_radix(s.trim_start_matches('#'), 16).ok(),
                Value::Number(n) => n.as_i64().map(|n| n as u32 & 0xffffff),
                _ => None,
            };
            let color = |k: &str, map: usize| {
                set(k).unwrap_or_else(|| {
                    let p = maps[map].get_pixel(((1.0 - heat) * 255.0) as u32, ((1.0 - rain) * 255.0) as u32).0;
                    (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32
                })
            };
            let mut t = Tints { grass: color("grass_color", 0), foliage: color("foliage_color", 1), dry_foliage: color("dry_foliage_color", 2), water: set("water_color").unwrap_or(0x3f76e4) };
            match v["effects"]["grass_color_modifier"].as_str() {
                Some("dark_forest") => t.grass = ((t.grass & 0xfefefe) + 0x28340a) >> 1,
                // The game also mixes in a second, darker green here and there.
                Some("swamp") => t.grass = 0x6a7039,
                _ => {}
            }
            out.insert(path[DIR.len()..].trim_end_matches(".json").to_string(), t);
        }
        Ok(BiomeColors(out))
    }

    fn get(&self, name: &str) -> Tints {
        self.0.get(name).copied().unwrap_or_default()
    }

    /// The colours of each biome a world uses, in the world's own order.
    pub(crate) fn of(&self, world: &World) -> Vec<Tints> {
        world.biome_names().iter().map(|n| self.get(n)).collect()
    }
}

/// The biome found under most of a build.
pub(crate) fn commonest(world: &World) -> usize {
    let mut n = vec![0usize; world.biome_names().len()];
    let chunks: std::collections::HashSet<(i32, i32)> = world.sections().map(|(k, _)| (k.x, k.z)).collect();
    for (x, z) in chunks {
        (0..16).for_each(|i| n[world.biome_index(x * 16 + i % 4 * 4, z * 16 + i / 4 * 4) as usize] += 1);
    }
    (0..n.len()).rev().max_by_key(|i| n[*i]).unwrap_or(0)
}

/// Colours for the columns of one section.
pub(crate) enum Columns {
    Same(Tints),
    Each(Vec<Tints>),
}

impl Columns {
    pub fn new(world: &World, tints: &[Tints], key: IVec3) -> Columns {
        // Neighbouring biomes blend over five blocks.
        const R: i32 = 2;
        const W: i32 = 16 + 2 * R;
        if tints.len() == 1 {
            return Columns::Same(tints[0]);
        }
        let near: Vec<u8> = (0..W * W).map(|i| world.biome_index(key.x * 16 + i % W - R, key.z * 16 + i / W - R)).collect();
        if near.iter().all(|b| *b == near[0]) {
            return Columns::Same(tints[near[0] as usize]);
        }
        let mix = |x: i32, z: i32, of: fn(&Tints) -> u32| {
            let mut sum = [0u32; 3];
            for i in 0..25 {
                let c = of(&tints[near[((z + i / 5) * W + x + i % 5) as usize] as usize]);
                (0..3).for_each(|k| sum[k] += c >> (16 - 8 * k) & 255);
            }
            sum.iter().fold(0, |a, s| a << 8 | s / 25)
        };
        Columns::Each((0..256).map(|i| (i % 16, i / 16)).map(|(x, z)| Tints { grass: mix(x, z, |t| t.grass), foliage: mix(x, z, |t| t.foliage), dry_foliage: mix(x, z, |t| t.dry_foliage), water: mix(x, z, |t| t.water) }).collect())
    }

    pub fn at(&self, p: IVec3) -> &Tints {
        match self {
            Columns::Same(t) => t,
            Columns::Each(v) => &v[(p.z * 16 + p.x) as usize],
        }
    }
}
