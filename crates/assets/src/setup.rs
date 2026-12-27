//! One-time preparation: downloads the game from Mojang and runs the Java extractor against it.
use anyhow::{Context, Result, bail};
use rayon::prelude::*;
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The extractor and renderer follow this version's code. Older versions are handled by limiting
/// which blocks a project may use.
pub const DEFAULT_VERSION: &str = "26.4.1";
const MANIFEST: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const EXTRACTOR: &str = include_str!("../../../extractor/Extract.java");

pub struct Paths {
    pub version: String,
    pub jar: PathBuf,
    pub cache: PathBuf,
}

/// Where downloaded game files are kept.
pub fn root() -> Result<PathBuf> {
    Ok(std::env::var_os("LOCALAPPDATA").map(PathBuf::from).context("LOCALAPPDATA is not set")?.join("AIBuilder"))
}

impl Paths {
    pub fn new(version: &str) -> Result<Paths> {
        let cache = root()?.join(version);
        Ok(Paths { jar: cache.join("client.jar"), cache, version: version.to_string() })
    }
    pub fn blocks(&self) -> PathBuf {
        self.cache.join("blocks.json")
    }
    pub fn layers(&self) -> PathBuf {
        self.cache.join("layers.json")
    }
    pub fn ready(&self) -> bool {
        self.jar.exists() && self.blocks().exists() && self.layers().exists()
    }
}

/// Downloads something, trying a few times.
pub fn get(url: &str) -> Result<Vec<u8>> {
    // Windows' own TLS, so nothing extra has to be compiled.
    let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
    let agent = ureq::Agent::config_builder().tls_config(tls).timeout_global(Some(std::time::Duration::from_secs(300))).build().new_agent();
    let mut last = None;
    for _ in 0..3 {
        let r = agent.get(url).call().map_err(anyhow::Error::from).and_then(|mut r| {
            let mut out = vec![];
            r.body_mut().as_reader().read_to_end(&mut out)?;
            Ok(out)
        });
        match r {
            Ok(b) => return Ok(b),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap()).with_context(|| format!("downloading {url}"))
}

/// Downloads one file listed by Mojang, unless it is already there.
fn fetch(item: &Value, to: &Path) -> Result<()> {
    let (url, sha) = (item["url"].as_str().context("no download address")?, item["sha1"].as_str().context("no checksum")?);
    if to.exists() {
        return Ok(());
    }
    let bytes = get(url)?;
    if sha1_smol::Sha1::from(&bytes).digest().to_string() != sha {
        bail!("{url} arrived damaged; try again");
    }
    std::fs::create_dir_all(to.parent().unwrap())?;
    // Another copy of the app may be doing the same.
    let part = to.with_extension(format!("part{}", std::process::id()));
    std::fs::write(&part, bytes)?;
    std::fs::rename(&part, to)?;
    Ok(())
}

fn allowed(lib: &Value) -> bool {
    let Some(rules) = lib["rules"].as_array() else { return true };
    let here = rules.iter().filter(|r| r["os"]["name"].as_str().is_none_or(|n| n == "windows"));
    here.last().is_some_and(|r| r["action"] == "allow")
}

/// Downloads the game and its libraries, returning its class path and the Java version it needs.
pub fn download(paths: &Paths, libraries: &Path) -> Result<(Vec<PathBuf>, u64)> {
    let list: Value = serde_json::from_slice(&get(MANIFEST)?)?;
    let entry = list["versions"].as_array().and_then(|l| l.iter().find(|v| v["id"] == *paths.version)).with_context(|| format!("Mojang lists no version {}", paths.version))?;
    let meta: Value = serde_json::from_slice(&get(entry["url"].as_str().context("no version details")?)?)?;
    let mut files = vec![(meta["downloads"]["client"].clone(), paths.jar.clone())];
    for lib in meta["libraries"].as_array().context("no libraries listed")?.iter().filter(|l| allowed(l)) {
        let item = &lib["downloads"]["artifact"];
        if let Some(p) = item["path"].as_str() {
            // Flat names, so a listed path cannot lead outside the folder.
            files.push((item.clone(), libraries.join(p.replace(['/', '\\', ':'], "_"))));
        }
    }
    files.par_iter().try_for_each(|(item, to)| fetch(item, to))?;
    Ok((files.into_iter().map(|(_, p)| p).collect(), meta["javaVersion"]["majorVersion"].as_u64().unwrap_or(0)))
}

/// Runs a single-file Java program with the game on its class path.
pub fn java(work: &Path, class_path: &[PathBuf], source: &Path, arg: &Path) -> Result<()> {
    // The class path is too long for a Windows command line, so pass it in a file.
    let cp = std::env::join_paths(class_path)?.into_string().ok().context("class path is not valid text")?.replace('\\', "/");
    let args = work.join("args.txt");
    std::fs::write(&args, format!("-cp \"{cp}\""))?;
    let mut at = std::ffi::OsString::from("@");
    at.push(&args);
    let java = std::env::var_os("JAVA_HOME").map(|h| PathBuf::from(h).join("bin/java")).unwrap_or_else(|| "java".into());
    let out = Command::new(java).arg(at).arg(source).arg(arg).current_dir(work).output().context("starting Java; a JDK is needed for setup")?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr));
    }
    Ok(())
}

/// Extracts the data that exists only in game code. Needs a JDK new enough for the game version.
pub fn run(version: &str) -> Result<Paths> {
    let paths = Paths::new(version)?;
    let work = paths.cache.join(format!("setup{}", std::process::id()));
    let out = work.join("out");
    std::fs::create_dir_all(&out)?;
    let result = (|| {
        let (cp, need) = download(&paths, &work.join("libraries"))?;
        let src = work.join("Extract.java");
        std::fs::write(&src, EXTRACTOR)?;
        java(&work, &cp, &src, &out).with_context(|| format!("reading Minecraft {version} failed (it needs JDK {need} or newer)"))?;
        // Move finished files into place, so an interrupted setup is never mistaken for a done one.
        for (from, to) in [("layers.json", paths.layers()), ("blocks.json", paths.blocks())] {
            std::fs::rename(out.join(from), to)?;
        }
        Ok(())
    })();
    std::fs::remove_dir_all(&work).ok();
    result.map(|()| paths)
}
