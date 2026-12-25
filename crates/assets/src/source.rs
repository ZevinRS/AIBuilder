//! Reads files out of the game jar.
use anyhow::{Context, Result};
use image::RgbaImage;
use serde_json::Value;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;
use zip::ZipArchive;

pub struct Source {
    zip: ZipArchive<BufReader<File>>,
}

/// Splits `minecraft:block/stone` into namespace and path, defaulting the namespace.
pub fn split_id(id: &str) -> (&str, &str) {
    id.split_once(':').unwrap_or(("minecraft", id))
}

impl Source {
    pub fn open(jar: &Path) -> Result<Source> {
        let f = File::open(jar).with_context(|| format!("opening {}", jar.display()))?;
        Ok(Source { zip: ZipArchive::new(BufReader::new(f)).with_context(|| format!("reading {}", jar.display()))? })
    }

    pub fn read(&mut self, path: &str) -> Result<Vec<u8>> {
        let mut f = self.zip.by_name(path).with_context(|| format!("{path} is not in the game jar"))?;
        let mut buf = Vec::with_capacity(f.size() as usize);
        f.read_to_end(&mut buf)?;
        Ok(buf)
    }

    pub fn has(&self, path: &str) -> bool {
        self.zip.index_for_name(path).is_some()
    }

    pub fn json(&mut self, path: &str) -> Result<Value> {
        serde_json::from_slice(&self.read(path)?).with_context(|| format!("parsing {path}"))
    }

    /// File paths starting with `prefix`, sorted.
    pub fn list(&self, prefix: &str) -> Vec<String> {
        let mut v: Vec<String> = self.zip.file_names().filter_map(|n| n.ok()).filter(|n| n.starts_with(prefix) && !n.ends_with('/')).map(String::from).collect();
        v.sort();
        v
    }

    /// Loads `textures/<path>.png`. Animated textures return their first frame.
    pub fn texture(&mut self, id: &str) -> Result<RgbaImage> {
        let (ns, path) = split_id(id);
        let file = format!("assets/{ns}/textures/{path}.png");
        let img = image::load_from_memory(&self.read(&file)?).with_context(|| format!("decoding {file}"))?.to_rgba8();
        let meta = format!("{file}.mcmeta");
        if !self.has(&meta) {
            return Ok(img);
        }
        let meta = self.json(&meta)?;
        let Some(anim) = meta.get("animation") else { return Ok(img) };
        let size = |k: &str| anim.get(k).and_then(Value::as_u64).map(|v| v as u32);
        let side = img.width().min(img.height());
        let (w, h) = match (size("width"), size("height")) {
            (None, None) => (side, side),
            (w, h) => (w.unwrap_or(img.width()), h.unwrap_or(img.height())),
        };
        let first = anim.get("frames").and_then(|f| f.get(0)).and_then(|f| f.as_u64().or_else(|| f.get("index")?.as_u64())).unwrap_or(0) as u32;
        let per_row = (img.width() / w).max(1);
        Ok(image::imageops::crop_imm(&img, first % per_row * w, first / per_row * h, w, h).to_image())
    }
}
