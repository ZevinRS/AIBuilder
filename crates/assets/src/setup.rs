//! One-time preparation: runs the Java extractor against the installed game.
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::path::PathBuf;
use std::process::Command;

pub const DEFAULT_VERSION: &str = "26.2";
const EXTRACTOR: &str = include_str!("../../../extractor/Extract.java");

pub struct Paths {
    pub version: String,
    pub minecraft: PathBuf,
    pub jar: PathBuf,
    pub cache: PathBuf,
}

impl Paths {
    pub fn new(version: &str) -> Result<Paths> {
        let env = |k: &str| std::env::var_os(k).map(PathBuf::from).with_context(|| format!("{k} is not set"));
        let minecraft = match std::env::var_os("AIBUILDER_MINECRAFT") {
            Some(p) => PathBuf::from(p),
            None => env("APPDATA")?.join(".minecraft"),
        };
        Ok(Paths {
            jar: minecraft.join("versions").join(version).join(format!("{version}.jar")),
            minecraft,
            cache: env("LOCALAPPDATA")?.join("AIBuilder").join(version),
            version: version.to_string(),
        })
    }
    pub fn blocks(&self) -> PathBuf {
        self.cache.join("blocks.json")
    }
    pub fn layers(&self) -> PathBuf {
        self.cache.join("layers.json")
    }
    pub fn check(&self) -> Result<()> {
        if !self.jar.exists() {
            bail!("Minecraft {} is not installed. Run it once from the launcher, then run `aibuilder setup`.", self.version);
        }
        if !self.blocks().exists() || !self.layers().exists() {
            bail!("Game data has not been prepared yet. Run `aibuilder setup`.");
        }
        Ok(())
    }
}

/// Extracts the data that exists only in game code. Needs a JDK new enough for the game version.
pub fn run(version: &str) -> Result<Paths> {
    let paths = Paths::new(version)?;
    let meta = paths.jar.with_extension("json");
    let meta: Value = serde_json::from_slice(&std::fs::read(&meta).with_context(|| format!("Minecraft {version} is not installed ({} is missing)", meta.display()))?)?;
    let mut cp = vec![paths.jar.clone()];
    for lib in meta["libraries"].as_array().context("no libraries listed")? {
        if let Some(p) = lib["downloads"]["artifact"]["path"].as_str() {
            let p = paths.minecraft.join("libraries").join(p);
            if p.exists() {
                cp.push(p);
            }
        }
    }
    let work = paths.cache.join("setup");
    std::fs::create_dir_all(&work)?;
    let src = work.join("Extract.java");
    std::fs::write(&src, EXTRACTOR)?;
    // The class path is too long for a Windows command line, so pass it in a file.
    let cp = std::env::join_paths(&cp)?.into_string().ok().context("class path is not valid text")?.replace('\\', "/");
    let args = work.join("args.txt");
    std::fs::write(&args, format!("-cp \"{cp}\""))?;
    let mut at = std::ffi::OsString::from("@");
    at.push(&args);
    let java = std::env::var_os("JAVA_HOME").map(|h| PathBuf::from(h).join("bin/java")).unwrap_or_else(|| "java".into());
    let out = Command::new(java).arg(at).arg(&src).arg(&paths.cache).current_dir(&work).output().context("starting Java; a JDK is needed for setup")?;
    if !out.status.success() {
        let need = meta["javaVersion"]["majorVersion"].as_u64().unwrap_or(0);
        bail!("the extractor failed (Minecraft {version} needs JDK {need}):\n{}", String::from_utf8_lossy(&out.stderr));
    }
    std::fs::remove_dir_all(&work).ok();
    Ok(paths)
}
