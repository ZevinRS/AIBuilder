//! Player skins from Mojang, and publishing painted ones through MineSkin.
use anyhow::{Context, Result, bail};
use image::RgbaImage;
use serde_json::Value;
use std::path::Path;
use std::time::{Duration, Instant};

fn agent(seconds: u64) -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
    ureq::Agent::config_builder().tls_config(tls).timeout_global(Some(Duration::from_secs(seconds))).http_status_as_error(false).user_agent("AIBuilder/0.1").build().new_agent()
}

fn read(r: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<(u16, Vec<u8>)> {
    let mut r = r?;
    Ok((r.status().as_u16(), r.body_mut().with_config().limit(4 << 20).read_to_vec()?))
}

/// Reads a skin picture. Old skins are half as tall and their hat layer is often a solid block, which the game ignores.
pub fn decode(png: &[u8]) -> Result<RgbaImage> {
    let img = image::load_from_memory(png).context("reading the skin picture")?.to_rgba8();
    let (w, h) = img.dimensions();
    if w != 64 || (h != 64 && h != 32) {
        bail!("skins are 64x64 pixels, and this is {w}x{h}");
    }
    let mut out = RgbaImage::new(64, 64);
    image::imageops::replace(&mut out, &img, 0, 0);
    let hat = || (0..16).flat_map(|y| (32..64).map(move |x| (x, y)));
    if h == 32 && hat().all(|(x, y)| (y < 8 && !(40..56).contains(&x)) || out.get_pixel(x, y)[3] > 127) {
        hat().for_each(|(x, y)| out.put_pixel(x, y, image::Rgba([0; 4])));
    }
    (0..16).flat_map(|y| (0..32).map(move |x| (x, y))).for_each(|(x, y)| out.get_pixel_mut(x, y)[3] = 255);
    Ok(out)
}

/// The part of a texture value that names the skin on Mojang's servers.
pub fn hash(decoded: &[u8]) -> Result<String> {
    let v: Value = serde_json::from_slice(decoded).context("this is not a texture value")?;
    let url = v["textures"]["SKIN"]["url"].as_str().context("the texture value has no skin")?;
    let h = url.rsplit('/').next().unwrap_or_default();
    if !url.contains("textures.minecraft.net/") || h.is_empty() || h.len() > 80 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("the texture value does not point at Mojang's servers");
    }
    Ok(h.to_string())
}

/// Downloads a skin, or uses the copy from last time.
pub fn fetch(hash: &str, cache: &Path) -> Result<RgbaImage> {
    let file = cache.join(format!("{hash}.png"));
    if let Ok(b) = std::fs::read(&file) {
        return decode(&b);
    }
    let (status, png) = read(agent(10).get(format!("https://textures.minecraft.net/texture/{hash}")).call()).context("downloading a skin")?;
    if status != 200 {
        bail!("Mojang's servers do not have this skin");
    }
    let img = decode(&png)?;
    std::fs::create_dir_all(cache)?;
    std::fs::write(file, png)?;
    Ok(img)
}

/// A player's current texture value.
pub fn of_player(name: &str) -> Result<String> {
    if name.is_empty() || name.len() > 16 || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        bail!("\"{name}\" is not a player name");
    }
    let a = agent(15);
    let (status, body) = read(a.get(format!("https://api.mojang.com/users/profiles/minecraft/{name}")).call()).context("asking Mojang about the player")?;
    let id = (status == 200).then(|| serde_json::from_slice::<Value>(&body).ok()?["id"].as_str().map(String::from)).flatten().with_context(|| format!("no player is named \"{name}\""))?;
    let (_, body) = read(a.get(format!("https://sessionserver.mojang.com/session/minecraft/profile/{id}")).call()).context("asking Mojang for the skin")?;
    let v: Value = serde_json::from_slice(&body)?;
    v["properties"].as_array().into_iter().flatten().find(|p| p["name"] == "textures").and_then(|p| p["value"].as_str()).map(String::from).context("Mojang sent no skin; it limits how often it can be asked, so try again in a minute")
}

/// Puts a skin on Mojang's servers through MineSkin, and returns its texture value.
pub fn publish(png: &[u8], key: Option<&str>) -> Result<String> {
    let edge = "aibuilder-form-5f0c1d7e";
    let mut form = vec![];
    for (k, v) in [("variant", "classic"), ("visibility", "unlisted")] {
        form.extend(format!("--{edge}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").bytes());
    }
    form.extend(format!("--{edge}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"head.png\"\r\nContent-Type: image/png\r\n\r\n").bytes());
    form.extend(png);
    form.extend(format!("\r\n--{edge}--\r\n").bytes());
    let a = agent(30);
    let auth = key.map(|k| format!("Bearer {k}"));
    let start = Instant::now();
    let mut job: Option<String> = None;
    loop {
        let r = match &job {
            None => {
                let mut q = a.post("https://api.mineskin.org/v2/queue").header("Content-Type", format!("multipart/form-data; boundary={edge}"));
                if let Some(k) = &auth {
                    q = q.header("Authorization", k);
                }
                q.send(&form[..])
            }
            Some(id) => {
                let mut q = a.get(format!("https://api.mineskin.org/v2/queue/{id}"));
                if let Some(k) = &auth {
                    q = q.header("Authorization", k);
                }
                q.call()
            }
        };
        let (status, body) = read(r).context("talking to MineSkin")?;
        let v: Value = serde_json::from_slice(&body).with_context(|| format!("MineSkin answered {status} without details"))?;
        if let Some(t) = v["skin"]["texture"]["data"]["value"].as_str() {
            return Ok(t.into());
        }
        let wait = Duration::from_millis(v["rateLimit"]["next"]["relative"].as_u64().unwrap_or(0).clamp(1100, 20_000));
        let late = start.elapsed() + wait > Duration::from_secs(90);
        if status == 429 && !late {
            std::thread::sleep(wait);
            continue;
        }
        if status >= 400 || v["job"]["status"] == "failed" {
            let why: Vec<&str> = v["errors"].as_array().into_iter().flatten().filter_map(|e| e["message"].as_str()).collect();
            bail!("MineSkin did not accept it ({status}): {}", if why.is_empty() { "no reason given".into() } else { why.join("; ") });
        }
        job = v["job"]["id"].as_str().map(String::from).or(job);
        if job.is_none() || late {
            bail!("MineSkin has not finished yet; publish again in a minute");
        }
        std::thread::sleep(wait);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reads_skins_from_mojang() {
        let v = |u: &str| format!(r#"{{"textures":{{"SKIN":{{"url":"{u}"}}}}}}"#).into_bytes();
        assert_eq!(hash(&v("http://textures.minecraft.net/texture/ab12")).unwrap(), "ab12");
        assert!(hash(&v("http://example.com/texture/ab12")).is_err());
        assert!(hash(&v("http://textures.minecraft.net/texture/../x")).is_err());
        assert!(hash(b"{}").is_err());
    }
}
