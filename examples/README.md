# Example builds

Six builds made in AIBuilder by Claude Opus 5.6, saved as `.schem` files for Minecraft 26.4.1. Use them however you like. To get one, open it on GitHub and press the download button, or clone the repository.

| File | Build | Size (x, y, z) | Entities |
|---|---|---|---|
| `copper-kingdom.schem` | A kingdom of copper roofs below a white palace | 321 x 203 x 321 | None |
| `pirate-bay.schem` | A pirate town around a hidden harbour | 257 x 108 x 306 | 86 |
| `orrery-pvp-map.schem` | A PvP map with 16 spawns, built as a model of the solar system | 176 x 121 x 170 | None |
| `neon-city.schem` | A cyberpunk district along a canal | 201 x 138 x 221 | 3,324 |
| `world-tree.schem` | A village of beekeepers in a giant tree | 232 x 212 x 159 | 9 |
| `moth-and-lantern-tavern.schem` | A furnished tavern with a giant luna moth | 65 x 66 x 64 | 7,759 |

The neon city and the tavern get their detail from display entities. They look best on your own computer or a small server, since thousands of entities can slow down a busy one.

## In AIBuilder

Ask your AI, with the full path of the file:

> Import C:\Users\me\Downloads\pirate-bay.schem into a new project and open the viewer.

For the tavern and the neon city, add "display entities are fine" so the agent can change those too. Then look around, or ask for changes:

> Add a lighthouse on the cliff east of the harbour.

> Study how the roofs in this build are made, then build me a small house in the same style.

A `.schem` file doesn't store AIBuilder's pieces, blueprints or undo history, so an import starts as a single piece.

## In Minecraft

You need [WorldEdit](https://enginehub.org/worldedit) or [FastAsyncWorldEdit](https://github.com/IntellectualSites/FastAsyncWorldEdit), for Minecraft 26.4.1 or newer.

1. Copy the file into the schematics folder: `config/worldedit/schematics` for the Fabric and NeoForge versions, or `plugins/WorldEdit/schematics` or `plugins/FastAsyncWorldEdit/schematics` on a server.
2. Make a backup of the world, or use a new one.
3. Stand where the middle of the build should go, with your feet at the height of its lowest layer. A flat or empty world gives the best result.
4. Run:

```
//schem load pirate-bay
//paste -a -e
```

`-a` keeps the air in the file from clearing what is already there. `-e` brings the entities, such as furniture, signs and boats.

- **Mind the height limit.** Minecraft's worlds end at y=320. Stand at y=105 or lower for the kingdom and the world tree.
- **Leave room for the water.** The kingdom, the pirate bay and the neon city end in open water, which flows out at the edges once it updates. Paste them into an ocean or lake, or into a dug basin.
- **Big pastes take a while.** The kingdom is almost five million blocks. `//undo` takes a paste back.
- **Nothing shows up where the displays should be?** They stay invisible while ticks are frozen. Run `/tick unfreeze`.
- **Some characters have a default face.** Custom heads need their skin on Mojang's servers, and the ones in the pirate bay and the neon city were not uploaded.
