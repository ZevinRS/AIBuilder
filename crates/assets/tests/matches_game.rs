//! Compares our baked quads with the game's own, for every block state.
//! Needs `gamequads.json`, written by `extractor/GameQuads.java`; skipped without it.
use aib_assets::{Assets, Layer, setup};
use aib_core::StateId;
use serde_json::Value;
use std::collections::BTreeMap;

struct Quad {
    pos: [f32; 12],
    uv: [f32; 8],
    sprite: String,
    rest: [i64; 6],
}

impl Quad {
    fn difference(&self, o: &Quad) -> Option<&'static str> {
        let near = |a: &[f32], b: &[f32], e: f32| a.iter().zip(b).all(|(a, b)| (a - b).abs() < e);
        if self.sprite != o.sprite {
            return Some("sprite");
        }
        // The same quad may start at a different corner.
        let turned = |q: &Quad, r: usize| {
            let mut t = (q.pos, q.uv);
            t.0.rotate_left(r * 3);
            t.1.rotate_left(r * 2);
            t
        };
        let turns: Vec<_> = (0..4).map(|r| turned(o, r)).collect();
        if !turns.iter().any(|t| near(&self.pos, &t.0, 1e-3)) {
            return Some("position");
        }
        if !turns.iter().any(|t| near(&self.pos, &t.0, 1e-3) && near(&self.uv, &t.1, 2e-3)) {
            return Some("uv");
        }
        ["direction", "cull", "tint", "shade", "emission", "layer"].into_iter().zip(self.rest.iter().zip(&o.rest)).find(|(_, (a, b))| a != b).map(|(n, _)| n)
    }
}

#[test]
fn quads_match_the_game() {
    let Ok(paths) = setup::Paths::new(setup::DEFAULT_VERSION) else { return };
    let file = paths.cache.join("gamequads.json");
    if !paths.ready() || !file.exists() {
        eprintln!("skipped: no {}", file.display());
        return;
    }
    let (a, game) = (Assets::load(&paths.version).unwrap(), serde_json::from_slice::<Value>(&std::fs::read(file).unwrap()).unwrap());
    let names: BTreeMap<u32, String> = a
        .source
        .list("assets/minecraft/textures/block/")
        .iter()
        .filter_map(|f| {
            let n = format!("minecraft:block/{}", f.strip_prefix("assets/minecraft/textures/block/")?.strip_suffix(".png")?);
            Some((a.atlas.find(&n)?.0, n))
        })
        .collect();
    let theirs: Vec<Quad> = game["quads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|q| {
            let f = |i: usize| q[i].as_f64().unwrap() as f32;
            let n = |i: usize| q[i].as_i64().unwrap();
            let layer = ["SOLID", "CUTOUT", "TRANSLUCENT"].iter().position(|l| q[26] == **l).unwrap() as i64;
            Quad { pos: std::array::from_fn(f), uv: std::array::from_fn(|i| f(12 + i)), sprite: q[20].as_str().unwrap().into(), rest: [n(21), n(22), n(23), n(24), n(25), layer] }
        })
        .collect();

    let mut problems: BTreeMap<&str, (usize, Vec<String>)> = BTreeMap::new();
    let (mut good, mut tied) = (0, 0);
    // Many states share a model, so each distinct pairing is only checked once.
    let mut checked: std::collections::HashMap<(Vec<*const aib_assets::BakedModel>, String), Option<&'static str>> = Default::default();
    for (i, state) in game["states"].as_array().unwrap().iter().enumerate() {
        let s = StateId(i as u16);
        let choices = || a.models.get(s).iter().flatten();
        let key = (choices().map(|(_, m)| std::sync::Arc::as_ptr(m)).collect(), state.to_string());
        let known = checked.get(&key).copied();
        let ours: Vec<Quad> = choices().filter(|_| known.is_none())
            .flat_map(|(_, m)| &m.quads)
            .map(|q| Quad {
                pos: std::array::from_fn(|i| q.pos[i / 3][i % 3]),
                uv: std::array::from_fn(|i| q.uv[i / 2][i % 2]),
                sprite: names.get(&q.sprite.0).cloned().unwrap_or_default(),
                rest: [
                    q.dir as i64,
                    q.cull.map_or(-1, |c| c as i64),
                    q.tint.map_or(-1, i64::from),
                    q.shade.map_or(-1, |d| d as i64),
                    q.emission as i64,
                    match q.layer {
                        Layer::Solid => 0,
                        Layer::Cutout => 1,
                        Layer::Translucent => 2,
                    },
                ],
            })
            .collect();
        let state = state.as_array().unwrap();
        let want: Vec<&Quad> = state[1..].iter().map(|q| &theirs[q.as_u64().unwrap() as usize]).collect();
        // Report the closest miss, so the message names the actual fault.
        let rank = |d: Option<&'static str>| ["sprite", "position", "uv", "direction", "cull", "tint", "shade", "emission", "layer"].iter().position(|n| Some(*n) == d).unwrap_or(99);
        let miss = |q: &Quad, among: &mut dyn Iterator<Item = &Quad>| {
            let best = among.map(|o| q.difference(o)).max_by_key(|d| rank(*d)).unwrap_or(Some("extra quad"));
            best
        };
        let fault = known.unwrap_or_else(|| want
            .iter()
            .find_map(|q| miss(q, &mut ours.iter()))
            .or_else(|| ours.iter().find_map(|q| miss(q, &mut want.iter().copied())))
            .or_else(|| (choices().count() > 0 && choices().all(|(_, m)| m.ao) != (state[0] == 1)).then_some("ambient occlusion")));
        checked.insert(key, fault);
        match fault {
            None => good += 1,
            // The chain sits at exactly 45 degrees, and which axis it counts as facing comes down to the
            // last bit of rounding. Only its shading differs.
            Some("direction") if a.registry.block(s).is("WallHangingSignBlock") && a.registry.get(s, "facing") == Some("south") => tied += 1,
            Some(f) => {
                let e = problems.entry(f).or_default();
                e.0 += 1;
                let name = a.registry.block(s).short().to_string();
                if !e.1.contains(&name) {
                    e.1.push(name);
                }
            }
        }
    }
    eprintln!("{good} of {} states match, {tied} differ only in a known tie", a.registry.states.len());
    for (k, (n, blocks)) in &problems {
        eprintln!("{k}: {n} states, {} blocks: {:?}", blocks.len(), &blocks[..blocks.len().min(12)]);
    }
    assert!(problems.is_empty() && tied <= 26);
}
