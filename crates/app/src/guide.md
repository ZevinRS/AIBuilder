# Build scripts (Luau)

Coordinates: +x east, +y up, +z south. Boxes include both corners. Blocks are written like `oak_stairs[facing=east,half=top]`; the namespace and default properties can be left out. Fences, walls, panes and stair corners join up on their own.

## Placing
- `set(x,y,z, block, [data])`, `get(x,y,z)` returns the block as text
- `fill(x1,y1,z1, x2,y2,z2, block, [opts])`
- `walls(...)` the four sides, `hollow(...)` all six sides (same arguments as fill)
- `replace(x1,y1,z1, x2,y2,z2, from, to)` keeps direction when swapping like for like
- `line({x,y,z}, {x,y,z}, block, [radius], [opts])`
- `place(shape, block, [opts])`
- opts: `{only="air"}` limits which blocks may change. Accepts `air`, `solid`, `replaceable`, names, `#stairs` for a kind, and a leading `!` to exclude.

## Shapes
`shape.box(x1,y1,z1,x2,y2,z2)`, `shape.sphere(x,y,z,r)`, `shape.ellipsoid(x,y,z,rx,ry,rz)`, `shape.dome(x,y,z,r,[height])`, `shape.cylinder(x,y,z,r,height)`, `shape.cone(x,y,z,r,height,[top_r])`, `shape.torus(x,y,z,major,minor)`, `shape.prism({{x,z},...}, y1, y2)`, `shape.path({{x,y,z,[r]},...}, r)`, `shape.curve(...)` (smooth path).

Combine: `a:union(b,[blend])`, `a:subtract(b,[blend])`, `a:intersect(b)`, `a:shell([thickness])`, `a:move(x,y,z)`, `a:rotate("x"|"y"|"z", degrees, [cx,cy,cz])`. `blend` rounds the join by that many blocks. Positions and sizes can be fractions: a 10-wide circle has centre x+0.5 and radius 4.5.

## Block choices
Anywhere a block goes:
- `"3 stone_bricks, 1 cracked_stone_bricks"` weighted mix
- `mix{stone=3, andesite=1, scale=4}` mix in patches about 4 blocks across
- `gradient{from=0, to=20, blocks={"deepslate","stone","andesite"}, dither=1}` by height, or `from={x,y,z}, to={x,y,z}`
- `function(x,y,z) return block or nil end` full control, slower

## Reuse
`at(x,y,z, {rotate=90, mirror=true}, function() ... end)` runs with a new origin; rotation is clockwise from above, and stairs, signs and the rest turn too. Nests freely. Write a part once around (0,0,0), then stamp it.

## Roofs
`roof{x1=0,x2=10,z1=0,z2=8,y=5, stairs="spruce_stairs", style="gable"|"hip", ridge="x"|"z", overhang=1, gable="oak_planks", slab="..."}`. `y` is the top row of the walls. `gable` fills the triangular ends.

## Block data (4th argument of set)
- Signs: `{text={"line 1","line 2"}}` or `{text={lines={...}, color="white", glow=true}, back=...}`
- Banners: `{patterns={{"creeper","black"},{"border","white"}}}`, bottom layer first
- Player heads: `{skin="name"}`
- Decorated pots: `{sherds={"angler","brick","heart","brick"}}` as back, left, right, front

## Helpers
`noise(x,y,[z],[seed])` smooth 0 to 1, `rand(x,y,z,[seed])` repeatable 0 to 1, `print(...)`, and Lua's `math`, `table` and `string`.

# Building well
- Avoid flat walls. Recess windows by one, stand pillars proud by one, add sills, trim and brackets.
- Use a main block, a second for structure, and a third for accents. Mix in close variants for texture.
- Use stairs, slabs, walls, fences and trapdoors for detail smaller than a block.
- Vary height and outline first; decorate last.
- A player is 1.8 blocks tall. Doors are 2 high, and rooms feel right at 3 to 5.
- Light interiors, and add a path, plants and fences so the build sits in its surroundings.
