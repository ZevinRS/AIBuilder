//! Finding blocks by name, colour or kind.
use crate::state::App;
use aib_core::{Block, StateId};
use anyhow::{Context, Result};

/// Average colour of a block as it appears, or `None` if it has no ordinary model.
pub fn color(app: &App, b: &Block) -> Option<[f32; 3]> {
    let a = &app.assets;
    let info = a.registry.info(b.default);
    let (mut sum, mut weight) = ([0.0; 3], 0.0);
    for q in a.models.get(b.default).iter().filter_map(|c| c.first()).flat_map(|(_, m)| &m.quads) {
        let (c, coverage) = a.atlas.average(q.sprite);
        let tint = q.tint.and_then(|i| info.tints.get(i as usize)).map_or([1.0; 3], |t| match t {
            aib_core::registry::Tint::Color(c) => aib_render::mesh::rgb(*c),
            aib_core::registry::Tint::Biome(n) if n == "grass" => aib_render::mesh::rgb(0x91bd59),
            aib_core::registry::Tint::Biome(n) if n == "water" => aib_render::mesh::rgb(0x3f76e4),
            _ => aib_render::mesh::rgb(0x77ab2f),
        });
        let area = (q.pos[1] - q.pos[0]).cross(q.pos[2] - q.pos[1]).length() * coverage;
        (0..3).for_each(|i| sum[i] += c[i] * tint[i] * area);
        weight += area;
    }
    (weight > 0.0).then(|| sum.map(|c| c / weight))
}

fn parse_color(s: &str) -> Result<[f32; 3]> {
    if let Some((_, c)) = aib_render::special::DYES.iter().find(|(n, _)| *n == s) {
        return Ok(aib_render::mesh::rgb(*c).map(|v| v * 255.0));
    }
    let hex = s.trim_start_matches('#');
    let v = u32::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 6).with_context(|| format!("\"{s}\" is not a colour; use #rrggbb or a dye name"))?;
    Ok(aib_render::mesh::rgb(v).map(|v| v * 255.0))
}

/// Colour difference weighted for how the eye sees it.
fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    let r = (a[0] + b[0]) / 2.0;
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    ((2.0 + r / 256.0) * d[0] * d[0] + 4.0 * d[1] * d[1] + (2.0 + (255.0 - r) / 256.0) * d[2] * d[2]).sqrt()
}

pub fn search(app: &App, query: Option<&str>, near: Option<&str>, full_only: bool, limit: usize) -> Result<String> {
    let reg = &app.assets.registry;
    let words: Vec<String> = query.unwrap_or("").to_lowercase().split_whitespace().map(|w| w.trim_end_matches('s').to_string()).collect();
    let target = near.map(parse_color).transpose()?;
    let limits = app.project.as_ref().map(|p| p.limits.clone()).unwrap_or_default();
    let mut hits: Vec<(f32, &Block, Option<[f32; 3]>)> = reg
        .blocks
        .iter()
        .filter(|b| limits.against(reg, b.default).is_none())
        .filter(|b| words.iter().all(|w| b.short().contains(w)) && (!full_only || reg.info(b.default).full_cube))
        .filter_map(|b| {
            let c = color(app, b);
            let score = match target {
                Some(t) => distance(t, c?),
                None => b.short().len() as f32,
            };
            Some((score, b, c))
        })
        .collect();
    if hits.is_empty() {
        return Ok(match query {
            Some(q) => {
                let near: Vec<String> = reg.suggest(q).into_iter().filter(|n| reg.find(n).is_some_and(|b| limits.against(reg, b.default).is_none())).collect();
                format!("No blocks match \"{q}\". Similar: {}", near.join(", "))
            }
            None => "No blocks match.".into(),
        });
    }
    hits.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total = hits.len();
    let mut out = String::new();
    for (_, b, c) in hits.iter().take(limit) {
        out += b.short();
        if let Some(c) = c {
            out += &format!(" #{:02x}{:02x}{:02x}", c[0] as u8, c[1] as u8, c[2] as u8);
        }
        if let Some(v) = aib_core::versions::block_added(b.short()) {
            out += &format!(" since {v}");
        }
        // Properties are only worth listing when the search is specific.
        if total <= 6 {
            let props: Vec<String> = b.props.iter().map(|p| format!("{}={}{}", p.name, reg.get(b.default, &p.name).unwrap(), format!("({})", p.values.join("|")))).collect();
            if !props.is_empty() {
                out += &format!(" [{}]", props.join(", "));
            }
        }
        out.push('\n');
    }
    if total > limit {
        out += &format!("... and {} more\n", total - limit);
    }
    Ok(out)
}

pub fn count(app: &App, it: impl Iterator<Item = StateId>) -> Vec<(String, u64)> {
    let mut n = std::collections::HashMap::<u16, u64>::new();
    it.for_each(|s| *n.entry(app.assets.registry.info(s).block).or_default() += 1);
    let mut v: Vec<_> = n.into_iter().filter(|(b, _)| *b != 0).map(|(b, c)| (app.assets.registry.blocks[b as usize].short().to_string(), c)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v
}
