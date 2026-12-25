//! Which release added each block. The table is made by `tools/versions.py`.
use anyhow::{Result, bail};
use rustc_hash::FxHashMap;
use serde::Deserialize;
use std::sync::LazyLock;

#[derive(Deserialize)]
struct Table {
    /// Releases from oldest to newest, with the number the game stores in files.
    versions: Vec<(String, i32)>,
    /// New name to old name, and the release that changed it.
    renamed: FxHashMap<String, (String, String)>,
    blocks: FxHashMap<String, String>,
    entities: FxHashMap<String, String>,
}

static TABLE: LazyLock<Table> = LazyLock::new(|| serde_json::from_str(include_str!("../data/versions.json")).expect("versions.json is valid"));

fn index(version: &str) -> Option<usize> {
    TABLE.versions.iter().position(|(v, _)| v == version)
}

pub fn latest() -> &'static str {
    &TABLE.versions.last().unwrap().0
}

/// Checks a version the user typed.
pub fn find(text: &str) -> Result<&'static str> {
    let t = text.trim().trim_start_matches(['v', 'V']);
    if t.eq_ignore_ascii_case("latest") {
        return Ok(latest());
    }
    match index(t) {
        Some(i) => Ok(&TABLE.versions[i].0),
        None => bail!("no Minecraft release \"{t}\"; use one from {} to {}, such as 1.21.4", TABLE.versions[0].0, latest()),
    }
}

/// The number Minecraft's files use for a release.
pub fn data_version(version: &str) -> Option<i32> {
    index(version).map(|i| TABLE.versions[i].1)
}

/// The release that added a block, or `None` if it was there by 1.13.
pub fn block_added(name: &str) -> Option<&'static str> {
    TABLE.blocks.get(name).map(String::as_str)
}

pub fn entity_added(name: &str) -> Option<&'static str> {
    TABLE.entities.get(name).map(String::as_str)
}

/// Whether something added in `added` exists in `version`.
pub fn exists(added: Option<&str>, version: &str) -> bool {
    added.is_none_or(|a| index(a) <= index(version))
}

/// What a block was called in `version`.
pub fn name_in<'a>(block: &'a str, version: &str) -> &'a str {
    match TABLE.renamed.get(block) {
        Some((old, since)) if index(version) < index(since) => old,
        _ => block,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_when_blocks_arrived() {
        let has = |b, v| exists(block_added(b), v);
        assert!(has("stone", "1.13") && has("lantern", "1.14") && !has("lantern", "1.13.2"));
        // Compared by release order: 1.9 style text sorting would put 1.21.11 before 1.21.4.
        assert!(has("pale_oak_log", "1.21.11") && !has("pale_oak_log", "1.21.1") && !has("red_wool_slab", "26.2"));
        assert_eq!((name_in("short_grass", "1.20.1"), name_in("short_grass", "1.20.4")), ("grass", "short_grass"));
        assert!(has("short_grass", "1.13") && has("iron_chain", "1.16.5"));
        assert_eq!((find("v1.21.4").unwrap(), find("latest").unwrap()), ("1.21.4", latest()));
        assert!(find("1.99").is_err());
        assert_eq!(data_version("26.2"), Some(4903));
        assert!(!exists(entity_added("cushion"), "26.2"));
    }
}
