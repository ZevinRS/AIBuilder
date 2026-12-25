//! Packs every texture into large pages. Each sprite sits in a power-of-two slot aligned to its own
//! size, so mipmaps never blend neighbouring sprites together.
use image::RgbaImage;
use rustc_hash::FxHashMap;

pub const PAGE: u32 = 2048;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct SpriteId(pub u32);

#[derive(Clone, Copy, Debug)]
pub struct Sprite {
    pub page: u32,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

pub struct Atlas {
    pub pages: Vec<RgbaImage>,
    /// Pages changed since the renderer last uploaded them.
    pub dirty: Vec<bool>,
    sprites: Vec<Sprite>,
    names: FxHashMap<String, SpriteId>,
    /// Free slots by log2 of their size.
    free: Vec<Vec<(u32, u32, u32)>>,
}

/// Gives empty pixels the colour of what is next to them, so blurring an edge never darkens it.
fn spread(img: &RgbaImage) -> RgbaImage {
    let mut out = img.clone();
    if img.pixels().all(|p| p.0[3] > 0) {
        return out;
    }
    let mut known: Vec<bool> = img.pixels().map(|p| p.0[3] > 0).collect();
    let (w, h) = (img.width() as i32, img.height() as i32);
    for _ in 0..4 {
        let (from, had) = (out.clone(), known.clone());
        for (x, y) in (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).filter(|(x, y)| !had[(y * w + x) as usize]) {
            let (mut sum, mut n) = ([0u32; 3], 0);
            for (a, b) in [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (-1, 1), (1, -1), (-1, -1)].map(|(a, b)| (x + a, y + b)) {
                if a >= 0 && b >= 0 && a < w && b < h && had[(b * w + a) as usize] {
                    let p = from.get_pixel(a as u32, b as u32).0;
                    (0..3).for_each(|i| sum[i] += p[i] as u32);
                    n += 1;
                }
            }
            if n > 0 {
                let c = sum.map(|v| (v / n) as u8);
                out.put_pixel(x as u32, y as u32, image::Rgba([c[0], c[1], c[2], 0]));
                known[(y * w + x) as usize] = true;
            }
        }
    }
    out
}

impl Default for Atlas {
    fn default() -> Self {
        Self::new()
    }
}

impl Atlas {
    /// Sprite 0 is always the magenta "missing" texture.
    pub const MISSING: SpriteId = SpriteId(0);

    pub fn new() -> Atlas {
        let mut a = Atlas { pages: vec![], dirty: vec![], sprites: vec![], names: FxHashMap::default(), free: vec![vec![]; PAGE.ilog2() as usize + 1] };
        let missing = RgbaImage::from_fn(16, 16, |x, y| if (x < 8) ^ (y < 8) { image::Rgba([248, 0, 248, 255]) } else { image::Rgba([0, 0, 0, 255]) });
        a.insert("missing", &missing);
        a
    }

    pub fn find(&self, name: &str) -> Option<SpriteId> {
        self.names.get(name).copied()
    }

    pub fn sprite(&self, id: SpriteId) -> Sprite {
        self.sprites[id.0 as usize]
    }

    /// Adds an image, or replaces the pixels of an existing sprite of the same size.
    pub fn insert(&mut self, name: &str, img: &RgbaImage) -> SpriteId {
        let (w, h) = img.dimensions();
        assert!(w.max(h) <= PAGE && w > 0 && h > 0, "texture {name} is {w}x{h}");
        if let Some(id) = self.find(name) {
            let s = self.sprite(id);
            if (s.w, s.h) == (w, h) {
                self.write(s, img);
                return id;
            }
        }
        let (page, x, y) = self.alloc(w.max(h).max(16).next_power_of_two().ilog2() as usize);
        let s = Sprite { page, x, y, w, h };
        self.write(s, img);
        let id = SpriteId(self.sprites.len() as u32);
        self.sprites.push(s);
        self.names.insert(name.to_string(), id);
        id
    }

    fn write(&mut self, s: Sprite, img: &RgbaImage) {
        image::imageops::replace(&mut self.pages[s.page as usize], &spread(img), s.x as i64, s.y as i64);
        self.dirty[s.page as usize] = true;
    }

    fn alloc(&mut self, level: usize) -> (u32, u32, u32) {
        if let Some(slot) = self.free[level].pop() {
            return slot;
        }
        if level + 1 == self.free.len() {
            self.pages.push(RgbaImage::new(PAGE, PAGE));
            self.dirty.push(true);
            return (self.pages.len() as u32 - 1, 0, 0);
        }
        let (p, x, y) = self.alloc(level + 1);
        let half = 1 << level;
        self.free[level].extend([(p, x + half, y + half), (p, x, y + half), (p, x + half, y)]);
        (p, x, y)
    }

    pub fn pixel(&self, id: SpriteId, x: u32, y: u32) -> [u8; 4] {
        let s = self.sprite(id);
        self.pages[s.page as usize].get_pixel(s.x + x.min(s.w - 1), s.y + y.min(s.h - 1)).0
    }

    /// Average visible colour and the share of pixels that are visible.
    pub fn average(&self, id: SpriteId) -> ([f32; 3], f32) {
        let s = self.sprite(id);
        let (mut sum, mut weight) = ([0f32; 3], 0f32);
        for y in 0..s.h {
            for x in 0..s.w {
                let p = self.pixel(id, x, y);
                let a = p[3] as f32 / 255.0;
                (0..3).for_each(|i| sum[i] += p[i] as f32 * a);
                weight += a;
            }
        }
        (sum.map(|c| c / weight.max(1e-6)), weight / (s.w * s.h) as f32)
    }
}
