// SPDX-License-Identifier: GPL-3.0-or-later
//! Script VM, scheduler and the per-frame update loop.

use crate::compo::{Compo, CompoKind, Compos};
use crate::props::*;
use crate::script::{norm_page, parse_script, Arg, Cmd, Expr, Interner, Name, OpKind, Operand, Script};
use crate::value::{VType, Value, Var};
use serde_json::Value as J;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Services the frontend provides.
pub trait Host {
    /// Advance width and line height of `ch` at pixel size `size`.
    fn measure(&mut self, size: i32, ch: char) -> (i32, i32);
    /// Whether the sound channel (component name) is still playing, and its
    /// position and length in ms.
    fn sound_state(&self, name: &str) -> (bool, i64, i64);
    fn read(&mut self, name: &str) -> Option<Vec<u8>>;
    /// Whether the pack holds `name`, without reading it.
    fn exists(&mut self, name: &str) -> bool {
        self.read(name).is_some()
    }
    fn save_write(&mut self, slot: &str, data: &[u8]);
    fn save_read(&mut self, slot: &str) -> Option<Vec<u8>>;
    fn log(&mut self, msg: &str) {
        eprintln!("{msg}");
    }
    /// Local time offset from UTC in seconds.
    fn utc_offset(&self) -> i64 {
        0
    }
    /// Images kept with the saves (thumbnails): ("save:name", w, h).
    fn save_images(&mut self) -> Vec<(String, i32, i32)> {
        Vec::new()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Input {
    pub mouse_x: i32,
    pub mouse_y: i32,
    pub l_down: bool,
    pub r_down: bool,
    /// Set by the frontend for one frame when a button was pressed/released.
    pub l_pressed: bool,
    pub l_released: bool,
    pub r_pressed: bool,
    pub r_released: bool,
    pub wheel_up: bool,
    pub wheel_down: bool,
    pub keys_down: HashSet<u32>,
    pub keys_pressed: HashSet<u32>,
    /// Text typed this frame (for edit boxes).
    pub text: String,
    /// This frame's click was taken by a button or menu item, so idle
    /// handlers must not see it as a click on the scene too.
    pub consumed: bool,
}

impl Input {
    /// Forget this frame's clicks, wheel and key presses.
    pub fn drop_events(&mut self) {
        self.l_pressed = false;
        self.l_released = false;
        self.r_pressed = false;
        self.r_released = false;
        self.wheel_up = false;
        self.wheel_down = false;
        self.keys_pressed.clear();
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum AudioCmd {
    Play { ch: String, path: String, volume: f32, pan: f32, repeat: bool, repeat_pos: i64 },
    Stop { ch: String, fade_ms: i64 },
    Volume { ch: String, volume: f32 },
    Pause { ch: String, paused: bool },
}

#[derive(Clone, Debug)]
pub enum DrawKind {
    Image { path: Rc<str>, frame: u32 },
    Rect { color: u32 },
    Glyph { ch: char, size: i32, color: u32, border: Option<u32>, shadow: Option<u32> },
    Tile { path: Rc<str>, scroll_x: i32, scroll_y: i32 },
}

#[derive(Clone, Debug)]
pub struct DrawItem {
    pub kind: DrawKind,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Source rectangle in image pixels (for clipping); None = whole image.
    pub src: Option<(f32, f32, f32, f32)>,
    pub alpha: f32,
    pub angle: f32,
    pub flip_h: bool,
    pub flip_v: bool,
    pub brightness: i32,
    /// Screen-space scissor.
    pub clip: Option<(i32, i32, i32, i32)>,
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub script: Rc<Script>,
    pub pc: usize,
    pub locals: HashMap<String, (Var, u8)>,
    pub params: Vec<Value>,
    pub result: Var,
    pub result_to: Option<Name>,
    pub sender: Rc<str>,
}

#[derive(Clone, Debug)]
pub enum Block {
    Run,
    /// Re-evaluate the Wait command at (frame top, pc) each frame.
    Wait { until: Option<u64> },
    /// Resume next frame.
    Yield,
    Until(u64),
}

pub struct Thread {
    pub id: u64,
    pub frames: Vec<Frame>,
    pub block: Block,
    pub main: bool,
    /// (component, event prop) that spawned the thread.
    pub origin: Option<(Rc<str>, u16)>,
    pub loop_cmds: u32,
}

pub struct GameInfo {
    pub title: String,
    pub width: i32,
    pub height: i32,
    pub init: String,
    pub exit: String,
    pub settings: Vec<(String, VType, Value)>,
    pub images: HashMap<String, (i32, i32, u32)>,
}

pub struct HistEntry {
    pub box_name: Rc<str>,
    pub text: String,
}

/// Name `@Fonts` reports for the single font in the pack.
const BUNDLED_FONT: &str = "ＭＳ Ｐゴシック";

pub struct Engine {
    pub game: GameInfo,
    pub scripts: HashMap<String, Rc<Script>>,
    pub globals: HashMap<String, Var>,
    pub threads: Vec<Thread>,
    pub next_thread: u64,
    pub compos: Compos,
    pub now: u64,
    pub input: Input,
    pub audio: Vec<AudioCmd>,
    pub host: Box<dyn Host>,
    pub interner: Interner,
    pub history: Vec<HistEntry>,
    pub history_max: usize,
    pub read_text: HashSet<(Rc<str>, usize)>,
    pub cabinets: HashMap<String, Vec<String>>,
    pub warned: HashSet<String>,
    pub quit: bool,
    pub load_request: Option<String>,
    pub dirty: bool,
    pub frame_count: u64,
    pub sound_on: bool,
    pub db: HashMap<String, Vec<Vec<String>>>,
    pub screen_shot_request: bool,
    pub temps_stack: Vec<HashMap<String, Temp>>,
    pub active_compo: Rc<str>,
    pub stack: Vec<Value>,
    pub save_captions: HashMap<i64, String>,
    pub trace: bool,
    pub transition: Option<crate::compo::Transition>,
    pub flip_blocked: bool,
    /// Menu a right-click will close, chosen when the button went down.
    pub rclick_menu: Option<String>,
    pub screenshots: Vec<(String, i32, i32)>,
    /// Image copies for the frontend: (from, to), e.g. a mem: screenshot
    /// kept as a save: thumbnail.
    pub image_copies: Vec<(String, String)>,
    pub urls: Vec<String>,
    pub rng: u64,
    /// Fast-forward (skip) mode set by the frontend.
    pub skipping: bool,
    /// Input is ignored until this time (Flip with StopEvent).
    pub input_block_until: u64,
    /// Parsed LiveCinema files by pack path (None: not a cinema file).
    pub lcms: HashMap<String, Option<Rc<crate::lcm::Lcm>>>,
}

#[derive(Clone, Debug)]
pub enum Temp {
    Val(Value),
    /// Reference to an array element (DimTo result).
    Ref(Name, i64),
}

pub fn key(s: &str) -> String {
    // Delphi string lists compare names case-insensitively (ASCII only).
    s.to_ascii_uppercase()
}

impl Engine {
    pub fn new(host: Box<dyn Host>) -> Result<Engine, String> {
        let mut host = host;
        let game_j: J = serde_json::from_slice(&host.read("game.json").ok_or("pack has no game.json")?)
            .map_err(|e| e.to_string())?;
        let mut images = HashMap::new();
        if let Some(m) = game_j["images"].as_object() {
            for (k, v) in m {
                images.insert(
                    k.clone(),
                    (v["w"].as_i64().unwrap_or(0) as i32, v["h"].as_i64().unwrap_or(0) as i32, v["frames"].as_u64().unwrap_or(1) as u32),
                );
            }
        }
        for (k, w, h) in host.save_images() {
            images.insert(k, (w, h, 1));
        }
        let settings = game_j["settings"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|s| {
                let ty = VType::from_name(s["type"].as_str().unwrap_or(""));
                let v = match &s["value"] {
                    J::String(x) => Value::str(x),
                    J::Bool(b) => Value::Bool(*b),
                    J::Number(n) => {
                        if let Some(i) = n.as_i64() {
                            Value::Int(i)
                        } else {
                            Value::Float(n.as_f64().unwrap_or(0.0))
                        }
                    }
                    _ => Value::Int(0),
                };
                (s["name"].as_str().unwrap_or("").to_string(), ty, v)
            })
            .collect();
        let game = GameInfo {
            title: game_j["title"].as_str().unwrap_or("").to_string(),
            width: game_j["width"].as_i64().unwrap_or(800) as i32,
            height: game_j["height"].as_i64().unwrap_or(600) as i32,
            init: norm_page(game_j["init"].as_str().unwrap_or("")),
            exit: norm_page(game_j["exit"].as_str().unwrap_or("")),
            settings,
            images,
        };
        let sj: J = serde_json::from_slice(&host.read("scripts.json").ok_or("pack has no scripts.json")?)
            .map_err(|e| e.to_string())?;
        let mut interner = Interner::new();
        let mut scripts = HashMap::new();
        if let Some(m) = sj.as_object() {
            for (k, v) in m {
                scripts.insert(norm_page(k), Rc::new(parse_script(k, v, &mut interner)));
            }
        }
        drop(sj);
        let mut e = Engine {
            game,
            scripts,
            globals: HashMap::new(),
            threads: Vec::new(),
            next_thread: 1,
            compos: Compos::default(),
            now: 0,
            input: Input::default(),
            audio: Vec::new(),
            host,
            interner,
            history: Vec::new(),
            history_max: 200,
            read_text: HashSet::new(),
            cabinets: HashMap::new(),
            warned: HashSet::new(),
            quit: false,
            load_request: None,
            dirty: true,
            frame_count: 0,
            sound_on: true,
            db: HashMap::new(),
            screen_shot_request: false,
            temps_stack: Vec::new(),
            active_compo: Rc::from(""),
            stack: Vec::new(),
            save_captions: HashMap::new(),
            trace: std::env::var("LM_TRACE").is_ok(),
            transition: None,
            flip_blocked: false,
            rclick_menu: None,
            screenshots: Vec::new(),
            image_copies: Vec::new(),
            urls: Vec::new(),
            rng: 0x2545F4914F6CDD1D,
            skipping: false,
            input_block_until: 0,
            lcms: HashMap::new(),
        };
        e.load_persistent();
        e.reset_globals();
        let init = e.game.init.clone();
        e.start_main(&init, 0);
        Ok(e)
    }

    pub fn reset_globals(&mut self) {
        self.globals.clear();
        let settings = self.game.settings.clone();
        for (n, ty, v) in settings {
            self.globals.insert(key(&n), Var::new(ty, v));
        }
        self.load_persistent();
    }

    pub fn warn(&mut self, msg: String) {
        if self.warned.insert(msg.clone()) {
            self.host.log(&format!("[lm] {msg}"));
        }
    }

    pub fn script(&mut self, page: &str) -> Option<Rc<Script>> {
        let p = norm_page(page);
        if let Some(s) = self.scripts.get(&p) {
            return Some(s.clone());
        }
        self.warn(format!("missing script {page}"));
        None
    }

    fn new_frame(&self, script: Rc<Script>, pc: usize, params: Vec<Value>, sender: Rc<str>) -> Frame {
        Frame {
            script,
            pc,
            locals: HashMap::new(),
            params,
            result: Var::new(VType::Any, Value::str("")),
            result_to: None,
            sender,
        }
    }

    pub fn start_main(&mut self, page: &str, label: usize) {
        self.threads.retain(|t| !t.main);
        if let Some(s) = self.script(page) {
            let f = self.new_frame(s, label, Vec::new(), Rc::from(""));
            let id = self.next_thread;
            self.next_thread += 1;
            self.threads.insert(0, Thread { id, frames: vec![f], block: Block::Run, main: true, origin: None, loop_cmds: 0 });
        }
    }

    /// Resolve "page.lsc" or "page.lsc:label" handler strings.
    pub fn resolve_handler(&mut self, h: &str) -> Option<(Rc<Script>, usize)> {
        let h = h.trim();
        if h.is_empty() {
            return None;
        }
        let (page, label) = match h.rfind(':') {
            Some(i) if !h[..i].ends_with(':') && i > 1 => (&h[..i], Some(&h[i + 1..])),
            _ => (h, None),
        };
        let s = self.script(page)?;
        let pc = match label {
            None => 0,
            Some(l) => {
                if let Ok(n) = l.parse::<usize>() {
                    n
                } else {
                    let lk = key(l);
                    s.cmds
                        .iter()
                        .position(|c| &*c.t == "Label" && matches!(c.arg("Name"), Some(Arg::Str(n)) if key(n) == lk))
                        .map(|i| i + 1)
                        .unwrap_or(0)
                }
            }
        };
        Some((s, pc))
    }

    /// Spawn an event-handler thread for component `who`.
    pub fn fire(&mut self, who: &str, prop: u16, params: Vec<Value>) -> bool {
        let handler = match self.compos.get(who) {
            Some(c) => c.prop_str(prop),
            None => return false,
        };
        if handler.is_empty() {
            return false;
        }
        let who_rc: Rc<str> = Rc::from(who);
        // One live instance per (component, event) for repeating events.
        if matches!(prop, PR_ONIDLE | PR_ONPLAYING | PR_ONMOUSEMOVE) {
            if self.threads.iter().any(|t| t.origin.as_ref().map(|(n, p)| **n == *who && *p == prop).unwrap_or(false)) {
                return false;
            }
        }
        self.spawn(&handler, params, who_rc, Some(prop))
    }

    pub fn spawn(&mut self, handler: &str, params: Vec<Value>, sender: Rc<str>, prop: Option<u16>) -> bool {
        let Some((s, pc)) = self.resolve_handler(handler) else { return false };
        let f = self.new_frame(s, pc, params, sender.clone());
        let id = self.next_thread;
        self.next_thread += 1;
        if self.trace {
            self.host.log(&format!("spawn {handler} sender={sender}"));
        }
        self.threads.push(Thread { id, frames: vec![f], block: Block::Run, main: false, origin: prop.map(|p| (sender, p)), loop_cmds: 0 });
        true
    }

    /// Run a handler to completion right now (used for text events, which
    /// must finish before the message box continues).
    pub fn fire_sync(&mut self, who: &str, prop: u16, params: Vec<Value>) -> Option<u64> {
        let before = self.next_thread;
        if !self.fire(who, prop, params) {
            return None;
        }
        let id = before;
        self.run_thread_by_id(id);
        if self.threads.iter().any(|t| t.id == id) {
            Some(id)
        } else {
            None
        }
    }

    // ------------------------------------------------------------ variables

    fn sys_get(&mut self, name: &str, frame: Option<&Frame>) -> Option<Value> {
        let i = &self.input;
        Some(match name {
            "@SENDER" => Value::Str(frame.map(|f| f.sender.clone()).unwrap_or_else(|| Rc::from(""))),
            "@PARAMCOUNT" => Value::Int(frame.map(|f| f.params.len() as i64).unwrap_or(0)),
            "@RESULT" => frame.map(|f| f.result.value.clone()).unwrap_or_default(),
            "@SCRWIDTH" => Value::Int(self.game.width as i64),
            "@SCRHEIGHT" => Value::Int(self.game.height as i64),
            "@MOUSEX" => Value::Int(i.mouse_x as i64),
            "@MOUSEY" => Value::Int(i.mouse_y as i64),
            "@LCLICK" => Value::Bool(i.l_released),
            "@RCLICK" => Value::Bool(i.r_released),
            "@LPUSH" => Value::Bool(i.l_down),
            "@RPUSH" => Value::Bool(i.r_down),
            "@WHEELUP" => Value::Bool(i.wheel_up),
            "@WHEELDOWN" => Value::Bool(i.wheel_down),
            "@ACTIVECOMPO" => Value::Str(self.active_compo.clone()),
            "@HISTORYCOUNT" => Value::Int(self.history.len() as i64),
            "@HISTORYMAXCOUNT" => Value::Int(self.history_max as i64),
            "@TICKCOUNT" => Value::Int(self.now as i64),
            "@FULLSCR" => Value::Bool(true),
            "@SOUNDON" => Value::Bool(self.sound_on),
            "@DISPLAYMODEINDEX" => Value::Int(0),
            "@DISPLAYMODECOUNT" => Value::Int(1),
            "@MIDIPORT" => Value::str(""),
            // One bundled font stands in for every face; list it under the
            // name the games default to so the font menu has its entry.
            "@FONTS" => Value::str(BUNDLED_FONT),
            "@TITLE" => Value::string(self.game.title.clone()),
            "@STACKCOUNT" => Value::Int(self.stack.len() as i64),
            "@CGDITHER" => Value::Bool(false),
            "@TEMP" => Value::str(""),
            "@YEAR" | "@MONTH" | "@DAY" | "@HOUR" | "@MIN" | "@SEC" => {
                let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64 + self.host.utc_offset();
                let days = t.div_euclid(86400);
                let secs = t.rem_euclid(86400);
                // civil-from-days (Howard Hinnant)
                let z = days + 719468;
                let era = z.div_euclid(146097);
                let doe = z - era * 146097;
                let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
                let y = yoe + era * 400;
                let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
                let mp = (5 * doy + 2) / 153;
                let d = doy - (153 * mp + 2) / 5 + 1;
                let m = if mp < 10 { mp + 3 } else { mp - 9 };
                let y = if m <= 2 { y + 1 } else { y };
                Value::Int(match name {
                    "@YEAR" => y,
                    "@MONTH" => m,
                    "@DAY" => d,
                    "@HOUR" => secs / 3600,
                    "@MIN" => secs / 60 % 60,
                    _ => secs % 60,
                })
            }
            _ => return None,
        })
    }

    fn sys_index(&mut self, name: &str, idx: i64, frame: Option<&Frame>) -> Option<Value> {
        let i = &self.input;
        Some(match name {
            "@PARAMSTR" => frame
                .and_then(|f| f.params.get(idx as usize).cloned())
                .map(|v| Value::Str(v.to_str()))
                .unwrap_or_else(|| Value::str("")),
            "@KEYCLICK" => Value::Bool(match idx {
                256 => i.wheel_down,
                257 => i.wheel_up,
                k => i.keys_pressed.contains(&(k as u32)),
            }),
            "@KEYPUSH" | "@KEYREPEAT" => Value::Bool(i.keys_down.contains(&(idx as u32))),
            "@FONTS" => Value::str(if idx == 0 { BUNDLED_FONT } else { "" }),
            "@MIDIPORTS" => Value::str(""),
            "@RESULT" => frame.map(|f| f.result.get_index(idx)).unwrap_or_default(),
            _ => return None,
        })
    }

    /// Find a variable for reading/writing in thread `t`.
    pub fn var_mut<'a>(&'a mut self, t: Option<usize>, name: &str) -> Option<&'a mut Var> {
        let k = key(name);
        if k == "@RESULT" {
            let t = t?;
            return self.threads[t].frames.last_mut().map(|f| &mut f.result);
        }
        if let Some(ti) = t {
            let n = self.threads[ti].frames.len();
            if n > 0 {
                if self.threads[ti].frames[n - 1].locals.contains_key(&k) {
                    return self.threads[ti].frames[n - 1].locals.get_mut(&k).map(|(v, _)| v);
                }
                for fi in (0..n - 1).rev() {
                    if matches!(self.threads[ti].frames[fi].locals.get(&k), Some((_, 1))) {
                        return self.threads[ti].frames[fi].locals.get_mut(&k).map(|(v, _)| v);
                    }
                }
            }
        }
        self.globals.get_mut(&k)
    }

    pub fn var_exists(&mut self, t: Option<usize>, name: &str) -> bool {
        self.var_mut(t, name).is_some()
    }

    pub fn get_var(&mut self, t: Option<usize>, name: &str) -> Value {
        if name.starts_with('@') {
            let k = key(name);
            let frame = t.and_then(|ti| self.threads[ti].frames.last().cloned());
            if let Some(v) = self.sys_get(&k, frame.as_ref()) {
                return v;
            }
        }
        match self.var_mut(t, name) {
            Some(v) => v.value.clone(),
            None => Value::str(""),
        }
    }

    pub fn set_var(&mut self, t: Option<usize>, name: &str, v: Value) {
        if name.starts_with('@') {
            match key(name).as_str() {
                "@SOUNDON" => {
                    self.sound_on = v.to_bool();
                    return;
                }
                "@HISTORYMAXCOUNT" => {
                    self.history_max = v.to_int().max(0) as usize;
                    return;
                }
                "@ACTIVECOMPO" => {
                    self.active_compo = v.to_str();
                    return;
                }
                "@RESULT" => {}
                _ => return,
            }
        }
        if let Some(var) = self.var_mut(t, name) {
            var.set(v);
        } else {
            self.globals.insert(key(name), Var::new(VType::Any, v));
        }
    }

    pub fn get_index(&mut self, t: Option<usize>, name: &str, idx: i64) -> Value {
        if name.starts_with('@') {
            let k = key(name);
            let frame = t.and_then(|ti| self.threads[ti].frames.last().cloned());
            if let Some(v) = self.sys_index(&k, idx, frame.as_ref()) {
                return v;
            }
        }
        match self.var_mut(t, name) {
            Some(v) => v.get_index(idx),
            None => Value::str(""),
        }
    }

    pub fn set_index(&mut self, t: Option<usize>, name: &str, idx: i64, v: Value) {
        if let Some(var) = self.var_mut(t, name) {
            var.set_index(idx, v);
        } else {
            let mut var = Var::new(VType::Any, Value::Int(0));
            var.set_index(idx, v);
            self.globals.insert(key(name), var);
        }
    }

    /// Array contents of a variable (or @ParamStr).
    pub fn get_array(&mut self, t: Option<usize>, name: &str) -> Vec<Value> {
        let k = key(name);
        if k == "@PARAMSTR" {
            return t.and_then(|ti| self.threads[ti].frames.last()).map(|f| f.params.clone()).unwrap_or_default();
        }
        match self.var_mut(t, name) {
            Some(v) => v.array.clone().unwrap_or_default(),
            None => Vec::new(),
        }
    }

    pub fn set_array(&mut self, t: Option<usize>, name: &str, a: Vec<Value>) {
        if self.var_mut(t, name).is_none() {
            self.globals.insert(key(name), Var::new(VType::Any, Value::Int(0)));
        }
        if let Some(var) = self.var_mut(t, name) {
            let ty = var.ty;
            let a: Vec<Value> = a.into_iter().map(|x| ty.coerce(x)).collect();
            // The bare name reads element 0, as `a[0]` of a scalar reads the
            // scalar: the shake script's "list == \"\"" tests whether it is empty.
            var.value = a.first().cloned().unwrap_or_else(|| ty.default_value());
            var.array = Some(a);
        }
    }

    // ------------------------------------------------------------ expressions

    fn temp_get(&self, name: &str) -> Option<Temp> {
        self.temps_stack.last().and_then(|m| m.get(name).cloned())
    }

    pub fn operand(&mut self, t: Option<usize>, o: &Operand) -> Value {
        match o {
            Operand::Lit(v) => v.clone(),
            Operand::Var(n) => self.read_name(t, n),
        }
    }

    fn read_name(&mut self, t: Option<usize>, n: &str) -> Value {
        match self.temp_get(n) {
            Some(Temp::Val(v)) => v,
            Some(Temp::Ref(arr, i)) => self.get_index(t, &arr, i),
            None => self.get_var(t, n),
        }
    }

    fn write_name(&mut self, t: Option<usize>, n: &str, v: Value) {
        match self.temp_get(n) {
            Some(Temp::Ref(arr, i)) => self.set_index(t, &arr, i, v),
            _ => {
                if n.starts_with("____") {
                    if let Some(m) = self.temps_stack.last_mut() {
                        m.insert(n.to_string(), Temp::Val(v));
                    }
                } else {
                    self.set_var(t, n, v);
                }
            }
        }
    }

    pub fn eval(&mut self, t: Option<usize>, e: &Expr) -> Value {
        if e.ops.is_empty() {
            return Value::str("");
        }
        self.temps_stack.push(HashMap::new());
        let mut last = Value::str("");
        for op in &e.ops {
            let v = match op.kind {
                OpKind::DimTo => {
                    // Build a reference to array element(s).
                    let base = match &op.args[0] {
                        Operand::Var(n) => match self.temp_get(n) {
                            Some(Temp::Ref(a, _)) => a,
                            _ => n.clone(),
                        },
                        Operand::Lit(v) => self.interner.get(&v.to_str()),
                    };
                    let idx = op.args.get(1).map(|o| self.operand(t, o).to_int()).unwrap_or(0);
                    if let Some(m) = self.temps_stack.last_mut() {
                        m.insert(op.dest.to_string(), Temp::Ref(base.clone(), idx));
                    }
                    last = self.get_index(t, &base, idx);
                    continue;
                }
                OpKind::Func => {
                    let f = op.func.clone().unwrap_or_else(|| Rc::from(""));
                    crate::funcs::call(self, t, &f, &op.args)
                }
                OpKind::To | OpKind::None => op.args.first().map(|o| self.operand(t, o)).unwrap_or_default(),
                k => {
                    let a = op.args.first().map(|o| self.operand(t, o)).unwrap_or_default();
                    let b = op.args.get(1).map(|o| self.operand(t, o)).unwrap_or_default();
                    binop(k, &a, &b)
                }
            };
            self.write_name(t, &op.dest, v.clone());
            last = v;
        }
        // The value of the expression is its last destination.
        if let Some(op) = e.ops.last() {
            last = self.read_name(t, &op.dest.clone());
        }
        self.temps_stack.pop();
        last
    }

    pub fn eval_cmd(&mut self, t: Option<usize>, c: &Cmd, k: &str) -> Value {
        match c.arg(k) {
            Some(Arg::Expr(e)) => {
                let e = e.clone();
                self.eval(t, &e)
            }
            Some(Arg::Str(s)) => Value::Str(s.clone()),
            Some(Arg::Int(i)) => Value::Int(*i),
            _ => Value::str(""),
        }
    }

    // ------------------------------------------------------------ scheduler

    /// Advance the world by `dt` ms with the current input.
    pub fn tick(&mut self, dt: u64) {
        self.now += dt;
        self.frame_count += 1;
        if let Some(slot) = self.load_request.take() {
            crate::save::load_slot(self, &slot);
        }
        crate::compo::update(self, dt);
        // Focus is lost when the focused component goes away.
        if !self.active_compo.is_empty() && !self.compos.exists(&self.active_compo) {
            self.active_compo = Rc::from("");
        }
        if self.now < self.input_block_until {
            self.input.drop_events();
        }
        self.input.consumed = false;
        crate::compo::dispatch_input(self);
        self.run_threads();
        if self.input.consumed {
            self.input.drop_events();
        }
        crate::compo::fire_idle(self);
        self.run_threads();
        if self.quit {
            return;
        }
        self.input.l_pressed = false;
        self.input.l_released = false;
        self.input.r_pressed = false;
        self.input.r_released = false;
        self.input.wheel_up = false;
        self.input.wheel_down = false;
        self.input.keys_pressed.clear();
        self.input.text.clear();
    }

    pub fn run_threads(&mut self) {
        // Event threads first (they act like interrupts), then main.
        let mut guard = 0;
        loop {
            guard += 1;
            let ids: Vec<u64> = {
                let mut v: Vec<&Thread> = self.threads.iter().collect();
                v.sort_by_key(|t| (t.main, t.id));
                v.iter().filter(|t| self.runnable(t)).map(|t| t.id).collect()
            };
            if ids.is_empty() || guard > 64 {
                break;
            }
            for id in ids {
                self.run_thread_by_id(id);
            }
        }
    }

    fn runnable(&self, t: &Thread) -> bool {
        match t.block {
            Block::Run => true,
            Block::Yield => false,
            Block::Until(tm) => self.now >= tm,
            Block::Wait { .. } => true,
        }
    }

    pub fn run_thread_by_id(&mut self, id: u64) {
        let Some(mut ti) = self.threads.iter().position(|t| t.id == id) else { return };
        match self.threads[ti].block {
            Block::Until(tm) if self.now < tm => return,
            Block::Yield => {
                return;
            }
            _ => {}
        }
        if let Block::Wait { until } = self.threads[ti].block.clone() {
            // Re-check the Wait condition.
            let (script, pc) = {
                let f = self.threads[ti].frames.last().unwrap();
                (f.script.clone(), f.pc)
            };
            let c = &script.cmds[pc];
            let cond = self.eval_cmd(Some(ti), c, "Calc").to_bool();
            let Some(nti) = self.threads.iter().position(|t| t.id == id) else { return };
            ti = nti;
            let timed_out = until.map(|u| self.now >= u).unwrap_or(false);
            if cond && !timed_out {
                return;
            }
            self.threads[ti].frames.last_mut().unwrap().pc += 1;
        }
        self.threads[ti].block = Block::Run;
        let mut budget = 200_000u32;
        loop {
            let Some(ti) = self.threads.iter().position(|t| t.id == id) else { return };
            if !matches!(self.threads[ti].block, Block::Run) || self.quit {
                return;
            }
            if self.threads[ti].frames.is_empty() {
                self.threads.remove(ti);
                return;
            }
            budget -= 1;
            if budget == 0 {
                self.threads[ti].block = Block::Yield;
                return;
            }
            self.step(ti);
        }
    }

    /// Wake yielded threads (called once per frame by update).
    pub fn wake_yielded(&mut self) {
        for t in &mut self.threads {
            if matches!(t.block, Block::Yield) {
                t.block = Block::Run;
            }
        }
    }

    fn ret(&mut self, ti: usize) {
        let f = self.threads[ti].frames.pop().unwrap();
        if let Some(caller) = self.threads[ti].frames.last_mut() {
            let _ = caller;
            if let Some(to) = &f.result_to {
                let v = if f.result.array.is_some() { None } else { Some(f.result.value.clone()) };
                match v {
                    Some(v) => self.set_var(Some(ti), to, v),
                    None => {
                        let a = f.result.array.clone().unwrap_or_default();
                        self.set_array(Some(ti), to, a);
                    }
                }
            }
        }
    }

    /// Skip a block: return the index of the first command after `pc`
    /// whose indent is <= `indent`.
    fn block_end(cmds: &[Cmd], pc: usize, indent: u32) -> usize {
        let mut j = pc + 1;
        while j < cmds.len() && (cmds[j].indent > indent || cmds[j].mute && cmds[j].indent >= indent && is_comment(&cmds[j])) {
            j += 1;
        }
        j
    }

    fn step(&mut self, ti: usize) {
        let (script, pc) = {
            let f = self.threads[ti].frames.last().unwrap();
            (f.script.clone(), f.pc)
        };
        if pc >= script.cmds.len() {
            self.ret(ti);
            return;
        }
        let c = &script.cmds[pc];
        if c.mute {
            self.threads[ti].frames.last_mut().unwrap().pc += 1;
            return;
        }
        let t = Some(ti);
        let tid = self.threads[ti].id;
        let mut next = pc + 1;
        if self.trace {
            let tid = self.threads[ti].id;
            self.host.log(&format!("[t{tid}] {}:{pc} {}", script.name, c.t));
        }
        match &*c.t {
            "If" => {
                let cond = self.eval_cmd(t, c, "Calc").to_bool();
                if !cond {
                    // Walk the Elseif/Else chain at this indent.
                    let mut j = Engine::block_end(&script.cmds, pc, c.indent);
                    next = j;
                    while j < script.cmds.len() && script.cmds[j].indent == c.indent {
                        let cj = &script.cmds[j];
                        if &*cj.t == "Elseif" {
                            if !cj.mute && self.eval_cmd(t, cj, "Calc").to_bool() {
                                next = j + 1;
                                break;
                            }
                            j = Engine::block_end(&script.cmds, j, c.indent);
                            next = j;
                        } else if &*cj.t == "Else" {
                            next = j + 1;
                            break;
                        } else {
                            next = j;
                            break;
                        }
                    }
                }
            }
            "Elseif" => {
                // Reached after a taken branch: skip the rest of the chain.
                let mut j = Engine::block_end(&script.cmds, pc, c.indent);
                while j < script.cmds.len() && script.cmds[j].indent == c.indent && matches!(&*script.cmds[j].t, "Elseif" | "Else") {
                    j = Engine::block_end(&script.cmds, j, c.indent);
                }
                next = j;
            }
            "Else" => {
                // Reached after a taken branch: skip the else block.
                next = Engine::block_end(&script.cmds, pc, c.indent);
            }
            "Label" | "Comment" | "IFDEF" | "IFNDEF" | "ENDIF" => {}
            "Jump" => {
                let cond = match c.expr("Calc") {
                    Some(e) if !e.is_empty() => self.eval_cmd(t, c, "Calc").to_bool(),
                    _ => true,
                };
                if cond {
                    if let Some(Arg::Label(p, l)) = c.arg("Page") {
                        let (p, l) = (p.clone(), *l);
                        if let Some(s) = self.script(&p) {
                            let ti = self.threads.iter().position(|x| x.id == tid).unwrap_or(ti);
                            let f = self.threads[ti].frames.last_mut().unwrap();
                            f.script = s;
                            f.pc = l;
                            return;
                        }
                    }
                }
            }
            "Call" => {
                let cond = match c.expr("Calc") {
                    Some(e) if !e.is_empty() => self.eval_cmd(t, c, "Calc").to_bool(),
                    _ => true,
                };
                if cond {
                    if let Some(Arg::Label(p, l)) = c.arg("Page") {
                        let (p, l) = (p.clone(), *l);
                        let mut params = Vec::new();
                        if let Some(Arg::Exprs(es)) = c.arg("Params") {
                            for e in es.clone() {
                                params.push(self.eval(t, &e));
                            }
                        }
                        if let Some(s) = self.script(&p) {
                            let sender = self.threads[ti].frames.last().unwrap().sender.clone();
                            let mut f = self.new_frame(s, l, params, sender);
                            let r = c.string("Result").unwrap_or_else(|| Rc::from(""));
                            if !r.is_empty() {
                                f.result_to = Some(r);
                            }
                            self.threads[ti].frames.last_mut().unwrap().pc = next;
                            self.threads[ti].frames.push(f);
                            return;
                        }
                    }
                }
            }
            "Exit" => {
                let cond = match c.expr("Calc") {
                    Some(e) if !e.is_empty() => self.eval_cmd(t, c, "Calc").to_bool(),
                    _ => true,
                };
                if cond {
                    self.ret(ti);
                    return;
                }
            }
            "Wait" => {
                let tm = self.eval_cmd(t, c, "Time").to_int();
                let has_cond = c.expr("Calc").map(|e| !e.is_empty()).unwrap_or(false);
                let cond = if has_cond { self.eval_cmd(t, c, "Calc").to_bool() } else { true };
                if cond && (tm > 0 || has_cond) {
                    let until = if tm > 0 { Some(self.now + tm as u64) } else { None };
                    self.threads[ti].block = Block::Wait { until };
                    return;
                }
            }
            "WhileInit" => {
                self.eval_cmd(t, c, "Calc");
            }
            "While" => {
                let cond = self.eval_cmd(t, c, "Calc").to_bool();
                self.threads[ti].loop_cmds = 0;
                if !cond {
                    next = c.int("End").unwrap_or(next as i64) as usize;
                }
            }
            "WhileLoop" => {
                self.eval_cmd(t, c, "Calc");
                let ti2 = self.threads.iter().position(|x| x.id == tid);
                if let Some(start) = c.int("Start") {
                    next = start as usize;
                    // An idle polling loop: give the frame back.
                    if let Some(ti2) = ti2 {
                        if self.threads[ti2].loop_cmds <= 3 {
                            self.threads[ti2].frames.last_mut().unwrap().pc = next;
                            self.threads[ti2].block = Block::Yield;
                            return;
                        }
                    }
                }
            }
            "Break" | "Continue" => {
                let cond = match c.expr("Calc") {
                    Some(e) if !e.is_empty() => self.eval_cmd(t, c, "Calc").to_bool(),
                    _ => true,
                };
                if cond {
                    if let Some(n) = c.int("End").or(c.int("Start")) {
                        next = n as usize;
                    }
                }
            }
            "Calc" => {
                self.eval_cmd(t, c, "Calc");
            }
            "VarNew" => {
                let name = c.string("Name").unwrap_or_else(|| Rc::from(""));
                let ty = c.vtype();
                let init = match c.expr("InitVal") {
                    Some(e) if !e.is_empty() => {
                        let e = e.clone();
                        self.eval(t, &e)
                    }
                    _ => ty.default_value(),
                };
                let scope = c.int("Scope").unwrap_or(0);
                let var = Var::new(ty, init);
                // 0 and 3 are both game-wide: the games declare the CG and
                // scene lists, the player name and the route flags with 3
                // inside init pages that return right away.
                if scope == 0 || scope == 3 {
                    self.globals.insert(key(&name), var);
                } else if let Some(ti) = self.threads.iter().position(|x| x.id == tid) {
                    self.threads[ti].frames.last_mut().unwrap().locals.insert(key(&name), (var, scope as u8));
                }
            }
            "VarDel" => {
                let name = c.string("Name").unwrap_or_else(|| Rc::from(""));
                let k = key(&name);
                let f = self.threads[ti].frames.last_mut().unwrap();
                if f.locals.remove(&k).is_none() {
                    self.globals.remove(&k);
                }
            }
            "GetProp" => {
                let obj = self.eval_cmd(t, c, "ObjName").to_str();
                let prop = self.eval_cmd(t, c, "ObjProp").to_int();
                let v = crate::compo::get_prop(self, &obj, (prop + 1) as u16);
                let vn = c.string("VarName").unwrap_or_else(|| Rc::from(""));
                self.set_var(t, &vn, v);
            }
            "SetProp" => {
                let obj = self.eval_cmd(t, c, "ObjName").to_str();
                let prop = self.eval_cmd(t, c, "ObjProp").to_int();
                let v = self.eval_cmd(t, c, "Value");
                crate::compo::set_prop(self, &obj, (prop + 1) as u16, v);
            }
            "ObjDel" => {
                let n = self.eval_cmd(t, c, "Name").to_str();
                for part in split_names(&n) {
                    if self.compos.exists(&part) {
                        self.compos.delete(&part, &mut self.audio);
                    } else {
                        self.compos.delete_motion(&part);
                    }
                }
                self.dirty = true;
            }
            "TextIns" => {
                let target = self.eval_cmd(t, c, "Target").to_str();
                let hist = self.eval_cmd(t, c, "Hist").to_bool();
                let wait = self.eval_cmd(t, c, "Wait").to_bool();
                if let Some(Arg::Novel(n)) = c.arg("Text") {
                    let n = n.clone();
                    let read = !self.read_text.insert((script.name.clone(), pc));
                    crate::text::insert(self, &target, n, hist, read);
                    if wait {
                        // Not used by these games' novel system; treat as no-op.
                    }
                }
            }
            "TextClr" => {
                let target = self.eval_cmd(t, c, "Target").to_str();
                crate::text::clear(self, &target);
            }
            "ClrHist" => {
                self.history.clear();
            }
            "ClrRead" => {
                self.read_text.clear();
            }
            "Flip" => {
                crate::compo::flip(self, t, c);
            }
            "MovieStop" => {
                let target = self.eval_cmd(t, c, "Target").to_str();
                let time = self.eval_cmd(t, c, "Time").to_int();
                crate::compo::stop_media(self, &target, time);
            }
            "MediaPlay" => {
                let target = self.eval_cmd(t, c, "Target").to_str();
                crate::compo::play_media(self, &target);
            }
            "Menu" | "BoxNew" | "ImgNew" | "MesNew" | "Timer" | "Movie" | "Cinema" | "Caption" | "Button"
            | "ParticleNew" | "FireNew" | "Sound" | "EditNew" | "MemoNew" | "MapImgNew" | "WaveNew" | "TileNew"
            | "SliderNew" | "ScrollbarNew" | "GaugeNew" | "CGCaption" | "PrevMenuNew" => {
                crate::compo::create(self, t, c);
            }
            "MenuClose" => {
                let target = self.eval_cmd(t, c, "Target").to_str();
                self.compos.delete(&target, &mut self.audio);
            }
            "PropMotion" => {
                crate::compo::prop_motion(self, t, c);
            }
            "CallHist" => {
                crate::text::call_hist(self, t, c);
            }
            "FormatHist" => {}
            "SaveCabinet" | "LoadCabinet" => {
                crate::compo::cabinet(self, t, c);
            }
            "GameSave" => {
                crate::save::game_save(self, t, c);
            }
            "GameLoad" => {
                let no = self.eval_cmd(t, c, "No").to_str().to_string();
                self.load_request = Some(no);
                self.threads[ti].block = Block::Yield;
                self.threads[ti].frames.last_mut().unwrap().pc = next;
                return;
            }
            "PCReset" | "Reset" => {
                let all = c.int("AllClear").unwrap_or(1) != 0;
                let (p, l) = match c.arg("Page") {
                    Some(Arg::Label(p, l)) => (p.to_string(), *l),
                    _ => (self.game.init.clone(), 0),
                };
                crate::compo::clear_all(self);
                self.threads.clear();
                self.history.clear();
                if all {
                    self.reset_globals();
                }
                self.start_main(&p, l);
                return;
            }
            "Terminate" => {
                self.quit = true;
                return;
            }
            "DoEvent" => {
                self.threads[ti].frames.last_mut().unwrap().pc = next;
                self.threads[ti].block = Block::Yield;
                return;
            }
            other => {
                self.warn(format!("unsupported command {other} in {}:{pc}", script.name));
            }
        }
        if let Some(ti) = self.threads.iter().position(|x| x.id == tid && x.frames.last().map(|f| Rc::ptr_eq(&f.script, &script) && f.pc == pc).unwrap_or(false)) {
            self.threads[ti].frames.last_mut().unwrap().pc = next;
            self.threads[ti].loop_cmds = self.threads[ti].loop_cmds.saturating_add(1);
        }
    }

    // ------------------------------------------------------------ persistence

    /// Global "Status*" settings and the CG/scene flags survive restarts.
    pub fn load_persistent(&mut self) {
        if let Some(data) = self.host.save_read("system") {
            if let Ok(m) = serde_json::from_slice::<HashMap<String, Var>>(&data) {
                for (k, v) in m {
                    self.globals.insert(k, v);
                }
            }
        }
        if let Some(data) = self.host.save_read("read") {
            if let Ok(v) = serde_json::from_slice::<Vec<(String, usize)>>(&data) {
                self.read_text = v.into_iter().map(|(s, i)| (Rc::from(s.as_str()), i)).collect();
            }
        }
        if let Some(data) = self.host.save_read("captions") {
            if let Ok(v) = serde_json::from_slice::<HashMap<i64, String>>(&data) {
                self.save_captions = v;
            }
        }
    }

    pub fn save_persistent(&mut self) {
        let m: HashMap<String, Var> = self
            .globals
            .iter()
            .filter(|(k, _)| is_persistent(k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if let Ok(d) = serde_json::to_vec(&m) {
            self.host.save_write("system", &d);
        }
        let r: Vec<(String, usize)> = self.read_text.iter().map(|(s, i)| (s.to_string(), *i)).collect();
        if let Ok(d) = serde_json::to_vec(&r) {
            self.host.save_write("read", &d);
        }
        if let Ok(d) = serde_json::to_vec(&self.save_captions) {
            self.host.save_write("captions", &d);
        }
    }

    pub fn skip_transitions(&self) -> bool {
        self.skipping
    }

    pub fn display_list(&mut self) -> Vec<DrawItem> {
        crate::compo::display_list(self)
    }

    pub fn new_compo(&mut self, name: &str, kind: CompoKind) -> &mut Compo {
        self.compos.insert(name, kind, self.now)
    }
}

fn is_comment(c: &Cmd) -> bool {
    &*c.t == "Comment"
}

/// Global variables kept across sessions: user settings, unlocked
/// gallery/scene flags (LiveMaker's "Status" and "ステータス" prefixes).
pub fn is_persistent(k: &str) -> bool {
    k.starts_with("STATUS") || k.starts_with("ステータス") || k.starts_with("ＣＧ") || k.contains("フラグ") && k.starts_with("CG")
}

pub fn split_names(s: &str) -> Vec<String> {
    s.split(|c| c == '\r' || c == '\n' || c == ',')
        .map(|x| x.trim())
        .filter(|x| !x.is_empty())
        .map(|x| x.to_string())
        .collect()
}

pub fn binop(k: OpKind, a: &Value, b: &Value) -> Value {
    use OpKind::*;
    let both_int = matches!(a, Value::Int(_) | Value::Bool(_)) && matches!(b, Value::Int(_) | Value::Bool(_));
    let numeric = |v: &Value| match v {
        Value::Str(s) => !s.is_empty() && v.is_number_like(),
        _ => true,
    };
    match k {
        Plus => {
            if (a.is_str() && !numeric(a)) || (b.is_str() && !numeric(b)) || (a.is_str() && b.is_str()) {
                Value::string(format!("{}{}", a.to_str(), b.to_str()))
            } else if both_int || (is_intlike(a) && is_intlike(b)) {
                Value::Int(a.to_int().wrapping_add(b.to_int()))
            } else {
                Value::Float(a.to_float() + b.to_float())
            }
        }
        Minus => {
            if is_intlike(a) && is_intlike(b) {
                Value::Int(a.to_int().wrapping_sub(b.to_int()))
            } else {
                Value::Float(a.to_float() - b.to_float())
            }
        }
        Mul => {
            if is_intlike(a) && is_intlike(b) {
                Value::Int(a.to_int().wrapping_mul(b.to_int()))
            } else {
                Value::Float(a.to_float() * b.to_float())
            }
        }
        Div => {
            let d = b.to_float();
            if d == 0.0 {
                Value::Int(0)
            } else if is_intlike(a) && is_intlike(b) && a.to_int() % b.to_int().max(1).max(b.to_int()) == 0 && b.to_int() != 0 && a.to_int() % b.to_int() == 0 {
                Value::Int(a.to_int() / b.to_int())
            } else {
                Value::Float(a.to_float() / d)
            }
        }
        Mod => {
            let d = b.to_int();
            if d == 0 {
                Value::Int(0)
            } else {
                Value::Int(a.to_int() % d)
            }
        }
        Or => {
            if matches!(a, Value::Bool(_)) || matches!(b, Value::Bool(_)) {
                Value::Bool(a.to_bool() || b.to_bool())
            } else {
                Value::Int(a.to_int() | b.to_int())
            }
        }
        And => {
            if matches!(a, Value::Bool(_)) || matches!(b, Value::Bool(_)) {
                Value::Bool(a.to_bool() && b.to_bool())
            } else {
                Value::Int(a.to_int() & b.to_int())
            }
        }
        Xor => Value::Int(a.to_int() ^ b.to_int()),
        ShiftL => Value::Int(a.to_int() << (b.to_int() & 63)),
        ShiftR => Value::Int(a.to_int() >> (b.to_int() & 63)),
        ComboStr => Value::string(format!("{}{}", a.to_str(), b.to_str())),
        Equal | NEqual | Big | Small | EBig | ESmall => {
            let ord = compare(a, b);
            let r = match k {
                Equal => ord == std::cmp::Ordering::Equal,
                NEqual => ord != std::cmp::Ordering::Equal,
                Big => ord == std::cmp::Ordering::Greater,
                Small => ord == std::cmp::Ordering::Less,
                EBig => ord != std::cmp::Ordering::Less,
                _ => ord != std::cmp::Ordering::Greater,
            };
            Value::Bool(r)
        }
        _ => a.clone(),
    }
}

fn is_intlike(v: &Value) -> bool {
    match v {
        Value::Int(_) | Value::Bool(_) => true,
        Value::Float(_) => false,
        Value::Str(s) => s.trim().parse::<i64>().is_ok() || s.trim().is_empty(),
    }
}

pub fn compare(a: &Value, b: &Value) -> std::cmp::Ordering {
    let num = |v: &Value| match v {
        Value::Str(s) => {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                t.parse::<f64>().ok()
            }
        }
        _ => Some(v.to_float()),
    };
    if a.is_str() && b.is_str() {
        return a.to_str().cmp(&b.to_str());
    }
    match (num(a), num(b)) {
        (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal),
        _ => a.to_str().cmp(&b.to_str()),
    }
}
