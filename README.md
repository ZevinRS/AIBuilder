# AIBuilder

**Let AI agents design and build in Minecraft blocks, without running Minecraft.**

![A walled city under siege](docs/images/besieged-city.jpg)

AIBuilder is an [MCP](https://modelcontextprotocol.io) server with its own Minecraft renderer. You describe a build, and your AI plans it, builds it with scripts, looks at pictures of the result and fixes what looks wrong. You can watch and walk around in the viewer, then export the build to your world.

It works with Claude, Codex, Gemini, Copilot, Cursor and any other AI app that runs local MCP servers. The builds on this page were made by Claude Opus 5.6 and rendered by AIBuilder. Results depend on the model, so expect simpler builds from less capable ones.

| | |
|---|---|
| ![Pirate bay](docs/images/pirate-bay.jpg) | ![Hades dungeon](docs/images/hades-dungeon.jpg) |
| ![Cliff fishing village](docs/images/fishing-village.jpg) | ![Castle arena](docs/images/castle-arena.jpg) |
| ![Tavern](docs/images/tavern.jpg) | ![The same tavern at night](docs/images/tavern-night.jpg) |

## Why not build in Minecraft itself?

Most Minecraft AI tools control a player or send commands to a running game. AIBuilder leaves the game out until the build is done.

- **The AI can see its work.** After each step it gets pictures from outside, from above with the ceiling off, and from standing height. It can ask for any other angle, cut the build open or follow a path at eye level.
- **It builds in bulk.** One script can shape a hillside or raise a whole street, and a failed script changes nothing. Builds of over two million blocks work.
- **Mistakes get pointed out.** AIBuilder looks for floating blocks, holes in floors, stairs that lead nowhere, blocked doorways, posts that stop short and blocks that would break when they update. It outlines them in close-up pictures.
- **Trying things is safe.** There is undo, and named checkpoints, with no world to damage.
- **Nothing has to be running.** You don't need a server, a mod or an open game. Several agents can work on different builds at the same time.

![Every floor from above, with the ceiling off, from standing height and looking up](docs/images/checks.jpg)
*What the AI sees when it checks the inside of the tavern.*

## Features

- **Rendering that follows the game:** block models, lighting, biome colors, water, banners, signs, player heads, item frames, paintings, armor stands and display entities
- **Shader mode** for finished pictures, with soft shadows, bounced light, golden hour and night
- **Planning tools:** blueprints for rooms, doors and stairs, and maps for large areas
- **Terrain:** hills, cliffs, rivers and caves that blend into what stands on them
- **Ready-made parts** such as roofs, trees, awnings, ships and sails, all adjustable
- **Custom heads and models:** painted player heads, and detailed models made out of display entities
- **Your taste:** keep a library of reference pictures, style notes, and asset packs shared between projects
- **Survival friendly mode** that only allows obtainable blocks
- **Import** `.schem` and `.litematic`
- **Export** `.schem` for WorldEdit and FAWE, `.litematic` for Litematica, or a new world

## Setup

You need:

- Windows 10 or 11 with a graphics card that supports DirectX 12 or Vulkan
- An AI app that runs local MCP servers, with a model that can see images
- A JDK, version 25 or newer, such as [Temurin](https://adoptium.net) or [Corretto](https://aws.amazon.com/corretto/). It is only used during setup.

**1. Download** the zip from the [latest release](https://github.com/ZevinRS/AIBuilder/releases/latest) and unzip it somewhere permanent, such as `C:\AIBuilder`. The program isn't signed, so Windows may warn you the first time you run it.

**2. Run the setup.** Open a terminal in that folder and run:

```
.\aibuilder.exe setup
```

It downloads Minecraft 26.4.1 from Mojang and reads its blocks, models and textures, which takes about a minute. Then it lists the AI apps it finds on your computer and asks which ones should use AIBuilder:

```
Which apps should be able to use AIBuilder?
  1. Claude Code
  2. Codex
  3. VS Code (Copilot)
Numbers such as 1,3, or "all". Press Enter for none:
```

**3. Restart those apps,** or start a new chat in them.

To add more apps later, run `.\aibuilder.exe connect`. If you move the folder, run it again so they find the program.

### Connecting an app yourself

| App | Command, or settings file |
|---|---|
| Claude Code | `claude mcp add --scope user aibuilder -- "C:/AIBuilder/aibuilder.exe" serve` |
| Codex | `codex mcp add aibuilder -- "C:/AIBuilder/aibuilder.exe" serve` |
| Gemini CLI | `gemini mcp add --scope user aibuilder "C:/AIBuilder/aibuilder.exe" serve` |
| VS Code | `%APPDATA%\Code\User\mcp.json`, with `servers` in place of `mcpServers` |
| Claude Desktop | `%APPDATA%\Claude\claude_desktop_config.json` |
| Cursor | `%USERPROFILE%\.cursor\mcp.json` |

Claude Desktop, Cursor and many others use this format:

```json
{
  "mcpServers": {
    "aibuilder": {
      "command": "C:/AIBuilder/aibuilder.exe",
      "args": ["serve"]
    }
  }
}
```

## Usage

Start a new chat in your AI app and ask for something:

> Build a small medieval blacksmith.

> Make a pirate cove with a hidden harbour, 200 blocks wide. Keep it survival friendly.

> Import castle.schem and add a ruined tower on the north side.

> Make the roof steeper and use darker wood.

> Open the viewer.

> Export it as a .schem for 26.3, without the island.

Your AI knows which tools to use. These help:

- **Say what matters to you:** size, style, mood, materials, and what the build is for.
- **Send reference pictures.** Ask it to add the good ones to the library, and later builds can learn from them too.
- **State lasting preferences.** "Always use waxed copper" is saved as a style note.
- **Point at problems.** Select a block in the viewer, press "Copy for chat" and paste it into the chat.

### The viewer

![The viewer](docs/images/viewer.jpg)

Run `aibuilder.exe` or ask your AI to open it. It updates while the build changes. Orbit, fly (`V`) or walk around (`F`), cut away walls and floors, switch on shaders, hide pieces, and export. `F2` copies a 1920x1080 picture to the clipboard.

### Your files

Projects, references, style notes, packs, pictures and exports are in `%APPDATA%\AIBuilder`. Game data is in `%LOCALAPPDATA%\AIBuilder`.

The `prompts` folder next to the program holds the building guide and the ready-made parts. Edit them to change how agents build. New chats use your version.

### Privacy

Builds stay on your computer, apart from what your AI client sends to its model. AIBuilder contacts Mojang for the game data and for player skins you ask for. A custom head is uploaded to [MineSkin](https://mineskin.org) only when you ask to publish it, because Minecraft can only show heads hosted by Mojang.

## How it works

| Part | Built with |
|---|---|
| App and MCP server | [Rust](https://www.rust-lang.org), [rmcp](https://github.com/modelcontextprotocol/rust-sdk) |
| Renderer and shaders | [wgpu](https://wgpu.rs) and WGSL, on DirectX 12 or Vulkan |
| Viewer window | [egui](https://github.com/emilk/egui) |
| Build scripts | [Luau](https://luau.org), sandboxed, through [mlua](https://github.com/mlua-rs/mlua) |
| Game data | A small Java program that runs once and reads block states and models from Minecraft's own code |

| Folder | Contents |
|---|---|
| `crates/core` | Blocks, worlds and game versions |
| `crates/assets` | Setup, models, textures and skins |
| `crates/render` | Meshing, lighting, rendering and shaders |
| `crates/build` | Scripts, terrain, plans, checks, import and export |
| `crates/app` | MCP tools and the viewer |
| `prompts` | The instructions, building guide and ready-made parts agents get |
| [`extractor`](extractor/README.md) | The Java programs that read the game's data, and how to move to a new Minecraft version |
| `tools` | Scripts for making releases and updating data |
| `tests` | An end-to-end test that uses the server as an AI app would |

### Building from source

Install [Rust](https://rustup.rs), the Visual Studio C++ build tools and JDK 25, then:

```
git clone https://github.com/ZevinRS/AIBuilder
cd AIBuilder
cargo build --release -p aibuilder
target\release\aibuilder.exe setup
cargo test --workspace
python tests/mcp_smoke.py target/release/aibuilder.exe target/smoke
```

The tests use the game data, so run the setup first. `python tools/package.py` makes the release zip.

The files in `prompts` are read each time a chat starts, so you can change the guide and the ready-made parts without building again.

## License

[MIT](LICENSE). Use it however you like.

The license covers AIBuilder's own code. Minecraft's files are not included; setup downloads them from Mojang, and the [Minecraft EULA](https://www.minecraft.net/eula) applies to them.

AIBuilder is not an official Minecraft product. It is not approved by or associated with Mojang or Microsoft.
