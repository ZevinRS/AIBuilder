//! The user's library of example pictures: image files in one folder, each with a text file of the
//! same name holding its tags and a note on what makes it work. Read fresh each time.
use anyhow::{Context, Result, bail};
use image::{DynamicImage, ImageFormat};
use std::path::{Path, PathBuf};

pub struct Reference {
    pub name: String,
    pub path: PathBuf,
    pub tags: String,
    pub notes: String,
}

pub fn list(dir: &Path) -> Vec<Reference> {
    let mut all: Vec<Reference> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| ImageFormat::from_path(p).is_ok_and(|f| f.reading_enabled()))
        .filter_map(|path| {
            let text = std::fs::read(path.with_extension("md")).unwrap_or_default();
            let text = String::from_utf8_lossy(&text).trim_start_matches('\u{feff}').replace("\r\n", "\n");
            let (first, rest) = text.split_once('\n').unwrap_or((&text, ""));
            let (tags, notes) = match first.trim().strip_prefix("tags:") {
                Some(t) => (t.trim(), rest.trim()),
                None => ("", text.trim()),
            };
            Some(Reference { name: path.file_stem()?.to_str()?.into(), tags: tags.into(), notes: notes.into(), path: path.clone() })
        })
        .collect();
    all.sort_by(|a, b| a.name.cmp(&b.name));
    all
}

fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 2 && !["the", "and", "with", "for", "from"].contains(w))
        .map(|w| if w.len() > 3 { w.strip_suffix('s').unwrap_or(w) } else { w }.to_string())
        .collect()
}

/// The best matches first. Rarer words count for more, tags count for more than notes, and the first
/// tags count most because they name the main subject.
pub fn search(all: Vec<Reference>, query: &str) -> Vec<Reference> {
    let strength: Vec<Vec<f32>> = {
        let index: Vec<_> = all.iter().map(|r| (r.tags.split(',').map(words).collect::<Vec<_>>(), words(&r.name), words(&r.notes))).collect();
        words(query)
            .iter()
            .map(|q| {
                let hits: Vec<f32> = index
                    .iter()
                    .map(|(tags, name, notes)| match tags.iter().position(|t| t.contains(q)) {
                        Some(i) => 3.0 + 2.0 / (1 + i) as f32,
                        None if name.contains(q) => 3.0,
                        None if notes.contains(q) => 1.0,
                        None => 0.0,
                    })
                    .collect();
                let found = hits.iter().filter(|h| **h > 0.0).count().max(1);
                let weight = (1.0 + all.len() as f32 / found as f32).ln();
                hits.into_iter().map(|h| h * weight).collect()
            })
            .collect()
    };
    let mut scored: Vec<(f32, Reference)> = all.into_iter().enumerate().map(|(i, r)| (strength.iter().map(|s| s[i]).sum(), r)).collect();
    scored.retain(|(s, _)| *s > 0.0);
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.into_iter().map(|(_, r)| r).collect()
}

pub fn open(path: &Path) -> Result<DynamicImage> {
    // The contents decide the format, since saved web images often have the wrong extension.
    image::ImageReader::open(path)?.with_guessed_format()?.decode().with_context(|| format!("{} is not a picture that can be read", path.display()))
}

/// Shrinks a picture to fit and packs it small enough to send several at once.
pub fn jpeg(img: &DynamicImage, max: u32) -> Result<Vec<u8>> {
    let img = if img.width().max(img.height()) > max { img.resize(max, max, image::imageops::FilterType::Triangle) } else { img.clone() };
    let mut out = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85).encode_image(&img.to_rgb8())?;
    Ok(out)
}

/// Copies a picture into the library and returns the name it was given.
pub fn add(dir: &Path, from: &Path, name: &str, tags: &str, notes: &str) -> Result<String> {
    let name = name.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join("-");
    if name.is_empty() {
        bail!("name is needed");
    }
    if list(dir).iter().any(|r| r.name == name) || dir.join(&name).with_extension("md").exists() {
        bail!("a reference named \"{name}\" already exists; pick another name");
    }
    check(tags, notes)?;
    let bytes = std::fs::read(from).with_context(|| format!("reading {}", from.display()))?;
    let format = image::guess_format(&bytes).ok().filter(|f| f.reading_enabled()).context("that file is not a PNG, JPEG or WebP picture")?;
    image::load_from_memory_with_format(&bytes, format).context("that picture is damaged")?;
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(&name).with_extension(format.extensions_str()[0]), bytes)?;
    write_notes(&dir.join(&name).with_extension("md"), tags, notes)?;
    Ok(name)
}

/// Describes a picture that has no notes yet. Existing notes may be the user's own, so they stay.
pub fn describe(r: &Reference, tags: &str, notes: &str) -> Result<()> {
    if !r.tags.is_empty() || !r.notes.is_empty() {
        bail!("\"{}\" already has notes; edit {} to change them", r.name, r.path.with_extension("md").display());
    }
    write_notes(&r.path.with_extension("md"), tags, notes)
}

fn check(tags: &str, notes: &str) -> Result<()> {
    if tags.trim().is_empty() || notes.trim().is_empty() {
        bail!("tags and notes are needed");
    }
    Ok(())
}

fn write_notes(path: &Path, tags: &str, notes: &str) -> Result<()> {
    check(tags, notes)?;
    let tags = tags.split_whitespace().collect::<Vec<_>>().join(" ");
    Ok(std::fs::write(path, format!("tags: {tags}\n\n{}\n", notes.trim()))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_is_searched_and_extended() {
        let dir = std::env::temp_dir().join(format!("aib-refs-{}", std::process::id()));
        let lib = dir.join("references");
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("in.png");
        DynamicImage::new_rgb8(3000, 1000).save(&src).unwrap();
        assert!(add(&lib, &src, "No notes", "a", " ").is_err());
        assert!(list(&lib).is_empty());
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::copy(&src, lib.join("no-notes.png")).unwrap();
        describe(&list(&lib)[0], "stall, medieval", "A plain stall.").unwrap();
        assert!(describe(&list(&lib)[0], "x", "y").is_err());
        assert_eq!(add(&lib, &src, "../Oak Tree!", "tree, medieval", "Tufts. Stands by a stall.").unwrap(), "oak-tree");
        assert!(add(&lib, &src, "oak tree", "a", "b").is_err());
        let find = |q: &str| search(list(&lib), q).into_iter().map(|r| r.name).collect::<Vec<_>>();
        assert_eq!(find("market stalls"), ["no-notes", "oak-tree"]);
        assert_eq!(find("medieval trees"), ["oak-tree", "no-notes"]);
        assert!(find("spaceship").is_empty());
        std::fs::copy(&src, lib.join("a-valley.png")).unwrap();
        std::fs::write(lib.join("a-valley.md"), "tags: valley, castle, tree\n\nA valley.").unwrap();
        assert_eq!(find("tree"), ["oak-tree", "a-valley"], "the main subject wins over a passing mention");
        std::fs::write(dir.join("bad.png"), "text").unwrap();
        assert!(add(&lib, &dir.join("bad.png"), "bad", "a", "b").is_err());
        let small = image::load_from_memory(&jpeg(&open(&src).unwrap(), 1400).unwrap()).unwrap();
        assert_eq!(small.width(), 1400);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
