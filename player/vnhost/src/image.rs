// SPDX-License-Identifier: GPL-3.0-or-later
//! Pictures: PNG files, and a cache of what is on the GPU.

use std::collections::HashMap;
use vnrender::{Renderer, Tex};

/// Width, height and RGBA bytes.
pub type Pixels = (u32, u32, Vec<u8>);

/// Halve an RGBA image (2x2 box filter).
pub fn halve(w: u32, h: u32, px: &[u8]) -> Pixels {
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let mut out = vec![0u8; (nw * nh * 4) as usize];
    for y in 0..nh {
        for x in 0..nw {
            for c in 0..4 {
                let mut sum = 0u32;
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (sx, sy) = ((x * 2 + dx).min(w - 1), (y * 2 + dy).min(h - 1));
                    sum += px[((sy * w + sx) * 4 + c) as usize] as u32;
                }
                out[((y * nw + x) * 4 + c) as usize] = (sum / 4) as u8;
            }
        }
    }
    (nw, nh, out)
}

pub fn encode_png(w: u32, h: u32, px: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        let mut wr = enc.write_header().ok()?;
        wr.write_image_data(px).ok()?;
    }
    Some(out)
}

pub fn decode_png(data: &[u8]) -> Option<Pixels> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(data));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut r = dec.read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()];
    let info = r.next_frame(&mut buf).ok()?;
    let px = &buf[..info.buffer_size()];
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => px.to_vec(),
        png::ColorType::Rgb => px.chunks(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => px.chunks(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Grayscale => px.iter().flat_map(|p| [*p, *p, *p, 255]).collect(),
        _ => return None,
    };
    Some((info.width, info.height, rgba))
}

/// The size a PNG file says it has.
pub fn png_size(path: &std::path::Path) -> Option<(u32, u32)> {
    let f = std::fs::File::open(path).ok()?;
    let r = png::Decoder::new(std::io::BufReader::new(f)).read_info().ok()?;
    Some((r.info().width, r.info().height))
}

#[derive(Debug, Clone, Copy)]
pub struct Image {
    pub tex: Tex,
    pub w: u32,
    pub h: u32,
}

struct Kept {
    img: Image,
    used: u64,
    /// Made while playing: nothing can load it again.
    pinned: bool,
}

/// Textures by name. The ones not drawn for longest go when they take more
/// than `budget` bytes.
pub struct Images {
    map: HashMap<String, Kept>,
    bytes: usize,
    budget: usize,
    frame: u64,
}

impl Images {
    pub fn new(budget: usize) -> Images {
        Images { map: HashMap::new(), bytes: 0, budget, frame: 0 }
    }
    pub fn budget(&self) -> usize {
        self.budget
    }
    /// Called once per frame.
    pub fn tick(&mut self) {
        self.frame += 1;
    }
    /// The texture of a name, made from what `load` returns the first time.
    pub fn get(&mut self, r: &mut dyn Renderer, key: &str, load: impl FnOnce() -> Option<Pixels>) -> Option<Image> {
        if let Some(k) = self.map.get_mut(key) {
            k.used = self.frame;
            return Some(k.img);
        }
        let (mut w, mut h, mut px) = load()?;
        while w > r.max_texture() || h > r.max_texture() {
            (w, h, px) = halve(w, h, &px);
        }
        let img = Image { tex: r.texture(w, h, &px)?, w, h };
        self.bytes += (w * h * 4) as usize;
        self.map.insert(key.to_string(), Kept { img, used: self.frame, pinned: false });
        self.evict(r);
        Some(img)
    }
    /// The texture of a name, if it is there.
    pub fn peek(&self, key: &str) -> Option<Image> {
        self.map.get(key).map(|k| k.img)
    }
    /// Keep a texture that was drawn, in place of any other of that name.
    pub fn pin(&mut self, r: &mut dyn Renderer, key: String, img: Image) {
        if let Some(old) = self.map.insert(key, Kept { img, used: self.frame, pinned: true }) {
            self.drop_image(r, old);
        }
    }

    fn drop_image(&mut self, r: &mut dyn Renderer, k: Kept) {
        if !k.pinned {
            self.bytes -= (k.img.w * k.img.h * 4) as usize;
        }
        r.free(k.img.tex);
    }

    fn evict(&mut self, r: &mut dyn Renderer) {
        if self.bytes <= self.budget {
            return;
        }
        let mut v: Vec<(u64, String)> = self.map.iter().filter(|(_, k)| !k.pinned).map(|(n, k)| (k.used, n.clone())).collect();
        v.sort();
        for (used, name) in v {
            if self.bytes <= self.budget * 3 / 4 || used + 2 >= self.frame {
                break;
            }
            if let Some(k) = self.map.remove(&name) {
                self.drop_image(r, k);
            }
        }
    }
}
