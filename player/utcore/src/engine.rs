// SPDX-License-Identifier: GPL-3.0-or-later
//! The scenario player: runs rows, keeps the stage, message and sound state.
//!
//! The engine has no platform code. The frontend calls `update` with the
//! elapsed time, forwards taps and keys, draws `stage()` and the UI tree, and
//! plays the `AudioCmd`s it drains from `audio`.

use crate::expr::{self, Params, Val};
use crate::scenario::{file_key, Row, Scenario};
use crate::stage::{noise, LayerState, Motion, Pic, Slot, StageItem, Tween, Zoom};
use crate::text::{self, Glyph};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

/// Read access to the game pack.
pub trait Res {
    fn read(&mut self, name: &str) -> Option<Vec<u8>>;
    fn names(&self) -> Vec<String>;
}

impl Res for lmcore::Pak {
    fn read(&mut self, name: &str) -> Option<Vec<u8>> {
        lmcore::Pak::read(self, name)
    }
    fn names(&self) -> Vec<String> {
        lmcore::Pak::names(self).cloned().collect()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum AudioCmd {
    /// Play on a channel ("bgm", "se", "ambience", "voice"); loops if `looped`. Music that is playing
    /// fades out over `fade_out` seconds before the new track starts.
    Play { ch: String, file: String, volume: f32, looped: bool, fade_in: f32, fade_out: f32 },
    Stop { ch: String, fade: f32 },
}

/// A Dicing file: pictures cut into cells, most of them shared.
#[derive(Debug, Clone, Deserialize)]
pub struct Dice {
    pub cell: u32,
    pub pad: u32,
    pub patterns: BTreeMap<String, DicePattern>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DicePattern {
    pub atlas: String,
    pub w: u32,
    pub h: u32,
    pub cells: Vec<i32>,
    /// The number of the cell that is empty.
    #[serde(default = "no_cell")]
    pub clear: i32,
}

fn no_cell() -> i32 {
    -1
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Wait {
    None,
    Time(f32),
    /// A message page is shown; waiting for a tap.
    Page,
    /// A `Next` row is typing out; the script goes on by itself once it has.
    Typing,
    Choice,
    Fade,
    /// Pictures are moving or the camera is zooming.
    Motion,
    NameInput,
    /// Not running (title screen, galleries).
    Idle,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Choice {
    pub label: String,
    pub text: String,
    pub prefab: String,
    pub x: Option<f32>,
    pub y: Option<f32>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Fade {
    pub alpha: f32,
    pub from: f32,
    pub to: f32,
    pub t: f32,
    pub len: f32,
    pub color: [u8; 3],
}

impl Fade {
    fn step(&mut self, dt: f32) -> bool {
        if self.len <= 0.0 || self.t >= self.len {
            self.alpha = self.to;
            return false;
        }
        self.t = (self.t + dt).min(self.len);
        self.alpha = self.from + (self.to - self.from) * (self.t / self.len);
        self.t < self.len
    }
}

/// Saved per slot: enough to rebuild the scene at a page start.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub row: usize,
    pub params: Params,
    pub layers: BTreeMap<String, LayerState>,
    pub bgm: Option<(String, f32)>,
    pub window: String,
    pub window_on: bool,
    pub menu_on: bool,
    pub gui: BTreeMap<String, GuiMod>,
    pub sepia: bool,
    pub text: String,
    pub name: String,
    pub date: String,
    #[serde(default)]
    pub sheet: String,
    #[serde(default)]
    pub zoom: Zoom,
    /// An event picture is up: characters are not drawn.
    #[serde(default)]
    pub event: bool,
    /// The chapter progress is on show.
    #[serde(default)]
    pub progress: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GuiMod {
    pub active: Option<bool>,
    pub size: Option<[f32; 2]>,
    /// Either axis may be left as it was.
    pub pos: Option<[Option<f32>; 2]>,
}

/// Settings and unlocks shared by every save (Utage's "system save").
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct System {
    pub read: BTreeSet<usize>,
    pub cg: BTreeSet<String>,
    pub scenes: BTreeSet<String>,
    pub params: Params,
    pub lang: String,
    pub master: f32,
    pub bgm: f32,
    pub se: f32,
    pub ambience: f32,
    pub voice: f32,
    pub msg_speed: f32,
    pub auto_speed: f32,
    pub window_alpha: f32,
    pub skip_unread: bool,
    pub stop_skip_choice: bool,
    #[serde(default)]
    pub first_run_done: bool,
    /// Desktop full screen, and the mouse wheel for backlog/next page.
    #[serde(default)]
    pub fullscreen: bool,
    /// Phones only: keep the system bars in view (full screen is off).
    #[serde(default)]
    pub show_bars: bool,
    #[serde(default = "yes")]
    pub mouse_wheel: bool,
    /// Small things the game's own screens remember.
    #[serde(default)]
    pub prefs: BTreeMap<String, String>,
}

fn yes() -> bool {
    true
}

impl Default for System {
    fn default() -> Self {
        System {
            read: BTreeSet::new(),
            cg: BTreeSet::new(),
            scenes: BTreeSet::new(),
            params: Params::new(),
            lang: "English".into(),
            master: 0.25,
            bgm: 0.5,
            se: 0.5,
            ambience: 0.5,
            voice: 0.5,
            msg_speed: 0.5,
            auto_speed: 0.5,
            window_alpha: 0.0,
            skip_unread: true,
            stop_skip_choice: true,
            first_run_done: false,
            fullscreen: false,
            show_bars: false,
            mouse_wheel: true,
            prefs: BTreeMap::new(),
        }
    }
}

pub struct Log {
    pub name: String,
    pub text: String,
}

pub struct Engine {
    pub scen: Scenario,
    pub res: Box<dyn Res>,
    pub lang: usize,
    pub params: Params,
    pub sys: System,
    pub pc: usize,
    pub wait: Wait,
    pub layers: BTreeMap<String, LayerState>,
    pub bg_layer: String,
    pub fade_ui: Fade,
    pub fade_stage: Fade,
    pub zoom: Zoom,
    pub event: bool,
    pub shake: f32,
    pub sepia: bool,
    pub window: String,
    pub window_on: bool,
    pub menu_on: bool,
    pub name: String,
    pub face: Option<String>,
    /// The part of the `face` picture that is the face: x and y from the
    /// bottom left, width, height. None = all of it.
    pub face_rect: Option<[f32; 4]>,
    pub glyphs: Vec<Glyph>,
    /// Characters of `glyphs` shown so far.
    pub shown: f32,
    pub typing: bool,
    pub(crate) clear_next: bool,
    /// The rows behind the page text and behind the speaker's name, so both can be
    /// re-read when the language changes.
    page_rows: Vec<Row>,
    speaker_row: Option<Row>,
    /// The window was changed or hidden since the last text: show it empty-less (hidden).
    pub stale: bool,
    pub choices: Vec<Choice>,
    if_stack: Vec<(bool, bool)>,
    pub audio: Vec<AudioCmd>,
    pub bgm: Option<(String, f32)>,
    pub backlog: VecDeque<Log>,
    pub gui: BTreeMap<String, GuiMod>,
    pub skip: bool,
    pub auto: bool,
    auto_t: f32,
    pub page_snap: Option<Snapshot>,
    /// Set while a scene from the scene gallery is replaying.
    pub replay: bool,
    pub ended: bool,
    pub messages: Vec<(String, String, String)>,
    /// The script has the chapter progress on show.
    pub progress: bool,
    pub start_label: String,
    keys: HashMap<String, Vec<String>>,
    dice: HashMap<String, Dice>,
    pub sizes: HashMap<String, (f32, f32)>,
    /// Pictures with nothing in them; not worth drawing.
    blank: BTreeSet<String>,
    /// Wipe pictures by lowercase name.
    pub rules: std::collections::HashMap<String, String>,
    pub unknown: BTreeSet<String>,
    /// When set, every executed row is appended as (index, line, command); for tracing.
    pub trace_rows: Option<Vec<(usize, u32, String)>>,
    pub max_log: usize,
}

const SECS_PER_CHAR_MAX: f32 = 0.1;
/// How long a Shake lasts and how far it throws the picture (screen pixels).
pub const SHAKE_SECS: f32 = 1.0;
pub const SHAKE_PIXELS: f32 = 30.0;

/// File an entry under its name and, for pictures in sub folders, "folder/name".
fn index(keys: &mut HashMap<String, Vec<String>>, stem: &str, entry: &str) {
    let mut parts = stem.rsplit('/');
    let base = parts.next().unwrap_or(stem);
    keys.entry(base.to_string()).or_default().push(entry.to_string());
    if let Some(d) = parts.next() {
        keys.entry(format!("{d}/{base}")).or_default().push(entry.to_string());
    }
}

impl Engine {
    pub fn new(mut res: Box<dyn Res>) -> Result<Engine, String> {
        let raw = res.read("scenario.json").ok_or("pack has no scenario.json")?;
        let scen = Scenario::load(&raw)?;
        drop(raw);
        // Index the pack by file stem for the graphic and sound tables.
        let mut keys: HashMap<String, Vec<String>> = HashMap::new();
        for n in res.names() {
            let stem = n
                .strip_suffix(".png")
                .filter(|_| n.starts_with("img/"))
                .or_else(|| n.strip_suffix(".json").filter(|_| n.starts_with("dice/") || n.starts_with("vid/")))
                .or_else(|| n.strip_suffix(".ogg").filter(|_| n.starts_with("snd/")));
            if let Some(stem) = stem {
                // Videos have three files; their key names them all.
                index(&mut keys, stem, if n.starts_with("vid/") { stem } else { &n });
            }
        }
        let bg_layer = scen
            .layers
            .iter()
            .find(|l| l.kind.eq_ignore_ascii_case("Bg"))
            .map(|l| l.name.clone())
            .unwrap_or_else(|| "BG".into());
        let mut e = Engine {
            scen,
            res,
            lang: 1,
            params: Params::new(),
            sys: System::default(),
            pc: 0,
            wait: Wait::Idle,
            layers: BTreeMap::new(),
            bg_layer,
            fade_ui: Fade::default(),
            fade_stage: Fade::default(),
            zoom: Zoom::default(),
            event: false,
            shake: 0.0,
            sepia: false,
            window: "MessageWindow".into(),
            window_on: false,
            menu_on: true,
            name: String::new(),
            face: None,
            face_rect: None,
            glyphs: Vec::new(),
            shown: 0.0,
            typing: false,
            clear_next: true,
            page_rows: Vec::new(),
            speaker_row: None,
            stale: true,
            choices: Vec::new(),
            if_stack: Vec::new(),
            audio: Vec::new(),
            bgm: None,
            backlog: VecDeque::new(),
            gui: BTreeMap::new(),
            skip: false,
            auto: false,
            auto_t: 0.0,
            page_snap: None,
            progress: false,
            replay: false,
            ended: false,
            messages: Vec::new(),
            start_label: "Start".into(),
            keys,
            dice: HashMap::new(),
            sizes: HashMap::new(),
            blank: BTreeSet::new(),
            rules: Default::default(),
            unknown: BTreeSet::new(),
            trace_rows: None,
            max_log: 100,
        };
        e.reset_params();
        Ok(e)
    }

    /// Parameters at the start of a new game (system ones are kept).
    pub fn reset_params(&mut self) {
        self.params.clear();
        for p in &self.scen.params {
            let v = Val::parse_typed(&p.kind, &p.value);
            if p.scope.eq_ignore_ascii_case("System") {
                let cur = self.sys.params.get(&p.name).cloned().unwrap_or(v);
                self.sys.params.insert(p.name.clone(), cur.clone());
                self.params.insert(p.name.clone(), cur);
            } else {
                self.params.insert(p.name.clone(), v);
            }
        }
        self.params.insert("paramLanguage".into(), Val::Str(self.sys.lang.clone()));
    }

    pub fn set_language(&mut self, name: &str) {
        if let Some(i) = crate::scenario::lang_index(name) {
            self.lang = i;
            self.sys.lang = crate::scenario::LANGS[i].to_string();
            self.params.insert("paramLanguage".into(), Val::Str(self.sys.lang.clone()));
            self.remake_page();
        }
    }

    /// Re-read the page and speaker on screen in the current language. The backlog
    /// and choices keep the text they were made with, as in the original.
    fn remake_page(&mut self) {
        if let Some(row) = self.speaker_row.clone() {
            self.speak(&row);
        }
        if self.page_rows.is_empty() {
            return;
        }
        let all = self.shown as usize >= self.glyphs.len();
        self.glyphs.clear();
        for row in &self.page_rows {
            self.glyphs.extend(text::parse(row.text_in(self.lang), &self.params));
            if row.page.eq_ignore_ascii_case("br") {
                self.glyphs.push(Glyph { ch: '\n', style: Default::default() });
            }
        }
        let len = self.glyphs.len() as f32;
        self.shown = if all { len } else { self.shown.min(len) };
    }

    // ---- resources ----

    /// Find a pack entry for a file named in a setting sheet.
    pub fn find(&self, file: &str, folders: &[&str]) -> Option<String> {
        let key = file_key(file);
        let base = key.rsplit('/').next().unwrap_or(&key).to_string();
        let cands = self.keys.get(&key).or_else(|| self.keys.get(&base))?;
        for f in folders {
            if let Some(c) = cands.iter().find(|c| c.contains(f)) {
                return Some(c.clone());
            }
        }
        cands.first().cloned()
    }

    /// Prefabs that can stand on the stage; the UI scene holds them.
    pub fn add_objects<'a>(&mut self, names: impl Iterator<Item = &'a str>) {
        for n in names {
            index(&mut self.keys, n, &format!("obj/{n}"));
        }
    }

    fn picture(&mut self, file: &str, sub: &str, file_type: &str, folders: &[&str]) -> Option<String> {
        let entry = self.find(file, folders)?;
        if entry.starts_with("dice/") || file_type.eq_ignore_ascii_case("Dicing") {
            let pat = if sub.is_empty() { self.first_pattern(&entry)? } else { sub.to_string() };
            let p = self.dice_file(&entry)?.patterns.get(&pat)?;
            let blank = p.cells.iter().all(|c| *c == p.clear);
            let key = format!("{entry}#{pat}");
            if blank {
                self.blank.insert(key.clone());
            }
            return Some(key);
        }
        Some(entry)
    }

    fn first_pattern(&mut self, entry: &str) -> Option<String> {
        self.dice_file(entry)?.patterns.keys().next().cloned()
    }

    pub fn dice_file(&mut self, entry: &str) -> Option<&Dice> {
        if !self.dice.contains_key(entry) {
            let d: Dice = serde_json::from_slice(&self.res.read(entry)?).ok()?;
            // One file may describe hundreds of large pictures.
            if self.dice.len() >= 24 {
                self.dice.clear();
            }
            self.dice.insert(entry.to_string(), d);
        }
        self.dice.get(entry)
    }

    /// Pixel size of a picture key (PNG header or Dicing pattern size).
    pub fn pic_size(&mut self, key: &str) -> (f32, f32) {
        if let Some(s) = self.sizes.get(key) {
            return *s;
        }
        let s = if let Some((entry, pat)) = key.split_once('#') {
            self.dice_file(entry).and_then(|d| d.patterns.get(pat)).map_or((0.0, 0.0), |p| (p.w as f32, p.h as f32))
        } else if key.starts_with("vid/") {
            let v: serde_json::Value = self.res.read(&format!("{key}.json")).and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
            (v["width"].as_f64().unwrap_or(0.0) as f32, v["height"].as_f64().unwrap_or(0.0) as f32)
        } else if key.starts_with("obj/") {
            (0.0, 0.0)
        } else {
            match self.res.read(key) {
                Some(d) if d.len() > 24 => (
                    u32::from_be_bytes([d[16], d[17], d[18], d[19]]) as f32,
                    u32::from_be_bytes([d[20], d[21], d[22], d[23]]) as f32,
                ),
                _ => (0.0, 0.0),
            }
        };
        self.sizes.insert(key.to_string(), s);
        s
    }

    fn sound(&self, label: &str) -> Option<(String, f32, String)> {
        let d = self.scen.sounds.get(label);
        let (file, vol, kind) = match d {
            Some(d) => (d.file.clone(), d.volume, d.kind.to_ascii_lowercase()),
            None => (label.to_string(), 1.0, String::new()),
        };
        let folder = match kind.as_str() {
            "bgm" => "sound/bgm/",
            "se" => "sound/se/",
            "ambience" => "sound/ambience/",
            "voice" => "sound/voice/",
            _ => "sound/",
        };
        Some((self.find(&file, &[folder, "sound/"])?, vol, kind))
    }

    // ---- running ----

    pub fn start(&mut self, label: &str) {
        self.reset_stage();
        self.reset_params();
        self.jump(label);
        self.wait = Wait::None;
        self.ended = false;
    }

    pub fn reset_stage(&mut self) {
        self.layers.clear();
        self.glyphs.clear();
        self.page_rows.clear();
        self.speaker_row = None;
        self.name.clear();
        self.face = None;
        self.zoom = Zoom::default();
        self.event = false;
        self.choices.clear();
        self.if_stack.clear();
        self.window_on = false;
        self.menu_on = true;
        self.window = "MessageWindow".into();
        self.sepia = false;
        self.fade_ui = Fade::default();
        self.fade_stage = Fade::default();
        self.gui.clear();
        self.skip = false;
        self.auto = false;
        self.backlog.clear();
        self.replay = false;
        self.clear_next = true;
        self.stale = true;
        self.page_snap = None;
        self.progress = false;
    }

    /// Start again from a label with the parameters as they are.
    pub fn restart_at(&mut self, label: &str) {
        self.reset_stage();
        self.jump(label);
        self.wait = Wait::None;
        self.ended = false;
    }

    /// Set a parameter; one shared by all saves is kept with the settings too.
    pub fn set_param(&mut self, name: &str, v: Val) {
        if self.scen.params.iter().any(|p| p.name == name && p.scope.eq_ignore_ascii_case("System")) {
            self.sys.params.insert(name.to_string(), v.clone());
        }
        self.params.insert(name.to_string(), v);
    }

    /// Open every picture and scene of the galleries.
    pub fn unlock_gallery(&mut self) {
        let cg = self.scen.textures.iter().filter(|(_, t)| t.kind.eq_ignore_ascii_case("Event")).map(|(l, _)| l.clone());
        self.sys.cg.extend(cg);
        self.sys.scenes.extend(self.scen.scenes.iter().map(|s| s.label.clone()));
    }

    pub fn stop_sound(&mut self) {
        for ch in ["bgm", "se", "ambience", "voice"] {
            self.audio.push(AudioCmd::Stop { ch: ch.into(), fade: 0.0 });
        }
        self.bgm = None;
    }

    pub fn jump(&mut self, label: &str) {
        match self.scen.label(label) {
            Some(i) => self.pc = i,
            None => {
                self.unknown.insert(format!("label {label}"));
                self.pc = self.scen.rows.len();
            }
        }
        self.if_stack.clear();
    }

    /// Offset of the screen while a Shake runs: random per 1/60 s, fading out linearly.
    pub fn shake_offset(&self) -> (f32, f32) {
        if self.shake <= 0.0 {
            return (0.0, 0.0);
        }
        let n = noise(((SHAKE_SECS - self.shake) * 60.0).max(0.0) as u64);
        let a = SHAKE_PIXELS * (self.shake / SHAKE_SECS);
        (n[0] * a, n[1] * a)
    }

    pub fn running(&self) -> bool {
        !matches!(self.wait, Wait::Idle)
    }

    /// Advance time. Returns true while the scenario is running.
    pub fn update(&mut self, dt: f32) -> bool {
        let fast = self.skip_now();
        let dt_eff = if fast { dt.max(1.0 / 20.0) * 8.0 } else { dt };
        // Fades and picture transitions.
        let a = self.fade_ui.step(dt_eff);
        let b = self.fade_stage.step(dt_eff);
        for l in self.layers.values_mut() {
            l.step(dt_eff);
        }
        self.zoom.step(dt_eff);
        if self.shake > 0.0 {
            self.shake = (self.shake - dt).max(0.0);
        }
        match self.wait {
            Wait::Idle => return false,
            Wait::Fade => {
                if !(a || b) {
                    self.wait = Wait::None;
                }
            }
            Wait::Motion => {
                if self.zoom.run.is_none() && !self.layers.values().any(|l| l.all().any(|s| s.busy())) {
                    self.wait = Wait::None;
                }
            }
            Wait::Time(t) => {
                let t = t - dt_eff;
                self.wait = if t <= 0.0 { Wait::None } else { Wait::Time(t) };
            }
            Wait::Page | Wait::Typing => {
                if self.typing {
                    self.type_text(dt, fast);
                    if self.shown >= self.glyphs.len() as f32 {
                        self.shown = self.glyphs.len() as f32;
                        self.typing = false;
                        self.auto_t = 0.0;
                    }
                } else if self.wait == Wait::Typing {
                    self.wait = Wait::None;
                } else if fast {
                    self.end_page();
                } else if self.auto {
                    self.auto_t += dt;
                    let need = 0.5 + (1.0 - self.sys.auto_speed) * 2.5 + 0.02 * self.glyphs.len() as f32;
                    if self.auto_t >= need {
                        self.end_page();
                    }
                }
            }
            Wait::Choice => {
                if self.skip && self.sys.stop_skip_choice {
                    self.skip = false;
                }
            }
            Wait::NameInput | Wait::None => {}
        }
        let mut guard = 0;
        while self.wait == Wait::None && guard < 20000 {
            guard += 1;
            self.step();
        }
        true
    }

    /// Reveal more of the page. A <speed> tag gives its characters' seconds each, which neither the
    /// speed setting nor skipping changes (the original's `EnableSkipSpeedTag` is off).
    fn type_text(&mut self, dt: f32, fast: bool) {
        let normal = if fast { 0.0 } else { self.char_secs() };
        let mut left = dt;
        while (self.shown as usize) < self.glyphs.len() {
            let i = self.shown as usize;
            let secs = self.glyphs[i].style.speed.unwrap_or(normal);
            let need = ((i + 1) as f32 - self.shown) * secs;
            if need > left {
                self.shown += left / secs;
                return;
            }
            left -= need;
            self.shown = (i + 1) as f32;
        }
    }

    fn char_secs(&self) -> f32 {
        SECS_PER_CHAR_MAX * (1.0 - self.sys.msg_speed)
    }

    pub fn skip_now(&self) -> bool {
        self.skip && (self.sys.skip_unread || self.sys.read.contains(&self.pc.saturating_sub(1)))
    }

    /// A tap on the stage or message window.
    pub fn tap(&mut self) {
        if self.skip {
            self.skip = false;
            return;
        }
        if matches!(self.wait, Wait::Page | Wait::Typing) {
            if self.typing && (self.shown as usize) < self.glyphs.len() {
                // A tap finishes the line, except inside <speed> text.
                if self.glyphs[self.shown as usize].style.speed.is_none() {
                    self.shown = self.glyphs.len() as f32;
                    self.typing = false;
                }
            } else if self.wait == Wait::Page {
                self.end_page();
            }
        }
    }

    fn end_page(&mut self) {
        self.wait = Wait::None;
        self.auto_t = 0.0;
    }

    /// The player chose choice `i`.
    pub fn choose(&mut self, i: usize) {
        if self.wait != Wait::Choice {
            return;
        }
        if let Some(c) = self.choices.get(i).cloned() {
            self.choices.clear();
            self.jump(&c.label);
            self.wait = Wait::None;
        }
    }

    pub fn name_entered(&mut self, param: &str, value: &str) {
        let v = value.trim();
        if !v.is_empty() {
            self.set_param(param, Val::Str(v.to_string()));
        }
        if self.wait == Wait::NameInput {
            self.wait = Wait::None;
        }
    }

    fn row(&self) -> Option<Row> {
        self.scen.rows.get(self.pc)
    }

    fn cond_skip(&self) -> bool {
        self.if_stack.iter().any(|(on, _)| !on)
    }

    fn step(&mut self) {
        // Most rows of some games are in branches not taken: pass those by quickly.
        if self.cond_skip() && !matches!(self.scen.rows.cmd(self.pc), "" | "If" | "ElseIf" | "Else" | "EndIf") {
            self.pc += 1;
            return;
        }
        let Some(row) = self.row() else {
            self.ended = true;
            self.wait = Wait::Idle;
            return;
        };
        let cmd = row.cmd.as_str();
        crate::audit::note(|| format!("run {}", crate::audit::cmd_key(cmd)));
        crate::audit::note(|| format!("row {}", self.pc));
        // Conditional blocks.
        match cmd {
            "If" => {
                let parent_on = !self.cond_skip();
                let v = parent_on && expr::eval(row.arg(1), &self.params).truthy();
                self.if_stack.push((v, v));
                self.pc += 1;
                return;
            }
            "ElseIf" => {
                let parent_on = self.if_stack.len() < 2 || self.if_stack[..self.if_stack.len() - 1].iter().all(|x| x.0);
                if let Some(top) = self.if_stack.last_mut() {
                    let v = parent_on && !top.1 && expr::eval(row.arg(1), &self.params).truthy();
                    top.0 = v;
                    top.1 |= v;
                }
                self.pc += 1;
                return;
            }
            "Else" => {
                let parent_on = self.if_stack.len() < 2 || self.if_stack[..self.if_stack.len() - 1].iter().all(|x| x.0);
                if let Some(top) = self.if_stack.last_mut() {
                    top.0 = parent_on && !top.1;
                    top.1 = true;
                }
                self.pc += 1;
                return;
            }
            "EndIf" => {
                self.if_stack.pop();
                self.pc += 1;
                return;
            }
            _ => {}
        }
        if self.cond_skip() {
            self.pc += 1;
            return;
        }
        if let Some(t) = &mut self.trace_rows {
            t.push((self.pc, row.line, row.cmd.clone()));
        }
        // Pending choices are shown before the next non-choice row.
        if !self.choices.is_empty() && cmd != "Selection" {
            // Choices on a page of their own leave the message window empty (name,
            // icon, text); a page still open keeps what it says beside them.
            if self.clear_next {
                self.name.clear();
                self.set_face(None, None);
                self.glyphs.clear();
                self.page_rows.clear();
                self.speaker_row = None;
                self.shown = 0.0;
            }
            self.typing = false;
            // What follows is a new page, so a save made there reloads after the choice.
            self.clear_next = true;
            self.wait = Wait::Choice;
            return;
        }
        self.pc += 1;
        let fade = row.argf(6).unwrap_or(0.0);
        // Showing and hiding pictures takes 0.2 s unless the row says otherwise.
        let fade_pic = if self.skip_now() { 0.0 } else { row.argf(6).unwrap_or(0.2) };
        let nowait = row.wait.eq_ignore_ascii_case("NoWait");
        match cmd {
            "" | "Text" => self.text_row(&row),
            "Character" => {
                self.character(&row, fade_pic);
                self.text_row(&row);
            }
            c if c.starts_with('*') => {
                // Every label starts a new page, jumped to or run into.
                self.clear_next = true;
                let label = c.to_string();
                if self.scen.scenes.iter().any(|s| s.label == label) && !self.replay {
                    self.sys.scenes.insert(label);
                }
            }
            "Wait" => self.wait = Wait::Time(fade.max(row.argf(1).unwrap_or(0.0))),
            "Bg" | "BgEvent" => {
                let label = row.arg(1).to_string();
                self.event = cmd == "BgEvent";
                if self.event {
                    self.sys.cg.insert(label.clone());
                    self.off_all("Character", None, fade_pic);
                }
                let layer = self.bg_layer.clone();
                if let Some(pic) = self.texture(&label, &layer) {
                    self.put(&layer, "BG", &label, pic, [row.argf(4), row.argf(5)], fade_pic, true);
                }
            }
            "BgOff" | "BgEventOff" => self.off_all("Bg", None, fade_pic),
            "Sprite" => {
                let name = row.arg(1).to_string();
                let label = if row.arg(2).is_empty() { name.clone() } else { row.arg(2).to_string() };
                let known = self.scen.layers.iter().any(|l| l.name == row.arg(3));
                let layer = if known { row.arg(3).to_string() } else { self.default_layer("Sprite") };
                if let Some(pic) = self.texture(&label, &layer) {
                    self.put(&layer, &name, &label, pic, [row.argf(4), row.argf(5)], fade_pic, false);
                }
            }
            "SpriteOff" => {
                let n = row.arg(1);
                // Utage 4 takes a layer's name too, when no sprite has it.
                if n.is_empty() || self.layer_of("Sprite", n).is_some() {
                    self.off_all("Sprite", Some(n).filter(|n| !n.is_empty()), fade_pic);
                } else if let Some(l) = self.layers.get_mut(n) {
                    l.off(None, fade_pic);
                }
            }
            "CharacterOff" => {
                let n = row.arg(1);
                if n.is_empty() || self.layer_of("Character", n).is_some() {
                    self.off_all("Character", Some(n).filter(|n| !n.is_empty()), fade_pic);
                } else if let Some(l) = self.layers.get_mut(n) {
                    l.off(None, fade_pic);
                }
            }
            "LayerOff" => {
                if let Some(l) = self.layers.get_mut(row.arg(1)) {
                    l.off(None, fade_pic);
                }
            }
            "Tween" => {
                let waits = !nowait && !row.arg(6).eq_ignore_ascii_case("NoWait");
                if self.tween(&row, waits) && waits {
                    self.wait = Wait::Motion;
                }
            }
            "RuleFadeIn" | "RuleFadeOut" => {
                let rule = self.rules.get(&row.arg(2).to_lowercase()).cloned().unwrap_or_default();
                if rule.is_empty() {
                    self.unknown.insert(format!("rule {}", row.arg(2)));
                }
                let (vague, secs, out) = (row.argf(3).unwrap_or(0.2), fade_pic, cmd == "RuleFadeOut");
                if let Some(o) = self.object(row.arg(1)) {
                    o.wipe(rule, vague, secs, out);
                    if !nowait {
                        self.wait = Wait::Motion;
                    }
                } else {
                    self.unknown.insert(format!("object {}", row.arg(1)));
                }
            }
            "ZoomCamera" => {
                let z = &mut self.zoom;
                let (scale, at) = (row.argf(2).unwrap_or(z.scale), [row.argf(3).unwrap_or(z.at[0]), row.argf(4).unwrap_or(z.at[1])]);
                z.go(scale, at, fade_pic);
                if !nowait {
                    self.wait = Wait::Motion;
                }
            }
            "FadeIn" | "FadeOut" => {
                let color = text::parse_color(row.arg(1)).map(|c| [c[0], c[1], c[2]]).unwrap_or([0, 0, 0]);
                let target = if row.arg(2).eq_ignore_ascii_case("SpriteCamera") { &mut self.fade_stage } else { &mut self.fade_ui };
                let to = if cmd == "FadeOut" { 1.0 } else { 0.0 };
                *target = Fade { alpha: target.alpha, from: target.alpha, to, t: 0.0, len: fade, color };
                if cmd == "FadeOut" && target.alpha == 0.0 {
                    target.from = 0.0;
                }
                if fade <= 0.0 {
                    target.alpha = to;
                }
                if !nowait && fade > 0.0 {
                    self.wait = Wait::Fade;
                }
            }
            "Bgm" => {
                let label = row.arg(1).to_string();
                if let Some((file, vol, _)) = self.sound(&label) {
                    let looped = !row.arg(2).eq_ignore_ascii_case("FALSE");
                    // As Utage reads them: Arg5 fades the old track out (0.2 s if empty), Arg6 fades in.
                    let (fade_in, fade_out) = (row.argf(6).unwrap_or(0.0), row.argf(5).unwrap_or(0.2));
                    self.audio.push(AudioCmd::Play { ch: "bgm".into(), file: file.clone(), volume: vol, looped, fade_in, fade_out });
                    self.bgm = Some((file, vol));
                } else {
                    self.unknown.insert(format!("sound {label}"));
                }
            }
            "StopBgm" => {
                self.audio.push(AudioCmd::Stop { ch: "bgm".into(), fade });
                self.bgm = None;
            }
            "Se" | "Ambience" | "Voice" => {
                let label = row.arg(1).to_string();
                if self.skip_now() && cmd == "Se" {
                    return;
                }
                if let Some((file, vol, _)) = self.sound(&label) {
                    let ch = cmd.to_ascii_lowercase();
                    let looped = cmd == "Ambience" && !row.arg(2).eq_ignore_ascii_case("FALSE");
                    self.audio.push(AudioCmd::Play { ch, file, volume: vol, looped, fade_in: 0.0, fade_out: 0.0 });
                } else {
                    self.unknown.insert(format!("sound {label}"));
                }
            }
            "StopSe" => self.audio.push(AudioCmd::Stop { ch: "se".into(), fade }),
            "StopAmbience" => self.audio.push(AudioCmd::Stop { ch: "ambience".into(), fade }),
            "StopVoice" => self.audio.push(AudioCmd::Stop { ch: "voice".into(), fade }),
            "StopSound" => {
                for ch in ["bgm", "se", "ambience", "voice"] {
                    self.audio.push(AudioCmd::Stop { ch: ch.into(), fade });
                }
                self.bgm = None;
            }
            "ShowMessageWindow" => self.window_on = true,
            "HideMessageWindow" => {
                self.window_on = false;
                self.clear_next = true;
                self.stale = true;
            }
            "ChangeMessageWindow" => {
                self.window = row.arg(1).to_string();
                self.clear_next = true;
                self.stale = true;
            }
            "ShowMenuButton" => self.menu_on = true,
            "HideMenuButton" => self.menu_on = false,
            "Selection" => {
                // A page that only offers choices is saved at the first of them.
                if self.clear_next && self.choices.is_empty() {
                    self.page_snap = Some(self.snapshot(self.pc - 1));
                }
                let cond = row.arg(2);
                if !cond.is_empty() && !expr::eval(cond, &self.params).truthy() {
                    return;
                }
                let txt = text::subst_params(row.text_in(self.lang), &self.params);
                self.choices.push(Choice {
                    label: row.arg(1).to_string(),
                    text: txt,
                    prefab: row.arg(4).to_string(),
                    x: row.argf(5),
                    y: row.argf(6),
                });
            }
            "Jump" => {
                let cond = row.arg(2);
                if cond.is_empty() || expr::eval(cond, &self.params).truthy() {
                    let l = row.arg(1).to_string();
                    self.jump(&l);
                }
            }
            "Param" => {
                let src = row.arg(1).to_string();
                expr::assign(&src, &mut self.params);
                self.sync_system_params();
            }
            "GuiActive" => {
                let on = !row.arg(2).eq_ignore_ascii_case("FALSE");
                self.gui.entry(row.arg(1).to_string()).or_default().active = Some(on);
            }
            "GuiSize" => {
                if let (Some(w), Some(h)) = (row.argf(2), row.argf(3)) {
                    self.gui.entry(row.arg(1).to_string()).or_default().size = Some([w, h]);
                }
            }
            "GuiPosition" => self.gui.entry(row.arg(1).to_string()).or_default().pos = Some([row.argf(2), row.argf(3)]),
            // The page is over without the player having to say so.
            "EndPage" => self.clear_next = true,
            "GuiReset" => {
                let n = row.arg(1);
                if n.is_empty() {
                    self.gui.clear();
                } else {
                    self.gui.remove(n);
                }
            }
            // Utage's Shake runs one second and moves x, y by up to 30 pixels, fading
            // out. The games put numbers in Arg2, which Shake does not read.
            "Shake" => {
                self.shake = SHAKE_SECS;
                // A tween's wait type comes from WaitType or Arg6, so the scripts'
                // "NoWait" in PageCtrl does nothing and the shake is waited out.
                if !nowait && !row.arg(6).eq_ignore_ascii_case("NoWait") {
                    self.wait = Wait::Time(SHAKE_SECS);
                }
            }
            "ImageEffect" => {
                if row.arg(2).eq_ignore_ascii_case("Sepia") {
                    self.sepia = true;
                }
            }
            "ImageEffectOff" => {
                if row.arg(2).eq_ignore_ascii_case("Sepia") || row.arg(2).is_empty() {
                    self.sepia = false;
                }
            }
            "SendMessage" | "SendMessageByName" => {
                match row.arg(1) {
                    "ChapterProgressOpen" => self.progress = true,
                    "ChapterProgressClose" => self.progress = false,
                    _ => {}
                }
                self.messages.push((row.arg(1).to_string(), row.arg(2).to_string(), row.arg(3).to_string()));
                // One game spells it "InputFileld".
                if cmd == "SendMessage" && row.arg(1).starts_with("InputFi") {
                    self.wait = Wait::NameInput;
                }
            }
            "EndSceneGallery" => {
                if self.replay {
                    self.ended = true;
                    self.wait = Wait::Idle;
                }
            }
            "EndScenario" => {
                self.ended = true;
                self.wait = Wait::Idle;
            }
            other => {
                self.unknown.insert(format!("command {other}"));
            }
        }
    }

    fn sync_system_params(&mut self) {
        for p in &self.scen.params {
            if p.scope.eq_ignore_ascii_case("System") {
                if let Some(v) = self.params.get(&p.name) {
                    self.sys.params.insert(p.name.clone(), v.clone());
                }
            }
        }
    }

    /// The layer pictures of a kind go to when a row names none.
    fn default_layer(&self, kind: &str) -> String {
        self.scen.layers.iter().find(|l| l.kind.eq_ignore_ascii_case(kind)).map_or_else(|| kind.to_string(), |l| l.name.clone())
    }

    fn is_kind(&self, layer: &str, kind: &str) -> bool {
        match self.scen.layers.iter().find(|l| l.name == layer) {
            Some(l) => l.kind.eq_ignore_ascii_case(kind),
            None if layer == self.bg_layer => kind == "Bg",
            None => layer == kind,
        }
    }

    /// The layer of this kind that holds an object.
    fn layer_of(&self, kind: &str, name: &str) -> Option<String> {
        self.layers.iter().find(|(n, l)| self.is_kind(n, kind) && l.live().any(|s| s.name == name)).map(|(n, _)| n.clone())
    }

    /// Remove an object, or all of them, from the layers of a kind.
    fn off_all(&mut self, kind: &str, name: Option<&str>, secs: f32) {
        let on: Vec<String> = match name {
            Some(n) => self.layer_of(kind, n).into_iter().collect(),
            None => self.layers.keys().filter(|l| self.is_kind(l, kind)).cloned().collect(),
        };
        for l in on {
            if let Some(l) = self.layers.get_mut(&l) {
                l.off(name, secs);
            }
        }
    }

    fn object(&mut self, name: &str) -> Option<&mut Slot> {
        let layer = ["Bg", "Character", "Sprite"].iter().find_map(|k| self.layer_of(k, name))?;
        self.layers.get_mut(&layer)?.find(name)
    }

    /// The picture a Texture label stands for, as it sits on a layer.
    fn texture(&mut self, label: &str, layer: &str) -> Option<Pic> {
        let d = self.scen.textures.get(label).cloned().unwrap_or_else(|| crate::scenario::TextureDef { file: label.into(), scale: 1.0, ..Default::default() });
        let folders: &[&str] = match d.kind.to_ascii_lowercase().as_str() {
            "bg" => &["texture/bg/", "texture/"],
            "event" => &["texture/event/", "texture/"],
            "sprite" => &["texture/sprite/", "texture/"],
            _ => &["texture/"],
        };
        let Some(key) = self.picture(&d.file, &d.sub, &d.file_type, folders) else {
            self.unknown.insert(format!("texture {label}"));
            return None;
        };
        Some(self.on_layer(key, layer, [d.x, d.y], d.scale, d.once))
    }

    fn on_layer(&self, key: String, layer: &str, at: [f32; 2], scale: f32, once: bool) -> Pic {
        let l = self.scen.layers.iter().find(|l| l.name == layer);
        let (x, y, align) = l.map_or((0.0, 0.0, String::new()), |l| (l.x, l.y, l.align.clone()));
        Pic { key, x: x + at[0], y: y + at[1], scale: if scale == 0.0 { 1.0 } else { scale }, align, once }
    }

    /// Show a picture as the default object of a layer, or as a named one.
    fn put(&mut self, layer: &str, name: &str, label: &str, pic: Pic, at: [Option<f32>; 2], secs: f32, default: bool) {
        let bg = default && self.is_kind(layer, "Bg");
        // Pictures of one size dissolve into each other; anything else is a new object.
        let moving = |k: &str| k.starts_with("vid/") || k.starts_with("obj/");
        let now = self.layers.get_mut(layer).and_then(|l| if default { l.cur.as_mut() } else { l.find(name) }).filter(|s| s.name == name).map(|s| s.pic.key.clone());
        let same = now.as_ref().is_some_and(|k| *k == pic.key || !moving(k) && !moving(&pic.key) && self.pic_size(k) == self.pic_size(&pic.key));
        let st = self.layers.entry(layer.to_string()).or_default();
        if same {
            let Some(s) = (if default { st.cur.as_mut() } else { st.find(name) }) else { return };
            if s.pic.key == pic.key {
                s.pic = pic;
            } else {
                s.change(pic, secs);
            }
            s.label = label.into();
        } else {
            let mut new = Slot::new(name, label, pic);
            new.fade_in(secs);
            if default {
                if let Some(mut o) = st.cur.replace(new) {
                    if bg {
                        o.drop_after(secs);
                    } else {
                        o.fade_out(secs);
                    }
                    if secs > 0.0 {
                        st.old.push(o);
                    }
                }
            } else {
                st.objs.retain(|o| o.anim.gone || o.name != name);
                st.objs.push(new);
            }
        }
        if let Some(s) = st.find(name) {
            s.pos = [at[0].unwrap_or(s.pos[0]), at[1].unwrap_or(s.pos[1])];
        }
    }

    /// Stand a Character row's picture on its layer.
    fn character(&mut self, row: &Row, secs: f32) {
        let (name, pattern) = character_of(row);
        if pattern == "Off" {
            self.off_all("Character", Some(&name), secs);
            return;
        }
        let at = self.layer_of("Character", &name);
        let asked = row.arg(3);
        let there = if asked.is_empty() { at.is_some() } else { at.as_deref() == Some(asked) };
        let known = self.scen.char_pattern(&name, &pattern).filter(|d| !d.file.is_empty());
        if let Some(d) = known.filter(|_| !self.event && !(pattern.is_empty() && there)) {
            let layer = if self.is_kind(asked, "Character") { asked.to_string() } else { at.clone().unwrap_or_else(|| self.default_layer("Character")) };
            if at.as_ref().is_some_and(|a| *a != layer) {
                self.off_all("Character", Some(&name), secs);
            }
            match self.picture(&d.file, &d.sub, &d.file_type, &["texture/character/", "texture/"]) {
                Some(key) => {
                    let pic = self.on_layer(key, &layer, [d.x, d.y], d.scale, false);
                    self.put(&layer, &name, &name, pic, [None, None], secs, true);
                }
                None => {
                    self.unknown.insert(format!("character {name} {pattern}"));
                }
            }
        }
        let (x, y) = (row.argf(4), row.argf(5));
        if let Some(s) = self.object(&name) {
            s.pos = [x.unwrap_or(s.pos[0]), y.unwrap_or(s.pos[1])];
        }
    }

    /// Start a Tween row's movement. False if there is nothing to move.
    fn tween(&mut self, row: &Row, waits: bool) -> bool {
        let name = row.arg(1);
        let layer = ["Bg", "Character", "Sprite"].iter().find_map(|k| self.layer_of(k, name));
        let (lx, ly) = layer.and_then(|n| self.scen.layers.iter().find(|l| l.name == n)).map_or((0.0, 0.0), |l| (l.x, l.y));
        let mut v: HashMap<&str, &str> = HashMap::new();
        let words: Vec<&str> = row.arg(3).split([' ', '=']).filter(|w| !w.is_empty()).collect();
        for kv in words.chunks_exact(2) {
            v.insert(kv[0], kv[1]);
        }
        let num = |k: &str| v.get(k).and_then(|x| x.parse::<f32>().ok());
        let local = v.get("islocal").is_some_and(|b| b.eq_ignore_ascii_case("true"));
        let (x, y) = (num("x"), num("y"));
        let by = [x.unwrap_or(0.0), y.unwrap_or(0.0)];
        let kind = row.arg(2);
        let ease = row.arg(4).to_string();
        let Some(o) = self.object(name) else {
            self.unknown.insert(format!("object {name}"));
            return false;
        };
        let here = o.pos;
        // Unless "islocal", a position is the screen's, not the layer's.
        let there = if local { [x.unwrap_or(here[0]), y.unwrap_or(here[1])] } else { [x.map_or(here[0], |x| x - lx), y.map_or(here[1], |y| y - ly)] };
        let motion = match kind {
            "MoveTo" => Motion::Move { from: here, to: there },
            "MoveFrom" => Motion::Move { from: there, to: here },
            "MoveBy" | "MoveAdd" => Motion::Move { from: here, to: [here[0] + by[0], here[1] + by[1]] },
            "PunchPosition" => Motion::Punch(by),
            "PunchScale" => Motion::PunchScale(by),
            "ShakePosition" => Motion::Shake(by),
            _ => {
                self.unknown.insert(format!("tween {kind}"));
                return false;
            }
        };
        let mut len = num("time").unwrap_or(1.0);
        if let (Some(sp), Motion::Move { from, to }) = (num("speed").filter(|s| *s > 0.0), motion) {
            len = (to[0] - from[0]).hypot(to[1] - from[1]) / sp;
        }
        o.tween(Tween { motion, ease, delay: num("delay").unwrap_or(0.0), t: 0.0, len, waits });
        true
    }

    fn set_face(&mut self, key: Option<String>, rect: Option<[f32; 4]>) {
        self.face_rect = rect.filter(|_| key.is_some());
        self.face = key;
    }

    /// Name and face icon of a row's speaker: a Character row, or a name in Arg1
    /// of a text row.
    fn speak(&mut self, row: &Row) {
        let who = row.arg(1).to_string();
        let (char_name, pattern) = character_of(row);
        if let Some(def) = self.scen.char_pattern(&char_name, &pattern) {
            let shown = if who != char_name || def.name_text.is_empty() { who.clone() } else { def.name_text.clone() };
            // Parameters are filled in first, then the result is localized
            // (the Localize sheet maps the default player name per language).
            let name = text::subst_params(self.scen.loc(&shown, self.lang), &self.params);
            let name = self.scen.loc(&name, self.lang).to_string();
            self.name = text::plain(&text::parse(&name, &self.params));
            let folders = ["texture/character/", "texture/"];
            if let Some(r) = def.icon_rect {
                let key = self.picture(&def.file, &def.sub, &def.file_type, &folders);
                self.set_face(key, Some(r));
            } else if def.icon_file.is_empty() {
                self.set_face(None, None);
            } else {
                let key = self.picture(&def.icon_file, &def.icon_sub, "Dicing", &folders);
                self.set_face(key, None);
            }
        } else {
            let name = text::subst_params(self.scen.loc(&who, self.lang), &self.params);
            self.name = self.scen.loc(&name, self.lang).to_string();
            self.set_face(None, None);
        }
    }

    fn text_row(&mut self, row: &Row) {
        let raw = row.text_in(self.lang).to_string();
        // A row that only repeats who is speaking keeps the expression shown before it.
        let same = row.cmd == "Character" && self.speaker_row.as_ref().is_some_and(|s| {
            let ((a, p), (b, _)) = (character_of(row), character_of(s));
            p.is_empty() && a == b && row.arg(1) == s.arg(1) && self.scen.char_pattern(&a, "").is_some_and(|d| !d.file.is_empty())
        });
        if same {
        } else if !row.arg(1).is_empty() {
            self.speak(row);
            self.speaker_row = Some(row.clone());
        } else if row.cmd.is_empty() && !raw.is_empty() {
            self.name.clear();
            self.set_face(None, None);
            self.speaker_row = None;
        }
        if raw.is_empty() {
            if row.page.eq_ignore_ascii_case("Next") || row.page.eq_ignore_ascii_case("BrPage") {
                self.clear_next = true;
            }
            return;
        }
        if self.clear_next {
            self.glyphs.clear();
            self.page_rows.clear();
            self.shown = 0.0;
            self.page_snap = Some(self.snapshot(self.pc - 1));
        }
        self.page_rows.push(row.clone());
        let g = text::parse(&raw, &self.params);
        let start = self.glyphs.len();
        self.glyphs.extend(g);
        let page_text = text::plain(&self.glyphs[start..]);
        if self.clear_next || self.backlog.is_empty() {
            self.backlog.push_back(Log { name: self.name.clone(), text: page_text });
            while self.backlog.len() > self.max_log {
                self.backlog.pop_front();
            }
        } else if let Some(last) = self.backlog.back_mut() {
            last.text.push_str(&page_text);
        }
        self.window_on = true;
        self.stale = false;
        self.typing = true;
        let page = row.page.to_ascii_lowercase();
        match page.as_str() {
            "br" => {
                self.glyphs.push(Glyph { ch: '\n', style: Default::default() });
                self.clear_next = false;
                self.wait = Wait::None;
                self.shown = self.glyphs.len() as f32;
                self.typing = false;
            }
            "input" => {
                self.clear_next = false;
                self.wait = Wait::Page;
            }
            "next" => {
                self.clear_next = true;
                self.wait = Wait::Typing;
            }
            _ => {
                self.clear_next = true;
                self.wait = Wait::Page;
            }
        }
        self.sys.read.insert(self.pc - 1);
    }

    // ---- stage ----

    /// Everything to draw on the stage, bottom to top.
    pub fn stage(&mut self) -> Vec<StageItem> {
        let place = |n: &String| self.scen.layers.iter().position(|l| l.name == *n);
        let mut order: Vec<_> = self
            .layers
            .iter()
            .map(|(n, l)| {
                let i = place(n);
                (if *n == self.bg_layer { i32::MIN } else { i.map_or(0, |i| self.scen.layers[i].order) }, i, n, l)
            })
            .collect();
        order.sort_by(|a, b| (a.0, a.1, a.2).cmp(&(b.0, b.1, b.2)));
        let plain = crate::scenario::LayerDef { scale_x: 1.0, scale_y: 1.0, ..Default::default() };
        let mut out = Vec::new();
        for (order, i, _, st) in order {
            let l = i.map_or(&plain, |i| &self.scen.layers[i]);
            for s in st.all() {
                let a = &s.anim;
                let about = [l.x + l.scale_x * (s.pos[0] + a.off[0]), l.y + l.scale_y * (s.pos[1] + a.off[1])];
                let mut show = |p: &Pic, alpha: f32| {
                    if alpha <= 0.0 || self.blank.contains(&p.key) {
                        return;
                    }
                    out.push(StageItem {
                        key: p.key.clone(),
                        x: about[0] + l.scale_x * (p.x - l.x),
                        y: about[1] + l.scale_y * (p.y - l.y),
                        scale: p.scale * l.scale_x,
                        align: p.align.clone(),
                        alpha,
                        stretch: a.size,
                        about,
                        flip: l.flip_x && !p.key.starts_with("obj/"),
                        ui: l.ui,
                        order,
                        rule: s.rule(),
                        age: a.age,
                        once: p.once,
                    });
                };
                match &a.over {
                    Some((old, t, len)) => {
                        show(old, a.alpha);
                        show(&s.pic, a.alpha * (t / len));
                    }
                    None => show(&s.pic, a.alpha),
                }
            }
        }
        out
    }

    // ---- save ----

    pub fn snapshot(&self, row: usize) -> Snapshot {
        let mut layers = self.layers.clone();
        for l in layers.values_mut() {
            l.old.clear();
            l.objs.retain(|o| !o.anim.gone);
            if l.cur.as_ref().is_some_and(|c| c.anim.gone) {
                l.cur = None;
            }
            for s in l.cur.iter_mut().chain(&mut l.objs) {
                s.settle();
            }
        }
        layers.retain(|_, l| l.cur.is_some() || !l.objs.is_empty());
        let mut zoom = self.zoom;
        zoom.settle();
        Snapshot {
            row,
            params: self.params.clone(),
            layers,
            bgm: self.bgm.clone(),
            window: self.window.clone(),
            window_on: self.window_on,
            menu_on: self.menu_on,
            gui: self.gui.clone(),
            sepia: self.sepia,
            text: text::plain(&self.glyphs),
            name: self.name.clone(),
            date: String::new(),
            sheet: self.scen.rows.sheet(row).to_string(),
            zoom,
            event: self.event,
            progress: self.progress,
        }
    }

    /// The state to save now: the start of the current page.
    pub fn save_state(&self) -> Option<Snapshot> {
        let mut s = self.page_snap.clone()?;
        let mut preview = (self.name.clone(), text::plain(&self.glyphs));
        // The window is empty on a choice screen; the slot shows the line before it.
        if preview.1.is_empty() {
            if let Some(last) = self.backlog.back() {
                preview = (last.name.clone(), last.text.clone());
            }
        }
        s.text = preview.1;
        s.name = preview.0;
        Some(s)
    }

    pub fn restore(&mut self, s: &Snapshot) {
        self.reset_stage();
        self.params = s.params.clone();
        self.layers = s.layers.clone();
        // Saves made before sprites were objects of their own have them as `cur`, unnamed.
        let sprites: Vec<String> = self.layers.keys().filter(|n| self.is_kind(n, "Sprite")).cloned().collect();
        for (n, l) in &mut self.layers {
            if let Some(c) = l.cur.as_mut().filter(|c| c.name.is_empty()) {
                if sprites.contains(n) {
                    c.name = c.label.clone();
                    l.objs.extend(l.cur.take());
                } else {
                    c.name = "BG".into();
                }
            }
        }
        self.zoom = s.zoom;
        self.event = s.event;
        self.progress = s.progress;
        self.window = s.window.clone();
        self.window_on = s.window_on;
        self.menu_on = s.menu_on;
        self.gui = s.gui.clone();
        self.sepia = s.sepia;
        self.stop_sound();
        if let Some((file, vol)) = &s.bgm {
            self.audio.push(AudioCmd::Play { ch: "bgm".into(), file: file.clone(), volume: *vol, looped: true, fade_in: 0.5, fade_out: 0.2 });
            self.bgm = Some((file.clone(), *vol));
        }
        self.pc = s.row;
        self.rebuild_if_stack();
        self.wait = Wait::None;
        self.ended = false;
    }

    /// Recreate the If nesting at `pc` after a load (scan from the sheet start).
    fn rebuild_if_stack(&mut self) {
        self.if_stack.clear();
        let rows = &self.scen.rows;
        let sheet = rows.sheet(self.pc);
        let mut i = self.pc;
        while i > 0 && rows.sheet(i - 1) == sheet {
            i -= 1;
        }
        let mut depth = 0i32;
        for r in i..self.pc {
            match rows.cmd(r) {
                "If" => depth += 1,
                "EndIf" => depth -= 1,
                _ => {}
            }
        }
        for _ in 0..depth.max(0) {
            self.if_stack.push((true, true));
        }
    }
}

/// The character a row is about and the pattern it asks for. The name shown
/// may differ from the character: "<Character=who>pattern" in Arg2.
fn character_of(row: &Row) -> (String, String) {
    let pattern = row.arg(2);
    match pattern.strip_prefix("<Character=").and_then(|r| r.split_once('>')) {
        Some((c, p)) => (c.to_string(), p.to_string()),
        None => (row.arg(1).to_string(), pattern.to_string()),
    }
}
