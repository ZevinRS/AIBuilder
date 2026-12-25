//! Biomes, which colour grass, leaves and water.
use crate::versions;
use anyhow::{Result, bail};

pub const PLAINS: &str = "plains";

const NAMES: &str = "badlands bamboo_jungle basalt_deltas beach birch_forest cherry_grove cold_ocean crimson_forest dappled_forest dark_forest deep_cold_ocean deep_dark deep_frozen_ocean deep_lukewarm_ocean deep_ocean desert dripstone_caves end_barrens end_highlands end_midlands eroded_badlands flower_forest forest frozen_ocean frozen_peaks frozen_river grove ice_caves ice_spikes jagged_peaks jungle lukewarm_ocean lush_caves mangrove_swamp meadow mushroom_fields nether_wastes ocean old_growth_birch_forest old_growth_pine_taiga old_growth_spruce_taiga pale_garden plains river savanna savanna_plateau small_end_islands snowy_beach snowy_plains snowy_slopes snowy_taiga soul_sand_valley sparse_jungle stony_peaks stony_shore sulfur_caves sunflower_plains swamp taiga the_end the_void warm_ocean warped_forest windswept_forest windswept_gravelly_hills windswept_hills windswept_savanna wooded_badlands";

/// Biomes newer than 1.18, the release that added them, and the closest one before that.
const NEWER: &[(&str, &str, &str)] = &[
    ("mangrove_swamp", "1.19", "swamp"),
    ("deep_dark", "1.19", "dripstone_caves"),
    ("cherry_grove", "1.20", "meadow"),
    ("pale_garden", "1.21.4", "dark_forest"),
    ("sulfur_caves", "26.2", "dripstone_caves"),
    ("dappled_forest", "26.3", "birch_forest"),
    ("ice_caves", "26.4", "dripstone_caves"),
];

/// What biomes that 1.18 added or renamed were called, or came closest to, before it.
const OLDER: &[(&str, &str)] = &[
    ("meadow", "plains"),
    ("grove", "snowy_taiga"),
    ("snowy_slopes", "snowy_tundra"),
    ("jagged_peaks", "snowy_mountains"),
    ("frozen_peaks", "snowy_mountains"),
    ("stony_peaks", "mountains"),
    ("dripstone_caves", "plains"),
    ("lush_caves", "plains"),
    ("snowy_plains", "snowy_tundra"),
    ("windswept_hills", "mountains"),
    ("windswept_forest", "wooded_mountains"),
    ("windswept_gravelly_hills", "gravelly_mountains"),
    ("windswept_savanna", "shattered_savanna"),
    ("wooded_badlands", "wooded_badlands_plateau"),
    ("sparse_jungle", "jungle_edge"),
    ("stony_shore", "stone_shore"),
    ("old_growth_birch_forest", "tall_birch_forest"),
    ("old_growth_pine_taiga", "giant_tree_taiga"),
    ("old_growth_spruce_taiga", "giant_spruce_taiga"),
];

pub fn names() -> impl Iterator<Item = &'static str> {
    NAMES.split(' ')
}

/// Checks a biome name, with or without `minecraft:`.
pub fn find(name: &str) -> Result<&'static str> {
    let want = name.trim().trim_start_matches("minecraft:").to_lowercase().replace(' ', "_");
    if let Some(n) = names().find(|n| *n == want) {
        return Ok(n);
    }
    let close: Vec<&str> = names().filter(|n| want.split('_').any(|w| w.len() > 2 && n.contains(w))).take(8).collect();
    if close.is_empty() {
        bail!("no biome named \"{name}\". Common ones: plains, forest, birch_forest, taiga, snowy_plains, jungle, savanna, badlands, desert, swamp, meadow, cherry_grove, mushroom_fields")
    }
    bail!("no biome named \"{name}\". Did you mean {}?", close.join(", "))
}

/// The biome to use for this one in an older release.
pub fn name_in(name: &str, version: &str) -> &'static str {
    let mut name = find(name).unwrap_or(PLAINS);
    while let Some((_, _, or)) = NEWER.iter().find(|(n, since, _)| *n == name && !versions::exists(Some(since), version)) {
        name = or;
    }
    if !versions::exists(Some("1.18"), version)
        && let Some((_, old)) = OLDER.iter().find(|(n, _)| *n == name)
    {
        name = old;
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_biomes_and_their_older_names() {
        assert_eq!(find("minecraft:Savanna").unwrap(), "savanna");
        assert!(find("snowy").unwrap_err().to_string().contains("snowy_plains"));
        assert_eq!((name_in("cherry_grove", "1.21.4"), name_in("cherry_grove", "1.19.4"), name_in("cherry_grove", "1.16.5")), ("cherry_grove", "meadow", "plains"));
        for (_, since, or) in NEWER {
            assert!(versions::find(since).is_ok() && find(or).is_ok());
        }
    }
}
