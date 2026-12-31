//! AIBuilder: a Minecraft building app that AI agents drive over MCP.
mod blueprint;
mod catalog;
mod checks;
mod connect;
mod files;
mod heads;
mod inside;
mod map_view;
mod notes;
mod prompts;
mod modeling;
mod packs;
mod plain;
mod props;
mod references;
mod routes;
mod state;
mod tools;
mod update;
mod view;
mod viewer;
mod walk;
mod ways;

use anyhow::{Result, bail};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => viewer::run(None, None),
        Some("view") => {
            let shot = args.iter().position(|a| a == "--screenshot").map(|i| args.get(i + 1).cloned().unwrap_or("viewer.png".into()).into());
            viewer::run(args.get(1).filter(|a| !a.starts_with("--")).cloned(), shot)
        }
        Some("serve") => tokio::runtime::Runtime::new()?.block_on(tools::serve()),
        Some("setup") => {
            let version = args.get(1).map_or(aib_assets::setup::DEFAULT_VERSION, String::as_str);
            eprintln!("Preparing Minecraft {version}. This takes about a minute.");
            let paths = aib_assets::setup::run(version)?;
            eprintln!("Ready. Game data is in {}\n", paths.cache.display());
            connect::run(&[])
        }
        Some("connect") => connect::run(&args[1..]),
        Some(o) => bail!("unknown command \"{o}\"; use `aibuilder view`, `aibuilder setup`, `aibuilder connect` or `aibuilder serve`"),
    }
}
