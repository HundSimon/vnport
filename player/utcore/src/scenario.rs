// SPDX-License-Identifier: GPL-3.0-or-later
//! The scenario sheets and setting tables of a packed game (scenario.json).

use serde::Deserialize;
use std::borrow::Cow;
use std::collections::HashMap;

/// Text columns, in the order the player indexes them. The Japanese text of
/// a scenario row is in its "Text" column. New languages go at the end.
pub const LANGS: [&str; 10] = [
    "Japanese",
    "English",
    "Spanish",
    "Swedish",
    "ChineseTraditional",
    "ChineseSimplified",
    "Korean",
    "Thai",
    "French",
    "Vietnamese",
];

pub fn lang_index(name: &str) -> Option<usize> {
    LANGS.iter().position(|l| l.eq_ignore_ascii_case(name))
}

/// One scenario row.
#[derive(Debug, Clone, Default)]
pub struct Row {
    pub sheet: String,
    pub line: u32,
    pub cmd: String,
    pub args: [String; 6],
    pub wait: String,
    pub page: String,
    /// Text per language (LANGS order); empty when the sheet has no column.
    pub text: Vec<String>,
}

impl Row {
    pub fn arg(&self, i: usize) -> &str {
        crate::audit::note(|| format!("arg {}.{}", crate::audit::cmd_key(&self.cmd), i));
        self.args[i - 1].trim()
    }
    pub fn argf(&self, i: usize) -> Option<f32> {
        self.arg(i).parse().ok()
    }
    pub fn has_text(&self) -> bool {
        self.text.iter().any(|t| !t.is_empty())
    }
    /// The text in a language, falling back to Japanese, then English.
    pub fn text_in(&self, lang: usize) -> &str {
        for i in [lang, 0, 1] {
            if let Some(t) = self.text.get(i) {
                if !t.is_empty() {
                    return t;
                }
            }
        }
        ""
    }
}

/// Every distinct string once; rows and patterns hold its number.
#[derive(Default)]
struct Pool {
    list: Vec<Box<str>>,
    ids: HashMap<Box<str>, u32>,
}

impl Pool {
    fn id(&mut self, s: &str) -> u32 {
        if let Some(&i) = self.ids.get(s) {
            return i;
        }
        let i = self.list.len() as u32;
        self.list.push(s.into());
        self.ids.insert(s.into(), i);
        i
    }
    fn get(&self, i: u32) -> &str {
        &self.list[i as usize]
    }
}

/// A row as kept in memory. A game may have half a million of them, most
/// without text, so `Rows` builds the `Row` that is asked for.
struct Packed {
    line: u32,
    sheet: u32,
    cmd: u32,
    args: [u32; 6],
    wait: u32,
    page: u32,
    /// Index into `Rows::spans`; `NO_TEXT` for a row without text.
    text: u32,
}

const NO_TEXT: u32 = u32::MAX;

/// All scenario rows, sheet after sheet.
#[derive(Default)]
pub struct Rows {
    pool: Pool,
    list: Vec<Packed>,
    /// Every text, end to end, and where each row's languages are in it.
    text: String,
    spans: Vec<[(u32, u32); LANGS.len()]>,
}

impl Rows {
    pub fn len(&self) -> usize {
        self.list.len()
    }
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
    pub fn get(&self, i: usize) -> Option<Row> {
        let p = self.list.get(i)?;
        let g = |i: u32| self.pool.get(i).to_string();
        let text = match self.spans.get(p.text as usize) {
            Some(s) => s.iter().map(|&(a, n)| self.text[a as usize..(a + n) as usize].to_string()).collect(),
            None => Vec::new(),
        };
        Some(Row { sheet: g(p.sheet), line: p.line, cmd: g(p.cmd), args: p.args.map(g), wait: g(p.wait), page: g(p.page), text })
    }
    pub fn iter(&self) -> impl Iterator<Item = Row> + '_ {
        (0..self.len()).filter_map(|i| self.get(i))
    }
    /// A row's sheet name and command, without building the row.
    pub fn sheet(&self, i: usize) -> &str {
        self.list.get(i).map_or("", |p| self.pool.get(p.sheet))
    }
    pub fn cmd(&self, i: usize) -> &str {
        self.list.get(i).map_or("", |p| self.pool.get(p.cmd))
    }
    fn push(&mut self, r: &Row) {
        let text = if r.has_text() {
            let mut span = [(0, 0); LANGS.len()];
            for (s, t) in span.iter_mut().zip(&r.text) {
                *s = (self.text.len() as u32, t.len() as u32);
                self.text.push_str(t);
            }
            self.spans.push(span);
            self.spans.len() as u32 - 1
        } else {
            NO_TEXT
        };
        let p = &mut self.pool;
        self.list.push(Packed {
            line: r.line,
            sheet: p.id(&r.sheet),
            cmd: p.id(&r.cmd),
            args: std::array::from_fn(|i| p.id(&r.args[i])),
            wait: p.id(&r.wait),
            page: p.id(&r.page),
            text,
        });
    }
    fn append(&mut self, o: Rows) {
        let ids: Vec<u32> = o.pool.list.iter().map(|s| self.pool.id(s)).collect();
        let m = |i: u32| ids[i as usize];
        let (at, texts) = (self.text.len() as u32, self.spans.len() as u32);
        self.text.push_str(&o.text);
        self.spans.extend(o.spans.iter().map(|s| s.map(|(a, n)| (a + at, n))));
        self.list.extend(o.list.iter().map(|p| Packed {
            line: p.line,
            sheet: m(p.sheet),
            cmd: m(p.cmd),
            args: p.args.map(m),
            wait: m(p.wait),
            page: m(p.page),
            text: if p.text == NO_TEXT { NO_TEXT } else { p.text + texts },
        }));
    }
    /// Loading is over: drop what only `push` needs.
    fn finish(&mut self) {
        self.pool.ids = HashMap::new();
        self.list.shrink_to_fit();
        self.text.shrink_to_fit();
        self.spans.shrink_to_fit();
    }
}

#[derive(Debug, Clone, Default)]
pub struct CharPattern {
    pub name_text: String,
    pub file: String,
    pub sub: String,
    pub file_type: String,
    pub icon_file: String,
    pub icon_sub: String,
    /// The part of the character's own picture that is its face: x and y from
    /// the bottom left, width, height.
    pub icon_rect: Option<[f32; 4]>,
    pub x: f32,
    pub y: f32,
    pub scale: f32,
}

/// A `CharPattern` with its strings in a pool.
struct PackedPattern {
    text: [u32; 6],
    icon_rect: Option<[f32; 4]>,
    x: f32,
    y: f32,
    scale: f32,
}

/// The patterns of one character. The pattern "" is the first one.
#[derive(Default)]
struct Patterns {
    first: u32,
    map: HashMap<u32, PackedPattern>,
}

#[derive(Debug, Clone, Default)]
pub struct TextureDef {
    pub kind: String,
    pub file: String,
    pub file_type: String,
    pub sub: String,
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    pub thumbnail: String,
    pub cg_category: String,
    /// A video that stops on its last frame.
    pub once: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SoundDef {
    pub kind: String,
    pub title: String,
    pub file: String,
    pub volume: f32,
    pub intro: f32,
}

#[derive(Debug, Clone, Default)]
pub struct LayerDef {
    pub name: String,
    pub kind: String,
    pub x: f32,
    pub y: f32,
    pub order: i32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub align: String,
    pub flip_x: bool,
    /// Drawn by the UI camera, among the UI's canvases, and not zoomed.
    pub ui: bool,
}

#[derive(Debug, Clone)]
pub struct ParamDef {
    pub name: String,
    pub kind: String,
    pub value: String,
    pub scope: String,
}

#[derive(Debug, Clone, Default)]
pub struct GalleryScene {
    pub label: String,
    pub title: Vec<String>,
    pub thumbnail: String,
}

#[derive(Default)]
pub struct Scenario {
    pub rows: Rows,
    pub labels: HashMap<String, usize>,
    pool: Pool,
    chars: HashMap<String, Patterns>,
    pub textures: HashMap<String, TextureDef>,
    pub texture_order: Vec<String>,
    pub sounds: HashMap<String, SoundDef>,
    pub sound_order: Vec<String>,
    pub layers: Vec<LayerDef>,
    pub params: Vec<ParamDef>,
    pub localize: HashMap<String, Vec<String>>,
    pub scenes: Vec<GalleryScene>,
}

/// A cell, borrowed from the file where it has no escapes.
#[derive(Deserialize)]
struct Cell<'a>(#[serde(borrow)] Cow<'a, str>);

#[derive(Deserialize)]
struct Sheet<'a> {
    #[serde(borrow)]
    header: Vec<Cell<'a>>,
    /// Line, commented out, cells.
    rows: Vec<(u32, u32, Vec<Cell<'a>>)>,
}

impl<'a> Sheet<'a> {
    fn col(&self, name: &str) -> Option<usize> {
        self.header.iter().position(|h| h.0 == name)
    }
    fn get<'b>(&self, cells: &'b [Cell<'a>], name: &str) -> &'b str {
        cell(cells, self.col(name))
    }
}

fn cell<'b>(cells: &'b [Cell], col: Option<usize>) -> &'b str {
    col.and_then(|i| cells.get(i)).map_or("", |c| &c.0)
}

/// Reads the sheets one at a time, so only one is ever in memory unpacked.
struct Loader<'s>(&'s mut Vec<(String, Scenario)>, &'s mut Scenario);

impl<'de> serde::de::Visitor<'de> for Loader<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("the sheets of a scenario")
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut m: A) -> Result<(), A::Error> {
        while let Some(name) = m.next_key::<String>()? {
            let sh: Sheet<'de> = m.next_value()?;
            match name.as_str() {
                "Character" => self.1.load_chars(&sh),
                "Texture" => self.1.load_textures(&sh),
                "Sound" => self.1.load_sounds(&sh),
                "Layer" => self.1.load_layers(&sh),
                "Param" => self.1.load_params(&sh),
                "Localize" => self.1.load_localize(&sh),
                "SceneGallery" => self.1.load_scenes(&sh),
                _ => {}
            }
            if sh.col("Command").is_some() {
                let mut one = Scenario::default();
                one.load_scenario(&name, &sh);
                self.0.push((name, one));
            }
        }
        Ok(())
    }
}

impl<'de> serde::de::DeserializeSeed<'de> for Loader<'_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_map(self)
    }
}

/// The file: `{"sheets": {...}, ...}`.
struct Book<'s>(&'s mut Vec<(String, Scenario)>, &'s mut Scenario);

impl<'de> serde::de::Visitor<'de> for Book<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a scenario file")
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut m: A) -> Result<(), A::Error> {
        while let Some(k) = m.next_key::<String>()? {
            if k == "sheets" {
                m.next_value_seed(Loader(&mut *self.0, &mut *self.1))?;
            } else {
                m.next_value::<serde::de::IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

fn num(s: &str, def: f32) -> f32 {
    s.trim().parse().unwrap_or(def)
}

/// Strip a file name to the key the pack uses: no extension, lower case.
pub fn file_key(name: &str) -> String {
    let n = name.trim();
    let n = match n.rfind('.') {
        Some(i) if i > 0 && n.len() - i <= 7 => &n[..i],
        _ => n,
    };
    n.to_lowercase()
}

impl Scenario {
    pub fn load(json: &[u8]) -> Result<Scenario, String> {
        let mut s = Scenario::default();
        let mut sheets = Vec::new();
        serde::Deserializer::deserialize_map(&mut serde_json::Deserializer::from_slice(json), Book(&mut sheets, &mut s)).map_err(|e| format!("scenario.json: {e}"))?;
        // Saves hold row numbers, so the sheets always go in the same order.
        sheets.sort_by(|a, b| a.0.cmp(&b.0));
        for (_, one) in sheets {
            let base = s.rows.len();
            let mut labels: Vec<_> = one.labels.into_iter().collect();
            labels.sort_by_key(|l| l.1);
            for (l, i) in labels {
                s.labels.entry(l).or_insert(base + i);
            }
            s.rows.append(one.rows);
        }
        s.rows.finish();
        Ok(s)
    }

    fn load_scenario(&mut self, name: &str, sh: &Sheet) {
        // A sheet name is a label of its own.
        self.labels.entry(format!("*{name}")).or_insert(self.rows.len());
        let text_cols: Vec<Option<usize>> =
            LANGS.iter().map(|l| if *l == "Japanese" { sh.col("Text") } else { sh.col(l) }).collect();
        let arg_cols: [Option<usize>; 6] = std::array::from_fn(|i| sh.col(&format!("Arg{}", i + 1)));
        let (cmd_col, wait_col, page_col) = (sh.col("Command"), sh.col("WaitType"), sh.col("PageCtrl"));
        for (line, comment, cells) in &sh.rows {
            if *comment != 0 {
                continue;
            }
            let cmd = cell(cells, cmd_col).trim();
            if cmd.starts_with("//") {
                continue;
            }
            let mut row = Row { sheet: name.to_string(), line: *line, cmd: cmd.to_string(), ..Default::default() };
            for i in 0..6 {
                row.args[i] = cell(cells, arg_cols[i]).to_string();
            }
            row.wait = cell(cells, wait_col).trim().to_string();
            row.page = cell(cells, page_col).trim().to_string();
            row.text = text_cols.iter().map(|c| cell(cells, *c).to_string()).collect();
            if row.cmd.is_empty() && row.args.iter().all(|a| a.is_empty()) && !row.has_text() && row.page.is_empty() {
                continue;
            }
            if let Some(label) = cmd.strip_prefix('*') {
                self.labels.entry(format!("*{label}")).or_insert(self.rows.len());
            }
            self.rows.push(&row);
        }
        self.rows.push(&Row { sheet: name.to_string(), cmd: "EndScenario".into(), ..Default::default() });
    }

    fn load_chars(&mut self, sh: &Sheet) {
        let mut cur = String::new();
        for (_, comment, c) in &sh.rows {
            if *comment != 0 {
                continue;
            }
            let name = sh.get(c, "CharacterName").trim();
            if !name.is_empty() {
                cur = name.to_string();
            }
            if cur.is_empty() {
                continue;
            }
            let pat = self.pool.id(sh.get(c, "Pattern").trim());
            let ps = self.chars.entry(cur.clone()).or_insert_with(|| Patterns { first: pat, ..Default::default() });
            let mut text = ["NameText", "FileName", "SubFileName", "FileType", "Icon", "IconSubFileName"].map(|k| self.pool.id(sh.get(c, k).trim()));
            text[0] = self.pool.id(sh.get(c, "NameText"));
            // A pattern without a name has the character's.
            if sh.get(c, "NameText").is_empty() {
                if let Some(p) = ps.map.get(&ps.first) {
                    text[0] = p.text[0];
                }
            }
            let rect: Vec<f32> = sh.get(c, "IconRect").split(',').filter_map(|v| v.trim().parse().ok()).collect();
            let def = PackedPattern {
                text,
                icon_rect: rect.try_into().ok(),
                x: num(sh.get(c, "X"), 0.0),
                y: num(sh.get(c, "Y"), 0.0),
                scale: num(sh.get(c, "Scale"), 1.0),
            };
            ps.map.insert(pat, def);
        }
    }

    fn load_textures(&mut self, sh: &Sheet) {
        for (_, comment, c) in &sh.rows {
            let label = sh.get(c, "Label").trim();
            if *comment != 0 || label.is_empty() {
                continue;
            }
            self.texture_order.push(label.to_string());
            self.textures.insert(
                label.to_string(),
                TextureDef {
                    kind: sh.get(c, "Type").trim().to_string(),
                    file: sh.get(c, "FileName").trim().to_string(),
                    file_type: sh.get(c, "FileType").trim().to_string(),
                    sub: sh.get(c, "SubFileName").trim().to_string(),
                    x: num(sh.get(c, "X"), 0.0),
                    y: num(sh.get(c, "Y"), 0.0),
                    scale: num(sh.get(c, "Scale"), 1.0),
                    thumbnail: sh.get(c, "Thumbnail").trim().to_string(),
                    cg_category: sh.get(c, "CgCategolly").trim().to_string(),
                    once: sh.get(c, "Loop").trim().eq_ignore_ascii_case("FALSE"),
                },
            );
        }
    }

    fn load_sounds(&mut self, sh: &Sheet) {
        for (_, comment, c) in &sh.rows {
            let label = sh.get(c, "Label").trim();
            if *comment != 0 || label.is_empty() {
                continue;
            }
            self.sound_order.push(label.to_string());
            self.sounds.insert(
                label.to_string(),
                SoundDef {
                    kind: sh.get(c, "Type").trim().to_string(),
                    title: sh.get(c, "Title").trim().to_string(),
                    file: sh.get(c, "FileName").trim().to_string(),
                    volume: num(sh.get(c, "Volume"), 1.0),
                    intro: num(sh.get(c, "IntroTime"), 0.0),
                },
            );
        }
    }

    fn load_layers(&mut self, sh: &Sheet) {
        for (_, comment, c) in &sh.rows {
            let name = sh.get(c, "LayerName").trim();
            if *comment != 0 || name.is_empty() {
                continue;
            }
            self.layers.push(LayerDef {
                name: name.to_string(),
                kind: sh.get(c, "Type").trim().to_string(),
                x: num(sh.get(c, "X"), 0.0),
                y: num(sh.get(c, "Y"), 0.0),
                order: num(sh.get(c, "Order"), 0.0) as i32,
                scale_x: num(sh.get(c, "ScaleX"), 1.0),
                scale_y: num(sh.get(c, "ScaleY"), 1.0),
                align: sh.get(c, "Align").trim().to_string(),
                flip_x: sh.get(c, "FlipX").trim().eq_ignore_ascii_case("TRUE"),
                ui: sh.get(c, "LayerMask").trim() == "UI",
            });
        }
    }

    fn load_params(&mut self, sh: &Sheet) {
        for (_, comment, c) in &sh.rows {
            let name = sh.get(c, "Label").trim();
            if *comment != 0 || name.is_empty() {
                continue;
            }
            self.params.push(ParamDef {
                name: name.to_string(),
                kind: sh.get(c, "Type").trim().to_string(),
                value: sh.get(c, "Value").to_string(),
                scope: sh.get(c, "FileType").trim().to_string(),
            });
        }
    }

    fn load_localize(&mut self, sh: &Sheet) {
        for (_, comment, c) in &sh.rows {
            let key = sh.get(c, "Key").trim();
            if *comment != 0 || key.is_empty() {
                continue;
            }
            let vals = LANGS.iter().map(|l| sh.get(c, l).to_string()).collect();
            self.localize.insert(key.to_string(), vals);
        }
    }

    fn load_scenes(&mut self, sh: &Sheet) {
        for (_, comment, c) in &sh.rows {
            let label = sh.get(c, "ScenarioLabel").trim();
            if *comment != 0 || label.is_empty() {
                continue;
            }
            let mut title: Vec<String> = LANGS.iter().map(|l| sh.get(c, &format!("Title{l}")).to_string()).collect();
            title[0] = sh.get(c, "Title").to_string();
            self.scenes.push(GalleryScene { label: label.to_string(), title, thumbnail: sh.get(c, "Thumbnail").trim().to_string() });
        }
    }

    /// A localized string: the Localize sheet by key, else the key itself.
    pub fn loc<'a>(&'a self, key: &'a str, lang: usize) -> &'a str {
        match self.localize.get(key) {
            Some(v) => {
                for i in [lang, 1, 0] {
                    if let Some(t) = v.get(i) {
                        if !t.is_empty() {
                            return t;
                        }
                    }
                }
                key
            }
            None => key,
        }
    }

    pub fn label(&self, name: &str) -> Option<usize> {
        let n = name.trim();
        if n.starts_with('*') {
            self.labels.get(n).copied()
        } else {
            self.labels.get(&format!("*{n}")).copied()
        }
    }

    pub fn char_pattern(&self, name: &str, pattern: &str) -> Option<CharPattern> {
        let ps = self.chars.get(name)?;
        let first = ps.map.get(&ps.first);
        let p = if pattern.is_empty() {
            first
        } else {
            // A few rows name an expression the sheet lacks; the original shows the default one.
            let known = self.pool.ids.get(pattern).and_then(|i| ps.map.get(i));
            known.or(if pattern == "Off" { None } else { first })
        }?;
        let g = |i: usize| self.pool.get(p.text[i]).to_string();
        Some(CharPattern {
            name_text: g(0),
            file: g(1),
            sub: g(2),
            file_type: g(3),
            icon_file: g(4),
            icon_sub: g(5),
            icon_rect: p.icon_rect,
            x: p.x,
            y: p.y,
            scale: p.scale,
        })
    }
}
