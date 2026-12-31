//! Saving schematics where the user can find them.
use crate::state::data_dir;
use aib_build::export::{Exported, Format, default_origin, write};
use aib_build::heads::{Heads, resolve};
use aib_build::level::{self, Options};
use aib_core::{IVec3, Registry, World, versions};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

pub fn folder() -> Result<PathBuf> {
    Ok(data_dir()?.join("exports"))
}

/// Where the viewer saves pictures.
pub fn pictures() -> Result<PathBuf> {
    Ok(data_dir()?.join("pictures"))
}

/// Shows a folder in Explorer, making it first if needed.
pub fn open_folder(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    open(dir.as_os_str())
}

/// Opens a folder or web page with whatever program the user has for it.
#[cfg(windows)]
pub fn open(what: &std::ffi::OsStr) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(window: isize, verb: *const u16, file: *const u16, args: *const u16, dir: *const u16, show: i32) -> isize;
    }
    let path: Vec<u16> = what.encode_wide().chain([0]).collect();
    // Starting explorer.exe as a child fails here: the viewer has dropped the console its handles came from.
    // SAFETY: the path ends with a zero and outlives the call; the other pointers may be null.
    let r = unsafe { ShellExecuteW(0, std::ptr::null(), path.as_ptr(), std::ptr::null(), std::ptr::null(), 1) };
    anyhow::ensure!(r > 32, "Windows error {r} for {}", what.display());
    Ok(())
}

#[cfg(not(windows))]
pub fn open(what: &std::ffi::OsStr) -> Result<()> {
    std::process::Command::new("xdg-open").arg(what).spawn()?;
    Ok(())
}

/// Exports to a new file, never over an old one. Goes in the app's own folder unless another is given.
#[allow(clippy::too_many_arguments)]
pub fn export(reg: &Registry, world: &World, heads: &Heads, name: &str, format: Format, origin: Option<IVec3>, version: Option<&str>, to: Option<&Path>) -> Result<(PathBuf, IVec3, Exported)> {
    let origin = origin.or_else(|| default_origin(world)).context("there is nothing to export")?;
    let (world, missing) = resolve(world, heads);
    let mut e = write(reg, &world, name, format, origin, version)?;
    if !missing.is_empty() {
        e.lost.push(format!("the look of these heads, which are not published yet: {}. They show a default face in the game until they are", missing.join(", ")));
    }
    let dir = to.map_or_else(folder, |p| Ok(p.to_path_buf()))?;
    anyhow::ensure!(dir.is_absolute(), "give the folder's full path");
    std::fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
    // Commands like //schem load take names without spaces.
    let base = name.replace(' ', "_");
    for n in 1.. {
        let path = dir.join(format!("{base}{}.{}", if n == 1 { String::new() } else { format!("_{n}") }, format.extension()));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                std::io::Write::write_all(&mut f, &e.bytes)?;
                return Ok((path, origin, e));
            }
            Err(x) if x.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(x) => return Err(x).with_context(|| format!("saving {}", path.display())),
        }
    }
    unreachable!()
}

/// Exports a new world folder, never into one that exists. Returns the folder and how to open it.
pub fn export_world(reg: &Registry, world: &World, heads: &Heads, name: &str, o: &Options, version: Option<&str>, to: Option<&Path>) -> Result<(PathBuf, String)> {
    if let Some(v) = version.filter(|v| *v != versions::latest()) {
        anyhow::bail!("world folders can only be made for {}, and this project is for {v}. Use a schem or litematic file, or set the project's version to latest first", versions::latest());
    }
    let (world, missing) = resolve(world, heads);
    let dir = to.map_or_else(folder, |p| Ok(p.to_path_buf()))?;
    anyhow::ensure!(dir.is_absolute(), "give the folder's full path");
    anyhow::ensure!(!dir.join("level.dat").exists(), "{} is a world itself. Give the saves folder that holds it, and the build gets a new world of its own", dir.display());
    std::fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
    let (path, title) = (1..).map(|n| if n == 1 { name.to_string() } else { format!("{name} {n}") }).map(|n| (dir.join(&n), n)).find(|(p, _)| !p.exists()).unwrap();
    let w = level::write(reg, &world, &title, &path, o)?;
    let mut s = if to.is_some_and(|p| p.ends_with("saves")) { "It is in your list of worlds now.".to_string() } else { "Move the folder into Minecraft's saves folder, and it shows up in the list of worlds.".into() };
    s += &format!(" Needs {}. You start in creative mode at ({}, {}, {}), at noon with weather and mobs off.", versions::latest(), w.spawn.x, w.spawn.y, w.spawn.z);
    if w.shift == 0 {
        s += " Coordinates are the same as in the project.";
    } else {
        s += &format!("\nMoved {} by {} blocks to fit the world's height.", if w.shift > 0 { "up" } else { "down" }, w.shift.abs());
    }
    if !missing.is_empty() {
        s += &format!("\nThese heads show a default face until they are published: {}.", missing.join(", "));
    }
    Ok((path, s))
}

/// Saves a picture from the viewer under the first free name.
pub fn save_picture(img: &image::RgbaImage, name: &str) -> Result<PathBuf> {
    let dir = pictures()?;
    std::fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
    let base = name.replace(' ', "_");
    let path = (1..).map(|n| dir.join(format!("{base}_{n}.png"))).find(|p| !p.exists()).unwrap();
    img.save(&path).with_context(|| format!("saving {}", path.display()))?;
    Ok(path)
}

/// How many blocks would break when they update.
pub fn breaking(reg: &Registry, world: &World) -> usize {
    aib_build::loose::find(reg, world, None).iter().filter(|l| l.breaks).map(|l| l.places.len()).sum()
}

/// How to paste it, in a line or two.
/// Displays take their look from a game tick, so a frozen game hides them.
pub fn ticking(world: &World) -> &'static str {
    if world.entities().any(|e| e.kind.ends_with("_display")) { "\nDisplay entities stay invisible while the game's ticks are frozen; /tick unfreeze shows them." } else { "" }
}

pub fn how(path: &Path, format: Format, e: &Exported, breaking: usize) -> String {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let mut s = match format {
        Format::Schem | Format::Fawe => format!("Put it in WorldEdit's schematics folder, then use //schem load {name} and //paste -a{}. The -a keeps air from clearing your terrain.", if e.entities > 0 { " -e. The -e brings the entities" } else { "" }),
        Format::Litematic => "Put it in Minecraft's schematics folder and load it with Litematica.".into(),
    };
    if !e.commands.is_empty() {
        s += &format!("\nThen run this once, close enough for the build to be loaded, or its solid displays have no collision:\n{}", e.commands.join("\n"));
    }
    if breaking > 0 {
        s += &format!("\n{breaking} blocks will break when they update. Ask your AI to fix them, or turn off block updates before pasting{}.", if format != Format::Litematic { " with //perf neighbors off" } else { "" });
    }
    if !e.lost.is_empty() {
        s += &format!("\nLeft out: {}.", e.lost.join("; "));
    }
    s
}
