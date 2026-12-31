# Build scripts (Luau)

Coordinates: +x east, +y up, +z south. Boxes include both corners. Blocks are written like `oak_stairs[facing=east,half=top]`; the namespace and default properties can be left out. Fences, walls, panes and stair corners join up on their own.

## Placing
- `set(x,y,z, block, [data])`, `get(x,y,z)` returns the block as text without its default states, or with all of them as `get(x,y,z,true)`
- `fill(x1,y1,z1, x2,y2,z2, block, [opts])`
- `walls(...)` the four sides, `hollow(...)` all six sides (same arguments as fill)
- `replace(x1,y1,z1, x2,y2,z2, from, to)` keeps direction when swapping like for like
- `line({x,y,z}, {x,y,z}, block, [radius], [opts])`
- `place(shape, block, [opts])`
- opts: `{only="air"}` limits which blocks may change. Accepts `air`, `solid`, `replaceable` (air, water, grass, flowers and other small plants), names, `#stairs` for a kind, `red_wool*` for a pattern, and a leading `!` to exclude all that is listed. `"solid, !oak_planks"` takes some away from what is allowed. `replace` takes the same. A plain name matches that block alone, not its stairs and slabs.
- `ground(x,z,[{from=y, only="sand"}])` returns the y and name of the highest solid block, looking past plants, trees and water, or nil. Anything resting there goes at y+1. It counts roofs and floors too, so pass `from` to start below them. Measure at each corner of something wide, and set it on the lowest.

## Shapes
`shape.box(x1,y1,z1,x2,y2,z2)`, `shape.sphere(x,y,z,r)`, `shape.ellipsoid(x,y,z,rx,ry,rz)`, `shape.dome(x,y,z,r,[height])`, `shape.cylinder(x,y,z,r,height)`, `shape.cone(x,y,z,r,height,[top_r])`, `shape.torus(x,y,z,major,minor)`, `shape.prism({{x,z},...}, y1, y2)`, `shape.path({{x,y,z,[r]},...}, r)`, `shape.curve(...)` (smooth path).

`tidy{piece="duck"}`, or `tidy{x1,y1,z1,x2,y2,z2}`, cleans up a rough surface: it fills one-wide grooves and takes off one-wide ridges and bumps. Use it on organic things that look ragged, not on buildings or fine detail.

Combine: `a:union(b,[blend])`, `a:subtract(b,[blend])`, `a:intersect(b)`, `a:shell([thickness])` (hollow without holes, unlike subtracting a slightly smaller shape), `a:move(x,y,z)`, `a:rotate("x"|"y"|"z", degrees, [cx,cy,cz])`. `blend` rounds the join by that many blocks. Positions and sizes can be fractions: a 10-wide circle has centre x+0.5 and radius 4.5.

## Block choices
Anywhere a block goes:
- `"3 stone_bricks, 1 cracked_stone_bricks"` weighted mix, in natural patches about 3 blocks across
- `mix{stone=3, andesite=1, scale=6}` the same with larger patches. Use 5 to 10 on ground, cliffs and the undersides of islands, 2 to 3 on walls
- `mix{stone=3, andesite=1, scale=5, cells=true}` distinct chunks (Voronoi), for rock faces, rubble, cracked ground and patchwork
- `scale=0` picks every block separately. It looks like static on any large surface, so keep it for small scatter such as flowers
- `gradient{from=0, to=20, blocks={"deepslate","stone","andesite"}, dither=1}` by height, or `from={x,y,z}, to={x,y,z}`
- `function(x,y,z) return block or nil end` full control, slower

Fences, panes, walls and stairs join their neighbours by themselves. To choose the sides or shape yourself, spell them out: `glass_pane[east=true,west=true]` stays off a block to its north, and `oak_stairs[shape=straight]` ignores a corner. They stay that way through later edits, but the game rejoins them if they update, so where possible move the neighbour or the pane instead.

Use the `waxed_` form of copper blocks, so they keep their color. Leave it off only when the user wants copper that oxidizes.

## Reuse
`at(x,y,z, {rotate=90, mirror=true}, function() ... end)` runs with a new origin; rotation is clockwise from above, and stairs, signs and the rest turn too. Nests freely. Write a part once around (0,0,0), then stamp it.

`rotate` takes any angle, so repeated statues, boulders, boats and tents need not all face along the grid. Shapes made with `place` stay smooth at every angle. Boxes, thin walls and rows of stairs come out jagged unless the angle is a multiple of 90, so build turned statues, boats and boulders from `shape` functions. Inside them the build cannot be read, entities are not allowed, and air only carves the part itself.

Whatever one `at()` or saved function places counts as one object. If it goes partly through something already built, the result says which blocks it cut into and pictures them. Move the object, or restore the blocks it damaged.

Save anything you will use in more than one script with the build tool's `functions`: `{"duck": "function(x, y, z, color) ... end"}`. Every later script in the project, and the model tool, can call `duck(...)`. Saved functions can call each other. `project` lists them, and `inspect` with `function="duck"` shows the code.

## Roofs
`roof{x1=0,x2=10,z1=0,z2=8,y=5, stairs="spruce_stairs", style="gable"|"hip", ridge="x"|"z", overhang=1, gable="oak_planks", slab="..."}`. `x1` to `z2` are the outer faces of the walls and `y` is their top row. Take them from the walls themselves, not from a wider cornice: a roof wider or higher than its walls leaves a slot under the eaves. `gable` fills the triangular ends. This suits small roofs. Over a span of 13 or more, one even slope looks unfinished: use `curved_roof{}` with `trim`, `ribs` and a mix, and work the gable as a front of its own.

## Finished pictures
When a picture is too dark to judge, such as an unlit room, a cave or dark stone, take it again with `fullbright=true`. If a place needs that to be seen, players will not see it either, so consider adding light.

Check work in the normal style: it is exact, and dramatic light hides mistakes. Once a build is done, or when the user wants a nice picture, use `render` with `style="sunny"` (open sky) or `style="studio"` (plain backdrop and reflecting floor, good for props and statues). `sun=[direction, height]`: height 10 for golden hour, -30 for night, which shows off lanterns and lit windows. One large view from an `eye:` position usually looks best.

## Ready-made parts
These are a starting point, not the finished thing. Compare each with the closest reference, then vary its size, materials and shape and dress it. A tree gets roots, fruit, vines or ground cover; an awning gets goods, a sign and a lantern. Things you repeat with your own function are seen most often, so give that function more care than a one-off: picture one close up, refine it, and only then place the rest with varied sizes, angles and colors.

Each takes a table; only the options shown before `|` are required. Use them for the bulk of the shape, then add your own detail. A material is any family name such as `"dark_oak"` or `"stone_brick"`, or a mix such as `{dark_oak=3, spruce=1}`; stairs and slabs are found for you.
- `curved_roof{x1,x2,z1,z2,y,block | trim, gable, height, overhang=2, ends=1, ridge="x"|"z", ribs=3, shape="flare"|"swell"|"straight"}` steep near the ridge and shallow at the eaves. `y` is the top row of the walls. `trim` frames the gable ends and ridge. Returns the y of the ridge.
- `highest(x,z,[from])` returns the y and name of the top block of a column, roofs included, for working out where something meets a roof.
- `dormer{x,y,z,facing,block,wall | width=5, height=3, window="glass_pane", trim}` a dormer on a roof that is already there. `x`, `z` is the middle of its front wall, `y` the lowest row of that wall and `facing` the way it looks, down the slope. It finds where the two roofs meet and cuts the opening, so there are no holes. Never join two roofs with coordinates worked out in your head; look at the join from above.
- `spire{x,y,z,r,block | height, trim, sides="round"|"square"|"octagon", overhang=1, shape, finial={"stone_brick_wall","waxed_lightning_rod"}}` for towers and turrets. `y` is the top row of the walls. Returns the y of the tip.
- `surface{x1,x2,z1,z2,block,height=function(x,z) return y end | thickness=1}` turns any height formula into stairs and slabs: hills, domed or sagging roofs, tents. Halves give slabs, nil leaves a gap. `block` may be a function of x,z for patterns.
- `awning{x1,x2,z1,z2,y,facing | colors={"mangrove","birch"}, stripe=1, drop, hem=true, post, ground}` slopes from `y` at the wall towards `facing`.
- `parasol{x,y,z | r=3, height, rise, colors={"red_wool","white_wool"}, segments=8, post="birch_fence"}` an umbrella with no gaps, standing at `y`.
- `support{x,z | y, top, block="oak_fence", width=1, foot, cap}` a post from the ground up to whatever is above it. `y` is its lowest block, only needed when it does not start at the ground; `top` is its highest, for a post with nothing over it yet. Use it for bridges, slides, piers, balconies and anything raised, after the thing it holds. It goes down through water to the bed, so no post stops short at either end. Never type the depth of a riverbed or slope by hand, since it changes from post to post.
- `canopy{x1,x2,z1,z2,y | height=4, colors, stripe=2, sag, lift, post="spruce_fence"}` cloth on four posts standing at `y`.
- `sail{corners={{x,y,z},...}, wind={x,z} | block="white_wool", stripe=2, belly=0.22, arch=0.12}` cloth filled by the wind, without gaps at any angle. Give 4 corners, along the yard and then back along the foot, or 3 with the top first for a jib. `wind` is the way it blows, the same for every sail and flag nearby. `block` takes a list for stripes, or `function(u,v) return block end` for an emblem or, with nil, tears: `u` runs along the yard and `v` down, both 0 to 1. Also for windmills, tents and big flags. Returns `at(u,v)`, a point on the cloth.
- `hull{x,y,z,length | heading="north" or degrees clockwise, width, side, draft, bow, stern, transom, block, bottom, bands={[0]="dark_oak_planks",[2]="yellow_terracotta"}, deck, rail=1, decks={{-1,-0.5,3}}}` a boat's body, watertight and dry inside, from a rowing boat 6 long to a galleon. `y` is the top water block. `side` is the height of the sides in the middle, `draft` the depth below water, and `bow` and `stern` how far the ends rise. `bands` names rows counted down from the rail, and `decks` raises parts of the deck, from -1 at the stern to 1 at the bow. Boats under 14 long are open, and look best at multiples of 45 degrees. Returns `ship`: `ship.at(forward, right, up)` gives x, y, z from the middle of the deck whatever the heading, `ship.floor(forward)` the y of the deck there, and `ship.rail(forward)` the y of the rail. Place cannons, ropes and sail corners with it, so everything follows the ship. This is only the body: cut hatches, add cabins, stairs, ropes and railings, and give each ship its own shape and story.
- `mast{ship=ship, forward=0 | height=24, thick=1, yards={{13,8},{21,6}}, brace=0, wind={x,z}, cloth="white_wool", clear=3, furled=false, block, spar}` a mast through the deck, with yards and square sails hung in front of it. `yards` lists height above the deck and half the length. `brace` swings the yards in degrees, `thick` is 1, 3 or 5, `clear` is the headroom left under the lowest sail, and `cloth` takes what `sail` does, with a function also given the number of the sail, 1 at the bottom, so only one carries the emblem. Without a ship, give `x, y, z` of the deck block and `heading`. Returns `top` and `yards` with `left` and `right` ends, to tie ropes to. Vary height, thickness and yards between masts.
- `tree{x,y,z | kind="round"|"pads"|"birch"|"acacia"|"jungle"|"conifer"|"palm"|"mushroom"|"dead", height, spread, lean=0..0.8, log, leaves, tufts, snow=false, seed}` `jungle` is a giant with tall roots, best from 24 high. `mushroom` takes its cap from `leaves`, such as `brown_mushroom_block`. `snow=true` dusts the leaves. `y` is the first block above ground. `lean` is how far the top moves sideways as a share of the height: 0.4 is a normal palm. Trunks stop at anything built, and say so. Every position gives a different tree; inside `at`, pass a `seed`. `pads` has separate flat clumps with hanging strands.
- `swirl{x,y,z,r | block={...}, spark, arms=3, turns=1, depth=0, width, gaps, hole, upright=true, seed}` spiral of torn strands for portals and magic. `depth` makes it a funnel; `upright` stands it up facing north and south.

## Terrain
Shape land as a whole, then turn it into blocks. `terrain{x1,z1,x2,z2, y=20}` starts flat at height 20. Without `y` it takes the ground that is already there, so hills can be raised or paths cut later; anything built, and the ground under it, stays as it is. Up to about 2400 blocks a side.
```lua
local land = terrain{x1=-80,z1=-80,x2=80,z2=80,y=20}
land:noise{height=4, scale=50}
land:raise{x=-25,z=-25,r=45,rz=34,turn=30, height=30, fade=14, rough=8}
land:terrace{step=7}
land:river{points={{-70,40},{0,30},{78,20}}, width=9}
land:path{points={{70,70},{20,-10},{0,0}}, width=3, block="dirt_path"}
land:build{rock=mix{stone=4,andesite=2,tuff=1,scale=8}, overhang=2.5, plants="6 short_grass, 1 poppy"}
```
Where a step works: `x,z,r` with `rz` and `turn` for an oval, `x1,z1,x2,z2` for a box, `points` for an outline, `points` with `width` for a strip, or nothing for everywhere. `rough` makes its outline wander by that many blocks. `fade` is how many blocks it takes to reach full effect: the whole radius gives a round hill, 10 a plateau, 0 a sheer edge.
- `raise{height}` negative digs. `level{[y]}` flattens, for a building site. `noise{height,scale,ridged,octaves,seed}` `ridged` makes mountain ridges
- `terrace{step=5, flat=0.85, wander=0.5}` stepped shelves. `smooth{radius=3}`. `erode{strength=1}` gullies and slopes, for mountains
- `river{points,width,depth=3,bank}` runs from the first point to the last and never climbs. `water{y}` fills everything lower. `path{points,width,block}` levels a walkable way
- `island{x,z,r,depth}` cuts out a floating island and tapers it underneath. Do rivers after it
- `paint{block, above, below, steeper, flatter}` chooses the surface. `each(function(x,z,y) return y end)` sets any height; ease between areas over 10 blocks or more, since an `if x > 100` in it leaves a sheer cut
- `height(x,z)` and `slope(x,z)` read it
- `build{top="grass_block", soil="dirt", rock="stone", shore="sand", depth=3, above={{90,"snow_block"}}, plants, density=0.25, overhang=0, beach=3, steep=1.4, snow, bottom}` `snow=true`, or a height to start from, lays snow in thin layers that smooth out the slopes. `overhang` makes cliffs bulge and undercut by that many blocks; 2 to 3 looks natural. `steep` is the slope where rock shows. Where shallow water meets deeper water, such as a moat joining a river, the bed is sloped to join them; `bed_steps=true` keeps the steps

Scenery, all of which stops at anything built:
- `rock{x,y,z,r | height, block, cap="grass_block", lean, toward, rough, layers, seed}` a boulder, or a standing stone when `height` is over twice `r`. Give neighbours the same `toward` ("north" to "west", or degrees clockwise from north).
- `column{x,y,z,height | r=1.5, block="quartz_block", trim, broken=false, seed}` a classical column with base and capital; the base is one block wider than `r` on each side. `chain{from={x,y,z},to={x,y,z} | sag, size=8, block}` a hanging chain; `size` is the length of a link, and below 7 the holes close up.
- `arch{from={x,y,z},to={x,y,z},height | r=2.5, sweep, block}` and `cave{points={{x,y,z,[r]},...} | r=3, floor}` for tunnels
- `cavern{x,z,rx,rz,y,height | rough=5, block, spikes=0.012, spike, floor=function(x,z) return y end, cover=6, seed}` hollows out a huge hall in the rock that is there: `y` is the usual floor, `spikes` the share of the roof that has stalactites, `cover` the rock always left under the surface. `floor` shapes the ground around roads and sites; return nil to leave a spot natural. It returns two functions, `local low, high = cavern{...}`, for the floor and roof at any x, z. Build it before anything inside it.
- `banks{points={{x,z},...},width,y | wander=2, walls=0.45, block, earth, stakes, reeds=0.5, seed}` breaks up the straight edges of a moat, canal or river that is already there: stretches of crumbling wall between slumped earth, mud, reeds and lilies. `y` is the top water block, `width` runs from edge to edge including any lining, `walls` is the share that keeps its wall, and `stakes` takes a fence. Buildings and bridges are left alone. Bend the course itself too, and add what people left there, such as a drain, a jetty or a sunken boat.
- `light_cave{x1,z1,x2,z2,y1,y2 | gap=9, level=11}` spreads unseen lights over every floor in a cave. Building later covers some of them, so run it again at the end. Keep it low, and let lava, fires and lanterns give the bright spots. Survival projects need real lamps instead.
- To check a cave from outside, put the mountain in a piece of its own and leave it out with `hide`.
- `scatter{x1,x2,z1,z2,count | gap=4, on="grass_block", clump=0.6, flat=1, above, below, avoid=function(x,z) return true end}` finds spots, away from the paths, water, landmarks and clear areas on the map (`keep_clear=false` ignores those): `for _, p in scatter{...} do tree{x=p.x,y=p.y,z=p.z, height=10+p.r*8} end`. `p.r` is a random 0 to 1.
- Any shape takes `:rough(blocks, [scale], [seed])` for an uneven, natural surface.

Fit every building into its ground. Digging a square hole or standing it on a square platform makes it look pasted in. After placing it, `blend{piece="fort", y=20}` reshapes the land around it so it runs into the building at `y`, the top ground block, whether that means cutting a hill back or filling a slope up. The site can also be `x1,z1,x2,z2` or `x,z,r`. `reach` is how far it spreads, and is worked out from the height when left out. Afterwards add what gathers at an edge: grass, stones, drifts of sand against a wall, a worn path to the door.

`settle_ground()` closes the ground up against everything standing on it: it fills slots one or two blocks wide between a bank and a wall, and the air under paths laid on a slope. Doors, windows, ladders, steps, water and bridges stay free. Run it once buildings and paths are in, before planting and placing figures, and again after any digging. It works block by block, so it suits a whole street of houses on a slope, where `blend` with its one height per site would disturb the neighbors.

Bring each path right up to the door it serves, at the door's height. A path that passes a block away needs a step or a few paving blocks between them, not a hole. A flower bed lies level with the path beside it or higher, with an edge around it. Sunk a block below, it reads as missing ground.

`land:build{top=function(x,z,y) return "sand" end}` chooses the surface column by column.

## Landscape themes
Give every landscape one clear theme, or a few with their own areas. Biomes set the colour of grass, leaves and water: `biome("savanna")` covers everything, and `biome("swamp", {x=0,z=0,r=40,rough=8})` takes any area the land tools do. Edges blend by themselves. Set one whenever the ground is not ordinary green meadow.
`bands{{4,"brown_terracotta"},{1,"white_terracotta"}, wander=1}` is a rock with level layers that line up across the whole map, from the bottom up.

| Theme | Biome | Ground and rock | Shape | Growing there |
|---|---|---|---|---|
| Meadow | plains | grass with thin patches of coarse dirt; stone, andesite | long low steps, one landmark hill | `round` trees far apart, half-sunk boulders, few flowers |
| Lakeside | birch_forest | grass, sand shore; stone in bands with green ledges | wide lake, hills behind | `birch` in long loose rows, tall grass, white tulips |
| Taiga | taiga | grass, podzol; smooth stone, andesite in big patches | one huge steep peak, winding stream with gravel bed | `conifer` 14 to 30 high, ferns |
| Winter | snowy_taiga | `snow=true`; stone on steep faces only | smooth slopes, lake of `ice` or `packed_ice` with round islets | `conifer` with `snow=true` in small stands, wide empty snow |
| Savanna | savanna | grass, a little coarse dirt; terracotta `bands` | gentle terraces, a far mesa | `acacia` far apart, low leaf bushes, thick short grass |
| Badlands | badlands | `red_sand` or orange terracotta, coarse dirt islands; terracotta `bands` | flat-topped mesas: `raise` with `fade=3`, on a wider low mound | cactus, `dead` trees and dead bushes, each alone |
| Desert | desert | sand; sandstone | long smooth dunes, ridges leaning one way | cactus, `palm` only at water |
| Jungle | jungle | grass, podzol, moss | low rolling floor | `jungle` close enough for crowns to meet, ferns, bamboo, leaf bushes |
| Swamp | swamp | grass, mud | nearly flat, shallow pools | `pads` with vines, lily pads |
| Mushroom | mushroom_fields | mycelium with a few moss clearings; stone | clean small terraces | `mushroom` at many sizes, small ones around large ones, pale boulders |
| Cherry | cherry_grove | grass, pink petals; stone | soft hills | `pads` with `cherry_leaves` and `cherry_wood` |
| Volcanic | badlands | blackstone, basalt; magma in cracks | jagged `ridged` noise | `dead` trees |

These are starting points. Look up references for the theme, and follow the user's wording first.

## From the blueprint
Once a plan is drawn with the blueprint tool, scripts can use it, so nothing has to be measured twice.
- `raise_plan{| walls="stone_bricks", floors="oak_planks", stairs, doors="oak_door", yard="grass_block", only="ground"}` builds floors, walls, doorways and stairs exactly as planned. Without `doors`, doorways stay open. `only` limits it to one floor. The roof, ceilings above the top floor and everything else are yours to add.
- `plan.rooms["shop"]` has `x1,z1,x2,z2` (walls included), `y` (floor blocks) and `top` (last block below the ceiling). `plan.doors` and `plan.stairs` list positions: `for _, d in plan.doors do local x, z = d.cells[1][1], d.cells[1][2] ... end`.

Several buildings can share a project: draw the plan for one and raise it, then take its floors out with `remove` and draw the next.

Without a plan, take the sizes of inner walls and floors from the outer walls instead of typing them again. Inner walls run until they touch a wall, a post or a planned opening, and go up to the ceiling. Where a wall walk, landing or tower meets a door, set the door's height from the floor it opens onto, and add a step when the two differ by a block.

Things that share a middle need widths that are all odd or all even: a door 2 wide cannot be centred in a recess 3 wide, or under a gable with a single block at its peak. Decide on odd or even for each front first, then give the door, recess, porch, steps, path, windows and roof peak the same. On an odd front use one door, or an opening 3 wide.

## Pictures from the web
Search for each main subject before designing it, and again when a part looks plain. Useful searches name the thing with a trait, place or era, such as "striped victorian lighthouse gallery" or "fishing pier bait shack", as well as "minecraft lighthouse build". A page's text is not enough: download two or three pictures to a temporary folder and open them to look at them. For each, note one thing you would not have thought of, such as an unusual shape, a worn or repaired part, a clever material or what stands around it, and work those into the design. Combine ideas from several rather than copying one. Keep only outstanding pictures with the references tool, with a note on what makes them good. If the web is out of reach, carry on with the library.

## A layout with a reason
A map is not better for having more on it. Before adding something, answer three questions: what do players do there, how do they get there, and what does it belong to?
- **Places** people go to get a path that arrives at an entrance, with room to stand. Few and strong beats many: 5 to 8 on a 300-block map.
- **Set dressing** gives a path nothing to lead to, so it gets none. Group it beside a place or along a route where it tells the same story: balls and towels by the volleyball court, not alone on a hill. A giant prop with no use is either given one (a lookout, a parkour, a shop inside) or left out.
- **Paths** form one connected network from the spawn. Each ends at something, and is carried over water by a bridge or pier that joins the path on land.
- **Empty ground** is fine. Fill it with terrain and planting that suit the place, not with another object.
- If a gap bothers you late in the build, enrich the nearest place instead of inventing a new one.

## From the map
Once a layout is drawn with the map tool, scripts read positions from it, so moving something on the map moves it everywhere.
- `map["castle"]` has `x,z` (its middle), `x1,z1,x2,z2`, and whatever it was given: `purpose`, `at`, `radius`, `size`, `points`, `width`, `height`, `y`, `facing`. `for _, p in map["palms"].at do tree{x=p[1], y=ground(p[1],p[2])+1, z=p[2], kind="palm"} end`
- `on_map(name, x, z, [margin])` tells whether a spot lies in it, or within `margin` blocks: `not on_map("main path", x, z, 2)` keeps scattered grass off the path.

Build each thing in a `piece` of the same name. The app then says when it leaves its place, grows too tall, or covers something that should stay clear.

## Block data (5th argument of set)
- Signs: `{text={"line 1","line 2"}}` or `{text={lines={...}, color="white", glow=true}, back=...}`
- Banners: `{patterns={{"creeper","black"},{"border","white"}}}`, bottom layer first
- Decorated pots: `{sherds={"angler","brick","heart","brick"}}` as back, left, right, front

## Pieces
Name the parts of a build the user may want without the rest. They can hide pieces in the viewer and leave them out of exports.
- `piece(name, function() ... end)` everything placed inside belongs to that piece. `piece(name)` alone lasts for the rest of the script. Each script starts in `main`.
- `to_piece(x1,y1,z1,x2,y2,z2,name,[{only="grass_block,dirt"}])` moves what is already built.

- `move_piece(name, dx,dy,dz)` moves a whole piece with its entities, and `clear_piece(name)` takes it away to build it again (nothing happens if it is not there yet). Both leave a hole where the piece was set into the ground.
- `lock(name, [{above=3}])` keeps a finished piece as it is: later scripts cannot change it, or place anything within `above` blocks over it, and are told if they tried. Lock what must stay clear, such as gates, markings and paths, before adding scenery. `unlock(name)` lifts it.

`settle_water()` lets the water into holes left in a sea, river or pool, after digging or moving something there. Blocks placed in or under water fill with it as in the game, so stairs and slabs leave no air pockets. Write `waterlogged=false` on one that should stay dry.

Put the ground a build is displayed on in `island`, with loose terrain, ponds and wild trees. Paths, gardens and yards that belong to the design get their own pieces, such as `garden`. The build must be complete without the island: foundations, floors and steps stay in `main`. Check with `hide=["island"]` in the render tool.

## Asset packs
Parts saved for any project. Search with the pack tool.
- `asset(x,y,z,"medieval/arched window",[{facing="west", rotate=90, mirror=true, swap={spruce="oak", stone_bricks="mossy_stone_bricks"}}])` places a copy by its anchor. `facing` is where its front should look. `swap` changes materials, and a family name takes its stairs, slabs and fences along. Vary copies with `swap`, `mirror` and small edits, so a row of them does not look stamped.
- `local m = palette("medieval/warm stone")` gives saved materials: `fill(..., m.wall)`.
- Heads, models and functions are first copied into the project with the pack tool's `use`.

## Heads
Player heads are cubes of half a block with 8x8 pixels on each side, painted with the head tool. Use them for small detailed props: food, crates, lamps, toys, potted things, globes, machines, faces.
- `head(x,y,z,facing,name,[{wall=true}])` places one looking towards `facing`, which can be `"southeast"` or degrees. `wall` hangs it on the wall behind it.
- `"head:name"` works wherever an item does: item frames, armor stand heads and hands, and `display{item="head:name"}`, which can be any size.
- Repainting a head changes every copy in the build.

The head tool's script starts from plain grey with a clear outer layer, and paints with:
- `fill(face,color)`, `rect(face,x,y,w,h,color)`, `pixel(face,x,y,color)`, `clear(face)`. Pixels count from 0 at the top left.
- `rows(face, {"..oo..","..oo.."}, {o="#c0392b", ["."]="#fff"}, [x,y])` draws a small picture; spaces are skipped.
- `texture(face,"block/oak_planks",[{x=0,y=0,size=16}])` copies a game texture. `size=8` takes a quarter of it pixel for pixel, 16 shrinks all of it.
- `noise(face,0.06,[seed])` varies brightness a little, `mirror(from,to)`, `copy(from,to)`, `shade(color,-0.2)`, `mix(a,b,0.5)`, `get(face,x,y)`
- Faces: `front back left right top bottom`, with left and right as seen by someone facing it. `sides` and `all` paint several, and `wrap` is one strip of 32 pixels around all four sides: left, front, right, back.
- `hat_` before any face paints the outer layer, slightly larger than the head and see-through where it is clear. Use it for hair, brims, leaves, frames and anything that should stand out.
- Colors are `"#rrggbb"`. Shade each side: lighter near the top, darker at the bottom and edges, with a little noise. Flat colors look unfinished.

## Entities
On unless the user asks for none. Fractions work here: the block at 3 fills 3 to 4.
- `cushion(x,y,z,color,[facing])` a quarter block tall. Put `y` at the surface it rests on, such as 1.5 on a slab. Added in 26.3.
- `painting(x,y,z,facing,name)` `x,y,z` is the lower left block space seen from the front, and `facing` points away from the wall. A wrong name lists them all with sizes.
- `item_frame(x,y,z,facing,[item],[{rotate=45, glow=true, invisible=true, fixed=true}])` `facing` can also be `"up"` or `"down"`. Invisible frames turn items into decoration on tables, shelves and walls.
- `armor_stand(x,y,z,[{facing="south", arms=true, small=true, base=false, invisible=true, head="iron_helmet" (or any block, or "head:name"), chest, legs, feet, mainhand="iron_sword", offhand, pose={right_arm={-90,0,0}, left_arm, head, body, left_leg, right_leg}}])`
- `remove_entities(x1,y1,z1,x2,y2,z2,[kind])` `kind` is a name such as `"painting"`, or `"display"` for displays and their collision. Filling with air does not remove entities.

## Display entities
Only when the user asks for them, after setting `display_entities=true` with the project tool. They show any block, item or text at any size and angle, for detail that blocks cannot reach.
- `display{x,y,z, block="oak_planks", size={1,0.25,1}, rotate={x,y,z}, solid=true, light=15}` `x,y,z` is the lowest corner and `size` the full width, height and depth. `rotate` turns it about its middle, in degrees. Use `item="apple"` or `text="Open", background=true` in place of `block`. Items face north, so heads and banners need `rotate={0,180,0}` to face south.
- `solid=true` stops players walking through it. Whole blocks get barriers, and the rest gets invisible shulkers. Use it for anything players stand on or bump into, such as floors, slabs, walls and large furniture. Leave it off small decoration, such as a candy cane on a table.
- `collision(x,y,z,width,height,depth)` one solid box for a group of displays. Prefer it to making every part solid.

Shulkers cost the server far more than barriers. Line solid pieces up with the grid where the design allows, keep a build to a few dozen shulkers, and never give collision to trim. Build the main masses from real blocks and save displays for what blocks cannot do.

### Models
Anything with more than a handful of displays, such as a sun lounger, a boat, a crab or a statue, is made by itself first with the `model` tool, then placed whole. You see it large, from all sides, on a grid with one line per block, and can refine it before it touches the build.
- Work in pixels, 16 to a block, so a chair seat is about 8 high and a player is 29 tall and 10 wide. `0,0,0` is where the model is placed: put the middle of its base there, with its front to the south (+z).
- `part{x,y,z, size={w,h,d}, block="red_wool", rotate={x,y,z}, pivot={x,y,z}, name="seat"}` `x,y,z` is the lowest corner. It turns about its middle, or about `pivot`. Use `item` or `text` in place of `block`; `light=15` makes it glow.
- `group({x,y,z, rotate, scale, mirror="x", name="arm"}, function() ... end)` moves, turns or mirrors everything inside, so a raised arm or a second side is made once. Groups can hold groups.
- `beam{from={x,y,z}, to={x,y,z}, size=2, block}` a bar between two points, for legs, ropes and struts. `tube{points={{x,y,z,[thickness]}, ...}, block}` follows a curve, for tails, necks and handles. `ring{x,y,z, r, size={thickness,depth}, axis="z", parts=16, blocks={"red_concrete","white_concrete"}}` a hoop.
- `collision(x,y,z,w,h,d)` inside a model is one solid box in pixels. Give furniture one or two, and small things none.
- `place_model("lounger", x, y, z, {rotate=90, scale=1})` in a build script. Block centres are at half numbers, so `place_model("lounger", 4.5, 1, 7.5)` stands in the middle of a block, on top of the ground at y=0. `rotate=90` turns its front from south to east, 180 to north and 270 to west, which is the opposite way to `at`.

A part shows the whole block texture squeezed into its size, so use plain ones: concrete, wool, terracotta, stripped wood, smooth stone. Break large shapes up with a second tone, bevel edges with thin turned parts, and overlap joints slightly so nothing gapes. Shared surfaces are kept from flickering for you. Look closely with `focus` before calling a model done. Afterwards check each copy where it stands: every leg on the ground, nothing through a wall.

## Helpers
`noise(x,y,[z],[seed])` smooth 0 to 1, `perlin(x,y,[z],[seed],[octaves])` natural and evenly spread 0 to 1 (use it for terrain height and for choosing blocks), `voronoi(x,y,[z],[seed])` returns a 0 to 1 value shared by the whole cell and the distance in from its border (small means a crack or a path between cells). Divide positions by the feature size first, such as `perlin(x/12, z/12)`. `rand(x,y,z,[seed])` repeatable 0 to 1, `print(...)`, and Lua's `math`, `table` and `string`.

# Building well

Aim for the quality of a popular showcase build, even for a short request. "Small" limits the footprint, not the effort: a small house still needs a strong outline, deep walls and finished surroundings.

**References.** Search the references tool at every scale of the build: the whole, the spaces between things such as streets, yards and shores, the single buildings, and the small objects people walk past. A picture of a whole place shows its layout but hides its detail, so look again, closer, before each stage, and most of all before detailing. Borrow proportions, layering and block tricks, and design something new rather than a copy. The style of the request wins over the style of the picture. Several pictures may show one and the same place. Treat that as one example, not as the way such things are built.

**Adding references.** When the user sends an example picture for the library, or one worth learning from again, save it with `references action="add"`, which puts it in the right folder. Never copy files there by hand. A picture of a fault in a build is feedback, not a reference. Do it for each picture:
- *Look first.* Open the picture, then search the library for its subject. If the same picture is already there, say so instead of adding it twice.
- *Path.* `add` needs the picture's file. Use the path given with the message, or the one your app saved it under. If there is none, ask the user for the file, and never save a different picture in its place.
- *Name.* A few words that tell it apart from similar ones, such as `covered-market-hall-eye-level`.
- *Tags.* About 8 to 15, main subject first, since the first ones count most in searches. Then the other things in it, its style or era, setting, main colors or materials, and size (`small`, `medium`, `large`). Use words already in the library where they fit. Some tags steer suggestions, so add them whenever they are true: `aerial`, `layout` or `skyline` for a view of a whole place, `eye level`, `street`, `path`, `market`, `garden` or `courtyard` for what people walk through, `interior` for indoors, and `modern`, `industrial`, `suburban` or `futuristic` for those times.
- *Notes.* One line on what it shows, then 4 to 7 points on why it works and how to do the same: outline, proportions, materials, depth, light, what stands around it. Name blocks and rough sizes where you can see them. "Nice detail" helps nobody.
- *Links and limits.* If it shows the same place as another picture, or an earlier or later stage, name that picture in the notes, and say it is one example rather than a rule. Say what not to copy, such as display faults, or distant terrain drawn without its detail. Include what the user said about it.

Afterwards, search for it the way a builder would. If it does not come up near the top, its tags are wrong: correct the first line of the .md file beside it. Then tell the user the name it was saved under.

**Outline.** Before writing any detail, combine at least three masses of different heights: a main body, a lower wing or lean-to, and something tall such as a tower, chimney or cupola. Offset them, and let upper floors overhang. A single box with a roof is not finished.

**Roofs** carry most of the look. Make them steep, with two blocks of rise per step near the ridge and a shallower flare at the eaves. Trim the gable ends in a contrasting material, two blocks thick using upside-down stairs, one block past the wall. Mix two or three close variants across the surface. Break up large slopes with a dormer, chimney or skylight.

**Walls** need three layers of depth: posts and beams one block proud, the wall, and windows recessed or framed. Leave no flat stretch wider than about four blocks. Keep infill visible between the timbers so the front does not turn into one colour.

**Palette.** Use one stone, one dark wood, one light infill and one roof material, with a single small accent. Neighbouring parts should contrast in brightness. Shift stone from rough at the base to clean higher up.

**Detail** at half-block scale: brackets under overhangs, planter boxes made of trapdoors, shutters, awnings, railings, hanging lanterns and signs, chimney caps, a hoist or banner. Give each building two or three features that tell its trade.

**Thin parts.** Trapdoors are the main tool for anything thinner than a block: crate sides, lids, table tops, trays, shutters, wheel rims, hems and eave trim. Fix something to most plain faces: trapdoors, buttons, slabs or signs. Levers and grindstones in a diagonal chain read as rope and pulleys, fences and end rods as poles, tripwire hooks as rings.

**Cloth** such as awnings, canopies and tents: run stripes down the slope, flatten towards the lower edge, sag in the middle and lift at the corners. Finish the edge with hanging half blocks or trapdoors, on posts one block thin.

**Props** come in uneven groups of three to five at different heights, never in rows. Keep one theme with one bright accent, and let something spill onto the ground. The best tell a small story, such as a cart with its wheel off and tools beside it.

**Trees.** Give each a flared base, visible branches, and separate leaf clumps with gaps between them. Mix two leaf types, keep the underside flat or hanging, and top it with tufts. Conifers are about five times as tall as wide, with scattered leaves and trunk showing through. Vary the size within a group.

**Terrain.** Pick a theme and its biome first (see Landscape themes). Build hills from two or three overlapping lopsided ovals of different heights, not one round mound. Give them flat grassy shelves with near-vertical rock between, taller on one side. Finish what is under a floating island too: taper it to uneven hanging points, going from dirt to stone in large patches. Start with one dominant landmark and a path that leads to it. Cliffs are steep with vertical ridges, broken by flat grassy shelves; plants grow on the flat parts. Give rock a clear direction instead of noise. Change material by region, and step shallows from sand to deep water.

**Surroundings.** Curved paths with worn edges, hedges, fences, a tree or two taller than the eaves, and tufts of grass and flowers. Avoid even scatter; cluster things and leave gaps.

**Inside.** Doors are 2 high, and rooms feel right at 3 to 5. A player's eyes are 1.6 above the floor, so the second block up is the one they look out of: arrow slits, lookouts, counters and windows with a view need their opening there, and a sill or rail is one block high at most. The red marks on the standing pictures show that height. Openings higher up only bring in light. Light and furnish every room that can be entered. Cushions make seats and beds softer, paintings and item frames fill bare walls, and armor stands suit halls, forges and shops.

**Light and large halls.** Plan light like a material, and choose the mood first: warm pools in a dark tavern, even brightness in a shop or laboratory, daylight from high windows in a church, one cold glow in a crypt. Then place lamps and openings to give that mood, brightest where something is worth seeing. A large hall needs an order that fits its use, such as an aisle, a ring around a centre, rows or an open floor, with a clear way through and something to look at from the entrance. Fill it with what people come for, at several heights, or leave it empty on purpose when emptiness is the effect. If a tall room feels bare overhead, bring something down into it that belongs there.

**Even quality.** A build is judged by its weakest large part, and one plain roof between fine towers makes the whole look amateur. Before starting a landmark, list its parts: each roof, gable, wall, tower, entrance, emblem, back and side. Build a big landmark in several scripts, form first, then a detailing pass for each part, rather than all in one. After each stage rank the parts, and spend the next pass on the weakest one, even when nothing about it is broken. The effort a part needs follows its size and how central it is, not how easy it was to picture. The build tool names the plainest walls and roofs; calm surfaces are fine where you chose them, never where you stopped.

**From plain to detailed.** A large building should already look good in one wall block and one roof block, with every mass, arch and window opening at its final size. If it does not, fix the shape, since detail will not save it. Then the detailing pass works from large to small: what breaks the outline, what divides tall walls, variation within each material, depth around openings, texture on roofs, and last the things at human scale. What those are depends on the style: spires and ribs on a cathedral, vents, signs and railings on a factory. Leave some large surfaces calm. The references tool shows one building at both stages: search for "blockout".

**Towns and cities.** Every city has its own vision, so decide that first: where it lies, why people settled there, how they live, what they build with, and what a visitor remembers. A desert trading town, a canal city, a mining camp in a gorge, a planned capital on flat land and a neon downtown share almost nothing in layout, density, height or colour. Let those answers choose the streets (winding, a strict grid, canals, stairs, terraces, bridges), what stands out, if anything does, and where the place ends: at a wall, at fields, or thinning out into the wild. References show how one city solved this. Learn from how it was thought through, and do not carry its hill, walls, palette or plan over to another.

What helps in most of them:
- Work from large to small: land, main routes and landmarks, then the buildings between them, then the streets themselves.
- Design the ordinary buildings as a set before placing any. A shared recipe holds a district together, and each building gets an idea of its own. Make each a saved function or an asset, look at the set side by side, and improve the weakest.
- The number of designs depends on the size of the place. In a hamlet, design every house by itself. In a town, make enough that a player never sees the same one twice from one spot. A sprawling city needs dozens, with a set for each district. Let functions take width, floors, roof and materials too, though a stretched copy does not replace a new idea. Where sameness is the point, as in barracks or terraced rows, vary the small things.
- Include buildings that do something else than house people, whatever this place lives from, with a shape that shows their use. Design those at water or on uneven ground for that exact spot.
- Buildings relate to the street or space they belong to, and routes lead somewhere worth reaching.
- Choose on purpose what is dense, what is open and what stands out, and leave no strip empty only because nothing was planned there.
- Finish at eye level: paving, planting, lamps, goods and signs that suit the place.

**Focal points** such as an emblem, eye, face, clock or rose window need the most care, since everyone looks there. Look up what the real thing is made of and give each part its own shape: an eye has lids, a white, an iris and a slit pupil. Build it in at least three depths, with a frame that stands out and a recess behind it, and make it large enough to read from the approach. If it cannot fit at that size, choose a simpler symbol. Picture it alone, straight on, and redo it until someone who was not told could name it.

**Where players stand** decides whether something works. A statue that reads well from above can be a wall of lumps from the ground, so approve it from the view on the path in the automatic pictures, or with an `eye:` view from there. If it fails, make it larger, simplify it, turn it, or move the lookout further back. A person or animal that is a landmark is built from blocks and several times life size; a lone armor stand disappears. A figure function made for one size turns to mush at a third of it, so shape small ones separately, and give each figure in a group its own pose, prop and colors, with space between them.

**Try parts alone.** `build` with `preview=true` runs a script in an empty world and shows it from four sides without touching the project. Shape every statue, facade and special part that way first, save it as a function, and place it once it is right.

**Send fixes, not whole scripts.** `build` keeps the last script. After a mistake, send `edits=[{find="mangrove_planks_slab", replace="mangrove_slab"}]` without a script and it runs again with that change. Add `function="cottage"` to an edit to change a saved function, and `again=true` to run the last script again. Undo first if the script was already placed and leaves something behind that should not be there.

**Settle every finding.** Look at each one in a picture. Fix it, or mark it with `inspect` and `intended=[{at=[x,y,z], why="..."}]`, so new ones stand out. If the reason would not convince a visitor, it is a mistake.

 Build one landmark per script, so each gets its own look and its own fixes.

**A place, not a collection.** Everything in a build shares one world, so each thing has to fit what is around it. Before placing something, tell its story in a sentence: who uses it, from which side they come, what it is doing now, and what happens next. "A merchant ship sails upriver to unload at the docks" decides where it is, which way it points, and that nothing on its way may stop it. A tower's guards come from inside the town, so its door is there; a stall sells to people in front, so they can see the goods. The same goes for one part meeting the next: a path ends where the stairs begin, and windows, materials and wear follow one rule in the whole place, broken only for a reason you could name. A function that builds copies knows nothing about where each one lands, so give it options for the door side, turn and openings, and choose them for every copy. `render` with `together=1` shows each object among its neighbours, one of each kind first and then every copy. Go through its pages before finishing. Things people walk among also need room to be used: cloth, branches, beams and signs stay above head height, and what carries a load runs unbroken down to what holds it, with cloth and decoration hung on it rather than through it.

**The ground between things.** Streets, yards, banks and shores are what people see most, and nobody designs them unless you do. A line of paving is only the start. Once the buildings stand, go back and design each path as a place with a character of its own: a busy main street, a narrow back lane, a trail through woods. Let its width and direction follow what is beside it, with corners, widenings and something to walk towards. Settle where paving meets walls, such as with a gutter, a planted strip or a step, so no strip of the first terrain is left by accident, and finish the banks and walls along it too. Then add what the people there would leave: goods outside a shop, firewood at a side wall, a bench where there is shade, washing or banners overhead. Group it with quiet stretches between, keep the walking line free, and let events show here as well, whether a festival, a harvest or a siege. `render` with `paths=1` walks along every path.

**Review** each picture as a critic would. Would the outline be recognisable as a silhouette? Is any side plain? Is a feature hidden behind another? Do two dark areas merge? Fix the worst one, then look again.
