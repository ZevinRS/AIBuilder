//! Runs scripts against the real block list. Skipped when setup has not been run.
use aib_build::{Project, run};
use aib_core::{IVec3, Registry, World, transform::Turn};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

static REG: LazyLock<Option<Arc<Registry>>> = LazyLock::new(|| {
    let f = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("AIBuilder/26.2/blocks.json");
    f.exists().then(|| Arc::new(Registry::load(&f).unwrap()))
});

fn exec(code: &str) -> Result<aib_build::Outcome, String> {
    run(REG.as_ref().unwrap(), &World::default(), &Default::default(), code, true, Duration::from_secs(5)).map_err(|e| e.to_string())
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
