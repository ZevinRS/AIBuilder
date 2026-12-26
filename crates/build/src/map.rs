//! Maps: where everything goes on a large build, decided loosely before any block is placed.
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use crate::plan::Side;
use crate::script::firm;
use aib_core::world::local_pos;
use aib_core::{IVec3, Registry, World};
use glam::Vec2;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Map {
    pub items: Vec<Item>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum What {
    /// A part of the map, such as the spawn or the sea. Everything else stands in one.
    Zone,
    Water,
    Path,
    /// Must stay open: rings, gate openings, arenas, the view of something from somewhere.
    Clear,
    /// Trees, boulders and props. No path has to reach them.
    Scenery,
    /// A building or centrepiece people go to.
    Landmark,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct Item {
    /// Unique, such as "castle". Build it in a piece of the same name, and the result is compared with the map.
    pub name: String,
    pub kind: What,
    /// For landmarks: what players do there, or the job it does on the map, such as "buy items" or "marks the end of the pier". If nothing comes to mind, leave the landmark out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    /// A rectangle: [x1, z1, x2, z2]. Include roofs, eaves and tree crowns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<[i32; 4]>,
    /// Or one or more centres, [[x, z], ...], each with `radius` or `size`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub at: Vec<[i32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f32>,
    /// Leaves out the middle up to this radius, for rings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inner: Option<f32>,
    /// [x, z] blocks across, around each centre.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[i32; 2]>,
    /// Or points, [[x, z], ...]: a route `width` wide for paths, clear lines of sight and rivers (water with a `width`), an outline for the rest.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<[i32; 2]>,
    /// Blocks wide, for routes; 3 by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f32>,
    /// Blocks tall. For clear areas, how high they must stay open; 4 by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i32>,
    /// The y of the ground there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<i32>,
    /// The side its front looks to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facing: Option<Side>,
}

/// One simple shape. An item can have several.
#[derive(Clone, Debug)]
pub enum Form {
    Box(Vec2, Vec2),
    Ring(Vec2, f32, f32),
    Route(Vec<Vec2>, f32),
    Outline(Vec<Vec2>),
}

fn v(p: [i32; 2]) -> Vec2 {
    Vec2::new(p[0] as f32, p[1] as f32)
}

fn to_line(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let d = b - a;
    let t = if d == Vec2::ZERO { 0.0 } else { ((p - a).dot(d) / d.length_squared()).clamp(0.0, 1.0) };
    p.distance(a + d * t)
}

impl Form {
    /// Distance to its edge; negative inside. Block centres are whole numbers.
    pub fn distance(&self, p: Vec2) -> f32 {
        match self {
            Form::Box(lo, hi) => {
                let d = (*lo - p).max(p - *hi) - 0.5;
                d.max(Vec2::ZERO).length() + d.max_element().min(0.0)
            }
            Form::Ring(c, r, inner) => {
                let d = p.distance(*c);
                if *inner > 0.0 { (d - r).max(inner - d) } else { d - r }
            }
            Form::Route(l, w) => l.windows(2).map(|s| to_line(p, s[0], s[1])).fold(p.distance(l[0]), f32::min) - w / 2.0,
            Form::Outline(l) => {
                let (mut d, mut inside) = (f32::MAX, false);
                for i in 0..l.len() {
                    let (a, b) = (l[i], l[(i + 1) % l.len()]);
                    d = d.min(to_line(p, a, b));
                    if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
                        inside = !inside;
                    }
                }
                if inside { -d } else { d }
            }
        }
    }

    pub fn bounds(&self) -> (Vec2, Vec2) {
        let of = |l: &[Vec2], by: f32| (l.iter().copied().reduce(Vec2::min).unwrap() - by, l.iter().copied().reduce(Vec2::max).unwrap() + by);
        match self {
            Form::Box(a, b) => (*a, *b),
            Form::Ring(c, r, _) => (*c - *r, *c + *r),
            Form::Route(l, w) => of(l, w / 2.0),
            Form::Outline(l) => of(l, 0.0),
        }
    }

    pub fn middle(&self) -> Vec2 {
        match self {
            Form::Route(l, _) => l[l.len() / 2],
            f => { let (a, b) = f.bounds(); (a + b) / 2.0 }
        }
    }
}

impl Item {
    pub fn forms(&self) -> Vec<Form> {
        let mut out = vec![];
        if let Some([a, b, c, d]) = self.area {
            out.push(Form::Box(v([a.min(c), b.min(d)]), v([a.max(c), b.max(d)])));
        }
        for p in &self.at {
            out.push(match self.size {
                Some([w, d]) => { let half = Vec2::new(w as f32 - 1.0, d as f32 - 1.0) / 2.0; Form::Box(v(*p) - half, v(*p) + half) }
                None => Form::Ring(v(*p), self.radius.unwrap_or(3.0), self.inner.unwrap_or(0.0)),
            });
        }
        let l: Vec<Vec2> = self.points.iter().map(|p| v(*p)).collect();
        if (matches!(self.kind, What::Path | What::Clear) || self.kind == What::Water && self.width.is_some()) && !l.is_empty() {
            out.push(Form::Route(l, self.width.unwrap_or(3.0)));
        } else if l.len() > 2 {
            out.push(Form::Outline(l));
        }
        out
    }

    pub fn distance(&self, p: Vec2) -> f32 {
        self.forms().iter().map(|f| f.distance(p)).fold(f32::MAX, f32::min)
    }

    fn describe(&self) -> String {
        let forms = self.forms();
        let tall = self.height.map_or(String::new(), |h| format!(", {h} tall"));
        let (a, b) = forms.iter().map(Form::bounds).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))).unwrap_or_default();
        let many = if forms.len() > 1 { format!("{} of them, ", forms.len()) } else { String::new() };
        format!("{} ({:?}): {many}x {} to {}, z {} to {}{tall}", self.name, self.kind, a.x.round(), b.x.round(), a.y.round(), b.y.round()).replace(&format!("{:?}", self.kind), &format!("{:?}", self.kind).to_lowercase())
    }
}

/// Blocks in the overlapped part, and the deepest spot.
fn overlap(a: &Form, b: &Form) -> Option<(usize, Vec2)> {
    let ((al, ah), (bl, bh)) = (a.bounds(), b.bounds());
    let (lo, hi) = (al.max(bl).floor(), ah.min(bh).ceil());
    if lo.cmpgt(hi).any() {
        return None;
    }
    let step = ((hi - lo).max_element() / 150.0).ceil().max(1.0);
    let (mut n, mut deep) = (0, (0.0, lo));
    let mut z = lo.y;
    while z <= hi.y {
        let mut x = lo.x;
        while x <= hi.x {
            let p = Vec2::new(x, z);
            let d = -a.distance(p).max(b.distance(p));
            if d > 0.0 {
                n += (step * step) as usize;
                if d > deep.0 {
                    deep = (d, p);
                }
            }
            x += step;
        }
        z += step;
    }
    // Things may touch along an edge.
    (deep.0 > 0.9).then_some((n, deep.1))
}

pub struct Found {
    pub problems: Vec<String>,
    /// Worth a look, but often fine.
    pub hints: Vec<String>,
    /// Where the problems are.
    pub spots: Vec<Vec2>,
}

fn same(a: &str, b: &str) -> bool {
    let plain = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    plain(a) == plain(b)
}

impl Map {
    pub fn change(&mut self, items: Vec<Item>, remove: &[String]) -> Result<(), String> {
        for i in &items {
            if i.name.trim().is_empty() || i.name.len() > 40 {
                return Err("every item needs a name of up to 40 characters".into());
            }
            if i.forms().is_empty() {
                return Err(format!("\"{}\" needs a place: area, at, or points{}", i.name, if i.points.is_empty() { "" } else { " (an outline takes at least 3)" }));
            }
            if i.forms().iter().any(|f| { let (a, b) = f.bounds(); !(b - a).is_finite() || (b - a).max_element() > 20_000.0 }) || i.forms().len() > 500 {
                return Err(format!("\"{}\" is too large", i.name));
            }
        }
        self.items.retain(|i| !remove.iter().any(|r| same(r, &i.name)));
        for i in items {
            match self.items.iter_mut().find(|o| same(&o.name, &i.name)) {
                Some(o) => *o = i,
                None => self.items.push(i),
            }
        }
        // Later kinds are drawn over earlier ones.
        self.items.sort_by_key(|i| i.kind);
        Ok(())
    }

    fn of(&self, kinds: &[What]) -> Vec<&Item> {
        self.items.iter().filter(|i| kinds.contains(&i.kind)).collect()
    }

    pub fn check(&self) -> Found {
        let mut out = Found { problems: vec![], hints: vec![], spots: vec![] };
        let things = self.of(&[What::Landmark, What::Scenery]);
        let at = |p: Vec2| format!("({}, {})", p.x.round(), p.y.round());
        for (n, a) in things.iter().enumerate() {
            let af = a.forms();
            for b in things[n..].iter() {
                let bf = b.forms();
                let own = std::ptr::eq(*a, *b);
                let mut hits: Vec<Vec2> = vec![];
                for (i, x) in af.iter().enumerate() {
                    hits.extend(bf.iter().enumerate().filter(|(j, _)| !own || *j > i).filter_map(|(_, y)| overlap(x, y)).map(|h| h.1));
                }
                // Trees grow into each other.
                if hits.is_empty() || own && a.kind == What::Scenery {
                    continue;
                }
                let more = if hits.len() > 1 { format!(" and {} more places", hits.len() - 1) } else { String::new() };
                let what = if own { format!("\"{}\" overlaps itself", a.name) } else { format!("\"{}\" and \"{}\" overlap", a.name, b.name) };
                out.problems.push(format!("{what} at {}{more}. Move one. If one is meant to stand in the other, make the larger a zone.", at(hits[0])));
                out.spots.extend(hits);
            }
            for c in self.of(&[What::Clear]) {
                let hits: Vec<Vec2> = af.iter().flat_map(|x| c.forms().into_iter().filter_map(move |y| overlap(x, &y))).map(|h| h.1).collect();
                if let Some(h) = hits.first() {
                    out.problems.push(format!("\"{}\" covers \"{}\", which should stay clear, at {}.", a.name, c.name, at(*h)));
                    out.spots.extend(hits);
                }
            }
        }
        let paths = self.of(&[What::Path]);
        for p in &paths {
            for f in p.forms() {
                let Form::Route(l, _) = f else { continue };
                let walk: Vec<Vec2> = l.windows(2).flat_map(|s| { let n = s[0].distance(s[1]).ceil().max(1.0) as i32; (0..=n).map(move |i| s[0].lerp(s[1], i as f32 / n as f32)) }).collect();
                for t in &things {
                    let inside: Vec<bool> = walk.iter().map(|q| t.distance(*q) < -1.0).collect();
                    // Ending at its door is what paths are for.
                    let from = inside.iter().position(|i| !i).unwrap_or(inside.len());
                    let to = inside.iter().rposition(|i| !i).unwrap_or(0);
                    if let Some(k) = (from..to).find(|k| inside[*k]) {
                        out.problems.push(format!("the path \"{}\" runs through \"{}\" at {}.", p.name, t.name, at(walk[k])));
                        out.spots.push(walk[k]);
                    }
                }
            }
        }
        for t in self.of(&[What::Landmark]) {
            let near = |f: &Form| paths.iter().flat_map(|p| p.forms()).any(|p| { let Form::Route(l, w) = &p else { return overlap(f, &p).is_some() }; l.windows(2).flat_map(|s| { let n = s[0].distance(s[1]).ceil().max(1.0) as i32; (0..=n).map(move |i| s[0].lerp(s[1], i as f32 / n as f32)) }).any(|q| f.distance(q) < w / 2.0 + 3.0) });
            let missed: Vec<Form> = t.forms().into_iter().filter(|f| !paths.is_empty() && !near(f)).collect();
            if let Some(f) = missed.first() {
                out.hints.push(format!("no path reaches \"{}\" at {}.", t.name, at(f.middle())));
            }
        }
        let idle: Vec<String> = self.of(&[What::Landmark]).iter().filter(|t| t.purpose.as_ref().is_none_or(|p| p.trim().is_empty())).map(|t| format!("\"{}\"", t.name)).collect();
        if !idle.is_empty() {
            out.hints.push(format!("no purpose given for {}. Say what players do there or why it stands there. Without a good answer, drop it, or make it scenery beside a place that has one.", idle.join(", ")));
        }
        // Paths that stop in the middle of nowhere.
        let places = self.of(&[What::Landmark, What::Scenery, What::Water, What::Clear]);
        for p in &paths {
            for f in p.forms() {
                let Form::Route(l, w) = f else { continue };
                for end in [l.first(), l.last()].into_iter().flatten() {
                    let reach = w / 2.0 + 4.0;
                    let edge = self.of(&[What::Zone]).iter().any(|z| z.distance(*end).abs() < reach);
                    if l.len() > 1 && !edge && !places.iter().any(|t| t.distance(*end) < reach) && !paths.iter().any(|o| !std::ptr::eq(*o, *p) && o.distance(*end) < reach) {
                        out.hints.push(format!("the path \"{}\" ends at {} without reaching anything.", p.name, at(*end)));
                    }
                }
            }
        }
        let zones = self.of(&[What::Zone]);
        if !zones.is_empty() {
            for t in &things {
                if let Some(f) = t.forms().iter().find(|f| zones.iter().all(|z| z.distance(f.middle()) > 0.0)) {
                    out.hints.push(format!("\"{}\" at {} is outside every zone.", t.name, at(f.middle())));
                }
            }
        }
        let filled = self.of(&[What::Landmark, What::Scenery, What::Water, What::Clear, What::Path]);
        for z in &zones {
            let (lo, hi) = z.forms().iter().map(Form::bounds).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))).unwrap();
            let step = ((hi - lo).max_element() / 60.0).max(1.0);
            let (mut all, mut full, mut open) = (0, 0, (0.0f32, lo));
            for (i, j) in (0..=((hi.y - lo.y) / step) as i32).flat_map(|j| (0..=((hi.x - lo.x) / step) as i32).map(move |i| (i, j))) {
                let p = lo + Vec2::new(i as f32, j as f32) * step;
                let edge = -z.distance(p);
                // Smaller zones inside have a say of their own.
                if edge <= 0.0 || zones.iter().any(|o| !std::ptr::eq(*o, *z) && o.distance(p) < 0.0) {
                    continue;
                }
                all += 1;
                full += usize::from(things.iter().any(|t| t.distance(p) < 0.0));
                let room = filled.iter().map(|t| t.distance(p)).fold(edge, f32::min);
                if room > open.0 {
                    open = (room, p);
                }
            }
            let across = (hi - lo).min_element();
            if !things.is_empty() && open.0 > (across * 0.2).max(16.0) {
                out.hints.push(format!("\"{}\" has an empty patch about {} blocks across around {}.", z.name, (open.0 * 2.0).round(), at(open.1)));
            }
            if all > 20 && full * 100 > all * 60 {
                out.hints.push(format!("\"{}\" is crowded: things cover {}% of it.", z.name, full * 100 / all));
            }
        }
        out
    }

    pub fn lines(&self) -> Vec<String> {
        self.items.iter().map(Item::describe).collect()
    }

    /// Where the build has left the map. Items are matched with pieces of the same name.
    pub fn compare(&self, reg: &Registry, w: &World) -> Vec<String> {
        let mut out = vec![];
        let names: Vec<String> = w.piece_names().map(String::from).collect();
        let mine: BTreeMap<u8, &Item> = names.iter().enumerate().filter_map(|(i, n)| self.items.iter().find(|t| same(&t.name, n) && matches!(t.kind, What::Landmark | What::Scenery)).map(|t| (i as u8, t))).collect();
        let mut strays: BTreeMap<u8, (usize, f32, IVec3)> = BTreeMap::new();
        let mut spans: BTreeMap<u8, (i32, i32)> = BTreeMap::new();
        // By column, since the distance is the same all the way up: blocks, lowest and highest.
        let columns = w
            .sections()
            .collect::<Vec<_>>()
            .into_par_iter()
            .filter(|(_, sec)| !mine.is_empty() && sec.only_piece().is_none_or(|p| mine.contains_key(&p)))
            .fold(FxHashMap::<(u8, i32, i32), (usize, i32, i32)>::default, |mut m, (key, sec)| {
                for i in (0..4096).filter(|i| !reg.info(sec.get(*i)).air && mine.contains_key(&sec.piece(*i))) {
                    let p = key * 16 + local_pos(i);
                    let c = m.entry((sec.piece(i), p.x, p.z)).or_insert((0, p.y, p.y));
                    *c = (c.0 + 1, c.1.min(p.y), c.2.max(p.y));
                }
                m
            })
            .reduce(FxHashMap::default, |a, b| {
                let (mut big, small) = if a.len() > b.len() { (a, b) } else { (b, a) };
                for (k, v) in small {
                    let c = big.entry(k).or_insert((0, v.1, v.2));
                    *c = (c.0 + v.0, c.1.min(v.1), c.2.max(v.2));
                }
                big
            });
        let mut columns: Vec<_> = columns.into_par_iter().map(|((id, x, z), c)| (id, z, x, c, mine[&id].distance(Vec2::new(x as f32, z as f32)))).collect();
        columns.par_sort_unstable_by_key(|c| (c.0, c.1, c.2));
        for (id, z, x, (n, lo, hi), d) in columns {
            let s = spans.entry(id).or_insert((lo, hi));
            *s = (s.0.min(lo), s.1.max(hi));
            if d > 1.5 {
                let e = strays.entry(id).or_insert((0, 0.0, IVec3::new(x, lo, z)));
                e.0 += n;
                if d > e.1 {
                    (e.1, e.2) = (d, IVec3::new(x, lo, z));
                }
            }
        }
        for (id, (n, d, p)) in strays {
            out.push(format!("\"{}\" goes {} blocks outside its place on the map, as far as ({}, {}, {}); {n} blocks in all", mine[&id].name, d.ceil(), p.x, p.y, p.z));
        }
        for (id, (lo, hi)) in spans {
            if let Some(h) = mine[&id].height.filter(|h| hi - mine[&id].y.map_or(lo, |y| y + 1) + 1 > h + h / 4 + 2) {
                out.push(format!("\"{}\" is {} tall instead of {h}", mine[&id].name, hi - mine[&id].y.map_or(lo, |y| y + 1) + 1));
            }
        }
        out.extend(self.flooded(reg, w));
        out.extend(self.unplanned(w, &names));
        for c in self.of(&[What::Clear]) {
            let own = names.iter().position(|n| same(n, &c.name) && n != aib_core::world::MAIN).map(|i| i as u8);
            let forms = c.forms();
            let (lo, hi) = forms.iter().map(Form::bounds).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))).unwrap();
            if ((hi - lo).x as f64) * ((hi - lo).y as f64) > 1_000_000.0 {
                continue;
            }
            let cells: Vec<(i32, i32)> = (lo.y.floor() as i32..=hi.y.ceil() as i32).flat_map(|z| (lo.x.floor() as i32..=hi.x.ceil() as i32).map(move |x| (x, z))).filter(|(x, z)| forms.iter().any(|f| f.distance(Vec2::new(*x as f32, *z as f32)) < 0.0)).collect();
            let (low, high) = w.sections().fold((i32::MAX, i32::MIN), |a, (k, _)| (a.0.min(k.y * 16), a.1.max(k.y * 16 + 15)));
            let ground = c.y.or_else(|| {
                // The usual height there, since what is in the way has a top as well.
                let mut tops: Vec<i32> = cells.iter().step_by(cells.len() / 2000 + 1).filter_map(|(x, z)| (low..=high).rev().find(|y| firm(reg, w.get(IVec3::new(*x, *y, *z))))).collect();
                tops.sort_unstable();
                tops.get(tops.len() / 2).copied()
            });
            let Some(y) = ground else { continue };
            // Slopes may rise a little without a known height.
            let from = y + if c.y.is_some() { 1 } else { 2 };
            let mut met: Vec<IVec3> = vec![];
            for (x, z) in cells {
                met.extend((from..=y + c.height.unwrap_or(4)).map(|y| IVec3::new(x, y, z)).find(|p| reg.info(w.get(*p)).blocks_motion && own.is_none_or(|o| w.section(aib_core::world::section_of(*p)).is_none_or(|s| s.piece(aib_core::world::local_index(*p)) != o))));
            }
            if let Some(p) = met.first() {
                out.push(format!("\"{}\" should stay clear, but {} covers it at ({}, {}, {}); {} columns in all", c.name, reg.block(w.get(*p)).short(), p.x, p.y, p.z, met.len()));
            }
        }
        out
    }

    /// Paths that water cuts through.
    fn flooded(&self, reg: &Registry, w: &World) -> Vec<String> {
        let (low, high) = w.sections().fold((i32::MAX, i32::MIN), |a, (k, _)| (a.0.min(k.y * 16), a.1.max(k.y * 16 + 15)));
        // Water with nothing to walk on over it, looking past what hangs above.
        let wet = |p: Vec2| {
            let (x, z) = (p.x.round() as i32, p.y.round() as i32);
            for y in (low..=high).rev() {
                let s = w.get(IVec3::new(x, y, z));
                if reg.block(s).is("LiquidBlock") {
                    return true;
                }
                // Sheets of blue glass are drawn as water too.
                let n = reg.block(s).short();
                if ["blue_stained_glass", "light_blue_stained_glass", "cyan_stained_glass"].contains(&n) {
                    return [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z].iter().all(|d| reg.block(w.get(IVec3::new(x, y, z) + *d)).is("LiquidBlock") || reg.block(w.get(IVec3::new(x, y, z) + *d)).short().ends_with("stained_glass"));
                }
                if firm(reg, s) {
                    return false;
                }
            }
            false
        };
        let mut out = vec![];
        for p in self.of(&[What::Path]) {
            for f in p.forms() {
                let Form::Route(l, wide) = f else { continue };
                let (mut run, mut worst) = (0, (0, Vec2::ZERO));
                for s in l.windows(2) {
                    let n = s[0].distance(s[1]).ceil().max(1.0) as i32;
                    let side = (s[1] - s[0]).normalize_or_zero().perp();
                    for i in 0..n {
                        let q = s[0].lerp(s[1], i as f32 / n as f32);
                        let half = (wide / 2.0).max(1.0).ceil() as i32;
                        run = if (-half..=half).all(|k| wet(q + side * k as f32)) { run + 1 } else { 0 };
                        if run > worst.0 {
                            worst = (run, q);
                        }
                    }
                }
                if worst.0 >= 2 {
                    out.push(format!("water cuts the path \"{}\" for {} blocks, up to ({}, {}). Bridge it, raise it or carry it further", p.name, worst.0, worst.1.x.round(), worst.1.y.round()));
                }
            }
        }
        out
    }

    /// Large things built without a place on the map and without a path.
    fn unplanned(&self, w: &World, names: &[String]) -> Vec<String> {
        let paths = self.of(&[What::Path]);
        if paths.is_empty() {
            return vec![];
        }
        let mut spans: BTreeMap<u8, (IVec3, IVec3, usize)> = BTreeMap::new();
        // Once for each piece: this is asked for every block.
        let free: Vec<bool> = names.iter().enumerate().map(|(i, n)| i != 0 && !self.items.iter().any(|t| same(&t.name, n))).collect();
        let free = |id: u8| free.get(id as usize) == Some(&true);
        for (key, sec) in w.sections() {
            if sec.only_piece().is_some_and(|p| !free(p)) {
                continue;
            }
            for i in (0..4096).filter(|i| sec.get(*i) != aib_core::StateId::AIR && free(sec.piece(*i))) {
                let p = key * 16 + local_pos(i);
                let s = spans.entry(sec.piece(i)).or_insert((p, p, 0));
                *s = (s.0.min(p), s.1.max(p), s.2 + 1);
            }
        }
        let mut out = vec![];
        for (id, (lo, hi, n)) in spans {
            let size = hi - lo + 1;
            // Wide pieces are ground or scattered scenery rather than one thing.
            if n < 300 || size.y < 8 || size.x.max(size.z) < 8 || size.x.max(size.z) > 90 {
                continue;
            }
            let m = Vec2::new((lo.x + hi.x) as f32, (lo.z + hi.z) as f32) / 2.0;
            let near = paths.iter().map(|p| p.distance(m)).fold(f32::MAX, f32::min) - size.x.max(size.z) as f32 / 2.0;
            if near > 6.0 {
                out.push(format!("\"{}\" at ({}, {}) is not on the map, and the nearest path is {} blocks away. Give it a purpose and a path, move it beside something it belongs to, or remove it", names[id as usize], m.x.round(), m.y.round(), near.round()));
            }
        }
        out
    }

    /// The map as a table for scripts.
    pub fn luau(&self) -> String {
        let mut all = serde_json::Map::new();
        for i in &self.items {
            let mut t = serde_json::to_value(i).unwrap_or_default();
            let forms = i.forms();
            let (a, b) = forms.iter().map(Form::bounds).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))).unwrap_or_default();
            let m = forms.first().map_or(Vec2::ZERO, Form::middle);
            for (k, n) in [("x1", a.x), ("z1", a.y), ("x2", b.x), ("z2", b.y), ("x", m.x), ("z", m.y)] {
                t[k] = (n.round() as i64).into();
            }
            all.insert(i.name.clone(), t);
        }
        let mut out = String::from("\nmap = ");
        crate::plan::literal(&all.into(), &mut out);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(s: &str) -> Vec<Item> {
        serde_json::from_str(s).unwrap()
    }

    #[test]
    fn finds_clashes_before_anything_is_built() {
        let mut m = Map::default();
        m.change(items(r#"[{"name":"spawn","kind":"zone","at":[[0,0]],"radius":60},{"name":"ring","kind":"clear","at":[[0,0]],"radius":50,"inner":47},
            {"name":"castle","kind":"landmark","area":[10,10,30,30]},{"name":"tower","kind":"landmark","area":[30,10,36,16]},{"name":"boulders","kind":"scenery","at":[[-20,-20],[-48,0],[28,28]],"radius":4},
            {"name":"road","kind":"path","points":[[0,-40],[0,0],[20,20]]},{"name":"alley","kind":"path","points":[[5,20],[45,20]]},{"name":"lighthouse","kind":"landmark","at":[[-30,20]],"radius":5}]"#), &[]).unwrap();
        let f = m.check();
        assert_eq!(f.problems.len(), 3, "{:?}", f.problems);
        assert!(f.problems[0].contains("\"boulders\" and \"castle\" overlap at (2"));
        assert!(f.problems[1].contains("\"boulders\" covers \"ring\""));
        assert!(f.problems[2].contains("\"alley\" runs through \"castle\""));
        assert!(f.hints.iter().any(|h| h.contains("no path reaches \"lighthouse\"")), "{:?}", f.hints);
        assert!(!f.hints.iter().any(|h| h.contains("\"tower\" at")));
        // Changing one leaves the rest.
        m.change(items(r#"[{"name":"Boulders","kind":"scenery","at":[[-20,-20]],"radius":4}]"#), &["alley".into()]).unwrap();
        assert!(m.check().problems.is_empty());
        assert!(m.change(items(r#"[{"name":"x","kind":"zone"}]"#), &[]).is_err());
    }

    #[test]
    fn outlines_and_rings_measure_right() {
        let l = Form::Outline([[0, 0], [10, 0], [10, 10], [0, 10]].map(v).to_vec());
        assert_eq!((l.distance(v([5, 5])), l.distance(v([5, 13]))), (-5.0, 3.0));
        let r = Form::Ring(Vec2::ZERO, 10.0, 8.0);
        assert!(r.distance(v([9, 0])) < 0.0 && r.distance(v([5, 0])) > 0.0 && r.distance(v([12, 0])) > 0.0);
    }

    #[test]
    fn notices_things_without_a_reason_and_broken_paths() {
        let f = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("AIBuilder/26.4.1/blocks.json");
        let reg = std::sync::Arc::new(Registry::load(&f).unwrap());
        let mut m = Map::default();
        m.change(items(r#"[{"name":"shop","kind":"landmark","purpose":"buy items","at":[[-30,0]],"radius":5},{"name":"dock","kind":"landmark","at":[[30,0]],"radius":5},
            {"name":"main","kind":"path","points":[[-25,0],[25,0]]},{"name":"stub","kind":"path","points":[[0,0],[0,30]]}]"#), &[]).unwrap();
        let h = m.check().hints;
        assert!(h.iter().any(|h| h.starts_with("no purpose given for \"dock\".")), "{h:?}");
        assert!(h.iter().any(|h| h.contains("\"stub\" ends at (0, 30)")) && !h.iter().any(|h| h.contains("\"main\" ends")), "{h:?}");
        let go = |code: &str| m.compare(&reg, &crate::run(&reg, &World::default(), &Default::default(), &format!("fill(-60,0,-60,60,0,60,'sand') {code}"), true, std::time::Duration::from_secs(5)).unwrap().world);
        let lolly = "piece('lolly') fill(40,1,40,49,14,49,'orange_concrete')";
        assert_eq!(go("fill(5,0,-9,12,0,9,'water') fill(5,1,-1,12,1,1,'oak_slab') piece('kiosk') fill(-9,1,5,-2,12,12,'stone')"), Vec::<String>::new());
        let bad = go(&format!("fill(5,0,-9,12,0,9,'water') {lolly}"));
        assert_eq!(bad.len(), 2, "{bad:?}");
        assert!(bad[0].starts_with("water cuts the path \"main\" for 8 blocks") && bad[1].starts_with("\"lolly\" at (45, 45) is not on the map"), "{bad:?}");
    }

    #[test]
    fn notices_what_left_the_map() {
        let f = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("AIBuilder/26.4.1/blocks.json");
        let reg = std::sync::Arc::new(Registry::load(&f).unwrap());
        let mut m = Map::default();
        m.change(items(r#"[{"name":"palms","kind":"scenery","at":[[0,0]],"radius":5,"height":10},{"name":"ring","kind":"clear","at":[[0,0]],"radius":30,"inner":27}]"#), &[]).unwrap();
        let go = |code: &str| crate::run(&reg, &World::default(), &Default::default(), &format!("fill(-40,0,-40,40,0,40,'sand') {code}"), true, std::time::Duration::from_secs(5)).unwrap().world;
        assert_eq!(m.compare(&reg, &go("piece('Palms',function() fill(-4,1,-4,4,9,4,'stone') end)")), Vec::<String>::new());
        let bad = m.compare(&reg, &go("piece('palms',function() fill(-4,1,-4,14,9,4,'stone') end) fill(26,1,0,31,3,2,'stone')"));
        assert_eq!(bad.len(), 2, "{bad:?}");
        assert!(bad[0].contains("\"palms\" goes 1") && bad[1].contains("\"ring\" should stay clear, but stone"));
    }
}
