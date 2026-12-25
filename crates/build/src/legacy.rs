//! Differences between how Minecraft releases store the same things.
use crate::data::{compound, text};
use aib_core::versions::{exists, name_in};
use fastnbt::Value as Nbt;
use std::collections::HashMap;

pub type Map = HashMap<String, Nbt>;

pub fn string(v: Option<&Nbt>) -> Option<&str> {
    if let Some(Nbt::String(s)) = v { Some(s) } else { None }
}

pub fn number(v: &Nbt) -> Option<f64> {
    Some(match v {
        Nbt::Byte(n) => *n as f64,
        Nbt::Short(n) => *n as f64,
        Nbt::Int(n) => *n as f64,
        Nbt::Long(n) => *n as f64,
        Nbt::Float(n) => *n as f64,
        Nbt::Double(n) => *n,
        _ => return None,
    })
}

/// Splits `minecraft:oak_log[axis=y]` into its name and properties.
pub fn split(state: &str) -> (&str, Vec<(&str, &str)>) {
    match state.split_once('[') {
        Some((n, p)) => (n, p.trim_end_matches(']').split(',').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.trim(), v.trim())).collect()),
        None => (state, vec![]),
    }
}

/// A block state as an older release wrote it.
pub fn state_in(state: &str, version: &str) -> String {
    let (name, props) = split(state);
    let old = name_in(name.trim_start_matches("minecraft:"), version);
    let before = |v| !exists(Some(v), version);
    let keep = |k: &str| match k {
        "waterlogged" => !(before("1.19") && old.ends_with("_leaves") || before("1.17") && old.ends_with("rail") || before("1.20.2") && old == "barrier"),
        "powered" => !(before("1.20.2") && (old.ends_with("_head") || old.ends_with("_skull"))),
        _ => true,
    };
    let wall = before("1.16") && old.ends_with("_wall");
    let props: Vec<String> = props.into_iter().filter(|(k, _)| keep(k)).map(|(k, v)| format!("{k}={}", match v { "low" | "tall" if wall => "true", "none" if wall => "false", v => v })).collect();
    format!("minecraft:{old}{}", if props.is_empty() { String::new() } else { format!("[{}]", props.join(",")) })
}

fn json(s: &str) -> Nbt {
    text(serde_json::to_string(&serde_json::json!({ "text": s })).unwrap())
}

fn item(v: Nbt) -> Nbt {
    match v {
        Nbt::Compound(mut m) => {
            if let Some(n) = m.remove("count").as_ref().and_then(number) {
                m.insert("Count".into(), Nbt::Byte(n as i8));
            }
            Nbt::Compound(m)
        }
        v => v,
    }
}

/// The data version that renamed the fields of blocks stored inside entities.
const BLOCK_FIELDS: i32 = 5006;

fn rename(m: &mut Map, names: [(&str, &str); 2]) {
    for (from, to) in names {
        if let Some(v) = m.remove(from) {
            m.insert(to.into(), v);
        }
    }
}

/// Rewrites block or entity data for a release.
pub fn data_in(mut m: Map, version: &str) -> Map {
    let before = |v| !exists(Some(v), version);
    if let Some(Nbt::Compound(b)) = m.get_mut("block_state")
        && let Some(n) = string(b.get("Name")).map(|n| state_in(n, version))
    {
        b.insert("Name".into(), text(n));
        // Entities with the old names load as air from here on.
        if aib_core::versions::data_version(version) >= Some(BLOCK_FIELDS) {
            rename(b, [("Name", "id"), ("Properties", "properties")]);
        }
    }
    if before("1.21.5") {
        if let Some(s) = string(m.get("text")).map(json) {
            m.insert("text".into(), s);
        }
        for side in ["front_text", "back_text"] {
            if let Some(Nbt::Compound(t)) = m.get_mut(side)
                && let Some(Nbt::List(l)) = t.get_mut("messages")
            {
                l.iter_mut().for_each(|v| if let Nbt::String(s) = v { *v = json(s) });
            }
        }
        if let Some(Nbt::IntArray(p)) = m.remove("block_pos") {
            ["TileX", "TileY", "TileZ"].iter().zip(p.iter()).for_each(|(k, v)| _ = m.insert(k.to_string(), Nbt::Int(*v)));
        }
        if let Some(Nbt::Compound(mut e)) = m.remove("equipment") {
            let mut list = |slots: &[&str]| Nbt::List(slots.iter().map(|s| e.remove(*s).unwrap_or(Nbt::Compound(Map::new()))).collect());
            let (armor, hands) = (list(&["feet", "legs", "chest", "head"]), list(&["mainhand", "offhand"]));
            m.extend([("ArmorItems".to_string(), armor), ("HandItems".to_string(), hands)]);
        }
    }
    if before("1.21.2")
        && let Some(Nbt::List(l)) = m.get_mut("attributes")
    {
        for a in l {
            if let Nbt::Compound(a) = a {
                a.insert("id".into(), text("minecraft:generic.scale"));
            }
        }
    }
    if before("1.21")
        && let Some(Nbt::List(l)) = m.remove("attributes")
    {
        let l = l.into_iter().map(|a| if let Nbt::Compound(mut a) = a { compound([("Name", a.remove("id").unwrap()), ("Base", a.remove("base").unwrap())]) } else { a }).collect();
        m.insert("Attributes".into(), Nbt::List(l));
    }
    if before("1.20.5") {
        for k in ["Item", "item"] {
            if let Some(v) = m.remove(k) {
                m.insert(k.into(), item(v));
            }
        }
        for k in ["ArmorItems", "HandItems"] {
            if let Some(Nbt::List(l)) = m.remove(k) {
                m.insert(k.into(), Nbt::List(l.into_iter().map(item).collect()));
            }
        }
    }
    if before("1.20")
        && let Some(Nbt::Compound(f)) = m.remove("front_text")
    {
        m.retain(|k, _| k != "back_text" && k != "is_waxed");
        if let Some(Nbt::List(l)) = f.get("messages") {
            l.iter().enumerate().for_each(|(i, v)| _ = m.insert(format!("Text{}", i + 1), v.clone()));
        }
        m.extend(f.get("color").map(|c| ("Color".to_string(), c.clone())));
        m.extend(f.get("has_glowing_text").map(|c| ("GlowingText".to_string(), c.clone())));
    }
    m
}

/// The plain words in a text component written as JSON or data.
fn words(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(l) => l.iter().map(words).collect(),
        serde_json::Value::Object(m) => ["text", "extra"].iter().filter_map(|k| m.get(*k)).map(words).collect(),
        _ => String::new(),
    }
}

fn plain(v: &Nbt, old: bool) -> Nbt {
    text(match v {
        Nbt::String(s) if old => serde_json::from_str(s).map_or(s.clone(), |v| words(&v)),
        Nbt::String(s) => s.clone(),
        Nbt::Compound(m) => ["text", "extra"].iter().filter_map(|k| m.get(*k)).map(|v| if let Nbt::List(l) = v { l.iter().map(|v| string(Some(&plain(v, false))).unwrap_or("").to_string()).collect() } else { string(Some(v)).unwrap_or("").to_string() }).collect(),
        _ => String::new(),
    })
}

/// Brings block or entity data from a file up to the newest form. `version` is the number stored in the file.
pub fn modernise(mut m: Map, version: i32) -> Map {
    if let Some(Nbt::Compound(b)) = m.get_mut("block_state") {
        rename(b, [("id", "Name"), ("properties", "Properties")]);
    }
    let old = version < 4325; // 1.21.5
    let line = |v: &Nbt| plain(v, old);
    if m.contains_key("Text1") {
        let lines = (1..=4).map(|i| m.remove(&format!("Text{i}")).map_or(text(""), |v| line(&v))).collect();
        let color = m.remove("Color").unwrap_or(text("black"));
        let glow = m.remove("GlowingText").unwrap_or(Nbt::Byte(0));
        m.insert("front_text".into(), compound([("messages", Nbt::List(lines)), ("color", color), ("has_glowing_text", glow)]));
    } else {
        for side in ["front_text", "back_text"] {
            if let Some(Nbt::Compound(t)) = m.get_mut(side)
                && let Some(Nbt::List(l)) = t.get_mut("messages")
            {
                l.iter_mut().for_each(|v| *v = line(v));
            }
        }
    }
    if let Some(v) = m.get("text").map(line) {
        m.insert("text".into(), v);
    }
    let fix = |v: Nbt| match v {
        Nbt::Compound(mut i) => {
            if let Some(n) = i.remove("Count").as_ref().and_then(number) {
                i.insert("count".into(), Nbt::Int(n as i32));
            }
            Nbt::Compound(i)
        }
        v => v,
    };
    let mut worn = Map::new();
    for (key, slots) in [("ArmorItems", &["feet", "legs", "chest", "head"][..]), ("HandItems", &["mainhand", "offhand"])] {
        if let Some(Nbt::List(l)) = m.remove(key) {
            worn.extend(slots.iter().zip(l).filter(|(_, v)| matches!(v, Nbt::Compound(c) if c.contains_key("id"))).map(|(s, v)| (s.to_string(), fix(v))));
        }
    }
    if !worn.is_empty() {
        m.insert("equipment".into(), Nbt::Compound(worn));
    }
    for k in ["Item", "item"] {
        if let Some(v) = m.remove(k) {
            m.insert(k.into(), fix(v));
        }
    }
    if let Some(v) = m.remove("Motive") {
        m.insert("variant".into(), v);
    }
    m
}
