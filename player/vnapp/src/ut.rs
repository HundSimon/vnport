// SPDX-License-Identifier: GPL-3.0-or-later
//! SDL frontend for packs made from Utage games (game.json "engine": "utage").
//!
//! utcore runs the game; this draws the stage and the UI scene, plays the
//! sound, and turns touches and keys into UI events.

use crate::audio;
use crate::film::Films;
use sdl2::event::{Event, WindowEvent};
use sdl2::keyboard::Keycode;
use sdl2::mouse::MouseButton;
use sdl2::pixels::{Color, PixelFormatEnum};
use sdl2::rect::Rect as SRect;
use sdl2::render::{BlendMode, Canvas, Texture, TextureCreator};
use sdl2::video::{Window, WindowContext};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use utcore::engine::Wait;
use utcore::text::Glyph;
use utcore::stage::StageItem;
use utcore::ui::{color, fnum, NodeId, Rect};
use utcore::{App, AudioCmd, Request};

pub fn is_utage(pak: &mut lmcore::Pak) -> bool {
    pak.read("game.json")
        .and_then(|d| serde_json::from_slice::<serde_json::Value>(&d).ok())
        .is_some_and(|j| j["engine"] == "utage")
}

struct Img {
    tex: Texture,
    w: u32,
    h: u32,
    used: u64,
}

struct Fonts {
    list: Vec<(String, fontdue::Font)>,
}

impl Fonts {
    /// The font chain for a language: its own script first, then the rest.
    fn order(&self, lang: &str) -> Vec<usize> {
        let first = match lang {
            "Korean" => "ko",
            "ChineseSimplified" => "sc",
            "ChineseTraditional" => "tc",
            "Thai" => "thsarabunnew",
            _ => "ja",
        };
        let general = |n: &str| matches!(n, "ja" | "ko" | "sc" | "tc") || n.starts_with("thsarabunnew");
        let mut v: Vec<usize> = (0..self.list.len()).filter(|&i| general(&self.list[i].0)).collect();
        v.sort_by_key(|&i| if self.list[i].0 == first { 0 } else { 1 });
        // Letters no script font has (Vietnamese). The Thai faces have them too,
        // but much smaller, so they only come first in Thai.
        let at = v.iter().position(|&i| lang != "Thai" && self.list[i].0.starts_with("thsarabunnew")).unwrap_or(v.len());
        if let Some(i) = self.list.iter().position(|x| x.0 == "legacy") {
            v.insert(at, i);
        }
        v
    }
    /// The chain for a text that names its own font: that font first.
    fn order_for(&self, font: Option<&str>, lang: &str) -> Vec<usize> {
        let mut v = self.order(lang);
        // A font asset may prefix the game's name: "mygame_2thsarabunnew".
        let named = font.and_then(|f| {
            self.list.iter().position(|x| x.0 == f).or_else(|| self.list.iter().position(|x| x.0.len() > 3 && f.ends_with(x.0.as_str())))
        });
        if let Some(i) = named {
            v.retain(|&j| j != i);
            v.insert(0, i);
        }
        v
    }
    fn pick(&self, order: &[usize], ch: char) -> usize {
        for &i in order {
            if self.list[i].1.lookup_glyph_index(ch) != 0 {
                return i;
            }
        }
        order[0]
    }
}

struct Gfx {
    tc: TextureCreator<WindowContext>,
    imgs: HashMap<String, Img>,
    bytes: usize,
    budget: usize,
    frame: u64,
    glyphs: HashMap<(usize, char, u32, bool), Option<(Texture, i32, i32, u32, u32, f32)>>,
    atlases: HashMap<String, (u32, u32, Vec<u8>)>,
    /// The GPU's texture size limit (old devices: 2048).
    max_tex: u32,
    /// The original blends in linear light.
    linear: bool,
    films: Films,
    /// Rule pictures of wipes, reduced to a grid.
    rules: HashMap<String, Vec<f32>>,
}

/// Halve an RGBA image (2x2 box filter).
fn halve(w: u32, h: u32, px: &[u8]) -> (u32, u32, Vec<u8>) {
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

fn encode_png(w: u32, h: u32, px: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        let mut wr = enc.write_header().ok()?;
        wr.write_image_data(px).ok()?;
    }
    Some(out)
}

fn decode_png(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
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

fn sepia(px: &mut [u8]) {
    for p in px.chunks_mut(4) {
        let (r, g, b) = (p[0] as f32, p[1] as f32, p[2] as f32);
        p[0] = (0.393 * r + 0.769 * g + 0.189 * b).min(255.0) as u8;
        p[1] = (0.349 * r + 0.686 * g + 0.168 * b).min(255.0) as u8;
        p[2] = (0.272 * r + 0.534 * g + 0.131 * b).min(255.0) as u8;
    }
}

/// Columns and rows a picture is cut into for a wipe.
const RULE_GRID: (usize, usize) = (120, 54);

impl Gfx {
    /// A picture by key: "img/..png", "ui/..png", or "dice/..json#pattern";
    /// a "|sepia" suffix gives the sepia-toned version.
    fn image(&mut self, app: &mut App, key: &str) -> Option<&mut Img> {
        if !self.imgs.contains_key(key) {
            // "|tint:rrggbb": the colour multiplied into the picture before `linear_overlay`.
            let (key_base, tint) = match key.split_once("|tint:") {
                Some((b, hex)) => (b, u32::from_str_radix(hex, 16).ok()),
                None => (key, None),
            };
            let (base, tone) = match key_base.strip_suffix("|sepia") {
                Some(b) => (b, true),
                None => (key_base, false),
            };
            if std::env::var("UT_DEBUG").is_ok() {
                eprintln!("load {key}");
            }
            let (w, h, mut px) = if let Some(rest) = base.strip_prefix("thumb:") {
                // A save slot's captured frame: thumb:<slot>:<version>.
                let slot: usize = rest.split(':').next()?.parse().ok()?;
                decode_png(&app.thumbs.get(&slot)?.1)?
            } else if let Some((entry, pat)) = base.split_once(".json#") {
                let entry = format!("{entry}.json");
                let entry = entry.as_str();
                self.dice(app, entry, pat)?
            } else {
                decode_png(&app.e.res.read(base)?)?
            };
            if tone {
                sepia(&mut px);
            }
            if let Some(t) = tint {
                let m = [(t >> 16) & 255, (t >> 8) & 255, t & 255];
                for p in px.chunks_exact_mut(4) {
                    for i in 0..3 {
                        p[i] = (p[i] as u32 * m[i] / 255) as u8;
                    }
                }
            }
            if self.linear && base.starts_with("ui/") {
                linear_overlay(&mut px);
            }
            let (mut w, mut h) = (w, h);
            while w > self.max_tex || h > self.max_tex {
                let r = halve(w, h, &px);
                (w, h, px) = r;
            }
            let mut t = self.tc.create_texture_static(PixelFormatEnum::ABGR8888, w, h).ok()?;
            t.update(None, &px, w as usize * 4).ok()?;
            t.set_blend_mode(BlendMode::Blend);
            self.bytes += (w * h * 4) as usize;
            self.imgs.insert(key.to_string(), Img { tex: t, w, h, used: self.frame });
            self.evict();
        }
        let i = self.imgs.get_mut(key)?;
        i.used = self.frame;
        Some(i)
    }

    /// Assemble a Dicing pattern from its atlas cells.
    fn dice(&mut self, app: &mut App, entry: &str, pat: &str) -> Option<(u32, u32, Vec<u8>)> {
        let d = app.e.dice_file(entry)?;
        let (cell, pad, p) = (d.cell, d.pad, d.patterns.get(pat)?.clone());
        let inner = cell - pad * 2;
        let (w, h) = (p.w, p.h);
        let atlas_key = format!("{}/{}.png", entry.trim_end_matches(".json"), p.atlas.to_lowercase());
        if !self.atlases.contains_key(&atlas_key) {
            let a = decode_png(&app.e.res.read(&atlas_key)?)?;
            let used: usize = self.atlases.values().map(|a| a.2.len()).sum();
            if used + a.2.len() > self.budget / 2 {
                self.atlases.clear();
            }
            self.atlases.insert(atlas_key.clone(), a);
        }
        let (aw, ah, apx) = &self.atlases[&atlas_key];
        let per = aw / cell;
        let nx = w.div_ceil(inner);
        let ny = h.div_ceil(inner);
        let (fw, fh) = (nx * inner, ny * inner);
        let mut out = vec![0u8; (fw * fh * 4) as usize];
        for (k, &ci) in p.cells.iter().enumerate() {
            if ci == p.clear {
                continue;
            }
            let ci = ci as u32;
            let (cx, cy) = (k as u32 % nx, k as u32 / nx); // cy from the bottom
            let (ax, ay) = ((ci % per) * cell + pad, (ci / per) * cell + pad); // ay from the bottom
            for row in 0..inner {
                // Row `row` from the top of the cell.
                let sy = ah - ay - inner + row;
                let dy = fh - (cy + 1) * inner + row;
                let s = ((sy * aw + ax) * 4) as usize;
                let d = ((dy * fw + cx * inner) * 4) as usize;
                let n = (inner * 4) as usize;
                if s + n <= apx.len() && d + n <= out.len() {
                    out[d..d + n].copy_from_slice(&apx[s..s + n]);
                }
            }
        }
        // Crop to the pattern size: the image sits at the bottom left.
        let top = fh - h;
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            let s = (((top + y) * fw) * 4) as usize;
            px.extend_from_slice(&out[s..s + (w * 4) as usize]);
        }
        Some((w, h, px))
    }

    /// A rule picture as `RULE_GRID` values from 0 to 1, row by row.
    fn rule(&mut self, app: &mut App, key: &str) -> Option<&[f32]> {
        if !self.rules.contains_key(key) {
            let (w, h, px) = decode_png(&app.e.res.read(key)?)?;
            let (nx, ny) = RULE_GRID;
            // The shape is in the alpha channel, or in the grey of an opaque picture.
            let opaque = px.chunks_exact(4).all(|p| p[3] == 255);
            let mut v = Vec::with_capacity(nx * ny);
            for y in 0..ny {
                for x in 0..nx {
                    let (sx, sy) = ((x * 2 + 1) * w as usize / (nx * 2), (y * 2 + 1) * h as usize / (ny * 2));
                    v.push(px[(sy * w as usize + sx) * 4 + if opaque { 0 } else { 3 }] as f32 / 255.0);
                }
            }
            self.rules.insert(key.to_string(), v);
        }
        self.rules.get(key).map(|v| v.as_slice())
    }

    fn evict(&mut self) {
        if self.bytes <= self.budget {
            return;
        }
        let mut v: Vec<(u64, String)> = self.imgs.iter().map(|(k, i)| (i.used, k.clone())).collect();
        v.sort();
        for (used, k) in v {
            if self.bytes <= self.budget * 3 / 4 || used + 2 >= self.frame {
                break;
            }
            if let Some(i) = self.imgs.remove(&k) {
                self.bytes -= (i.w * i.h * 4) as usize;
                unsafe { i.tex.destroy() };
            }
        }
    }

    fn glyph(&mut self, fonts: &Fonts, fi: usize, ch: char, size: u32, dark: bool) -> Option<&mut (Texture, i32, i32, u32, u32, f32)> {
        let key = (fi, ch, size, dark);
        if !self.glyphs.contains_key(&key) {
            let (m, cov) = fonts.list[fi].1.rasterize(ch, size as f32);
            let g = if m.width == 0 || m.height == 0 {
                // Keep the advance for spaces.
                let t = self.tc.create_texture_static(PixelFormatEnum::ABGR8888, 1, 1).ok()?;
                Some((t, 0, 0, 0, 0, m.advance_width))
            } else {
                // The original blends text in linear light: the soft edges make light letters
                // (on dark) heavier and dark letters (on light) thinner than in sRGB.
                let linear = self.linear;
                let weight = |a: f32| if !linear { a } else if dark { 1.0 - (1.0 - a).powf(0.55) } else { a.powf(0.55) };
                let rgba: Vec<u8> = cov.iter().flat_map(|a| [255, 255, 255, (weight(*a as f32 / 255.0) * 255.0) as u8]).collect();
                let mut t = self.tc.create_texture_static(PixelFormatEnum::ABGR8888, m.width as u32, m.height as u32).ok()?;
                t.update(None, &rgba, m.width * 4).ok()?;
                t.set_blend_mode(BlendMode::Blend);
                Some((t, m.xmin, m.ymin, m.width as u32, m.height as u32, m.advance_width))
            };
            if self.glyphs.len() > 6000 {
                for (_, g) in self.glyphs.drain() {
                    if let Some(g) = g {
                        unsafe { g.0.destroy() };
                    }
                }
            }
            self.glyphs.insert(key, g);
        }
        self.glyphs.get_mut(&key).and_then(|g| g.as_mut())
    }
}

fn is_dark(c: [f32; 4]) -> bool {
    0.3 * c[0] + 0.6 * c[1] + 0.1 * c[2] < 0.35
}

/// Text settings of a TMP or legacy Text component.
struct TextStyle {
    size: f32,
    min: f32,
    auto: bool,
    color: [f32; 4],
    h: i32, // 0 left 1 centre 2 right
    v: i32, // 0 top 1 middle 2 bottom
    wrap: bool,
    /// A wrapped line may break inside a Latin word, as Utage's novel text does
    /// when it has no text settings.
    split_words: bool,
    spacing: f32,
    bold: bool,
    /// The pack font the text asks for ("legacy" is Unity's built-in Arial).
    font: Option<String>,
    /// TMP material outline: reach outside the glyph per unit of font size, and colour.
    outline: Option<(f32, [f32; 4])>,
    /// Character spacing, as a share of the font size.
    cspace: f32,
    /// Baseline below the line top, and line height, per unit of size.
    asc: f32,
    lh: f32,
    /// TextMeshPro's scale for the font, already in `size`; `<size>` tags need it too.
    face_scale: f32,
    /// What the text's own font asset draws itself (Japanese and Thai ones) and the
    /// face for it; other characters come from a fallback.
    own: Option<(std::sync::Arc<std::collections::HashSet<char>>, &'static str)>,
    /// TextMeshPro draws anything from the Thai asset at this scale.
    thai_scale: f32,
    /// TextMeshPro's glyph padding per unit of size (the page cursor follows it).
    pad: f32,
    /// Lines that do not fit are dropped and the last one ends in "…".
    ellipsis: bool,
    /// Ascent and line height are those of the font file (uGUI Text).
    natural: bool,
    /// Lines below the text's area are left out (uGUI's Truncate).
    truncate: bool,
    /// uGUI shadow: offset in canvas units (y down) and colour.
    shadow: Option<([f32; 2], [f32; 4])>,
}

fn text_style(app: &App, n: NodeId) -> Option<TextStyle> {
    let node = &app.ui.nodes[n];
    for c in &node.comps {
        let d = &c.data;
        match c.kind.as_str() {
            "TextMeshProUGUI" => {
                let mut size = fnum(&d["m_fontSize"]);
                if size <= 0.0 {
                    size = fnum(&d["m_fontSizeBase"]).max(24.0);
                }
                let mut spacing = fnum(&d["m_lineSpacing"]);
                let mut face = &d["m_fontAsset"]["face"];
                let mut mat = &d["material"];
                let mut font = &d["m_fontAsset"];
                // Per-language size, line spacing, font and material from the
                // localization text setting.
                for c2 in &node.comps {
                    if c2.kind == "UguiLocalizeTextSettingTMP" {
                        if let Some(list) = c2.data["settingList"].as_array() {
                            // A language without an entry (Simplified Chinese; Traditional
                            // is spelled the other way round) shows the English one, as
                            // the running original does.
                            let find = |l: &str| list.iter().find(|e| e["language"].as_str() == Some(l));
                            if let Some(e) = find(app.lang_name()).or_else(|| find("English")) {
                                let s = fnum(&e["fontSize"]);
                                if s > 0.0 {
                                    size = s;
                                }
                                if e["lineSpacing"].is_number() {
                                    spacing = fnum(&e["lineSpacing"]);
                                }
                                if e["font"]["face"].is_array() {
                                    face = &e["font"]["face"];
                                    font = &e["font"];
                                }
                                if e["fontMaterial"].is_object() {
                                    mat = &e["fontMaterial"];
                                }
                            }
                        }
                    }
                }
                // Ascent and line height per unit of size; TMP's defaults
                // when the font gave none.
                let (asc, lh, point, face_scale) = match face.as_array() {
                    // Packs made before the scale was stored have three values.
                    Some(f) if f.len() >= 3 => (fnum(&f[0]), fnum(&f[1]), fnum(&f[2]), f.get(3).map_or(1.0, fnum)),
                    _ => (1.0, 1.26, 0.0, 1.0),
                };
                let asset = font["font"].as_str().unwrap_or("");
                let own = app.ui.tmp_fonts.get(asset).map(|(_, c)| (c.clone(), if asset.contains("Sarabun") { "thsarabunnew" } else { "ja" }));
                let thai_scale = app.ui.tmp_fonts.iter().find(|(k, _)| k.contains("Sarabun")).map_or(1.0, |(_, v)| v.0);
                // "LiberationSans SDF" -> fonts/liberationsans.*. The CJK fonts hold no
                // Latin or punctuation: TextMeshPro takes those from Noto Sans.
                let font = font["font"].as_str().map(|f| {
                    let f = f.trim_end_matches(" SDF").replace(' ', "").to_lowercase();
                    ["jp", "kr", "sc", "tc"].iter().fold(f, |f, c| f.replace(&format!("notosans{c}"), "notosans"))
                });
                // TMP outline: the SDF value 0.5 spans GradientScale atlas
                // pixels; the face edge moves out by dilate/2 and the outline
                // reaches width/2 past it.
                let ol = &mat["outline"];
                let outline = (ol.is_object() && point > 0.0).then(|| {
                    let reach = (fnum(&ol["width"]) + fnum(&ol["dilate"])) * 0.5 * fnum(&ol["ratio"]) * fnum(&ol["grad"]) / point;
                    (reach, color(&ol["color"]))
                });
                let ha = d["m_HorizontalAlignment"].as_i64().unwrap_or(1);
                let va = d["m_VerticalAlignment"].as_i64().unwrap_or(256);
                let h = if ha & 2 != 0 { 1 } else if ha & 4 != 0 { 2 } else { 0 };
                let v = if va & (512 | 4096) != 0 { 1 } else if va & 1024 != 0 { 2 } else { 0 };
                return Some(TextStyle {
                    size: size * face_scale,
                    min: fnum(&d["m_fontSizeMin"]).max(8.0) * face_scale,
                    auto: d["m_enableAutoSizing"].as_i64() == Some(1),
                    color: color(&d["m_fontColor"]),
                    h,
                    v,
                    wrap: d["m_enableWordWrapping"].as_i64() != Some(0) && d["m_TextWrappingMode"].as_i64() != Some(0),
                    split_words: false,
                    spacing,
                    asc,
                    lh,
                    face_scale,
                    own,
                    thai_scale,
                    ellipsis: d["m_overflowMode"].as_i64() == Some(1),
                    natural: false,
                    truncate: false,
                    shadow: None,
                    pad: outline.map_or(0.0, |(reach, _)| 2.0 * reach) + if point > 0.0 { 1.25 / point } else { 0.0 },
                    bold: d["m_fontStyle"].as_i64().unwrap_or(0) & 1 != 0,
                    font,
                    cspace: fnum(&d["m_characterSpacing"]) / 100.0,
                    outline,
                });
            }
            "Text" | "UguiNovelText" => {
                let f = &d["m_FontData"];
                let a = f["m_Alignment"].as_i64().unwrap_or(0);
                let size = fnum(&f["m_FontSize"]).max(14.0);
                let effect = |kinds: [&str; 2]| {
                    let c = node.comps.iter().find(|c| c.enabled && kinds.contains(&c.kind.as_str()))?;
                    let by = &c.data["m_EffectDistance"];
                    Some(([fnum(&by["x"]), -fnum(&by["y"])], color(&c.data["m_EffectColor"])))
                };
                return Some(TextStyle {
                    size,
                    min: fnum(&f["m_MinSize"]).max(8.0),
                    auto: f["m_BestFit"].as_i64() == Some(1),
                    color: color(&d["m_Color"]),
                    h: (a % 3) as i32,
                    v: (a / 3) as i32,
                    wrap: f["m_HorizontalOverflow"].as_i64() != Some(1),
                    split_words: node.comps.iter().any(|c| c.kind == "UguiNovelTextGenerator" && !c.data["textSettings"].is_object()),
                    spacing: (fnum(&f["m_LineSpacing"]) - 1.0) * 100.0,
                    bold: f["m_FontStyle"].as_i64().unwrap_or(0) & 1 != 0,
                    font: f["m_Font"]["asset"].as_str().map(|a| match a.trim_start_matches("Font:") {
                        "LegacyRuntime" | "Arial" => "legacy".to_string(),
                        f => f.replace(' ', "").to_lowercase(),
                    }),
                    natural: !matches!(f["m_Font"]["asset"].as_str(), Some("Font:LegacyRuntime" | "Font:Arial") | None),
                    truncate: c.kind == "Text" && f["m_VerticalOverflow"].as_i64() == Some(0),
                    outline: effect(["UguiRichOutline", "Outline"]).map(|(d, c)| (d[0].abs() / size, c)).or_else(|| {
                        // Or the text's material draws one.
                        let ol = &d["outline"];
                        ol.is_object().then(|| (fnum(&ol["by"]) / size, color(&ol["color"])))
                    }),
                    shadow: effect(["Shadow", "Shadow"]),
                    // Utage adds a fixed gap between the characters of its novel text.
                    cspace: node.comps.iter().find(|c| c.kind == "UguiNovelTextGenerator").map_or(0.0, |g| fnum(&g.data["letterSpaceSize"]) / size),
                    asc: 1.05,
                    lh: 1.3,
                    face_scale: 1.0,
                    own: None,
                    thai_scale: 1.0,
                    ellipsis: false,
                    pad: 0.0,
                });
            }
            _ => {}
        }
    }
    None
}

struct Line {
    start: usize,
    end: usize,
    width: f32,
    size: f32,
}

/// Break glyphs into lines that fit `width` (CJK breaks anywhere, Latin at spaces).
/// `cs` is extra space after each glyph, as a share of its font size.
fn layout_lines(fonts: &Fonts, order: &[usize], gl: &[Glyph], base: f32, width: f32, wrap: bool, split_words: bool, st: &TextStyle) -> Vec<Line> {
    // Letter spacing comes from the component's size alone: not from a font
    // asset's scale or a <size> tag.
    let spacing = st.cspace * base / st.face_scale;
    let adv = |g: &Glyph| -> f32 {
        let (fi, size) = face_of(fonts, order, st, g, base);
        fonts.list[fi].1.metrics(g.ch, size).advance_width + spacing
    };
    let mut lines = Vec::new();
    let mut start = 0;
    let mut w = 0.0;
    let mut last_space: Option<usize> = None;
    let mut maxsize = base;
    let mut i = 0;
    while i < gl.len() {
        let g = &gl[i];
        if g.ch == '\n' {
            lines.push(Line { start, end: i, width: w, size: maxsize });
            start = i + 1;
            w = 0.0;
            last_space = None;
            maxsize = base;
            i += 1;
            continue;
        }
        let a = adv(g);
        // TextMeshPro does not count the spacing after the last character.
        let tail = if st.pad > 0.0 { spacing } else { 0.0 };
        if wrap && w + a - tail > width && i > start {
            let brk = match last_space.filter(|_| !split_words) {
                Some(s) if s > start && !g.ch.is_whitespace() && is_latin(g.ch) => s,
                _ => i,
            };
            // Keep closing punctuation on the line it ends.
            let brk = if brk == i && "、。，．）」』！？…ー".contains(g.ch) { i + 1 } else { brk };
            let width_to = gl[start..brk.min(gl.len())].iter().map(|x| adv(x)).sum();
            lines.push(Line { start, end: brk.min(gl.len()), width: width_to, size: maxsize });
            start = brk.min(gl.len());
            while start < gl.len() && gl[start].ch == ' ' {
                start += 1;
            }
            w = gl[start..=i.max(start).min(gl.len() - 1)].iter().map(|x| adv(x)).sum::<f32>();
            if start > i {
                w = 0.0;
            }
            last_space = None;
            maxsize = base;
            i += 1;
            continue;
        }
        // TextMeshPro also breaks after a hyphen.
        // Utage's novel text also breaks after most other signs.
        let sign = st.natural && "!#%&),.:=>?]}".contains(g.ch) && gl.get(i + 1).is_some_and(|n| !",)]}?!:;/.\"'".contains(n.ch));
        if g.ch == ' ' || sign || (g.ch == '-' && i > start && gl[i - 1].ch != ' ') {
            last_space = Some(i + 1);
        }
        maxsize = maxsize.max(gsize(g, base));
        w += a;
        i += 1;
    }
    lines.push(Line { start, end: gl.len(), width: w, size: maxsize });
    lines
}

fn is_latin(c: char) -> bool {
    (c as u32) < 0x2E80 && !matches!(c as u32, 0x0E00..=0x0E7F)
}

/// The font and size a glyph is drawn with, as TextMeshPro picks them: the text's
/// own asset first, then the fallbacks (Noto Sans, then the language's script).
fn face_of(fonts: &Fonts, order: &[usize], st: &TextStyle, g: &Glyph, base: f32) -> (usize, f32) {
    let size = gsize(g, base);
    if let Some((own, face)) = &st.own {
        if own.contains(&g.ch) {
            if let Some(i) = fonts.list.iter().position(|x| x.0 == *face && x.1.lookup_glyph_index(g.ch) != 0) {
                return (i, size);
            }
        }
    }
    // `base` carries the own asset's scale; a fallback glyph has its asset's.
    let size = size / st.face_scale;
    let noto = fonts.list.iter().position(|x| x.0.ends_with("notosans0") && !x.0.starts_with("sample"));
    let fi = match noto {
        // The Thai asset falls back to Noto Sans before the CJK faces.
        Some(i) if st.face_scale != 1.0 && fonts.list[i].1.lookup_glyph_index(g.ch) != 0 => i,
        _ => fonts.pick(order, g.ch),
    };
    let thai = fonts.list[fi].0.starts_with("thsarabunnew");
    (fi, if thai { size * st.thai_scale } else { size })
}

fn gsize(g: &Glyph, base: f32) -> f32 {
    match g.style.size {
        Some(s) if s < 0.0 => base * -s,
        Some(s) => s,
        None => base,
    }
}

struct Ctx<'a> {
    canvas: &'a mut Canvas<Window>,
    gfx: &'a mut Gfx,
    fonts: &'a Fonts,
    /// Canvas units -> window pixels.
    scale: f32,
    off: (f32, f32),
    /// Seconds the stage prefab being drawn has been there.
    age: f32,
    /// Draw pictures mirrored.
    flip: bool,
}

impl Ctx<'_> {
    fn r(&self, x: f32, y: f32, w: f32, h: f32) -> Option<SRect> {
        let x0 = (self.off.0 + x * self.scale).round();
        let y0 = (self.off.1 + y * self.scale).round();
        let x1 = (self.off.0 + (x + w) * self.scale).round();
        let y1 = (self.off.1 + (y + h) * self.scale).round();
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        Some(SRect::new(x0 as i32, y0 as i32, (x1 - x0) as u32, (y1 - y0) as u32))
    }

    fn clip(&mut self, c: Option<Rect>) {
        match c.and_then(|c| self.r(c.x, c.y, c.w, c.h)) {
            Some(r) => self.canvas.set_clip_rect(r),
            None => self.canvas.set_clip_rect(None),
        }
        if let Some(c) = c {
            if c.w <= 0.0 || c.h <= 0.0 {
                self.canvas.set_clip_rect(SRect::new(-10, -10, 1, 1));
            }
        }
    }

    fn fill(&mut self, x: f32, y: f32, w: f32, h: f32, c: [f32; 4]) {
        if let Some(r) = self.r(x, y, w, h) {
            self.canvas.set_blend_mode(BlendMode::Blend);
            let [red, green, blue, alpha] = flat_blend(c, self.gfx.linear);
            self.canvas.set_draw_color(Color::RGBA(red, green, blue, alpha));
            let _ = self.canvas.fill_rect(r);
        }
    }

    fn blit(&mut self, app: &mut App, key: &str, src: Option<SRect>, x: f32, y: f32, w: f32, h: f32, tint: [f32; 4]) {
        let Some(dst) = self.r(x, y, w, h) else { return };
        // The plain white sprite is a flat colour, alpha included.
        if key.starts_with("ui/white#") {
            let [r, g, b, a] = flat_blend(tint, self.gfx.linear);
            if let Some(img) = self.gfx.image(app, key) {
                img.tex.set_color_mod(r, g, b);
                img.tex.set_alpha_mod(a);
                let _ = self.canvas.copy(&img.tex, src, dst);
            }
            return;
        }
        // A tinted UI picture is corrected for blending as the colour it will have.
        let rgb = [tint[0], tint[1], tint[2]].map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8);
        let baked = (self.gfx.linear && key.starts_with("ui/") && rgb != [255; 3]).then(|| format!("{key}|tint:{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]));
        let (key, rgb) = match &baked {
            Some(k) => (k.as_str(), [255; 3]),
            None => (key, rgb),
        };
        let alpha = if self.gfx.linear { linear_alpha(tint) } else { tint[3].clamp(0.0, 1.0) };
        if let Some(img) = self.gfx.image(app, key) {
            img.tex.set_color_mod(rgb[0], rgb[1], rgb[2]);
            img.tex.set_alpha_mod((alpha * 255.0) as u8);
            let _ = if self.flip { self.canvas.copy_ex(&img.tex, src, dst, 0.0, None, true, false) } else { self.canvas.copy(&img.tex, src, dst) };
        }
    }

    fn img_size(&mut self, app: &mut App, key: &str) -> Option<(u32, u32)> {
        self.gfx.image(app, key).map(|i| (i.w, i.h))
    }

    /// A sliced (nine patch) sprite.
    fn sliced(&mut self, app: &mut App, key: &str, r: Rect, border: [f32; 4], tint: [f32; 4], fill_center: bool) {
        let Some((iw, ih)) = self.img_size(app, key) else { return };
        let [l, b, rr, t] = border;
        let (iw, ih) = (iw as f32, ih as f32);
        // Shrink borders that do not fit.
        let k = ((r.w / (l + rr).max(1.0)).min(r.h / (t + b).max(1.0))).min(1.0);
        let (dl, dr, dt, db) = (l * k, rr * k, t * k, b * k);
        let xs = [(0.0, l, r.x, dl), (l, iw - l - rr, r.x + dl, r.w - dl - dr), (iw - rr, rr, r.x + r.w - dr, dr)];
        let ys = [(0.0, t, r.y, dt), (t, ih - t - b, r.y + dt, r.h - dt - db), (ih - b, b, r.y + r.h - db, db)];
        for (yi, &(sy, sh, dy, dh)) in ys.iter().enumerate() {
            for (xi, &(sx, sw, dx, dw)) in xs.iter().enumerate() {
                if xi == 1 && yi == 1 && !fill_center {
                    continue;
                }
                if sw <= 0.0 || sh <= 0.0 || dw <= 0.0 || dh <= 0.0 {
                    continue;
                }
                let src = SRect::new(sx as i32, sy as i32, sw.max(1.0) as u32, sh.max(1.0) as u32);
                self.blit(app, key, Some(src), dx, dy, dw, dh, tint);
            }
        }
    }

    /// Draws the text and returns the pen position after the last shown glyph
    /// (x, baseline) in canvas units.
    fn text(&mut self, app: &App, gl: &[Glyph], shown: usize, r: Rect, st: &TextStyle, alpha: f32) -> Option<(f32, f32)> {
        if gl.is_empty() {
            return None;
        }
        let mut end = None;
        // Absolute sizes in the text are drawn at the font's scale.
        let scaled: Vec<Glyph>;
        let gl = if st.face_scale == 1.0 {
            gl
        } else {
            scaled = gl.iter().cloned().map(|mut g| {
                g.style.size = g.style.size.map(|v| if v > 0.0 { v * st.face_scale } else { v });
                g
            }).collect();
            &scaled
        };
        let order = self.fonts.order_for(st.font.as_deref(), app.lang_name());
        let (mut asc, mut lh) = (st.asc, st.lh);
        if st.natural && self.fonts.list[order[0]].0 == st.font.as_deref().unwrap_or("") {
            if let Some(m) = self.fonts.list[order[0]].1.horizontal_line_metrics(1.0) {
                (asc, lh) = (m.ascent, m.new_line_size);
            }
        }
        let mut size = st.size;
        // uGUI's line spacing is a factor on the line height, TextMeshPro's an addition.
        let line_gap = |s: f32| if st.natural { s * lh * (1.0 + st.spacing / 100.0) } else { s * (lh + st.spacing / 100.0) };
        // Text block height: line pitches between lines, one line height for the last.
        let block = |lines: &[Line]| -> f32 {
            let n = lines.len();
            lines.iter().enumerate().map(|(i, l)| if i + 1 == n { l.size * lh } else { line_gap(l.size) }).sum()
        };
        let mut lines = layout_lines(self.fonts, &order, gl, size, r.w, st.wrap, st.split_words, st);
        if st.auto {
            while size > st.min {
                let total = block(&lines);
                let widest = lines.iter().map(|l| l.width).fold(0.0, f32::max);
                if total <= r.h + 1.0 && widest <= r.w + 1.0 {
                    break;
                }
                size = (size - 2.0).max(st.min);
                lines = layout_lines(self.fonts, &order, gl, size, r.w, st.wrap, st.split_words, st);
            }
        }
        let cut: Vec<Glyph>;
        let mut gl = gl;
        if st.ellipsis && lines.len() > 1 && block(&lines) > r.h + 1.0 {
            let fit = (1..lines.len()).rev().find(|&n| block(&lines[..n]) <= r.h + 1.0).unwrap_or(1);
            let mut end = lines[fit - 1].end;
            loop {
                let mut t: Vec<Glyph> = gl[..end].to_vec();
                while t.last().is_some_and(|g| g.ch == '\n') {
                    t.pop();
                }
                let style = t.last().map_or(gl[0].style, |g| g.style);
                t.push(Glyph { ch: '…', style });
                lines = layout_lines(self.fonts, &order, &t, size, r.w, st.wrap, st.split_words, st);
                if lines.len() <= fit || end == 0 {
                    cut = t;
                    break;
                }
                end -= 1;
            }
            gl = &cut;
        }
        if st.truncate {
            while lines.len() > 1 && block(&lines) > r.h + 1.0 {
                lines.pop();
            }
            // Rather than show a label's first word only, let it run past its area.
            if lines.len() == 1 && lines[0].end < gl.len() && !gl.iter().any(|g| g.ch == '\n') {
                lines = layout_lines(self.fonts, &order, gl, size, r.w, false, st.split_words, st);
            }
        }
        let total = block(&lines);
        let mut y = r.y + match st.v {
            1 => (r.h - total) / 2.0,
            2 => r.h - total,
            _ => 0.0,
        };
        // Glyphs to draw: font, char, pixel size, position, colour, bold.
        let mut placed: Vec<(usize, char, u32, i32, i32, [f32; 4], bool)> = Vec::new();
        'lines: for line in &lines {
            let step = line_gap(line.size);
            let base_y = y + line.size * asc;
            let mut x = r.x + match st.h {
                1 => (r.w - line.width) / 2.0,
                2 => r.w - line.width,
                _ => 0.0,
            };
            for i in line.start..line.end {
                if i >= shown {
                    break 'lines;
                }
                let g = &gl[i];
                let (fi, gs) = face_of(self.fonts, &order, st, g, size);
                let px = (gs * self.scale).round().max(4.0) as u32;
                let c = g.style.color.map(|c| [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, c[3] as f32 / 255.0]).unwrap_or(st.color);
                let bold = st.bold || g.style.bold;
                let scale = self.scale;
                let (ox, oy) = self.off;
                if let Some((_, xmin, ymin, w, h, adv)) = self.gfx.glyph(self.fonts, fi, g.ch, px, is_dark(c)) {
                    if *w > 0 {
                        let gx = (ox + x * scale).round() as i32 + *xmin;
                        let gy = (oy + base_y * scale).round() as i32 - *ymin - *h as i32;
                        placed.push((fi, g.ch, px, gx, gy, c, bold));
                    }
                    // TextMeshPro puts the page cursor at the drawn glyph's right
                    // edge, not after its advance (narrow "」").
                    let edge = (st.pad > 0.0 && *w > 0).then(|| x + (*xmin + *w as i32) as f32 / scale + st.pad * gs);
                    x += *adv / scale + st.cspace * size / st.face_scale;
                    end = Some((edge.unwrap_or(x), base_y));
                }
            }
            y += step;
        }
        // The outline goes under every face: stamp each glyph around a ring.
        if let Some((reach, oc)) = st.outline {
            let r = reach * size * self.scale;
            if r >= 0.3 {
                let steps = if r > 2.5 { 16 } else { 8 };
                let rings: &[f32] = if r > 1.5 { &[1.0, 0.5] } else { &[1.0] };
                for &(fi, ch, px, gx, gy, c, _) in &placed {
                    if let Some((tex, _, _, w, h, _)) = self.gfx.glyph(self.fonts, fi, ch, px, is_dark(c)) {
                        tex.set_color_mod((oc[0] * 255.0) as u8, (oc[1] * 255.0) as u8, (oc[2] * 255.0) as u8);
                        tex.set_alpha_mod((oc[3] * c[3] * alpha * 255.0) as u8);
                        for &k in rings {
                            for s in 0..steps {
                                let a = s as f32 * std::f32::consts::TAU / steps as f32;
                                let (dx, dy) = ((a.cos() * r * k).round() as i32, (a.sin() * r * k).round() as i32);
                                let _ = self.canvas.copy(tex, None, SRect::new(gx + dx, gy + dy, *w, *h));
                            }
                        }
                    }
                }
            }
        }
        if let Some((by, sc)) = st.shadow {
            let (dx, dy) = ((by[0] * self.scale).round() as i32, (by[1] * self.scale).round() as i32);
            for &(fi, ch, px, gx, gy, c, _) in &placed {
                if let Some((tex, _, _, w, h, _)) = self.gfx.glyph(self.fonts, fi, ch, px, is_dark(c)) {
                    tex.set_color_mod((sc[0] * 255.0) as u8, (sc[1] * 255.0) as u8, (sc[2] * 255.0) as u8);
                    tex.set_alpha_mod((sc[3] * c[3] * alpha * 255.0) as u8);
                    let _ = self.canvas.copy(tex, None, SRect::new(gx + dx, gy + dy, *w, *h));
                }
            }
        }
        for (fi, ch, px, gx, gy, c, bold) in placed {
            if let Some((tex, _, _, w, h, _)) = self.gfx.glyph(self.fonts, fi, ch, px, is_dark(c)) {
                tex.set_color_mod((c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8);
                tex.set_alpha_mod((c[3] * alpha * 255.0) as u8);
                let _ = self.canvas.copy(tex, None, SRect::new(gx, gy, *w, *h));
                if bold {
                    let _ = self.canvas.copy(tex, None, SRect::new(gx + 1, gy, *w, *h));
                }
            }
        }
        end
    }
}

/// Unity blends in linear light (the games use Linear colour space). A black
/// translucent layer keeps more of what is under it than an sRGB blend would:
/// black at alpha a leaves (1-a)^(1/2.2) of the colour, whatever is below.
/// This alpha gives that exact result in an sRGB blend. Other colours have no
/// such fixed answer, so they keep their alpha.
fn linear_alpha(c: [f32; 4]) -> f32 {
    let a = c[3].clamp(0.0, 1.0);
    if a >= 1.0 || c[0].max(c[1]).max(c[2]) > 0.01 {
        return a;
    }
    1.0 - (1.0 - a).powf(1.0 / 2.2)
}

/// The sRGB colour and alpha that draw a flat translucent colour as the original's linear-light
/// blend would.
fn flat_blend(c: [f32; 4], linear: bool) -> [u8; 4] {
    let mut px = c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    if !linear {
        // As it is.
    } else if c[0].max(c[1]).max(c[2]) <= 0.01 {
        px[3] = (linear_alpha(c) * 255.0).round() as u8;
    } else {
        linear_overlay(&mut px);
    }
    px
}

/// Rewrite the translucent pixels of a UI picture (RGBA) so that an sRGB blend comes close to the
/// linear-light blend the original does. The exact result depends on what is underneath, so each
/// pixel gets the colour and alpha that fit it best over a spread of backgrounds.
fn linear_overlay(px: &mut [u8]) {
    const UNDER: [f32; 4] = [32.0, 96.0, 160.0, 224.0];
    const MEAN: f32 = 128.0;
    // (mean result, slope against the background) for a source value and alpha.
    static TABLE: std::sync::OnceLock<Vec<(f32, f32)>> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let lin = |v: f32| (v / 255.0).powf(2.2);
        let mut t = Vec::with_capacity(256 * 256);
        for a in 0..256 {
            let a = a as f32 / 255.0;
            for c in 0..256 {
                let out = UNDER.map(|b| 255.0 * (a * lin(c as f32) + (1.0 - a) * lin(b)).powf(1.0 / 2.2));
                let mean = out.iter().sum::<f32>() / 4.0;
                let num: f32 = UNDER.iter().zip(out).map(|(b, o)| (b - MEAN) * (o - mean)).sum();
                let den: f32 = UNDER.iter().map(|b| (b - MEAN) * (b - MEAN)).sum();
                t.push((mean, num / den));
            }
        }
        t
    });
    for p in px.chunks_exact_mut(4) {
        let a = p[3] as usize;
        if a == 0 || a == 255 {
            continue;
        }
        let row = &table[a * 256..a * 256 + 256];
        let slope = (row[p[0] as usize].1 + row[p[1] as usize].1 + row[p[2] as usize].1) / 3.0;
        let alpha = (1.0 - slope).clamp(1.0 / 255.0, 1.0);
        for i in 0..3 {
            p[i] = ((row[p[i] as usize].0 - (1.0 - alpha) * MEAN) / alpha).clamp(0.0, 255.0) as u8;
        }
        p[3] = (alpha * 255.0).round() as u8;
    }
}

fn node_tint(app: &App, n: NodeId) -> [f32; 4] {
    app.ui.nodes[n].tint.unwrap_or([1.0; 4])
}

fn mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2], a[3] * b[3]]
}

fn draw_node(cx: &mut Ctx, app: &mut App, n: NodeId) {
    let node = app.ui.nodes[n].clone();
    let alpha = node.alpha;
    if alpha <= 0.001 {
        return;
    }
    cx.clip(node.clip);
    let r = node.world;
    let tint = node_tint(app, n);
    cx.flip = node.flip;
    for c in &node.comps {
        // Unity gives a graphic whose area is turned inside out no shape.
        let none = (r.w < 0.0 || r.h < 0.0) && ["Image", "RawImage", "Text", "UguiNovelText"].contains(&c.kind.as_str());
        if !c.enabled || none {
            continue;
        }
        let d = &c.data;
        match c.kind.as_str() {
            "Image" if node.comps.iter().any(|m| m.kind == "Mask" && m.data["m_ShowMaskGraphic"].as_i64() == Some(0)) => {}
            "Image" => {
                let col = mul(mul(color(&d["m_Color"]), tint), [1.0, 1.0, 1.0, alpha]);
                let sprite = node.image.clone().or_else(|| d["m_Sprite"]["sprite"].as_str().map(|s| format!("ui/{s}.png")));
                match sprite {
                    Some(key) => {
                        let sk = key.trim_start_matches("ui/").trim_end_matches(".png").to_string();
                        // A tight sprite's image covers only part of its rect.
                        let trim = app.ui.trims.get(&sk).copied();
                        let inner = |r: Rect| match trim {
                            Some([l, t, w, h, fw, fh]) => Rect { x: r.x + l / fw * r.w, y: r.y + t / fh * r.h, w: w / fw * r.w, h: h / fh * r.h },
                            None => r,
                        };
                        let border = app.ui.sprites.get(&sk).copied().unwrap_or([0.0; 4]);
                        let ty = d["m_Type"].as_i64().unwrap_or(0);
                        if ty == 1 && border.iter().any(|&b| b > 0.0) && node.image.is_none() {
                            let ppu = fnum(&d["m_PixelsPerUnitMultiplier"]).max(0.01);
                            // A trimmed sprite: the mesh is inset by the cut-away padding
                            // and the corners lose the same amount.
                            let pad = match trim {
                                Some([l, t, w, h, fw, fh]) => [l, fh - t - h, fw - l - w, t],
                                None => [0.0; 4],
                            };
                            let q = Rect { x: r.x + pad[0] / ppu, y: r.y + pad[3] / ppu, w: r.w - (pad[0] + pad[2]) / ppu, h: r.h - (pad[1] + pad[3]) / ppu };
                            let b = [0, 1, 2, 3].map(|i| ((border[i] - pad[i]).max(0.0)) / ppu);
                            cx.sliced(app, &key, q, b, col, d["m_FillCenter"].as_i64() != Some(0));
                        } else if ty == 2 && node.image.is_none() {
                            // Tiled: repeat the sprite at its own size from the top left.
                            if let Some((iw, ih)) = cx.img_size(app, &key) {
                                let ppu = fnum(&d["m_PixelsPerUnitMultiplier"]).max(0.01);
                                let (tw, th) = (iw as f32 / ppu, ih as f32 / ppu);
                                let mut y = 0.0;
                                while y < r.h {
                                    let mut x = 0.0;
                                    let h = th.min(r.h - y);
                                    while x < r.w {
                                        let w = tw.min(r.w - x);
                                        let src = SRect::new(0, 0, ((w / tw * iw as f32).ceil() as u32).max(1), ((h / th * ih as f32).ceil() as u32).max(1));
                                        cx.blit(app, &key, Some(src), r.x + x, r.y + y, w, h, col);
                                        x += tw;
                                    }
                                    y += th;
                                }
                            }
                        } else if ty == 3 && d["m_FillMethod"].as_i64() == Some(0) {
                            let amt = fnum(&d["m_FillAmount"]).clamp(0.0, 1.0);
                            if let Some((iw, ih)) = cx.img_size(app, &key) {
                                let src = SRect::new(0, 0, ((iw as f32 * amt) as u32).max(1), ih);
                                cx.blit(app, &key, Some(src), r.x, r.y, r.w * amt, r.h, col);
                            }
                        } else if d["m_PreserveAspect"].as_i64() == Some(1) || node.image.is_some() {
                            if let Some((iw, ih)) = cx.img_size(app, &key) {
                                let (fw, fh) = match trim {
                                    Some(t) => (t[4], t[5]),
                                    None => (iw as f32, ih as f32),
                                };
                                let s = (r.w / fw).min(r.h / fh);
                                let (w, h) = (fw * s, fh * s);
                                let q = inner(Rect { x: r.x + (r.w - w) / 2.0, y: r.y + (r.h - h) / 2.0, w, h });
                                cx.blit(app, &key, None, q.x, q.y, q.w, q.h, col);
                            }
                        } else {
                            let q = inner(r);
                            cx.blit(app, &key, None, q.x, q.y, q.w, q.h, col);
                        }
                    }
                    None => cx.fill(r.x, r.y, r.w, r.h, col),
                }
            }
            "RawImage" => {
                let col = mul(mul(color(&d["m_Color"]), tint), [1.0, 1.0, 1.0, alpha]);
                let key = node.image.clone().or_else(|| d["m_Texture"]["image"].as_str().map(|s| format!("ui/{s}.png")));
                if let Some(key) = key {
                    if let Some((iw, ih)) = cx.img_size(app, &key) {
                        // Fit inside, keeping the aspect ratio.
                        let s = (r.w / iw as f32).min(r.h / ih as f32);
                        let (w, h) = (iw as f32 * s, ih as f32 * s);
                        cx.blit(app, &key, None, r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0, w, h, col);
                    }
                }
            }
            "AdvUguiMessageWindowFaceIcon" => {
                if let Some(key) = node.image.clone() {
                    let (pw, ph) = app.e.pic_size(&key);
                    if let (Some([x, y, w, h]), Some((iw, ih)), true) = (app.e.face_rect, cx.img_size(app, &key), ph > 0.0) {
                        // Part of the picture, measured from its top left, fills the icon.
                        let k = (iw as f32 / pw.max(1.0), ih as f32 / ph.max(1.0));
                        let src = SRect::new((x * k.0) as i32, (y * k.1) as i32, ((w * k.0) as u32).max(1), ((h * k.1) as u32).max(1));
                        cx.blit(app, &key, Some(src), r.x, r.y, r.w, r.h, [1.0, 1.0, 1.0, alpha]);
                    } else if let Some((iw, ih)) = cx.img_size(app, &key) {
                        let s = (r.w / iw as f32).min(r.h / ih as f32);
                        let (w, h) = (iw as f32 * s, ih as f32 * s);
                        cx.blit(app, &key, None, r.x + (r.w - w) / 2.0, r.y + r.h - h, w, h, [1.0, 1.0, 1.0, alpha]);
                    }
                }
            }
            "SpriteRenderer" if !node.comps.iter().any(|m| m.kind == "Image") => {
                // A picture in the world, 100 pixels to a unit, about the node's origin.
                let anim = node.comps.iter().find(|a| a.kind == "Animator").and_then(|a| {
                    let f = a.data["frames"].as_array().filter(|f| !f.is_empty())?;
                    let k = cx.age / fnum(&a.data["length"]).max(0.01);
                    let k = if a.data["loop"].as_i64() == Some(1) { k.fract() } else { k.min(0.999) };
                    f[(k * f.len() as f32) as usize].as_str()
                });
                let Some(name) = anim.or(d["m_Sprite"]["sprite"].as_str()) else { continue };
                let key = format!("ui/{name}.png");
                let Some((iw, ih)) = cx.img_size(app, &key) else { continue };
                let [l, t, w, h, fw, fh] = app.ui.trims.get(name).copied().unwrap_or([0.0, 0.0, iw as f32, ih as f32, iw as f32, ih as f32]);
                let k = node.gscale / 100.0;
                let (x, y) = (r.x + r.w / 2.0 - fw * k / 2.0, r.y + r.h / 2.0 - fh * k / 2.0);
                cx.blit(app, &key, None, x + l * k, y + t * k, w * k, h * k, mul(color(&d["m_Color"]), [1.0, 1.0, 1.0, alpha]));
            }
            "TextMeshProUGUI" | "Text" | "UguiNovelText" => {
                let Some(mut st) = text_style(app, n) else { continue };
                st.color = mul(st.color, tint);
                st.size *= node.gscale;
                st.min *= node.gscale;
                if Some(n) == app.message_text {
                    let gl = app.e.glyphs.clone();
                    let shown = app.e.shown as usize;
                    app.text_end = cx.text(app, &gl, shown, r, &st, alpha);
                } else if let Some(t) = app.ui.text_of(n) {
                    let t = t.replace('\u{200b}', "");
                    if t.is_empty() {
                        continue;
                    }
                    let gl = utcore::text::parse(&t, &app.e.params);
                    cx.text(app, &gl, usize::MAX, r, &st, alpha);
                }
                break;
            }
            _ => {}
        }
    }
    cx.flip = false;
}

/// Message windows with isLinkPositionIconBrPage put the page icon's root at
/// the end of the text, using where the last frame's text ended.
fn link_icon(app: &mut App) {
    let Some((ex, ey)) = app.text_end else { return };
    let Some(mt) = app.message_text else { return };
    // The window that owns the message text.
    let mut w = app.ui.nodes[mt].parent;
    while let Some(n) = w {
        let c = app.ui.nodes[n].comps.iter().find(|c| c.kind.starts_with("AdvUguiMessageWindow") && c.data.get("iconBrPage").is_some());
        if let Some(c) = c {
            if c.data["isLinkPositionIconBrPage"].as_i64() != Some(1) {
                return;
            }
            // Both icons (page break and input wait) share the same rig.
            let icons: Vec<NodeId> = [c.data["iconBrPage"].clone(), c.data["iconWaitInput"].clone()].iter().filter_map(|r| app.ui.ref_node(r)).collect();
            for icon in icons {
                let wr = app.ui.nodes[icon].world;
                let (dx, dy) = (ex - wr.x - wr.w * 0.5, ey - wr.y - wr.h * 0.5);
                let mut stack = vec![icon];
                while let Some(k) = stack.pop() {
                    let nd = &mut app.ui.nodes[k];
                    nd.world.x += dx;
                    nd.world.y += dy;
                    stack.extend(nd.children.iter().copied());
                }
            }
            return;
        }
        w = app.ui.nodes[n].parent;
    }
}

fn canvases(app: &App) -> Vec<(i64, usize, NodeId)> {
    let mut out = Vec::new();
    let mut idx = 0;
    let mut stack: Vec<NodeId> = app.ui.roots.iter().rev().copied().collect();
    while let Some(n) = stack.pop() {
        if let Some(c) = app.ui.comp(n, "Canvas") {
            let top = app.ui.is_root_canvas(n) || c.data["m_OverrideSorting"].as_i64() == Some(1);
            if top {
                let order = c.data["m_SortingOrder"].as_i64().unwrap_or(0);
                out.push((order, idx, n));
                idx += 1;
            }
        }
        stack.extend(app.ui.nodes[n].children.iter().rev());
    }
    out.sort();
    out
}

/// Nodes of a canvas, without nested canvases that sort on their own.
fn canvas_nodes(app: &App, root: NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    fn walk(app: &App, n: NodeId, root: NodeId, out: &mut Vec<NodeId>) {
        let node = &app.ui.nodes[n];
        if !node.active || node.dead {
            return;
        }
        if n != root && app.ui.comp(n, "Canvas").is_some_and(|c| c.data["m_OverrideSorting"].as_i64() == Some(1)) {
            return;
        }
        out.push(n);
        for &k in &node.children {
            walk(app, k, root, out);
        }
    }
    // A stage prefab has no scene around it.
    if app.ui.visible(root) || app.ui.nodes[root].parent.is_none() {
        walk(app, root, root, &mut out);
    }
    out
}

/// Draw what is on the stage camera (`ui` false) or, up to `order`, on the UI camera.
fn draw_stage(cx: &mut Ctx, app: &mut App, items: &[StageItem]) {
    cx.canvas.set_clip_rect(None);
    for it in items {
        draw_item(cx, app, it);
    }
}

fn draw_item(cx: &mut Ctx, app: &mut App, it: &StageItem) {
    let (sw, sh) = (app.ui.width, app.ui.height);
    let zoom = app.e.zoom;
    let (zs, zo) = if it.ui { (1.0, [0.0; 2]) } else { (zoom.scale, zoom.offset()) };
    // From the stage (centre, y up), stretched and seen by the camera, to the canvas.
    let see = |x: f32, y: f32| {
        let x = it.about[0] + (x - it.about[0]) * it.stretch[0];
        let y = it.about[1] + (y - it.about[1]) * it.stretch[1];
        (sw / 2.0 + (x - zo[0]) * zs, sh / 2.0 - (y - zo[1]) * zs)
    };
    if it.key.starts_with("obj/") {
        let Some(&n) = app.objects.get(&it.key) else { return };
        // Units of the prefab, at 100 to a stage unit.
        app.ui.layout_alone(n, see(it.x, it.y), it.scale * 100.0 * it.stretch[0] * zs, it.alpha);
        cx.age = it.age;
        for k in canvas_nodes(app, n) {
            draw_node(cx, app, k);
        }
        cx.canvas.set_clip_rect(None);
        return;
    }
    let (w, h) = app.e.pic_size(&it.key);
    let (w, h) = (w * it.scale, h * it.scale);
    let al = it.align.to_ascii_lowercase();
    // Left and top edge.
    let x = if al.contains("left") { it.x - sw / 2.0 } else if al.contains("right") { it.x + sw / 2.0 - w } else { it.x - w / 2.0 };
    let y = if al.starts_with("bottom") { it.y - sh / 2.0 + h } else if al.starts_with("top") { it.y + sh / 2.0 } else { it.y + h / 2.0 };
    let (x0, y0) = see(x, y);
    let (x1, y1) = see(x + w, y - h);
    let r = Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
    if it.key.starts_with("vid/") {
        let Some(dst) = cx.r(r.x, r.y, r.w, r.h) else { return };
        if let Some(t) = cx.gfx.films.texture(&it.key) {
            t.set_blend_mode(BlendMode::Blend);
            t.set_alpha_mod((it.alpha * 255.0) as u8);
            let _ = cx.canvas.copy_ex(t, None, dst, 0.0, None, it.flip, false);
        }
        return;
    }
    let key = if app.e.sepia { format!("{}|sepia", it.key) } else { it.key.clone() };
    let grid = it.rule.as_ref().and_then(|u| {
        // The edge moves from the bright end of the rule to the dark one.
        let v = cx.gfx.rule(app, &u.key)?;
        Some(v.iter().map(|g| ((u.shown * (1.0 + u.vague) - (1.0 - g)) / u.vague).clamp(0.0, 1.0)).collect::<Vec<f32>>())
    });
    let Some(dst) = cx.r(r.x, r.y, r.w, r.h) else { return };
    let Some(img) = cx.gfx.image(app, &key) else { return };
    match grid {
        None => {
            img.tex.set_color_mod(255, 255, 255);
            img.tex.set_alpha_mod((it.alpha * 255.0) as u8);
            let _ = cx.canvas.copy_ex(&img.tex, None, dst, 0.0, None, it.flip, false);
        }
        Some(grid) => {
            img.tex.set_color_mod(255, 255, 255);
            let (nx, ny) = (RULE_GRID.0 as i32, RULE_GRID.1 as i32);
            let cut = |len: i32, i: i32, n: i32| (len as i64 * i as i64 / n as i64) as i32;
            let (iw, ih, dw, dh) = (img.w as i32, img.h as i32, dst.width() as i32, dst.height() as i32);
            for j in 0..ny {
                for i in 0..nx {
                    let a = grid[(j * nx + i) as usize] * it.alpha;
                    if a <= 0.0 {
                        continue;
                    }
                    let k = if it.flip { nx - 1 - i } else { i };
                    let (sx, sy) = (cut(iw, k, nx), cut(ih, j, ny));
                    let (dx, dy) = (cut(dw, i, nx), cut(dh, j, ny));
                    let src = SRect::new(sx, sy, (cut(iw, k + 1, nx) - sx).max(1) as u32, (cut(ih, j + 1, ny) - sy).max(1) as u32);
                    let to = SRect::new(dst.x() + dx, dst.y() + dy, (cut(dw, i + 1, nx) - dx).max(1) as u32, (cut(dh, j + 1, ny) - dy).max(1) as u32);
                    img.tex.set_alpha_mod((a * 255.0) as u8);
                    let _ = cx.canvas.copy_ex(&img.tex, src, to, 0.0, None, it.flip, false);
                }
            }
        }
    }
}

fn draw(cx: &mut Ctx, app: &mut App) {
    cx.canvas.set_draw_color(Color::RGB(0, 0, 0));
    cx.canvas.set_clip_rect(None);
    cx.canvas.clear();
    // Both of the original's cameras shake, so the UI moves with the stage.
    let shake = app.e.shake_offset();
    cx.off = (cx.off.0 + shake.0 * cx.scale, cx.off.1 + shake.1 * cx.scale);
    let items = if app.in_game() || app.e.running() { app.e.stage() } else { Vec::new() };
    let (mut over, under): (Vec<StageItem>, Vec<StageItem>) = items.into_iter().partition(|i| i.ui);
    over.reverse();
    let mut under = Some(under);
    let mut stage = |cx: &mut Ctx, app: &mut App| {
        let Some(items) = under.take() else { return };
        draw_stage(cx, app, &items);
        let f = app.e.fade_stage;
        if f.alpha > 0.0 {
            let c = f.color.map(|v| v as f32 / 255.0);
            let (w, h) = (app.ui.width, app.ui.height);
            cx.fill(0.0, 0.0, w, h, [c[0], c[1], c[2], f.alpha]);
        }
    };
    for (order, _, root) in canvases(app) {
        if !app.ui.nodes[root].name.contains("BackGround") {
            stage(cx, app);
            // Objects on the UI camera go between the canvases.
            while let Some(it) = over.pop_if(|i| i.order as i64 <= order) {
                draw_stage(cx, app, &[it]);
            }
        }
        for n in canvas_nodes(app, root) {
            draw_node(cx, app, n);
        }
    }
    stage(cx, app);
    over.reverse();
    draw_stage(cx, app, &over);
    cx.canvas.set_clip_rect(None);
    let f = app.e.fade_ui;
    if f.alpha > 0.0 && app.in_game() {
        let c = f.color.map(|v| v as f32 / 255.0);
        cx.fill(0.0, 0.0, app.ui.width, app.ui.height, [c[0], c[1], c[2], f.alpha]);
    }
    if app.title_fade > 0.0 && app.view == "UtageUguiTitle" {
        cx.fill(0.0, 0.0, app.ui.width, app.ui.height, [0.0, 0.0, 0.0, app.title_fade]);
    }
}

/// `bgm_file` is the track last put on the music channel.
fn play_audio(app: &mut App, mixer: &audio::Shared, cache: &mut HashMap<String, Arc<Vec<u8>>>, bgm_file: &mut String) {
    let sy = app.e.sys.clone();
    let cmds: Vec<AudioCmd> = app.e.audio.drain(..).collect();
    for c in cmds {
        match c {
            AudioCmd::Play { ch, file, volume, looped, fade_in, fade_out } => {
                // UT_AUDIO_LOG=1 traces playback for tests.
                if std::env::var_os("UT_AUDIO_LOG").is_some() {
                    eprintln!("AUDIO play {ch} {file} loop={looped} fade_out={fade_out} fade_in={fade_in}");
                }
                let data = match cache.get(&file) {
                    Some(d) => d.clone(),
                    None => match app.e.res.read(&file) {
                        Some(d) => {
                            let d = Arc::new(d);
                            if cache.len() > 24 {
                                cache.clear();
                            }
                            cache.insert(file.clone(), d.clone());
                            d
                        }
                        None => continue,
                    },
                };
                let chv = match ch.as_str() {
                    "bgm" => sy.bgm,
                    "se" => sy.se,
                    "ambience" => sy.ambience,
                    _ => sy.voice,
                };
                // SE may overlap: give each one its own channel name.
                let name = if ch == "se" { format!("se:{file}") } else { ch.clone() };
                let volume = volume * chv * sy.master * 2.0;
                if ch == "bgm" {
                    let same = *bgm_file == file;
                    audio::change(mixer, &name, data, volume, looped, same, fade_out, fade_in);
                    bgm_file.clone_from(&file);
                } else {
                    audio::play(mixer, &name, data, volume, 0.0, looped, 0);
                }
                if ch == "bgm" {
                    if let Ok(mut m) = mixer.lock() {
                        m.channels.retain(|k, _| !k.starts_with("bgmvol"));
                    }
                }
            }
            AudioCmd::Stop { ch, fade } => {
                let ms = (fade * 1000.0) as i64;
                if ch == "se" {
                    let names: Vec<String> = mixer.lock().map(|m| m.channels.keys().filter(|k| k.starts_with("se:")).cloned().collect()).unwrap_or_default();
                    for n in names {
                        audio::stop(mixer, &n, ms);
                    }
                } else {
                    audio::stop(mixer, &ch, ms);
                }
            }
        }
    }
    // Follow the config sliders.
    let bgm_vol = app.e.bgm.as_ref().map(|b| b.1).unwrap_or(1.0);
    audio::set_volume(mixer, "bgm", bgm_vol * sy.bgm * sy.master * 2.0);
}

fn now_string() -> String {
    let mut secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    // Local time: add the zone's offset from UTC.
    unsafe {
        let t = secs as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if !libc::localtime_r(&t, &mut tm).is_null() {
            secs += tm.tm_gmtoff as i64;
        }
    }
    // Civil date from days since 1970.
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!("{y}/{m:02}/{d:02} {:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Write a slot's thumbnail next to its save, or remove a stale one.
fn write_thumb(app: &App, dir: &std::path::Path, i: usize) {
    let path = dir.join(format!("thumb{i}.png"));
    match app.thumbs.get(&i) {
        Some((_, png)) => {
            let _ = std::fs::write(path, png);
        }
        None => {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Write the auto save (slot 0) and the system data to disk.
fn auto_save(app: &mut App, dir: &std::path::Path) {
    app.auto_save();
    for r in std::mem::take(&mut app.requests) {
        if let Request::SaveSlot(i) = r {
            app.set_slot_date(i, &now_string());
            if let Some(s) = app.slot_json(i) {
                let _ = std::fs::write(dir.join(format!("slot{i}.json")), s);
            }
            write_thumb(&app, dir, i);
        }
    }
    let _ = std::fs::write(dir.join("system.json"), app.system_json());
}

/// `open` opens the pack once more, for the threads that read videos.
pub fn run(sdl: &sdl2::Sdl, mut pak: lmcore::Pak, open: crate::film::Opener) -> Result<(), String> {
    let video = sdl.video()?;
    let mut fonts = Fonts { list: Vec::new() };
    let names: Vec<String> = pak.names().filter(|n| n.starts_with("fonts/")).cloned().collect();
    let mut sorted = names.clone();
    sorted.sort_by_key(|n| ["fonts/ja.otf", "fonts/sc.otf", "fonts/tc.otf", "fonts/ko.otf", "fonts/thsarabunnew.ttf"].iter().position(|x| x == n).unwrap_or(9));
    for n in sorted {
        if n.contains("bold") {
            continue;
        }
        if let Some(d) = pak.read(&n) {
            if let Ok(f) = fontdue::Font::from_bytes(d, fontdue::FontSettings::default()) {
                let short = n.trim_start_matches("fonts/").split('.').next().unwrap_or("").to_string();
                fonts.list.push((short, f));
            }
        }
    }
    if fonts.list.is_empty() {
        return Err("pack has no fonts".into());
    }
    let game: serde_json::Value = serde_json::from_slice(&pak.read("game.json").unwrap_or_default()).unwrap_or_default();
    let title = game["title"].as_str().unwrap_or("Utage").to_string();
    let id: String = game["project"].as_str().unwrap_or("game").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    // "VNPort" is the project's old name; kept so existing saves stay where they are.
    let save_dir = PathBuf::from(sdl2::filesystem::pref_path("VNPort", &id).map_err(|e| e.to_string())?);
    let mut app = App::new(Box::new(pak))?;
    if let Ok(s) = std::fs::read_to_string(save_dir.join("system.json")) {
        app.load_system_json(&s);
    }
    for i in 0..=200 {
        if let Ok(s) = std::fs::read_to_string(save_dir.join(format!("slot{i}.json"))) {
            app.load_slot_json(i, &s);
        }
        if let Ok(t) = std::fs::read(save_dir.join(format!("thumb{i}.png"))) {
            app.load_thumb(i, t);
        }
    }
    let (gw, gh) = (app.ui.width, app.ui.height);

    let mixer: audio::Shared = Arc::new(std::sync::Mutex::new(audio::MixerState { master: 1.0, ..Default::default() }));
    let audio_sub = sdl.audio()?;
    let spec = sdl2::audio::AudioSpecDesired { freq: Some(44100), channels: Some(2), samples: Some(2048) };
    let device = audio_sub
        .open_playback(None, &spec, |got| {
            mixer.lock().unwrap().out_rate = got.freq as u32;
            audio::Mixer { state: mixer.clone() }
        })
        .ok();
    if let Some(d) = &device {
        d.resume();
    }

    let (mut ww, mut wh) = (1280u32, 720u32);
    if let Ok(dm) = video.desktop_display_mode(0) {
        let s = ((dm.w as f32 * 0.85) / gw).min((dm.h as f32 * 0.85) / gh).min(1.0);
        ww = (gw * s) as u32;
        wh = (gh * s) as u32;
    }
    // UT_WINDOW=WxH fixes the window size (for screenshot comparisons).
    if let Some((w, h)) = std::env::var("UT_WINDOW").ok().and_then(|v| {
        let (a, b) = v.split_once('x')?;
        Some((a.parse().ok()?, b.parse().ok()?))
    }) {
        (ww, wh) = (w, h);
    }
    let mut wb = video.window(&title, ww, wh);
    wb.position_centered().resizable().allow_highdpi();
    app.desktop = !cfg!(target_os = "android") && std::env::var("UT_MOBILE").is_err();
    let full = if app.desktop { app.e.sys.fullscreen && std::env::var("UT_WINDOW").is_err() } else { !app.e.sys.show_bars };
    if full {
        wb.fullscreen_desktop();
    }
    let window = wb.build().map_err(|e| e.to_string())?;
    let mut canvas = window.into_canvas().accelerated().present_vsync().build().map_err(|e| e.to_string())?;
    let tc = canvas.texture_creator();
    let budget = if cfg!(target_os = "android") { 160 << 20 } else { 512 << 20 };
    let info = canvas.info();
    let max_tex = match (info.max_texture_width, info.max_texture_height) {
        (0, _) | (_, 0) => 2048,
        (a, b) => a.min(b),
    };
    let mut gfx = Gfx { tc, imgs: HashMap::new(), bytes: 0, budget, frame: 0, glyphs: HashMap::new(), atlases: HashMap::new(), max_tex, linear: app.linear, films: Films::new(open), rules: HashMap::new() };
    // The videos keep the HD colours of their sources.
    unsafe { sdl2::sys::SDL_SetYUVConversionMode(sdl2::sys::SDL_YUV_CONVERSION_MODE::SDL_YUV_CONVERSION_BT709) };
    let mut sounds: HashMap<String, Arc<Vec<u8>>> = HashMap::new();
    let mut bgm_file = String::new();
    let mut events = sdl.event_pump()?;
    let mut clock = crate::Clock::new(sdl.timer()?);
    let mut last = clock.now();
    let mut press: Option<(f32, f32)> = None;
    let mut editing: Option<(String, String)> = None;
    let text_util = video.text_input();
    let mut paused = false;
    let mut script: Option<std::collections::VecDeque<String>> =
        std::env::var("UT_SCRIPT").ok().map(|s| s.split(';').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect());
    let mut sc_wait = 0u32;
    let mut shot_to: Option<String> = None;
    let (mut play_left, mut play_started, mut play_stuck, mut play_pc) = (0u64, false, 0u32, usize::MAX);
    let mut play_seen: std::collections::HashSet<String> = Default::default();
    let mut play_sheet = String::new();
    let mut play_rev = false;

    'main: loop {
        clock.frame();
        let (ow, oh) = canvas.output_size()?;
        let scale = (ow as f32 / gw).min(oh as f32 / gh);
        let off = ((ow as f32 - gw * scale) / 2.0, (oh as f32 - gh * scale) / 2.0);
        let to_ui = |x: i32, y: i32| -> (f32, f32) {
            // Mouse coordinates are in window points; output may be in pixels.
            ((x as f32 - off.0) / scale, (y as f32 - off.1) / scale)
        };
        let (winw, _) = canvas.window().size();
        let dpi = ow as f32 / winw.max(1) as f32;
        let evs: Vec<Event> = events.poll_iter().collect();
        for ev in evs {
            match ev {
                Event::Quit { .. } => {
                    auto_save(&mut app, &save_dir);
                    break 'main;
                }
                Event::Window { win_event: WindowEvent::FocusLost, .. } if cfg!(target_os = "android") => paused = true,
                Event::Window { win_event: WindowEvent::FocusGained, .. } => paused = false,
                Event::AppWillEnterBackground { .. } => {
                    auto_save(&mut app, &save_dir);
                    paused = true;
                }
                Event::AppDidEnterForeground { .. } => paused = false,
                Event::MouseButtonDown { mouse_btn: MouseButton::Left, x, y, .. } => {
                    let (ux, uy) = to_ui((x as f32 * dpi) as i32, (y as f32 * dpi) as i32);
                    if let Some((p, cur)) = editing.take() {
                        text_util.stop();
                        app.text_entered(&p, &cur);
                        continue;
                    }
                    press = Some((ux, uy));
                    app.press(ux, uy);
                }
                Event::MouseMotion { x, y, mousestate, .. } if mousestate.left() => {
                    let (ux, uy) = to_ui((x as f32 * dpi) as i32, (y as f32 * dpi) as i32);
                    app.motion(ux, uy);
                }
                Event::MouseMotion { x, y, .. } if app.desktop => {
                    let (ux, uy) = to_ui((x as f32 * dpi) as i32, (y as f32 * dpi) as i32);
                    app.hover(ux, uy);
                }
                Event::MouseButtonUp { mouse_btn: MouseButton::Left, x, y, .. } => {
                    let (ux, uy) = to_ui((x as f32 * dpi) as i32, (y as f32 * dpi) as i32);
                    if press.take().is_some() {
                        app.click(ux, uy);
                    }
                }
                Event::MouseButtonUp { mouse_btn: MouseButton::Right, .. } => app.back(),
                Event::MouseWheel { y, .. } => {
                    let ms = events.mouse_state();
                    let (ux, uy) = to_ui((ms.x() as f32 * dpi) as i32, (ms.y() as f32 * dpi) as i32);
                    app.wheel(ux, uy, y as f32);
                }
                Event::TextInput { text, .. } => {
                    if let Some((_, cur)) = editing.as_mut() {
                        if cur.chars().count() < 12 {
                            cur.push_str(&text);
                        }
                    }
                }
                Event::KeyDown { keycode: Some(k), repeat, .. } => {
                    if let Some((p, cur)) = editing.as_mut() {
                        match k {
                            Keycode::Backspace => {
                                cur.pop();
                            }
                            Keycode::Return | Keycode::KpEnter => {
                                let (p, cur) = (p.clone(), cur.clone());
                                editing = None;
                                text_util.stop();
                                app.text_entered(&p, &cur);
                            }
                            _ => {}
                        }
                        continue;
                    }
                    match k {
                        Keycode::Escape | Keycode::AcBack => app.back(),
                        Keycode::Return | Keycode::Space | Keycode::KpEnter | Keycode::Down if !repeat => {
                            if app.in_game() {
                                app.e.tap();
                            }
                        }
                        Keycode::LCtrl | Keycode::RCtrl => app.e.skip = true,
                        _ => {}
                    }
                }
                Event::KeyUp { keycode: Some(Keycode::LCtrl | Keycode::RCtrl), .. } => app.e.skip = false,
                _ => {}
            }
        }
        // Test driver: UT_SCRIPT="wait 90; shot a.png; click 960 540; key back; quit".
        if let Some(sc) = script.as_mut() {
            if sc_wait > 0 {
                sc_wait -= 1;
            } else if play_left > 0 {
                // A `play` runs to its end before the next command.
            } else if let Some(cmd) = sc.pop_front() {
                let w: Vec<&str> = cmd.split_whitespace().collect();
                match w.as_slice() {
                    ["wait", n] => sc_wait = n.parse().unwrap_or(1),
                    ["click", x, y] => {
                        let (x, y) = (x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0));
                        app.press(x, y);
                        app.click(x, y);
                    }
                    ["tap"] => app.e.tap(),
                    // A swipe: press, move in steps, release (a touch drag on Android).
                    ["drag", x0, y0, x1, y1] => {
                        let f = |v: &str| v.parse::<f32>().unwrap_or(0.0);
                        let (x0, y0, x1, y1) = (f(x0), f(y0), f(x1), f(y1));
                        app.press(x0, y0);
                        for i in 1..=10 {
                            let t = i as f32 / 10.0;
                            app.motion(x0 + (x1 - x0) * t, y0 + (y1 - y0) * t);
                        }
                        app.click(x1, y1);
                    }
                    ["wheel", x, y, dy] => app.wheel(x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0), dy.parse().unwrap_or(0.0)),
                    ["name", rest @ ..] => {
                        if let Some((p, _)) = editing.take() {
                            text_util.stop();
                            app.text_entered(&p, &rest.join(" "));
                        }
                    }
                    ["back"] => app.back(),
                    // Unlock every CG and scene (testing only; not saved unless something saves).
                    // Name the node a click at (x, y) would reach, and its parents.
                    ["hit", x, y] => {
                        let (x, y) = (x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0));
                        let mut cur = app.ui.hit(x, y, &App::CLICKABLE);
                        let mut path = Vec::new();
                        while let Some(n) = cur {
                            let nd = &app.ui.nodes[n];
                            path.push(format!("{}{:?}", nd.name, nd.clip.map(|c| (c.y, c.y + c.h))));
                            cur = nd.parent;
                        }
                        eprintln!("HIT {x},{y}: {}", path.join(" < "));
                    }
                    // Each active scroll view: its rect, its content's extent and scroll.
                    ["scrolls"] => {
                        for (i, nd) in app.ui.nodes.iter().enumerate() {
                            let Some(c) = nd.comps.iter().find(|c| c.kind == "ScrollRect") else { continue };
                            if !nd.active || nd.dead { continue; }
                            if let Some(ct) = app.ui.ref_node(&c.data["m_Content"]) {
                                let w = nd.world;
                                let cw = app.ui.nodes[ct].world;
                                eprintln!("HIT scroll {i} {} view y={:.0} h={:.0} content y={:.0} h={:.0} ext={:?} scroll={:?}", nd.name, w.y, w.h, cw.y, cw.h, app.ui.content_extent(ct), app.ui.nodes[ct].scroll);
                            }
                        }
                    }
                    ["rects", prefix] => {
                        for (i, nd) in app.ui.nodes.iter().enumerate() {
                            if nd.name.starts_with(prefix) && nd.active && !nd.dead {
                                let w = nd.world;
                                eprintln!("HIT rect {i} {} x={:.0} y={:.0} w={:.0} h={:.0}", nd.name, w.x, w.y, w.w, w.h);
                            }
                        }
                    }
                    ["unlock"] => {
                        let sc = &app.e.scen;
                        let cg: Vec<String> = sc.texture_order.iter().filter(|l| sc.textures[*l].kind.eq_ignore_ascii_case("Event")).cloned().collect();
                        let scenes: Vec<String> = sc.scenes.iter().map(|s| s.label.clone()).collect();
                        eprintln!("UNLOCK {} cg, {} scenes", cg.len(), scenes.len());
                        app.e.sys.cg.extend(cg);
                        app.e.sys.scenes.extend(scenes);
                    }
                    ["skip", on] => app.e.skip = *on == "1",
                    // Play on its own for n frames: skip, default name, choices
                    // in an order that reaches every branch; stops at the title.
                    ["play", n, mode @ ..] => {
                        play_left = n.parse().unwrap_or(0);
                        play_started = false;
                        // "rev": prefer the last unseen choice, for the other branches.
                        play_rev = mode.first() == Some(&"rev");
                    }
                    // Start a label and run to its n-th stop (page or choice, counted as `uttrace`
                    // does), taking the given choices on the way. For screenshot comparisons.
                    ["goto", label, n, picks @ ..] => {
                        let mut picks = picks.iter().map(|p| p.parse::<usize>().unwrap_or(0));
                        app.start_game(label);
                        let (n, mut seen) = (n.parse().unwrap_or(1), 0usize);
                        for _ in 0..500_000 {
                            app.update(0.05);
                            match app.e.wait {
                                Wait::Page if app.e.typing => app.e.tap(),
                                Wait::Page => {
                                    seen += 1;
                                    if seen >= n {
                                        break;
                                    }
                                    app.e.tap();
                                }
                                Wait::Choice => {
                                    seen += 1;
                                    let Some(i) = picks.next().filter(|_| seen < n) else { break };
                                    app.pick_choice(i);
                                }
                                Wait::Idle => break,
                                _ => {}
                            }
                        }
                        eprintln!("GOTO stopped at {seen}");
                    }
                    ["set", name, v] => {
                        let v = match *v {
                            "TRUE" => utcore::expr::Val::Bool(true),
                            v => v.parse().map_or_else(|_| utcore::expr::Val::Str(v.into()), utcore::expr::Val::Num),
                        };
                        app.e.set_param(name, v);
                    }
                    // Let time pass at once.
                    ["sim", secs] => {
                        for _ in 0..(secs.parse::<f32>().unwrap_or(0.0) * 20.0) as u32 {
                            app.update(0.05);
                        }
                    }
                    // Print what a click at every step of a grid lands on.
                    ["hits", step] => {
                        let step = step.parse::<usize>().unwrap_or(40).max(1);
                        let mut got: HashMap<usize, (usize, usize, usize)> = HashMap::new();
                        for y in (0..1080).step_by(step) {
                            for x in (0..1920).step_by(step) {
                                if let Some(n) = app.ui.hit(x as f32, y as f32, &App::CLICKABLE) {
                                    got.entry(n).or_insert((x, y, 0)).2 += 1;
                                }
                            }
                        }
                        for n in 0..app.ui.nodes.len() {
                            let node = &app.ui.nodes[n];
                            if node.dead || !app.ui.visible(n) || !node.comps.iter().any(|c| c.enabled && App::CLICKABLE.contains(&c.kind.as_str())) {
                                continue;
                            }
                            let w = node.world;
                            if w.x + w.w <= 0.0 || w.x >= 1920.0 || w.y + w.h <= 0.0 || w.y >= 1080.0 {
                                continue;
                            }
                            let c = got.get(&n).map_or(0, |g| g.2);
                            eprintln!("HIT {} {c} {n} [{:.0} {:.0} {:.0} {:.0}] in {}", node.name, w.x, w.y, w.w, w.h, node.parent.map_or("", |p| app.ui.nodes[p].name.as_str()));
                        }
                    }
                    // Click a node by its name, wherever it is.
                    ["press", name] => {
                        let n = (0..app.ui.nodes.len()).rev().find(|&n| app.ui.nodes[n].name == *name && !app.ui.nodes[n].dead && app.ui.visible(n));
                        match n {
                            Some(n) => app.activate(n),
                            None => eprintln!("PRESS no {name}"),
                        }
                    }
                    // Tap on to the next page, choice or name entry.
                    // Go on from a row, by the number `dump` prints.
                    ["pc", n] => {
                        app.e.pc = n.parse().unwrap_or(0);
                        app.e.wait = Wait::None;
                    }
                    ["lang", name] => app.set_language(name),
                    ["next"] => {
                        app.e.tap();
                        for _ in 0..4000 {
                            app.update(0.05);
                            match app.e.wait {
                                Wait::Page if app.e.typing => app.e.tap(),
                                Wait::Page | Wait::Choice | Wait::NameInput | Wait::Idle => break,
                                _ => {}
                            }
                        }
                    }
                    ["shot", f] => shot_to = Some(f.to_string()),
                    ["dump"] => {
                        eprintln!("unknown={:?} objects={}", app.e.unknown, app.objects.len());
                        let st = app.e.stage();
                        let row = app.e.scen.rows.get(app.e.pc).map(|r| format!("{}:{} {} {:?}", r.sheet, r.line, r.cmd, r.args)).unwrap_or_default();
                        eprintln!(
                            "skip={} typing={} shown={} gl={} view={} wait={:?} pc={} row={} win={}/{} fade_ui={} fade_stage={} stage={:?} msg={:?}",
                            app.e.skip, app.e.typing, app.e.shown, app.e.glyphs.len(), app.view, app.e.wait, app.e.pc, row, app.e.window, app.e.window_on, app.e.fade_ui.alpha, app.e.fade_stage.alpha,
                            st.iter().map(|i| (i.key.clone(), i.alpha)).collect::<Vec<_>>(), app.message_text
                        );
                    }
                    ["canvases"] => {
                        for (o, _, r) in canvases(&app) {
                            let ns = canvas_nodes(&app, r);
                            eprintln!("canvas {} order={o} nodes={}", app.ui.nodes[r].name, ns.len());
                            for n in ns.iter().take(60) {
                                let nd = &app.ui.nodes[*n];
                                eprintln!("   {} {:?} a={} kinds={:?}", nd.name, nd.world, nd.alpha, nd.comps.iter().map(|c| c.kind.as_str()).collect::<Vec<_>>());
                            }
                        }
                    }
                    ["quit"] => break 'main,
                    _ => {}
                }
            }
        }
        let now = clock.now();
        let dt = ((now - last) as f32 / 1000.0).min(0.1);
        last = now;
        if paused {
            std::thread::sleep(std::time::Duration::from_millis(50));
            continue;
        }
        // A `play` run fast-forwards: several engine steps per frame.
        let steps = if play_left > 0 { 16 } else { 1 };
        for _ in 0..steps {
        if play_left > 0 {
            play_left -= 1;
            if app.in_game() {
                play_started = true;
                // Skip everything, read or not (a tap would end the skip).
                app.e.sys.skip_unread = true;
                app.e.skip = true;
                if let Some((p, _)) = editing.take() {
                    text_util.stop();
                    app.text_entered(&p, "");
                }
                if app.e.wait == Wait::Choice && !app.e.choices.is_empty() {
                    let cs = &app.e.choices;
                    let unseen = |c: &&utcore::engine::Choice| !play_seen.contains(&c.label);
                    // The chapter menu always goes in order; story choices may go in reverse.
                    let menu = cs.iter().any(|c| c.label.starts_with("*Epi"));
                    let i = if play_rev && !menu { cs.iter().rposition(|c| unseen(&c)) } else { cs.iter().position(|c| unseen(&c)) }.unwrap_or(cs.len() - 1);
                    let l = cs[i].label.clone();
                    eprintln!("PLAY choose {i}/{} {l}", cs.len());
                    play_seen.insert(l);
                    app.pick_choice(i);
                }
                let sheet = app.e.scen.rows.get(app.e.pc).map(|r| r.sheet.clone()).unwrap_or_default();
                if sheet != play_sheet {
                    play_sheet = sheet.clone();
                    eprintln!("PLAY sheet {play_sheet}");
                }
                if app.e.pc == play_pc {
                    play_stuck += 1;
                    if play_stuck == 600 {
                        eprintln!("PLAY stuck at {sheet}:{} wait {:?}", app.e.pc, app.e.wait);
                    }
                } else {
                    play_stuck = 0;
                    play_pc = app.e.pc;
                }
            } else if play_started {
                eprintln!("PLAY back at title, {} frames left", play_left);
                play_left = 0;
            }
        }
        app.update(dt);
        }
        let (mut want_shot, mut want_thumb) = (false, false);
        for r in std::mem::take(&mut app.requests) {
            match r {
                Request::Quit => {
                    auto_save(&mut app, &save_dir);
                    break 'main;
                }
                Request::Fullscreen(on) => {
                    let mode = if on { sdl2::video::FullscreenType::Desktop } else { sdl2::video::FullscreenType::Off };
                    let _ = canvas.window_mut().set_fullscreen(mode);
                    let _ = std::fs::write(save_dir.join("system.json"), app.system_json());
                }
                Request::SaveSystem => {
                    let _ = std::fs::write(save_dir.join("system.json"), app.system_json());
                }
                Request::SaveSlot(i) => {
                    app.set_slot_date(i, &now_string());
                    if let Some(s) = app.slot_json(i) {
                        let _ = std::fs::write(save_dir.join(format!("slot{i}.json")), s);
                    }
                    write_thumb(&app, &save_dir, i);
                    let _ = std::fs::write(save_dir.join("system.json"), app.system_json());
                }
                Request::TextInput { param, current } => {
                    text_util.start();
                    editing = Some((param, current));
                }
                Request::Screenshot => want_shot = true,
                Request::Thumb => want_thumb = true,
            }
        }
        // The name entry box shows what is being typed.
        // Utage's name input uses the legacy uGUI field; it starts empty.
        if let Some(field) = app.ui.find("InputField (Legacy)").or_else(|| app.ui.find("InputField")) {
            app.ui.nodes[field].active = editing.is_some();
            if let Some((_, cur)) = &editing {
                // A caret that blinks about twice a second.
                let caret = if (gfx.frame / 30) % 2 == 0 { "|" } else { "" };
                let shown = format!("{cur}{caret}");
                if let Some(t) = app.ui.find_in(field, "Text (Legacy)").or_else(|| app.ui.find_in(field, "Text")) {
                    app.ui.set_text(t, &shown);
                }
                if let Some(p) = app.ui.find_in(field, "Placeholder") {
                    app.ui.nodes[p].active = false;
                }
                app.ui.layout();
                if !app.desktop {
                    // Keep it clear of the on-screen keyboard.
                    let w = app.ui.nodes[field].world;
                    let up = w.y + w.h / 2.0 - app.ui.height * 0.18;
                    if up > 1.0 {
                        app.ui.nodes[field].rect.apos[1] += up;
                        app.ui.layout();
                    }
                }
            }
        }
        play_audio(&mut app, &mixer, &mut sounds, &mut bgm_file);
        audio::gc(&mixer);
        let films: Vec<(String, bool)> = if app.in_game() || app.e.running() {
            app.e.stage().into_iter().filter(|i| i.key.starts_with("vid/")).map(|i| (i.key, i.once)).collect()
        } else {
            Vec::new()
        };
        let Gfx { films: fl, tc, .. } = &mut gfx;
        fl.update(&films, dt, app.e.sys.bgm * app.e.sys.master * 2.0, app.e.res.as_mut(), tc, &mixer);
        gfx.frame += 1;
        link_icon(&mut app);
        let mut cx = Ctx { canvas: &mut canvas, gfx: &mut gfx, fonts: &fonts, scale, off, age: 0.0, flip: false };
        draw(&mut cx, &mut app);
        // The picture is 16:9; bars cover what the games park beside it.
        canvas.set_clip_rect(None);
        canvas.set_draw_color(Color::RGB(0, 0, 0));
        let (bx, by) = (off.0.round().max(0.0) as u32, off.1.round().max(0.0) as u32);
        for (x, y, w, h) in [(0, 0, bx, oh), (ow - bx, 0, bx, oh), (0, 0, ow, by), (0, oh - by, ow, by)] {
            if w > 0 && h > 0 {
                let _ = canvas.fill_rect(SRect::new(x as i32, y as i32, w, h));
            }
        }
        if want_shot {
            if let Ok(px) = canvas.read_pixels(None, PixelFormatEnum::ABGR8888) {
                let dir = save_dir.join("ScreenShot");
                let _ = std::fs::create_dir_all(&dir);
                let path = dir.join(format!("ScreenShot_{}.png", now_string().replace(['/', ':'], "").replace(' ', "_")));
                if let Some(png) = encode_png(ow, oh, &px) {
                    let _ = std::fs::write(&path, png);
                }
            }
        }
        if want_thumb {
            // A small copy of this frame for the save slot.
            if let Ok(px) = canvas.read_pixels(None, PixelFormatEnum::ABGR8888) {
                let (mut w, mut h, mut px) = (ow, oh, px);
                while w > 480 {
                    (w, h, px) = halve(w, h, &px);
                }
                app.thumb = encode_png(w, h, &px);
            }
        }
        if let Some(f) = shot_to.take() {
            if let Ok(px) = canvas.read_pixels(None, PixelFormatEnum::ABGR8888) {
                if let Ok(file) = std::fs::File::create(&f) {
                    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), ow, oh);
                    enc.set_color(png::ColorType::Rgba);
                    if let Ok(mut w) = enc.write_header() {
                        let _ = w.write_image_data(&px);
                    }
                }
            }
        }
        canvas.present();
        if app.e.wait == Wait::Idle && !app.in_game() && !app.dialog_open() {
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
    }
    let _ = std::fs::write(save_dir.join("system.json"), app.system_json());
    let _ = &mut fonts;
    Ok(())
}
