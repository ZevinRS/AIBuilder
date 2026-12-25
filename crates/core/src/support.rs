//! What each block needs around it to stay in place. The table comes from asking the game about
//! every combination; see `extractor/Support.java`.
use crate::registry::{Dir, StateId};
use serde::Deserialize;
use std::sync::LazyLock;

#[derive(Deserialize)]
struct Raw {
    states: usize,
    /// Runs of block states, as start and length.
    sets: Vec<Vec<u32>>,
    rules: Vec<RawRule>,
}

#[derive(Deserialize)]
struct RawRule {
    needs: bool,
    sides: [i32; 6],
    states: Vec<u32>,
}

struct Rule {
    needs: bool,
    sides: [i32; 6],
}

struct Table {
    /// Rule for each state, or `u16::MAX`.
    of: Vec<u16>,
    sets: Vec<Vec<u64>>,
    rules: Vec<Rule>,
}

static TABLE: LazyLock<Table> = LazyLock::new(|| {
    let raw: Raw = serde_json::from_str(include_str!("../data/support.json")).expect("support.json is valid");
    let each = |runs: &[u32], f: &mut dyn FnMut(usize)| runs.chunks(2).for_each(|r| (r[0]..r[0] + r[1]).for_each(|i| f(i as usize)));
    let mut of = vec![u16::MAX; raw.states];
    raw.rules.iter().enumerate().for_each(|(n, r)| each(&r.states, &mut |i| of[i] = n as u16));
    let sets = raw
        .sets
        .iter()
        .map(|runs| {
            let mut bits = vec![0u64; raw.states.div_ceil(64)];
            each(runs, &mut |i| bits[i / 64] |= 1 << (i % 64));
            bits
        })
        .collect();
    Table { of, sets, rules: raw.rules.into_iter().map(|r| Rule { needs: r.needs, sides: r.sides }).collect() }
});

#[derive(Debug, PartialEq)]
pub enum Trouble {
    /// None of these sides holds it, though any one of them could.
    Unsupported(Vec<Dir>),
    /// It cannot stay with what is on this side.
    Blocked(Dir),
}

/// How many block states the table covers. It only fits a registry of the same size.
pub fn states() -> usize {
    TABLE.of.len()
}

/// Whether a block would break, fall or change when it updates, given its neighbours.
pub fn check(s: StateId, neighbour: impl Fn(Dir) -> StateId) -> Option<Trouble> {
    let t = &*TABLE;
    let rule = t.rules.get(*t.of.get(s.0 as usize)? as usize)?;
    let sides: Vec<Dir> = Dir::ALL.into_iter().filter(|d| rule.sides[*d as usize] >= 0).collect();
    let has = |d: Dir| {
        let n = neighbour(d).0 as usize;
        t.sets[rule.sides[d as usize] as usize][n / 64] >> (n % 64) & 1 == 1
    };
    if rule.needs { (!sides.iter().any(|d| has(*d))).then_some(Trouble::Unsupported(sides)) } else { sides.into_iter().find(|d| has(*d)).map(Trouble::Blocked) }
}
