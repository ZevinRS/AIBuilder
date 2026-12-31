//! The user's style preferences: plain text files, one shared by every project and one per project.
//! They are read fresh each time, so edits made in a text editor apply straight away.
use anyhow::{Context, Result, bail};
use std::io::Write;
use std::path::{Path, PathBuf};

pub struct Notes {
    dir: PathBuf,
    /// What the agent has already been shown, so only changes are repeated.
    shown: String,
}

impl Notes {
    pub fn new(dir: &Path) -> Notes {
        Notes { dir: dir.into(), shown: String::new() }
    }

    pub fn general(&self) -> PathBuf {
        self.dir.join("style.md")
    }

    /// All notes that apply, or nothing when there are none.
    pub fn text(&self, project: Option<&Path>) -> String {
        let mut out = String::new();
        let general = read(&self.general());
        if !general.is_empty() {
            out += &format!("Style notes for every project:\n{general}\n");
        }
        let own = project.map(read).unwrap_or_default();
        if !own.is_empty() {
            out += &format!("Style notes for this project (these win over the general ones):\n{own}\n");
        }
        out.trim_end().to_string()
    }

    pub fn show(&mut self, project: Option<&Path>) -> String {
        self.shown = self.text(project);
        self.shown.clone()
    }

    /// The notes again, if they differ from what was last shown.
    pub fn changed(&mut self, project: Option<&Path>) -> Option<String> {
        let now = self.text(project);
        if now == self.shown {
            return None;
        }
        self.shown = now.clone();
        Some(if now.is_empty() { "The style notes were cleared.".into() } else { format!("The style notes changed.\n{now}") })
    }
}

fn read(path: &Path) -> String {
    let bytes = std::fs::read(path).unwrap_or_default();
    String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}').trim().to_string()
}

pub fn add(path: &Path, note: &str) -> Result<()> {
    let note = note.split_whitespace().collect::<Vec<_>>().join(" ");
    let note = note.trim_start_matches("- ");
    if note.is_empty() {
        bail!("text is needed");
    }
    std::fs::create_dir_all(path.parent().context("bad notes path")?)?;
    let old = std::fs::read(path).unwrap_or_default();
    let gap = if old.is_empty() || old.ends_with(b"\n") { "" } else { "\n" };
    // One append, so two sessions adding at once both keep their note.
    std::fs::OpenOptions::new().create(true).append(true).open(path)?.write_all(format!("{gap}- {note}\n").as_bytes())?;
    Ok(())
}

/// Removes the one line containing `find` and returns it.
pub fn remove(path: &Path, find: &str) -> Result<String> {
    let find = find.trim().trim_start_matches("- ").to_lowercase();
    if find.is_empty() {
        bail!("text is needed");
    }
    // Never guess at a file that is not plain text, since it is about to be rewritten.
    let all = match std::fs::read(path) {
        Ok(b) => String::from_utf8(b).context("the notes file is not saved as UTF-8 text")?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).context("reading the notes"),
    };
    let hits: Vec<usize> = all.lines().enumerate().filter(|(_, l)| l.to_lowercase().contains(&find)).map(|(i, _)| i).collect();
    let [hit] = hits[..] else {
        bail!("{}", if hits.is_empty() { "no note contains that text" } else { "several notes contain that text; quote more of the one to remove" });
    };
    let kept: String = all.split_inclusive('\n').enumerate().filter(|(i, _)| *i != hit).map(|(_, l)| l).collect();
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, kept)?;
    std::fs::rename(&tmp, path)?;
    Ok(all.lines().nth(hit).unwrap_or("").trim_start_matches("- ").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_added_shown_and_removed() {
        let dir = std::env::temp_dir().join(format!("aib-notes-{}", std::process::id()));
        let (mut n, own) = (Notes::new(&dir), dir.join("projects/House.md"));
        assert_eq!(n.show(Some(&own)), "");
        // A hand-written file without a final line break keeps its text.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(n.general(), "\u{feff}# Mine\r\nNo diorite").unwrap();
        add(&n.general(), "Deeper  walls\nplease").unwrap();
        add(&own, "Desert theme").unwrap();
        let t = n.changed(Some(&own)).unwrap();
        assert!(t.contains("No diorite\n- Deeper walls please") && t.contains("- Desert theme"), "{t}");
        assert!(n.changed(Some(&own)).is_none());
        assert!(remove(&n.general(), "e").is_err());
        assert_eq!(remove(&n.general(), "deeper walls").unwrap(), "Deeper walls please");
        assert_eq!(std::fs::read_to_string(n.general()).unwrap(), "\u{feff}# Mine\r\nNo diorite\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
