//! Loads Minecraft's own assets and turns block states into renderable quads.
pub mod atlas;
pub mod bake;
pub mod items;
pub mod layers;
pub mod setup;
pub mod shapes;
pub mod skins;
pub mod source;

pub use atlas::{Atlas, Sprite, SpriteId};
pub use bake::{BakedModel, BakedQuad, BlockModels, Layer};
pub use layers::{Layers, Part};
pub use source::Source;

use aib_core::Registry;
use anyhow::Result;
use std::sync::Arc;

/// Everything needed to render, for one Minecraft version.
pub struct Assets {
    pub registry: Arc<Registry>,
    pub source: Source,
    pub atlas: Atlas,
    pub models: BlockModels,
    pub layers: Layers,
}

impl Assets {
    /// Loads a version, preparing it first if needed.
    pub fn load(version: &str) -> Result<Assets> {
        let mut paths = setup::Paths::new(version)?;
        if !paths.ready() {
            eprintln!("Downloading and preparing Minecraft {version}. This happens once and takes about a minute.");
            paths = setup::run(version)?;
        }
        let (registry, layers) = rayon::join(|| Registry::load(&paths.blocks()), || Layers::load(&paths.layers()));
        let (registry, layers) = (registry?, layers?);
        let mut source = Source::open(&paths.jar)?;
        let mut atlas = Atlas::new();
        let models = BlockModels::bake(&registry, &mut source, &mut atlas)?;
        Ok(Assets { registry: Arc::new(registry), source, atlas, models, layers })
    }
}
