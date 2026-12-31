//! The wording and ready-made parts agents are given. They are read from the `prompts` folder when the program sits inside
//! the repository, so they can be tuned without rebuilding; elsewhere the built-in copy is used.
use std::path::Path;

pub fn instructions() -> String {
    load("instructions.md")
}

pub fn guide() -> String {
    load("guide.md")
}

/// Ready-made parts for build scripts.
pub fn kit() -> String {
    load("kit.luau")
}

/// The copy this version came with.
pub fn built_in(name: &str) -> Option<&'static str> {
    Some(match name {
        "instructions.md" => include_str!("../../../prompts/instructions.md"),
        "guide.md" => include_str!("../../../prompts/guide.md"),
        "kit.luau" => include_str!("../../../prompts/kit.luau"),
        _ => return None,
    })
}

fn load(name: &str) -> String {
    std::env::current_exe().ok().and_then(|exe| find(&exe, name)).unwrap_or_else(|| built_in(name).unwrap_or_default().trim().to_string())
}

/// The named file from the nearest `prompts` folder above the program, unless it is empty or unreadable.
fn find(exe: &Path, name: &str) -> Option<String> {
    let path = exe.ancestors().skip(1).map(|d| d.join("prompts").join(name)).find(|p| p.is_file())?;
    match std::fs::read_to_string(&path) {
        Ok(t) => Some(t.trim_start_matches('\u{feff}').trim().to_string()).filter(|t| !t.is_empty()),
        Err(e) => {
            eprintln!("using the built-in {name}: {}: {e}", path.display());
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_apply_without_a_rebuild() {
        let dir = std::env::temp_dir().join(format!("aib-prompts-{}", std::process::id()));
        let exe = dir.join("target/release/aibuilder.exe");
        std::fs::create_dir_all(dir.join("prompts")).unwrap();
        let file = dir.join("prompts/guide.md");
        std::fs::write(&file, "\u{feff}first\r\n").unwrap();
        assert_eq!(find(&exe, "guide.md").as_deref(), Some("first"));
        std::fs::write(&file, "second").unwrap();
        assert_eq!(find(&exe, "guide.md").as_deref(), Some("second"));
        std::fs::write(&file, " \n").unwrap();
        assert_eq!(find(&exe, "guide.md"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
