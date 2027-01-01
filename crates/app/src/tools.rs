//! The MCP tools.
use crate::state::App;
use crate::{blueprint, heads, modeling, catalog, checks, plain, inside, map_view, notes, references, routes, packs, view, ways};
use aib_build::{Project, loose};
use aib_core::IVec3;
use aib_core::world::iter_box;
use anyhow::{Context, Result, bail};
use base64::Engine;
use rayon::prelude::*;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, ServerCapabilities, ServerConfig};
use rmcp::{ServerHandler, ServiceExt, schemars, tool, tool_handler, tool_router};
use serde::Deserialize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct Server {
    /// Loading takes a few seconds, so it happens in the background while this is locked.
    app: Arc<Mutex<Option<Result<App, String>>>>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum ProjectAction {
    Create,
    Open,
    Save,
    List,
    Status,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ProjectArgs {
    action: ProjectAction,
    /// Needed for create and open.
    name: Option<String>,
    /// Turn survival-friendly mode on or off for this project; it is remembered. Builds that place blocks players cannot obtain are then refused. Set it when the user asks for a survival or survival-friendly build. It limits blocks only: aim for the same design, size and detail as ever.
    survival: Option<bool>,
    /// Minecraft release the build is for, such as "1.21.4", or "latest"; it is remembered. Blocks added later are then refused. Leave it out unless the user names a version: the latest is assumed.
    version: Option<String>,
    /// Whether cushions, paintings, item frames and armor stands may be used; it is remembered. On unless the user asks for no entities.
    entities: Option<bool>,
    /// Whether block, item and text displays may be used for detail finer than blocks; it is remembered. Off unless the user asks for display entities.
    display_entities: Option<bool>,
    /// Refuse builds with blocks that would break, fall or change when they update, such as a lantern under stairs; it is remembered. Off unless the user asks for it. Such blocks are always pointed out either way.
    update_safe: Option<bool>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ModelArgs {
    /// Leave out to list the project's models.
    name: Option<String>,
    /// Luau that makes the whole model from part{} and group{}, in pixels, 16 to a block. It replaces what the model was. Leave out to see the model and the script behind it.
    script: Option<String>,
    /// Up to 4, such as "south", "top" or "orbit:yaw,pitch". Leave out for two corners, the front and a side.
    views: Option<Vec<String>>,
    /// Name of a group or part to look at closely.
    focus: Option<String>,
    /// Delete the model. Copies already placed stay.
    #[serde(default)]
    remove: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct BlueprintArgs {
    /// Floors to add, or to replace by name. Those left out stay as they are.
    #[serde(default)]
    floors: Vec<aib_build::plan::Floor>,
    /// All the stairs and ladders. Leave out to keep the ones there are.
    stairs: Option<Vec<aib_build::plan::Stairs>>,
    /// Names of floors to take out of the plan.
    #[serde(default)]
    remove: Vec<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct MapArgs {
    /// Things to add, or to replace by name. Those left out stay as they are.
    #[serde(default)]
    items: Vec<aib_build::map::Item>,
    /// Names of things to take off the map.
    #[serde(default)]
    remove: Vec<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct BuildArgs {
    /// Luau script. See the guide tool for its functions. Can be left out when only saving functions.
    #[serde(default)]
    script: String,
    /// Functions to keep in this project, by name, so later scripts can call them without sending them again: {"duck": "function(x, y, z, color) ... end"}. They stay even if the script fails. Send a name again to change it, or with an empty string to remove it.
    #[serde(default)]
    functions: std::collections::BTreeMap<String, String>,
    /// Fix or change the last script, or a saved function, without sending it all again. With edits and no `script`, the last script runs again as changed, whether it failed, was a preview or was placed. Undo first if it was placed and should not be there twice.
    #[serde(default)]
    edits: Vec<Edit>,
    /// Run the last script again as it is, such as after a preview that looked right or after fixing a function it calls.
    again: Option<bool>,
    /// Short name for this step in the undo history.
    label: Option<String>,
    /// Join fences, walls, panes and stair corners automatically. On by default.
    connect: Option<bool>,
    /// Try the script by itself in an empty world and see pictures of the result, without changing the project. Use it to shape a statue, facade or tree on its own until it is right, then run it in place. Functions sent along are kept.
    preview: Option<bool>,
    /// Views to picture afterwards, as in the render tool. Defaults to iso and northwest, which show opposite corners. Floors changed inside the build are pictured as well. Aim them at the part being worked on. Pass an empty list to skip pictures.
    render: Option<Vec<String>>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Edit {
    /// Text to replace, exactly as written. It must occur only once, so include enough around it.
    find: String,
    replace: String,
    /// Name of a saved function to change instead of the last script.
    function: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Intended {
    /// Position of the finding.
    at: [i32; 3],
    /// What holds it up or what it is for, as a visitor would explain it.
    why: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct RenderArgs {
    /// Up to 6 of: iso, southwest, northeast, northwest, north, south, east, west (each seen from that side), top, bottom, "orbit:yaw,pitch" or "orbit:yaw,pitch,zoom" (zoom 2 shows things twice as large), "eye:x,y,z>x,y,z" (standing at a point, looking at another). Defaults to iso and northwest.
    views: Option<Vec<String>>,
    /// Names of pieces to fill the picture with. What stands around them is still shown, unlike with region.
    focus: Option<Vec<String>>,
    /// Picture every floor inside the build instead of the views: a plan from straight above cut at head height, an angled view with the ceiling off, from standing height, and looking up at the ceiling. Also lists openings in floors. Combine with region to pick out one part of a large build.
    inside: Option<bool>,
    /// Close views all over the build instead of the views, nine to a page. The first three on each page are the plainest walls and roofs, which need work most; the rest are the most detailed spots, where flaws hide. Give the page number, from 1. Go through the pages in the final review.
    tour: Option<usize>,
    /// Each landmark (every piece that is one thing) instead of the views, three to a page: large from its front, and from where players on the nearest path see it. Give the page number, from 1. Compare them with each other: the weakest one is what to work on next.
    fronts: Option<usize>,
    /// Look along the paths of the map instead of the views, as someone walking them does, six places to a page, and list the stretches with nothing beside them. Give the page number, from 1. Judge each street, lane and trail as a place of its own.
    paths: Option<usize>,
    /// Each object in its surroundings instead of the views, six to a page, with what is around it: every boat, tower, stall or house, also the copies of one. Give the page number, from 1. For judging whether things make sense beside each other.
    together: Option<usize>,
    /// Put a reference beside the picture to compare them: its name in the references library, or the path of a picture file, such as one found on the web. For the final review.
    compare: Option<String>,
    /// Light everything fully, so dark rooms, undersides and dark materials can be checked. Works with views, inside, tour and fronts in the game style. It hides how dark a place really is, so judge the lighting without it.
    fullbright: Option<bool>,
    /// Pieces and kinds of entity to leave out, such as ["island", "armor_stand"].
    hide: Option<Vec<String>>,
    /// Show only this box: [x1,y1,z1,x2,y2,z2].
    region: Option<[i32; 6]>,
    /// Slice the build open to see inside, such as "y<=5", "x>=10" or "z<=3".
    cut: Option<String>,
    /// "game" (default) looks as it does in Minecraft; use it to check a build. "sunny" and "studio" are for finished pictures, with soft shadows, bounced light and glow: sunny has open sky, studio a plain backdrop with a reflecting floor.
    style: Option<Style>,
    /// Sun position for sunny and studio: [direction it shines from in degrees (0 south, 90 east), degrees above the horizon]. About 10 is golden hour; below 0 is night, lit by the build's own lights. By default it shines from beside the camera.
    sun: Option<[f32; 2]>,
    /// Draw coordinate rulers. On by default in the game style, except in eye views.
    labels: Option<bool>,
    /// Picture width in pixels, up to 2000. Defaults to 1400.
    width: Option<u32>,
    /// Picture height in pixels, up to 2000. Chosen to suit the views by default.
    height: Option<u32>,
}

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Style {
    Game,
    Sunny,
    Studio,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct InspectArgs {
    /// Name the block at [x,y,z].
    at: Option<[i32; 3]>,
    /// Name the block shown at pixel [x,y] of the last picture.
    pixel: Option<[u32; 2]>,
    /// Count the blocks in [x1,y1,z1,x2,y2,z2].
    area: Option<[i32; 6]>,
    /// List every block in the build that would break, fall or change when it updates, small floating pieces, posts showing through roofs, and panes with a stray side. Also walks through it: doorways onto a drop or into a fence, rooms nobody can reach or that open on the wrong side of a wall, and boats too tall for a bridge.
    loose: Option<bool>,
    /// Walk like a player from the first position to each of the others, such as from the spawn to every door, and say which can be reached. Positions are where the feet are.
    walk: Option<Vec<[i32; 3]>>,
    /// Mark findings of `loose` as deliberate, so they are not listed again. Only for ones looked at in a picture. Blocks that would break stay listed.
    intended: Option<Vec<Intended>>,
    /// Show the code of a function saved in this project.
    function: Option<String>,
    /// Map one horizontal layer as text. Combine with area to limit it.
    layer: Option<i32>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct BlocksArgs {
    /// Words the name must contain, such as "spruce stairs".
    query: Option<String>,
    /// Sort by closeness to a color: #rrggbb or a dye name.
    color: Option<String>,
    /// Only full cubes, for walls and gradients.
    full: Option<bool>,
    /// Defaults to 30.
    limit: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum HistoryAction {
    Undo,
    Redo,
    List,
    /// Remember the current state under a name.
    Checkpoint,
    /// Go back to a checkpoint. This can be undone.
    Restore,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct HistoryArgs {
    action: HistoryAction,
    /// Checkpoint name.
    name: Option<String>,
    /// How many steps to undo or redo. Defaults to 1.
    steps: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum NotesAction {
    Read,
    Add,
    /// Remove the one note containing the text.
    Remove,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum NotesScope {
    /// Applies to every project.
    General,
    /// Applies to the open project only.
    Project,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct NotesArgs {
    action: NotesAction,
    /// Needed for add and remove.
    scope: Option<NotesScope>,
    /// The preference to add, or part of the note to remove.
    text: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum ReferencesAction {
    /// Find examples, with a sheet of small pictures. Without a query, lists everything.
    Search,
    /// Show up to 3 full pictures with their notes.
    View,
    /// Save a picture file the user supplied.
    Add,
    /// Write tags and notes for a picture that has none.
    Describe,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ReferencesArgs {
    action: ReferencesAction,
    /// For search: the subject and style, such as "market stall" or "castle tower".
    query: Option<String>,
    /// For view: names from a search. For add and describe: one short descriptive name.
    names: Option<Vec<String>>,
    /// For add: path of the picture file.
    path: Option<String>,
    /// For add and describe: comma-separated subjects, styles and sizes to find it by, main subject first.
    tags: Option<String>,
    /// For add and describe: what the build is, then what makes it work as short points: outline, materials, depth, detail.
    notes: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum FileFormat {
    /// For WorldEdit.
    Schem,
    /// A .schem for servers with FastAsyncWorldEdit (FAWE). Solid display entities need one command after pasting, which the result gives.
    Fawe,
    /// For Litematica. Each piece becomes its own region.
    Litematic,
    /// A new world folder that opens in the newest Minecraft without any mods. Never changes an existing world.
    World,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct HeadArgs {
    /// Leave out to see every head in the project.
    name: Option<String>,
    /// Luau that paints the whole skin with fill, rect, rows, pixel and the other functions in the guide.
    script: Option<String>,
    /// Paint over what the head looks like now instead of starting blank.
    #[serde(default)]
    keep: bool,
    /// Use a player's current skin.
    player: Option<String>,
    /// A texture value from a head website.
    value: Option<String>,
    /// Full path of a 64x64 skin picture.
    file: Option<std::path::PathBuf>,
    /// Upload the skin to MineSkin so the head shows in the real game. The picture leaves this computer, so only when the user asks.
    #[serde(default)]
    publish: bool,
    /// Delete the head.
    #[serde(default)]
    remove: bool,
    /// Up to 4, such as "south", "top" or "orbit:yaw,pitch".
    views: Option<Vec<String>>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ExportArgs {
    format: FileFormat,
    /// Pieces and kinds of entity to leave out, such as ["island", "armor_stand"]. Leave out the display island unless the user wants it.
    hide: Option<Vec<String>>,
    /// The block [x,y,z] the build is pasted from: it lands where the player stands. Defaults to the middle of the lowest layer.
    paste_from: Option<[i32; 3]>,
    /// Full path of the folder to save in, when the user names one, such as their WorldEdit schematics folder, or Minecraft's saves folder for a world. Defaults to AIBuilder's exports folder.
    folder: Option<std::path::PathBuf>,
    /// File name without an extension. Defaults to the project's name.
    name: Option<String>,
    /// For worlds: the height of flat grass around the build, usually the level its own ground is at. Without it, the build floats in an empty void.
    ground: Option<i32>,
    /// For worlds: where players start [x,y,z]. Defaults to the south side of the build.
    spawn: Option<[i32; 3]>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ImportArgs {
    /// Path of a .schem or .litematic file, or of a world's folder.
    path: String,
    /// Make a new project with this name. Without it, the file is added to the open project.
    project: Option<String>,
    /// Where its lowest corner goes. Defaults to [0,0,0]. A world keeps its own coordinates unless this is given.
    at: Option<[i32; 3]>,
    /// Piece to put it in when adding to the open project. Defaults to the file's name. A world always goes in a piece, "world" unless named.
    piece: Option<String>,
    /// World: x and z of the middle. Defaults to the player's position, or else where players start.
    center: Option<[i32; 2]>,
    /// World: blocks from the middle to each side. Defaults to 100.
    radius: Option<i32>,
    /// World: [x1, z1, x2, z2], instead of a middle. At most 400 blocks a side.
    area: Option<[i32; 4]>,
    /// World: the lowest layer to bring in. Defaults to a little under the lowest spot of the surface, which leaves out most caves. -64 takes everything.
    lowest: Option<i32>,
}

type Reply = Result<Vec<ContentBlock>>;

fn text(s: impl Into<String>) -> Reply {
    Ok(vec![ContentBlock::text(s)])
}

/// Brings in part of a world the game saved.
fn import_world(app: &mut App, dir: &std::path::Path, a: &ImportArgs) -> Reply {
    use aib_build::save::{Area, REACH, place, read};
    let reg = app.assets.registry.clone();
    let reach = a.radius.unwrap_or(REACH);
    let area = match (a.area, a.center) {
        (Some(_), Some(_)) => bail!("give either `area` or `center`"),
        (Some(_), _) if a.radius.is_some() => bail!("`radius` goes with `center`, not with `area`"),
        (Some([x1, z1, x2, z2]), _) => Area::Box([x1, z1].into(), [x2, z2].into()),
        (None, Some(c)) => Area::Around { middle: c.into(), reach },
        (None, None) => Area::Player { reach },
    };
    // Before reading the world, which takes longer.
    let new = a.project.as_ref().map(|name| Project::new(&app.projects, name)).transpose()?;
    if let Some(p) = new.as_ref().filter(|p| p.path.exists()) {
        bail!("a project named \"{}\" already exists; pick another name", p.name);
    }
    if new.is_none() {
        app.project()?;
    }
    let saved = read(&reg, dir, &area, a.lowest)?;
    let shift = a.at.map_or(IVec3::ZERO, |at| IVec3::from(at) - saved.lo);
    let piece = a.piece.as_deref().unwrap_or("world");
    let made = if let Some(mut p) = new {
        place(&saved, &mut p.world, shift, piece)?;
        p.save(&reg)?;
        let s = format!("Imported into a new project, \"{}\", in piece \"{piece}\"", p.name);
        app.project = Some(p);
        s
    } else {
        let p = app.project()?;
        let mut world = p.world.clone();
        place(&saved, &mut world, shift, piece)?;
        p.commit(&format!("import {piece}"), world);
        p.save(&reg)?;
        format!("Added to the project in piece \"{piece}\"")
    };
    let mut s = format!("{made}: {} blocks of the world \"{}\", from {} to {}.", saved.file.world.count(), saved.name, at(saved.lo + shift), at(saved.hi + shift));
    if let Some(from) = &saved.from {
        s += &format!("\nThe middle is {from}.");
    }
    if shift != IVec3::ZERO {
        s += &format!("\nIt was moved by {}.", at(shift));
    }
    if a.lowest.is_none() {
        s += &format!("\nEverything under y={} was left out. Give `lowest` to go deeper.", saved.lo.y);
    }
    if saved.missing.0 > 0 {
        s += &format!("\n{} of the {} chunks are empty, since the game has not finished them: nobody has been close enough.", saved.missing.0, saved.missing.1);
    }
    if saved.plain > 0 {
        s += &format!("\n{} chunks are from before 1.18. Their biomes were not read, so set them with biome() in a script.", saved.plain);
    }
    imported(app, s, &saved.file.skipped)
}

/// Reports what was brought in and left out, with a picture.
fn imported(app: &mut App, mut s: String, skipped: &std::collections::BTreeMap<String, usize>) -> Reply {
    if !skipped.is_empty() {
        let mut l: Vec<_> = skipped.iter().collect();
        l.sort_by(|a, b| b.1.cmp(a.1));
        s += &format!("\nCould not be read and were left out: {}{}", l.iter().take(20).map(|(k, n)| format!("{n} {k}")).collect::<Vec<_>>().join(", "), if l.len() > 20 { ", and others" } else { "" });
    }
    let mut out = vec![ContentBlock::text(s)];
    let reg = app.assets.registry.clone();
    let p = app.project()?;
    let bad = p.limits.problems(&reg, &Default::default(), &p.world);
    if !bad.is_empty() {
        out.push(ContentBlock::text(format!("Outside this project's settings: {}", bad.join("; "))));
    }
    out.extend(status(app)?);
    match picture(app, RenderArgs { views: None, focus: None, inside: None, tour: None, fronts: None, paths: None, together: None, fullbright: None, compare: None, hide: None, region: None, cut: None, labels: None, width: None, height: None, style: None, sun: None }) {
        Ok(p) => out.extend(p),
        Err(e) => out.push(ContentBlock::text(format!("No picture: {e:#}"))),
    }
    Ok(out)
}

impl Server {
    async fn run(&self, f: impl FnOnce(&mut App) -> Reply + Send + 'static) -> CallToolResult {
        let app = self.app.clone();
        let result = tokio::task::spawn_blocking(move || {
            // A crash in one call must not lock out later ones.
            let mut guard = app.lock().unwrap_or_else(|e| e.into_inner());
            match guard.as_mut() {
                Some(Ok(app)) => f(app),
                Some(Err(e)) => bail!("{e}"),
                None => bail!("AIBuilder is still starting; try again in a moment"),
            }
        })
        .await;
        match result {
            Ok(Ok(content)) => CallToolResult::success(content),
            Ok(Err(e)) => CallToolResult::error(vec![ContentBlock::text(format!("{e:#}"))]),
            Err(_) => CallToolResult::error(vec![ContentBlock::text("AIBuilder hit an internal error. The project was not changed.")]),
        }
    }
}

#[tool_router]
impl Server {
    #[tool(description = "Create, open, save or list projects. Work is saved automatically after every change. Create a new project for every new request; if the name is taken it gets a number. Open or list existing ones only when the user refers to an earlier build.")]
    async fn project(&self, Parameters(a): Parameters<ProjectArgs>) -> CallToolResult {
        self.run(move |app| {
            let reg = app.assets.registry.clone();
            let name = || a.name.clone().context("name is needed");
            let version = a.version.as_deref().map(aib_core::versions::find).transpose()?;
            match a.action {
                ProjectAction::Create => {
                    // The same request can be built more than once, each time from scratch.
                    let name = name()?;
                    let mut p = Project::new(&app.projects, &name)?;
                    let mut n = 2;
                    while p.path.exists() {
                        p = Project::new(&app.projects, &format!("{name} {n}"))?;
                        n += 1;
                    }
                    p.save(&reg)?;
                    app.project = Some(p);
                }
                ProjectAction::Open => app.project = Some(Project::open(&reg, &app.projects, &name()?)?),
                ProjectAction::Save => app.project()?.save(&reg)?,
                ProjectAction::List => {
                    let l = Project::list(&app.projects);
                    return text(if l.is_empty() { "No projects yet.".into() } else { l.join("\n") });
                }
                ProjectAction::Status => {}
            }
            if a.survival.is_some() || version.is_some() || a.entities.is_some() || a.display_entities.is_some() || a.update_safe.is_some() {
                let p = app.project()?;
                p.limits.survival = a.survival.unwrap_or(p.limits.survival);
                p.limits.displays = a.display_entities.unwrap_or(p.limits.displays);
                p.limits.stable = a.update_safe.unwrap_or(p.limits.stable);
                p.limits.no_entities = a.entities.map_or(p.limits.no_entities, |on| !on);
                if let Some(v) = version {
                    p.limits.version = (v != aib_core::versions::latest()).then(|| v.to_string());
                }
                p.save(&reg)?;
            }
            let mut out = status(app)?;
            if a.survival == Some(true) || version.is_some() || a.entities == Some(false) || a.display_entities == Some(false) || a.update_safe == Some(true) {
                let p = app.project()?;
                let had = p.limits.problems(&reg, &Default::default(), &p.world);
                if !had.is_empty() {
                    out.push(ContentBlock::text(format!("Already in the build; replace these: {}", had.join("; "))));
                }
            }
            let own = app.project_notes();
            let notes = app.notes.show(own.as_deref());
            if !notes.is_empty() {
                out.push(ContentBlock::text(notes));
            }
            Ok(out)
        })
        .await
    }

    #[tool(description = "Plan a building before placing blocks. Say which rooms are on each floor, where they are, and what the doors and stairs connect; positions of doors and stairs are worked out for you. Returns a drawing of every floor and advice on anything that would not work, such as a room nobody can reach. To change the plan, send only the floors that differ. Call it with nothing to see the plan, and how the build compares. In build scripts, raise_plan{} builds its shell and `plan` holds its positions. Example: {\"floors\": [{\"name\": \"ground\", \"y\": 0, \"rooms\": [{\"name\": \"shop\", \"area\": [0,0,10,8]}, {\"name\": \"store\", \"area\": [10,0,16,8]}], \"doors\": [{\"between\": [\"shop\", \"outside\"], \"side\": \"south\"}, {\"between\": [\"shop\", \"store\"]}]}, {\"name\": \"upper\", \"y\": 5, \"rooms\": [{\"name\": \"bedroom\", \"area\": [0,0,16,8]}]}], \"stairs\": [{\"from\": \"shop\", \"to\": \"bedroom\"}]}")]
    async fn blueprint(&self, Parameters(a): Parameters<BlueprintArgs>) -> CallToolResult {
        self.run(move |app| {
            let reg = app.assets.registry.clone();
            let p = app.project()?;
            let mut plan = p.plan.clone().unwrap_or_default();
            let edited = !a.floors.is_empty() || a.stairs.is_some() || !a.remove.is_empty();
            if edited {
                plan.change(a.floors, a.stairs, &a.remove);
                p.plan = Some(plan.clone());
                p.save(&reg)?;
            }
            if plan.floors.is_empty() {
                return text("There is no plan yet. Send floors with their rooms and doors, and the stairs between them.");
            }
            let b = plan.build();
            let differs = b.compare(&reg, &app.project()?.world);
            let mut s = b.lines().join("\n");
            if b.problems.is_empty() {
                s += "\n\nThe plan works: every room can be reached.";
            } else {
                s += &format!("\n\nSaved, but fix these before building:\n- {}", b.problems.join("\n- "));
            }
            if !differs.is_empty() {
                s += &format!("\n\nWhere the build differs from the plan:\n- {}", differs.join("\n- "));
            }
            Ok(vec![ContentBlock::text(s), png(blueprint::draw(app, &b)?)?])
        })
        .await
    }

    #[tool(description = "Lay out a large build before placing blocks: a spawn, village, arena, island or anything with several things in it. Give rough places for zones, landmarks, scenery, paths, water, and what must stay clear. Returns a drawing from above and warns about overlaps, blocked paths and keep-clear areas, landmarks without a path or purpose, paths that lead nowhere, and empty or crowded zones. Send only the items that change. Call it with nothing to see the map and how the build compares. In build scripts, `map[\"castle\"]` holds its position. Example: {\"items\": [{\"name\": \"spawn\", \"kind\": \"zone\", \"at\": [[0,0]], \"radius\": 60}, {\"name\": \"castle\", \"kind\": \"landmark\", \"purpose\": \"open crates\", \"area\": [20,-15,44,10], \"height\": 30, \"facing\": \"west\"}, {\"name\": \"palms\", \"kind\": \"scenery\", \"at\": [[-20,12],[-31,-8]], \"radius\": 5}, {\"name\": \"main path\", \"kind\": \"path\", \"points\": [[0,0],[12,-4],[20,-3]], \"width\": 4}, {\"name\": \"border ring\", \"kind\": \"clear\", \"at\": [[0,0]], \"radius\": 60, \"inner\": 57}]}")]
    async fn map(&self, Parameters(a): Parameters<MapArgs>) -> CallToolResult {
        self.run(move |app| {
            let reg = app.assets.registry.clone();
            let p = app.project()?;
            let mut m = p.map.clone().unwrap_or_default();
            if !a.items.is_empty() || !a.remove.is_empty() {
                m.change(a.items, &a.remove).map_err(|e| anyhow::anyhow!(e))?;
                p.map = Some(m.clone());
                p.save(&reg)?;
            }
            if m.items.is_empty() {
                return text("There is no map yet. Send items with their kind and rough place.");
            }
            let found = m.check();
            let mut s = m.lines().join("\n");
            s += &if found.problems.is_empty() { "\n\nNothing clashes.".to_string() } else { format!("\n\nSaved, but fix these before building (circled in red):\n- {}", found.problems.join("\n- ")) };
            if !found.hints.is_empty() {
                s += &format!("\n\nWorth a look:\n- {}", found.hints.join("\n- "));
            }
            let differs = m.compare(&reg, &app.project()?.world);
            if !differs.is_empty() {
                s += &format!("\n\nWhere the build differs from the map:\n- {}", differs.join("\n- "));
            }
            s += &examples(app, &m);
            Ok(vec![ContentBlock::text(s), png(map_view::draw(app, &m, &found)?)?])
        })
        .await
    }

    #[tool(description = "Paint a custom player head, or get one from a player or a texture value, and see it from all sides. Heads are half-block cubes with 8x8 pixels on each side, and make good small props: food, crates, plush toys, globes, lamps, statues' faces. Place one in a build script with head(x, y, z, \"south\", \"name\"). Read the guide's part on heads first. With no name, shows every head in the project.")]
    async fn head(&self, Parameters(a): Parameters<HeadArgs>) -> CallToolResult {
        self.run(move |app| {
            let reg = app.assets.registry.clone();
            let Some(name) = a.name else {
                let all = app.project()?.heads.clone();
                if all.is_empty() {
                    return text("No heads yet.");
                }
                let l: Vec<String> = all.iter().map(|(n, h)| format!("{n}: {}{}", h.from, if h.value.is_some() { "" } else { ", not published" })).collect();
                let names: Vec<&str> = all.keys().map(|k| &k[..]).take(36).collect();
                let img = heads::render(app, &all, &names, &["orbit:20,35".into()])?;
                return Ok(vec![ContentBlock::text(l.join("\n")), png(img)?]);
            };
            aib_build::project::valid_name(&name).context("bad head name")?;
            if a.remove {
                let p = app.project()?;
                p.heads.remove(&name).with_context(|| format!("no head named \"{name}\""))?;
                p.save(&reg)?;
                return text(format!("Removed {name}. Copies still in the build now show the default face."));
            }
            let old = app.project()?.heads.get(&name).cloned();
            let mut s = String::new();
            let given = [a.script.is_some(), a.player.is_some(), a.value.is_some(), a.file.is_some()].iter().filter(|g| **g).count();
            if given > 1 {
                bail!("give one of script, player, value or file");
            }
            let new = if let Some(code) = &a.script {
                if a.keep && old.is_none() {
                    bail!("there is no head named \"{name}\" to keep painting on");
                }
                let source = &mut app.assets.source;
                let mut find = |n: &str| source.texture(&format!("minecraft:{}", n.trim_start_matches("minecraft:"))).ok().map(|i| (i.width(), i.height(), i.into_raw()));
                let (skin, said) = aib_build::heads::paint(old.as_ref().filter(|_| a.keep), code, &mut find, Duration::from_secs(5))?;
                s += &said;
                let script = match old.as_ref().and_then(|h| h.script.clone()).filter(|_| a.keep) {
                    Some(before) => format!("{before}\n{code}"),
                    None => code.clone(),
                };
                Some(aib_build::heads::Head { skin, script: Some(script), value: None, from: "painted".into() })
            } else if let Some(p) = &a.player {
                Some(heads::from_player(p)?)
            } else if let Some(v) = &a.value {
                Some(heads::from_value(v, "a texture value".into())?)
            } else if let Some(f) = &a.file {
                Some(heads::from_file(f)?)
            } else {
                None
            };
            let made = new.is_some();
            let mut h = new.or(old.clone()).with_context(|| format!("no head named \"{name}\"; send a script to paint it"))?;
            // Painting the same thing again keeps what was published.
            if let Some(o) = &old
                && o.skin == h.skin
            {
                h.value = h.value.or(o.value.clone());
            }
            if a.publish && h.value.is_none() {
                h.value = Some(heads::publish(&h)?);
                s += "Published. It will show in the game from the next export.\n";
            }
            let p = app.project()?;
            if old.as_ref() != Some(&h) {
                p.heads.insert(name.clone(), h.clone());
                p.save(&reg)?;
            }
            s += &format!("{name}: {}. {}", h.from, if h.value.is_some() { "It will look the same in the game." } else { "Not published, so exports show a default face. Publish it only when the user asks." });
            if !made && let Some(code) = &h.script {
                s += &format!("\nScript:\n{code}");
            }
            let views = a.views.filter(|v| !v.is_empty()).unwrap_or_else(|| ["orbit:30,25", "orbit:-150,25", "south", "top"].map(String::from).to_vec());
            if views.len() > 4 {
                bail!("ask for up to 4 views at once");
            }
            let all = app.project()?.heads.clone();
            let img = heads::render(app, &all, &[&name], &views)?;
            Ok(vec![ContentBlock::text(s), png(img)?])
        })
        .await
    }

    #[tool(description = "Asset packs: parts shared by every project, such as windows, roofs, props, trees, heads, models, functions and palettes. Search them before building something from scratch, and place one in a build script with asset(x, y, z, \"pack/name\", {facing=\"west\"}). Save parts that turned out well and could be used again.")]
    async fn pack(&self, Parameters(a): Parameters<packs::Args>) -> CallToolResult {
        self.run(move |app| {
            let r = packs::run(app, a)?;
            let mut out = vec![ContentBlock::text(r.text)];
            if let Some(img) = r.picture {
                out.push(jpeg(references::jpeg(&image::DynamicImage::ImageRgba8(img), 1600)?));
            }
            Ok(out)
        })
        .await
    }

    #[tool(description = "Make a detailed model out of display entities by itself, before it goes in the build: furniture, vehicles, animals, statues, signs. Work in pixels on an empty grid, look at it from all sides, refine it, then put copies in the build with place_model(name, x, y, z, {rotate=90}) in a build script. Only for projects with display entities turned on. Read the guide's part on models first.")]
    async fn model(&self, Parameters(a): Parameters<ModelArgs>) -> CallToolResult {
        self.run(move |app| {
            let reg = app.assets.registry.clone();
            let p = app.project()?;
            let Some(name) = a.name else {
                let l: Vec<String> = p.models.iter().map(|(n, m)| format!("{n}: {}", m.describe())).collect();
                return text(if l.is_empty() { "No models yet.".into() } else { l.join("\n") });
            };
            if a.remove {
                p.models.remove(&name).with_context(|| format!("no model named \"{name}\""))?;
                p.save(&reg)?;
                return text(format!("Removed {name}."));
            }
            let mut s = String::new();
            let made = a.script.is_some();
            if let Some(code) = a.script {
                if !p.limits.displays {
                    bail!("Models are made of display entities, which are off in this project. Turn them on with the project tool if the user asked for them.");
                }
                let t = Instant::now();
                let (m, printed) = aib_build::model::make(&reg, &crate::prompts::kit(), &p.functions, &p.heads.keys().cloned().collect(), &code, Duration::from_secs(20))?;
                if m.parts.is_empty() {
                    bail!("the script made no parts");
                }
                let changed = p.models.insert(name.clone(), m).is_some();
                p.save(&reg)?;
                s += &format!("{} {name} ({} ms). ", if changed { "Changed" } else { "Made" }, t.elapsed().as_millis());
                if changed && p.world.entities().any(|e| e.kind.ends_with("_display")) {
                    s += "Copies already in the build keep the old look until you remove their displays and place it again. ";
                }
                if !printed.is_empty() {
                    s += &format!("\n{printed}\n");
                }
            }
            let m = p.models.get(&name).with_context(|| format!("no model named \"{name}\"; send a script to make it"))?.clone();
            s += &m.describe();
            let names = m.names();
            if !names.is_empty() {
                s += &format!("\nNamed: {}", names.join(", "));
            }
            let bad = m.problems(&reg);
            if !bad.is_empty() {
                s += &format!("\nDid you mean to?\n- {}", bad.join("\n- "));
            }
            if !made {
                s += &format!("\nScript:\n{}", m.script);
            }
            let views = a.views.filter(|v| !v.is_empty()).unwrap_or_else(|| ["orbit:35,25", "orbit:-145,25", "south", "east"].map(String::from).to_vec());
            if views.len() > 4 {
                bail!("ask for up to 4 views at once");
            }
            let img = modeling::render(app, &m, &views, a.focus.as_deref())?;
            Ok(vec![ContentBlock::text(s), png(img)?])
        })
        .await
    }

    #[tool(description = "Run a Luau script that places blocks, and see the result. The whole script is one undo step, and nothing changes if it fails. Read the guide tool before the first script.")]
    async fn build(&self, Parameters(mut a): Parameters<BuildArgs>) -> CallToolResult {
        self.run(move |app| {
            let reg = app.assets.registry.clone();
            revise(app, &mut a)?;
            let app_packs = app.packs.clone();
            let p = app.project()?;
            let t = Instant::now();
            let plan = p.plan.as_ref().map(|l| l.build());
            let kit = format!("{}\n{}", crate::prompts::kit(), plan.as_ref().map_or(String::new(), |b| b.luau()) + &p.map.as_ref().map_or(String::new(), |m| m.luau()));
            let mut setup = aib_build::Setup { heads: p.heads.keys().cloned().collect(), skins: Arc::new(p.heads.clone()), packs: app_packs, models: p.models.clone(), limits: p.limits.clone(), kit, functions: p.functions.clone(), locks: p.locks.clone() };
            let mut saved = String::new();
            if !a.functions.is_empty() {
                for (name, code) in &a.functions {
                    if code.trim().is_empty() {
                        setup.functions.remove(name);
                    } else {
                        setup.functions.insert(name.clone(), code.clone());
                    }
                }
                // An empty run shows whether they load.
                aib_build::run(&reg, &Default::default(), &aib_build::Setup { locks: Default::default(), ..setup.clone() }, "", false, Duration::from_secs(5))?;
                p.functions = setup.functions.clone();
                p.save(&reg)?;
                saved = format!("Saved functions: {}\n", functions(p));
                if a.script.trim().is_empty() {
                    return text(format!("{}\nNo script was run, so the build is unchanged. Send a script that calls them, or again=true to run the last one with them.", saved.trim_end()));
                }
            }
            if a.preview == Some(true) {
                setup.locks.clear();
                let o = aib_build::run(&reg, &Default::default(), &setup, &a.script, a.connect.unwrap_or(true), Duration::from_secs(60)).map_err(usage).context(format!("The script failed. {MEND}"))?;
                let bad = p.limits.problems(&reg, &Default::default(), &o.world);
                let Some((lo, hi)) = o.world.bounds() else { return text(format!("{saved}The script placed nothing.\n{}", o.output).trim_end()) };
                let mut s = format!("{saved}Preview only, nothing was added to the project: {} blocks from {} to {} ({} ms).\n{}", o.placed, at(lo), at(hi), t.elapsed().as_millis(), o.output);
                if !bad.is_empty() {
                    s += &format!("\nThis project rules out some of its blocks. {}.", bad.join("; "));
                }
                let views = a.render.filter(|v| !v.is_empty()).unwrap_or_else(|| ["orbit:0,8", "orbit:35,25", "orbit:90,8", "orbit:215,25"].map(String::from).to_vec());
                let real = std::mem::replace(&mut p.world, o.world);
                let shown = picture(app, RenderArgs { views: Some(views), focus: None, inside: None, tour: None, fronts: None, paths: None, together: None, fullbright: None, compare: None, hide: None, region: None, cut: None, labels: None, width: None, height: None, style: None, sun: None });
                app.project()?.world = real;
                let mut out = vec![ContentBlock::text(s)];
                out.extend(shown?);
                return Ok(out);
            }
            let o = aib_build::run(&reg, &p.world, &setup, &a.script, a.connect.unwrap_or(true), Duration::from_secs(60)).map_err(usage).with_context(|| if saved.is_empty() { format!("The script failed, and nothing was placed. {MEND}") } else { format!("{saved}The script failed, and nothing was placed. {MEND}") })?;
            let before = p.world.clone();
            let bad = p.limits.problems(&reg, &before, &o.world);
            if !bad.is_empty() {
                bail!("Nothing was placed, because this project rules out some of the blocks. {}. Swap those and keep the design as ambitious as it was.", bad.join("; "));
            }
            let changed = !o.world.looks_like(&p.world);
            let mut found = checks::find(&reg, &app.assets.models, &o.world, Some(&before));
            settle(app.project()?, &mut found.loose);
            let mut cuts: Vec<loose::Loose> = vec![];
            for c in &o.cuts {
                let what = format!("{} cutting into {}", reg.block(c.new).short(), reg.block(c.old).short());
                match cuts.iter_mut().find(|l| l.what == what) {
                    Some(l) => l.places.push(c.at),
                    None => cuts.push(loose::Loose { what, breaks: false, places: vec![c.at] }),
                }
            }
            cuts.sort_by_key(|l| std::cmp::Reverse(l.places.len()));
            cuts.truncate(8);
            found.loose.splice(0..0, cuts);
            let loose = found.loose.clone();
            let p = app.project()?;
            if p.limits.stable && loose.iter().any(|l| l.breaks) {
                let l: Vec<_> = loose.into_iter().filter(|l| l.breaks).collect();
                bail!("Nothing was placed, because this project is update safe and these would break, fall or change:\n{}\nGive them proper support, or find another way to get the same look.{}", loose::lines(&l).join("\n"), hold(&reg, &o.world, &l, p.limits.survival));
            }
            let tick = |n: &str| if std::env::var_os("AIB_TIME").is_some() { eprintln!("{n}: {:?}", t.elapsed()) };
            tick("checks");
            let hold = hold(&reg, &o.world, &loose, p.limits.survival);
            tick("hold");
            // Only what this edit broke, since a build in progress differs from its plan anyway.
            let mut strayed: Vec<String> = plan.filter(|_| changed).map_or(vec![], |b| {
                let old = b.compare(&reg, &before);
                b.compare(&reg, &o.world).into_iter().filter(|l| l.contains(" blocked by ") || l.contains(" in the way ")).filter(|l| !old.contains(l)).collect()
            });
            if let Some(m) = p.map.as_ref().filter(|_| changed) {
                let old = m.compare(&reg, &before);
                // The numbers move with every edit, but the problem was already reported.
                let plain = |l: &String| l.chars().filter(|c| !c.is_ascii_digit()).collect::<String>();
                let old: Vec<String> = old.iter().map(plain).collect();
                strayed.extend(m.compare(&reg, &o.world).into_iter().filter(|l| !old.contains(&plain(l))));
                tick("map");
            }
            let locked = p.locks != o.locks;
            p.locks = o.locks;
            if locked && !changed {
                p.save(&reg)?;
            }
            if changed {
                p.heads.extend(o.brought);
                p.commit(a.label.as_deref().unwrap_or("build"), o.world);
                p.save(&reg)?;
                tick("save");
            }
            let mut s = saved + &if changed { format!("Placed {} blocks", o.placed) } else { "Nothing changed".into() };
            if let Some((lo, hi)) = o.bounds {
                s += &format!(" from {} to {}", at(lo), at(hi));
                app.last_edit = o.bounds;
            }
            if o.connected > 0 {
                s += &format!(", joined {}", o.connected);
            }
            for (n, what) in [(o.added, "entities added"), (o.removed, "entities removed"), (o.barriers, "barriers for collision"), (o.shulkers, "shulkers for collision")] {
                if n > 0 {
                    s += &format!(", {n} {what}");
                }
            }
            s += &format!(" ({} ms).", t.elapsed().as_millis());
            if !o.output.is_empty() {
                s += &format!("\n{}", o.output);
            }
            for n in &o.notes {
                s += &format!("\n{n}");
            }
            // Every one of these costs the server or players something.
            let count = |f: &dyn Fn(&str) -> bool| app.project.as_ref().map_or(0, |p| p.world.entities().filter(|e| f(&e.kind)).count());
            let (shulkers, displays) = (count(&|k| k == "shulker"), count(&|k| k.ends_with("_display")));
            if changed && o.shulkers > 0 && shulkers > 60 {
                s += &format!("\nThe build now has {shulkers} collision shulkers, which can cause lag. Line solid pieces up with the block grid so they use barriers, cover groups with one collision() box, and leave small decoration without any.");
            }
            if changed && o.added > 0 && displays > 1500 {
                s += &format!("\nThe build now has {displays} displays, which can slow players' games down. Use fewer, larger ones, and real blocks where they fit.");
            }
            if o.ghosts > 0 {
                s += &format!("\n{} large block displays have no collision. Give those that players would walk on or into solid=true, or cover several with collision().", o.ghosts);
            }
            s += &question(&loose, &hold);
            if !strayed.is_empty() {
                s += &format!("\nThis edit goes against the plan:\n- {}\nMove it, or change the plan with the blueprint or map tool.", strayed.join("\n- "));
            }
            let mut out = vec![ContentBlock::text(s)];
            let own = app.project_notes();
            out.extend(app.notes.changed(own.as_deref()).map(ContentBlock::text));
            // Someone who chose the views is checking one thing, so the extras stay short.
            let aimed = a.render.is_some();
            let views = a.render.unwrap_or_else(|| if changed { vec!["iso".into(), "northwest".into()] } else { vec![] });
            if !views.is_empty() {
                // The blocks are already placed, so a failed picture must not look like a failed build.
                match picture(app, RenderArgs { views: Some(views), focus: None, inside: None, tour: None, fronts: None, paths: None, together: None, fullbright: None, compare: None, hide: None, region: None, cut: None, labels: None, width: None, height: None, style: None, sun: None }) {
                    Ok(p) => out.extend(p),
                    Err(e) => out.push(ContentBlock::text(format!("No picture: {e:#}"))),
                }
                match interior(app, o.bounds, Some(&before), if aimed || o.placed < 200 { 1 } else { 3 }) {
                    Ok(p) => out.extend(p),
                    Err(e) => out.push(ContentBlock::text(format!("No interior picture: {e:#}"))),
                }
                if changed {
                    match closer(app, &found, &before) {
                        Ok(p) => out.extend(p),
                        Err(e) => out.push(ContentBlock::text(format!("No close-ups: {e:#}"))),
                    }
                }
            }
            Ok(out)
        })
        .await
    }

    #[tool(description = "Picture the build as it would look in the game. Ask for several views at once to check it from all sides.")]
    async fn render(&self, Parameters(a): Parameters<RenderArgs>) -> CallToolResult {
        self.run(move |app| picture(app, a)).await
    }

    #[tool(description = "Look up exact blocks: at a position, at a pixel of the last picture, counts in an area, or one layer as a text map.")]
    async fn inspect(&self, Parameters(a): Parameters<InspectArgs>) -> CallToolResult {
        self.run(move |app| {
            if let Some([x, y]) = a.pixel {
                return text(match view::pick(app, x, y)? {
                    Some((p, s)) => format!("{} at {}", app.assets.registry.format_short(s), at(p)),
                    None => "Nothing there.".into(),
                });
            }
            if let Some(n) = a.function {
                let p = app.project()?;
                return text(p.functions.get(&n).cloned().with_context(|| format!("no function named \"{n}\". Saved: {}", functions(p)))?);
            }
            if let Some(l) = a.intended {
                return text(intend(app, l)?);
            }
            let world = app.project()?.world.clone();
            let reg = &app.assets.registry;
            if let Some(stops) = a.walk {
                let stops: Vec<IVec3> = stops.into_iter().map(IVec3::from).collect();
                return text(ways::walk(reg, &app.assets.models, &world, &stops)?);
            }
            if a.loose == Some(true) {
                let mut found = checks::find(reg, &app.assets.models, &world, None);
                let kept = settle(app.project.as_ref().unwrap(), &mut found.loose);
                let differs = strays(app.project.as_ref().unwrap(), reg, &world);
                let differs = if differs.is_empty() { String::new() } else { format!("\n\nWhere the build differs from its plan:\n- {}", differs.join("\n- ")) };
                let mut access = ways::access(reg, &app.assets.models, &world);
                if let Some(m) = &app.project.as_ref().unwrap().map {
                    access.extend(routes::bare(reg, &world, m));
                }
                let differs = if access.is_empty() { differs } else { format!("\n\nGetting around:\n- {}{differs}", access.join("\n- ")) };
                let dull = plain::find(reg, &world, None);
                let differs = kept + &differs;
                let differs = if dull.is_empty() { differs } else { format!("{differs}\n\nThe plainest parts of the build:\n{}", plain::lines(&dull, 12).join("\n")) } + &uncompared(app);
                if found.loose.is_empty() {
                    return text(format!("Nothing would break, fall or change when it updates, and nothing looks like a slip.{differs}"));
                }
                let spots = checks::flagged(reg, &world, &found, 9);
                let mut out = vec![ContentBlock::text(loose::lines(&found.loose).join("\n") + &differs)];
                out.push(png(view::closeups(app, &world, &spots)?)?);
                return Ok(out);
            }
            if let Some(p) = a.at {
                return text(match world.piece_at(p.into()) {
                    aib_core::world::MAIN => reg.format_state(world.get(p.into())),
                    n => format!("{} in piece \"{n}\"", reg.format_state(world.get(p.into()))),
                });
            }
            let Some((mut lo, mut hi)) = world.bounds() else { return text("The build is empty.") };
            if let Some(r) = a.area {
                let (l, h) = corners(r);
                (lo, hi) = (lo.max(l), hi.min(h));
            }
            if lo.cmpgt(hi).any() {
                return text("No blocks there.");
            }
            if let Some(y) = a.layer {
                let size = hi - lo + 1;
                if size.x > 160 || size.z > 160 {
                    bail!("that layer is {}x{}; pass an area up to 160 blocks wide", size.x, size.z);
                }
                return text(layer(app, &world, lo, hi, y));
            }
            let total: i64 = (hi - lo + 1).as_i64vec3().element_product();
            if total > 100_000_000 {
                bail!("that area is too large; pass a smaller one");
            }
            let counts = catalog::count(app, iter_box(lo, hi).map(|p| world.get(p)));
            let mut kinds = std::collections::BTreeMap::new();
            world.entities().filter(|e| e.cell().cmpge(lo).all() && e.cell().cmple(hi).all()).for_each(|e| *kinds.entry(e.kind.clone()).or_insert(0) += 1);
            let entities = if kinds.is_empty() { String::new() } else { format!("\nEntities: {}", kinds.iter().map(|(k, n)| format!("{n} {k}")).collect::<Vec<_>>().join(", ")) };
            text(format!("{} to {}\n{}{entities}", at(lo), at(hi), counts.iter().take(60).map(|(n, c)| format!("{c} {n}")).collect::<Vec<_>>().join("\n")))
        })
        .await
    }

    #[tool(description = "Find blocks by name or color. Lists each block's average color, and its properties when few match.")]
    async fn blocks(&self, Parameters(a): Parameters<BlocksArgs>) -> CallToolResult {
        self.run(move |app| text(catalog::search(app, a.query.as_deref(), a.color.as_deref(), a.full.unwrap_or(false), a.limit.unwrap_or(30).min(300))?)).await
    }

    #[tool(description = "Undo and redo steps, or save and restore named checkpoints. History lasts while the project is open.")]
    async fn history(&self, Parameters(a): Parameters<HistoryArgs>) -> CallToolResult {
        self.run(move |app| {
            let reg = app.assets.registry.clone();
            let p = app.project()?;
            let mut done = vec![];
            match a.action {
                HistoryAction::Undo => done.extend((0..a.steps.unwrap_or(1)).map_while(|_| p.step_back())),
                HistoryAction::Redo => done.extend((0..a.steps.unwrap_or(1)).map_while(|_| p.step_forward())),
                HistoryAction::Checkpoint => {
                    let name = a.name.context("name is needed")?;
                    p.checkpoints.retain(|c| c.label != name);
                    p.checkpoints.push(aib_build::project::Step { label: name.clone(), world: p.world.clone() });
                    return text(format!("Saved checkpoint \"{name}\"."));
                }
                HistoryAction::Restore => {
                    let name = a.name.context("name is needed")?;
                    let w = p.checkpoints.iter().find(|c| c.label == name).with_context(|| format!("no checkpoint named \"{name}\""))?.world.clone();
                    p.commit(&format!("restore {name}"), w);
                    p.save(&reg)?;
                    return text(format!("Restored \"{name}\"."));
                }
                HistoryAction::List => {
                    let names = |v: &[aib_build::project::Step]| v.iter().rev().take(20).map(|s| s.label.clone()).collect::<Vec<_>>().join(", ");
                    return text(format!("Undo: {}\nRedo: {}\nCheckpoints: {}", names(&p.undo), names(&p.redo), names(&p.checkpoints)));
                }
            }
            p.save(&reg)?;
            text(if done.is_empty() { "Nothing left to change.".into() } else { format!("Done: {}", done.join(", ")) })
        })
        .await
    }

    #[tool(description = "Read or change the user's style notes. Add one when the user states a lasting preference, for every project or only the open one. To reword a note, remove it and add the new version.")]
    async fn notes(&self, Parameters(a): Parameters<NotesArgs>) -> CallToolResult {
        self.run(move |app| {
            let own = app.project_notes();
            let path = || match a.scope.as_ref().context("scope is needed: general or project")? {
                NotesScope::General => Ok(app.notes.general()),
                NotesScope::Project => own.clone().context("no project is open; use the project tool to create or open one"),
            };
            let note = a.text.as_deref().unwrap_or("");
            let done = match a.action {
                NotesAction::Read => String::new(),
                NotesAction::Add => {
                    notes::add(&path()?, note)?;
                    "Added.\n".into()
                }
                NotesAction::Remove => format!("Removed \"{}\".\n", notes::remove(&path()?, note)?),
            };
            let all = app.notes.show(own.as_deref());
            text(done + if all.is_empty() { "There are no style notes." } else { &all })
        })
        .await
    }

    #[tool(description = "The user's library of example builds they want to match in quality. Search it before planning a build, view the two or three closest, and view them again to compare during the final review. When the user gives you a picture as an example, add it.")]
    async fn references(&self, Parameters(a): Parameters<ReferencesArgs>) -> CallToolResult {
        self.run(move |app| find_references(app, a)).await
    }

    #[tool(description = "Save the build as a schematic to paste into a Minecraft world, or as a new world of its own.")]
    async fn export(&self, Parameters(a): Parameters<ExportArgs>) -> CallToolResult {
        self.run(move |app| {
            let reg = app.assets.registry.clone();
            let p = app.project()?;
            let name = a.name.unwrap_or_else(|| p.name.clone());
            aib_build::project::valid_name(&name).context("bad file name")?;
            let world = view::Hidden::parse(&p.world, &a.hide.unwrap_or_default())?.leave_out(&p.world);
            if let FileFormat::World = a.format {
                let o = aib_build::level::Options { ground: a.ground, spawn: a.spawn.map(IVec3::from) };
                let (path, how) = crate::files::export_world(&reg, &world, &p.heads, &name, &o, p.limits.version.as_deref(), a.folder.as_deref())?;
                return text(format!("Saved the world folder {}\n{} blocks, {} entities. {how}{}", path.display(), world.count(), world.entities().count(), crate::files::ticking(&world)));
            }
            let format = match a.format {
                // The plugin's own folder gives away which one will paste it.
                FileFormat::Schem if a.folder.as_ref().is_some_and(|f| f.to_string_lossy().contains("FastAsyncWorldEdit")) => aib_build::export::Format::Fawe,
                FileFormat::Schem => aib_build::export::Format::Schem,
                FileFormat::Fawe => aib_build::export::Format::Fawe,
                FileFormat::Litematic => aib_build::export::Format::Litematic,
                FileFormat::World => unreachable!(),
            };
            let (path, origin, e) = crate::files::export(&reg, &world, &p.heads, &name, format, a.paste_from.map(IVec3::from), p.limits.version.as_deref(), a.folder.as_deref())?;
            let breaking = crate::files::breaking(&reg, &world);
            let pieces: Vec<String> = world.pieces().into_iter().map(|p| p.0).collect();
            text(format!("Saved {}\n{}x{}x{}, {} blocks, {} entities. Pieces: {}. Pastes from {}.\n{}", path.display(), e.size.x, e.size.y, e.size.z, world.count(), e.entities, pieces.join(", "), at(origin), crate::files::how(&path, format, &e, breaking) + crate::files::ticking(&world)))
        })
        .await
    }

    #[tool(description = "Bring in a .schem or .litematic file, or part of a Minecraft world, so it can be viewed, changed and built on like any build. A world is only read, never changed: give its folder, such as one in .minecraft/saves, and which part.")]
    async fn import(&self, Parameters(a): Parameters<ImportArgs>) -> CallToolResult {
        self.run(move |app| {
            let reg = app.assets.registry.clone();
            let path = std::path::Path::new(&a.path);
            if let Some(dir) = aib_build::save::folder(path) {
                return import_world(app, &dir, &a);
            }
            if path.is_dir() {
                bail!("{} is not a world: it has no level.dat", path.display());
            }
            if a.center.is_some() || a.radius.is_some() || a.area.is_some() || a.lowest.is_some() {
                bail!("`center`, `radius`, `area` and `lowest` are for worlds; a schematic is always brought in whole");
            }
            let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
            let file = aib_build::import::read(&reg, &bytes)?;
            let corner = IVec3::from(a.at.unwrap_or_default());
            let made = if let Some(name) = &a.project {
                let mut p = Project::new(&app.projects, name)?;
                if p.path.exists() {
                    bail!("a project named \"{name}\" already exists; pick another name");
                }
                aib_build::import::place(&file.world, &mut p.world, corner, None)?;
                p.save(&reg)?;
                app.project = Some(p);
                format!("Imported into a new project, \"{name}\"")
            } else {
                let stem: String = path.file_stem().unwrap_or_default().to_string_lossy().chars().take(40).collect();
                let piece = a.piece.unwrap_or(stem);
                let p = app.project()?;
                let mut world = p.world.clone();
                aib_build::import::place(&file.world, &mut world, corner, Some(&piece))?;
                p.commit(&format!("import {piece}"), world);
                p.save(&reg)?;
                format!("Added to the project in piece \"{piece}\"")
            };
            let (lo, hi) = file.world.bounds().context("the file has no blocks this app knows")?;
            let s = format!("{made}: {} blocks from {} to {}.", file.world.count(), at(corner), at(corner + hi - lo));
            imported(app, s, &file.skipped)
        })
        .await
    }

    #[tool(description = "Open the viewer window on the user's screen. It shows the open project and updates as you build. Use it when the user asks to see or walk around a build themselves.")]
    async fn viewer(&self) -> CallToolResult {
        self.run(move |app| {
            let mut c = std::process::Command::new(std::env::current_exe()?);
            c.arg("view");
            if let Some(p) = &app.project {
                c.arg(&p.name);
            }
            // The viewer must not write into this server's message stream.
            c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            #[cfg(windows)]
            std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // no console window
            c.spawn()?;
            text("The viewer is opening. It takes a few seconds.")
        })
        .await
    }

    #[tool(description = "How to write build scripts, with every function, plus building advice. Read once per session.")]
    async fn guide(&self) -> CallToolResult {
        CallToolResult::success(vec![ContentBlock::text(crate::prompts::guide())])
    }
}

#[tool_handler]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_instructions(crate::prompts::instructions())
    }
}

fn at(p: IVec3) -> String {
    format!("({}, {}, {})", p.x, p.y, p.z)
}

fn corners(r: [i32; 6]) -> (IVec3, IVec3) {
    let (a, b) = (IVec3::new(r[0], r[1], r[2]), IVec3::new(r[3], r[4], r[5]));
    (a.min(b), a.max(b))
}

/// Points out where invisible barriers could hold blocks that are meant to float.
fn hold(reg: &aib_core::Registry, world: &aib_core::World, l: &[loose::Loose], survival: bool) -> String {
    let spots = if survival { vec![] } else { loose::barriers(reg, world, l) };
    if spots.is_empty() {
        return String::new();
    }
    let list: Vec<String> = spots.iter().take(12).map(|(p, what)| format!("({}, {}, {}) for {what}", p.x, p.y, p.z)).collect();
    format!("\nWhere floating is the look you want, an invisible barrier holds it: {}{}.", list.join(", "), if spots.len() > list.len() { ", ..." } else { "" })
}

/// Asks whether loose blocks were meant.
fn question(l: &[loose::Loose], hold: &str) -> String {
    let (breaks, floats): (Vec<_>, Vec<_>) = l.iter().cloned().partition(|l| l.breaks);
    let mut s = String::new();
    if !breaks.is_empty() {
        s += &format!("\nThis edit places blocks that will break, fall or change as soon as they update. Did you mean to?\n{}", loose::lines(&breaks).join("\n"));
        s += hold;
    }
    if !floats.is_empty() {
        s += &format!("\nThis edit leaves things that look like slips. Did you mean them?\n{}", loose::lines(&floats).join("\n"));
    }
    if !s.is_empty() {
        s += "\nFix each one that is not a deliberate part of the design. Mark the ones that are with inspect and `intended`, and they are not brought up again.";
    }
    s
}

/// Looks up pieces by name.
/// Differences from both plans.
fn strays(p: &aib_build::Project, reg: &aib_core::Registry, world: &aib_core::World) -> Vec<String> {
    let mut out = p.plan.as_ref().map_or(vec![], |l| l.build().compare(reg, world));
    out.extend(p.map.as_ref().map_or(vec![], |m| m.compare(reg, world)));
    out
}

/// What scripts can call in this project.
fn functions(p: &aib_build::Project) -> String {
    let l: Vec<String> = p.functions.iter().map(|(n, c)| aib_build::library::signature(n, c)).collect();
    if l.is_empty() { "none".into() } else { l.join(", ") }
}

fn status(app: &mut App) -> Reply {
    let reg = app.assets.registry.clone();
    let p = app.project()?;
    let mode = p.limits.describe();
    let world = p.world.clone();
    let mut found = checks::find(&reg, &app.assets.models, &world, None).loose;
    settle(app.project()?, &mut found);
    let count = |breaks: bool| found.iter().filter(|l| l.breaks == breaks).map(|l| l.places.len()).sum::<usize>();
    let said: Vec<String> = [(count(true), "would break when blocks update"), (count(false), "may be slips, unless you meant them")].iter().filter(|(n, _)| *n > 0).map(|(n, w)| format!("{n} {w}")).collect();
    let loose = if said.is_empty() { String::new() } else { format!("\nWorth checking: {}. inspect with loose=true lists them.", said.join("; ")) };
    let p = app.project()?;
    let pieces = p.world.pieces();
    let pieces = if pieces.len() < 2 { String::new() } else { format!("\nPieces: {}", pieces.iter().map(|(n, b, e)| format!("{n} ({b} blocks{})", if *e > 0 { format!(", {e} entities") } else { String::new() })).collect::<Vec<_>>().join(", ")) };
    let mut mode = mode;
    if !p.functions.is_empty() {
        mode += &format!("\nSaved functions: {}", functions(p));
    }
    if !p.locks.is_empty() {
        mode += &format!("\nLocked pieces: {}", p.locks.iter().map(|(n, a)| if *a > 0 { format!("{n} (and {a} above)") } else { n.clone() }).collect::<Vec<_>>().join(", "));
    }
    text(match p.world.bounds() {
        Some((lo, hi)) => {
            let s = hi - lo + 1;
            format!("{}: {} blocks, {}x{}x{} (x, y, z), from {} to {}.{mode}{pieces}{loose}", p.name, p.world.count(), s.x, s.y, s.z, at(lo), at(hi))
        }
        None => format!("{}: empty.{mode}", p.name),
    })
}

/// Pictures of the floors inside, and any holes in them. With `before`, only floors that changed.
fn interior(app: &mut App, area: Option<(IVec3, IVec3)>, before: Option<&aib_core::World>, most: usize) -> Reply {
    let world = app.project()?.world.clone();
    let (floors, mut openings) = inside::find(&app.assets.registry, &world, area);
    let mut floors = inside::storeys(floors);
    let rooms = !floors.is_empty();
    if !rooms {
        // Stalls and open halls have no rooms, but what is under their roof matters as much.
        floors = inside::storeys(inside::sheltered(&app.assets.registry, &world, area));
    }
    if let Some(b) = before {
        floors.retain(|f| inside::touched(f, b, &world));
        openings.retain(|o| floors.iter().any(|f| f.y == o.lo.y && (f.lo - 1).cmple(o.hi).all() && (f.hi + 1).cmpge(o.lo).all()));
    }
    let path = app.project()?.path.clone();
    let unplanned = before.is_some() && rooms && !floors.is_empty() && app.project()?.plan.is_none() && app.unplanned.insert(path);
    let mut left_out = vec![];
    if floors.len() > most {
        // Keep the largest, still lowest first.
        let mut sizes: Vec<usize> = floors.iter().map(|f| f.cells.len()).collect();
        sizes.sort_unstable_by(|a, b| b.cmp(a));
        let mut kept = 0;
        floors.retain(|f| {
            let keep = f.cells.len() >= sizes[most - 1] && kept < most;
            kept += usize::from(keep);
            if !keep {
                left_out.push(format!("y={} at x {} to {}, z {} to {}", f.y - 1, f.lo.x, f.hi.x, f.lo.z, f.hi.z));
            }
            keep
        });
    }
    let mut out = vec![];
    if !floors.is_empty() {
        out.push(png(view::interior(app, &floors)?)?);
    }
    if !left_out.is_empty() {
        left_out.truncate(12);
        out.push(ContentBlock::text(format!("Floors not pictured (use render with inside and a region): {}", left_out.join("; "))));
    }
    out.extend(inside::describe(&openings).map(ContentBlock::text));
    if unplanned {
        out.push(ContentBlock::text("This build has rooms but no blueprint. Draw one for each kind of building with the blueprint tool, then start it from raise_plan{}: its walls meet, its doors open onto floors, and its stairs reach both ends. If these rooms are staying as they are, check in the floor plans that every inner wall reaches the wall it runs to, and that every doorway is level with the floor on both sides or has a step."));
    }
    Ok(out)
}

/// Close-ups of what an edit got wrong, then of the finest detail it added.
fn closer(app: &mut App, found: &checks::Found, before: &aib_core::World) -> Reply {
    let world = app.project()?.world.clone();
    let reg = app.assets.registry.clone();
    let mut spots = checks::flagged(&reg, &world, found, 6);
    let dull = plain::find(&reg, &world, Some(before));
    // Mistakes first, but always leave room for the plainest part.
    if !dull.is_empty() {
        spots.truncate(5);
        let room = (6 - spots.len()).min(2);
        spots.extend(plain::spots(&world, &dull[..dull.len().min(room)]));
    }
    let room = 6 - spots.len();
    let near = |s: &checks::Spot, all: &[checks::Spot]| all.iter().any(|o| o.area.0.distance_squared(s.area.0) < 25);
    let more: Vec<_> = checks::detailed(&reg, &world, Some(before), 8).into_iter().filter(|s| !near(s, &spots)).take(room).collect();
    spots.extend(more);
    let marked = spots.iter().any(|s| !s.marks.is_empty());
    let mut said = String::from(if marked { "Close-ups, with likely mistakes outlined in red:" } else { "Close-ups of the new work:" });
    if !dull.is_empty() {
        said = format!("The plainest parts of this edit, worth another pass before it counts as finished:\n{}\nSteepen or flare a roof, trim its edges, mix close materials and add dormers or a crest; give a wall posts, recesses or openings.\n\n{said}", plain::lines(&dull, 4).join("\n"));
    }
    let mut out = if spots.is_empty() { vec![] } else { vec![ContentBlock::text(said), png(view::closeups(app, &world, &spots)?)?] };
    // On a map, the wide views show a landmark as a few pixels.
    let Some((lo, hi)) = world.bounds() else { return Ok(out) };
    let wide = (hi - lo).max_element();
    let mut changed = plain::landmarks(&reg, &world, Some(before));
    changed.retain(|l| (l.2.1 - l.2.0).max_element() * 8 < wide * 5);
    changed.truncate(2);
    if !changed.is_empty() {
        let (note, img) = fronts(app, &world, &changed)?;
        out.push(ContentBlock::text(format!("Up close from the front, and as players on the path see it: {}.{note} Judge each part against the best part beside it, and statues by the view from the path.", changed.iter().map(|l| l.1.as_str()).collect::<Vec<_>>().join(", "))));
        out.push(png(img)?);
    }
    if wide > 60 {
        let all = plain::objects(&reg, &world, Some(before));
        let mut new: Vec<&plain::Object> = all.iter().filter(|o| o.new >= 150).collect();
        new.sort_by_key(|o| std::cmp::Reverse(o.new));
        if !new.is_empty() {
            let more = new.len().saturating_sub(4);
            new.truncate(4);
            out.extend(company(app, &world, &new, &all, more)?);
        }
    }
    Ok(out)
}

/// Objects among their neighbours, with what to ask about them.
fn company(app: &mut App, world: &aib_core::World, l: &[&plain::Object], all: &[plain::Object], more: usize) -> Reply {
    let map = app.project()?.map.clone();
    let lines: Vec<String> = l
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let purpose = map.as_ref().and_then(|m| m.items.iter().find(|i| i.name.eq_ignore_ascii_case(&o.name))).and_then(|i| i.purpose.as_ref()).map(|p| format!(", for \"{p}\"")).unwrap_or_default();
            let c = (o.area.0 + o.area.1) / 2;
            format!("{}. {} at ({}, {}, {}){purpose}. Around it: {}", i + 1, o.name, c.x, o.area.0.y, c.z, plain::around(o, all, map.as_ref()))
        })
        .collect();
    let more = if more > 0 { format!("\n{more} more were built; render with together=1 shows them all.") } else { String::new() };
    let said = format!("In their surroundings, each in a yellow box:\n{}{more}\nPicture this place on an ordinary day and tell each one's story: who uses it, from which side they come, what it is doing right now, and what happens next. If its position, direction, size or a neighbour gets in the way of that story, change it. Copies need their own answer.", lines.join("\n"));
    Ok(vec![ContentBlock::text(said), png(view::together(app, world, l)?)?])
}

/// Landmarks from the front, and as players on the paths see them, with a note on any they cannot see.
fn fronts(app: &mut App, world: &aib_core::World, l: &[(u8, String, (IVec3, IVec3), usize)]) -> Result<(String, image::RgbaImage)> {
    let map = app.project()?.map.clone();
    let reg = app.assets.registry.clone();
    let mut hidden = vec![];
    let shots: Vec<_> = l
        .iter()
        .map(|(_, n, area, _)| {
            let front = map.as_ref().and_then(|m| m.items.iter().find(|i| i.name.eq_ignore_ascii_case(n))).and_then(|i| i.facing);
            let path = plain::seen_from(&reg, world, map.as_ref(), *area);
            if path.is_some_and(|p| !p.1) {
                hidden.push(format!("\"{n}\""));
            }
            view::Portrait { name: n.clone(), area: *area, front, path: path.map(|p| p.0) }
        })
        .collect();
    let note = if hidden.is_empty() { String::new() } else { format!(" Something blocks the view of {} from the paths near it.", hidden.join(", ")) };
    Ok((note, view::portraits(app, world, &shots)?))
}

fn png(img: image::RgbaImage) -> Result<ContentBlock> {
    let mut png = vec![];
    image::DynamicImage::ImageRgba8(img).to_rgb8().write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)?;
    Ok(ContentBlock::image(base64::prelude::BASE64_STANDARD.encode(png), "image/png"))
}

/// Adds how a function is called to an error about what was passed to it.
fn usage(e: anyhow::Error) -> anyhow::Error {
    let said = format!("{e:#}");
    let Some(line) = said.split_once("That line: ").map(|l| l.1).filter(|_| said.contains("bad argument")) else { return e };
    let guide = crate::prompts::guide();
    let called: Vec<&str> = guide
        .split('`')
        .skip(1)
        .step_by(2)
        .filter(|c| c.split_once('(').is_some_and(|(n, _)| {
            let at = line.find(&format!("{n}("));
            !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && at.is_some_and(|i| !line[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_'))
        }))
        .take(4)
        .collect();
    if called.is_empty() { e } else { anyhow::anyhow!("{said}\nFrom the guide: {}", called.join("; ")) }
}

const MEND: &str = "Send only the fix, as edits=[{find, replace}] without a script, and it runs again";

/// Works out which script to run and which functions to save from edits to earlier ones.
fn revise(app: &mut App, a: &mut BuildArgs) -> Result<()> {
    let path = app.project()?.path.clone();
    let change = |code: &str, e: &Edit, what: &str| -> Result<String> {
        match code.matches(&e.find).count() {
            _ if e.find.is_empty() => bail!("find is empty"),
            1 => Ok(code.replacen(&e.find, &e.replace, 1)),
            0 => bail!("{what} does not contain \"{}\"", e.find),
            n => bail!("{what} contains \"{}\" {n} times; include more of the text around it", e.find),
        }
    };
    let (own, script): (Vec<&Edit>, Vec<&Edit>) = a.edits.iter().partition(|e| e.function.is_some());
    for e in own {
        let n = e.function.as_ref().unwrap();
        let p = app.project.as_ref().unwrap();
        let code = a.functions.get(n).or_else(|| p.functions.get(n)).with_context(|| format!("no function named \"{n}\". Saved: {}", functions(p)))?;
        let code = change(code, e, n)?;
        a.functions.insert(n.clone(), code);
    }
    if !script.is_empty() || a.again == Some(true) {
        if !a.script.trim().is_empty() {
            bail!("edits and again are for the last script; leave script out");
        }
        let mut code = app.draft.as_ref().filter(|d| d.0 == path).map(|d| d.1.clone()).context("no script has run in this project since AIBuilder started; send it whole")?;
        for e in script {
            code = change(&code, e, "the last script")?;
        }
        a.script = code;
    }
    if !a.script.trim().is_empty() {
        app.draft = Some((path, a.script.clone()));
    }
    Ok(())
}

/// The kind of a finding, without its numbers, which move with every edit.
fn kind(what: &str) -> String {
    what.chars().filter(|c| !c.is_ascii_digit()).collect::<String>().trim().into()
}

/// Leaves out findings marked as deliberate, and lists those.
fn settle(p: &Project, l: &mut Vec<loose::Loose>) -> String {
    let mut said = vec![];
    for x in l.iter_mut().filter(|x| !x.breaks) {
        let k = kind(&x.what);
        x.places.retain(|at| match p.intended.iter().find(|i| i.what == k && IVec3::from(i.at) == *at) {
            Some(i) => {
                said.push(format!("{} at ({}, {}, {}): {}", x.what, at.x, at.y, at.z, i.why));
                false
            }
            None => true,
        });
    }
    l.retain(|x| !x.places.is_empty());
    if said.is_empty() { said.concat() } else { format!("\n\nMarked as deliberate:\n- {}", said.join("\n- ")) }
}

fn intend(app: &mut App, l: Vec<Intended>) -> Result<String> {
    let reg = app.assets.registry.clone();
    let world = app.project()?.world.clone();
    let found = checks::find(&reg, &app.assets.models, &world, None).loose;
    let mut said = vec![];
    for i in l {
        if i.why.trim().len() < 8 {
            bail!("say why the one at {:?} is deliberate", i.at);
        }
        let near = |p: &IVec3| p.distance_squared(i.at.into()) <= 4;
        // The closest finding, since several can lie side by side.
        let far = |x: &loose::Loose| x.places.iter().filter(|p| near(p)).map(|p| p.distance_squared(i.at.into())).min();
        let Some(x) = found.iter().filter(|x| !x.breaks && far(x).is_some()).min_by_key(|x| far(x)) else {
            bail!("nothing is listed at {:?} that can be marked. Use a position from inspect with loose=true", i.at);
        };
        let p = app.project()?;
        for at in x.places.iter().filter(|p| near(p)) {
            p.intended.retain(|o| IVec3::from(o.at) != *at || o.what != kind(&x.what));
            p.intended.push(aib_build::project::Intended { what: kind(&x.what), at: at.to_array(), why: i.why.trim().into() });
        }
        said.push(x.what.clone());
    }
    app.project()?.save(&reg)?;
    Ok(format!("Marked as deliberate: {}", said.join(", ")))
}

/// Reminds that the build was not held against its references yet.
fn uncompared(app: &App) -> String {
    let Some(p) = app.project.as_ref().filter(|p| !app.compared.contains(&p.path)) else { return String::new() };
    let seen: Vec<&str> = app.viewed.iter().filter(|v| v.0 == p.path).map(|v| v.1.as_str()).collect();
    format!("\n\nNot compared with a reference yet. Before finishing, render with compare=\"{}\", and work on the biggest differences.", if seen.is_empty() { "a name from the references tool" } else { seen[0] })
        + &if seen.len() > 1 { format!(" Also viewed: {}.", seen[1..].join(", ")) } else { String::new() }
}

fn picture(app: &mut App, mut a: RenderArgs) -> Reply {
    // Looked up first, so a wrong name costs no picture.
    let other = a.compare.take().map(|n| {
        let known = references::list(&app.references).into_iter().find(|r| r.name == n);
        let path = known.as_ref().map_or_else(|| std::path::PathBuf::from(&n), |r| r.path.clone());
        if !path.is_file() {
            bail!("no reference named \"{n}\", and no picture file at that path");
        }
        Ok((n, known.map_or(String::new(), |r| r.notes), references::jpeg(&references::open(&path)?, 1400)?))
    }).transpose()?;
    app.fullbright = a.fullbright == Some(true);
    if app.fullbright && a.style.is_some_and(|s| s != Style::Game) {
        app.fullbright = false;
        bail!("fullbright only works in the game style");
    }
    let out = pictured(app, a);
    app.fullbright = false;
    let mut out = out?;
    if let Some((n, notes, img)) = other {
        let path = app.project()?.path.clone();
        app.compared.insert(path);
        out.push(ContentBlock::text(format!("The reference, {n}. {notes}\nCompare them in outline, depth, materials, detail and surroundings. Name the three biggest differences in the reference's favor, and work on them unless the brief calls for the difference.")));
        out.push(jpeg(img));
    }
    Ok(out)
}

fn pictured(app: &mut App, a: RenderArgs) -> Reply {
    if a.inside == Some(true) {
        let out = interior(app, a.region.map(corners), None, 4)?;
        return if out.is_empty() { text("No enclosed floors found. Use cut or an eye view to look inside.") } else { Ok(out) };
    }
    if let Some(page) = a.tour {
        let full = app.project()?.world.clone();
        let mut world = view::Hidden::parse(&full, &a.hide.unwrap_or_default())?.leave_out(&full);
        if let Some((lo, hi)) = a.region.map(corners) {
            world = view::clip(&world, lo, hi);
        }
        let mut fine = checks::detailed(&app.assets.registry, &world, None, 10).into_iter();
        let mut dull = plain::spots(&world, &plain::find(&app.assets.registry, &world, None)).into_iter().take(24);
        let mut spots: Vec<checks::Spot> = vec![];
        loop {
            let n = spots.len();
            spots.extend(dull.by_ref().take(3));
            let room = 9 - (spots.len() - n);
            spots.extend(fine.by_ref().take(room));
            if spots.len() == n {
                break;
            }
        }
        let pages = spots.len().div_ceil(9);
        if page == 0 || page > pages {
            bail!("the tour has {pages} pages");
        }
        let img = view::closeups(app, &world, &spots[(page - 1) * 9..(page * 9).min(spots.len())])?;
        return Ok(vec![ContentBlock::text(format!("Tour page {page} of {pages}.")), png(img)?]);
    }
    if let Some(page) = a.together {
        let world = app.project()?.world.clone();
        let all = plain::objects(&app.assets.registry, &world, None);
        // One of each kind first, then the copies.
        let mut count: std::collections::HashMap<&str, usize> = Default::default();
        let mut order: Vec<(usize, &plain::Object)> = all.iter().map(|o| { let n = count.entry(&o.name).or_default(); *n += 1; (*n, o) }).collect();
        order.sort_by_key(|o| o.0);
        let pages = order.len().div_ceil(6);
        if order.is_empty() {
            return text("No separate objects found. Build each thing in a piece with its name.");
        }
        if page == 0 || page > pages {
            bail!("together has {pages} pages");
        }
        let shown: Vec<&plain::Object> = order[(page - 1) * 6..(page * 6).min(order.len())].iter().map(|o| o.1).collect();
        let mut out = vec![ContentBlock::text(format!("Together, page {page} of {pages}."))];
        out.extend(company(app, &world, &shown, &all, 0)?);
        return Ok(out);
    }
    if let Some(page) = a.paths {
        let p = app.project()?;
        let map = p.map.clone().filter(|m| m.items.iter().any(|i| i.kind == aib_build::map::What::Path)).context("there are no paths on the map; add them with the map tool, or use eye views")?;
        let world = p.world.clone();
        let reg = app.assets.registry.clone();
        let all = routes::stops(&reg, &world, &map);
        let pages = all.len().div_ceil(6);
        if all.is_empty() {
            return text("Nothing to stand on was found along the paths. Build the ground first.");
        }
        if page == 0 || page > pages {
            bail!("the paths have {pages} pages");
        }
        let shown = &all[(page - 1) * 6..(page * 6).min(all.len())];
        let at = |v: glam::Vec3| format!("{:.1},{:.1},{:.1}", v.x, v.y, v.z);
        let views = shown.iter().map(|s| format!("eye:{}>{}", at(s.eye), at(s.to))).collect();
        let mut s = format!("Along the paths, page {page} of {pages}: {}.", shown.iter().enumerate().map(|(i, s)| format!("{}. {}", i + 1, s.path)).collect::<Vec<_>>().join(", "));
        let bare = routes::bare(&reg, &world, &map);
        if page == 1 && !bare.is_empty() {
            s += &format!("\n\nNothing to see or use:\n- {}", bare.join("\n- "));
        }
        let mut out = vec![ContentBlock::text(s)];
        out.extend(pictured(app, RenderArgs { views: Some(views), paths: None, labels: Some(false), width: Some(a.width.unwrap_or(1800)), height: Some(a.height.unwrap_or(900)), ..a })?);
        return Ok(out);
    }
    if let Some(page) = a.fronts {
        let world = app.project()?.world.clone();
        let mut all = plain::landmarks(&app.assets.registry, &world, None);
        all.sort_by_key(|l| (l.2.0.z, l.2.0.x));
        let pages = all.len().div_ceil(3);
        if all.is_empty() {
            return text("No piece is a landmark of its own. Build each in a piece with its name, or use views.");
        }
        if page == 0 || page > pages {
            bail!("the fronts have {pages} pages");
        }
        let shown = &all[(page - 1) * 3..(page * 3).min(all.len())];
        let (note, img) = fronts(app, &world, shown)?;
        return Ok(vec![ContentBlock::text(format!("Fronts, page {page} of {pages}: {}.{note}", shown.iter().map(|l| l.1.as_str()).collect::<Vec<_>>().join(", "))), png(img)?]);
    }
    let views = a.views.filter(|v| !v.is_empty()).unwrap_or_else(|| vec!["iso".into(), "northwest".into()]);
    if views.len() > 6 {
        bail!("ask for up to 6 views at once");
    }
    let cut = a
        .cut
        .map(|c| {
            let c = c.replace(' ', "");
            let parsed = c.split_once("<=").map(|(n, v)| (n.to_string(), true, v.to_string())).or_else(|| c.split_once(">=").map(|(n, v)| (n.to_string(), false, v.to_string())));
            let (axis, above, v) = parsed.with_context(|| format!("cannot read cut \"{c}\"; use a form like \"y<=5\""))?;
            Ok::<_, anyhow::Error>((axis.chars().next().context("cut needs an axis")?, above, v.parse::<i32>()?))
        })
        .transpose()?;
    let hidden = view::Hidden::parse(&app.project()?.world, &a.hide.unwrap_or_default())?;
    let style = a.style.unwrap_or(Style::Game);
    let look = (style != Style::Game).then_some((style == Style::Studio, a.sun));
    let width = a.width.unwrap_or(1400).clamp(200, 2000);
    let rows = match views.len() {
        1 | 2 => 1,
        3 | 4 => 2,
        _ => 2,
    };
    let columns = match views.len() {
        1 => 1,
        2..=4 => 2,
        _ => 3,
    };
    let height = a.height.unwrap_or((width / columns * rows * 4 / 5).max(500)).clamp(200, 2000);
    let focus = match a.focus.filter(|f| !f.is_empty()) {
        Some(f) => {
            let world = &app.project()?.world;
            f.iter().map(|n| world.find_piece(n).with_context(|| format!("there is no piece \"{n}\". There are: {}", world.piece_names().skip(1).collect::<Vec<_>>().join(", ")))).collect::<Result<Vec<u8>>>()?
        }
        None => vec![],
    };
    // A camera inside a block sees only its inside, which looks like a broken picture.
    let reg = app.assets.registry.clone();
    let world = hidden.leave_out(&app.project()?.world);
    let stuck: Vec<String> = views
        .iter()
        .filter_map(|v| {
            let eye: Vec<f32> = v.trim().strip_prefix("eye:")?.split('>').next()?.split(',').filter_map(|n| n.trim().parse().ok()).collect();
            let [x, y, z] = eye[..] else { return None };
            let p = glam::Vec3::new(x, y, z).floor().as_ivec3();
            let s = world.get(p);
            reg.info(s).full_cube.then(|| {
                let up = (1..200).find(|d| !reg.info(world.get(p + IVec3::Y * *d)).full_cube);
                format!("The camera at {x},{y},{z} is inside {}.{}", reg.block(s).short(), up.map_or(String::new(), |d| format!(" The space above it is free from y={}.", p.y + d)))
            })
        })
        .collect();
    let img = view::render(app, &view::Options { views, hidden, focus, region: a.region.map(corners), cut, width, height, labels: a.labels, look })?;
    let mut out = vec![png(img)?];
    if !stuck.is_empty() {
        out.insert(0, ContentBlock::text(stuck.join("\n")));
    }
    Ok(out)
}

fn jpeg(bytes: Vec<u8>) -> ContentBlock {
    ContentBlock::image(base64::prelude::BASE64_STANDARD.encode(bytes), "image/jpeg")
}

/// Pictures from the library for the things on a map that have not been looked at yet.
fn examples(app: &App, m: &aib_build::map::Map) -> String {
    use aib_build::map::What;
    let mut paths = 0;
    let mut items: Vec<&aib_build::map::Item> = m.items.iter().collect();
    // Zones are the least particular, so they choose last.
    items.sort_by_key(|i| i.kind == What::Zone);
    let parts: Vec<(String, String)> = items
        .into_iter()
        .filter(|i| i.kind != What::Clear)
        // One or two streets speak for the rest.
        .filter(|i| {
            paths += usize::from(i.kind == What::Path);
            i.kind != What::Path || paths <= 2
        })
        .map(|i| (i.name.clone(), if i.kind == What::Path { format!("{} street path", i.name) } else { i.name.clone() }))
        .collect();
    let all = references::list(&app.references);
    let liked: Vec<&str> = app.viewed.iter().filter(|(p, _)| app.project.as_ref().is_some_and(|q| q.path == *p)).map(|(_, n)| &n[..]).collect();
    let mut found = references::for_parts(&all, &parts, &liked);
    if let Some(p) = &app.project {
        found.retain(|(_, r)| !app.viewed.contains(&(p.path.clone(), r.name.clone())));
    }
    found.truncate(8);
    if found.is_empty() {
        return String::new();
    }
    let l: Vec<String> = found.iter().map(|(n, r)| format!("{n}: {}", r.name)).collect();
    format!("\n\nPictures in the library that may help. View the ones that fit before building or detailing each part:\n- {}", l.join("\n- "))
}

fn find_references(app: &mut App, a: ReferencesArgs) -> Reply {
    let all = references::list(&app.references);
    let names = a.names.unwrap_or_default();
    let line = |r: &references::Reference| format!("{}: {}", r.name, if r.tags.is_empty() { "not described yet; view it, then use describe" } else { &r.tags });
    let get = |n: &String| all.iter().find(|r| r.name == *n).with_context(|| format!("no reference named \"{n}\"; search for the exact name"));
    let one = || match &names[..] {
        [n] => Ok(n),
        _ => bail!("give one name"),
    };
    let (tags, about) = (a.tags.unwrap_or_default(), a.notes.unwrap_or_default());
    match a.action {
        ReferencesAction::Search => {
            if all.is_empty() {
                return text(format!("The library is empty. Pictures go in {}", app.references.display()));
            }
            let Some(query) = a.query.filter(|q| !q.trim().is_empty()) else {
                return text(all.iter().map(line).collect::<Vec<_>>().join("\n"));
            };
            let everything = all.iter().map(line).collect::<Vec<_>>().join("\n");
            let mut found = references::search(references::list(&app.references), &query);
            if found.is_empty() {
                return text(format!("Nothing matches \"{query}\". The library has:\n{everything}"));
            }
            found.truncate(6);
            // One unreadable file must not hide the rest.
            let pictures: Vec<_> = found.par_iter().filter_map(|r| Some((r.name.clone(), references::open(&r.path).ok()?))).collect();
            let sheet = image::DynamicImage::ImageRgba8(view::sheet(app, &pictures)?);
            let mut s = found.iter().map(line).collect::<Vec<_>>().join("\n");
            let near = references::closer(&all, &found.iter().map(|r| &r.name[..]).collect::<Vec<_>>());
            if !near.is_empty() {
                s += "\n\nThese show parts of such places up close, for the detail between and on the buildings. View the ones that fit:\n";
                s += &near.into_iter().map(line).collect::<Vec<_>>().join("\n");
            }
            Ok(vec![ContentBlock::text(s), jpeg(references::jpeg(&sheet, 2000)?)])
        }
        ReferencesAction::View => {
            if names.is_empty() || names.len() > 3 {
                bail!("give 1 to 3 names");
            }
            let mut out = vec![];
            for r in names.iter().map(get).collect::<Result<Vec<_>>>()? {
                if let Some(p) = &app.project {
                    let v = (p.path.clone(), r.name.clone());
                    if !app.viewed.contains(&v) {
                        app.viewed.push(v);
                    }
                }
                out.push(ContentBlock::text(format!("{}\n{}", line(r), r.notes)));
                out.push(jpeg(references::jpeg(&references::open(&r.path)?, 1400)?));
            }
            Ok(out)
        }
        ReferencesAction::Add => {
            let path = a.path.context("path is needed")?;
            let name = references::add(&app.references, path.as_ref(), one()?, &tags, &about)?;
            text(format!("Saved as {name}."))
        }
        ReferencesAction::Describe => {
            references::describe(get(one()?)?, &tags, &about)?;
            text("Saved.")
        }
    }
}

/// A letter per block, most common first.
fn layer(app: &App, world: &aib_core::World, lo: IVec3, hi: IVec3, y: i32) -> String {
    let (lo, hi) = (IVec3::new(lo.x, y, lo.z), IVec3::new(hi.x, y, hi.z));
    let key = catalog::count(app, iter_box(lo, hi).map(|p| world.get(p)));
    let letters: Vec<char> = "#abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".chars().collect();
    let letter = |name: &str| key.iter().position(|(n, _)| n == name).map_or('.', |i| letters.get(i).copied().unwrap_or('?'));
    let mut out = format!("y={y}, x {} to {} left to right, z {} to {} top to bottom\n", lo.x, hi.x, lo.z, hi.z);
    for z in lo.z..=hi.z {
        out += &format!("{z:>5} ");
        out.extend((lo.x..=hi.x).map(|x| letter(app.assets.registry.block(world.get(IVec3::new(x, y, z))).short())));
        out.push('\n');
    }
    out += &key.iter().map(|(n, _)| format!("{} {n}", letter(n))).collect::<Vec<_>>().join(", ");
    out
}

pub async fn serve() -> Result<()> {
    let app = Arc::new(Mutex::new(None));
    let (slot, (ready, wait)) = (app.clone(), std::sync::mpsc::channel());
    std::thread::spawn(move || {
        let mut guard = slot.lock().unwrap();
        ready.send(()).ok();
        *guard = Some(App::load().map_err(|e| format!("{e:#}")));
    });
    wait.recv()?; // calls made while loading now wait for the lock
    let service = Server { app }.serve(rmcp::transport::stdio()).await?;
    service.waiting().await?;
    Ok(())
}
