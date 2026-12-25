//! Blueprints: the floors, rooms, doors and stairs of a build, decided before any block is placed.
//!
//! The plan names rooms and says what connects to what. Positions of doors and stairs are worked out
//! where they are left open, and mistakes come back as advice instead of refusing the plan.
use aib_core::{Dir, IVec3, Registry, World};
use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub type Cell = (i32, i32);

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, Default)]
pub struct Plan {
    pub floors: Vec<Floor>,
    #[serde(default)]
    pub stairs: Vec<Stairs>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct Floor {
    /// Such as "ground" or "upper".
    pub name: String,
    /// Height of the floor blocks themselves; people stand on top of them.
    pub y: i32,
    /// Clear height of the rooms, from floor to ceiling. By default they reach the next floor up, or 4 at the top.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i32>,
    pub rooms: Vec<Room>,
    #[serde(default)]
    pub doors: Vec<Door>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct Room {
    /// Unique in the whole plan, such as "kitchen".
    pub name: String,
    /// [x1, z1, x2, z2], walls included. Neighbouring rooms share a wall: one ends at x=10 and the next starts at x=10.
    pub area: [i32; 4],
    /// Round instead of square, for towers.
    #[serde(default, skip_serializing_if = "is_false")]
    pub round: bool,
    /// Without walls, for yards, balconies, terraces and wall walks. The whole area is floor.
    #[serde(default, skip_serializing_if = "is_false")]
    pub open: bool,
}

fn is_false(b: &bool) -> bool {
    !b
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct Door {
    /// The two rooms it joins. One may be "outside".
    pub between: [String; 2],
    /// [x, z] in the wall. Left out, it goes in the middle of the wall they share.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<[i32; 2]>,
    /// Which side of the first room it is on. Only needed where several would do, as with "outside".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<Side>,
    /// Blocks wide; 1 by default. Use 2 for double doors and more for gates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<i32>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct Stairs {
    /// Room at one end.
    pub from: String,
    /// Room at the other end, on another floor.
    pub to: String,
    /// Left out, the first that fits: straight, then turning, then spiral. A ladder is only used when asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<Kind>,
    /// [x, z] of the lowest step, or the middle post of a spiral. Left out, a place along a wall is found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<[i32; 2]>,
    /// The way someone walks when going up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heading: Option<Side>,
    /// Blocks wide, for straight stairs; 1 by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<i32>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    North,
    East,
    South,
    West,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Straight,
    Turning,
    Spiral,
    Ladder,
}

impl Side {
    pub fn dir(self) -> Dir {
        [Dir::North, Dir::East, Dir::South, Dir::West][self as usize]
    }
}

fn go(c: Cell, d: Dir, n: i32) -> Cell {
    let o = d.offset() * n;
    (c.0 + o.x, c.1 + o.z)
}

fn far(a: Cell, b: Cell) -> i32 {
    (a.0 - b.0).abs() + (a.1 - b.1).abs()
}

/// One floor, worked out block by block.
#[derive(Serialize, Clone, Debug)]
pub struct Level {
    pub name: String,
    pub y: i32,
    pub height: i32,
    #[serde(skip)]
    pub cells: FxHashMap<Cell, Spot>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spot {
    Wall,
    /// Floor of a room, by its number in [`Built::rooms`].
    Room(usize),
}

#[derive(Serialize, Clone, Debug)]
pub struct Place {
    pub name: String,
    pub level: usize,
    pub area: [i32; 4],
    pub open: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct Way {
    pub level: usize,
    pub between: [String; 2],
    /// Wall blocks it cuts through.
    pub cells: Vec<Cell>,
    /// The way someone walks from the first room to the second.
    pub facing: &'static str,
    pub width: i32,
    #[serde(skip)]
    pub ends: Vec<(Cell, Cell)>,
}

#[derive(Serialize, Clone, Debug)]
pub struct Step {
    pub pos: [i32; 3],
    pub facing: &'static str,
    /// A full block to turn on.
    pub flat: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct Flight {
    pub from: String,
    pub to: String,
    pub kind: Kind,
    pub lower: usize,
    pub upper: usize,
    pub steps: Vec<Step>,
    /// Where people stand before the first step and after the last.
    pub foot: Vec<Cell>,
    pub head: Vec<Cell>,
    /// Blocks left out of the upper floor for headroom.
    pub opening: Vec<Cell>,
    pub post: Option<Cell>,
}

impl Flight {
    fn blocks(&self) -> Vec<Cell> {
        self.steps.iter().map(|s| (s.pos[0], s.pos[2])).chain(self.post).collect()
    }
}

/// A plan with every position filled in, and what is wrong with it.
#[derive(Serialize, Clone, Debug, Default)]
pub struct Built {
    pub floors: Vec<Level>,
    pub rooms: Vec<Place>,
    pub doors: Vec<Way>,
    pub stairs: Vec<Flight>,
    #[serde(skip)]
    pub problems: Vec<String>,
}

impl Plan {
    /// Adds or replaces the floors given, by name. Stairs are replaced as a whole when given.
    pub fn change(&mut self, floors: Vec<Floor>, stairs: Option<Vec<Stairs>>, remove: &[String]) {
        self.floors.retain(|f| !remove.contains(&f.name));
        for f in floors {
            match self.floors.iter_mut().find(|o| o.name == f.name) {
                Some(o) => *o = f,
                None => self.floors.push(f),
            }
        }
        self.floors.sort_by_key(|f| f.y);
        if let Some(s) = stairs {
            self.stairs = s;
        }
    }

    pub fn build(&self) -> Built {
        let mut b = Built::default();
        for (i, f) in self.floors.iter().enumerate() {
            b.level(i, f, self.floors.get(i + 1));
        }
        for (i, f) in self.floors.iter().enumerate() {
            f.doors.iter().for_each(|d| b.door(i, d));
        }
        // Those with a fixed place first, so the others are fitted around them.
        let (fixed, loose): (Vec<_>, Vec<_>) = self.stairs.iter().partition(|s| s.start.is_some());
        fixed.into_iter().chain(loose).for_each(|s| b.flight(s));
        b.reach();
        b
    }
}

impl Built {
    fn say(&mut self, s: String) {
        if !self.problems.contains(&s) {
            self.problems.push(s);
        }
    }

    fn find(&self, name: &str) -> Option<usize> {
        self.rooms.iter().position(|r| r.name.eq_ignore_ascii_case(name.trim()))
    }

    fn known(&mut self, name: &str, what: &str) -> Option<usize> {
        let found = self.find(name);
        if found.is_none() {
            let names: Vec<&str> = self.rooms.iter().map(|r| r.name.as_str()).collect();
            self.say(format!("{what} names \"{name}\", but the rooms are {}.", names.join(", ")));
        }
        found
    }

    fn floor_of(&self, room: usize) -> FxHashSet<Cell> {
        self.floors[self.rooms[room].level].cells.iter().filter(|c| *c.1 == Spot::Room(room)).map(|c| *c.0).collect()
    }

    fn level(&mut self, i: usize, f: &Floor, above: Option<&Floor>) {
        let height = f.height.unwrap_or(above.map_or(4, |a| a.y - f.y - 1));
        if let Some(a) = above {
            let clear = a.y - f.y - 1;
            if clear < 3 {
                self.say(format!("Floor \"{}\" at y={} is only {clear} blocks below \"{}\" at y={}. Leave at least 3 clear, better 4: put it at y={}.", f.name, f.y, a.name, a.y, f.y + 5));
            }
        }
        let mut cells: FxHashMap<Cell, Spot> = FxHashMap::default();
        // Open areas first, so a house standing in a yard takes its own ground.
        for r in f.rooms.iter().filter(|r| r.open).chain(f.rooms.iter().filter(|r| !r.open)) {
            let [a, b, c, d] = r.area;
            let (x1, z1, x2, z2) = (a.min(c), b.min(d), a.max(c), b.max(d));
            if r.name.trim().eq_ignore_ascii_case("outside") || self.find(&r.name).is_some() {
                self.say(format!("There is already a room called \"{}\". Every room needs its own name.", r.name));
                continue;
            }
            if x2 - x1 > 400 || z2 - z1 > 400 {
                self.say(format!("\"{}\" is over 400 blocks long, which is too large for one room.", r.name));
                continue;
            }
            if !r.open && (x2 - x1 < 2 || z2 - z1 < 2) {
                self.say(format!("\"{}\" has no space inside: its area includes the walls, so it needs to be at least 3 by 3.", r.name));
                continue;
            }
            let n = self.rooms.len();
            self.rooms.push(Place { name: r.name.trim().to_string(), level: i, area: [x1, z1, x2, z2], open: r.open });
            let (cx, cz) = ((x1 + x2) as f32 / 2.0, (z1 + z2) as f32 / 2.0);
            let (rx, rz) = ((x2 - x1) as f32 / 2.0 + 0.35, (z2 - z1) as f32 / 2.0 + 0.35);
            let has = |x: i32, z: i32| (x1..=x2).contains(&x) && (z1..=z2).contains(&z) && (!r.round || ((x as f32 - cx) / rx).powi(2) + ((z as f32 - cz) / rz).powi(2) <= 1.0);
            let mut clash: FxHashMap<usize, usize> = FxHashMap::default();
            for (x, z) in (z1..=z2).flat_map(|z| (x1..=x2).map(move |x| (x, z))).filter(|c| has(c.0, c.1)) {
                // Corners count too, so round walls join along whole sides.
                let wall = !r.open && (-1..=1).any(|dz| (-1..=1).any(|dx| !has(x + dx, z + dz)));
                let old = cells.insert((x, z), if wall { Spot::Wall } else { Spot::Room(n) });
                match old {
                    Some(Spot::Room(o)) if r.open || !self.rooms[o].open => *clash.entry(o).or_default() += 1,
                    // The wall of the room before runs through this one.
                    Some(Spot::Wall) if !wall => *clash.entry(usize::MAX).or_default() += 1,
                    _ => {}
                }
            }
            let mut with: Vec<usize> = clash.keys().copied().filter(|o| *o != usize::MAX).collect();
            with.sort_unstable();
            if let Some(o) = with.first() {
                let other = &self.rooms[*o];
                let ([a, b, c, d], name) = (other.area, other.name.clone());
                self.say(format!("\"{}\" overlaps \"{name}\" ({a},{b} to {c},{d}). Neighbours should share one wall line: end one at the x or z where the other starts.", r.name));
            } else if !clash.is_empty() {
                self.say(format!("\"{}\" has another room's wall running through it.", r.name));
            }
        }
        self.floors.push(Level { name: f.name.clone(), y: f.y, height, cells });
    }

    /// Every place a door could go through a wall between two rooms; None is outside.
    fn gaps(&self, level: usize, a: usize, b: Option<usize>, side: Option<Side>) -> Vec<(Cell, Dir, Vec<Cell>, Cell)> {
        let cells = &self.floors[level].cells;
        let mut out = vec![];
        for c in self.floor_of(a) {
            for d in Dir::HORIZONTAL.into_iter().filter(|d| side.is_none_or(|s| s.dir() == *d)) {
                let mut through = vec![];
                let mut q = go(c, d, 1);
                while cells.get(&q) == Some(&Spot::Wall) && through.len() < 4 {
                    through.push(q);
                    q = go(q, d, 1);
                }
                let there = match (cells.get(&q), b) {
                    (Some(Spot::Room(r)), Some(b)) => *r == b,
                    (None, None) => true,
                    _ => false,
                };
                if there && (1..=3).contains(&through.len()) {
                    out.push((c, d, through, q));
                }
            }
        }
        out.sort_by_key(|g| (g.1 as u8, g.0.1, g.0.0));
        out
    }

    fn door(&mut self, level: usize, d: &Door) {
        let [a, b] = &d.between;
        let what = format!("The door between \"{a}\" and \"{b}\"");
        let outside = |n: &str| n.trim().eq_ignore_ascii_case("outside");
        let (first, second, flip) = if outside(a) { (b, a, true) } else { (a, b, false) };
        let Some(r) = self.known(first, &what) else { return };
        let other = if outside(second) {
            None
        } else {
            match self.known(second, &what) {
                Some(o) => Some(o),
                None => return,
            }
        };
        for n in [Some(r), other].into_iter().flatten() {
            if self.rooms[n].level != level {
                let (name, on) = (self.rooms[n].name.clone(), self.floors[self.rooms[n].level].name.clone());
                return self.say(format!("{what} is listed on floor \"{}\", but \"{name}\" is on \"{on}\". Join floors with stairs, and list each door on its own floor.", self.floors[level].name));
            }
        }
        // Yards need no gap to be walked out of.
        if self.rooms[r].open && other.is_none_or(|o| self.rooms[o].open) {
            return;
        }
        // Look from the walled side, where the side given is the first room's.
        let side = d.side;
        let mut all = self.gaps(level, r, other, side);
        if all.is_empty() && side.is_some() {
            all = self.gaps(level, r, other, None);
            if !all.is_empty() {
                self.say(format!("{what} cannot be on that side; another was used."));
            }
        }
        if all.is_empty() {
            let near: Vec<String> = (0..self.rooms.len()).filter(|o| *o != r && Some(*o) != other && self.rooms[*o].level == level && !self.gaps(level, r, Some(*o), None).is_empty()).map(|o| self.rooms[o].name.clone()).collect();
            let near = if near.is_empty() { String::new() } else { format!(" \"{first}\" shares walls with {}.", near.join(", ")) };
            return self.say(match other {
                Some(_) => format!("{what} has no wall to go in: the rooms do not touch along a side.{near}"),
                None => format!("{what} has no outer wall to go in.{near}"),
            });
        }
        let width = d.width.unwrap_or(1).clamp(1, 16);
        // Runs of neighbouring gaps, so doors sit in the middle of a wall and wide ones fit.
        let mut runs: Vec<Vec<usize>> = vec![];
        for (i, g) in all.iter().enumerate() {
            let next = |j: usize| { let o = &all[j]; o.1 == g.1 && far(o.0, g.0) == 1 && o.2.len() == g.2.len() };
            match runs.iter_mut().find(|r| next(*r.last().unwrap())) {
                Some(r) => r.push(i),
                None => runs.push(vec![i]),
            }
        }
        let taken: FxHashSet<Cell> = self.doors.iter().filter(|w| w.level == level).flat_map(|w| w.cells.clone()).collect();
        let mut best: Option<((i32, i32, i32), Vec<usize>)> = None;
        for run in &runs {
            for w in run.windows(width as usize) {
                let cells = || w.iter().flat_map(|i| &all[*i].2);
                if cells().any(|c| taken.contains(c)) {
                    continue;
                }
                let middle = (run[0] + run[run.len() - 1]) as i32;
                let off = ((w[0] + w[w.len() - 1]) as i32 - middle).abs();
                let miss = d.at.map_or(0, |at| cells().map(|c| far(*c, (at[0], at[1]))).min().unwrap());
                let score = (miss, -(run.len() as i32), off);
                if best.as_ref().is_none_or(|b| score < b.0) {
                    best = Some((score, w.to_vec()));
                }
            }
        }
        let Some((score, w)) = best else {
            return self.say(format!("{what} is {width} wide, but the longest free wall there is {} long.", runs.iter().map(Vec::len).max().unwrap()));
        };
        let cells: Vec<Cell> = w.iter().flat_map(|i| all[*i].2.clone()).collect();
        if score.0 > 0 {
            let at = d.at.unwrap();
            self.say(format!("{what} is not in their wall at ({}, {}); ({}, {}) was used instead.", at[0], at[1], cells[0].0, cells[0].1));
        }
        let mut facing = all[w[0]].1;
        let mut ends: Vec<(Cell, Cell)> = w.iter().map(|i| (all[*i].0, all[*i].3)).collect();
        if flip {
            facing = facing.opposite();
            ends.iter_mut().for_each(|e| *e = (e.1, e.0));
        }
        self.doors.push(Way { level, between: [a.trim().into(), b.trim().into()], cells, facing: facing.name(), width, ends });
    }

    /// Floor that must stay clear: in front of doors, and at the ends of stairs.
    fn keep(&self, level: usize) -> FxHashSet<Cell> {
        let doors = self.doors.iter().filter(|d| d.level == level).flat_map(|d| d.ends.iter().flat_map(|e| [e.0, e.1]));
        let ends = self.stairs.iter().flat_map(|s| (s.lower == level).then_some(&s.foot).into_iter().chain((s.upper == level).then_some(&s.head)).flatten().copied());
        doors.chain(ends).collect()
    }

    /// Floor taken up by stairs or their openings.
    fn filled(&self, level: usize) -> FxHashSet<Cell> {
        self.stairs.iter().flat_map(|s| if s.lower == level { s.blocks() } else if s.upper == level { s.opening.iter().copied().chain(s.post).collect() } else { vec![] }).collect()
    }

    fn flight(&mut self, s: &Stairs) {
        let what = format!("The stairs from \"{}\" to \"{}\"", s.from, s.to);
        let (Some(a), Some(b)) = (self.known(&s.from, &what), self.known(&s.to, &what)) else { return };
        let (a, b) = if self.floors[self.rooms[a].level].y > self.floors[self.rooms[b].level].y { (b, a) } else { (a, b) };
        let (lower, upper) = (self.rooms[a].level, self.rooms[b].level);
        let (y1, y2) = (self.floors[lower].y, self.floors[upper].y);
        if y1 == y2 {
            return self.say(format!("{what} join rooms on the same floor. Use a door."));
        }
        let (low, high) = (self.floor_of(a), self.floor_of(b));
        let (full_low, full_high) = (self.filled(lower), self.filled(upper));
        let (keep_low, keep_high) = (self.keep(lower), self.keep(upper));
        let rise = y2 - y1;
        // Rooms on floors in between that the flight would cut through.
        let between: Vec<&FxHashMap<Cell, Spot>> = self.floors.iter().filter(|f| f.y > y1 && f.y < y2).map(|f| &f.cells).collect();
        let fits = |f: &Flight| {
            let on = f.blocks();
            on.iter().all(|c| low.contains(c) && !full_low.contains(c) && !keep_low.contains(c) && !between.iter().any(|b| b.contains_key(c)))
                && f.foot.iter().all(|c| low.contains(c) && !full_low.contains(c) && !on.contains(c))
                && f.opening.iter().chain(&f.post).all(|c| high.contains(c) && !full_high.contains(c) && !keep_high.contains(c))
                && f.head.iter().all(|c| high.contains(c) && !full_high.contains(c) && !f.opening.contains(c))
        };
        let whole = |all: &FxHashSet<Cell>, gone: &FxHashSet<Cell>| {
            let left: FxHashSet<Cell> = all.difference(gone).copied().collect();
            left.iter().next().is_none_or(|c| flood([*c], |q| left.contains(&q)).len() == left.len())
        };
        let was = (whole(&low, &full_low), whole(&high, &full_high));
        // Stairs must not cut a room in two.
        let splits = |f: &Flight| {
            let gone = |old: &FxHashSet<Cell>, new: Vec<Cell>| old.iter().copied().chain(new).collect::<FxHashSet<Cell>>();
            was.0 && !whole(&low, &gone(&full_low, f.blocks())) || was.1 && !whole(&high, &gone(&full_high, f.opening.iter().copied().chain(f.post).collect()))
        };
        let wall = |c: Cell| !low.contains(&c);
        let width = s.width.unwrap_or(1).clamp(1, 16);
        let headings: Vec<Dir> = s.heading.map_or(Dir::HORIZONTAL.to_vec(), |h| vec![h.dir()]);
        let starts: Vec<Cell> = match s.start {
            Some([x, z]) => vec![(x, z)],
            None => {
                let mut v: Vec<Cell> = low.iter().copied().collect();
                v.sort_unstable_by_key(|c| (c.1, c.0));
                v
            }
        };
        let finish = |mut f: Flight| {
            f.opening = f.steps.iter().filter(|t| t.pos[1] >= y2 - 2).map(|t| (t.pos[0], t.pos[2])).collect();
            f
        };
        let base = Flight { from: self.rooms[a].name.clone(), to: self.rooms[b].name.clone(), kind: Kind::Straight, lower, upper, steps: vec![], foot: vec![], head: vec![], opening: vec![], post: None };
        let step = |c: Cell, y: i32, d: Dir, flat: bool| Step { pos: [c.0, y, c.1], facing: d.name(), flat };
        let mut found = None;
        let mut splitting = false;
        let kinds = s.kind.map_or(vec![Kind::Straight, Kind::Turning, Kind::Spiral], |k| vec![k]);
        for kind in kinds {
            let mut all: Vec<(i32, Flight)> = vec![];
            let mut offer = |f: Flight| {
                let f = finish(f);
                if fits(&f) {
                    // Against a wall is best, and out of the way of doors.
                    let on = f.blocks();
                    let beside = on.iter().filter(|c| Dir::HORIZONTAL.into_iter().any(|d| wall(go(**c, d, 1)))).count() as i32;
                    let near = on.iter().filter(|c| keep_low.iter().any(|k| far(*k, **c) == 1)).count() as i32;
                    all.push((beside * 10 / on.len() as i32 * 2 - near * 3, f));
                }
            };
            for &c in &starts {
                match kind {
                    Kind::Straight => {
                        for &h in &headings {
                            let lanes: Vec<Cell> = (0..width).map(|i| go(c, h.clockwise(), i)).collect();
                            let steps = (0..rise).flat_map(|i| lanes.iter().map(move |l| step(go(*l, h, i), y1 + 1 + i, h, false))).collect();
                            offer(Flight { kind, steps, foot: lanes.iter().map(|l| go(*l, h, -1)).collect(), head: lanes.iter().map(|l| go(*l, h, rise)).collect(), ..base.clone() });
                        }
                    }
                    Kind::Turning => {
                        for &h in &headings {
                            for turn in [h.clockwise(), h.clockwise().opposite()] {
                                for n in 1..rise {
                                    let corner = go(c, h, n);
                                    let mut steps: Vec<Step> = (0..n).map(|i| step(go(c, h, i), y1 + 1 + i, h, false)).collect();
                                    steps.push(step(corner, y1 + n, h, true));
                                    steps.extend((n..rise).map(|i| step(go(corner, turn, i - n + 1), y1 + 1 + i, turn, false)));
                                    offer(Flight { kind, steps, foot: vec![go(c, h, -1)], head: vec![go(corner, turn, rise - n + 1)], ..base.clone() });
                                }
                            }
                        }
                    }
                    Kind::Spiral => {
                        // Around a post, starting at a corner, clockwise or not.
                        for clockwise in [true, false] {
                            for &h in &headings {
                                let turned = |d: Dir| if clockwise { d.clockwise() } else { d.clockwise().opposite() };
                                let mut d = h;
                                let mut at = go(go(c, h, -1), turned(h).opposite(), 1);
                                let foot = go(at, h, -1);
                                let mut steps = vec![];
                                for i in 0..rise {
                                    steps.push(step(at, y1 + 1 + i, d, false));
                                    if i % 2 == 0 && i > 0 {
                                        d = turned(d);
                                    }
                                    if i + 1 < rise {
                                        at = go(at, d, 1);
                                    }
                                }
                                // Off the last step, away from the post.
                                let out = Dir::HORIZONTAL.into_iter().filter(|d| far(go(at, *d, 1), c) > far(at, c)).map(|d| go(at, d, 1)).find(|q| high.contains(q));
                                let Some(out) = out else { continue };
                                offer(Flight { kind, steps, foot: vec![foot], head: vec![out], post: Some(c), ..base.clone() });
                            }
                        }
                    }
                    Kind::Ladder => {
                        for &h in &headings {
                            if !wall(go(c, h, 1)) {
                                continue;
                            }
                            let steps = (1..=rise).map(|i| step(c, y1 + i, h.opposite(), false)).collect();
                            let Some(out) = Dir::HORIZONTAL.into_iter().map(|d| go(c, d, 1)).find(|q| high.contains(q)) else { continue };
                            offer(Flight { kind, steps, foot: vec![go(c, h, -1)], head: vec![out], ..base.clone() });
                        }
                    }
                }
            }
            all.sort_by_key(|f| -f.0);
            let any = !all.is_empty();
            found = all.into_iter().take(400).map(|f| f.1).find(|f| !splits(f));
            if found.is_some() {
                break;
            }
            splitting |= any;
        }
        let Some(mut f) = found else {
            let both: FxHashSet<Cell> = low.intersection(&high).copied().collect();
            let size = |c: &FxHashSet<Cell>| {
                let (lo, hi) = c.iter().fold(((i32::MAX, i32::MAX), (i32::MIN, i32::MIN)), |(l, h), c| ((l.0.min(c.0), l.1.min(c.1)), (h.0.max(c.0), h.1.max(c.1))));
                if c.is_empty() { "nothing".to_string() } else { format!("{}x{} (x {} to {}, z {} to {})", hi.0 - lo.0 + 1, hi.1 - lo.1 + 1, lo.0, hi.0, lo.1, hi.1) }
            };
            let placed = if s.start.is_some() { " there. Leave out start and heading to have a place found" } else { "" };
            let why = if splitting { " without cutting a room in two" } else { "" };
            let cut = if between.is_empty() { "" } else { " Rooms on a floor in between are in the way; go up one floor at a time." };
            return self.say(format!(
                "{what} do not fit{why}{placed}. They climb {rise} blocks: straight ones need {} clear blocks in a row, with the top {} under \"{}\"; a spiral needs 3x3 and a clear block at each end; a ladder needs one block by a wall. Inside, \"{}\" is {}, and the part under \"{}\" is {}.{cut}",
                rise + 2, 4.min(rise + 1), self.rooms[b].name, self.rooms[a].name, size(&low), self.rooms[b].name, size(&both)
            ));
        };
        f.from = self.rooms[a].name.clone();
        self.stairs.push(f);
    }

    /// Checks that every room can be walked to from outside.
    fn reach(&mut self) {
        if self.rooms.is_empty() {
            return;
        }
        let filled: Vec<FxHashSet<Cell>> = (0..self.floors.len()).map(|l| self.filled(l)).collect();
        let lowest = self.floors.iter().map(|f| f.y).min().unwrap();
        let mut todo: Vec<(usize, Cell)> = vec![];
        for d in self.doors.iter().filter(|d| d.between.iter().any(|b| b.eq_ignore_ascii_case("outside"))) {
            todo.extend(d.ends.iter().flat_map(|e| [(d.level, e.0), (d.level, e.1)]));
        }
        let yards: FxHashSet<usize> = (0..self.rooms.len()).filter(|r| self.rooms[*r].open && self.floors[self.rooms[*r].level].y == lowest).collect();
        for (l, f) in self.floors.iter().enumerate() {
            todo.extend(f.cells.iter().filter(|c| matches!(c.1, Spot::Room(r) if yards.contains(r))).map(|c| (l, *c.0)));
        }
        if todo.is_empty() {
            return self.say("There is no way in. Add a door between a room and \"outside\".".into());
        }
        let mut links: FxHashMap<(usize, Cell), Vec<(usize, Cell)>> = FxHashMap::default();
        let ways = self.doors.iter().flat_map(|d| d.ends.iter().map(|e| ((d.level, e.0), (d.level, e.1))));
        let flights = self.stairs.iter().flat_map(|s| s.foot.iter().zip(&s.head).map(|(f, h)| ((s.lower, *f), (s.upper, *h))));
        for (a, b) in ways.chain(flights) {
            links.entry(a).or_default().push(b);
            links.entry(b).or_default().push(a);
        }
        let mut seen: FxHashSet<(usize, Cell)> = FxHashSet::default();
        while let Some(at) = todo.pop() {
            let (l, c) = at;
            if !matches!(self.floors[l].cells.get(&c), Some(Spot::Room(_))) || filled[l].contains(&c) || !seen.insert(at) {
                continue;
            }
            todo.extend(Dir::HORIZONTAL.map(|d| (l, go(c, d, 1))));
            todo.extend(links.get(&at).into_iter().flatten());
        }
        for r in 0..self.rooms.len() {
            let l = self.rooms[r].level;
            let cells: Vec<Cell> = self.floor_of(r).into_iter().filter(|c| !filled[l].contains(c)).collect();
            let got = cells.iter().filter(|c| seen.contains(&(l, **c))).count();
            let name = self.rooms[r].name.clone();
            if got == 0 && !cells.is_empty() {
                let mut near: Vec<String> = (0..self.rooms.len()).filter(|o| *o != r && self.rooms[*o].level == l && !self.gaps(l, r, Some(*o), None).is_empty()).map(|o| format!("\"{}\"", self.rooms[o].name)).collect();
                near.truncate(4);
                self.say(format!("\"{name}\" cannot be reached. Join it with {}stairs.", if near.is_empty() { String::new() } else { format!("a door to {}, or ", near.join(" or ")) }));
            } else if got < cells.len() {
                self.say(format!("Part of \"{name}\" is cut off by stairs."));
            }
        }
    }

    /// A line for each door and flight, with the positions chosen.
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![];
        for (i, f) in self.floors.iter().enumerate() {
            let rooms: Vec<String> = self
                .rooms
                .iter()
                .filter(|r| r.level == i)
                .map(|r| {
                    let [a, b, c, d] = r.area;
                    let o = if r.open { 1 } else { -1 };
                    format!("{} {}x{}{}", r.name, c - a + o, d - b + o, if r.open { " open" } else { "" })
                })
                .collect();
            out.push(format!("{} (floor y={}, {} clear): {}", f.name, f.y, f.height, rooms.join(", ")));
        }
        for d in &self.doors {
            let c = &d.cells;
            let to = if c.len() > 1 { format!(" to ({}, {})", c[c.len() - 1].0, c[c.len() - 1].1) } else { String::new() };
            out.push(format!("door {} to {}: ({}, {}){to}, y={} up, walking {}", d.between[0], d.between[1], c[0].0, c[0].1, self.floors[d.level].y + 1, d.facing));
        }
        for s in &self.stairs {
            let (a, b) = (&s.steps[0], &s.steps[s.steps.len() - 1]);
            out.push(format!(
                "{:?} stairs {} to {}: first step ({}, {}, {}) heading {}, last ({}, {}, {}), stepping off at ({}, {}); {} blocks left open in the upper floor",
                s.kind, s.from, s.to, a.pos[0], a.pos[1], a.pos[2], a.facing, b.pos[0], b.pos[1], b.pos[2], s.head[0].0, s.head[0].1, s.opening.len()
            ).to_lowercase());
        }
        out
    }

    /// Where the blocks differ from the plan. Empty if nothing has been built yet.
    pub fn compare(&self, reg: &Registry, w: &World) -> Vec<String> {
        let at = |c: Cell, y: i32| w.get(IVec3::new(c.0, y, c.1));
        let holds = |c: Cell, y: i32| reg.info(at(c, y)).blocks_motion;
        let free = |c: Cell, y: i32| {
            let s = at(c, y);
            !reg.info(s).blocks_motion || ["DoorBlock", "FenceGateBlock", "CarpetBlock", "PressurePlateBlock"].iter().any(|k| reg.block(s).is(k))
        };
        let mut out = vec![];
        let filled: Vec<FxHashSet<Cell>> = (0..self.floors.len()).map(|l| self.filled(l)).collect();
        let mut missing = vec![];
        for (i, r) in self.rooms.iter().enumerate().filter(|r| !r.1.open) {
            let y = self.floors[r.level].y;
            let mut cells: Vec<Cell> = self.floor_of(i).into_iter().filter(|c| !filled[r.level].contains(c)).collect();
            cells.sort_unstable_by_key(|c| (c.1, c.0));
            let gone: Vec<Cell> = cells.iter().copied().filter(|c| !holds(*c, y)).collect();
            if gone.len() * 2 > cells.len() {
                missing.push(r.name.as_str());
            } else if !gone.is_empty() {
                out.push(format!("{}: {} of {} floor blocks missing at y={y}, such as ({}, {})", r.name, gone.len(), cells.len(), gone[0].0, gone[0].1));
            }
        }
        if missing.len() == self.rooms.iter().filter(|r| !r.open).count() {
            return vec![];
        }
        if !missing.is_empty() {
            out.push(format!("no floor where the plan has {}", missing.join(", ")));
        }
        let skip = |name: &str| missing.contains(&name);
        for d in self.doors.iter().filter(|d| !d.between.iter().any(|b| skip(b))) {
            let y = self.floors[d.level].y;
            let blocked = d.cells.iter().chain(d.ends.iter().flat_map(|e| [&e.0, &e.1])).flat_map(|c| [(*c, y + 1), (*c, y + 2)]).find(|(c, y)| !free(*c, *y));
            if let Some((c, y)) = blocked {
                out.push(format!("door {} to {} blocked by {} at ({}, {y}, {})", d.between[0], d.between[1], reg.block(at(c, y)).short(), c.0, c.1));
            }
        }
        for s in self.stairs.iter().filter(|s| !skip(&s.from) && !skip(&s.to)) {
            let name = format!("stairs {} to {}", s.from, s.to);
            let ladder = s.kind == Kind::Ladder;
            let absent: Vec<&Step> = s.steps.iter().filter(|t| if ladder { !reg.block(at((t.pos[0], t.pos[2]), t.pos[1])).is("LadderBlock") } else { !holds((t.pos[0], t.pos[2]), t.pos[1]) }).collect();
            if let Some(t) = absent.first() {
                out.push(format!("{name}: {} of {} steps missing, such as ({}, {}, {})", absent.len(), s.steps.len(), t.pos[0], t.pos[1], t.pos[2]));
                continue;
            }
            let head = s.steps.iter().filter(|_| !ladder).flat_map(|t| [(t.pos[0], t.pos[1] + 1, t.pos[2]), (t.pos[0], t.pos[1] + 2, t.pos[2])]);
            let ends = [(&s.foot, self.floors[s.lower].y), (&s.head, self.floors[s.upper].y)].into_iter().flat_map(|(c, y)| c.iter().flat_map(move |c| [(c.0, y + 1, c.1), (c.0, y + 2, c.1)]));
            let steps: FxHashSet<(i32, i32, i32)> = s.steps.iter().map(|t| (t.pos[0], t.pos[1], t.pos[2])).collect();
            if let Some((x, y, z)) = head.chain(ends).find(|p| !steps.contains(p) && !free((p.0, p.2), p.1)) {
                out.push(format!("{name}: {} in the way at ({x}, {y}, {z})", reg.block(at((x, z), y)).short()));
            }
        }
        out
    }

    /// The plan as a Luau value, for the `plan` variable in scripts.
    pub fn luau(&self) -> String {
        let mut v = serde_json::to_value(self).unwrap_or_default();
        let lowest = self.floors.iter().map(|f| f.y).min();
        for (i, f) in self.floors.iter().enumerate() {
            let sort = |s: &Spot| match s {
                Spot::Wall => "walls",
                Spot::Room(r) if self.rooms[*r].open && Some(f.y) == lowest => "ground",
                _ => "inside",
            };
            let list = |kind: &str| {
                let mut c: Vec<Cell> = f.cells.iter().filter(|c| sort(c.1) == kind).map(|c| *c.0).collect();
                c.sort_unstable_by_key(|c| (c.1, c.0));
                serde_json::to_value(c).unwrap_or_default()
            };
            for kind in ["walls", "ground", "inside"] {
                v["floors"][i][kind] = list(kind);
            }
        }
        // Rooms are easier to use by name.
        let mut rooms = serde_json::Map::new();
        for r in &self.rooms {
            let f = &self.floors[r.level];
            let [x1, z1, x2, z2] = r.area;
            rooms.insert(r.name.clone(), serde_json::json!({ "x1": x1, "z1": z1, "x2": x2, "z2": z2, "y": f.y, "top": f.y + f.height, "floor": f.name, "open": r.open }));
        }
        v["rooms"] = rooms.into();
        let mut out = String::from("plan = ");
        literal(&v, &mut out);
        out
    }
}

pub(crate) fn literal(v: &serde_json::Value, out: &mut String) {
    match v {
        serde_json::Value::Null => out.push_str("nil"),
        serde_json::Value::Array(a) => {
            out.push('{');
            a.iter().for_each(|v| {
                literal(v, out);
                out.push(',');
            });
            out.push('}');
        }
        serde_json::Value::Object(m) => {
            out.push('{');
            m.iter().for_each(|(k, v)| {
                out.push_str(&format!("[{}]=", quoted(k)));
                literal(v, out);
                out.push(',');
            });
            out.push('}');
        }
        serde_json::Value::String(s) => out.push_str(&quoted(s)),
        o => out.push_str(&o.to_string()),
    }
}

fn quoted(s: &str) -> String {
    format!("\"{}\"", s.bytes().map(|b| format!("\\{b:03}")).collect::<String>())
}

fn flood(from: impl IntoIterator<Item = Cell>, has: impl Fn(Cell) -> bool) -> FxHashSet<Cell> {
    let mut todo: Vec<Cell> = from.into_iter().collect();
    let mut seen = FxHashSet::default();
    while let Some(c) = todo.pop() {
        if has(c) && seen.insert(c) {
            todo.extend(Dir::HORIZONTAL.map(|d| go(c, d, 1)));
        }
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(json: &str) -> Built {
        serde_json::from_str::<Plan>(json).unwrap().build()
    }

    const HOUSE: &str = r#"{"floors":[
        {"name":"ground","y":0,"rooms":[{"name":"hall","area":[0,0,10,8]},{"name":"kitchen","area":[10,0,16,8]},{"name":"tower","area":[16,0,24,8],"round":true},{"name":"yard","area":[-4,-6,28,14],"open":true}],
         "doors":[{"between":["yard","hall"],"side":"north","width":2},{"between":["hall","kitchen"]},{"between":["kitchen","tower"]}]},
        {"name":"upper","y":5,"rooms":[{"name":"bedroom","area":[0,0,10,8]},{"name":"study","area":[10,0,16,8]},{"name":"lookout","area":[16,0,24,8],"round":true}],"doors":[{"between":["bedroom","study"]}]}],
        "stairs":[{"from":"hall","to":"bedroom"},{"from":"tower","to":"lookout","kind":"spiral"}]}"#;

    #[test]
    fn fills_in_what_is_left_open() {
        let b = plan(HOUSE);
        assert_eq!(b.problems, Vec::<String>::new());
        assert_eq!((b.doors.len(), b.stairs.len()), (4, 2));
        assert_eq!(b.doors[1].cells, [(10, 4)]);
        assert_eq!(b.doors[1].facing, "east");
        let s = &b.stairs[0];
        assert_eq!((s.kind, s.steps.len(), s.opening.len()), (Kind::Straight, 5, 3));
        assert_eq!((s.steps[0].pos[1], s.steps[4].pos[1]), (1, 5));
        // Each step of the spiral is beside the last, and a block higher.
        let s = &b.stairs[1].steps;
        assert!(s.windows(2).all(|p| far((p[0].pos[0], p[0].pos[2]), (p[1].pos[0], p[1].pos[2])) == 1 && p[1].pos[1] == p[0].pos[1] + 1), "{s:?}");
        assert!(b.luau().starts_with("plan = {"));
    }

    #[test]
    fn explains_mistakes() {
        let has = |json: &str, words: &str| {
            let b = plan(json);
            assert!(b.problems.iter().any(|p| p.contains(words)), "{words}: {:?}", b.problems);
        };
        let one = |rooms: &str, doors: &str| format!(r#"{{"floors":[{{"name":"g","y":0,"rooms":[{rooms}],"doors":[{doors}]}}]}}"#);
        let (a, b, c) = (r#"{"name":"a","area":[0,0,6,6]}"#, r#"{"name":"b","area":[6,0,12,6]}"#, r#"{"name":"c","area":[20,0,26,6]}"#);
        has(&one(a, ""), "no way in");
        has(&one(&format!("{a},{b}"), r#"{"between":["a","outside"]}"#), "\"b\" cannot be reached. Join it with a door to \"a\"");
        has(&one(&format!("{a},{c}"), r#"{"between":["a","c"]}"#), "do not touch");
        has(&one(&format!("{a},{b}"), r#"{"between":["a","bee"]}"#), "the rooms are a, b");
        has(&one(&format!("{a},{}", r#"{"name":"d","area":[4,0,12,6]}"#), ""), "overlaps \"a\"");
        has(&one(&format!("{a},{b}"), r#"{"between":["a","b"],"at":[9,3]}"#), "(6, 3) was used");
        has(&HOUSE.replace(r#""y":5"#, r#""y":3"#), "only 2 blocks below");
        has(&HOUSE.replace(r#"{"from":"hall","to":"bedroom"}"#, r#"{"from":"hall","to":"bedroom","start":[8,4],"heading":"east"}"#), "do not fit there");
        has(&HOUSE.replace(r#"{"from":"hall","to":"bedroom"},"#, ""), "\"bedroom\" cannot be reached");
    }

    #[test]
    fn turns_where_a_straight_flight_is_too_long() {
        let small = r#"{"floors":[{"name":"g","y":0,"rooms":[{"name":"a","area":[0,0,7,7]}],"doors":[{"between":["a","outside"],"side":"south"}]},{"name":"u","y":6,"rooms":[{"name":"b","area":[0,0,7,7]}]}],"stairs":[{"from":"b","to":"a"}]}"#;
        let b = plan(small);
        assert_eq!(b.problems, Vec::<String>::new());
        assert_eq!(b.stairs[0].kind, Kind::Turning);
        assert_eq!(plan(&small.replace("7,7", "4,4").replace(r#""to":"a""#, r#""to":"a","kind":"ladder""#)).problems, Vec::<String>::new());
    }
}
