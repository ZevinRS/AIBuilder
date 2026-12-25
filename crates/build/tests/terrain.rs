//! Sculpted land against the real block list. Skipped when setup has not been run.
use aib_build::{Setup, run};
use aib_core::{IVec3, Registry, World};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

static REG: LazyLock<Option<Arc<Registry>>> = LazyLock::new(|| {
    let f = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("AIBuilder/26.4.1/blocks.json");
    f.exists().then(|| Arc::new(Registry::load(&f).unwrap()))
});

fn go(world: &World, code: &str) -> Option<aib_build::Outcome> {
    let reg = REG.as_ref()?;
    Some(run(reg, world, &Setup { kit: include_str!("../../../prompts/kit.luau").into(), ..Setup::default() }, code, true, Duration::from_secs(20)).unwrap())
}
fn at(w: &World, x: i32, y: i32, z: i32) -> String {
    REG.as_ref().unwrap().format_short(w.get(IVec3::new(x, y, z)))
}

#[test]
fn new_land_has_layers_and_a_flat_top() {
    let Some(o) = go(&World::default(), "local l=terrain{x1=0,z1=0,x2=20,z2=20,y=10} l:build{}") else { return };
    assert_eq!(at(&o.world, 10, 10, 10), "grass_block[snowy=false]".split('[').next().unwrap());
    assert_eq!(at(&o.world, 10, 11, 10), "air");
    assert_eq!(at(&o.world, 10, 4, 10), "stone");
}

#[test]
fn editing_ground_leaves_buildings_and_what_they_stand_on() {
    let Some(o) = go(&World::default(), "terrain{x1=0,z1=0,x2=40,z2=40,y=10}:build{} fill(15,11,15,20,15,20,'stone_bricks')") else { return };
    let o = go(&o.world, "local l=terrain{x1=0,z1=0,x2=40,z2=40} l:raise{height=8} l:build{} print(l:height(2,2))").unwrap();
    assert_eq!(o.output.trim(), "18");
    assert_eq!(at(&o.world, 17, 13, 17), "stone_bricks");
    assert_eq!(at(&o.world, 17, 10, 17), "grass_block");
    assert_eq!(at(&o.world, 5, 18, 5), "grass_block");
    // Lowering clears the old ground away.
    let o = go(&o.world, "local l=terrain{x1=0,z1=0,x2=12,z2=40} l:raise{height=-10} l:build{}").unwrap();
    assert_eq!((at(&o.world, 5, 18, 5), at(&o.world, 5, 8, 5)), ("air".into(), "grass_block".into()));
}

#[test]
fn rivers_never_climb_and_hold_their_water() {
    let Some(o) = go(&World::default(), "local l=terrain{x1=0,z1=0,x2=80,z2=40,y=30} l:noise{height=5,scale=20} l:river{points={{0,20},{40,24},{80,18}},width=7} l:build{}") else { return };
    let reg = REG.as_ref().unwrap();
    let water = reg.parse_state("water").unwrap();
    let top = |x: i32, z: i32| (0..60).rev().find(|y| o.world.get(IVec3::new(x, *y, z)) == water);
    let line: Vec<i32> = (2..79).filter_map(|x| (0..=40).filter_map(|z| top(x, z)).max()).collect();
    assert!(line.len() > 70, "{line:?}");
    assert!(line.last() <= line.first(), "{line:?}");
    // Every water block has something beside and below it, unless the river falls there.
    let mut leaks = 0;
    for p in aib_core::world::iter_box(IVec3::new(2, 0, 2), IVec3::new(78, 60, 38)).filter(|p| o.world.get(*p) == water) {
        for d in [IVec3::NEG_Y, IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z] {
            leaks += usize::from(reg.info(o.world.get(p + d)).air);
        }
    }
    assert!(leaks < 40, "{leaks} open sides");
}

#[test]
fn islands_hang_clear_and_turn_with_at() {
    let code = "at(100,0,0,{rotate=90},function() local l=terrain{x1=-30,z1=-30,x2=30,z2=30,y=40} l:island{x=0,z=10,r=15,depth=12} l:build{} end)";
    let Some(o) = go(&World::default(), code) else { return };
    let (lo, hi) = o.world.bounds().unwrap();
    assert!(lo.y > 15 && hi.y <= 41, "{lo} {hi}");
    // A quarter turn clockwise takes +z to -x.
    assert_eq!(at(&o.world, 90, 40, 0), "grass_block");
    assert_eq!(at(&o.world, 120, 40, 0), "air");
}

#[test]
fn erosion_keeps_the_land_whole_and_free_of_needles() {
    let Some(o) = go(&World::default(), "local l=terrain{x1=0,z1=0,x2=120,z2=120,y=20} l:noise{height=50,scale=60,ridged=true} l:erode() local worst=0 for x=1,119 do for z=1,119 do local h=l:height(x,z) local n=math.min(h-l:height(x+1,z),h-l:height(x-1,z),h-l:height(x,z+1),h-l:height(x,z-1)) worst=math.max(worst,n) end end print(worst)") else { return };
    assert!(o.output.trim().parse::<f64>().unwrap() <= 3.0, "{}", o.output);
}

#[test]
fn scenery_helpers_work_and_leave_builds_alone() {
    let Some(o) = go(&World::default(), "terrain{x1=0,z1=0,x2=60,z2=60,y=10}:build{plants='short_grass',density=0.9} fill(28,11,28,32,13,32,'oak_planks') rock{x=30,y=11,z=30,r=5} arch{from={5,11,5},to={25,11,5},height=9} cave{points={{50,8,40},{50,6,50}},r=2} local s=scatter{x1=0,x2=60,z1=0,z2=60,count=20,gap=6} print(#s)") else { return };
    assert_eq!(at(&o.world, 30, 12, 30), "oak_planks");
    assert_eq!(at(&o.world, 50, 7, 45), "air");
    assert!(o.output.trim().parse::<i32>().unwrap() >= 15);
    // No grass is left standing on the rock.
    let reg = REG.as_ref().unwrap();
    let bad = aib_core::world::iter_box(IVec3::new(0, 9, 0), IVec3::new(60, 30, 60)).filter(|p| reg.block(o.world.get(*p)).short() == "short_grass" && reg.block(o.world.get(*p - IVec3::Y)).short() != "grass_block").count();
    assert_eq!(bad, 0);
}
