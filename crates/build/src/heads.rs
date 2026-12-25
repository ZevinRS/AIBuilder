//! Custom player heads: painted as skins, kept in the project, and swapped for a published texture on export.
use crate::data::{compound, text};
use crate::script::clean;
use aib_core::World;
use anyhow::{Result, bail};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use fastnbt::Value as Nbt;
use mlua::{Lua, Value, VmState};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{Duration, Instant};

/// Skins are this many pixels each way.
pub const SIDE: usize = 64;
/// Placed heads point at the project's own head by this and its name, so repainting one changes every copy.
pub const LOCAL: &str = "aib:";

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Head {
    /// Red, green, blue and alpha for each pixel.
    #[serde(serialize_with = "pack", deserialize_with = "unpack")]
    pub skin: Vec<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    /// The game's texture value, once the skin is on Mojang's servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Where it came from, in a few words.
    #[serde(default)]
    pub from: String,
}

pub type Heads = BTreeMap<String, Head>;

fn pack<S: serde::Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&BASE64_STANDARD.encode(v))
}
fn unpack<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
    let v = BASE64_STANDARD.decode(String::deserialize(d)?).map_err(serde::de::Error::custom)?;
    if v.len() == SIDE * SIDE * 4 { Ok(v) } else { Err(serde::de::Error::custom("a head has the wrong size")) }
}

thread_local! {
    /// Heads the running script may use. Unset outside scripts.
    static KNOWN: RefCell<Option<BTreeSet<String>>> = const { RefCell::new(None) };
}

/// Lets scripts on this thread use these heads until the result is dropped.
pub(crate) fn allow(names: BTreeSet<String>) -> impl Drop {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            KNOWN.set(None);
        }
    }
    KNOWN.set(Some(names));
    Reset
}

fn profile(value: &str) -> Nbt {
    compound([("properties", Nbt::List(vec![compound([("name", text("textures")), ("value", text(value))])]))])
}

/// The profile for a head by name, or for a texture value pasted in directly.
pub(crate) fn wear(name: &str) -> mlua::Result<Nbt> {
    if name.len() > 60 {
        return Ok(profile(name));
    }
    let known = KNOWN.with_borrow(|k| k.as_ref().is_none_or(|k| k.contains(name)));
    if !known {
        let names = KNOWN.with_borrow(|k| k.iter().flatten().cloned().collect::<Vec<_>>());
        return Err(mlua::Error::runtime(format!("no head named \"{name}\"; make it with the head tool first{}", if names.is_empty() { String::new() } else { format!(". There are {}", names.join(", ")) })));
    }
    Ok(profile(&format!("{LOCAL}{name}")))
}

pub(crate) fn item(name: &str) -> mlua::Result<Nbt> {
    Ok(compound([("id", text("minecraft:player_head")), ("count", Nbt::Int(1)), ("components", compound([("minecraft:profile", wear(name)?)]))]))
}

/// Finds texture values anywhere in block or entity data. `f` may change them, and returns whether to keep the profile.
fn visit(v: &mut Nbt, f: &mut dyn FnMut(&mut String) -> bool) {
    match v {
        Nbt::Compound(m) => {
            for k in ["profile", "minecraft:profile"] {
                let keep = match m.get_mut(k) {
                    Some(Nbt::Compound(p)) => match p.get_mut("properties") {
                        Some(Nbt::List(l)) => l.iter_mut().all(|p| if let Nbt::Compound(p) = p && let Some(Nbt::String(s)) = p.get_mut("value") { f(s) } else { true }),
                        _ => true,
                    },
                    _ => true,
                };
                if !keep {
                    m.remove(k);
                }
            }
            m.values_mut().for_each(|v| visit(v, f));
        }
        Nbt::List(l) => l.iter_mut().for_each(|v| visit(v, f)),
        _ => {}
    }
}

fn local(v: &Nbt) -> bool {
    match v {
        Nbt::Compound(m) => m.values().any(local),
        Nbt::List(l) => l.iter().any(local),
        Nbt::String(s) => s.starts_with(LOCAL),
        _ => false,
    }
}

/// Changes the texture values of the project's own heads throughout a world.
fn rewrite(world: &World, f: &mut dyn FnMut(&mut String) -> bool) -> World {
    let mut out = world.clone();
    let keys: Vec<_> = world.sections().filter(|(_, s)| s.block_entities.values().any(|v| local(v)) || s.entities.iter().any(|e| local(&e.data))).map(|(k, _)| k).collect();
    for k in keys {
        out.edit_section(k, |s| {
            for v in s.block_entities.values_mut().filter(|v| local(v)) {
                visit(std::sync::Arc::make_mut(v), f);
            }
            for e in s.entities.iter_mut().filter(|e| local(&e.data)) {
                visit(&mut std::sync::Arc::make_mut(e).data, f);
            }
        });
    }
    out
}

/// The world as other programs should get it, and the names of heads the game would not be able to show.
pub fn resolve(world: &World, heads: &Heads) -> (World, Vec<String>) {
    let mut missing = BTreeSet::new();
    let out = rewrite(world, &mut |s| {
        let Some(name) = s.strip_prefix(LOCAL) else { return true };
        match heads.get(name).and_then(|h| h.value.clone()) {
            Some(v) => *s = v,
            None => {
                missing.insert(name.to_string());
                return false;
            }
        }
        true
    });
    (out, missing.into_iter().collect())
}

/// Names of the project's own heads used in a world.
pub fn used(world: &World) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    rewrite(world, &mut |s| {
        out.extend(s.strip_prefix(LOCAL).map(String::from));
        true
    });
    out
}

/// Gives heads new names throughout a world.
pub fn renamed(world: &World, names: &HashMap<String, String>) -> World {
    rewrite(world, &mut |s| {
        if let Some(n) = s.strip_prefix(LOCAL).and_then(|n| names.get(n)) {
            *s = format!("{LOCAL}{n}");
        }
        true
    })
}

/// Where a pixel of a face is on the skin. Sides are named as seen by someone facing the head.
fn spot(face: &str, x: i64, y: i64) -> Result<Option<(usize, usize)>, String> {
    let (hat, name) = face.strip_prefix("hat_").map_or((0, face), |n| (32, n));
    let (ox, oy, w) = match name {
        "top" => (8, 0, 8),
        "bottom" => (16, 0, 8),
        "left" => (0, 8, 8),
        "front" => (8, 8, 8),
        "right" => (16, 8, 8),
        "back" => (24, 8, 8),
        "wrap" => (0, 8, 32),
        _ => return Err(format!("no face named \"{face}\"; use front, back, left, right, top, bottom, or wrap for all four sides in one 32 wide strip. Add hat_ for the outer layer")),
    };
    Ok((x >= 0 && y >= 0 && x < w && y < 8).then(|| ((hat + ox + x) as usize, (oy + y) as usize)))
}

fn color(v: &Value) -> mlua::Result<[u8; 4]> {
    let bad = |s: &str| Err(mlua::Error::runtime(format!("\"{s}\" is not a color; use \"#rrggbb\", \"#rrggbbaa\" or \"clear\"")));
    match v {
        Value::String(s) => {
            let s = s.to_str()?.to_string();
            if s == "clear" {
                return Ok([0; 4]);
            }
            let Some(h) = s.strip_prefix('#').filter(|h| h.chars().all(|c| c.is_ascii_hexdigit())) else { return bad(&s) };
            let long: String = if h.len() == 3 { h.chars().flat_map(|c| [c, c]).collect() } else { h.into() };
            let n = u32::from_str_radix(&long, 16).unwrap_or(0);
            match long.len() {
                6 => Ok([(n >> 16) as u8, (n >> 8) as u8, n as u8, 255]),
                8 => Ok(n.to_be_bytes()),
                _ => bad(&s),
            }
        }
        Value::Table(t) => {
            let c = |i: usize, d: f64| Ok::<u8, mlua::Error>(t.get::<Option<f64>>(i)?.unwrap_or(d).round().clamp(0.0, 255.0) as u8);
            Ok([c(1, 0.0)?, c(2, 0.0)?, c(3, 0.0)?, c(4, 255.0)?])
        }
        v => bad(v.type_name()),
    }
}

fn at(face: &str, x: f64, y: f64) -> mlua::Result<Option<(usize, usize)>> {
    spot(face, x.floor() as i64, y.floor() as i64).map_err(mlua::Error::runtime)
}

/// A game texture: width, height and its pixels.
pub type Picture = (u32, u32, Vec<u8>);

/// Everything beyond single pixels, written with the same functions scripts use.
const KIT: &str = r##"
local GROUPS = {sides={"front","back","left","right"}, all={"front","back","left","right","top","bottom"}}
local function each(face, f)
  local hat, name = "", face
  if string.sub(face,1,4)=="hat_" then hat, name = "hat_", string.sub(face,5) end
  for _,n in GROUPS[name] or {name} do f(hat..n, n=="wrap" and 32 or 8) end
end
function pixel(face,x,y,c) each(face,function(f) put(f,x,y,c) end) end
function rect(face,x,y,w,h,c)
  each(face,function(f) for j=y,y+h-1 do for i=x,x+w-1 do put(f,i,j,type(c)=="function" and c(i,j) or c) end end end)
end
function fill(face,c) each(face,function(f,w) rect(f,0,0,w,8,c) end) end
function clear(face) fill(face,"clear") end
function rows(face,lines,key,x,y)
  each(face,function(f)
    for j,l in lines do for i=1,#l do
      local ch=string.sub(l,i,i)
      if ch~=" " then
        if key[ch]==nil then error('"'..ch..'" is not in the key',3) end
        put(f,(x or 0)+i-1,(y or 0)+j-1,key[ch])
      end
    end end
  end)
end
function mix(a,b,t)
  local p,q=rgba(a),rgba(b); local o={}
  for i=1,4 do o[i]=p[i]+(q[i]-p[i])*t end
  return o
end
function shade(c,by)
  local p=rgba(c); local to=by<0 and 0 or 255; local t=math.abs(by)
  return {p[1]+(to-p[1])*t,p[2]+(to-p[2])*t,p[3]+(to-p[3])*t,p[4]}
end
function noise(face,by,seed)
  local r=seed or 1
  each(face,function(f,w) for y=0,7 do for x=0,w-1 do
    r=(r*1103515245+12345)%2147483648
    local c=get(f,x,y)
    if c[4]>0 then put(f,x,y,shade(c,(r/2147483648*2-1)*by)) end
  end end end)
end
function mirror(from,to)
  local o={}
  for y=0,7 do for x=0,7 do o[y*8+x]=get(from,x,y) end end
  for y=0,7 do for x=0,7 do put(to,7-x,y,o[y*8+x]) end end
end
function copy(from,to)
  local o={}
  for y=0,7 do for x=0,7 do o[y*8+x]=get(from,x,y) end end
  each(to,function(f) for y=0,7 do for x=0,7 do put(f,x,y,o[y*8+x]) end end end)
end
function texture(face,name,o)
  o=o or {}
  each(face,function(f) for y=0,7 do for x=0,7 do put(f,x,y,sample(name,o.x or 0,o.y or 0,o.size or 16,x,y)) end end end)
end
"##;

/// Runs a painting script over a blank skin, or over `base`.
pub fn paint(base: Option<&Head>, code: &str, find: &mut dyn FnMut(&str) -> Option<Picture>, limit: Duration) -> Result<(Vec<u8>, String)> {
    let blank = || {
        let mut v = vec![0u8; SIDE * SIDE * 4];
        // Holes in the head itself show as black in the game, so start from a plain colour.
        for (x, y) in (0..16).flat_map(|y| (0..32).map(move |x| (x, y))) {
            v[(y * SIDE + x) * 4..][..4].copy_from_slice(&[160, 160, 160, 255]);
        }
        v
    };
    let skin = RefCell::new(base.map_or_else(blank, |h| h.skin.clone()));
    let said = RefCell::new(String::new());
    let seen: RefCell<HashMap<String, Picture>> = Default::default();
    let find = RefCell::new(find);
    let lua = Lua::new();
    lua.set_memory_limit(1 << 28).ok();
    let start = Instant::now();
    lua.set_interrupt(move |_| if start.elapsed() > limit { Err(mlua::Error::runtime(format!("stopped after {} seconds", limit.as_secs()))) } else { Ok(VmState::Continue) });
    let r = lua.scope(|s| {
        let g = lua.globals();
        g.set("put", s.create_function(|_, (face, x, y, c): (String, f64, f64, Value)| {
            let mut c = color(&c)?;
            if let Some((x, y)) = at(&face, x, y)? {
                // The head itself is always solid in the game.
                if !face.starts_with("hat_") {
                    c[3] = 255;
                }
                skin.borrow_mut()[(y * SIDE + x) * 4..][..4].copy_from_slice(&c);
            }
            Ok(())
        })?)?;
        g.set("get", s.create_function(|_, (face, x, y): (String, f64, f64)| {
            let Some((x, y)) = at(&face, x, y)? else { return Ok(vec![0u8; 4]) };
            Ok(skin.borrow()[(y * SIDE + x) * 4..][..4].to_vec())
        })?)?;
        g.set("rgba", s.create_function(|_, c: Value| Ok(color(&c)?.to_vec()))?)?;
        g.set("sample", s.create_function(|_, (name, x, y, size, i, j): (String, u32, u32, u32, u32, u32)| {
            let mut seen = seen.borrow_mut();
            if !seen.contains_key(&name) {
                let p = (find.borrow_mut())(&name).ok_or_else(|| mlua::Error::runtime(format!("the game has no texture \"{name}\"; they look like \"block/oak_planks\"")))?;
                seen.insert(name.clone(), p);
            }
            let (w, h, p) = &seen[&name];
            // Averages the pixels one head pixel covers.
            let step = (size / 8).max(1);
            let mut sum = [0u32; 4];
            for (a, b) in (0..step).flat_map(|b| (0..step).map(move |a| (a, b))) {
                let k = ((((y + j * size / 8 + b) % h) * w + (x + i * size / 8 + a) % w) * 4) as usize;
                let alpha = p[k + 3] as u32;
                (0..3).for_each(|n| sum[n] += p[k + n] as u32 * alpha);
                sum[3] += alpha;
            }
            let a = sum[3].max(1);
            Ok(vec![(sum[0] / a) as u8, (sum[1] / a) as u8, (sum[2] / a) as u8, (sum[3] / (step * step)) as u8])
        })?)?;
        g.set("print", s.create_function(|_, v: mlua::Variadic<Value>| {
            let mut o = said.borrow_mut();
            if o.len() < 4000 {
                *o += &(v.iter().map(|v| v.to_string()).collect::<mlua::Result<Vec<_>>>()?.join(" ") + "\n");
            }
            Ok(())
        })?)?;
        lua.load(KIT).set_name("=kit").exec()?;
        lua.sandbox(true)?;
        lua.load(code).set_name("=script").exec()
    });
    if let Err(e) = r {
        bail!("{}", clean(&e.to_string()));
    }
    Ok((skin.into_inner(), said.into_inner()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dot(skin: &[u8], x: usize, y: usize) -> [u8; 4] {
        skin[(y * SIDE + x) * 4..][..4].try_into().unwrap()
    }
    fn draw(code: &str) -> Result<(Vec<u8>, String)> {
        paint(None, code, &mut |n| (n == "block/two").then(|| (2, 1, vec![0, 0, 0, 255, 200, 100, 50, 255])), Duration::from_secs(5))
    }

    #[test]
    fn paints_faces_where_the_game_reads_them() {
        let (s, said) = draw(r##"
            fill("all","#102030") fill("hat_sides","clear")
            pixel("front",0,0,"#ff0000") rect("wrap",16,7,1,1,"#00ff00") pixel("hat_back",7,7,"#0000ff80")
            rows("top",{"ab","b"},{a="#fff",b="#000"})
            texture("bottom","block/two",{size=8})
            print(get("front",0,0)[1])
        "##).unwrap();
        assert_eq!(dot(&s, 8, 8), [255, 0, 0, 255]);
        assert_eq!(dot(&s, 16, 15), [0, 255, 0, 255]);
        assert_eq!(dot(&s, 63, 15), [0, 0, 255, 128]);
        assert_eq!((dot(&s, 8, 0), dot(&s, 9, 0), dot(&s, 8, 1), dot(&s, 9, 1)), ([255; 4], [0, 0, 0, 255], [0, 0, 0, 255], [16, 32, 48, 255]));
        assert_eq!(dot(&s, 17, 0), [200, 100, 50, 255]);
        assert_eq!(said, "255\n");
    }

    #[test]
    fn explains_mistakes() {
        let e = |c: &str| draw(c).unwrap_err().to_string();
        assert!(e("\nfill('face','#fff')").contains("no face named"));
        assert!(e("fill('front','teal')").contains("not a color"));
        assert!(e("texture('front','block/none')").contains("no texture"));
        assert!(e("while true do end").contains("stopped after"));
    }

    #[test]
    fn swaps_published_heads_on_export() {
        let data = |v: &str| compound([("profile", profile(v)), ("note", text("x"))]);
        let head = |v: Option<&str>| Head { skin: vec![0; SIDE * SIDE * 4], script: None, value: v.map(String::from), from: String::new() };
        let heads: Heads = [("a".to_string(), head(Some("real"))), ("b".to_string(), head(None))].into();
        let mut w = World::default();
        w.add_entity(aib_core::Entity { kind: "item_display".into(), pos: Default::default(), data: compound([("item", KNOWN.with(|_| item("a").unwrap()))]), piece: 0 });
        w.add_entity(aib_core::Entity { kind: "marker".into(), pos: glam::DVec3::ONE, data: data("aib:b"), piece: 0 });
        assert_eq!(used(&w).into_iter().collect::<Vec<_>>(), ["a", "b"]);
        let (out, missing) = resolve(&w, &heads);
        assert_eq!(missing, ["b"]);
        let all = format!("{:?}", out.entities().map(|e| e.data.clone()).collect::<Vec<_>>());
        assert!(all.contains("real") && !all.contains("aib:"), "{all}");
    }
}
