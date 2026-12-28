"""Drives the server over stdio as an MCP client would. Usage: python tests/mcp_smoke.py [exe] [output dir]"""
import re
import base64, json, os, subprocess, sys, tempfile, threading, time

exe = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else "target/debug/aibuilder.exe")
out = sys.argv[2] if len(sys.argv) > 2 else "target/smoke"
os.makedirs(out, exist_ok=True)
data = tempfile.TemporaryDirectory()
p = subprocess.Popen([exe, "serve"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, env={**os.environ, "AIBUILDER_DATA": data.name})
threading.Timer(80, p.kill).start()  # never hang
n = 0


def send(method, params=None, notify=False):
    global n
    m = {"jsonrpc": "2.0", "method": method, "params": params or {}}
    if not notify:
        n += 1
        m["id"] = n
    p.stdin.write((json.dumps(m) + "\n").encode())
    p.stdin.flush()
    while not notify:
        line = p.stdout.readline()
        if not line:
            sys.exit("server closed the connection")
        r = json.loads(line)
        if r.get("id") == n:
            return r


def call(tool, /, image=None, fails=False, **args):
    t = time.time()
    r = send("tools/call", {"name": tool, "arguments": args})
    if "error" in r:
        sys.exit(f"{tool}: {r['error']}")
    r = r["result"]
    text = "\n".join(c["text"] for c in r["content"] if c["type"] == "text")
    print(f"[{time.time() - t:.2f}s] {tool}: {text[:700]}")
    for c in r["content"]:
        if c["type"] == "image":
            with open(os.path.join(out, (image or tool) + ".png"), "wb") as f:
                f.write(base64.b64decode(c["data"]))
    call.pictures = sum(c["type"] == "image" for c in r["content"])
    assert bool(r.get("isError")) == fails, "unexpected result"
    return text


r = send("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "smoke", "version": "1"}})
assert "instructions" in r["result"]
send("notifications/initialized", notify=True)
print("tools:", [t["name"] for t in send("tools/list")["result"]["tools"]])

call("build", fails=True, script="set(0,0,0,'stone')")
call("project", action="create", name="Smoke")
assert "Smoke 2" in call("project", action="create", name="Smoke")
call("project", action="open", name="Smoke")
house = """
fill(-4,0,-4, 14,0,12, "grass_block")
fill(0,0,0, 10,0,8, "spruce_planks")
walls(0,1,0, 10,4,8, "3 white_terracotta, 1 calcite")
for _, x in {0,10} do for _, z in {0,8} do fill(x,1,z, x,4,z, "stripped_oak_log") end end
fill(0,5,0, 10,5,8, "oak_planks")
roof{x1=0,x2=10,z1=0,z2=8,y=5,stairs="dark_oak_stairs",gable="white_terracotta"}
for _, x in {2,8} do fill(x,2,8, x,3,8, "glass_pane") fill(x,2,0, x,3,0, "glass_pane") end
set(5,1,8,"oak_door[facing=north,half=lower]") set(5,2,8,"oak_door[facing=north,half=upper]")
set(3,3,9,"red_wall_banner[facing=south]",{patterns={{"creeper","black"},{"border","yellow"}}})
fill(-4,1,-4, 14,1,-4, "oak_fence") fill(-4,1,-4, -4,1,12, "oak_fence") fill(14,1,-4, 14,1,12, "oak_fence")
set(7,1,9,"lantern") set(5,4,4,"lantern[hanging=true]") set(2,1,2,"crafting_table") set(3,1,2,"chest[facing=south]")
set(12,1,3,"player_head[rotation=4]")
"""
call("build", script=house, label="house", render=["iso", "northwest"], image="house")
call("render", views=["orbit:20,45", "eye:5.5,2.6,12>5.5,2.5,0"], cut="y<=3", image="cut")
call("render", views=["south", "west", "top", "iso"], image="ortho")
call("inspect", pixel=[1050, 300])
call("inspect", layer=2)
call("inspect", at=[14, 1, 0])
call("inspect", area=[0, 0, 0, 10, 10, 8])
call("blocks", query="dark oak stair")
call("blocks", color="#c06030", full=True, limit=8)
call("build", fails=True, script="fill(0,0,0,5,5,5,'glas')")
call("history", action="undo")
call("history", action="redo")
call("history", action="list")
call("notes", action="add", scope="general", text="No diorite")
call("notes", action="add", scope="project", text="Desert theme")
call("notes", fails=True, action="remove", scope="general", text="marble")
assert "No diorite" not in call("build", script="set(0,20,0,'stone')", image="auto")
assert call.pictures == 2, "builds picture themselves"
call("build", script="set(0,20,0,'dirt')", render=[])
assert call.pictures == 0
with open(os.path.join(data.name, "style.md"), "a") as f:
    f.write("Deep windows\n")
assert "Deep windows" in call("build", script="set(0,21,0,'stone')")
opened = call("project", action="open", name="Smoke")
assert all(t in opened for t in ("No diorite", "Desert theme", "Deep windows"))
call("project", action="create", name="Other")
assert "Desert theme" not in call("notes", action="read")
call("build", script="set(0,0,0,'stone')")
assert "No picture" in call("build", script="set(0,0,0,'air')")
assert "empty" in call("references", action="search", query="house")
shot = os.path.join(out, "house.png")
call("references", action="add", path=shot, names=["Small house"], tags="house, small", notes="Plain house.\\n- Fence all round.")
call("references", fails=True, action="add", path=shot, names=["small house"], tags="a", notes="b")
# A picture dropped into the folder shows up at once.
with open(shot, "rb") as f, open(os.path.join(data.name, "references", "dropped.png"), "wb") as g:
    g.write(f.read())
assert "not described" in call("references", action="search")
call("references", action="describe", names=["dropped"], tags="barn", notes="A barn.")
assert "small-house" in call("references", action="search", query="small houses", image="refs") and call.pictures == 1
assert "Fence all round" in call("references", action="view", names=["small-house", "dropped"]) and call.pictures == 2
call("references", fails=True, action="view", names=["../style"])
print("OK", flush=True)
call("project", action="create", name="Smoke parts")
call("build", label="ready-made parts", script="""
curved_roof{x1=40,x2=50,z1=0,z2=8,y=5,block="dark_oak",trim="spruce"}
spire{x=60,y=5,z=4,r=3,block="deepslate_tile"}
awning{x1=70,x2=76,z1=0,z2=3,y=5,facing="south"}
tree{x=85,y=0,z=4,kind="palm",height=11}
""")
assert call.pictures, "parts build returned no picture"
for style, sun in [("sunny", None), ("sunny", [-40, -30]), ("studio", [30, 40])]:
    call("render", image="shaded", views=["iso"], style=style, width=600, height=500, **({"sun": sun} if sun else {}))
    assert call.pictures == 1

call("project", action="create", name="Two floors")
r = call("build", script='''fill(0,0,0,12,10,12,"stone") fill(1,1,1,11,4,11,"air") fill(1,6,1,11,9,11,"air") fill(3,5,3,4,5,4,"air")''')
assert "floor y=5: x 3 to 4, z 3 to 4" in str(r), "the hole in the floor was not reported"
call("render", inside=True, image="inside.png")
call("project", action="create", name="Survival", survival=True)
r = call("build", fails=True, script='set(0,0,0,"stone") set(1,0,0,"light")')
assert "light: not obtainable in survival (1, first at 1, 0, 0)" in str(r)
call("build", script='set(0,0,0,"sea_lantern")', render=[])
assert "Similar: bedrock" not in str(call("blocks", query="bedrock"))
call("project", action="open", name="Survival")
call("build", fails=True, script='set(5,0,0,"barrier")')
call("project", action="create", name="Older", version="1.21.4")
assert "since" not in str(call("blocks", query="wool slab"))
r = call("build", fails=True, script='set(0,0,0,"red_wool_slab")')
assert "added in 26.3" in str(r)
call("project", action="open", name="Older", version="latest")
call("build", script='set(0,0,0,"red_wool_slab")', render=["iso"], image="wool_slab.png")
call("project", fails=True, action="open", name="Older", version="1.99")
call("project", action="create", name="entities")
call("build", script='fill(0,0,0,6,0,4,"stone") cushion(1,1,1,"red","south") painting(3,1,0,"south","kebab") item_frame(5,1,0,"south","apple") armor_stand(2,1,3,{arms=true})', image="entities")
assert "4 entities added" in call("build", script='remove_entities(0,0,0,6,4,4) cushion(1,1,1,"red","south") painting(3,1,0,"south","kebab") item_frame(5,1,0,"south","apple") armor_stand(2,1,3,{arms=true})', render=[])
assert "off" in call("build", script='display{x=0,y=1,z=0,block="dirt"}', fails=True)
call("project", action="status", display_entities=True)
assert "4 shulkers" in call("build", script='display{x=4,y=1,z=3,block="dirt",size={1,0.5,1},solid=true}', image="display")
call("project", action="open", name="entities")
assert "4 shulker" in call("inspect", area=[0, 0, 0, 6, 4, 4])
call("project", action="status", entities=False)
assert "no entities" in call("build", script='cushion(5,1,2,"blue")', fails=True)
call("project", action="create", name="models")
assert "off in this project" in call("model", fails=True, name="crate", script='part{x=-8,y=0,z=-8,block="oak_planks"}')
call("project", action="status", display_entities=True)
assert "2 parts" in call("model", name="crate", script='part{x=-8,y=0,z=-8,size=16,block="oak_planks",solid=true} group({name="lid"}, function() part{x=-9,y=16,z=-9,size={18,2,18},block="stripped_oak_wood"} end)')
assert "touches nothing" in call("model", name="loose", script='part{x=0,y=0,z=0,size=4,block="stone"} part{x=20,y=9,z=0,size=4,block="stone"}')
call("model", name="crate", focus="lid", views=["orbit:20,50"]); call("model", fails=True, name="crate", focus="nothing"); call("model", name="loose", remove=True)
r = call("build", script='fill(0,0,0,9,0,9,"stone") place_model("crate",2.5,1,2.5) place_model("crate",5.5,3,5.5)', render=["iso"])
assert "4 entities added" in r and "touching nothing" in r, r
assert "crate: 2 parts" in call("model")
call("project", action="create", name="pieces")
call("build", script='piece("island", function() fill(-4,0,-4,4,0,4,"grass_block") end) fill(0,1,0,2,3,2,"bricks")', render=[])
assert "island (81 blocks)" in call("project", action="status")
call("render", views=["iso"], hide=["island"], image="no_island")
assert "main, island" in call("render", hide=["nope"], fails=True)
assert 'piece "island"' in call("inspect", at=[4, 0, 4])
for kind in ("schem", "litematic"):
    call("project", action="open", name="pieces")
    r = call("export", format=kind, hide=["island"], paste_from=[1, 1, 1])
    path = r.split("\n")[0].removeprefix("Saved ")
    assert "Pieces: main" in r and "from (1, 1, 1)" in r and os.path.exists(path)
    assert "27 blocks" in call("import", path=path, project="from " + kind, image="import_" + kind)
call("project", action="open", name="pieces")
assert "pieces_2.schem" in call("export", format="schem", hide=["island"])
assert "chimney" in call("import", path=path, at=[0, 4, 0], piece="chimney")
call("import", path=os.path.abspath(__file__), fails=True)
call("project", action="create", name="loose")
r = call("build", script='fill(0,0,0,6,0,2,"stone") set(1,1,1,"iron_bars") set(1,1,2,"ladder[facing=south]") set(4,3,1,"lantern[hanging=true]")', render=[])
assert "ladder against iron_bars" in r and "lantern attached to nothing" in r and "Did you mean to?" in r
assert "ladder" in call("inspect", loose=True)
assert "2 blocks will break" in call("export", format="schem", folder=os.path.join(data.name, "my schematics"))
assert os.listdir(os.path.join(data.name, "my schematics")) == ["loose.schem"]
call("project", action="status", update_safe=True)
assert "poppy on stone" in call("build", script='set(6,1,1,"poppy")', fails=True)
assert "barrier holds it: (6, 21, 1) for lantern" in call("build", script='set(6,20,1,"lantern[hanging=true]")', fails=True)
r = str(call("build", script='set(6,20,1,"lantern[hanging=true]") set(6,21,1,"barrier")'))
assert "Did you mean" not in r, r
call("project", action="status", survival=True)
assert "invisible barrier" not in call("build", script='set(9,20,1,"lantern[hanging=true]")', fails=True)
call("project", action="create", name="closer")
r = call("build", image="closeups", script='''fill(0,0,0,12,0,12,"stone") fill(2,-1,2,6,0,6,"stone") fill(3,0,3,5,0,5,"water") set(3,0,3,"stone_brick_stairs") set(5,0,5,"oak_slab[waterlogged=false]")
fill(8,4,4,11,4,4,"white_wool") fill(8,2,7,11,2,7,"spruce_trapdoor[open=true,facing=south]") fill(8,1,4,8,2,4,"oak_fence")
fill(1,1,9,1,2,9,"stone") set(1,2,10,"red_wall_banner[facing=south]") set(1,2,11,"stone")''')
for s in ("4 spruce_trapdoor touching nothing", "oak_fence post ending short of white_wool", "red_wall_banner facing straight into stone", "oak_slab holding an air pocket", "outlined in red"):
    assert s in r, (s, r)
assert "waterlogged=true" in call("inspect", at=[3, 0, 3])
assert "4 spruce_trapdoor" in call("inspect", loose=True, image="loose")
call("project", action="create", name="unplanned")
r = call("build", script='fill(0,0,0,8,5,8,"stone_bricks") fill(1,1,1,7,4,7,"air")')
assert "no blueprint" in r, r
r = call("build", script='fill(1,1,4,6,4,4,"spruce_planks")')
assert "no blueprint" not in r and "inner wall stopping 1 short" in r, r
call("project", action="create", name="river")
r = call("build", script='fill(0,-8,0,12,-8,6,"sand") fill(0,-7,0,12,0,6,"water") fill(0,4,0,12,4,6,"spruce_planks") fill(3,-3,3,3,3,3,"dark_oak_log") support{x=9,z=3,block="dark_oak_log"}')
assert "dark_oak_log post hanging above the bed of the water: 1, at (3, -3, 3)" in r, r
call("project", action="create", name="planned")
assert "no plan yet" in call("blueprint")
house = {"floors": [
    {"name": "ground", "y": 0, "rooms": [{"name": "shop", "area": [0, 0, 12, 9]}, {"name": "forge", "area": [12, 0, 20, 9]}, {"name": "tower", "area": [20, 0, 28, 8], "round": True}, {"name": "yard", "area": [-4, 9, 28, 18], "open": True}],
     "doors": [{"between": ["yard", "shop"], "width": 2}, {"between": ["shop", "forge"]}, {"between": ["forge", "tower"]}]},
    {"name": "upper", "y": 5, "rooms": [{"name": "bedroom", "area": [0, 0, 12, 9]}, {"name": "study", "area": [12, 0, 20, 9]}, {"name": "lookout", "area": [20, 0, 28, 8], "round": True}], "doors": [{"between": ["bedroom", "study"]}]}],
    "stairs": [{"from": "shop", "to": "bedroom"}]}
r = call("blueprint", image="blueprint_bad", **house)
assert '"lookout" cannot be reached' in r and call.pictures == 1, r
r = call("blueprint", image="blueprint", stairs=house["stairs"] + [{"from": "tower", "to": "lookout", "kind": "spiral"}])
assert "The plan works" in r, r
r = call("build", image="planned", script='raise_plan{doors="oak_door"} assert(plan.rooms["shop"].x2 == 12)', render=["cut", "iso"][1:])
assert "Did you mean" not in r and "against the plan" not in r, r
assert "differs" not in call("blueprint")
assert "Nothing would break" in call("inspect", loose=True)
r = call("build", script='local d = plan.doors[2].cells[1] set(d[1] + 1, 1, d[2], "bookshelf")', render=[])
assert "door shop to forge blocked by bookshelf" in r, r
assert "blocked by bookshelf" in call("inspect", loose=True)
call("render", image="planned_cut", views=["orbit:30,55"], cut="y<=4")
call("project", action="open", name="closer")
assert "Tour page 1 of" in call("render", tour=1, image="tour")
call("render", tour=99, fails=True)
assert "landmark" in call("render", fronts=1)
assert "no paths on the map" in call("render", paths=1, fails=True)
call("project", action="create", name="neighbours")
r = call("build", script='''piece("island") fill(-40,0,-40,40,0,40,"grass_block") piece("hut") for _,x in {-30,20} do fill(x,1,0,x+8,6,8,"oak_planks") fill(x+1,2,1,x+7,5,7,"air") end''')
assert "hut 42 east" in r and "tell each one's story" in r, r
assert "Together, page 1 of 1" in call("render", image="together", together=1) and call.pictures == 1
assert "2 rooms or lofts that nobody can walk into" in call("inspect", loose=True)
call("build", label="canal", render=[], script='''local l=terrain{x1=500,z1=0,x2=560,z2=60,y=8} l:river{points={{530,0},{530,60}},width=11} l:build{} local y for h=12,1,-1 do if string.find(get(530,h,30),"water") then y=h break end end assert(y,"no water") banks{points={{530,0},{530,60}},width=11,y=y,stakes="oak_fence"}''')
call("build", label="no canal", render=[], script='fill(495,-30,-5,565,40,65,"air")')
call("project", action="open", name="closer")
before = call("project", action="status")
assert "Preview only" in call("build", script="fill(0,300,0,3,303,3,'stone')", preview=True)
assert call("project", action="status") == before
call("render", tour=1, fullbright=True)
call("render", style="sunny", fullbright=True, fails=True)
call("project", action="create", name="mapped")
assert "no map yet" in call("map")
plan = [{"name": "spawn", "kind": "zone", "at": [[0, 0]], "radius": 45}, {"name": "sea", "kind": "water", "points": [[30, -60], [70, -60], [70, 60], [38, 60], [46, 10]]},
    {"name": "border ring", "kind": "clear", "at": [[0, 0]], "radius": 45, "inner": 42}, {"name": "castle", "kind": "landmark", "area": [10, -20, 26, -4], "height": 14, "facing": "west"},
    {"name": "stalls", "kind": "landmark", "at": [[-20, 10], [-20, 20]], "size": [7, 6], "facing": "east"}, {"name": "boulders", "kind": "scenery", "at": [[-30, -20], [24, -6], [0, 43]], "radius": 4},
    {"name": "main path", "kind": "path", "points": [[-16, 15], [0, 0], [9, -12]], "width": 4}]
r = call("map", items=plan, image="map_bad")
assert '"boulders" and "castle" overlap' in r and 'covers "border ring"' in r and call.pictures == 1, r
r = call("map", items=[{"name": "boulders", "kind": "scenery", "at": [[-30, -20], [0, 30]], "radius": 4}], image="map")
assert "Nothing clashes" in r, r
r = call("build", functions={"rock": "function(x, z, r) place(shape.sphere(x, ground(x, z) + 1, z, r), 'stone') end"}, script="nonsense(", fails=True)
assert "Saved functions: rock(x, z, r)" in r, r
r = call("build", script='fill(-50,0,-50,50,0,50,"grass_block") piece("Boulders", function() for _, p in map.boulders.at do rock(p[1], p[2], 3) end end) assert(on_map("castle", 12, -6) and not on_map("castle", 0, 0) and on_map("border ring", 43, 0))', render=[])
assert "against the plan" not in r and "Did you mean" not in r, r
r = call("build", script='piece("boulders", function() rock(0, 43, 3) end)', render=[])
assert "outside its place on the map" in r and '"border ring" should stay clear' in r, r
assert "rock(x, z, r)" in call("project", action="status") and "shape.sphere" in call("inspect", function="rock")
r = call("build", image="cut", script='place(shape.cylinder(0,1,0,9,1):subtract(shape.cylinder(0,1,0,7,1)),"smooth_quartz_slab") at(6,1,0,{rotate=20},function() fill(-2,0,-1,2,1,1,"yellow_concrete") fill(-2,2,-1,0,3,1,"yellow_concrete") end) lock("boulders") fill(-30,2,-20,-28,3,-20,"dirt")')
assert "yellow_concrete cutting into smooth_quartz_slab" in r and "close by" in r and '"Boulders" is locked' in r, r
assert "Locked pieces: Boulders" in call("project", action="status")
r = call("build", script='replace(-60,0,-60,60,9,60,"smooth_quartz","air") set(0,1,0,"red_wool_stairs") replace(0,1,0,0,1,0,"red_wool","air")', render=[])
assert "left 1 red_wool_stairs" in r, r
r = call("head", name="lamp", script='fill("all","#443322") rect("wrap",0,2,32,3,"#ffcc55") noise("all",0.05) fill("hat_top","#221100")', image="head")
assert "Not published" in r and call.pictures == 1, r
r = call("build", script='head(0,60,0,"south","lamp") head(0,61,0,45,"lamp") armor_stand(2,60,0,{head="head:lamp"})', render=[])
assert "Placed" in r or "placed" in r, r
assert "no head named" in call("build", script='head(0,60,0,"south","nope")', fails=True)
r = call("export", format="schem", hide=["Boulders"])
assert "not published yet: lamp" in r, r
r = call("head", name="lamp", script='pixel("front",0,0,"#ff0000")', keep=True)
assert "lamp: painted" in call("head"), r
r = call("build", script="""at(200,10,0,{},function()
  fill(0,0,0,4,5,0,mix{stone_bricks=4,cracked_stone_bricks=1}) fill(1,1,0,3,3,0,"air") fill(1,1,-1,3,3,-1,"light_blue_stained_glass")
  fill(1,0,1,3,0,1,"spruce_stairs[facing=north,half=top]") set(0,4,1,"spruce_stairs[facing=east,half=top]") set(4,4,1,"spruce_stairs[facing=west,half=top]") fill(1,4,1,3,4,1,"spruce_slab[type=top]")
  set(1,1,1,"potted_poppy") head(3,1,1,"south","lamp") item_frame(2,5,1,"south","clock") end)""", render=[])
r = call("pack", image="pack_save", action="save", name="medieval/arched window", region=[200, 10, -1, 204, 15, 1], anchor=[202, 10, 0], description="Window with a flower shelf.", tags="window, medieval, small")
assert "Saved medieval/arched window (build, 5x6x3)" in r and call.pictures == 1, r
r = call("pack", action="save", name="medieval/warm stone", palette='{wall=mix{stone_bricks=4,cracked_stone_bricks=1}, trim="dark_oak_planks"}', description="Walls and trim.", tags="palette, stone, warm")
assert 'palette("medieval/warm stone")' in r, r
r = call("export", format="world", ground=0, name="Smoke World")
assert "Saved the world folder" in r and "creative" in r
w = re.search(r"world folder (.+)", r).group(1)
assert os.path.exists(os.path.join(w, "level.dat")) and os.listdir(os.path.join(w, "dimensions/minecraft/overworld/region"))
assert "Smoke World 2" in call("export", format="world", name="Smoke World")
assert "is a world itself" in call("export", fails=True, format="world", folder=w)
call("build", label="themes", render=[], script='biome("savanna",{x=200,z=0,r=12}) fill(190,0,-10,210,0,10,"grass_block") tree{x=200,y=1,z=0,kind="acacia"} tree{x=230,y=1,z=0,kind="mushroom"} tree{x=260,y=1,z=0,kind="jungle"} tree{x=300,y=1,z=0,kind="conifer",snow=true} tree{x=330,y=1,z=0,kind="birch"}')
call("build", label="remove themes", render=[], script='fill(170,-5,-40,360,50,40,"air")')
r = call("pack", action="save", name="medieval/boulder", function="rock", example='fill(-5,0,-5,5,0,5,"grass_block") rock(0,0,3)', description="Boulder on the ground.", tags="rock, terrain")
assert "rock(x, z, r)" in r, r
call("pack", action="save", name="medieval/lamp", head="lamp", description="Lamp.", tags="lamp, light")
assert "arched window" in call("pack", image="packs", action="search", query="window") and call.pictures == 1
file = re.search(r"Saved (.+\.aibpack) with 4 assets", call("pack", action="export", name="medieval")).group(1)
assert "Added the pack" in call("pack", action="import", path=file, name="copy")
call("project", action="create", name="figures")
call("build", script='fill(0,0,0,6,0,6,"stone") armor_stand(1,1,1,{}) armor_stand(4,1,4,{}) cushion(3,1,3,"red","south")', render=[])
assert "1 entities" in call("export", format="schem", hide=["armor_stand"])
assert "3 entities" in call("export", format="schem")
call("render", hide=["cushion", "armor_stand"])
assert "the entities armor_stand, cushion" in call("render", hide=["painting"], fails=True)
call("project", action="create", name="walked")
call("map", items=[{"name": "lane", "kind": "path", "points": [[-30, 0], [30, 0]], "width": 3}])
call("build", script='fill(-40,0,-20,40,0,20,"grass_block") for x=-30,30,3 do set(x,1,4,"poppy") end', render=[])
r = call("render", paths=1, image="paths")
assert '"lane" have nothing beside them on the left' in r and "on the right" not in r and call.pictures == 1, r
assert "nothing beside them" in call("inspect", loose=True)
call("project", action="create", name="packed")
r = call("build", image="pack_use", script="""fill(-8,0,-8,8,0,8,"grass_block") local m=palette("medieval/warm stone") fill(-8,1,-8,8,8,-8,m.wall) fill(-8,9,-8,8,9,-8,m.trim)
  asset(-4,1,-8,"copy/arched window",{swap={spruce="oak"}}) asset(4,1,-8,"medieval/arched window") asset(0,1,3,"medieval/arched window",{facing="west"}) asset(5,1,3,"medieval/arched window",{rotate=180,mirror=true})""", render=["orbit:25,20"])
assert "Did you mean" not in r or "arched" not in r, r
assert "lamp: painted" in call("head")
assert "different function" not in call("pack", action="use", name="medieval/boulder") and "rock(x, z, r)" in call("project", action="status")
call("pack", action="remove", name="medieval/lamp")
assert "there is no asset" in call("pack", action="show", name="medieval/lamp", fails=True)
assert "Restored" in call("pack", action="restore", name="medieval/lamp")
call("project", action="create", name="mended")
assert "edits=" in call("build", script='fill(0,0,0,9,0,9,"ston") set(2,1,2,"oak_planks")', fails=True)
assert "Placed 101" in call("build", edits=[{"find": '"ston"', "replace": '"stone"'}], render=[])
assert "times; include more" in call("build", edits=[{"find": "0,", "replace": "1,1"}], fails=True)
call("build", functions={"hut": 'function(x) piece("hut",function() fill(x,1,5,x+1,2,6,"oak_planks") end) end'}, script="hut(4)", preview=True)
assert "Placed 8 " in call("build", again=True, render=[])
call("build", edits=[{"find": "oak_planks", "replace": "birch_planks", "function": "hut"}])
assert "birch_planks" in call("inspect", function="hut")
call("build", script='move_piece("hut",3,0,-4)', render=[])
assert "oak_planks" in call("inspect", at=[7, 1, 1]) and "air" in call("inspect", at=[4, 1, 5])
call("build", script='set(1,4,1,"stone")', render=[])
assert "stone touching nothing" in call("inspect", loose=True)
call("inspect", intended=[{"at": [1, 4, 1], "why": "a floating marker for the test"}])
r = call("inspect", loose=True)
assert "Marked as deliberate" in r and "Not compared with a reference" in r and "touching nothing: 1" not in r, r
r = call("inspect", walk=[[0, 1, 0], [9, 1, 9], [30, 1, 0]])
assert "(9, 1, 9): reached" in r and "nowhere to stand" in r, r
call("render", compare="small-house", image="compare")
assert call.pictures == 2 and "Not compared" not in call("inspect", loose=True)
call("build", script='clear_piece("hut")', render=[])
assert "air" in call("inspect", at=[7, 1, 1])
call("project", action="save")
p.stdin.close()
p.wait(10)
os._exit(0)
