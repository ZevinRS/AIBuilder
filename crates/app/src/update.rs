//! Tells the user about new releases, and installs them when asked.
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

const LATEST: &str = "https://api.github.com/repos/ZevinRS/AIBuilder/releases/latest";
const DOWNLOADS: &str = "https://github.com/ZevinRS/AIBuilder/releases/download/";
const SKIPPED: &str = "skipped-update.txt";
/// What the replaced program is renamed to, since Windows cannot delete one that is running.
const OLD: &str = "aibuilder.old-";

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    /// The page that says what is new.
    pub page: String,
    download: String,
    sha256: String,
}

fn numbers(version: &str) -> Option<[u64; 3]> {
    let mut parts = version.trim().trim_start_matches('v').split('.').map(|n| n.parse().ok());
    let v = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(v)
}

/// Where to look. Development builds can be pointed at a test server.
fn source() -> (String, String) {
    #[cfg(debug_assertions)]
    if let Ok(url) = std::env::var("AIBUILDER_UPDATE_URL") {
        return (format!("{url}/latest"), url);
    }
    (LATEST.into(), DOWNLOADS.into())
}

/// The newest release, if it is newer than this program and the user has not skipped it.
pub fn check(data: &Path) -> Result<Option<Release>> {
    let (latest, downloads) = source();
    let found = newer(&serde_json::from_slice(&aib_assets::setup::get(&latest)?)?, env!("CARGO_PKG_VERSION"), &downloads)?;
    let skipped = std::fs::read_to_string(data.join(SKIPPED)).unwrap_or_default();
    Ok(found.filter(|r| r.version != skipped.trim()))
}

pub fn skip(data: &Path, r: &Release) -> Result<()> {
    std::fs::create_dir_all(data)?;
    Ok(std::fs::write(data.join(SKIPPED), &r.version)?)
}

fn newer(v: &Value, current: &str, downloads: &str) -> Result<Option<Release>> {
    let tag = v["tag_name"].as_str().context("the release has no version")?;
    if numbers(tag).context("the release has an unknown version")? <= numbers(current).context("unknown version")? {
        return Ok(None);
    }
    let assets = v["assets"].as_array().context("the release has no files")?;
    let zip = assets.iter().find(|a| a["name"].as_str().is_some_and(|n| n.ends_with("-windows-x64.zip"))).context("the release has no Windows download")?;
    let text = |v: &Value| v.as_str().map(String::from);
    let download = text(&zip["browser_download_url"]).context("the download has no address")?;
    ensure!(download.starts_with(downloads), "the download is somewhere unexpected: {download}");
    let sha256 = zip["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).context("the download has no checksum")?.to_lowercase();
    Ok(Some(Release { version: tag.trim_start_matches('v').into(), page: text(&v["html_url"]).unwrap_or_default(), download, sha256 }))
}

/// The folder an update can be installed in. A program built from source is updated by building it again.
pub fn folder() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let built = exe.ancestors().any(|d| d.join("Cargo.toml").is_file());
    (cfg!(windows) && !built).then(|| exe.parent().map(Path::to_path_buf))?
}

/// Downloads and installs a release. Returns the prompt files that were left alone because the user edited them.
pub fn install(r: &Release, dir: &Path) -> Result<Vec<String>> {
    let zip = aib_assets::setup::get(&r.download)?;
    let sum: String = Sha256::digest(&zip).iter().map(|b| format!("{b:02x}")).collect();
    ensure!(sum == r.sha256, "the download is damaged; try again");
    unpack(&zip, dir, crate::prompts::built_in)
}

fn unpack(zip: &[u8], dir: &Path, shipped: fn(&str) -> Option<&'static str>) -> Result<Vec<String>> {
    // Everything is read before anything is changed.
    let mut zip = zip::ZipArchive::new(Cursor::new(zip))?;
    let (mut program, mut files) = (None, vec![]);
    for i in 0..zip.len() {
        let mut f = zip.by_index(i)?;
        if f.is_dir() {
            continue;
        }
        // Inside the zip, everything is in one folder named after the version.
        let path: PathBuf = f.enclosed_name().context("the download has a file with a bad name")?.components().skip(1).collect();
        let mut bytes = vec![];
        f.read_to_end(&mut bytes)?;
        if path == Path::new("aibuilder.exe") { program = Some(bytes) } else { files.push((path, bytes)) }
    }
    let program = program.filter(|p| p.starts_with(b"MZ")).context("the download has no program in it")?;

    let (exe, new) = (dir.join("aibuilder.exe"), dir.join("aibuilder.new.exe"));
    std::fs::write(&new, program).with_context(|| format!("writing to {}", dir.display()))?;
    let old = (1..).map(|n| dir.join(format!("{OLD}{n}.exe"))).find(|p| !p.exists()).unwrap();
    std::fs::rename(&exe, &old).context("replacing the program")?;
    if let Err(e) = std::fs::rename(&new, &exe) {
        std::fs::rename(&old, &exe).context("putting the old program back")?;
        bail!("replacing the program: {e}");
    }

    let same = |a: &str, b: &str| a.trim_start_matches('\u{feff}').replace('\r', "").trim() == b.replace('\r', "").trim();
    let mut kept = vec![];
    for (path, bytes) in files {
        let mut to = dir.join(&path);
        if path.starts_with("prompts") && let (Ok(mine), Some(name)) = (std::fs::read_to_string(&to), path.file_name().and_then(|n| n.to_str())) {
            let untouched = shipped(name).is_some_and(|s| same(&mine, s)) || std::str::from_utf8(&bytes).is_ok_and(|s| same(&mine, s));
            if !untouched {
                kept.push(name.to_string());
                to.set_file_name(format!("new-{name}"));
            }
        }
        if let Some(p) = to.parent() {
            std::fs::create_dir_all(p)?;
        }
        std::fs::write(&to, bytes).with_context(|| format!("writing {}", to.display()))?;
    }
    Ok(kept)
}

/// Removes programs that earlier updates replaced. One that an AI app still runs stays until later.
pub fn clean() {
    let Some(files) = folder().and_then(|d| std::fs::read_dir(d).ok()) else { return };
    for f in files.flatten().filter(|f| f.file_name().to_str().is_some_and(|n| n.starts_with(OLD) && n.ends_with(".exe"))) {
        _ = std::fs::remove_file(f.path());
    }
}

/// Opens the new program on the same build. The caller closes this one.
pub fn restart(dir: &Path, project: Option<&str>) -> Result<()> {
    use std::process::Stdio;
    std::process::Command::new(dir.join("aibuilder.exe")).arg("view").args(project).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    fn release(tag: &str, url: &str) -> Value {
        json!({"tag_name": tag, "html_url": "page", "assets": [
            {"name": "notes.txt"},
            {"name": "AIBuilder-9.0.0-windows-x64.zip", "browser_download_url": url, "digest": "sha256:AB"}]})
    }

    #[test]
    fn only_newer_releases_count() {
        let url = format!("{DOWNLOADS}v1/a.zip");
        let found = |tag, now| newer(&release(tag, &url), now, DOWNLOADS).unwrap().map(|r| r.version);
        assert_eq!(found("v0.10.0", "0.9.9").as_deref(), Some("0.10.0"));
        assert_eq!(found("v0.9.9", "0.9.9"), None);
        assert_eq!(found("v0.1.0", "0.2.0"), None);
        assert!(newer(&release("v2.0.0", "https://example.com/a.zip"), "0.1.0", DOWNLOADS).is_err());
        assert!(newer(&release("nightly", &url), "0.1.0", DOWNLOADS).is_err());
        let mut unsigned = release("v2.0.0", &url);
        unsigned["assets"][1]["digest"] = Value::Null;
        assert!(newer(&unsigned, "0.1.0", DOWNLOADS).is_err());
    }

    #[test]
    fn updates_keep_edited_prompts() {
        let dir = std::env::temp_dir().join(format!("aib-update-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("prompts")).unwrap();
        let read = |n: &str| std::fs::read_to_string(dir.join(n)).unwrap();
        for (n, t) in [("aibuilder.exe", "MZ old"), ("prompts/guide.md", "shipped\r\n"), ("prompts/kit.luau", "edited")] {
            std::fs::write(dir.join(n), t).unwrap();
        }
        let pack = |files: &[(&str, &str)]| {
            let mut z = zip::ZipWriter::new(Cursor::new(vec![]));
            for (n, t) in files {
                z.start_file(format!("AIBuilder-9/{n}"), zip::write::SimpleFileOptions::default()).unwrap();
                z.write_all(t.as_bytes()).unwrap();
            }
            z.finish().unwrap().into_inner()
        };
        assert!(unpack(&pack(&[("LICENSE.txt", "x")]), &dir, |_| None).is_err());
        assert_eq!(read("aibuilder.exe"), "MZ old");
        let new = pack(&[("prompts/guide.md", "better"), ("prompts/kit.luau", "new parts"), ("aibuilder.exe", "MZ new"), ("LICENSE.txt", "MIT")]);
        assert_eq!(unpack(&new, &dir, |_| Some("shipped")).unwrap(), ["kit.luau"]);
        assert_eq!(read("aibuilder.exe"), "MZ new");
        assert_eq!(read("aibuilder.old-1.exe"), "MZ old");
        assert_eq!(read("prompts/guide.md"), "better");
        assert_eq!((read("prompts/kit.luau"), read("prompts/new-kit.luau")), ("edited".into(), "new parts".into()));
        assert_eq!(read("LICENSE.txt"), "MIT");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
