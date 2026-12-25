//! The pack tool: saving parts for use in every project, finding them again and passing them on.
use crate::references::{self, Reference};
use crate::state::App;
use crate::view::{self, SKY, camera, outline};
use crate::{files, heads, modeling};
use aib_build::heads::Heads;
use aib_build::library::{Functions, signature};
use aib_build::pack::{self, Entry, Kind, New, Notes};
use aib_build::{Setup, limits::Limits};
use aib_core::{IVec3, World};
use anyhow::{Context, Result, bail};
use image::RgbaImage;
use rmcp::schemars;
use serde::Deserialize;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Duration;

const MOST: usize = 24;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    /// Find assets in every pack by subject and style, with pictures. Without a query, lists everything.
    Search,
    /// One asset from several sides, and how to use it.
    Show,
    /// Put something from the open project in a pack. Saving under the same name replaces it and keeps the old version.
    Save,
    /// Copy a head, model or function into the open project. Builds and palettes are used straight from scripts instead.
    Use,
    /// Remove an asset. It can be restored.
    Remove,
    /// Bring back the version before the last change or removal.
    Restore,
    /// Write a whole pack to one file to share.
    Export,
    /// Add a pack from such a file.
    Import,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct Args {
    pub action: Action,
    /// Pack and name, such as "medieval/arched window". For export and import, just the pack.
    name: Option<String>,
    /// For search.
    query: Option<String>,
    /// For save: opposite corners of the blocks to take, as [x1,y1,z1,x2,y2,z2].
    region: Option<[i32; 6]>,
    /// For save: take only this piece. Works with or without region.
    piece: Option<String>,
    /// For save: the point it will be placed by, as [x,y,z]. Defaults to the middle of its base. For something that joins a wall, pick a block on the wall line.
    anchor: Option<[i32; 3]>,
    /// For save: the side its front looks towards now. Defaults to south.
    facing: Option<String>,
    /// For save: a head of this project.
    head: Option<String>,
    /// For save: a model of this project.
    model: Option<String>,
    /// For save: one of the project's saved functions. The ones it calls come along.
    function: Option<String>,
    /// For save: Luau for a set of materials, such as {wall=mix{stone_bricks=4,cracked_stone_bricks=1}, trim="dark_oak_planks"}.
    palette: Option<String>,
    /// For save, with function: a short script that calls it, used for the picture.
    example: Option<String>,
    /// For save: what it is and how to use it, in a sentence or two.
    description: Option<String>,
    /// For save: comma-separated subjects, styles and sizes to find it by, main subject first.
    tags: Option<String>,
    /// For export: full path of a folder. Defaults to the app's own.
    folder: Option<PathBuf>,
    /// For import: full path of the .aibpack file.
    path: Option<PathBuf>,
}

pub struct Shown {
    pub text: String,
    pub picture: Option<RgbaImage>,
}

fn say(text: impl Into<String>) -> Result<Shown> {
    Ok(Shown { text: text.into(), picture: None })
}

/// Draws a world that is not the open project's.
fn portrait(app: &mut App, world: &World, skins: &Heads, views: &[&str], size: (u32, u32)) -> Result<RgbaImage> {
    let points = outline(world);
    if points.is_empty() {
        bail!("there is nothing to picture");
    }
    let project = app.project.take();
    app.wear(skins);
    let shown = app.show(world);
    app.project = project;
    shown?;
    let columns = (views.len() as u32).min(2);
    let mut out = RgbaImage::new(size.0 * columns, size.1 * (views.len() as u32).div_ceil(columns));
    app.shots.clear();
    for (i, v) in views.iter().enumerate() {
        let cam = camera(v, &points, size.0 as f32 / size.1 as f32)?;
        let img = app.gpu.as_ref().unwrap().lock().unwrap().render(&cam, size.0, size.1, SKY)?;
        image::imageops::replace(&mut out, &img, (i as u32 % columns * size.0) as i64, (i as u32 / columns * size.1) as i64);
    }
    Ok(out)
}

fn corner(facing: &str) -> &'static str {
    match facing {
        "north" => "northwest",
        "west" => "southwest",
        _ => "southeast",
    }
}

fn try_out(app: &App, functions: Functions, code: &str) -> Result<World> {
    let limits = Limits { displays: true, ..Default::default() };
    let setup = Setup { limits, functions, kit: crate::prompts::kit(), packs: app.packs.clone(), ..Default::default() };
    Ok(aib_build::run(&app.assets.registry, &World::default(), &setup, code, true, Duration::from_secs(20))?.world)
}

/// Shows each material of a palette on its own patch of wall.
fn swatches(app: &App, code: &str) -> Result<World> {
    let script = format!(
        r#"local p = {code}
        local list = {{}}
        if type(p) == "table" then
            local names = {{}}
            for k in pairs(p) do names[#names+1] = k end
            table.sort(names, function(a,b) return tostring(a) < tostring(b) end)
            for _,k in ipairs(names) do list[#list+1] = p[k] end
        else list = {{p}} end
        assert(#list > 0, "the palette is empty")
        for i,b in ipairs(list) do local n = i-1 local x, y = n%4*7, -(n//4)*6 fill(x,y,0,x+5,y+4,0,b) fill(x,y,1,x+5,y,3,b) end"#
    );
    try_out(app, Default::default(), &script).map_err(|e| anyhow::anyhow!("the palette does not work: {e:#}"))
}

fn how(e: &Entry, p: &aib_build::Project) -> String {
    let id = e.id();
    match e.notes.kind {
        Kind::Build => format!("In a script: asset(x, y, z, \"{id}\", {{facing=\"west\"}}), also with rotate, mirror=true and swap={{spruce_planks=\"oak_planks\"}}. Its front looks {}.", e.notes.facing),
        Kind::Palette => format!("In a script: local m = palette(\"{id}\")\nIts materials: {}", pack::palette(p).map_or("", |c| c)),
        Kind::Head => format!("Copy it into the project with action \"use\", then head(x, y, z, \"south\", \"{}\").", p.heads.keys().next().map_or("", |n| n)),
        Kind::Model => format!("Copy it into the project with action \"use\", then place_model(\"{}\", x, y, z, {{rotate=90}}). Needs display entities.", p.models.keys().next().map_or("", |n| n)),
        Kind::Function => format!("Copy it into the project with action \"use\", then call {}.", p.functions.iter().map(|(n, c)| signature(n, c)).collect::<Vec<_>>().join(", ")),
    }
}

/// A function and every other one it mentions.
fn with_helpers(all: &Functions, name: &str) -> Result<Functions> {
    let mut out = Functions::new();
    let mut todo = vec![name.to_string()];
    while let Some(n) = todo.pop() {
        let code = all.get(&n).with_context(|| format!("no saved function named \"{n}\"; there are: {}", all.keys().cloned().collect::<Vec<_>>().join(", ")))?;
        if out.insert(n, code.clone()).is_none() {
            let words: std::collections::HashSet<&str> = code.split(|c: char| !c.is_alphanumeric() && c != '_').collect();
            todo.extend(all.keys().filter(|k| words.contains(k.as_str()) && !out.contains_key(*k)).cloned());
        }
    }
    Ok(out)
}

fn save(app: &mut App, a: Args) -> Result<Shown> {
    let id = a.name.context("name is needed, such as \"medieval/arched window\"")?;
    pack::parse(&id)?;
    let description = a.description.filter(|d| !d.trim().is_empty()).context("description is needed, so it can be found and used later")?;
    let tags = a.tags.filter(|d| !d.trim().is_empty()).context("tags are needed, so it can be found later")?;
    let given = [a.region.is_some() || a.piece.is_some(), a.head.is_some(), a.model.is_some(), a.function.is_some(), a.palette.is_some()];
    if given.iter().filter(|g| **g).count() != 1 {
        bail!("give one thing to save: region or piece, head, model, function, or palette");
    }
    let facing = a.facing.unwrap_or_else(|| "south".into());
    if !["north", "south", "east", "west"].contains(&facing.as_str()) {
        bail!("facing must be north, south, east or west");
    }
    let reg = app.assets.registry.clone();
    let mut new = New {
        notes: Notes { kind: Kind::Build, description, tags, facing: facing.clone(), size: None, blocks: 0, saved: 0 },
        world: World::default(),
        heads: Heads::new(),
        models: Default::default(),
        functions: Functions::new(),
        palette: None,
        picture: vec![],
    };
    let size = (720, 480);
    let img = if let Some(n) = a.head {
        let all = app.project()?.heads.clone();
        let h = all.get(&n).with_context(|| format!("no head named \"{n}\""))?.clone();
        (new.notes.kind, new.heads) = (Kind::Head, [(n.clone(), h)].into());
        heads::render(app, &all, &[&n], &["orbit:30,25".into()])?
    } else if let Some(n) = a.model {
        let m = app.project()?.models.get(&n).with_context(|| format!("no model named \"{n}\""))?.clone();
        let img = modeling::render(app, &m, &["orbit:35,25".into()], None)?;
        (new.notes.kind, new.models) = (Kind::Model, [(n, m)].into());
        img
    } else if let Some(n) = a.function {
        let example = a.example.context("example is needed: a short script that calls the function, for its picture")?;
        new.functions = with_helpers(&app.project()?.functions, &n)?;
        new.notes.kind = Kind::Function;
        let w = try_out(app, new.functions.clone(), &example).context("the example does not work without the rest of the project")?;
        portrait(app, &w, &Heads::new(), &[corner(&facing)], size)?
    } else if let Some(code) = a.palette {
        let w = swatches(app, &code)?;
        (new.notes.kind, new.palette) = (Kind::Palette, Some(code));
        portrait(app, &w, &Heads::new(), &["orbit:15,20"], size)?
    } else {
        let p = app.project()?;
        let (lo, hi) = match a.region {
            Some([x1, y1, z1, x2, y2, z2]) => (IVec3::new(x1, y1, z1).min(IVec3::new(x2, y2, z2)), IVec3::new(x1, y1, z1).max(IVec3::new(x2, y2, z2))),
            None => p.world.bounds().context("the build is empty")?,
        };
        let piece = a.piece.map(|n| p.world.find_piece(&n).with_context(|| format!("no piece named \"{n}\""))).transpose()?;
        let (world, s) = pack::lift(&p.world, lo, hi, piece, a.anchor.map(IVec3::from))?;
        new.heads = pack::heads_for(&world, &p.heads);
        new.notes.size = Some(s.to_array());
        new.notes.blocks = world.count();
        new.world = world.clone();
        let skins = new.heads.clone();
        portrait(app, &world, &skins, &[corner(&facing)], size)?
    };
    image::DynamicImage::ImageRgba8(img.clone()).to_rgb8().write_to(&mut std::io::Cursor::new(&mut new.picture), image::ImageFormat::Png)?;
    let replaced = pack::save(&reg, &app.packs, &id, new)?;
    let (_, p) = pack::open(&reg, &app.packs, &id)?;
    let e = pack::find(&app.packs, &id)?;
    Ok(Shown { text: format!("{} {}\n{}", if replaced { "Replaced (restore brings the old version back)" } else { "Saved" }, e.line(), how(&e, &p)), picture: Some(img) })
}

fn sheet(app: &mut App, found: &[Entry]) -> Result<Option<RgbaImage>> {
    // A missing picture must not hide the rest.
    let pictures: Vec<_> = found.iter().filter_map(|e| Some((e.id(), references::open(&e.picture).ok()?))).collect();
    if pictures.is_empty() { Ok(None) } else { view::sheet(app, &pictures).map(Some) }
}

/// Uses `name`, or the first free name after it when something different has it.
fn free<T>(all: &std::collections::BTreeMap<String, T>, name: &str, same: impl Fn(&T) -> bool) -> String {
    std::iter::once(name.to_string()).chain((2..).map(|i| format!("{name} {i}"))).find(|n| all.get(n).is_none_or(&same)).unwrap()
}

pub fn run(app: &mut App, a: Args) -> Result<Shown> {
    let reg = app.assets.registry.clone();
    let root = app.packs.clone();
    let name = || a.name.clone().context("name is needed, such as \"medieval/arched window\"");
    match a.action {
        Action::Save => save(app, a),
        Action::Search => {
            let mut all: Vec<Entry> = pack::packs(&root).iter().flat_map(|p| pack::entries(&root, p)).collect();
            if all.is_empty() {
                return say("There are no assets yet. Save good parts of a build with action \"save\".");
            }
            let query = a.query.filter(|q| !q.trim().is_empty());
            if let Some(q) = &query {
                let list = all.iter().map(|e| Reference { name: e.id(), path: e.picture.clone(), tags: format!("{}, {}", e.notes.tags, e.notes.kind.name()), notes: e.notes.description.clone() }).collect();
                let order: Vec<String> = references::search(list, q).into_iter().map(|r| r.name).collect();
                if order.is_empty() {
                    return say(format!("Nothing matches \"{q}\". The packs have:\n{}", all.iter().map(Entry::line).collect::<Vec<_>>().join("\n")));
                }
                all.retain(|e| order.contains(&e.id()));
                all.sort_by_key(|e| order.iter().position(|n| *n == e.id()));
                all.truncate(9);
            }
            let mut text = all.iter().map(Entry::line).collect::<Vec<_>>().join("\n");
            if all.len() > MOST {
                text += &format!("\n\nPictures of the first {MOST}; search for a subject to see others.");
                all.truncate(MOST);
            }
            Ok(Shown { text, picture: sheet(app, &all)? })
        }
        Action::Show => {
            let id = name()?;
            let e = pack::find(&root, &id)?;
            let (_, p) = pack::open(&reg, &root, &id)?;
            let mut text = format!("{}\n{}", e.line(), how(&e, &p));
            if e.notes.kind == Kind::Function {
                text += &p.functions.iter().map(|(n, c)| format!("\n\n{n}:\n{c}")).collect::<String>();
            }
            let picture = match e.notes.kind {
                Kind::Build => {
                    let back = match e.notes.facing.as_str() {
                        "north" => "southeast",
                        "west" => "northeast",
                        _ => "northwest",
                    };
                    portrait(app, &p.world, &p.heads, &[corner(&e.notes.facing), back, &e.notes.facing, "top"], (700, 500))?
                }
                Kind::Model => modeling::render(app, p.models.values().next().context("the asset is damaged")?, &["orbit:35,25", "orbit:-145,25"].map(String::from), None)?,
                _ => references::open(&e.picture)?.to_rgba8(),
            };
            Ok(Shown { text, picture: Some(picture) })
        }
        Action::Use => {
            let id = name()?;
            let e = pack::find(&root, &id)?;
            let (_, from) = pack::open(&reg, &root, &id)?;
            if matches!(e.notes.kind, Kind::Build | Kind::Palette) {
                return say(how(&e, &from));
            }
            let p = app.project()?;
            let mut added = vec![];
            for (n, h) in from.heads {
                let n = free(&p.heads, &n, |o| o.skin == h.skin);
                p.heads.insert(n.clone(), h);
                added.push(format!("head \"{n}\""));
            }
            for (n, m) in from.models {
                let n = free(&p.models, &n, |o| o.script == m.script);
                p.models.insert(n.clone(), m);
                added.push(format!("model \"{n}\""));
            }
            // Functions call each other by name, so these cannot be renamed.
            if let Some(n) = from.functions.iter().find(|(n, c)| p.functions.get(*n).is_some_and(|o| o != *c)) {
                bail!("the project already has a different function named {}; remove or rename that one first", n.0);
            }
            for (n, c) in from.functions {
                added.push(signature(&n, &c));
                p.functions.insert(n, c);
            }
            p.save(&reg)?;
            let off = e.notes.kind == Kind::Model && !p.limits.displays;
            say(format!("Added to the project: {}. Later changes to the pack will not affect it.{}", added.join(", "), if off { " Placing it needs display entities, which are off in this project." } else { "" }))
        }
        Action::Remove => {
            let id = name()?;
            pack::remove(&root, &id)?;
            say(format!("Removed {id}. Copies already in builds stay, and restore brings it back."))
        }
        Action::Restore => {
            let id = name()?;
            pack::restore(&root, &id)?;
            Ok(Shown { text: format!("Restored {}", pack::find(&root, &id)?.line()), picture: None })
        }
        Action::Export => {
            let n = name()?;
            pack::check(&n)?;
            let list = pack::files(&root, &n);
            if list.is_empty() {
                bail!("there is no pack named \"{n}\"; there are: {}", pack::packs(&root).join(", "));
            }
            let dir = a.folder.map_or_else(files::folder, Ok)?;
            anyhow::ensure!(dir.is_absolute(), "give the folder's full path");
            std::fs::create_dir_all(&dir)?;
            let path = (1..).map(|i| dir.join(format!("{n}{}.aibpack", if i == 1 { String::new() } else { format!(" {i}") }))).find(|p| !p.exists()).unwrap();
            let mut zip = zip::ZipWriter::new(std::fs::OpenOptions::new().write(true).create_new(true).open(&path)?);
            for f in &list {
                zip.start_file(f.file_name().unwrap_or_default().to_string_lossy(), zip::write::SimpleFileOptions::default())?;
                zip.write_all(&std::fs::read(f)?)?;
            }
            zip.finish()?.flush()?;
            say(format!("Saved {} with {} assets.", path.display(), pack::entries(&root, &n).len()))
        }
        Action::Import => {
            let path = a.path.context("path is needed: the .aibpack file")?;
            let n = a.name.clone().unwrap_or_else(|| path.file_stem().unwrap_or_default().to_string_lossy().into_owned());
            pack::check(&n)?;
            if root.join(&n).exists() {
                bail!("there is already a pack named \"{n}\"; give another name to import it under");
            }
            let mut zip = zip::ZipArchive::new(std::fs::File::open(&path).with_context(|| format!("opening {}", path.display()))?).context("this is not a pack file")?;
            // Worked on beside the packs, so a bad file never leaves half a pack.
            let tmp = root.join(format!(".import{}", std::process::id()));
            _ = std::fs::remove_dir_all(&tmp);
            std::fs::create_dir_all(&tmp)?;
            let unpack = || -> Result<Vec<String>> {
                let mut room: u64 = 1 << 30;
                for i in 0..zip.len().min(20_000) {
                    let f = zip.by_index(i)?;
                    let file = f.name()?.to_string();
                    if !pack::belongs(&file) {
                        continue;
                    }
                    let mut bytes = vec![];
                    f.take(room + 1).read_to_end(&mut bytes)?;
                    room = room.checked_sub(bytes.len() as u64).context("the pack is too large")?;
                    std::fs::write(tmp.join(file), bytes)?;
                }
                let stem = tmp.file_name().unwrap().to_string_lossy().into_owned();
                let mut bad = vec![];
                for e in pack::entries(&root, &stem) {
                    if aib_build::Project::open(&reg, &tmp, &e.name).is_err() {
                        std::fs::remove_file(tmp.join(format!("{}.json", e.name)))?;
                        bad.push(e.name);
                    }
                }
                if pack::entries(&root, &stem).is_empty() {
                    bail!("the file has no assets that can be read");
                }
                Ok(bad)
            };
            let done = { let mut unpack = unpack; unpack() }.and_then(|bad| {
                std::fs::rename(&tmp, root.join(&n))?;
                Ok(bad)
            });
            if done.is_err() {
                _ = std::fs::remove_dir_all(&tmp);
            }
            let bad = done?;
            let all = pack::entries(&root, &n);
            let mut text = format!("Added the pack \"{n}\":\n{}", all.iter().map(Entry::line).collect::<Vec<_>>().join("\n"));
            if !bad.is_empty() {
                text += &format!("\nCould not be read and were left out: {}", bad.join(", "));
            }
            Ok(Shown { text, picture: sheet(app, &all[..all.len().min(MOST)])? })
        }
    }
}
