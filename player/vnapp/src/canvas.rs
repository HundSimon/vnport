// SPDX-License-Identifier: GPL-3.0-or-later
//! Draws a Unity interface (`vnunity::Ui`) on a renderer that blends light.

use fontdue::Font;
use std::sync::Arc;
use vnhost::glyph::Glyphs;
use vnhost::image::{decode_png, Image, Images};
use vnhost::View;
use vnrender::{IRect, Quad, Renderer};
use vnunity::{color, fnum, text, Comp, Node, NodeId, Rect, Ui};

/// The fonts of a pack, by the names of the game's font assets.
pub struct Faces {
    list: Vec<(String, Font)>,
}

impl Faces {
    /// Every `fonts/` file, in the order in which they stand in for each other.
    pub fn load(pak: &mut vnpak::Pak) -> Result<Faces, String> {
        let mut names: Vec<String> = pak.names().filter(|n| n.starts_with("fonts/")).cloned().collect();
        names.sort();
        let mut files = Vec::new();
        for n in names {
            let short = n.trim_start_matches("fonts/").rsplit_once('.').map_or(n.as_str(), |x| x.0).to_string();
            files.push((short, pak.read(&n).ok_or_else(|| format!("no {n}"))?));
        }
        // Reading a font of thousands of letters takes a while: one thread for each.
        let list = std::thread::scope(|s| {
            let jobs: Vec<_> = files.into_iter().map(|(n, d)| s.spawn(move || Font::from_bytes(d, Default::default()).map(|f| (n, f)))).collect();
            jobs.into_iter().filter_map(|j| j.join().ok()?.ok()).collect::<Vec<_>>()
        });
        if list.is_empty() {
            return Err("the pack has no fonts".into());
        }
        Ok(Faces { list })
    }

    /// The font to take a letter from.
    fn pick(&self, asset: &str, letter: char) -> usize {
        let name = asset.trim_end_matches(" SDF").to_lowercase();
        let own = self.list.iter().position(|f| f.0 == name);
        let has = |i: &usize| self.list[*i].1.lookup_glyph_index(letter) != 0;
        own.filter(has).or_else(|| (0..self.list.len()).find(has)).or(own).unwrap_or(0)
    }

    /// A letter's width for a size of 1.
    pub fn advance(&self, asset: &str, letter: char) -> f32 {
        const AT: f32 = 100.0;
        self.list[self.pick(asset, letter)].1.metrics(letter, AT).advance_width / AT
    }
}

pub struct Canvas {
    pub images: Images,
    /// The text that is being typed into: it ends in a thin line.
    pub caret: Option<NodeId>,
    faces: Arc<Faces>,
    glyphs: Glyphs,
}

/// What a drawing needs besides the canvas.
pub struct Pen<'a> {
    pub r: &'a mut dyn Renderer,
    pub view: View,
    pub load: &'a mut dyn FnMut(&str) -> Option<Vec<u8>>,
}

fn byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn times(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2], a[3] * b[3]]
}

impl Canvas {
    pub fn new(faces: Arc<Faces>, budget: usize) -> Canvas {
        Canvas { images: Images::new(budget), caret: None, faces, glyphs: Glyphs::default() }
    }

    /// A picture of the pack, on the GPU.
    pub fn image(&mut self, pen: &mut Pen, file: &str) -> Option<Image> {
        let load = &mut *pen.load;
        self.images.get(pen.r, file, || decode_png(&load(file)?))
    }

    /// Draw these nodes in this order. `shown` limits the letters of a text.
    pub fn draw(&mut self, pen: &mut Pen, ui: &Ui, nodes: &[NodeId], shown: &dyn Fn(NodeId) -> Option<usize>) {
        for &n in nodes {
            let node = &ui.nodes[n];
            if node.alpha <= 0.001 {
                continue;
            }
            pen.r.clip(Some(pen.view.rect(0.0, 0.0, ui.width, ui.height)));
            if let Some(c) = node.clip {
                pen.r.clip(Some(pen.view.rect(c.x, c.y, c.w.max(0.0), c.h.max(0.0))));
            }
            for c in node.comps.iter().filter(|c| c.enabled) {
                match c.kind.as_str() {
                    // A mask that only cuts is not seen itself.
                    "Image" if node.comps.iter().any(|m| m.kind == "Mask" && m.data["m_ShowMaskGraphic"].as_i64() == Some(0)) => {}
                    "Image" => self.picture(pen, ui, node, c),
                    "TextMeshProUGUI" => self.text(pen, node, c, &ui.text_of(n).unwrap_or_default(), shown(n), self.caret == Some(n)),
                    _ => {}
                }
            }
        }
        pen.r.clip(None);
    }

    fn put(&mut self, pen: &mut Pen, file: &str, src: Option<IRect>, at: Rect, tint: [f32; 4], turned: bool) {
        let dst = pen.view.rect(at.x, at.y, at.w, at.h);
        if dst.w <= 0 || dst.h <= 0 {
            return;
        }
        if let Some(img) = self.image(pen, file) {
            let angle = if turned { 180.0 } else { 0.0 };
            pen.r.draw(&Quad { angle, ..Quad::new(img.tex, dst).src(src).color(tint.map(byte)) });
        }
    }

    fn picture(&mut self, pen: &mut Pen, ui: &Ui, node: &Node, c: &Comp) {
        let (d, r) = (&c.data, node.world);
        let tint = times(times(color(&d["m_Color"]), node.tint.unwrap_or([1.0; 4])), [1.0, 1.0, 1.0, node.alpha]);
        if tint[3] <= 0.0 || r.w <= 0.0 || r.h <= 0.0 {
            return;
        }
        let Some(file) = node.image.clone().or_else(|| d["m_Sprite"]["sprite"].as_str().map(|s| format!("ui/{s}.png"))) else {
            pen.r.draw(&Quad::fill(pen.view.rect(r.x, r.y, r.w, r.h), tint.map(byte)));
            return;
        };
        let Some(img) = self.image(pen, &file) else { return };
        let (iw, ih) = (img.w as f32, img.h as f32);
        let name = file.trim_start_matches("ui/").trim_end_matches(".png");
        // The stored picture may be the part of the sprite that is not empty.
        let [left, top, w, h, fw, fh] = ui.trims.get(name).copied().unwrap_or([0.0, 0.0, iw, ih, iw, ih]);
        let (left, top) = if node.turned { (fw - left - w, fh - top - h) } else { (left, top) };
        let part = |r: Rect| Rect { x: r.x + left / fw * r.w, y: r.y + top / fh * r.h, w: w / fw * r.w, h: h / fh * r.h };
        let border = ui.sprites.get(name).copied().unwrap_or([0.0; 4]);
        match d["m_Type"].as_i64().unwrap_or(0) {
            1 if border.iter().any(|b| *b > 0.0) => {
                let unit = fnum(&d["m_PixelsPerUnitMultiplier"]).max(0.01);
                let fill = d["m_FillCenter"].as_i64() != Some(0);
                // Left, bottom, right, top; the empty edges shorten the borders.
                let empty = [left, fh - top - h, fw - left - w, top];
                let b = [0, 1, 2, 3].map(|i| (border[i] - empty[i]).max(0.0));
                let e = empty.map(|v| v / unit * node.gscale);
                let r = Rect { x: r.x + e[0], y: r.y + e[3], w: r.w - e[0] - e[2], h: r.h - e[1] - e[3] };
                self.sliced(pen, &file, (iw, ih), r, b, node.gscale / unit, tint, fill);
            }
            3 if d["m_FillMethod"].as_i64() == Some(0) => {
                let k = fnum(&d["m_FillAmount"]).clamp(0.0, 1.0);
                let src = IRect::new(0, 0, ((iw * k).round() as i32).max(1), ih as i32);
                if k > 0.0 {
                    let q = part(r);
                    self.put(pen, &file, Some(src), Rect { w: q.w * k, ..q }, tint, false);
                }
            }
            _ if d["m_PreserveAspect"].as_i64() == Some(1) => {
                let s = (r.w / fw).min(r.h / fh);
                let q = Rect { x: r.x + (r.w - fw * s) / 2.0, y: r.y + (r.h - fh * s) / 2.0, w: fw * s, h: fh * s };
                self.put(pen, &file, None, part(q), tint, node.turned);
            }
            _ => self.put(pen, &file, None, part(r), tint, node.turned),
        }
    }

    /// A picture whose edges keep their size.
    #[allow(clippy::too_many_arguments)]
    fn sliced(&mut self, pen: &mut Pen, file: &str, (iw, ih): (f32, f32), r: Rect, [l, b, rr, t]: [f32; 4], unit: f32, tint: [f32; 4], fill: bool) {
        // Edges that do not fit shrink.
        let fit = |edges: f32, room: f32| if edges * unit > room { room / edges } else { unit };
        let (kx, ky) = (fit(l + rr, r.w), fit(t + b, r.h));
        let xs = [(0.0, l, r.x, l * kx), (l, iw - l - rr, r.x + l * kx, r.w - (l + rr) * kx), (iw - rr, rr, r.x + r.w - rr * kx, rr * kx)];
        let ys = [(0.0, t, r.y, t * ky), (t, ih - t - b, r.y + t * ky, r.h - (t + b) * ky), (ih - b, b, r.y + r.h - b * ky, b * ky)];
        for (i, (sy, sh, y, h)) in ys.into_iter().enumerate() {
            for (k, (sx, sw, x, w)) in xs.into_iter().enumerate() {
                if sw < 1.0 || sh < 1.0 || w <= 0.0 || h <= 0.0 || (i == 1 && k == 1 && !fill) {
                    continue;
                }
                self.put(pen, file, Some(IRect::new(sx as i32, sy as i32, sw as i32, sh as i32)), Rect { x, y, w, h }, tint, false);
            }
        }
    }

    fn text(&mut self, pen: &mut Pen, node: &Node, c: &Comp, s: &str, shown: Option<usize>, caret: bool) {
        let (d, r) = (&c.data, node.world);
        let (letters, colors) = text::letters(s);
        if letters.is_empty() && !caret {
            return;
        }
        let size = fnum(&d["m_fontSize"]) * node.gscale;
        let font = d["m_fontAsset"]["font"].as_str().unwrap_or("");
        let face = &d["m_fontAsset"]["face"];
        // How far the baseline is below the top of a line, and the height of a line.
        let (up, line) = match face.as_array().filter(|f| f.len() >= 2) {
            Some(f) => (fnum(&f[0]) * size, fnum(&f[1]) * size),
            None => (size, 1.26 * size),
        };
        let gap = line + fnum(&d["m_lineSpacing"]) / 100.0 * size;
        let wrap = (d["m_enableWordWrapping"].as_i64() != Some(0)).then_some(r.w);
        let faces = &self.faces;
        let lines = text::lines(&letters, |c| faces.advance(font, c) * size, wrap);
        let tall = line + gap * (lines.len() - 1) as f32;
        let (ha, va) = (d["m_HorizontalAlignment"].as_i64().unwrap_or(1), d["m_VerticalAlignment"].as_i64().unwrap_or(256));
        let top = r.y + if va & (512 | 4096) != 0 { (r.h - tall) / 2.0 } else if va & 1024 != 0 { r.h - tall } else { 0.0 };
        let tint = times(times(color(&d["m_fontColor"]), node.tint.unwrap_or([1.0; 4])), [1.0, 1.0, 1.0, node.alpha]);
        let shown = shown.unwrap_or(usize::MAX);
        let (k, off) = (pen.view.scale, pen.view.off);
        let px = (size * k).round().max(4.0) as u32;
        for (i, l) in lines.iter().enumerate() {
            let base = off.1 + (top + up + gap * i as f32) * k;
            let mut x = r.x + if ha & 2 != 0 { (r.w - l.width) / 2.0 } else if ha & 4 != 0 { r.w - l.width } else { 0.0 };
            for (&ch, own) in letters.iter().zip(&colors).take(l.end.min(shown)).skip(l.start) {
                let tint = own.map_or(tint, |[r, g, b]| [r, g, b, tint[3]]).map(byte);
                let f = self.faces.pick(font, ch);
                let Some(g) = self.glyphs.get(pen.r, &self.faces.list[f].1, (f, ch, px, false), |a| a) else { continue };
                if let Some(tex) = g.tex {
                    let at = IRect::new((off.0 + x * k).round() as i32 + g.xmin, base.round() as i32 - g.ymin - g.h, g.w, g.h);
                    pen.r.draw(&Quad::new(tex, at).color(tint));
                }
                x += self.faces.advance(font, ch) * size;
            }
            if caret && i + 1 == lines.len() {
                let at = pen.view.rect(x, top + gap * i as f32, 2.0, line);
                pen.r.draw(&Quad::fill(IRect { w: at.w.max(1), ..at }, tint.map(byte)));
            }
        }
    }
}
