//! Adds AIBuilder to the AI apps on this computer, for the ones the user picks.
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

const NAME: &str = "aibuilder";

enum How {
    /// The app's own command line: what removes an earlier entry, and what adds a new one.
    Command { program: &'static str, remove: &'static [&'static str], add: fn(&str) -> Vec<String> },
    /// A settings file, and the key it lists servers under.
    File(fn() -> Option<PathBuf>, &'static str),
}

struct App {
    id: &'static str,
    name: &'static str,
    how: How,
}

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

fn folder(var: &str, rest: &str) -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os(var)?).join(rest))
}

fn apps() -> Vec<App> {
    vec![
        App { id: "claude-code", name: "Claude Code", how: How::Command { program: "claude", remove: &["mcp", "remove", "--scope", "user", NAME], add: |exe| words(&["mcp", "add", "--scope", "user", NAME, "--", exe, "serve"]) } },
        App { id: "claude-desktop", name: "Claude Desktop", how: How::File(|| folder("APPDATA", "Claude/claude_desktop_config.json"), "mcpServers") },
        App { id: "codex", name: "Codex", how: How::Command { program: "codex", remove: &["mcp", "remove", NAME], add: |exe| words(&["mcp", "add", NAME, "--", exe, "serve"]) } },
        App { id: "gemini", name: "Gemini CLI", how: How::Command { program: "gemini", remove: &["mcp", "remove", "--scope", "user", NAME], add: |exe| words(&["mcp", "add", "--scope", "user", NAME, exe, "serve"]) } },
        App { id: "vscode", name: "VS Code (Copilot)", how: How::File(|| folder("APPDATA", "Code/User/mcp.json"), "servers") },
        App { id: "cursor", name: "Cursor", how: How::File(|| folder("USERPROFILE", ".cursor/mcp.json"), "mcpServers") },
    ]
}

/// Finds a program on the path. Many of these are batch files, which Windows does not look for by itself.
fn program(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).flat_map(|d| ["exe", "cmd"].map(|e| d.join(name).with_extension(e))).find(|p| p.is_file())
}

impl App {
    fn found(&self) -> bool {
        match &self.how {
            How::Command { program: p, .. } => program(p).is_some(),
            How::File(at, _) => at().is_some_and(|f| f.parent().is_some_and(Path::is_dir)),
        }
    }

    fn connect(&self, exe: &str) -> Result<()> {
        match &self.how {
            How::Command { program: p, remove, add } => {
                let path = program(p).with_context(|| format!("{} was not found on this computer", self.name))?;
                // Fails when there is no earlier entry, which is fine.
                Command::new(&path).args(*remove).output()?;
                let out = Command::new(&path).args(add(exe)).output().with_context(|| format!("starting {p}"))?;
                if !out.status.success() {
                    bail!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
                }
                Ok(())
            }
            How::File(at, key) => write(&at().context("its settings folder was not found")?, key, exe),
        }
    }
}

/// Adds the server to a settings file, keeping everything else in it and a copy of how it was.
fn write(file: &Path, key: &str, exe: &str) -> Result<()> {
    let old = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
    };
    let text = old.trim_start_matches('\u{feff}').trim();
    let mut all: Value = if text.is_empty() { json!({}) } else { serde_json::from_str(text).with_context(|| format!("{} could not be read, so it was left alone", file.display()))? };
    let servers = all.as_object_mut().context("its settings file has an unexpected layout")?.entry(key).or_insert_with(|| json!({}));
    servers.as_object_mut().context("its settings file has an unexpected layout")?.insert(NAME.into(), json!({"command": exe, "args": ["serve"]}));
    std::fs::create_dir_all(file.parent().context("no folder")?)?;
    if !old.is_empty() {
        std::fs::write(file.with_extension("json.before-aibuilder"), &old)?;
    }
    let part = file.with_extension("json.part");
    std::fs::write(&part, serde_json::to_string_pretty(&all)?)?;
    std::fs::rename(&part, file)?;
    Ok(())
}

/// Turns an answer such as "1, 3" or "all" into positions in a list.
fn choice(answer: &str, count: usize) -> Result<Vec<usize>> {
    if answer.trim().eq_ignore_ascii_case("all") {
        return Ok((0..count).collect());
    }
    let mut out = vec![];
    for w in answer.split([',', ' ']).map(str::trim).filter(|w| !w.is_empty()) {
        match w.parse::<usize>() {
            Ok(n) if (1..=count).contains(&n) && !out.contains(&(n - 1)) => out.push(n - 1),
            Ok(n) if (1..=count).contains(&n) => {}
            _ => bail!("\"{w}\" is not a number from 1 to {count}"),
        }
    }
    Ok(out)
}

fn ask(found: &[&App]) -> Result<Vec<usize>> {
    println!("Which apps should be able to use AIBuilder?");
    for (i, a) in found.iter().enumerate() {
        println!("  {}. {}", i + 1, a.name);
    }
    loop {
        print!("Numbers such as 1,3, or \"all\". Press Enter for none: ");
        std::io::stdout().flush()?;
        let mut line = String::new();
        if std::io::stdin().lock().read_line(&mut line)? == 0 {
            return Ok(vec![]);
        }
        match choice(&line, found.len()) {
            Ok(c) => return Ok(c),
            Err(e) => println!("{e}"),
        }
    }
}

/// Connects the named apps, or asks which ones when none are named.
pub fn run(names: &[String]) -> Result<()> {
    let exe = std::env::current_exe()?.to_str().context("the program's path is not valid text")?.replace('\\', "/");
    let all = apps();
    let ids = || all.iter().map(|a| a.id).collect::<Vec<_>>().join(", ");
    let picked: Vec<&App> = if names.is_empty() {
        let found: Vec<&App> = all.iter().filter(|a| a.found()).collect();
        if found.is_empty() || !std::io::stdin().is_terminal() {
            println!("To connect an app, run `aibuilder connect` with any of: {}.", ids());
            vec![]
        } else {
            ask(&found)?.into_iter().map(|i| found[i]).collect()
        }
    } else {
        names.iter().map(|n| all.iter().find(|a| a.id == n).with_context(|| format!("unknown app \"{n}\"; use any of: {}", ids()))).collect::<Result<_>>()?
    };
    let mut failed = false;
    for a in &picked {
        match a.connect(&exe) {
            Ok(()) => println!("{}: connected. Restart it, or start a new chat.", a.name),
            Err(e) => {
                failed = true;
                println!("{}: not connected. {}", a.name, format!("{e:#}").trim());
            }
        }
    }
    println!("Any other app that runs local MCP servers works too. Its command is \"{exe}\" with the argument \"serve\".");
    if failed {
        bail!("some apps were not connected");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_pick_apps() {
        assert_eq!(choice("1, 3", 3).unwrap(), [0, 2]);
        assert_eq!(choice(" All\n", 2).unwrap(), [0, 1]);
        assert_eq!(choice("2 2", 2).unwrap(), [1]);
        assert!(choice("\r\n", 3).unwrap().is_empty());
        assert!(choice("4", 3).is_err() && choice("0", 3).is_err() && choice("x", 3).is_err());
    }

    #[test]
    fn settings_files_keep_what_they_had() {
        let dir = std::env::temp_dir().join(format!("aib-connect-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("mcp.json");
        write(&file, "mcpServers", "C:/a b/aibuilder.exe").unwrap();
        let old = r#"{"theme":"dark","mcpServers":{"other":{"command":"x"},"aibuilder":{"command":"old"}}}"#;
        std::fs::write(&file, old).unwrap();
        write(&file, "mcpServers", "C:/a b/aibuilder.exe").unwrap();
        let now: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!((&now["theme"], &now["mcpServers"]["other"]["command"], &now["mcpServers"]["aibuilder"]["command"]), (&json!("dark"), &json!("x"), &json!("C:/a b/aibuilder.exe")));
        assert_eq!(std::fs::read_to_string(dir.join("mcp.json.before-aibuilder")).unwrap(), old);
        // Settings that cannot be read are never replaced.
        std::fs::write(&file, "{ // note\n}").unwrap();
        assert!(write(&file, "mcpServers", "x").is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ // note\n}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
