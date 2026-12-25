//! Bakes every block state in the real game. Skipped when setup has not been run.
use aib_assets::{Assets, setup};
use aib_core::StateId;

#[test]
fn every_state_bakes() {
    if setup::Paths::new(setup::DEFAULT_VERSION).and_then(|p| p.check()).is_err() {
        eprintln!("skipped: run `aibuilder setup` first");
        return;
    }
    let t = std::time::Instant::now();
    let a = Assets::load(setup::DEFAULT_VERSION).unwrap();
    eprintln!("loaded in {:?}, {} atlas pages", t.elapsed(), a.atlas.pages.len());
    assert!(a.models.errors.is_empty(), "{:#?}", a.models.errors);
    let mut empty = std::collections::BTreeSet::new();
    for i in 0..a.registry.states.len() as u16 {
        let s = StateId(i);
        let info = a.registry.info(s);
        let quads = a.models.get(s).iter().flatten().flat_map(|(_, m)| &m.quads).count();
        if quads == 0 && !info.invisible && info.special.is_none() && info.fluid.is_none() {
            empty.insert(a.registry.block(s).short().to_string());
        }
        for (_, m) in a.models.get(s).iter().flatten() {
            for q in &m.quads {
                assert!(q.pos.iter().all(|p| p.is_finite()), "{}", a.registry.format_state(s));
            }
        }
    }
    eprintln!("no quads: {empty:?}");
}
