//! Runs against real extracted data. Skipped when `aibuilder setup` has not been run.
use aib_core::Registry;
use std::path::PathBuf;

fn load() -> Option<Registry> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("AIBuilder/26.4.1/blocks.json");
    if !dir.exists() {
        eprintln!("skipped: no extracted data at {}", dir.display());
        return None;
    }
    Some(Registry::load(&dir).unwrap())
}

#[test]
fn every_state_round_trips() {
    let Some(r) = load() else { return };
    assert!(r.states.len() > 32_000);
    for i in 0..r.states.len() as u16 {
        let s = aib_core::StateId(i);
        assert_eq!(r.parse_state(&r.format_state(s)).unwrap(), s);
        assert_eq!(r.parse_state(&r.format_short(s)).unwrap(), s);
    }
}

#[test]
fn errors_help() {
    let Some(r) = load() else { return };
    let e = |s: &str| r.parse_state(s).unwrap_err().to_string();
    assert!(e("oak_stiars").contains("oak_stairs"), "{}", e("oak_stiars"));
    assert!(e("oak_stairs[facing=up]").contains("north"));
    assert!(e("oak_stairs[color=red]").contains("facing"));
    assert!(e("stone[a=b]").contains("no properties"));
}
