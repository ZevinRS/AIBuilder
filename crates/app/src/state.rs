//! The open project, and the cached scene used to draw it.
use crate::notes::Notes;
use aib_assets::{Assets, setup};
use aib_build::Project;
use aib_core::{IVec3, StateId, World};
use aib_render::{Light, Renderer, Voxels, biome::BiomeColors, mesh::Mesher, special::Special};
use anyhow::{Context, Result};
use glam::Vec3;
use rayon::prelude::*;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Where projects and style notes are kept.
pub fn data_dir() -> Result<PathBuf> {
    std::env::var_os("AIBUILDER_DATA").map(PathBuf::from).or_else(|| Some(PathBuf::from(std::env::var_os("APPDATA")?).join("AIBuilder"))).context("APPDATA is not set")
}

pub struct App {
    pub assets: Assets,
    pub special: Special,
    colors: BiomeColors,
    /// Shared so the viewer can keep drawing while the next scene is prepared.
    pub gpu: Option<Arc<Mutex<Renderer>>>,
    pub project: Option<Project>,
    pub projects: PathBuf,
    pub references: PathBuf,
    /// Asset packs shared by every project.
    pub packs: PathBuf,
    pub notes: Notes,
    /// The world the GPU currently holds.
    scene: Option<World>,
    /// Its light, and the sections holding anything drawn for entities.
    light: Light,
    extras: std::collections::HashSet<IVec3>,
    /// The world shader mode currently holds.
    lit: Option<World>,
    /// Cameras of the last picture, for looking up blocks by pixel.
    pub shots: Vec<crate::view::Shot>,
    pub last_edit: Option<(IVec3, IVec3)>,
    /// Skins of the custom heads ready to draw, by name.
    pub worn: std::collections::BTreeMap<String, Vec<u8>>,
    /// Texture values whose skin could not be downloaded.
    pub no_skin: std::collections::HashSet<String>,
    /// Draw pictures without darkness, while a call that asked for it runs.
    pub fullbright: bool,
    /// Projects already told that their rooms have no plan.
    pub unplanned: std::collections::HashSet<PathBuf>,
    /// The last script sent, and its project, so a fix does not need all of it again.
    pub draft: Option<(PathBuf, String)>,
    /// References looked at, by project, and the projects compared with one.
    pub viewed: Vec<(PathBuf, String)>,
    pub compared: std::collections::HashSet<PathBuf>,
}

impl App {
    pub fn load() -> Result<App> {
        let mut assets = Assets::load(setup::DEFAULT_VERSION)?;
        let mut special = Special::new(&mut assets)?;
        special.plain_banners(&mut assets)?;
        let data = data_dir()?;
        let colors = BiomeColors::load(&mut assets.source)?;
        Ok(App { assets, special, colors, gpu: None, project: None, projects: data.join("projects"), references: data.join("references"), packs: data.join("packs"), notes: Notes::new(&data), scene: None, light: Light::default(), extras: Default::default(), lit: None, shots: vec![], last_edit: None, worn: Default::default(), no_skin: Default::default(), fullbright: false, unplanned: Default::default(), draft: None, viewed: vec![], compared: Default::default() })
    }

    pub fn project(&mut self) -> Result<&mut Project> {
        self.project.as_mut().context("no project is open; use the project tool to create or open one")
    }

    /// Where the open project's own style notes live, beside its save file.
    pub fn project_notes(&self) -> Option<PathBuf> {
        self.project.as_ref().map(|p| p.path.with_extension("md"))
    }

    /// Makes the next picture start over, because something other than the blocks changed.
    pub fn forget_scene(&mut self) {
        self.scene = None;
        self.lit = None;
    }

    /// Makes the GPU hold `world`, redoing work only when it changed.
    pub fn show(&mut self, world: &World) -> Result<()> {
        if let Some(p) = self.project.take() {
            self.wear(&p.heads);
            self.project = Some(p);
        }
        if self.scene.as_ref().is_some_and(|s| s.looks_like(world)) {
            return Ok(());
        }
        self.fetch_skins(world);
        for (_, sec) in world.sections() {
            for (i, data) in &sec.block_entities {
                self.special.prepare(&mut self.assets, sec.get(*i as usize), data)?;
            }
        }
        if self.gpu.is_none() {
            self.gpu = Some(Arc::new(Mutex::new(Renderer::new()?)));
        }
        let t = std::time::Instant::now();
        let tick = |n: &str| if std::env::var_os("AIB_TIME").is_some() { eprintln!("{n}: {:?}", t.elapsed()) };
        // Taken, so a failure below makes the next picture start over.
        let was = self.scene.take().filter(|w| w.same_biomes(world));
        let old = if was.is_some() { std::mem::take(&mut self.light) } else { Light::default() };
        let light = old.update(&self.assets.registry, world, was.as_ref().unwrap_or(&World::default()));
        tick("light");
        let extra = self.special.entities(&mut self.assets, world, &light);
        let a = &self.assets;
        let mesher = Mesher::new(a, &self.special, &self.colors, world);
        // A section looks one block into its neighbours, for shading and for faces they hide.
        let mut keys: std::collections::HashSet<IVec3> = match &was {
            Some(w) => world.changed_sections(w).into_iter().chain(light.changed_sections(&old)).flat_map(|k| aib_core::world::iter_box(k - 1, k + 1)).collect(),
            None => world.sections().map(|(k, _)| k).collect(),
        };
        keys.extend(extra.keys().chain(&self.extras));
        let keys: Vec<IVec3> = keys.into_iter().collect();
        let meshes = keys
            .par_iter()
            .map(|k| {
                let mut m = mesher.section(world, &light, *k);
                mesher.add(&mut m, extra.get(k).map_or(&[], |e| &e[..]));
                (*k, m)
            })
            .collect();
        tick("faces");
        let mut gpu = self.gpu.as_ref().unwrap().lock().unwrap();
        gpu.sync_atlas(&mut self.assets.atlas);
        if was.is_some() { gpu.update_sections(meshes) } else { gpu.set_sections(meshes) }
        drop(gpu);
        tick("upload");
        self.extras = extra.into_keys().collect();
        self.light = light;
        self.scene = Some(world.clone());
        Ok(())
    }

    /// Like `show`, and also prepares shader mode.
    pub fn show_lit(&mut self, world: &World) -> Result<()> {
        self.show(world)?;
        if self.lit.as_ref().is_some_and(|s| s.looks_like(world)) {
            return Ok(());
        }
        let a = &self.assets;
        let mesher = Mesher::new(a, &self.special, &self.colors, world);
        let voxels = Voxels::build(&mesher, world);
        self.gpu.as_ref().unwrap().lock().unwrap().set_voxels(&voxels);
        self.lit = Some(world.clone());
        Ok(())
    }
}

/// Walks along a ray to the first block it meets.
pub fn raycast(world: &World, bounds: (IVec3, IVec3), from: Vec3, dir: Vec3) -> Option<(IVec3, StateId)> {
    let (lo, hi) = (bounds.0.as_vec3(), bounds.1.as_vec3() + 1.0);
    // Jump straight to the edge of the build.
    let inv = dir.recip();
    let (a, b) = ((lo - from) * inv, (hi - from) * inv);
    let (near, far) = (a.min(b).max_element().max(0.0), a.max(b).min_element());
    if near > far {
        return None;
    }
    let start = (from + dir * (near + 1e-4)).clamp(lo, hi - 1e-3);
    let mut p = start.floor().as_ivec3();
    let step = dir.signum().as_ivec3();
    let delta = inv.abs();
    let mut next = Vec3::from_array(std::array::from_fn(|i| if dir[i] == 0.0 { f32::INFINITY } else { ((p[i] + i32::from(step[i] > 0)) as f32 - start[i]) * inv[i] }));
    while p.cmpge(bounds.0).all() && p.cmple(bounds.1).all() {
        let s = world.get(p);
        if s != StateId::AIR {
            return Some((p, s));
        }
        let axis = if next.x <= next.y && next.x <= next.z { 0 } else if next.y <= next.z { 1 } else { 2 };
        p[axis] += step[axis];
        next[axis] += delta[axis];
    }
    None
}
