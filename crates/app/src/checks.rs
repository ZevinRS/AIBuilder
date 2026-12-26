//! Mistakes that only show once the real shapes of blocks are known: parts that float, posts that
//! stop short, and banners hanging into something. Also picks the spots worth a closer look.
use aib_build::loose::{self, Loose};
use aib_core::world::iter_box;
use aib_core::{Dir, IVec3, Registry, StateId, World};
use glam::Vec3;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

type Part = (Vec3, Vec3);
type Area = (IVec3, IVec3);

/// Larger parts that float are taken to be meant, such as a second island.
const FLOATING: usize = 600;
/// Ladders and vines sit this far off the wall they hang on.
const NEAR: f32 = 0.07;

#[derive(Default)]
pub struct Found {
    pub loose: Vec<Loose>,
    /// How far the thing at a place reaches, where it is more than one block.
    pub reach: FxHashMap<IVec3, Area>,
}

/// The boxes each block state is made of.
struct Parts<'a> {
    reg: &'a Registry,
    models: &'a aib_assets::BlockModels,
    known: FxHashMap<StateId, Vec<Part>>,
    touching: FxHashMap<(StateId, StateId, IVec3), bool>,
}

impl Parts<'_> {
    fn of(&mut self, s: StateId) -> &[Part] {
        let (reg, models) = (self.reg, self.models);
        self.known.entry(s).or_insert_with(|| {
            let full = vec![(Vec3::ZERO, Vec3::ONE)];
            if reg.info(s).full_cube {
                return full;
            }
            if reg.block(s).is("StairBlock") {
                return crate::walk::stairs(reg, s);
            }
            let parts: Vec<Part> = models
                .get(s)
                .iter()
                .filter_map(|part| part.first()?.1.quads.iter().flat_map(|q| q.pos).fold(None, |e: Option<Part>, v| Some(e.map_or((v, v), |(a, b)| (a.min(v), b.max(v))))))
                .collect();
            if parts.is_empty() { full } else { parts }
        })
    }

    fn touch(&mut self, a: StateId, b: StateId, d: IVec3) -> bool {
        if self.reg.info(a).full_cube && self.reg.info(b).full_cube {
            return true;
        }
        if let Some(t) = self.touching.get(&(a, b, d)) {
            return *t;
        }
        let other = self.of(b).to_vec();
        let t = self.of(a).iter().any(|(al, ah)| other.iter().any(|(bl, bh)| (*bl + d.as_vec3() - NEAR).cmple(*ah).all() && (*bh + d.as_vec3() + NEAR).cmpge(*al).all()));
        self.touching.insert((a, b, d), t);
        t
    }

    fn lowest(&mut self, s: StateId) -> f32 {
        self.of(s).iter().map(|p| p.0.y).fold(1.0, f32::min)
    }
}

/// Everything loose or misplaced. With `before`, only what an edit brought about.
pub fn find(reg: &Registry, models: &aib_assets::BlockModels, world: &World, before: Option<&World>) -> Found {
    let t0 = std::time::Instant::now();
    let tick = |n: &str| if std::env::var_os("AIB_TIME").is_some() { eprintln!("  {n}: {:?}", t0.elapsed()) };
    let mut out = Found { loose: loose::find(reg, world, before), reach: FxHashMap::default() };
    tick("loose");
    let mut parts = Parts { reg, models, known: FxHashMap::default(), touching: FxHashMap::default() };
    let mut more: Vec<(String, IVec3)> = vec![];
    floating(&mut parts, world, before, &mut more, &mut out.reach);
    tick("floating");
    let keys: Vec<IVec3> = match before {
        Some(b) => world.changed_sections(b).into_iter().flat_map(|k| Dir::ALL.map(|d| k + d.offset()).into_iter().chain([k])).collect::<FxHashSet<_>>().into_iter().collect(),
        None => world.sections().map(|(k, _)| k).collect(),
    };
    placed(reg, models, world, before, &keys, &mut more, &mut out.reach);
    // Only posts, banners and signs can be wrong here.
    let posts: Vec<bool> = (0..reg.states.len() as u16).map(StateId).map(|s| { let b = reg.block(s); ["FenceBlock", "WallBlock", "BannerBlock", "WallBannerBlock", "WallSignBlock"].iter().any(|c| b.is(c)) || b.short().ends_with("_log") }).collect();
    let cube = |k: IVec3, sec: &aib_core::world::Section, i: usize| reg.info(sec.get(i)).full_cube && [IVec3::Y, IVec3::NEG_Y].iter().any(|d| { let s = world.get(k * 16 + aib_core::world::local_pos(i) + *d); s == StateId::AIR || reg.block(s).short() == "water" });
    let mut places: Vec<IVec3> = keys.par_iter().filter_map(|k| Some((*k, world.section(*k)?))).flat_map_iter(|(k, sec)| { let posts = &posts; (0..4096).filter(move |i| posts[sec.get(*i).0 as usize] || cube(k, sec, *i)).map(move |i| k * 16 + aib_core::world::local_pos(i)) }).collect();
    places.sort_by_key(|p| (p.y, p.z, p.x));
    {
        for p in places {
            for what in [short_post(&mut parts, world, p), short_foot(reg, world, p), hung_wrong(&mut parts, world, p)].into_iter().flatten() {
                let news = |b: &World| iter_box(p - IVec3::ONE, p + IVec3::new(1, 2, 1)).any(|q| b.get(q) != world.get(q)) && ![short_post(&mut parts, b, p), short_foot(reg, b, p), hung_wrong(&mut parts, b, p)].contains(&Some(what.clone()));
                if before.is_none_or(news) {
                    more.push((what, p));
                }
            }
        }
    }
    buried(reg, world, before, &keys, &mut more);
    let old: FxHashSet<IVec3> = before.map(|b| aib_build::pockets::find(reg, b, &keys).into_iter().flatten().collect()).unwrap_or_default();
    let holes: Vec<Vec<IVec3>> = aib_build::pockets::find(reg, world, &keys).into_iter().filter(|h| h.iter().any(|p| !old.contains(p))).collect();
    let all: FxHashSet<IVec3> = holes.iter().flatten().copied().collect();
    // A deep hole counts once, where it can be seen from.
    more.extend(holes.iter().filter(|h| !h.iter().any(|p| all.contains(&(*p + IVec3::Y)))).map(|h| ("hole in the water, which settle_water() fills".to_string(), h[h.len() / 2])));
    tick("water");
    let was = before.map(|b| aib_build::slots::find(reg, b, &keys));
    let now = aib_build::slots::find(reg, world, &keys);
    for (what, new, old) in [("narrow gap between the ground and what stands in it, which settle_ground() closes", now.gaps, was.as_ref().map(|w| &w.gaps)), ("open air under a path, which settle_ground() fills", now.under, was.as_ref().map(|w| &w.under))] {
        let old: FxHashSet<IVec3> = old.into_iter().flatten().flatten().map(|c| c.0).collect();
        more.extend(new.iter().filter(|g| g.iter().any(|c| !old.contains(&c.0))).map(|g| (what.to_string(), g[g.len() / 2].0)));
    }
    tick("slots");
    figures(&mut parts, world, before, &mut more);
    open_roofs(reg, models, world, before, &mut more, &mut out.reach);
    tick("roofs");
    tick("posts");
    dead_ends(reg, models, world, before, &mut more);
    tick("stairs");
    more.sort_by_key(|(_, p)| (p.y, p.z, p.x));
    // What stops players comes before what only looks off.
    let mut ways = crate::ways::find(reg, models, world, before, &keys);
    tick("ways");
    ways.sort_by(|a, b| a.0.cmp(&b.0));
    let at = out.loose.iter().take_while(|l| l.breaks).count();
    let mut first: Vec<Loose> = vec![];
    let (stairs, more): (Vec<_>, Vec<_>) = more.into_iter().partition(|m| m.0.starts_with("stairs ") || m.0.contains("settle_ground") || m.0.starts_with("figure ") || m.0.contains(" ending "));
    for (what, p) in ways.into_iter().chain(stairs) {
        match first.iter_mut().find(|l| l.what == what) {
            Some(l) => l.places.push(p),
            None => first.push(Loose { what, breaks: false, places: vec![p] }),
        }
    }
    out.loose.splice(at..at, first);
    for (what, p) in more {
        match out.loose.iter_mut().find(|l| !l.breaks && l.what == what) {
            Some(l) => l.places.push(p),
            None => out.loose.push(Loose { what, breaks: false, places: vec![p] }),
        }
    }
    out
}

/// Armor stands with nothing under their feet, or with their body inside a block.
fn figures(parts: &mut Parts, world: &World, before: Option<&World>, out: &mut Vec<(String, IVec3)>) {
    let mut wrong = |w: &World, e: &aib_core::Entity| -> Option<&'static str> {
        let small = matches!(e.field("Small"), Some(fastnbt::Value::Byte(1)));
        let feet = e.pos.as_vec3();
        // The space a figure takes up, a little narrower than it is.
        let mut meets = |lo: Vec3, hi: Vec3| {
            aib_core::world::iter_box(lo.floor().as_ivec3() - IVec3::Y, hi.floor().as_ivec3()).any(|q| {
                let s = w.get(q);
                parts.reg.info(s).blocks_motion && parts.of(s).iter().any(|(a, b)| (*a + q.as_vec3()).cmplt(hi).all() && (*b + q.as_vec3()).cmpgt(lo).all())
            })
        };
        let wide = Vec3::new(0.2, 0.0, 0.2);
        if meets(feet - wide + Vec3::Y * 0.6, feet + wide + Vec3::Y * if small { 0.8 } else { 1.6 }) {
            return Some("figure stuck inside a block");
        }
        let cell = e.cell();
        // Swimmers, and figures that hang from something or sit on another entity.
        let held = (0..4).any(|y| !w.get(cell + IVec3::Y * y).eq(&StateId::AIR)) || w.entities().any(|o| !std::ptr::eq(&**o, e) && o.kind != "armor_stand" && o.pos.distance_squared(e.pos) < 2.3);
        (!held && !meets(feet - wide - Vec3::Y * 0.6, feet + wide)).then_some("figure standing on air")
    };
    for e in world.entities().filter(|e| e.kind == "armor_stand" && !matches!(e.field("Invisible"), Some(fastnbt::Value::Byte(1)))) {
        if let Some(what) = wrong(world, e)
            && before.is_none_or(|b| !b.entities().any(|o| o.pos == e.pos) || wrong(b, e) != Some(what))
        {
            out.push((what.to_string(), e.cell()));
        }
    }
}

/// Holes in the roofs over rooms, through which the sky shows.
fn open_roofs(reg: &Registry, models: &aib_assets::BlockModels, world: &World, before: Option<&World>, out: &mut Vec<(String, IVec3)>, reach: &mut FxHashMap<IVec3, Area>) {
    let area = match before {
        Some(b) => {
            let keys = world.changed_sections(b);
            let Some(first) = keys.iter().next().copied() else { return };
            let (lo, hi) = keys.iter().fold((first, first), |(a, b), k| (a.min(*k), b.max(*k)));
            Some((lo * 16, hi * 16 + 15))
        }
        None => None,
    };
    let (floors, _) = crate::inside::find(reg, world, area);
    for (lo, hi, n) in crate::inside::roof_holes(reg, models, world, &floors) {
        if before.is_some_and(|b| iter_box(lo - 1, hi + 1).all(|q| b.get(q) == world.get(q))) {
            continue;
        }
        out.push((format!("hole in the roof over a room{}", if n > 1 { format!(", {n} blocks") } else { String::new() }), lo));
        reach.insert(lo, (lo, hi));
    }
}

/// Steps and other shaped blocks with ground on top and nothing open beside them, so nobody ever sees them.
fn buried(reg: &Registry, world: &World, before: Option<&World>, keys: &[IVec3], out: &mut Vec<(String, IVec3)>) {
    let shaped: Vec<bool> = (0..reg.states.len() as u16).map(StateId).map(|s| ["StairBlock", "SlabBlock", "LadderBlock", "TrapDoorBlock"].iter().any(|c| reg.block(s).is(c)) && !reg.info(s).full_cube).collect();
    let soil = |s: StateId| { let n = reg.block(s).short(); reg.info(s).full_cube && (earth(n) || matches!(n, "sandstone" | "red_sandstone" | "stone" | "andesite" | "granite" | "diorite" | "tuff" | "deepslate" | "calcite")) };
    let hidden = |w: &World, p: IVec3| {
        shaped[w.get(p).0 as usize]
            && soil(w.get(p + IVec3::Y))
            && [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z].iter().all(|d| {
                let n = w.get(p + *d);
                reg.info(n).full_cube || shaped[n.0 as usize] && soil(w.get(p + *d + IVec3::Y))
            })
    };
    let found: Vec<(String, IVec3)> = keys
        .par_iter()
        .filter_map(|k| Some((*k, world.section(*k)?)))
        .flat_map_iter(|(k, sec)| (0..4096).filter(|i| shaped[sec.get(*i).0 as usize]).map(move |i| k * 16 + aib_core::world::local_pos(i)))
        .filter(|p| hidden(world, *p) && before.is_none_or(|b| !hidden(b, *p)))
        .map(|p| (format!("{} buried in {}", reg.block(world.get(p)).short(), reg.block(world.get(p + IVec3::Y)).short()), p))
        .collect();
    out.extend(found);
}

/// Misplaced props, gaps in walls and panes on their own.
fn placed(reg: &Registry, models: &aib_assets::BlockModels, world: &World, before: Option<&World>, keys: &[IVec3], out: &mut Vec<(String, IVec3)>, reach: &mut FxHashMap<IVec3, Area>) {
    let mut known: FxHashMap<StateId, Vec<Part>> = FxHashMap::default();
    let panes: Vec<bool> = (0..reg.states.len() as u16).map(|i| reg.block(StateId(i)).short().ends_with("glass_pane")).collect();
    let mut all = |w: &World| {
        let mut l = crate::props::misplaced(reg, w, &mut |s| known.entry(s).or_insert_with(|| crate::walk::solids(reg, models, s)).clone());
        l.extend(crate::props::slits(reg, w, keys));
        for k in keys {
            let Some(sec) = w.section(*k) else { continue };
            for p in (0..4096).filter(|i| panes[sec.get(*i).0 as usize]).map(|i| *k * 16 + aib_core::world::local_pos(i)) {
                if crate::props::lone_pane(reg, w, p) {
                    l.push(crate::props::Slip { what: format!("{} joined to nothing", reg.block(w.get(p)).short()), at: p, area: (p, p) });
                }
            }
        }
        l
    };
    let old: FxHashSet<(String, IVec3)> = before.map(|b| all(b).into_iter().map(|s| (s.what, s.at)).collect()).unwrap_or_default();
    for s in all(world) {
        if !old.contains(&(s.what.clone(), s.at)) {
            reach.insert(s.at, s.area);
            out.push((s.what, s.at));
        }
    }
}

/// Parts of the build that touch neither the rest of it nor its lowest layer.
/// Terrain that slopes up and down on its own terms.
fn earth(name: &str) -> bool {
    matches!(name, "sand" | "red_sand" | "gravel" | "dirt" | "coarse_dirt" | "rooted_dirt" | "grass_block" | "podzol" | "mycelium" | "mud" | "moss_block" | "pale_moss_block" | "snow_block" | "snow" | "clay")
}

/// A full block that leaves would not hold up, such as a boulder. Parts of trees are left out.
fn heavy(reg: &Registry, s: StateId) -> bool {
    let n = reg.block(s).short();
    reg.info(s).full_cube
        && !reg.block(s).is("LeavesBlock")
        && !["_log", "_wood", "_stem", "_hyphae", "_wart_block", "_mushroom_block"].iter().any(|e| n.ends_with(e))
        && !matches!(n, "moss_block" | "pale_moss_block" | "bee_nest" | "beehive" | "shroomlight" | "glowstone")
}

fn floating(parts: &mut Parts, world: &World, before: Option<&World>, out: &mut Vec<(String, IVec3)>, reach: &mut FxHashMap<IVec3, Area>) {
    let reg = parts.reg;
    let Some((low, _)) = world.bounds() else { return };
    // Full blocks on top of each other count as one run, so large builds stay quick.
    struct Run {
        x: i32,
        z: i32,
        from: i32,
        to: i32,
        s: StateId,
        full: bool,
        leaf: bool,
        heavy: bool,
    }
    // Per state: whether it counts, is a full block, is leaves, is heavy.
    let kind: Vec<[bool; 4]> = (0..reg.states.len() as u16).map(StateId).map(|s| [loose::counts(reg, s), reg.info(s).full_cube, reg.block(s).is("LeavesBlock"), heavy(reg, s)]).collect();
    let mut stacks: FxHashMap<(i32, i32), Vec<i32>> = FxHashMap::default();
    world.sections().for_each(|(k, _)| stacks.entry((k.x, k.z)).or_default().push(k.y));
    let mut stacks: Vec<_> = stacks.into_iter().collect();
    stacks.sort();
    let columns: Vec<Vec<Vec<Run>>> = stacks
        .par_iter()
        .map(|((kx, kz), ys)| {
            let mut ys = ys.clone();
            ys.sort();
            let mut out: Vec<Vec<Run>> = (0..256).map(|_| vec![]).collect();
            for y in ys {
                let sec = world.section(IVec3::new(*kx, y, *kz)).unwrap();
                for i in 0..4096usize {
                    let s = sec.get(i);
                    let [counts, full, leaf, heavy] = kind[s.0 as usize];
                    if !counts {
                        continue;
                    }
                    let (y, col) = (y * 16 + (i >> 8) as i32, &mut out[i & 255]);
                    match col.last_mut() {
                        Some(r) if full && r.full && r.to == y - 1 && r.leaf == leaf && r.heavy == heavy => r.to = y,
                        _ => col.push(Run { x: kx * 16 + (i & 15) as i32, z: kz * 16 + (i >> 4 & 15) as i32, from: y, to: y, s, full, leaf, heavy }),
                    }
                }
            }
            out
        })
        .collect();
    let mut runs: Vec<Run> = vec![];
    let mut spans: Vec<[(u32, u32); 256]> = vec![];
    for c in columns {
        let mut span = [(0, 0); 256];
        for (i, col) in c.into_iter().enumerate() {
            let from = runs.len() as u32;
            runs.extend(col);
            span[i] = (from, runs.len() as u32);
        }
        spans.push(span);
    }
    let stack: FxHashMap<(i32, i32), usize> = stacks.iter().enumerate().map(|(i, s)| (s.0, i)).collect();
    let column = |x: i32, z: i32| stack.get(&(x >> 4, z >> 4)).map_or((0, 0), |i| spans[*i][((z & 15) * 16 + (x & 15)) as usize]);
    let mut up: Vec<u32> = (0..runs.len() as u32).collect();
    fn root(up: &mut [u32], mut i: u32) -> u32 {
        while up[i as usize] != i {
            up[i as usize] = up[up[i as usize] as usize];
            i = up[i as usize];
        }
        i
    }
    // Heavy blocks and leaves do not hold each other up: 1 for those resting on leaves, 2 for those only beside them.
    let mut leaned = vec![0u8; runs.len()];
    for i in 0..runs.len() {
        let (x, z) = (runs[i].x, runs[i].z);
        // Half of the neighbours, since the other half look back.
        for (dx, dz) in [(0, 0), (1, 0), (0, 1), (1, 1), (1, -1)] {
            let (from, to) = if (dx, dz) == (0, 0) { (i as u32 + 1, (i as u32 + 2).min(column(x, z).1)) } else { column(x + dx, z + dz) };
            for k in from..to {
                let k = k as usize;
                let (a, b) = (&runs[i], &runs[k]);
                if b.to < a.from - 1 {
                    continue;
                }
                if b.from > a.to + 1 {
                    break;
                }
                let apart = a.leaf != b.leaf && if a.leaf { b.heavy } else { a.heavy };
                if !apart && root(&mut up, i as u32) == root(&mut up, k as u32) {
                    continue;
                }
                // Every way the two can meet: level, or one step up or down.
                let meets = |dy: i32| (a.from + dy).max(b.from) <= (a.to + dy).min(b.to);
                let Some(dy) = [0, 1, -1].into_iter().find(|&dy| meets(dy) && parts.touch(a.s, b.s, IVec3::new(dx, dy, dz))) else { continue };
                if apart {
                    let (l, h, down) = if a.leaf { (i, k, dy > 0) } else { (k, i, dy < 0) };
                    leaned[l] |= 2;
                    leaned[h] |= if down { 1 } else { 2 };
                } else {
                    let (a, b) = (root(&mut up, i as u32), root(&mut up, k as u32));
                    up[a as usize] = b;
                }
            }
        }
    }
    let mut size = vec![0usize; runs.len()];
    for i in 0..runs.len() {
        size[root(&mut up, i as u32) as usize] += (runs[i].to - runs[i].from + 1) as usize;
    }
    let Some(largest) = (0..size.len()).max_by_key(|i| size[*i]) else { return };
    let mut groups: FxHashMap<u32, Vec<usize>> = FxHashMap::default();
    for i in 0..runs.len() {
        let r = root(&mut up, i as u32);
        if r as usize != largest && size[r as usize] <= FLOATING {
            groups.entry(r).or_default().push(i);
        }
    }
    let displays: Vec<IVec3> = world.entities().filter(|e| e.kind.ends_with("_display")).map(|e| e.cell()).collect();
    for g in groups.into_values() {
        let resting = g.iter().any(|i| leaned[*i] & 1 != 0);
        if !resting && g.iter().any(|i| leaned[*i] != 0) {
            continue;
        }
        let cells: Vec<(IVec3, StateId)> = g.iter().flat_map(|i| (runs[*i].from..=runs[*i].to).map(|y| IVec3::new(runs[*i].x, y, runs[*i].z))).map(|p| (p, world.get(p))).collect();
        let (lo, hi) = cells.iter().fold((cells[0].0, cells[0].0), |(a, b), c| (a.min(c.0), b.max(c.0)));
        let held = |p: IVec3| Dir::ALL.into_iter().any(|d| reg.block(world.get(p + d.offset())).short() == "barrier") || loose::wet(reg, world.get(p - IVec3::Y));
        let changed = |b: &World| cells.iter().any(|c| iter_box(c.0 - 1, c.0 + 1).any(|q| b.get(q) != world.get(q)));
        if lo.y == low.y
            || displays.iter().any(|d| d.cmpge(lo - 1).all() && d.cmple(hi + 1).all())
            || !before.is_none_or(changed)
            || cells.iter().any(|c| held(c.0) || loose::trouble(reg, world, c.0).is_some())
        {
            continue;
        }
        // Loose leaves are part of how trees look.
        if cells.iter().all(|c| { let n = reg.block(c.1).short(); n.ends_with("_leaves") || n == "snow" }) {
            continue;
        }
        let mut kinds: FxHashMap<&str, usize> = FxHashMap::default();
        cells.iter().for_each(|c| *kinds.entry(reg.block(c.1).short()).or_default() += 1);
        let (name, n) = kinds.iter().max_by_key(|(k, n)| (**n, **k)).unwrap();
        let rest = cells.len() - n;
        let first = cells.iter().map(|c| c.0).min_by_key(|p| (p.y, p.z, p.x)).unwrap();
        // A small gap over or under it is likely a part meant to hold it.
        let gap = |up: bool| {
            let edge = if up { hi.y } else { lo.y };
            let nearest = |c: IVec3| (1..=2).map(|n| (n, world.get(c + IVec3::Y * if up { n + 1 } else { -n - 1 }))).find(|(_, s)| loose::counts(reg, *s) && !earth(reg.block(*s).short()));
            cells.iter().filter(|c| c.0.y == edge && !loose::counts(reg, world.get(c.0 + IVec3::Y * if up { 1 } else { -1 }))).find_map(|c| nearest(c.0)).map(|(n, s)| format!("touching nothing, {n} short of the {} {}", reg.block(s).short(), if up { "above" } else { "below" }))
        };
        // Something in the cell right above may still leave a gap, as a trapdoor at the top of its block does.
        let beside = cells.iter().filter(|c| c.0.y == hi.y).map(|c| world.get(c.0 + IVec3::Y)).find(|s| loose::counts(reg, *s)).map(|s| format!("hanging free under a {} that does not reach it", reg.block(s).short()));
        let how = if resting { "resting on leaves".into() } else { beside.or_else(|| gap(true)).or_else(|| gap(false)).unwrap_or_else(|| "touching nothing".into()) };
        out.push((format!("{}{name}{} {how}", if *n > 1 { format!("{n} ") } else { String::new() }, if rest > 0 { format!(" and {rest} more") } else { String::new() }), first));
        reach.insert(first, (lo, hi));
    }
}

/// Flights of steps with no way on at the top, or no way onto them at the foot.
fn dead_ends(reg: &Registry, models: &aib_assets::BlockModels, world: &World, before: Option<&World>, out: &mut Vec<(String, IVec3)>) {
    use crate::ways::CLIMB;
    // Only near steps, with room to follow a flight to its end.
    let steps: Vec<bool> = (0..reg.states.len() as u16).map(StateId).map(|s| reg.block(s).is("StairBlock") || reg.block(s).is("SlabBlock")).collect();
    let mut near: FxHashSet<IVec3> = world.sections().filter(|(_, sec)| (0..4096).any(|i| steps[sec.get(i).0 as usize])).map(|(k, _)| k).collect();
    near = near.iter().flat_map(|k| iter_box(*k - 1, *k + 1)).collect();
    // Where a player can stand, and how high.
    let near: Vec<IVec3> = near.into_iter().collect();
    let ground = crate::ways::ground(reg, models, world, &near);
    let step = |p: IVec3| reg.block(world.get(p)).is("StairBlock") || reg.block(world.get(p)).is("SlabBlock");
    let around = |p: IVec3| {
        let ground = &ground;
        let h = ground[&p];
        Dir::HORIZONTAL.into_iter().flat_map(move |d| (-2..=2).filter_map(move |y| ground.get(&(p + d.offset() + IVec3::Y * y)).map(|g| (p + d.offset() + IVec3::Y * y, *g, d)))).filter(move |n| (n.1 - h).abs() <= CLIMB)
    };
    let mut all: Vec<IVec3> = ground.keys().copied().filter(|p| step(*p) || around(*p).any(|n| step(n.0))).collect();
    all.sort_by_key(|p| (p.y, p.z, p.x));
    // Once for the top of each flight, and once upside down for its foot.
    for sign in [1.0, -1.0] {
        let level = |p: IVec3| sign * ground[&p];
        let mut seen: FxHashSet<IVec3> = FxHashSet::default();
        for &t in all.iter().filter(|t| sign > 0.0 || step(**t)) {
            if seen.contains(&t) {
                continue;
            }
            // The landing: everything about as high. Any way on from it, or a second way back, leads somewhere.
            let mut landing = vec![t];
            let mut back: Vec<(IVec3, Dir)> = vec![];
            let (mut i, mut on) = (0, false);
            while i < landing.len() && !on {
                for (q, _, d) in around(landing[i]) {
                    let rise = level(q) - level(t);
                    if rise > 0.3 {
                        on = true;
                    } else if rise < -0.3 {
                        back.push((q, d));
                    } else if !landing.contains(&q) {
                        landing.push(q);
                    }
                }
                on |= landing.len() > 5;
                i += 1;
            }
            let climbs = |p: IVec3| iter_box(p - IVec3::new(1, 0, 1), p + IVec3::new(1, 3, 1)).any(|q| ["LadderBlock", "VineBlock", "ScaffoldingBlock", "DoorBlock", "TrapDoorBlock"].iter().any(|c| reg.block(world.get(q)).is(c)));
            let straight = |l: &[IVec3]| l.iter().all(|p| p.x == l[0].x) || l.iter().all(|p| p.z == l[0].z);
            if on || !(landing.len() <= 2 || straight(&landing)) || back.is_empty() || back.iter().any(|d| d.1 != back[0].1) || landing.iter().any(|p| climbs(*p)) {
                continue;
            }
            seen.extend(landing.iter().copied());
            // Follow the steps back until they reach open floor.
            let (mut at, mut steps, mut walked) = (back[0].0, usize::from(step(t)), 1);
            // Steps lying on open ground are part of the landscape.
            let wild = |p: IVec3| [p, p - IVec3::Y].iter().any(|q| earth(reg.block(world.get(*q)).short()));
            let mut natural = usize::from(wild(t));
            let end = loop {
                walked += 1;
                natural += usize::from(wild(at));
                steps += usize::from(step(at));
                let mut flat = vec![at];
                let (mut i, mut next) = (0, vec![]);
                while i < flat.len() && flat.len() < 12 {
                    for (q, ..) in around(flat[i]) {
                        if level(q) < level(at) - 0.3 {
                            next.push((flat[i] != at, !step(q), q));
                        } else if level(q) < level(at) + 0.3 && !flat.contains(&q) {
                            flat.push(q);
                        }
                    }
                    i += 1;
                }
                if flat.len() >= 12 && !straight(&flat) {
                    break Some(at);
                }
                // Straight on if possible, otherwise across a landing to the next flight.
                match next.iter().min_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)).then(level(b.2).total_cmp(&level(a.2)))) {
                    Some(n) => at = n.2,
                    None => break None,
                }
            };
            let Some(end) = end else { continue };
            let news = |w: &World| iter_box(t - IVec3::new(2, 2, 2), t + IVec3::new(2, 3, 2)).any(|q| w.get(q) != world.get(q));
            if steps >= 3 && steps * 2 >= walked && natural * 2 < walked && level(t) - level(end) >= 1.9 && before.is_none_or(news) {
                out.push((if sign > 0.0 { "stairs leading nowhere at the top" } else { "stairs that cannot be stepped onto at the foot" }.into(), t));
            }
        }
    }
}

/// A column of full blocks that rises towards something and stops before it gets there.
fn short_support(reg: &Registry, world: &World, p: IVec3) -> Option<String> {
    let s = world.get(p);
    let same = |q: IVec3| reg.block(world.get(q)).id == reg.block(s).id;
    // Cloth hangs and holds nothing up.
    if reg.block(s).short().ends_with("_wool") || !reg.info(s).full_cube || !reg.info(world.get(p + IVec3::Y)).air || !(1..4).all(|k| same(p - IVec3::Y * k)) {
        return None;
    }
    let sides = [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z];
    let bare = |q: IVec3| sides.iter().all(|d| !reg.info(world.get(q + *d)).blocks_motion);
    if !(0..4).all(|k| bare(p - IVec3::Y * k)) {
        return None;
    }
    let holds = |s: StateId| reg.info(s).blocks_motion && loose::counts(reg, s) && !reg.block(s).is("LeavesBlock") && !reg.block(s).is("LanternBlock");
    // Straight above first, then just beside, where a leaning or curved thing was missed.
    let (gap, over) = (1..12).find_map(|k| {
        let q = p + IVec3::Y * (k + 1);
        let wide = if k <= 6 { 2 } else { 0 };
        iter_box(q - IVec3::new(wide, 0, wide), q + IVec3::new(wide, 0, wide)).map(|q| world.get(q)).find(|s| holds(*s)).map(|s| (k, s))
    })?;
    // Spikes of natural rock point at the rock above them.
    if aib_build::cuts::rock(reg.block(s).short()) && aib_build::cuts::rock(reg.block(over).short()) {
        return None;
    }
    Some(format!("{} support ending {gap} short of {}", reg.block(s).short(), reg.block(over).short()))
}

/// A post whose foot hangs above the ground, or above the bed of the water it stands in.
fn short_foot(reg: &Registry, world: &World, p: IVec3) -> Option<String> {
    let s = world.get(p);
    let b = reg.block(s);
    let open = |q: IVec3| !reg.info(world.get(q)).blocks_motion;
    let post = !b.short().ends_with("_wool") && (b.is("FenceBlock") || b.is("WallBlock") || reg.info(s).full_cube && reg.get(s, "axis").is_none_or(|a| a == "y") && !b.is("LeavesBlock"));
    if !post || !open(p - IVec3::Y) || !(1..3).all(|k| reg.block(world.get(p + IVec3::Y * k)).id == b.id) {
        return None;
    }
    if ![IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z].iter().all(|d| (0..2).all(|k| open(p + *d + IVec3::Y * k))) {
        return None;
    }
    let below = reg.block(world.get(p - IVec3::Y)).short();
    let wet = below == "water";
    if !wet && !reg.info(world.get(p - IVec3::Y)).air {
        return None;
    }
    // On land a larger gap can be walked under, so it is more likely to be meant.
    let gap = (1..if wet { 48 } else { 3 }).find(|k| !open(p - IVec3::Y * (*k + 1)))?;
    let ground = world.get(p - IVec3::Y * (gap + 1));
    if aib_build::cuts::rock(b.short()) && aib_build::cuts::rock(reg.block(ground).short()) {
        return None;
    }
    Some(format!("{} post hanging above the {}", b.short(), if wet { "bed of the water" } else { "ground" }))
}

/// A post that ends just below what it should hold up.
fn short_post(parts: &mut Parts, world: &World, p: IVec3) -> Option<String> {
    let reg = parts.reg;
    let s = world.get(p);
    let b = reg.block(s);
    if let Some(what) = short_support(reg, world, p) {
        return Some(what);
    }
    let log = b.short().ends_with("_log") && reg.get(s, "axis") == Some("y");
    if !(b.is("FenceBlock") || b.is("WallBlock") || log) || reg.block(world.get(p - IVec3::Y)).id != b.id {
        return None;
    }
    let (above, next) = (world.get(p + IVec3::Y), world.get(p + IVec3::Y * 2));
    let holds = |s: StateId| reg.info(s).blocks_motion && loose::counts(reg, s) && !reg.block(s).is("LeavesBlock") && !reg.block(s).is("LanternBlock");
    let over = if reg.info(above).air && holds(next) {
        next
    } else if holds(above) && parts.lowest(above) > 0.3 {
        above
    } else {
        return None;
    };
    // The branches of a tree.
    if log && reg.block(over).id == b.id {
        return None;
    }
    Some(format!("{} post ending short of {}", b.short(), reg.block(over).short()))
}

/// A banner or sign that runs into a block or faces straight into one.
fn hung_wrong(parts: &mut Parts, world: &World, p: IVec3) -> Option<String> {
    let reg = parts.reg;
    let s = world.get(p);
    let b = reg.block(s);
    let name = |s: StateId| reg.block(s).short();
    if b.is("BannerBlock") {
        let above = world.get(p + IVec3::Y);
        return reg.info(above).full_cube.then(|| format!("{} running into {} above it", b.short(), name(above)));
    }
    if !(b.is("WallBannerBlock") || b.is("WallSignBlock")) {
        return None;
    }
    let f = Dir::from_name(reg.get(s, "facing")?)?.offset();
    let front = world.get(p + f);
    if reg.info(front).full_cube {
        return Some(format!("{} facing straight into {}", b.short(), name(front)));
    }
    let below = world.get(p - IVec3::Y);
    if b.is("WallBannerBlock") && loose::counts(reg, below) {
        // The cloth hangs against the wall and reaches almost a block below its own cell.
        let (mut lo, mut hi) = (Vec3::new(0.1, 0.15, 0.1), Vec3::new(0.9, 0.95, 0.9));
        for i in [0, 2] {
            match f[i] {
                1 => (lo[i], hi[i]) = (0.02, 0.14),
                -1 => (lo[i], hi[i]) = (0.86, 0.98),
                _ => {}
            }
        }
        if parts.of(below).iter().any(|(a, b)| a.cmplt(hi).all() && b.cmpgt(lo).all()) {
            return Some(format!("{} hanging into {}", b.short(), name(below)));
        }
    }
    None
}

/// Somewhere worth a closer look.
pub struct Spot {
    pub text: String,
    pub area: Area,
    pub eye: Vec3,
    /// Blocks to outline, if something is wrong with them.
    pub marks: Vec<Area>,
}

/// The clearest place to stand for a look at an area, and how far off it is.
fn stand(reg: &Registry, world: &World, (lo, hi): Area, reach: f32) -> (Vec3, f32) {
    let (a, b) = (lo.as_vec3(), hi.as_vec3() + 1.0);
    let middle = (a + b) / 2.0;
    let mut best = (middle + Vec3::new(0.0, 1.0, 1.0), 0.0, f32::MIN);
    for (pitch, cost) in [(12.0f32, 0.0), (32.0, 0.4), (46.0, 0.7), (62.0, 1.2), (-22.0, 2.0)] {
        for yaw in 0..16 {
            let (y, x) = pitch.to_radians().sin_cos();
            let (s, c) = (yaw as f32 * 22.5 + 11.0).to_radians().sin_cos();
            let dir = Vec3::new(s * x, y, c * x);
            let (mut far, mut out) = (0.0f32, 0.0f32);
            while out < reach {
                far += 0.2;
                let q = middle + dir * far;
                if q.cmpge(a).all() && q.cmple(b).all() {
                    continue;
                }
                out += 0.2;
                let s = world.get(q.floor().as_ivec3());
                if loose::counts(reg, s) && (reg.info(s).blocks_motion || out < 1.0) {
                    out -= 0.4;
                    far -= 0.4;
                    break;
                }
            }
            if out - cost > best.2 {
                best = (middle + dir * far, out, out - cost);
            }
        }
    }
    (best.0, best.1)
}

/// The first place of each kind of trouble, then more of them while there is room.
pub fn flagged(reg: &Registry, world: &World, f: &Found, most: usize) -> Vec<Spot> {
    let groups: Vec<(&str, Vec<Vec<IVec3>>)> = f.loose.iter().map(|l| (l.what.as_str(), loose::clusters(&l.places))).collect();
    let mut out: Vec<Spot> = vec![];
    for round in 0..groups.iter().map(|g| g.1.len()).max().unwrap_or(0) {
        for (what, all) in &groups {
            let Some(g) = all.get(round) else { continue };
            let marks: Vec<Area> = g.iter().map(|p| f.reach.get(p).copied().unwrap_or((*p, *p))).collect();
            let area = marks.iter().copied().reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))).unwrap();
            let text = if g.len() > 1 { format!("{} x {what}", g.len()) } else { what.to_string() };
            // Another kind of slip in the same place shares its picture.
            let both = |s: &Spot| (s.area.0.min(area.0), s.area.1.max(area.1));
            if let Some(s) = out.iter_mut().find(|s| { let b = both(s); (b.1 - b.0).max_element() < 10 }) {
                s.area = both(s);
                s.marks.extend(marks);
                if !s.text.contains(what) {
                    s.text += &format!("; {text}");
                }
                continue;
            }
            if out.len() < most {
                out.push(Spot { text, area, eye: Vec3::ZERO, marks });
            }
        }
        if out.len() == most {
            break;
        }
    }
    for s in &mut out {
        let size = (s.area.1 - s.area.0 + 1).max_element() as f32;
        s.eye = stand(reg, world, s.area, 3.5 + size * 1.2).0;
    }
    out
}

/// The most detailed spots, best first. With `before`, only among changed blocks.
pub fn detailed(reg: &Registry, world: &World, before: Option<&World>, cell: i32) -> Vec<Spot> {
    let mut cells: FxHashMap<IVec3, Vec<(IVec3, StateId)>> = FxHashMap::default();
    let keys: Vec<IVec3> = before.map_or_else(|| world.sections().map(|(k, _)| k).collect(), |b| world.changed_sections(b).into_iter().collect());
    for k in keys {
        let Some(sec) = world.section(k) else { continue };
        for i in 0..4096 {
            let s = sec.get(i);
            if s == StateId::AIR || reg.info(s).full_cube || !loose::counts(reg, s) || !(reg.info(s).blocks_motion || reg.info(s).special.is_some() || reg.info(s).light > 0) {
                continue;
            }
            let p = k * 16 + aib_core::world::local_pos(i);
            if before.is_none_or(|b| b.get(p) != s) {
                cells.entry(p.div_euclid(IVec3::splat(cell))).or_default().push((p, s));
            }
        }
    }
    let mut ranked: Vec<(f32, IVec3, Vec<IVec3>)> = cells
        .into_iter()
        .map(|(k, v)| {
            let kinds: FxHashSet<u16> = v.iter().map(|b| reg.info(b.1).block).collect();
            (kinds.len() as f32 * 3.0 + v.len().min(40) as f32 / 4.0, k, v.into_iter().map(|b| b.0).collect())
        })
        .filter(|c| c.0 >= 6.0)
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then((a.1.y, a.1.z, a.1.x).cmp(&(b.1.y, b.1.z, b.1.x))));
    let mut out: Vec<Spot> = vec![];
    // Things made of displays, one of each kind after an edit and all of them on a tour.
    let key = |p: &crate::props::Prop| (p.name(), ((p.hi - p.lo) * 8.0).round().as_ivec3().to_array());
    let place = |p: &crate::props::Prop| (key(p), (p.lo * 8.0).round().as_ivec3());
    let old: FxHashSet<_> = before.map(|b| crate::props::props(reg, b).iter().map(place).collect()).unwrap_or_default();
    let mut kinds = FxHashSet::default();
    for p in crate::props::props(reg, world).iter().filter(|p| p.pieces.len() >= 3) {
        if old.contains(&place(p)) || before.is_some() && !kinds.insert(key(p)) {
            continue;
        }
        let area = p.area();
        let size = (area.1 - area.0 + 1).max_element() as f32;
        if !out.iter().any(|s| s.area.0.distance_squared(area.0) < 9) {
            out.push(Spot { text: "prop".into(), area, eye: stand(reg, world, area, 2.0 + size * 1.1).0, marks: vec![] });
        }
    }
    let props = std::mem::take(&mut out);
    for (_, _, mut places) in ranked {
        let middle = places.iter().sum::<IVec3>() / places.len() as i32;
        places.sort_by_key(|p| (p.distance_squared(middle), p.y, p.z, p.x));
        // Whichever block near the middle can be seen from furthest off.
        let Some((p, (eye, far))) = places.iter().take(6).map(|p| (*p, stand(reg, world, (*p, *p), 7.0))).max_by(|a, b| a.1.1.total_cmp(&b.1.1)) else { continue };
        if far > 2.0 && !out.iter().any(|s| s.area.0.distance_squared(p) < cell * cell / 2) {
            out.push(Spot { text: "detail".into(), area: (p, p), eye, marks: vec![] });
        }
    }
    // Take turns, so neither crowds out the other.
    let (mut a, mut b) = (props.into_iter(), out.into_iter());
    let mut both = vec![];
    loop {
        let n = both.len();
        both.extend(a.next());
        both.extend(b.next());
        if both.len() == n {
            return both;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_buried_steps_and_supports_that_stop_short() {
        let assets = aib_assets::Assets::load(aib_assets::setup::DEFAULT_VERSION).unwrap();
        let reg = std::sync::Arc::clone(&assets.registry);
        let go = |code: &str| {
            let w = aib_build::run(&reg, &World::default(), &Default::default(), code, true, std::time::Duration::from_secs(5)).unwrap().world;
            find(&reg, &assets.models, &w, None).loose.into_iter().map(|l| l.what).collect::<Vec<_>>()
        };
        let steps = "for i=0,3 do fill(i,3-i,-1,i,3-i,1,'birch_stairs[facing=west]') end";
        assert!(go(&format!("fill(-8,-3,-8,12,8,8,'sand') {steps}")).iter().any(|w| w == "birch_stairs buried in sand"));
        assert!(!go(&format!("fill(-8,-3,-8,12,-1,8,'sand') {steps}")).iter().any(|w| w.contains("buried")));
        let slide = |top: i32| format!("fill(-8,0,-8,8,0,8,'stone') fill(-6,12,0,6,12,0,'yellow_concrete') fill(-6,0,0,-6,12,0,'stone') fill(3,1,0,3,{top},0,'white_concrete')");
        assert!(go(&slide(9)).iter().any(|w| w.contains("white_concrete support ending")), "{:?}", go(&slide(9)));
        assert!(!go(&slide(11)).iter().any(|w| w.contains("support")));
    }

    #[test]
    fn finds_figures_in_the_air_or_in_blocks() {
        let assets = aib_assets::Assets::load(aib_assets::setup::DEFAULT_VERSION).unwrap();
        let reg = std::sync::Arc::clone(&assets.registry);
        let go = |code: &str| {
            let w = aib_build::run(&reg, &World::default(), &Default::default(), &format!("fill(0,0,0,20,0,20,'stone') {code}"), true, std::time::Duration::from_secs(5)).unwrap().world;
            find(&reg, &assets.models, &w, None).loose.into_iter().filter(|l| l.what.starts_with("figure")).map(|l| l.what).collect::<Vec<_>>()
        };
        assert_eq!(go("armor_stand(5,1,5) set(8,1,8,'oak_slab') armor_stand(8,1.5,8) armor_stand(12,1,12,{small=true}) set(12,2,12,'stone')"), Vec::<String>::new());
        assert_eq!(go("armor_stand(5,4,5)"), ["figure standing on air"]);
        assert_eq!(go("fill(5,1,5,5,3,5,'oak_log') armor_stand(5,1,5)"), ["figure stuck inside a block"]);
    }

    #[test]
    fn finds_posts_that_hang_above_the_ground() {
        let assets = aib_assets::Assets::load(aib_assets::setup::DEFAULT_VERSION).unwrap();
        let reg = &assets.registry;
        let feet = |bed: i32, foot: i32, fluid: &str| {
            let mut w = World::default();
            for (x, z) in (0..12).flat_map(|x| (0..5).map(move |z| (x, z))) {
                (bed + 1..9).for_each(|y| w.set(IVec3::new(x, y, z), reg.parse_state(fluid).unwrap()));
                w.set(IVec3::new(x, bed, z), reg.parse_state("sand").unwrap());
                w.set(IVec3::new(x, 10, z), reg.parse_state("spruce_planks").unwrap());
            }
            (foot..10).for_each(|y| w.set(IVec3::new(5, y, 2), reg.parse_state("dark_oak_log").unwrap()));
            find(reg, &assets.models, &w, None).loose.into_iter().filter(|l| l.what.contains("hanging above")).map(|l| (l.what, l.places)).collect::<Vec<_>>()
        };
        assert_eq!(feet(0, 5, "water"), [("dark_oak_log post hanging above the bed of the water".into(), vec![IVec3::new(5, 5, 2)])]);
        assert_eq!(feet(0, 3, "air"), [("dark_oak_log post hanging above the ground".into(), vec![IVec3::new(5, 3, 2)])]);
        // Reaching down, or a hanging post with room to walk under it.
        assert_eq!([feet(0, 1, "water"), feet(0, 1, "air"), feet(0, 5, "air")].concat(), []);
    }

    #[test]
    fn finds_floating_parts_short_posts_and_bad_banners() {
        let assets = aib_assets::Assets::load(aib_assets::setup::DEFAULT_VERSION).unwrap();
        let reg = &assets.registry;
        let mut w = World::default();
        let put = |w: &mut World, x: i32, y: i32, z: i32, s: &str| w.set(IVec3::new(x, y, z), reg.parse_state(s).unwrap());
        (0..60).for_each(|x| (0..5).for_each(|z| put(&mut w, x, 0, z, "stone")));
        // A stall as it should be, with a banner, a ladder, a lantern and a boat of slabs on water.
        for (x, y, z, s) in [
            (1, 1, 1, "oak_fence"), (1, 2, 1, "oak_fence"), (1, 3, 1, "white_wool"), (2, 3, 1, "white_wool"), (2, 3, 2, "spruce_trapdoor[open=true,facing=south]"), (2, 2, 1, "lantern[hanging=true]"),
            (5, 1, 0, "stone"), (5, 2, 0, "stone"), (5, 2, 1, "red_wall_banner[facing=south]"), (6, 1, 0, "stone"), (6, 1, 1, "ladder[facing=south]"),
            (9, 0, 2, "water"), (9, 1, 2, "oak_slab"),
        ] {
            put(&mut w, x, y, z, s);
        }
        let none: Vec<Loose> = find(reg, &assets.models, &w, None).loose.into_iter().filter(|l| !l.breaks).collect();
        assert_eq!(none, []);
        let before = w.clone();
        // A row of open trapdoors on the far side of their cells, so they miss the awning.
        for x in 20..24 {
            put(&mut w, x, 4, 1, "white_wool");
            put(&mut w, x, 3, 2, "spruce_trapdoor[open=true,facing=south]");
            put(&mut w, x, 4, 0, "white_wool");
        }
        for (x, y, z, s) in [
            (20, 1, 0, "oak_fence"), (20, 2, 0, "oak_fence"), (23, 1, 0, "stone"), (23, 2, 0, "stone"), (23, 3, 0, "stone"),
            (30, 1, 0, "stone"), (30, 2, 0, "stone"), (30, 2, 1, "red_wall_banner[facing=south]"), (30, 2, 2, "stone"), (30, 1, 2, "stone"),
            (34, 1, 0, "stone"), (34, 2, 0, "stone"), (34, 2, 1, "red_wall_banner[facing=south]"), (34, 1, 1, "stone"),
        ] {
            put(&mut w, x, y, z, s);
        }
        for x in 20..24 {
            put(&mut w, x, 3, 2, "air");
            put(&mut w, x, 2, 3, "spruce_trapdoor[open=true,facing=south]");
        }
        aib_build::connect::resolve(reg, &before, &mut w, &Default::default());
        let f = find(reg, &assets.models, &w, Some(&before));
        let mut names: Vec<&str> = f.loose.iter().filter(|l| !l.breaks).map(|l| l.what.as_str()).collect();
        names.sort();
        assert_eq!(names, ["4 spruce_trapdoor touching nothing, 1 short of the stone below", "oak_fence post ending short of white_wool", "red_wall_banner facing straight into stone", "red_wall_banner hanging into stone"]);
        assert_eq!(f.reach.values().next(), Some(&(IVec3::new(20, 2, 3), IVec3::new(23, 2, 3))));
        let spots = flagged(reg, &w, &f, 6);
        // Slips close together share a picture, with every block outlined.
        assert_eq!(spots.len(), 2);
        assert_eq!(spots.iter().map(|s| s.marks.len()).sum::<usize>(), 4);
        assert!(spots.iter().all(|s| w.get(s.eye.floor().as_ivec3()) == StateId::AIR));
        assert!(find(reg, &assets.models, &w, Some(&w)).loose.is_empty());
        // A flight into thin air, and the same with somewhere to go.
        let plain = {
            let mut w = World::default();
            (0..16).for_each(|x| (0..8).for_each(|z| put(&mut w, x, 0, z, "stone")));
            (0..4).for_each(|i| put(&mut w, 3 + i, 1 + i, 3, "oak_stairs[facing=east]"));
            w
        };
        let loose = |w: &World| find(reg, &assets.models, w, None).loose.into_iter().map(|l| (l.what, l.places)).collect::<Vec<_>>();
        assert_eq!(loose(&plain), [("stairs leading nowhere at the top".to_string(), vec![IVec3::new(6, 4, 3)])]);
        let mut loft = plain.clone();
        (7..12).for_each(|x| (2..6).for_each(|z| put(&mut loft, x, 4, z, "oak_planks")));
        assert_eq!(loose(&loft), []);
        // The same loft, with the foot of the stairs run into a wall and a block too high.
        let mut foot = World::default();
        (0..16).for_each(|x| (0..8).for_each(|z| put(&mut foot, x, 0, z, "stone")));
        (0..4).for_each(|i| put(&mut foot, 3 + i, 2 + i, 3, "oak_stairs[facing=east]"));
        (0..5).for_each(|i| (2..5).for_each(|z| put(&mut foot, 2, 1 + i, z, "stone")));
        (7..12).for_each(|x| (2..6).for_each(|z| put(&mut foot, x, 5, z, "oak_planks")));
        (1..5).for_each(|y| put(&mut foot, 11, y, 5, "stone"));
        assert_eq!(loose(&foot), [("stairs that cannot be stepped onto at the foot".to_string(), vec![IVec3::new(3, 2, 3)])]);
    }

    /// Lists flights of stairs in a saved project: AIB_FLIGHTS="folder|project".
    #[test]
    #[ignore]
    fn flights() {
        let v = std::env::var("AIB_FLIGHTS").unwrap();
        let (dir, name) = v.split_once('|').unwrap();
        let assets = aib_assets::Assets::load(aib_assets::setup::DEFAULT_VERSION).unwrap();
        let reg = &assets.registry;
        let w = aib_build::Project::open(reg, std::path::Path::new(dir), name).unwrap().world;
        let up = |p: IVec3| {
            let s = w.get(p);
            (reg.block(s).is("StairBlock") && reg.get(s, "half") == Some("bottom")).then(|| Dir::from_name(reg.get(s, "facing").unwrap()).unwrap())
        };
        let (lo, hi) = w.bounds().unwrap();
        for p in iter_box(lo, hi) {
            let Some(f) = up(p) else { continue };
            if up(p - f.offset() - IVec3::Y) == Some(f) || reg.block(w.get(p)).short().contains("copper") {
                continue;
            }
            let (mut q, mut n) = (p, 1);
            while up(q + f.offset() + IVec3::Y) == Some(f) {
                q += f.offset() + IVec3::Y;
                n += 1;
            }
            if n >= 4 {
                let ahead: Vec<&str> = (0..4).map(|y| reg.block(w.get(q + f.offset() + IVec3::Y * y)).short()).collect();
                let over: Vec<&str> = (1..4).map(|y| reg.block(w.get(q + IVec3::Y * y)).short()).collect();
                println!("{n} {} {p} to {q} facing {}: ahead {ahead:?} over {over:?}", reg.block(w.get(p)).short(), f.name());
            }
        }
    }
}
