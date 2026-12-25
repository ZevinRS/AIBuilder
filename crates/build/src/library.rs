//! Functions a project keeps for its later scripts.
use mlua::{Function, Lua, Value};
use std::collections::BTreeMap;

/// Source code by name.
pub type Functions = BTreeMap<String, String>;

fn bare(code: &str) -> bool {
    code.trim_start().strip_prefix("function").is_some_and(|r| r.trim_start().starts_with('('))
}

/// Makes each one available to scripts under its name.
/// `wrap` may put something around each of them. `fixed` are the names they may not take; the ready-made
/// parts can be replaced, so a part added later never breaks a project that has its own.
pub fn load(lua: &Lua, functions: &Functions, fixed: &std::collections::HashSet<String>, wrap: impl Fn(Function) -> mlua::Result<Function>) -> anyhow::Result<()> {
    let g = lua.globals();
    for name in functions.keys() {
        if name.is_empty() || name.len() > 40 || name.starts_with(|c: char| c.is_ascii_digit()) || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            anyhow::bail!("\"{name}\" cannot be a function name; use letters, digits and _");
        }
        if fixed.contains(name) {
            anyhow::bail!("{name} is built in already; save yours under another name");
        }
    }
    for (name, code) in functions {
        let bad = |e: mlua::Error| anyhow::anyhow!("the function {name} has a mistake: {}", crate::script::clean(&e.to_string()));
        let source = if bare(code) { format!("return {}", code.trim_start()) } else { code.clone() };
        let v: Value = lua.load(source).set_name(format!("={name}")).call(()).map_err(bad)?;
        let v = if v.is_function() { v } else { g.get(name.as_str()).map_err(bad)? };
        let Value::Function(f) = v else { anyhow::bail!("{name} is not a function; send it as function(x, y, z) ... end") };
        g.set(name.as_str(), wrap(f).map_err(bad)?).map_err(bad)?;
    }
    Ok(())
}

/// Such as `duck(x, y, z, color)`.
pub fn signature(name: &str, code: &str) -> String {
    let start = if bare(code) { 0 } else { code.rfind("return function").or_else(|| code.find(&format!("function {name}"))).unwrap_or(0) };
    let args = code[start..].split_once('(').and_then(|r| r.1.split_once(')')).map_or("", |r| r.0);
    format!("{name}({})", args.split_whitespace().collect::<Vec<_>>().join(" "))
}
