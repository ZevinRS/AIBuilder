//! Runs scripts against the real block list. Skipped when setup has not been run.
use aib_build::{Project, Setup, run};
use aib_core::{IVec3, Registry, World, transform::Turn};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

static REG: LazyLock<Option<Arc<Registry>>> = LazyLock::new(|| {
    let f = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("AIBuilder/26.4.1/blocks.json");
    f.exists().then(|| Arc::new(Registry::load(&f).unwrap()))
});

const KIT: &str = include_str!("../../../prompts/kit.luau");

fn exec(code: &str) -> Result<aib_build::Outcome, String> {
    run(REG.as_ref().unwrap(), &World::default(), &Setup { kit: KIT.into(), ..Setup::default() }, code, true, Duration::from_secs(5)).map_err(|e| e.to_string())
}
fn at(o: &aib_build::Outcome, x: i32, y: i32, z: i32) -> String {
    REG.as_ref().unwrap().format_short(o.world.get(IVec3::new(x, y, z)))
}
macro_rules! need_data {
    () => {
        if REG.is_none() {
            eprintln!("skipped: run setup first");
            return;
        }
    };
}

#[test]
fn shapes_have_expected_sizes() {
    need_data!();
    let size = |code: &str| {
        let o = exec(code).unwrap();
        let (lo, hi) = o.world.bounds().unwrap();
        ((hi - lo + 1).to_array(), o.world.count())
    };
    assert_eq!(size("fill(0,0,0,9,4,2,'stone')"), ([10, 5, 3], 150));
    assert_eq!(size("walls(0,0,0,9,4,9,'stone')"), ([10, 5, 10], 180));
    assert_eq!(size("hollow(0,0,0,9,9,9,'stone')"), ([10, 10, 10], 1000 - 512));
    assert_eq!(size("place(shape.sphere(0,0,0,5),'stone')").0, [11, 11, 11]);
    assert_eq!(size("place(shape.cylinder(0,0,0,4,7),'stone')").0, [9, 7, 9]);
    assert_eq!(size("place(shape.dome(0,0,0,6),'stone')").0, [13, 7, 13]);
    assert_eq!(size("place(shape.prism({{0,0},{8,0},{8,6},{0,6}},1,3),'stone')").0, [9, 3, 7]);
    assert_eq!(size("place(shape.box(0,0,0,9,9,9):subtract(shape.box(1,1,1,8,8,8)),'stone')").1, 1000 - 512);
}

#[test]
fn large_fill_is_quick() {
    need_data!();
    let t = std::time::Instant::now();
    let o = exec("fill(-500,0,-500,499,63,499,'stone') place(shape.sphere(0,64,0,60),'dirt')").unwrap();
    assert!(o.world.count() > 64_000_000);
    eprintln!("64 million blocks and a sphere: {:?}", t.elapsed());
}

#[test]
fn turned_builds_keep_their_directions() {
    need_data!();
    let o = exec("at(10,0,0,{rotate=90},function() set(3,0,0,'oak_stairs[facing=east]') set(0,1,0,'oak_log[axis=x]') print(get(3,0,0)) end)").unwrap();
    assert_eq!(at(&o, 10, 0, 3), "oak_stairs[facing=south]");
    assert_eq!(at(&o, 10, 1, 0), "oak_log[axis=z]");
    assert_eq!(o.output.trim(), "oak_stairs[facing=east]");
    let o = exec("at(0,0,0,{mirror=true},function() fill(1,0,0,3,0,0,'oak_door[facing=east,hinge=left]') end)").unwrap();
    assert_eq!(at(&o, -2, 0, 0), "oak_door[facing=west,hinge=right]");
}

#[test]
fn turns_combine_like_positions() {
    need_data!();
    let r = REG.as_ref().unwrap();
    let all = || [false, true].into_iter().flat_map(|mirror| (0..4).map(move |quarters| Turn { mirror, quarters }));
    let p = IVec3::new(3, 5, 7);
    for (a, b) in all().flat_map(|a| all().map(move |b| (a, b))) {
        assert_eq!(a.after(b).pos(p), a.pos(b.pos(p)));
        for s in ["oak_stairs[facing=east,shape=inner_left]", "rail[shape=ascending_east]", "rail[shape=south_east]", "oak_sign[rotation=3]", "crafter[orientation=up_west]", "oak_fence[north=true,east=true]"] {
            let s = r.parse_state(s).unwrap();
            assert_eq!(a.after(b).state(r, s), a.state(r, b.state(r, s)), "{a:?} {b:?} {}", r.format_short(s));
        }
    }
}

#[test]
fn blocks_connect() {
    need_data!();
    let o = exec("fill(0,0,0,4,0,0,'oak_fence') set(5,0,0,'stone') fill(0,0,3,2,1,3,'cobblestone_wall') set(0,0,6,'glass_pane') set(0,0,7,'glass_pane') set(9,0,0,'oak_stairs[facing=north]') set(9,0,-1,'oak_stairs[facing=east]') set(12,0,0,'oak_fence') set(13,0,0,'oak_leaves')").unwrap();
    assert_eq!(at(&o, 0, 0, 0), "oak_fence[east=true]");
    assert_eq!(at(&o, 4, 0, 0), "oak_fence[east=true,west=true]");
    assert_eq!(at(&o, 12, 0, 0), "oak_fence");
    assert_eq!(at(&o, 1, 0, 3), "cobblestone_wall[east=tall,up=false,west=tall]");
    assert_eq!(at(&o, 1, 1, 3), "cobblestone_wall[east=low,up=false,west=low]");
    assert_eq!(at(&o, 0, 1, 3), "cobblestone_wall[east=low]");
    assert_eq!(at(&o, 0, 0, 6), "glass_pane[south=true]");
    assert_eq!(at(&o, 9, 0, 0), "oak_stairs[shape=outer_right]");
}

#[test]
fn errors_point_at_the_line() {
    need_data!();
    let e = exec("local x = 1\nset(0,0,0,'stoen')").err().unwrap();
    assert!(e.contains('2') && e.contains("stone"), "{e}");
    let e = exec("while true do end").err().unwrap();
    assert!(e.contains("stopped after"), "{e}");
    assert!(exec("io.open('x')").is_err() && exec("os.execute('x')").is_err());
}

#[test]
fn projects_round_trip() {
    need_data!();
    let r = REG.as_ref().unwrap();
    let dir = std::env::temp_dir().join(format!("aib-test-{}", std::process::id()));
    let o = exec("fill(-20,-5,0,30,20,30,mix{stone=3,andesite=1}) set(0,30,0,'oak_sign',{text={'Hello','World'}}) set(1,30,0,'red_banner',{patterns={{'creeper','black'}}})").unwrap();
    let mut p = Project::new(&dir, "Test build").unwrap();
    p.commit("first", o.world);
    p.save(r).unwrap();
    let q = Project::open(r, &dir, "Test build").unwrap();
    assert_eq!((q.world.count(), q.world.bounds()), (p.world.count(), p.world.bounds()));
    for (k, s) in p.world.sections() {
        let t = q.world.section(k).unwrap();
        assert!((0..4096).all(|i| s.get(i) == t.get(i)) && s.block_entities == t.block_entities);
    }
    assert_eq!(Project::list(&dir), ["Test build"]);
    assert_eq!((p.step_back().as_deref(), p.world.count()), (Some("first"), 0));
    assert_eq!((p.step_forward().as_deref(), p.world.count()), (Some("first"), q.world.count()));
    assert!(Project::new(&dir, "../evil").is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn mix_follows_its_weights() {
    need_data!();
    let o = exec("fill(0,0,0,31,31,31,mix{stone=3,andesite=1})").unwrap();
    let mut stone = 0;
    for x in 0..32 {
        for y in 0..32 {
            for z in 0..32 {
                stone += (at(&o, x, y, z) == "stone") as i32;
            }
        }
    }
    let share = stone as f32 / 32768.0;
    assert!((share - 0.75).abs() < 0.03, "stone share {share}");
}

/// Every column of a roof must touch its neighbours, or light and rain get in.
fn assert_no_gaps(o: &aib_build::Outcome, lo: (i32, i32), hi: (i32, i32)) {
    let span = |x: i32, z: i32| {
        let ys: Vec<i32> = (-5..80).filter(|&y| at(o, x, y, z) != "air").collect();
        (!ys.is_empty()).then(|| (ys[0], *ys.last().unwrap()))
    };
    for x in lo.0..=hi.0 {
        for z in lo.1..=hi.1 {
            let Some(a) = span(x, z) else { panic!("hole at {x} {z}") };
            for b in [span(x + 1, z), span(x, z + 1)].into_iter().flatten() {
                assert!(a.0 <= b.1 + 1 && b.0 <= a.1 + 1, "gap beside {x} {z}: {a:?} {b:?}");
            }
        }
    }
}

#[test]
fn thin_lines_have_no_holes() {
    need_data!();
    for (x, y, z) in [(7, 20, 3), (9, 9, 9), (-4, 5, 13), (0, 0, 0)] {
        let o = exec(&format!("line({{0,0,0}}, {{{x},{y},{z}}}, 'stone')")).unwrap();
        assert_eq!(o.world.count(), 1 + IVec3::new(x, y, z).abs().max_element() as usize);
        assert_eq!((at(&o, 0, 0, 0), at(&o, x, y, z)), ("stone".into(), "stone".into()));
    }
}

#[test]
fn kit_roofs_are_closed() {
    need_data!();
    for shape in ["flare", "swell", "straight"] {
        for (x2, z2) in [(12, 8), (9, 13), (6, 6)] {
            let o = exec(&format!("curved_roof{{x1=0,x2={x2},z1=0,z2={z2},y=4,block='dark_oak',trim='spruce',ribs=3,gable='white_wool',shape='{shape}'}}")).unwrap();
            assert_no_gaps(&o, (0, 0), (x2, z2));
            // The roof sits on the wall tops without a slit.
            assert_ne!(at(&o, x2 / 2, 5, 0), "air", "{shape} {x2} {z2}");
        }
        for sides in ["round", "square", "octagon"] {
            let o = exec(&format!("spire{{x=0,y=4,z=0,r=4,block={{dark_oak=2,spruce=1}},shape='{shape}',sides='{sides}'}}")).unwrap();
            assert_no_gaps(&o, (-3, -3), (3, 3));
        }
    }
}

#[test]
fn kit_materials_and_slopes_match() {
    need_data!();
    // Every spelling of a material finds the same family.
    for name in ["stone_brick", "stone_bricks", "stone_brick_stairs", "stone_brick_slab"] {
        let o = exec(&format!("surface{{x1=0,x2=4,z1=0,z2=0,block='{name}',height=function(x) return x end}}")).unwrap();
        assert!(at(&o, 2, 2, 0).starts_with("stone_brick_stairs"), "{name}: {}", at(&o, 2, 2, 0));
        assert!(at(&o, 2, 2, 0).contains("facing=east"), "{}", at(&o, 2, 2, 0));
    }
    let o = exec("surface{x1=0,x2=4,z1=0,z2=0,block='oak',height=function(x) return x/2 end}").unwrap();
    assert_eq!(at(&o, 1, 1, 0), "oak_slab");
    // Wool stairs are new, so projects for older versions get whole blocks.
    let code = "surface{x1=0,x2=4,z1=0,z2=0,block='red_wool',height=function(x) return x end}";
    assert_eq!(at(&exec(code).unwrap(), 2, 2, 0), "red_wool_stairs[facing=east]");
    let old = aib_build::limits::Limits { version: Some("1.21.4".into()), ..Default::default() };
    let o = run(REG.as_ref().unwrap(), &World::default(), &Setup { kit: KIT.into(), limits: old.clone(), ..Setup::default() }, code, true, Duration::from_secs(5)).unwrap();
    assert_eq!(at(&o, 2, 2, 0), "red_wool");
}

#[test]
fn kit_plants_and_cloth_build() {
    need_data!();
    for kind in ["round", "pads", "conifer", "palm", "dead"] {
        for height in [5, 12, 30] {
            let o = exec(&format!("tree{{x=0,y=0,z=0,kind='{kind}',height={height}}}")).unwrap();
            let (lo, hi) = o.world.bounds().unwrap();
            // All the wood is one piece, touching face to face.
            let wood = |p: IVec3| {
                let n = at(&o, p.x, p.y, p.z);
                // Palm trunks have mud bricks and stairs in them, and dark oak coconuts beside them.
                (n.contains("_wood") || n.contains("mud_brick") || n.contains("jungle_stairs")) && !n.contains("stripped_dark_oak")
            };
            let all: Vec<IVec3> = (lo.x..=hi.x).flat_map(|x| (lo.y..=hi.y).flat_map(move |y| (lo.z..=hi.z).map(move |z| IVec3::new(x, y, z)))).filter(|&p| wood(p)).collect();
            let (mut seen, mut next) = (std::collections::HashSet::from([all[0]]), vec![all[0]]);
            while let Some(p) = next.pop() {
                next.extend(aib_core::Dir::ALL.map(|d| p + d.offset()).into_iter().filter(|&q| wood(q) && seen.insert(q)));
            }
            assert_eq!(seen.len(), all.len(), "{kind} {height}: loose wood");
            assert!(hi.y >= height * 2 / 3 && hi.y <= height * 2 && lo.y >= -height, "{kind} {height}: {lo} {hi}");
        }
    }
    let o = exec("tree{x=0,y=0,z=0} tree{x=40,y=0,z=0}").unwrap();
    let count = |lo: i32| (lo..lo + 30).flat_map(|x| (0..30).map(move |y| (x, y))).filter(|&(x, y)| at(&o, x, y, 0) != "air").count();
    assert_ne!(count(-15), count(25), "trees should differ");
    let o = exec("awning{x1=0,x2=4,z1=1,z2=3,y=4,facing='south',post='oak_fence',ground=0}").unwrap();
    assert_eq!(at(&o, 0, 1, 3), "oak_fence");
    assert!(at(&o, 1, 2, 3).contains("trapdoor"), "{}", at(&o, 1, 2, 3));
    exec("canopy{x1=0,x2=8,z1=0,z2=6,y=1} swirl{x=0,y=30,z=0,r=12,depth=8} swirl{x=0,y=60,z=0,r=8,upright=true}").unwrap();
}

#[test]
fn kit_mistakes_are_explained() {
    need_data!();
    let fails = |code: &str| exec(code).err().unwrap();
    assert_eq!(fails("\ntree{x=0,y=0}"), "line 2: tree needs z\nThat line: tree{x=0,y=0}");
    assert!(fails("spire{x=0,y=0,z=0,r=3,block='oak',hieght=4}").contains("no option \"hieght\""));
    assert!(fails("curved_roof{x1=0,x2=4,z1=0,z2=4,y=0,block='okay'}").contains("unknown block or material \"okay\""));
}

#[test]
fn pieces_survive_connecting_replacing_and_saving() {
    let o = exec(r#"piece("island", function() fill(-3,0,-3,3,0,3,"grass_block") end)
        fill(0,1,0,2,1,0,"oak_fence") piece("garden") set(3,1,0,"oak_fence") cushion(-2,1,-2,"red")
        replace(-3,0,-3,3,0,3,"grass_block","dirt") to_piece(2,1,0,2,1,0,"garden")"#)
    .unwrap();
    let want = [("main".to_string(), 2, 0), ("island".into(), 49, 0), ("garden".into(), 2, 1)];
    assert_eq!(o.world.pieces(), want);
    let reg = REG.as_ref().unwrap();
    let dir = std::env::temp_dir().join(format!("aib-pieces-{}", std::process::id()));
    let mut p = aib_build::Project::new(&dir, "p").unwrap();
    p.world = o.world;
    p.save(reg).unwrap();
    let back = aib_build::Project::open(reg, &dir, "p").unwrap().world;
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(back.pieces(), want);
    assert_eq!(back.piece_at(IVec3::new(3, 1, 0)), "garden");
}

#[test]
fn sides_chosen_by_hand_stay() {
    let base = "fill(0,0,0,4,0,2,'stone') fill(0,1,0,4,1,0,'stone') set(2,1,1,'glass_pane[east=true,west=true]') set(1,1,1,'glass_pane') set(3,1,1,'glass_pane')";
    let o = exec(base).unwrap();
    assert!(!at(&o, 2, 1, 1).contains("north=true"), "{}", at(&o, 2, 1, 1));
    assert!(at(&o, 1, 1, 1).contains("north=true"));
    // A later edit beside it leaves the choice alone, but still joins its other neighbours.
    let reg = REG.as_ref().unwrap();
    let again = run(reg, &o.world, &Setup { kit: KIT.into(), ..Setup::default() }, "set(2,1,2,'glass_pane') set(1,1,2,'glass_pane')", true, Duration::from_secs(5)).unwrap();
    assert!(!at(&again, 2, 1, 1).contains("north=true"));
    assert!(at(&again, 1, 1, 1).contains("south=true"));
}

#[test]
fn mixes_come_in_patches_unless_asked_not_to() {
    need_data!();
    // How often a stone has another stone beside it. One in four is what chance alone gives.
    let paired = |mix: &str| {
        let o = exec(&format!("fill(0,0,0,47,3,47,{mix})")).unwrap();
        let stone: Vec<_> = (0..47).flat_map(|x| (0..48).map(move |z| (x, z))).filter(|&(x, z)| at(&o, x, 0, z) == "stone").collect();
        stone.iter().filter(|&&(x, z)| at(&o, x + 1, 0, z) == "stone").count() as f32 / stone.len() as f32
    };
    for mix in ["\"3 dirt, 1 stone\"", "mix{dirt=3,stone=1}", "mix{dirt=3,stone=1,scale=5,cells=true}"] {
        assert!(paired(mix) > 0.45, "{mix}: {}", paired(mix));
    }
    assert!(paired("mix{dirt=3,stone=1,scale=0}") < 0.35);
    exec("local v, edge = voronoi(3.2, 1.5, 0, 4) assert(v >= 0 and v < 1 and edge >= 0) local p = perlin(3.2, 1.5) assert(p >= 0 and p < 1)").unwrap();
}

fn with(world: &World, f: &[(&str, &str)], locks: &[(&str, i32)], code: &str) -> Result<aib_build::Outcome, String> {
    let setup = Setup { kit: KIT.into(), functions: f.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(), locks: locks.iter().map(|(a, b)| (a.to_string(), *b)).collect(), ..Setup::default() };
    run(REG.as_ref().unwrap(), world, &setup, code, true, Duration::from_secs(5)).map_err(|e| e.to_string())
}

#[test]
fn saved_functions_are_there_for_every_script() {
    need_data!();
    let duck = ("duck", "function(x, y, z, color)\n\tbody(x, y, z, color or 'yellow_wool')\nend");
    let body = ("body", "local h = 2\nreturn function(x, y, z, b) fill(x, y, z, x, y + h, z, b) end");
    let o = with(&World::default(), &[duck, body], &[], "duck(0,0,0) duck(4,0,0,'red_wool')").unwrap();
    assert_eq!((at(&o, 0, 2, 0).as_str(), at(&o, 4, 1, 0).as_str()), ("yellow_wool", "red_wool"));
    assert_eq!(aib_build::library::signature(duck.0, duck.1), "duck(x, y, z, color)");
    assert_eq!(aib_build::library::signature(body.0, body.1), "body(x, y, z, b)");
    let bad = |n: &str, c: &str| with(&World::default(), &[(n, c)], &[], "").err().unwrap();
    assert!(bad("fill", "function() end").contains("built in"));
    assert!(bad("two words", "function() end").contains("letters"));
    assert!(bad("duck", "function(x) if end").contains("duck has a mistake"));
    assert!(bad("duck", "local x = 1").contains("not a function"));
    assert!(with(&World::default(), &[("duck", "function(x)\n\tset(x, 0, 0, 'nope')\nend")], &[], "\nduck(1)").err().unwrap().contains("line 2"));
}

#[test]
fn locked_pieces_stay_as_they_were() {
    need_data!();
    let o = exec("fill(0,0,0,20,0,20,'sand') piece('ring', function() fill(5,0,5,9,0,5,'red_concrete') end) lock('ring',{above=2}) place(shape.sphere(7,1,5,3),'stone')").unwrap();
    assert_eq!((at(&o, 7, 0, 5).as_str(), at(&o, 7, 2, 5).as_str(), at(&o, 7, 3, 5).as_str(), at(&o, 7, 1, 6).as_str()), ("red_concrete", "air", "stone", "stone"));
    assert!(o.notes[0].contains("\"ring\" is locked"), "{:?}", o.notes);
    assert_eq!(o.locks["ring"], 2);
    let again = with(&o.world, &[], &[("ring", 2)], "fill(0,0,0,20,0,20,'dirt')").unwrap();
    assert_eq!((at(&again, 7, 0, 5).as_str(), at(&again, 7, 0, 6).as_str()), ("red_concrete", "dirt"));
    assert_eq!(again.world.piece_at(IVec3::new(7, 0, 5)), "ring");
    let free = with(&o.world, &[], &[("ring", 2)], "unlock('ring') fill(0,0,0,20,0,20,'dirt')").unwrap();
    assert_eq!(at(&free, 7, 0, 5), "dirt");
    assert!(free.locks.is_empty() && free.notes.is_empty());
    assert!(exec("lock('nothing')").err().unwrap().contains("no piece"));
}

#[test]
fn ground_looks_past_plants() {
    need_data!();
    let o = exec("fill(0,0,0,20,3,20,'sand') set(2,4,2,'short_grass') fill(5,4,5,5,9,5,'jungle_log') fill(3,10,3,8,10,8,'jungle_leaves') fill(12,3,12,12,3,12,'water')
        at(1,2,1,{rotate=90},function() print(ground(-1,1)) end) print(ground(5,5)) print(ground(12,12)) print(ground(50,50)) fill(0,20,0,20,20,20,'stone') print(ground(5,5)) print(ground(5,5,{from=19})) print(ground(5,5,{only='jungle_leaves'}))").unwrap();
    let lines: Vec<String> = o.output.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect();
    assert_eq!(lines, ["1 sand", "3 sand", "2 sand", "nil nil", "20 stone", "3 sand", "10 jungle_leaves"]);
}

#[test]
fn any_angle_turns_without_holes() {
    need_data!();
    let part = "function() fill(-4,0,-4,4,6,4,'stone') set(4,3,0,'coal_block') set(0,7,0,'oak_stairs[facing=east]') set(1,7,0,'oak_sign[rotation=0]') end";
    let straight = exec(&format!("at(0,0,0,{{rotate=90}},{part})")).unwrap();
    for deg in [17, 30, 45, 61, 200] {
        let o = exec(&format!("at(50,10,50,{{rotate={deg}}},{part})")).unwrap();
        let (a, b) = (o.world.count() as f32, straight.world.count() as f32);
        assert!((a / b - 1.0).abs() < 0.06, "{deg}: {a} blocks instead of {b}");
        for y in 10..=16 {
            for (x, z) in (-3..=3).flat_map(|x| (-3..=3).map(move |z| (x, z))) {
                assert_ne!(at(&o, 50 + x, y, 50 + z), "air");
            }
        }
        let names: Vec<String> = aib_core::world::iter_box(IVec3::new(40, 10, 40), IVec3::new(60, 20, 60)).map(|p| at(&o, p.x, p.y, p.z)).collect();
        assert!(names.iter().any(|n| n == "coal_block"), "{deg} lost its eye");
    }
    // Exactly like the plain turn when the angle is all but the same.
    let near = exec(&format!("at(0,0,0,{{rotate=90.001}},{part})")).unwrap();
    assert_eq!((at(&near, 0, 3, 4), at(&near, 0, 7, 0)), (at(&straight, 0, 3, 4), at(&straight, 0, 7, 0)));
    assert!(exec("at(0,0,0,{rotate=30},function() cushion(0,0,0,'red') end)").err().unwrap().contains("entities"));
}

#[test]
fn replace_says_what_its_name_missed() {
    need_data!();
    let set = "set(0,0,0,'red_wool') set(1,0,0,'red_wool_stairs') set(2,0,0,'red_wool_slab') set(3,0,0,'red_wool_slab')";
    let o = exec(&format!("{set} replace(0,0,0,9,9,9,'red_wool','air')")).unwrap();
    assert!(o.notes[0].contains("2 red_wool_slab and 1 red_wool_stairs"), "{:?}", o.notes);
    let o = exec(&format!("{set} replace(0,0,0,9,9,9,'red_wool*','air')")).unwrap();
    assert!(o.notes.is_empty() && o.world.count() == 0);
}

#[test]
fn trees_leave_builds_alone() {
    need_data!();
    let o = exec("fill(-9,0,-9,9,0,9,'sand') fill(-9,4,-9,9,4,9,'stone_bricks') tree{x=0,y=1,z=0,kind='palm',seed=4}").unwrap();
    assert!((-9..=9).all(|x| (-9..=9).all(|z| at(&o, x, 4, z) == "stone_bricks")));
    assert!(o.output.contains("ran into stone_bricks"), "{}", o.output);
    assert_eq!(exec("fill(-9,0,-9,9,0,9,'grass_block') tree{x=0,y=1,z=0} tree{x=40,y=1,z=0,kind='palm'}").unwrap().output, "");
    assert!(exec("tree{x=0,y=0,z=0,kind='palm',lean=5}").err().unwrap().contains("0 to 0.8"));
}

#[test]
fn small_canopies_have_no_holes() {
    need_data!();
    for (w, d) in [(4, 3), (4, 4), (5, 4), (7, 5), (12, 9)] {
        let o = exec(&format!("canopy{{x1=0,x2={w},z1=0,z2={d},y=0,post=false}}")).unwrap();
        for (x, z) in (0..=w).flat_map(|x| (0..=d).map(move |z| (x, z))) {
            assert!((-2..9).any(|y| at(&o, x, y, z) != "air"), "{w}x{d} has a hole at {x}, {z}");
        }
        assert_no_gaps(&o, (0, 0), (w, d));
    }
}

#[test]
fn objects_say_what_they_cut_into() {
    need_data!();
    let pool = "place(shape.cylinder(0,0,0,9,1):subtract(shape.cylinder(0,0,0,7,1)),'smooth_quartz_slab')";
    let duck = ("duck", "function(x, y, z) fill(x, y, z, x+3, y+1, z+2, 'yellow_concrete') fill(x, y+2, z, x+1, y+3, z+2, 'yellow_concrete') end");
    let same = with(&World::default(), &[duck], &[], &format!("{pool} duck(5,0,-1) duck(-3,0,-1)")).unwrap();
    assert!(!same.cuts.is_empty() && same.cuts.iter().all(|c| c.at.x >= 7), "{:?}", same.cuts);
    let before = exec(pool).unwrap();
    let later = with(&before.world, &[], &[], "fill(3,0,-1,8,1,1,'yellow_concrete')").unwrap();
    assert!(!later.cuts.is_empty());
    // A window with a sill, weathering, and a house on open ground are all meant.
    let wall = exec("fill(-9,0,-9,9,0,9,'grass_block') walls(-5,1,-5,5,5,5,'stone_bricks')").unwrap();
    for ok in ["fill(-1,2,5,1,3,5,'glass_pane') fill(-1,1,6,1,1,6,'spruce_slab')", "replace(-5,1,-5,5,5,5,'stone_bricks','3 stone_bricks, 1 cracked_stone_bricks')", "at(7,0,7,function() fill(0,0,0,2,3,2,'oak_planks') end)"] {
        assert_eq!(with(&wall.world, &[], &[], ok).unwrap().cuts, [], "{ok}");
    }
}

#[test]
fn biomes_bands_and_snow() {
    need_data!();
    let reg = REG.as_ref().unwrap();
    let o = exec(
        "biome('savanna') biome('swamp', {x1=0,z1=0,x2=7,z2=7})\n\
         at(20,0,0,90,function() biome('desert', {x1=0,z1=0,x2=7,z2=3}) end)\n\
         fill(0,0,0,9,11,9,bands{{2,'stone'},{1,'white_terracotta'}, wander=0})\n\
         local l=terrain{x1=30,z1=0,x2=60,z2=30,y=5} l:raise{x=45,z=15,r=14,height=5} l:build{snow=true}",
    )
    .unwrap();
    assert_eq!((o.world.biome_at(5, 5), o.world.biome_at(-9, 40)), ("swamp", "savanna"));
    assert!((10..30).any(|x| (-10..10).any(|z| o.world.biome_at(x, z) == "desert")));
    assert_eq!([0, 1, 2, 3, 5].map(|y| at(&o, 4, y, 4)), ["stone", "stone", "white_terracotta", "stone", "white_terracotta"]);
    let snow: std::collections::HashSet<String> = (30..60).flat_map(|x| (5..12).map(move |y| (x, y))).map(|(x, y)| at(&o, x, y, 15)).filter(|s| s.starts_with("snow")).collect();
    assert!(snow.len() > 3, "{snow:?}");
    assert!(exec("biome('savana')").err().unwrap().contains("savanna"));

    // Through a file and back, and into a release without them.
    let write = |v| aib_build::export::write(reg, &o.world, "b", aib_build::export::Format::Schem, IVec3::ZERO, v).unwrap();
    let back = aib_build::import::read(reg, &write(None).bytes).unwrap();
    let lo = o.world.bounds().unwrap().0;
    assert_eq!((back.world.biome_at(4 - lo.x, 4 - lo.z), back.world.biome_at(20 - lo.x, 20 - lo.z)), ("swamp", "savanna"));
    write(Some("1.13"));

    let dir = std::env::temp_dir().join(format!("aib-biome-{}", std::process::id()));
    let mut p = Project::new(&dir, "b").unwrap();
    p.world = o.world.clone();
    p.save(reg).unwrap();
    let q = Project::open(reg, &dir, "b").unwrap();
    assert!((-30..70).all(|x| (-30..40).all(|z| q.world.biome_at(x, z) == o.world.biome_at(x, z))));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Blocks that stick out alone from a surface, or gaps one block wide in it.
fn rough(w: &World) -> usize {
    let cells: Vec<IVec3> = w.sections().flat_map(|(k, s)| (0..4096).filter(|i| s.get(*i) != aib_core::StateId::AIR).map(move |i| k * 16 + aib_core::world::local_pos(i))).collect();
    let solid = |p: IVec3| w.get(p) != aib_core::StateId::AIR;
    let sides = [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z];
    cells.iter().flat_map(|p| sides.map(|d| *p + d)).filter(|q| !solid(*q) && [(IVec3::X), (IVec3::Z)].iter().any(|d| solid(*q + *d) && solid(*q - *d))).count()
}

#[test]
fn turned_shapes_stay_smooth_and_tidy_cleans() {
    need_data!();
    let ball = |deg: i32| exec(&format!("at(0,0,0,{{rotate={deg}}},function() place(shape.ellipsoid(0,0,0,9,7,13),'yellow_concrete') end)")).unwrap().world;
    let (straight, turned) = (rough(&ball(0)), rough(&ball(35)));
    assert!(turned <= straight + 4, "{turned} rough spots after turning, {straight} before");
    let dug = "fill(0,0,0,12,8,8,'stone') fill(5,0,8,5,8,8,'air')";
    assert!(rough(&exec(dug).unwrap().world) > 0);
    assert_eq!(rough(&exec(&format!("{dug} tidy{{x1=0,y1=0,z1=0,x2=12,y2=8,z2=9}}")).unwrap().world), 0);
}

#[test]
fn supports_meet_what_they_hold_and_ground_blends() {
    need_data!();
    let o = exec("fill(-5,0,-5,20,0,5,'stone') place(shape.curve({{-4,6,0},{8,12,0},{19,5,0}},1.5),'yellow_concrete') for x=0,16,4 do support{x=x,z=0,block='white_concrete'} end").unwrap().world;
    for x in (0..=16).step_by(4) {
        let first = (1..30).find(|y| o.get(IVec3::new(x, *y, 0)) == aib_core::StateId::AIR);
        let (reg, top) = (REG.as_ref().unwrap(), first.unwrap());
        assert_eq!(reg.block(o.get(IVec3::new(x, 1, 0))).short(), "white_concrete");
        assert_eq!(reg.block(o.get(IVec3::new(x, top - 1, 0))).short(), "yellow_concrete", "gap at {x}, {top}");
    }
    let hill = "local l=terrain{x1=-40,z1=-40,x2=40,z2=40,y=10} l:raise{x=0,z=0,r=30,height=12} l:build{top=function(x,z) return x>0 and 'sand' or 'grass_block' end}";
    let site = "piece('fort') fill(-8,11,-8,8,40,8,'air') fill(-8,10,-8,8,10,8,'cut_sandstone') walls(-8,11,-8,8,15,8,'cut_sandstone')";
    let cut = exec(&format!("{hill} {site}")).unwrap().world;
    let done = exec(&format!("{hill} {site} blend{{piece='fort',y=10}}")).unwrap().world;
    let top = |w: &World, x: i32| (0..40).rev().find(|y| w.get(IVec3::new(x, *y, 0)) != aib_core::StateId::AIR).unwrap();
    assert!(top(&cut, 9) >= 17, "{}", top(&cut, 9));
    assert!((9..=11).contains(&top(&done, 9)) && (9..=12).contains(&top(&done, -9)), "{} {}", top(&done, 9), top(&done, -9));
    let reg = REG.as_ref().unwrap();
    assert_eq!((reg.block(done.get(IVec3::new(12, top(&done, 12), 0))).short(), reg.block(done.get(IVec3::new(-12, top(&done, -12), 0))).short()), ("sand", "grass_block"));
}

/// Rock meeting rock is a foundation or a mountain, while a statue through a wall is a slip.
/// Rivers can be routes, and a hidden function or a bad argument is named in the error.
#[test]
fn caves_parts_and_clear_errors() {
    let reg = REG.as_ref().unwrap();
    let kit = Setup { kit: KIT.into(), ..Default::default() };
    let go = |w: &World, code: &str| run(reg, w, &kit, code, true, Duration::from_secs(20));
    let hill = go(&World::default(), "fill(-40,0,-40,40,60,40,'stone')").unwrap().world;
    let o = go(&hill, "local low,high=cavern{x=0,z=0,rx=30,rz=26,y=12,height=30} print(low(0,0), high(0,0), low(60,0)) light_cave{x1=-30,z1=-30,x2=30,z2=30,y1=1,y2=58} print(ground(0,0))").unwrap();
    assert!(o.output.contains("nil"), "{}", o.output);
    assert!(o.world.sections().any(|(_, s)| (0..4096).any(|i| reg.block(s.get(i)).short() == "light")));
    assert_eq!(reg.block(o.world.get(IVec3::new(0, 58, 0))).short(), "stone");
    assert!(go(&World::default(), "column{x=0,y=0,z=0,height=12} column{x=9,y=0,z=0,height=12,r=2.5,broken=true} chain{from={0,20,9},to={30,20,9}}").unwrap().placed > 200);
    let lava = go(&World::default(), "fill(0,0,0,20,12,20,'smooth_basalt')").unwrap().world;
    assert!(go(&lava, "place(shape.sphere(10,12,10,4),'deepslate')").unwrap().cuts.is_empty());
    let fail = |code: &str| format!("{:#}", go(&World::default(), code).err().unwrap());
    let e = fail("local rock = 'stone'\nrock{x=0,y=0,z=0,r=3}");
    assert!(e.contains("hide the built-in functions") && e.contains("That line: rock{"), "{e}");
    let e = fail("local a = 1\nset(0,0,0,'stone','')");
    assert!(e.contains("That line: set(0,0,0") && !e.contains("hide the built-in"), "{e}");
}

/// A condition that flattens a rectangle of sculpted land is told about; the outer edge is not.
#[test]
fn sheer_cuts_in_land_are_reported() {
    let run = |ease: &str| exec(&format!("local l=terrain{{x1=0,z1=0,x2=90,z2=60,y=10}} l:each(function(x,z,y) {ease} end) l:build{{}}")).unwrap().notes.join("\n");
    assert!(run("return x>45 and y+9 or y").contains("straight bank"));
    assert!(!run("return y+math.clamp((x-30)/30,0,1)*9").contains("straight bank"));
}

/// Supports go down through water to a bed that is deeper in the middle.
#[test]
fn supports_reach_the_bed_of_a_river() {
    let o = exec("for x=0,12 do local bed=-math.min(x,12-x) fill(x,-8,0,x,bed,0,'sand') if bed<0 then fill(x,bed+1,0,x,0,0,'water') end end fill(0,4,0,12,4,0,'spruce_planks') for x=2,10,4 do support{x=x,z=0,block='dark_oak_log'} end").unwrap().world;
    for (x, bed) in [(2, -2), (6, -6), (10, -2)] {
        let at = |y| REG.as_ref().unwrap().block(o.get(IVec3::new(x, y, 0))).short().to_string();
        assert_eq!((at(bed), at(bed + 1), at(0), at(3), at(4)), ("sand".into(), "dark_oak_log".into(), "dark_oak_log".into(), "dark_oak_log".into(), "spruce_planks".into()));
    }
}

/// A shallow moat that runs into a deep river slopes down to its bed, and a pit where they meet is filled.
#[test]
fn beds_of_different_depth_are_joined() {
    let run = |o: &str| exec(&format!("local l=terrain{{x1=0,z1=0,x2=60,z2=40,y=20}} l:each(function(x,z) if z>=20 and x>=30 and x<=31 and z==28 then return 5 elseif z>=20 then return 10 elseif x>20 and x<40 then return 14 else return 20 end end) l:water{{y=18}} l:build{{{o}}}")).unwrap().world;
    let tops = |w: &World, x: i32| -> Vec<i32> { (2..36).map(|z| (0..20).rev().find(|y| !["air", "water"].contains(&REG.as_ref().unwrap().block(w.get(IVec3::new(x, *y, z))).short())).unwrap()).collect() };
    let w = run("");
    let t = tops(&w, 30);
    assert_eq!((t[0], t[33]), (14, 10));
    assert!(t.windows(2).all(|p| (0..=1).contains(&(p[0] - p[1]))), "{t:?}");
    // The land beside the moat keeps its height.
    assert_eq!(tops(&w, 5)[..18], [20; 18].map(|_| 19));
    assert!(tops(&run("bed_steps=true"), 30).windows(2).any(|p| p[0] - p[1] == 4));
}

/// Bulging cliffs over jagged heights stay solid: no floating rock, thin ledges or low slots.
#[test]
fn cliffs_have_no_thin_ledges() {
    need_data!();
    let o = exec("local l=terrain{x1=0,z1=0,x2=60,z2=40,y=2} l:each(function(x,z,y) if z < 18+perlin(x/4,z/4,0,5)*9 then return 28 end return y end) l:build{overhang=3,plants='1 poppy',density=0}").unwrap().world;
    let solid = |x: i32, y: i32, z: i32| REG.as_ref().unwrap().info(o.get(IVec3::new(x, y, z))).full_cube;
    let mut bulges = 0;
    for x in 0..=60 {
        for z in 0..=40 {
            let runs: Vec<(bool, usize)> = (3..=27).map(|y| solid(x, y, z)).fold(vec![], |mut r: Vec<(bool, usize)>, s| { match r.last_mut() { Some(l) if l.0 == s => l.1 += 1, _ => r.push((s, 1)) } r });
            bulges += runs.len().saturating_sub(2);
            for (s, n) in runs.iter().skip(1).take(runs.len().saturating_sub(2)) {
                assert!(*n >= 3, "{} {n} high at {x}, {z}", if *s { "ledge" } else { "slot" });
            }
        }
    }
    assert!(bulges > 0, "the cliff should still bulge");
}

#[test]
fn small_plants_are_replaceable_and_posts_take_a_top() {
    need_data!();
    let o = exec("fill(0,0,0,9,0,0,'grass_block') set(1,1,0,'oxeye_daisy') set(2,1,0,'short_grass') set(3,1,0,'stone') set(4,1,0,'carrots') fill(0,1,0,9,1,0,'oak_planks',{only='replaceable'}) support{x=0,z=0,y=2,top=5}").unwrap();
    assert_eq!([1, 2, 3, 4].map(|x| at(&o, x, 1, 0).split('[').next().unwrap().to_string()), ["oak_planks", "oak_planks", "stone", "carrots"]);
    assert!(at(&o, 0, 5, 0).starts_with("oak_fence") && at(&o, 0, 6, 0) == "air");
    let e = exec("fill(0,0,0,9,0,0,'stone') fill(0,12,0,9,12,0,'stone') support{x=3,z=0,y=12}").err().unwrap();
    assert!(e.contains("already stone"), "{e}");
}

#[test]
fn pieces_move_and_clear_with_everything_in_them() {
    need_data!();
    let base = "fill(0,0,0,20,0,9,'stone') piece('shop',function() fill(2,1,2,5,4,2,'oak_planks') set(3,1,3,'chest[facing=south]') painting(4,2,3,'south','kebab') end) ";
    let o = exec(&format!("{base} print(move_piece('shop',8,1,0))")).unwrap();
    assert_eq!(o.output.trim(), "17");
    assert_eq!((at(&o, 2, 1, 2), at(&o, 10, 2, 2)), ("air".into(), "oak_planks".into()));
    assert!(at(&o, 11, 2, 3).starts_with("chest"));
    let e: Vec<_> = o.world.entities().collect();
    assert_eq!((e.len(), e[0].cell(), o.world.piece_at(IVec3::new(10, 2, 2))), (1, IVec3::new(12, 3, 3), "shop"));
    let o = exec(&format!("{base} clear_piece('shop')")).unwrap();
    assert_eq!((o.world.count(), o.world.entities().count()), (210, 0));
    assert!(exec("move_piece('nothing',1,0,0)").err().unwrap().contains("no piece"));
}

#[test]
fn scattered_things_keep_off_what_the_map_reserves() {
    need_data!();
    let kit = format!("{KIT}\nmap={{road={{kind='path',points={{{{0,20}},{{40,20}}}},width=7}},park={{kind='zone',area={{0,0,40,40}}}}}}");
    let code = "fill(0,0,0,40,0,40,'grass_block') local n=0 for _,p in scatter{x1=0,x2=40,z1=0,z2=40,count=80,gap=2,clump=0} do n+=1 assert(math.abs(p.z-20)>3.5,'on the path') end assert(n>40,'only '..n) local y,b=highest(3,3) assert(y==0 and b=='grass_block',b)";
    run(REG.as_ref().unwrap(), &World::default(), &Setup { kit, ..Setup::default() }, code, true, Duration::from_secs(5)).unwrap();
}

#[test]
fn worn_ground_and_holes_take_water_in() {
    need_data!();
    // Cliffs around a sea, bulging enough to wear away ground below its level.
    let land = "local t=terrain{x1=-40,z1=-40,x2=40,z2=40,y=8} t:raise{x=0,z=0,r=22,height=22,fade=5,rough=5} t:noise{height=6,scale=9} t:water{y=20} t:build{overhang=2.5}";
    let o = exec(land).unwrap();
    let keys: Vec<IVec3> = o.world.sections().map(|(k, _)| k).collect();
    let holes = aib_build::pockets::find(REG.as_ref().unwrap(), &o.world, &keys);
    assert!(holes.is_empty(), "{} holes, first {:?}", holes.len(), holes[0]);
    // A pit in a sea is a hole. A boat, a dry basin beside it and a waterfall in a cave are not.
    let sea = "fill(0,0,0,40,4,20,'stone') fill(1,1,1,39,4,19,'water') ";
    let count = |code: &str| { let o = exec(&format!("{sea}{code} print(settle_water())")).unwrap(); o.output.trim().parse::<i32>().unwrap() };
    assert_eq!(count("fill(5,2,5,7,4,7,'air') set(6,2,6,'short_grass')"), 27);
    assert_eq!(count("fill(5,3,5,12,4,9,'oak_planks') fill(6,4,6,11,4,8,'air')"), 0);
    assert_eq!(count("fill(50,0,0,70,8,20,'stone') fill(51,1,1,69,7,19,'air') fill(60,1,1,60,7,1,'water')"), 0);
}

#[test]
fn the_ground_closes_up_against_what_stands_on_it() {
    need_data!();
    // A bank of earth, 3 tall, that begins at x=10.
    let bank = "piece('land',function() fill(0,0,0,30,4,20,'stone') fill(10,5,0,30,7,20,'dirt') end) ";
    let run = |code: &str| exec(&format!("{bank}{code} print(settle_ground())")).unwrap();
    let count = |o: &aib_build::script::Outcome| o.output.trim().parse::<i32>().unwrap();
    // A house one block off the bank, and the same with a window looking onto it.
    let house = "piece('house',function() fill(3,5,4,8,10,14,'oak_planks') fill(4,5,5,7,9,13,'air') ";
    let o = run(&format!("{house} end)"));
    assert_eq!((count(&o), at(&o, 9, 7, 9)), (33, "dirt".into()));
    let o = run(&format!("{house} set(8,6,9,'glass') end)"));
    assert_eq!((at(&o, 9, 6, 9), at(&o, 9, 5, 9), at(&o, 9, 7, 6)), ("air".into(), "dirt".into(), "dirt".into()));
    // Wide enough to walk through, or standing free of the bank.
    assert_eq!(count(&run("piece('house',function() fill(0,5,4,6,10,14,'oak_planks') end)")), 0);
    // A lane that runs on level where the ground drops by 2, and a bridge over a deeper dip.
    let lane = |drop: i32| run(&format!("piece('dip',function() fill(3,{},0,6,4,20,'air') end) piece('lane',function() fill(0,5,8,9,5,11,'cobblestone') end)", 5 - drop));
    assert_eq!(count(&lane(1)), 16);
    assert_eq!(count(&lane(4)), 0);
    // Half steps on top do not hide what is missing below.
    let o = run("piece('dip',function() fill(3,4,0,6,4,20,'air') end) piece('lane',function() fill(0,5,8,9,5,11,'andesite') fill(0,6,8,9,6,11,'andesite_slab') end)");
    assert_eq!(count(&o), 16);
}

#[test]
fn sails_have_no_gaps_and_hulls_stay_dry() {
    need_data!();
    for (dx, dz) in [(16, 0), (14, 8), (11, 11), (0, 16)] {
        let o = exec(&format!("sail{{corners={{{{0,20,0}},{{{dx},20,{dz}}},{{{dx},4,{dz}}},{{0,4,0}}}},wind={{1,-1}}}}")).unwrap();
        let (lo, hi) = o.world.bounds().unwrap();
        let cells: std::collections::HashSet<IVec3> = aib_core::world::iter_box(lo, hi).filter(|p| at(&o, p.x, p.y, p.z) != "air").collect();
        let mut next = vec![*cells.iter().next().unwrap()];
        let mut seen: std::collections::HashSet<IVec3> = next.iter().copied().collect();
        while let Some(p) = next.pop() {
            // Blocks that share an edge let no light through.
            for d in aib_core::world::iter_box(IVec3::NEG_ONE, IVec3::ONE).filter(|d| d.abs().element_sum() < 3) {
                if cells.contains(&(p + d)) && seen.insert(p + d) {
                    next.push(p + d);
                }
            }
        }
        assert_eq!(seen.len(), cells.len(), "torn at {dx}, {dz}");
    }
    for (length, heading) in [(6, 0), (9, 45), (13, 90), (24, 200), (52, 30)] {
        let o = exec(&format!("fill(-40,-9,-40,40,0,40,'water') local s=hull{{x=0,y=0,z=0,length={length},heading={heading}}} print(s.at(0,0,1))")).unwrap();
        for p in aib_core::world::iter_box(IVec3::new(-40, -9, -40), IVec3::new(40, 0, 40)) {
            if at(&o, p.x, p.y, p.z) == "air" {
                for d in [IVec3::X, IVec3::NEG_X, IVec3::NEG_Y, IVec3::Z, IVec3::NEG_Z] {
                    let q = p + d;
                    assert!(!at(&o, q.x, q.y, q.z).starts_with("water"), "{length} long at {heading} leaks at {p}");
                }
            }
        }
    }
    // Raised decks reach from side to side, however low the sides would be there.
    for heading in [0, 45, 350] {
        let o = exec(&format!("hull{{x=0,y=0,z=0,length=46,heading={heading},width=13,side=5,draft=4,bow=4,stern=6,decks={{{{-1,-0.72,6}},{{-0.72,-0.4,3}},{{0.68,1,3}}}}}}")).unwrap();
        for (x, z) in (-30..=30).flat_map(|x| (-30..=30).map(move |z| (x, z))) {
            if let Some(top) = (-9..20).rev().find(|y| at(&o, x, *y, z) != "air") {
                let open = (-9..top).any(|y| at(&o, x, y, z) != "air") || top >= 3;
                assert!(open && top >= 2, "heading {heading}: only {top} high at {x}, {z}");
            }
        }
    }
    // Masts stay whole behind their sails, and the crew can walk below them, on raised decks too.
    for (heading, brace, wind) in [(0, 0, "{0,-1}"), (45, 25, "{1,0.3}"), (350, 30, "{0.9,-0.42}"), (90, -20, "{-1,0}")] {
        let o = exec(&format!("local s=hull{{x=0,y=0,z=0,length=46,heading={heading},width=13,side=5,draft=4,decks={{{{-1,-0.4,3}}}}}} for _,f in {{-14,0,13}} do mast{{ship=s,forward=f,height=30,thick=3,yards={{{{22,6}},{{13,8}}}},brace={brace},wind={wind}}} local x,_,z=s.at(f,0,0) print(x,s.floor(f),z) end")).unwrap();
        for line in o.output.lines() {
            let v: Vec<i32> = line.split_whitespace().map(|n| n.parse().unwrap()).collect();
            let (x, y, z) = (v[0], v[1], v[2]);
            assert!((y - 2..=y + 30).all(|h| at(&o, x, h, z).starts_with("stripped_spruce_wood")), "broken mast at {line}, heading {heading}");
            for p in aib_core::world::iter_box(IVec3::new(x - 5, y + 1, z - 5), IVec3::new(x + 5, y + 3, z + 5)) {
                assert!(!at(&o, p.x, p.y, p.z).ends_with("_wool"), "cloth in the way at {p}, heading {heading}");
            }
        }
        let wool = o.world.bounds().map(|(a, b)| aib_core::world::iter_box(a, b).filter(|p| at(&o, p.x, p.y, p.z) == "white_wool").count()).unwrap();
        assert!(wool > 600, "only {wool} cloth");
    }
    assert!(exec("mast{x=0,y=0,z=0,yards={{4,5}}}").err().unwrap().to_string().contains("no room for a sail"));
    assert!(exec("sail{corners={{0,9,0},{0,0,0}},wind={1,0}}").err().unwrap().to_string().contains("3 or 4 corners"));
}

/// Large models, plans and functions are longer than one string in the file can be.
#[test]
fn long_texts_survive_saving() {
    let Some(reg) = REG.clone() else { return };
    let dir = std::env::temp_dir().join(format!("aib-long-{}", std::process::id()));
    let mut p = aib_build::Project::new(&dir, "long").unwrap();
    for (name, n) in [("short", 5), ("edge", 9_999), ("long", 65_536), ("longer", 200_001)] {
        p.functions.insert(name.into(), "-- \u{e9}\u{1f600}x\"".chars().cycle().take(n).collect());
    }
    p.intended = (0..4000).map(|i| aib_build::project::Intended { what: "a lantern touching nothing".into(), at: [i, 0, 0], why: "meant".into() }).collect();
    p.world.set(aib_core::IVec3::ZERO, reg.parse_state("stone").unwrap());
    p.save(&reg).unwrap();
    let q = aib_build::Project::open(&reg, &dir, "long").unwrap();
    assert!(q.functions == p.functions && q.intended == p.intended);
    assert_eq!(reg.format_state(q.world.get(aib_core::IVec3::ZERO)), "minecraft:stone");
    // Text no string can hold is refused, and the good file stays.
    p.locks.insert("x".repeat(70_000), 1);
    assert!(p.save(&reg).is_err());
    assert!(aib_build::Project::open(&reg, &dir, "long").is_ok());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Slips agents often make get a clear answer, or simply work.
#[test]
fn scripts_forgive_common_slips() {
    need_data!();
    let said = |code: &str| exec(code).unwrap().output.trim().to_string();
    let fails = |code: &str| format!("{:#}", exec(code).err().unwrap());
    assert!(fails("print(rand(1,5))").contains("math.random"));
    assert_eq!(said("print(clear_piece('nothing yet'))"), "0");
    assert_eq!(said("set(0,0,0,'sunflower[half=lower]') print(get(0,0,0,true))"), "minecraft:sunflower[half=lower]");
    // Allowed names with some taken away, and the leading form that turns the whole list around.
    let ground = "fill(0,0,0,9,0,9,'stone') fill(0,1,0,1,1,1,'poppy') fill(2,1,0,3,1,1,'short_grass') ";
    assert_eq!(said(&format!("{ground} print(fill(0,0,0,9,1,1,'dirt',{{only='solid, replaceable, !poppy'}}))")), "36");
    assert_eq!(said(&format!("{ground} print(fill(0,0,0,9,1,1,'dirt',{{only='!stone, poppy'}}))")), "16");
    // Materials take the same mixes as blocks do.
    assert!(exec("spire{x=0,y=0,z=0,r=4,block='60% stone_bricks, 40% cobblestone'}").unwrap().world.count() > 100);
    assert!(exec("hull{x=0,y=5,z=0,length=20,transom=true}").is_ok());
    assert!(fails("rock{x=0,y=0,z=0,r=true}").contains("is a number"));
}

/// As in the game, a small block standing on a run of walls raises the post under it.
#[test]
fn walls_reach_up_to_what_stands_on_them() {
    need_data!();
    let o = exec("fill(0,0,0,0,0,8,'stone') fill(0,1,0,0,1,8,'cobblestone_wall') set(0,2,2,'lantern') set(0,2,4,'flower_pot') set(0,2,6,'oak_trapdoor[half=top]') set(0,4,1,'stone') set(0,3,1,'lantern[hanging=true]')").unwrap();
    let up = |z: i32| at(&o, 0, 1, z).contains("up=false");
    assert!(!up(2) && !up(4), "a post is missing");
    assert!(up(3) && up(6), "a post is in the way");
}
