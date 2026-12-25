//! Extra block data in the game's own format: sign text, banner patterns, head skins, pot sherds.
use aib_core::{Registry, StateId};
use fastnbt::Value as Nbt;
use mlua::{Table, Value};
use std::collections::HashMap;

pub const COLORS: [&str; 16] = ["white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray", "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black"];

pub(crate) fn compound<const N: usize>(items: [(&str, Nbt); N]) -> Nbt {
    Nbt::Compound(items.into_iter().map(|(k, v)| (k.to_string(), v)).collect::<HashMap<_, _>>())
}

pub(crate) fn text(s: impl Into<String>) -> Nbt {
    Nbt::String(s.into())
}

fn bad<T>(msg: impl Into<String>) -> mlua::Result<T> {
    Err(mlua::Error::runtime(msg.into()))
}

pub(crate) fn namespaced(s: &str) -> String {
    if s.contains(':') { s.into() } else { format!("minecraft:{s}") }
}

/// Builds block data from a script's options, or `None` when there are none for this block.
/// `skin` turns a saved head's name into its texture value.
pub fn from_options(reg: &Registry, s: StateId, o: &Table, skin: &dyn Fn(&str) -> Option<String>) -> mlua::Result<Option<Nbt>> {
    let b = reg.block(s);
    let mut out: HashMap<String, Nbt> = HashMap::new();
    if b.is("SignBlock") {
        let side = |v: Value| -> mlua::Result<Nbt> {
            let (mut lines, mut color, mut glow) = (vec![], "black".to_string(), false);
            match v {
                Value::String(s) => lines.extend(s.to_str()?.split('\n').map(String::from)),
                Value::Table(t) => {
                    let src = t.get::<Option<Table>>("lines")?.unwrap_or_else(|| t.clone());
                    for l in src.sequence_values::<String>() {
                        lines.push(l?);
                    }
                    color = t.get::<Option<String>>("color")?.unwrap_or(color);
                    glow = t.get::<Option<bool>>("glow")?.unwrap_or(false);
                }
                Value::Nil => {}
                _ => return bad("sign text must be a string or a list of lines"),
            }
            if lines.len() > 4 {
                return bad(format!("a sign holds 4 lines, got {}", lines.len()));
            }
            lines.resize(4, String::new());
            Ok(compound([("messages", Nbt::List(lines.into_iter().map(text).collect())), ("color", text(color)), ("has_glowing_text", Nbt::Byte(glow as i8))]))
        };
        let (front, back) = (o.get::<Value>("text")?, o.get::<Value>("back")?);
        if !front.is_nil() || !back.is_nil() {
            out.insert("front_text".into(), side(front)?);
            out.insert("back_text".into(), side(back)?);
            out.insert("is_waxed".into(), Nbt::Byte(1));
        }
    } else if b.is("AbstractBannerBlock") {
        if let Some(t) = o.get::<Option<Table>>("patterns")? {
            let mut list = vec![];
            for p in t.sequence_values::<Table>() {
                let p = p?;
                let (name, color): (String, String) = (p.get(1)?, p.get(2)?);
                list.push(compound([("pattern", text(namespaced(&name))), ("color", text(color))]));
            }
            out.insert("patterns".into(), Nbt::List(list));
        }
    } else if b.is("PlayerHeadBlock") || b.is("PlayerWallHeadBlock") {
        if let Some(name) = o.get::<Option<String>>("skin")? {
            // Long values are texture values pasted in directly.
            let Some(value) = skin(&name).or_else(|| (name.len() > 60).then(|| name.clone())) else {
                return bad(format!("no head named \"{name}\"; create it with the head tool first"));
            };
            out.insert("profile".into(), compound([("properties", Nbt::List(vec![compound([("name", text("textures")), ("value", text(value))])]))]));
        }
    } else if b.short() == "decorated_pot"
        && let Some(t) = o.get::<Option<Table>>("sherds")?
    {
        let mut list = vec![];
        for n in t.sequence_values::<String>() {
            let n = n?;
            list.push(text(if n == "brick" { "minecraft:brick".into() } else { namespaced(&format!("{}_pottery_sherd", n.trim_end_matches("_pottery_sherd"))) }));
        }
        list.resize(4, text("minecraft:brick"));
        out.insert("sherds".into(), Nbt::List(list));
    }
    Ok((!out.is_empty()).then_some(Nbt::Compound(out)))
}
