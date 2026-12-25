// SPDX-License-Identifier: GPL-3.0-or-later
//! Letters drawn from font files, kept as textures.

use std::collections::HashMap;
use vnrender::{Renderer, Tex};

#[derive(Debug, Clone, Copy)]
pub struct Glyph {
    /// None for a letter without a shape, such as a space.
    pub tex: Option<Tex>,
    /// Left edge from the pen, and bottom edge above the baseline.
    pub xmin: i32,
    pub ymin: i32,
    pub w: i32,
    pub h: i32,
    pub advance: f32,
}

/// Font number, letter, size in pixels, and the caller's own variant.
type Key = (usize, char, u32, bool);

#[derive(Default)]
pub struct Glyphs {
    map: HashMap<Key, Glyph>,
}

const MOST: usize = 6000;

impl Glyphs {
    /// `weight` maps a pixel's coverage to its alpha.
    pub fn get(&mut self, r: &mut dyn Renderer, font: &fontdue::Font, key: Key, weight: impl Fn(u8) -> u8) -> Option<Glyph> {
        if let Some(g) = self.map.get(&key) {
            return Some(*g);
        }
        let (m, cov) = font.rasterize(key.1, key.2 as f32);
        let mut g = Glyph { tex: None, xmin: m.xmin, ymin: m.ymin, w: m.width as i32, h: m.height as i32, advance: m.advance_width };
        if g.w > 0 && g.h > 0 {
            let rgba: Vec<u8> = cov.iter().flat_map(|a| [255, 255, 255, weight(*a)]).collect();
            g.tex = Some(r.texture(m.width as u32, m.height as u32, &rgba)?);
        }
        if self.map.len() > MOST {
            for t in self.map.drain().filter_map(|(_, g)| g.tex) {
                r.free(t);
            }
        }
        self.map.insert(key, g);
        Some(g)
    }
}
