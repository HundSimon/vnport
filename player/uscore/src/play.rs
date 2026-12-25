// SPDX-License-Identifier: GPL-3.0-or-later
//! Plays a story: runs the rows, waits for what they wait for, types the
//! text, and keeps the lines behind the player to roll back to.

use crate::anim::{Ease, Moving};
use crate::stage::{color, Kind, Lamp, Part, Part3, Stage};
use crate::story::{Memory, Row, Scenario};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;
use vnunity::text::letters;

/// The first file of a new game.
pub const START: &str = "Common/Scenario_Common_0_0";

/// What the engine reads from the pack.
pub trait Res {
    fn read(&mut self, name: &str) -> Option<Vec<u8>>;
    /// The width of a letter, for a size of 1.
    fn advance(&mut self, _font: &str, _letter: char) -> f32 {
        0.5
    }
}

/// Put the player's name where the script leaves a place for it.
pub fn with_name(text: &str, name: &str) -> String {
    text.replace("<name>", name)
}

/// The player's settings that change how a story plays.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pace {
    /// 0 to 1.
    pub text: f32,
    pub auto: f32,
    pub skip_unseen: bool,
    pub skip_past_choices: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum Wait {
    No,
    Seconds(f32),
    /// The player goes on.
    Next,
    Choice,
    Moving(Kind, String, Part3),
    Fading(Kind, String),
    /// Something shown once is over, or a screen was closed.
    Gone(Kind, String),
    Light(String),
    Camera,
    Curtain,
    Panel,
    SoundOver(String),
    SoundFading(String),
}

/// A row of scenario rows being run. The first track is the story itself;
/// others run beside it.
#[derive(Debug, Clone)]
struct Track {
    file: String,
    at: usize,
    side: bool,
    wait: Wait,
    over: bool,
}

#[derive(Debug, Clone)]
pub struct Sound {
    /// Tells apart two times the same file is played.
    pub serial: u64,
    /// "BGM" or "SE".
    pub kind: String,
    pub key: String,
    pub looped: bool,
    level: Moving<1>,
    fade: Moving<1>,
    stopping: bool,
}

impl Sound {
    pub fn volume(&self) -> f32 {
        self.level.now()[0] * self.fade.now()[0]
    }
    /// Its name in the pack.
    pub fn file(&self) -> String {
        let key = self.key.to_lowercase();
        format!("snd/{}/{}.ogg", self.kind.to_lowercase(), key.rsplit_once('.').map_or(key.as_str(), |x| x.0))
    }
}

/// A line of dialogue.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Line {
    pub speaker: String,
    /// In each language.
    pub text: [String; 3],
}

#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub text: [String; 3],
    pub enabled: bool,
    jump: String,
}

/// All that a rollback brings back.
#[derive(Debug, Clone)]
struct State {
    tracks: Vec<Track>,
    stage: Stage,
    sounds: Vec<Sound>,
    memory: Memory,
    line: Line,
    /// What the last row brought, for the history.
    piece: Line,
    /// Letters of the line that were there before it was added to.
    old: [usize; 3],
    layout: usize,
    panel: Moving<1>,
    choices: Vec<Choice>,
}

pub struct Play {
    now: State,
    files: HashMap<String, Rc<Scenario>>,
    effects: HashMap<String, Vec<Arc<Part>>>,
    past: Vec<State>,
    /// Which of `past` the player is at.
    here: usize,
    /// Rolling back stops here.
    barrier: usize,
    limit: i64,
    serial: u64,
    /// Letters shown of the line, in the player's language.
    shown: f32,
    typing: bool,
    since: f32,
    pub auto: bool,
    pub skip: bool,
    skip_wait: f32,
    /// Lines the player has seen: file -> row numbers.
    pub seen: BTreeMap<String, BTreeSet<i64>>,
    seen_before: bool,
    /// Something worth saving changed.
    pub dirty: bool,
    pub running: bool,
    /// What the player is called.
    pub name: String,
    /// Rows that could not be followed, for the log.
    pub notes: Vec<String>,
}

impl Play {
    pub fn new(res: &mut dyn Res, stage: Stage, patch: bool) -> Result<Play, String> {
        let raw = res.read("fx.json").ok_or("no fx.json")?;
        let effects: HashMap<String, Vec<Part>> = serde_json::from_slice(&raw).map_err(|e| format!("fx.json: {e}"))?;
        let mut memory = Memory::default();
        if patch {
            memory.flags.insert("Patch".into());
        }
        Ok(Play {
            now: State {
                tracks: Vec::new(),
                stage,
                sounds: Vec::new(),
                memory,
                line: Line::default(),
                piece: Line::default(),
                old: [0; 3],
                layout: 0,
                panel: Moving::new([0.0]),
                choices: Vec::new(),
            },
            files: HashMap::new(),
            effects: effects.into_iter().map(|(k, v)| (k, v.into_iter().map(Arc::new).collect())).collect(),
            past: Vec::new(),
            here: 0,
            barrier: 0,
            limit: -1,
            serial: 0,
            shown: 0.0,
            typing: false,
            since: 0.0,
            auto: false,
            skip: false,
            skip_wait: 0.0,
            seen: BTreeMap::new(),
            seen_before: false,
            dirty: false,
            running: false,
            name: String::new(),
            notes: Vec::new(),
        })
    }

    pub fn stage(&self) -> &Stage {
        &self.now.stage
    }
    pub fn stage_mut(&mut self) -> &mut Stage {
        &mut self.now.stage
    }
    pub fn sounds(&self) -> &[Sound] {
        &self.now.sounds
    }
    pub fn choices(&self) -> &[Choice] {
        &self.now.choices
    }
    pub fn line(&self) -> &Line {
        &self.now.line
    }
    pub fn layout(&self) -> usize {
        self.now.layout
    }
    pub fn panel(&self) -> f32 {
        self.now.panel.now()[0]
    }
    pub fn shown(&self) -> usize {
        self.shown as usize
    }
    /// Whether the text waits for the player.
    pub fn waiting(&self) -> bool {
        self.now.tracks.first().is_some_and(|t| t.wait == Wait::Next)
    }
    pub fn typing(&self) -> bool {
        self.typing
    }
    /// Where the story is, for the log.
    pub fn place(&self) -> String {
        self.now.tracks.first().map_or(String::new(), |t| {
            let id = self.files.get(&t.file).and_then(|f| f.rows.get(t.at)).map_or(-1, |r| r.id);
            format!("{} {id} {:?}", t.file, t.wait)
        })
    }

    fn serial(&mut self) -> u64 {
        self.serial += 1;
        self.serial
    }

    fn file(&mut self, res: &mut dyn Res, name: &str) -> Option<Rc<Scenario>> {
        if let Some(f) = self.files.get(name) {
            return Some(f.clone());
        }
        let path = format!("story/{}.json", name.replace('\\', "/").to_lowercase());
        let made = res.read(&path).ok_or("not in the pack".to_string()).and_then(|b| Scenario::load(&b));
        match made {
            Ok(s) => {
                self.files.insert(name.into(), Rc::new(s));
                self.files.get(name).cloned()
            }
            Err(e) => {
                self.notes.push(format!("{path}: {e}"));
                None
            }
        }
    }

    /// Start a story file from its beginning, on the stage as it is.
    pub fn start(&mut self, res: &mut dyn Res, file: &str) {
        let patch = self.now.memory.has("Patch");
        self.now.memory = Memory::default();
        if patch {
            self.now.memory.flags.insert("Patch".into());
        }
        self.past.clear();
        (self.here, self.barrier, self.limit) = (0, 0, -1);
        self.now.line = Line::default();
        self.now.layout = 0;
        self.now.panel.set([0.0]);
        self.now.choices.clear();
        (self.auto, self.skip, self.typing) = (false, false, false);
        self.running = self.file(res, file).is_some();
        self.now.tracks = vec![Track { file: file.into(), at: 0, side: false, wait: Wait::No, over: !self.running }];
    }

    /// Jump to a row of a file, for tests.
    pub fn start_at(&mut self, res: &mut dyn Res, file: &str, id: i64) {
        self.start(res, file);
        if let Some(f) = self.file(res, file) {
            self.now.tracks[0].at = f.rows.iter().position(|r| r.id >= id).unwrap_or(0);
        }
    }

    /// What the next `lines` lines of the script show: the kind, the file and,
    /// for a character, the skin. A frontend can get it ready.
    pub fn ahead(&self, lines: usize) -> Vec<(Kind, String, String)> {
        let mut out: Vec<(Kind, String, String)> = Vec::new();
        let Some(t) = self.now.tracks.first() else { return out };
        let Some(file) = self.files.get(&t.file) else { return out };
        let mut left = lines;
        for row in file.rows.iter().skip(t.at) {
            if row.keyword == "對話" {
                left = left.saturating_sub(1);
            }
            if left == 0 {
                break;
            }
            if row.s(0) != "開關" || !row.b(0, false) {
                continue;
            }
            let Some(kind) = Kind::of(&row.keyword, row.s(1)).filter(|k| *k != Kind::Effect) else { continue };
            let skin = if kind == Kind::Character { row.s(2) } else { "" };
            let new = (kind, crate::stage::file_key(kind, row.s(1)), skin.to_string());
            if !out.contains(&new) {
                out.push(new);
            }
        }
        out
    }

    pub fn stop(&mut self) {
        self.running = false;
        self.now.tracks.clear();
        self.past.clear();
        (self.auto, self.skip, self.typing) = (false, false, false);
        self.now.choices.clear();
        self.now.panel.set([0.0]);
    }

    // ---- sound ----

    pub fn play_sound(&mut self, kind: &str, key: &str, looped: bool, start: f32, target: f32, secs: f32) {
        if self.now.sounds.iter().any(|s| s.key == key && !s.stopping) {
            return;
        }
        self.now.sounds.retain(|s| s.key != key);
        let mut fade = Moving::new([start.clamp(0.0, 1.0)]);
        fade.go([target.clamp(0.0, 1.0)], secs, Ease::OutQuad);
        let serial = self.serial();
        self.now.sounds.push(Sound { serial, kind: kind.into(), key: key.into(), looped, level: Moving::new([1.0]), fade, stopping: false });
    }
    fn stop_sound(&mut self, key: &str, secs: f32) {
        for s in self.now.sounds.iter_mut().filter(|s| s.key == key) {
            s.stopping = true;
            s.fade.go([0.0], secs, Ease::OutQuad);
        }
    }
    pub fn stop_sounds(&mut self, secs: f32) {
        for s in &mut self.now.sounds {
            s.stopping = true;
            s.fade.go([0.0], secs, Ease::OutQuad);
        }
    }
    /// The player heard a sound to its end.
    pub fn sound_over(&mut self, serial: u64) {
        self.now.sounds.retain(|s| s.serial != serial || s.looped);
    }

    // ---- time ----

    pub fn update_sounds(&mut self, dt: f32) {
        for s in &mut self.now.sounds {
            s.level.step(dt);
            s.fade.step(dt);
        }
        self.now.sounds.retain(|s| !(s.stopping && !s.fade.busy()));
    }

    /// `dt` is real time; while skipping, the stage runs ten times as fast.
    /// `free` tells that no menu keeps the text from going on by itself.
    pub fn update(&mut self, res: &mut dyn Res, dt: f32, lang: usize, pace: Pace, free: bool) {
        let fast = if self.skip && self.running { 10.0 } else { 1.0 };
        self.now.stage.step(dt * fast);
        self.now.panel.step(dt * fast);
        self.type_text(dt, lang, pace);
        if !self.running {
            return;
        }
        if free {
            self.hurry(dt, lang, pace);
        }
        for i in 0..self.now.tracks.len() {
            if let Wait::Seconds(s) = &mut self.now.tracks[i].wait {
                *s -= dt * fast;
            }
        }
        // A side track started by a row runs from the same moment on.
        let mut i = 0;
        while i < self.now.tracks.len() {
            self.run(res, i, lang, pace);
            i += 1;
        }
        self.now.tracks.retain(|t| !t.side || !t.over);
        if self.now.tracks.iter().all(|t| t.over) {
            self.running = false;
            self.dirty = true;
        }
    }

    /// The line as it is shown.
    pub fn text(&self, lang: usize) -> String {
        with_name(&self.now.line.text[lang], &self.name)
    }
    fn letters(&self, lang: usize) -> usize {
        letters(&self.text(lang)).0.len()
    }

    fn type_text(&mut self, dt: f32, lang: usize, pace: Pace) {
        if !self.typing {
            self.since += dt;
            return;
        }
        let speed = if self.skip { 33.3333 } else { 8.33333 * 16f32.powf(pace.text) };
        self.shown += speed * dt * if self.skip { 10.0 } else { 1.0 };
        self.since += dt;
        if self.shown >= self.letters(lang) as f32 {
            self.finish_typing(lang);
        }
    }

    pub fn finish_typing(&mut self, lang: usize) {
        self.typing = false;
        self.shown = self.letters(lang) as f32;
    }

    /// Go on by itself, for auto and skip.
    fn hurry(&mut self, dt: f32, lang: usize, pace: Pace) {
        if !self.waiting() {
            self.skip_wait = 0.0;
            return;
        }
        if self.skip {
            self.skip_wait += dt;
            if !self.seen_before && !pace.skip_unseen {
                self.skip = false;
            } else if self.skip_wait >= 0.1 {
                self.skip_wait = 0.0;
                self.finish_typing(lang);
                self.go_on();
            }
        } else if self.auto && !self.typing {
            let n = (self.letters(lang) - self.now.old[lang].min(self.letters(lang))) as f32;
            let r = (n - 20.0) / (n + 20.0);
            let size = if r >= 0.0 { 6f32.powf(r) } else { 0.6f32.powf(-r) };
            let len = 20.0 / (4.0 * 4f32.powf(pace.auto)) * size;
            // Half a second at least after the last letter.
            let typed = n / (8.33333 * 16f32.powf(pace.text));
            if self.since >= len.max(typed + 0.5) {
                self.go_on();
            }
        }
    }

    fn go_on(&mut self) {
        if let Some(t) = self.now.tracks.first_mut().filter(|t| t.wait == Wait::Next) {
            t.wait = Wait::No;
        }
    }

    /// The player clicked: finish the text, or go on.
    pub fn next(&mut self, lang: usize) {
        if self.typing {
            self.finish_typing(lang);
        } else {
            self.go_on();
        }
    }

    pub fn set_auto(&mut self, on: bool) {
        self.auto = on;
        self.skip &= !on;
    }
    pub fn set_skip(&mut self, on: bool) {
        self.skip = on;
        self.auto &= !on;
        self.skip_wait = 0.0;
    }

    pub fn choose(&mut self, res: &mut dyn Res, i: usize) {
        let Some(c) = self.now.choices.get(i).filter(|c| c.enabled).cloned() else { return };
        let Some(t) = self.now.tracks.first().filter(|t| t.wait == Wait::Choice) else { return };
        let file = t.file.clone();
        self.now.choices.clear();
        match self.file(res, &file).and_then(|f| f.blocks.get(&c.jump).copied()) {
            Some(at) => {
                let t = &mut self.now.tracks[0];
                (t.at, t.wait) = (at + 1, Wait::No);
            }
            None => {
                self.notes.push(format!("{file}: no block {}", c.jump));
                self.now.tracks[0].over = true;
            }
        }
    }

    // ---- going back ----

    fn remember(&mut self) {
        // The place just left was gone back to and forward from: what came after it is no more.
        if !self.past.is_empty() {
            self.past.truncate(self.here + 1);
        }
        let mut s = self.now.clone();
        s.stage.settle();
        s.panel.settle();
        s.sounds.retain(|s| s.looped && !s.stopping);
        for x in &mut s.sounds {
            x.level.settle();
            x.fade.settle();
        }
        self.past.push(s);
        self.here = self.past.len() - 1;
        if self.limit >= 0 {
            self.barrier = self.barrier.max(self.here.saturating_sub(self.limit as usize));
        }
        self.dirty = true;
    }

    /// One line back (-1) or forward again (1).
    pub fn roll(&mut self, by: i32, lang: usize) -> bool {
        let to = self.here as i64 + by as i64;
        if self.past.is_empty() || to < self.barrier as i64 || to >= self.past.len() as i64 {
            return false;
        }
        self.here = to as usize;
        let mut s = self.past[self.here].clone();
        // A sound that is playing already goes on.
        for x in &mut s.sounds {
            if let Some(old) = self.now.sounds.iter().find(|o| o.key == x.key && o.looped) {
                x.serial = old.serial;
            }
        }
        self.now = s;
        self.auto = false;
        self.skip = false;
        self.seen_before = true;
        self.finish_typing(lang);
        true
    }

    /// The lines up to now that can still be rolled back to, oldest first.
    pub fn log(&self) -> impl DoubleEndedIterator<Item = &Line> {
        let to = if self.past.is_empty() { 0 } else { self.here + 1 };
        self.past[self.barrier.min(to)..to].iter().filter(|s| s.choices.is_empty()).map(|s| &s.piece)
    }

    // ---- rows ----

    fn done(&self, w: &Wait) -> bool {
        let s = &self.now.stage;
        match w {
            Wait::No => true,
            Wait::Seconds(t) => *t <= 0.0,
            Wait::Next | Wait::Choice => false,
            Wait::Moving(kind, key, part) => !s.moving(*kind, key, *part),
            Wait::Fading(kind, key) => !s.fading(*kind, key),
            Wait::Gone(kind, key) => !s.present(*kind, key),
            Wait::Light(name) => !s.light_moving(name),
            Wait::Camera => !(s.camera.pos.busy() || s.camera.rot.busy() || s.camera.fov.busy()),
            Wait::Curtain => !s.curtain_moving(),
            Wait::Panel => !self.now.panel.busy(),
            Wait::SoundOver(key) => !self.now.sounds.iter().any(|x| x.key == *key),
            Wait::SoundFading(key) => !self.now.sounds.iter().any(|x| x.key == *key && x.level.busy()),
        }
    }

    /// Run a track until it has to wait.
    fn run(&mut self, res: &mut dyn Res, i: usize, lang: usize, pace: Pace) {
        // No script does this much in one moment.
        for _ in 0..10_000 {
            let t = &self.now.tracks[i];
            if t.over || !self.done(&t.wait) {
                return;
            }
            let (name, at, side) = (t.file.clone(), t.at, t.side);
            let Some(file) = self.file(res, &name) else {
                self.now.tracks[i].over = true;
                return;
            };
            self.now.tracks[i].wait = Wait::No;
            let Some(row) = file.rows.get(at) else {
                self.now.tracks[i].over = true;
                return;
            };
            if row.keyword == "區塊" {
                self.now.tracks[i].at += 1;
                self.now.tracks[i].over = side;
                continue;
            }
            if row.keyword == "選項" && !side {
                self.offer(&file, at, pace);
                continue;
            }
            self.now.tracks[i].at += 1;
            if self.now.memory.meets(row.condition.as_ref()) {
                self.obey(res, i, &file, row, lang);
            }
        }
        self.notes.push(format!("the story goes round in circles at {}", self.place()));
        self.now.tracks[i].over = true;
    }

    fn offer(&mut self, file: &Scenario, at: usize, pace: Pace) {
        let rows: Vec<&Row> = file.rows[at..].iter().take_while(|r| r.keyword == "選項").collect();
        let end = at + rows.len();
        let mut list = Vec::new();
        for r in rows {
            let enabled = self.now.memory.meets(r.condition.as_ref());
            let patch = r.condition.as_ref().and_then(|c| c.flag.as_ref()).is_some_and(|f| f.eq_ignore_ascii_case("Patch"));
            if let Some(jump) = r.jump.clone().filter(|_| enabled || !patch) {
                list.push(Choice { text: r.texts(0), enabled, jump });
            }
        }
        let t = &mut self.now.tracks[0];
        if list.is_empty() {
            t.at = end;
            return;
        }
        t.wait = Wait::Choice;
        self.now.choices = list;
        self.skip &= pace.skip_past_choices;
        self.remember();
    }

    fn obey(&mut self, res: &mut dyn Res, i: usize, file: &Rc<Scenario>, row: &Row, lang: usize) {
        let (op, key) = (row.s(0), row.s(1));
        let wait = |on: bool, w: Wait| if on { w } else { Wait::No };
        let next = match row.keyword.as_str() {
            "對話" => self.say(i, row, lang),
            "對話框" => match op {
                "佈局切換" => {
                    self.now.layout = row.f(0, 0.0).max(0.0) as usize;
                    self.now.panel.set([0.0]);
                    Wait::No
                }
                "開關" => {
                    let on = row.b(0, true);
                    self.now.panel.go([if on { 1.0 } else { 0.0 }], row.f(0, 0.0), Ease::OutQuad);
                    if on && self.typing {
                        // The panel comes up with its text in place.
                        self.finish_typing(lang);
                    }
                    wait(row.b(1, false), Wait::Panel)
                }
                _ => self.strange(row),
            },
            "BGM" | "SE" => match op {
                "開關" if row.b(0, false) => {
                    let looped = row.b(1, false);
                    self.play_sound(&row.keyword, key, looped, row.f(0, 0.0), row.f(1, 1.0), row.f(2, 0.0));
                    wait(row.b(2, false) && !looped, Wait::SoundOver(key.into()))
                }
                "開關" => {
                    self.stop_sound(key, row.f(0, 0.0));
                    wait(row.b(1, false), Wait::SoundOver(key.into()))
                }
                "音量" => {
                    if let (Some(v), Some(s)) = (row.float(0), self.now.sounds.iter_mut().find(|s| s.key == key && !s.stopping)) {
                        s.level.go([v.clamp(0.0, 1.0)], row.f(1, 0.0), Ease::OutQuad);
                    }
                    wait(row.b(0, false), Wait::SoundFading(key.into()))
                }
                _ => self.strange(row),
            },
            "背景" | "CG" | "物件" | "立繪" => self.set_stage(row),
            "鏡頭" => {
                let s = &mut self.now.stage;
                match op {
                    "位移" => {
                        let to = row.xyz([0.0, 0.0, -10.0]);
                        s.camera.pos.go(to, row.f(3, 0.0), Ease::OutQuad);
                    }
                    "旋轉" => s.turn_camera(row.xyz([0.0; 3]), row.f(3, 0.0)),
                    "視野" => s.camera.fov.go([row.f(0, 60.0)], row.f(1, 0.0), Ease::OutQuad),
                    _ => return drop(self.strange(row)),
                }
                wait(row.b(0, false), Wait::Camera)
            }
            "光照" => self.set_light(row),
            "遮罩" => {
                let s = &mut self.now.stage;
                match op {
                    "開關" if row.b(0, false) => s.curtain_on(color(key).unwrap_or([0.0; 3]), row.f(0, 0.0), row.f(1, 1.0), row.f(2, 0.0)),
                    "開關" => s.curtain_off(row.f(0, 0.0)),
                    "淡入淡出" => {
                        s.curtain_fade(row.f(0, 1.0), row.f(1, 0.0));
                        self.now.tracks[i].wait = wait(row.b(0, false), Wait::Curtain);
                        return;
                    }
                    _ => return drop(self.strange(row)),
                }
                wait(row.b(1, false), Wait::Curtain)
            }
            "跳轉" => return self.jump(res, i, file, row),
            "參數" => {
                match op {
                    "旗標" if row.b(0, true) => drop(self.now.memory.flags.insert(key.into())),
                    "旗標" => drop(self.now.memory.flags.remove(key)),
                    "數值" => {
                        let v = self.now.memory.numbers.entry(key.into()).or_insert(0.0);
                        match row.s(2) {
                            "增加" => *v += row.f(0, 0.0),
                            "減少" => *v -= row.f(0, 0.0),
                            _ => *v = row.f(0, 0.0),
                        }
                    }
                    _ => return drop(self.strange(row)),
                }
                Wait::No
            }
            "暫停" => Wait::Seconds(row.f(0, 0.0)),
            "回溯" => {
                match op {
                    "上限" => self.limit = row.f(0, -1.0) as i64,
                    "鎖定" => self.barrier = self.past.len(),
                    _ => return drop(self.strange(row)),
                }
                Wait::No
            }
            _ => self.strange(row),
        };
        self.now.tracks[i].wait = next;
    }

    fn strange(&mut self, row: &Row) -> Wait {
        self.notes.push(format!("row {}: {} {} is not known", row.id, row.keyword, row.s(0)));
        Wait::No
    }

    fn say(&mut self, i: usize, row: &Row, lang: usize) -> Wait {
        let texts = row.texts(1);
        let empty = texts.iter().all(String::is_empty);
        if empty && row.s(0).is_empty() {
            self.now.line = Line::default();
            self.now.old = [0; 3];
            self.typing = false;
            return Wait::No;
        }
        let fresh = row.b(0, true);
        self.now.piece = Line { speaker: row.s(0).into(), text: texts.clone() };
        let line = &mut self.now.line;
        if fresh {
            line.text = texts;
            self.now.old = [0; 3];
        } else {
            for (k, t) in texts.iter().enumerate() {
                self.now.old[k] = letters(&with_name(&line.text[k], &self.name)).0.len();
                line.text[k].push_str(t);
            }
        }
        line.speaker = row.s(0).into();
        self.since = 0.0;
        self.skip_wait = 0.0;
        self.shown = self.now.old[lang] as f32;
        self.typing = true;
        if self.now.panel.target()[0] <= 0.0 {
            // Nobody sees it typed.
            self.finish_typing(lang);
        }
        if i > 0 {
            return Wait::No;
        }
        let place = self.now.tracks[i].file.clone();
        self.seen_before = !self.seen.entry(place).or_default().insert(row.id);
        self.now.tracks[i].wait = Wait::Next;
        self.remember();
        Wait::Next
    }

    fn set_stage(&mut self, row: &Row) -> Wait {
        let (op, key) = (row.s(0), row.s(1));
        let Some(kind) = Kind::of(&row.keyword, key) else { return self.strange(row) };
        let s = &mut self.now.stage;
        let part = match op {
            "位移" => Part3::Position,
            "旋轉" => Part3::Rotation,
            "縮放" => Part3::Scale,
            "淡入淡出" => {
                s.fade(kind, key, row.f(0, 1.0), row.f(1, 0.0));
                return if row.b(0, false) { Wait::Fading(kind, key.into()) } else { Wait::No };
            }
            "開關" => return self.toggle(row, kind, key),
            _ => return self.strange(row),
        };
        s.shift(kind, key, part, row.xyz(if part == Part3::Scale { [1.0; 3] } else { [0.0; 3] }), row.f(3, 0.0));
        if row.b(0, false) {
            Wait::Moving(kind, key.into(), part)
        } else {
            Wait::No
        }
    }

    fn toggle(&mut self, row: &Row, kind: Kind, key: &str) -> Wait {
        let s = &mut self.now.stage;
        if !row.b(0, false) {
            s.hide(kind, key, if kind == Kind::Character { 0.0 } else { row.f(0, 0.0) });
            return if row.b(1, false) { Wait::Gone(kind, key.into()) } else { Wait::No };
        }
        let alpha = (row.f(0, 0.0), row.f(1, 1.0));
        match kind {
            Kind::Character => {
                s.show(kind, key, (1.0, 1.0), 0.0, &[], false);
                s.play(key, row.s(2), row.f(0, 0.0).max(0.0) as usize, row.s(3));
                Wait::No
            }
            Kind::Effect => {
                let once = row.b(1, false);
                let file = crate::stage::file_key(kind, key);
                let Some(parts) = self.effects.get(&file) else {
                    self.notes.push(format!("no effect {file}"));
                    return Wait::No;
                };
                s.show(kind, key, alpha, row.f(2, 0.0), parts, once);
                match (row.b(2, false), once) {
                    (true, true) => Wait::Gone(kind, key.into()),
                    (true, false) => Wait::Fading(kind, key.into()),
                    _ => Wait::No,
                }
            }
            _ => {
                // A CG's row may have a size between the alphas and the time.
                let sized = kind == Kind::Cg && row.floats() > 3;
                if sized {
                    s.shift(kind, key, Part3::Scale, [row.f(2, 1.0); 3], 0.0);
                }
                s.show(kind, key, alpha, row.f(if sized { 3 } else { 2 }, 0.0), &[], false);
                if row.b(1, false) {
                    Wait::Fading(kind, key.into())
                } else {
                    Wait::No
                }
            }
        }
    }

    fn set_light(&mut self, row: &Row) -> Wait {
        let (op, name) = (row.s(0), row.s(1));
        let s = &mut self.now.stage;
        if op == "開關" {
            if row.b(0, false) {
                let lamp = match row.s(2) {
                    "Point" => Lamp::Point,
                    "Spot" => Lamp::Spot,
                    _ => Lamp::Directional,
                };
                s.light_on(name, lamp, color(row.s(3)).unwrap_or([1.0; 3]), (row.f(0, 0.0), row.f(1, 1.0)), row.f(2, 0.0));
            } else {
                s.light_off(name, row.f(0, 0.0));
            }
            return if row.b(1, false) { Wait::Light(name.into()) } else { Wait::No };
        }
        let Some(l) = s.light(name) else { return Wait::No };
        let ease = Ease::OutQuad;
        match op {
            "位移" => l.pos.go(row.xyz([0.0; 3]), row.f(3, 0.0), ease),
            "旋轉" => l.rot.go(row.xyz([0.0; 3]), row.f(3, 0.0), ease),
            "顏色" => l.color.go(color(row.s(2)).unwrap_or([1.0; 3]), row.f(0, 0.0), ease),
            "強度" => l.intensity.go([row.f(0, 1.0)], row.f(1, 0.0), ease),
            "範圍" => l.range.go([row.f(0, 10.0)], row.f(1, 0.0), ease),
            "角度" => {
                let outer = row.f(1, 30.0);
                l.cone.go([row.f(0, 21.8021).min(outer), outer], row.f(2, 0.0), ease);
            }
            _ => return self.strange(row),
        }
        if row.b(0, false) {
            Wait::Light(name.into())
        } else {
            Wait::No
        }
    }

    fn jump(&mut self, res: &mut dyn Res, i: usize, file: &Rc<Scenario>, row: &Row) {
        let Some(to) = row.jump.as_deref() else { return drop(self.strange(row)) };
        match row.s(0) {
            "檔案" if i == 0 => {
                let found = self.file(res, to).is_some();
                let t = &mut self.now.tracks[0];
                (t.file, t.at, t.over) = (to.into(), 0, !found);
                self.dirty = true;
            }
            "區塊" => match file.blocks.get(to) {
                Some(&at) if row.b(0, true) => self.now.tracks[i].at = at + 1,
                Some(&at) => {
                    let file = self.now.tracks[i].file.clone();
                    self.now.tracks.push(Track { file, at: at + 1, side: true, wait: Wait::No, over: false });
                }
                None => {
                    self.notes.push(format!("row {}: no block {to}", row.id));
                    self.now.tracks[i].over = true;
                }
            },
            _ => drop(self.strange(row)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Files(HashMap<&'static str, String>);
    impl Res for Files {
        fn read(&mut self, name: &str) -> Option<Vec<u8>> {
            self.0.get(name).map(|s| s.clone().into_bytes())
        }
    }

    fn row(id: i64, keyword: &str, s: &str, f: &str, b: &str, jump: &str, block: &str) -> String {
        let q = |x: &str| if x.is_empty() { "null".into() } else { format!("\"{x}\"") };
        format!(
            r#"{{"Block":{},"ID":{id},"Keyword":"{keyword}","ParamStrings":[{s}],"ParamFloats":[{f}],"ParamBools":[{b}],"Jump":{},"Condition":null}}"#,
            q(block),
            q(jump)
        )
    }

    const PACE: Pace = Pace { text: 0.5, auto: 0.5, skip_unseen: false, skip_past_choices: false };

    fn play(rows: &[String]) -> (Files, Play) {
        let mut f = Files(HashMap::from([("fx.json", "{}".to_string()), ("story/a.json", format!("[{}]", rows.join(",")))]));
        let mut p = Play::new(&mut f, Stage::default(), false).unwrap();
        p.start(&mut f, "a");
        (f, p)
    }

    fn line(id: i64, text: &str, fresh: bool) -> String {
        row(id, "對話", &format!(r#""me","{text}","{text}","{text}""#), "", if fresh { "true" } else { "false" }, "", "")
    }

    #[test]
    fn lines_choices_and_going_back() {
        let (mut f, mut p) = play(&[
            row(1, "對話框", r#""開關""#, "0", "true,true", "", ""),
            line(2, "one", true),
            line(3, "two", false),
            row(4, "選項", r#""l","l","l""#, "", "", "LEFT", ""),
            row(5, "選項", r#""r","r","r""#, "", "", "RIGHT", ""),
            row(6, "區塊", "", "", "", "", "LEFT"),
            line(7, "left", true),
            row(8, "區塊", "", "", "", "", "RIGHT"),
            line(9, "right", true),
        ]);
        p.update(&mut f, 0.0, 1, PACE, true);
        assert!(p.waiting() && p.typing());
        assert_eq!(p.line().text[1], "one");
        p.next(1);
        assert!(p.waiting() && !p.typing(), "the first click finishes the text");
        p.next(1);
        p.update(&mut f, 0.01, 1, PACE, true);
        assert_eq!(p.line().text[1], "onetwo");
        assert_eq!(p.shown(), 3, "only what was added is typed");
        p.next(1);
        p.next(1);
        p.update(&mut f, 0.01, 1, PACE, true);
        assert_eq!(p.choices().len(), 2);
        p.choose(&mut f, 1);
        p.update(&mut f, 0.01, 1, PACE, true);
        assert_eq!(p.line().text[1], "right");
        assert!(p.roll(-1, 1));
        assert_eq!(p.choices().len(), 2);
        assert!(p.roll(-1, 1) && p.roll(-1, 1) && !p.roll(-1, 1));
        assert_eq!((p.line().text[1].as_str(), p.log().count()), ("one", 1));
        assert!(p.roll(1, 1) && p.roll(1, 1));
        p.choose(&mut f, 0);
        p.update(&mut f, 0.01, 1, PACE, true);
        assert_eq!(p.line().text[1], "left");
        assert!(!p.roll(1, 1), "the other way is gone");
        assert!(p.notes.is_empty(), "{:?}", p.notes);
    }

    #[test]
    fn waits_and_side_tracks() {
        let (mut f, mut p) = play(&[
            row(1, "跳轉", r#""區塊""#, "", "false", "SIDE", ""),
            row(2, "背景", r#""開關","b.png""#, "0,1,1", "true,true", "", ""),
            line(3, "x", true),
            row(4, "跳轉", r#""區塊""#, "", "true", "END", ""),
            row(5, "區塊", "", "", "", "", "SIDE"),
            row(6, "暫停", "", "0.5", "", "", ""),
            row(7, "鏡頭", r#""位移""#, "1,2,-9,0", "false", "", ""),
            row(8, "區塊", "", "", "", "", "END"),
        ]);
        p.update(&mut f, 0.0, 0, PACE, true);
        assert!(!p.waiting());
        p.update(&mut f, 0.6, 0, PACE, true);
        assert_eq!(p.stage().camera.pos.now(), [1.0, 2.0, -9.0]);
        assert!(!p.waiting(), "the background is still coming in");
        p.update(&mut f, 0.6, 0, PACE, true);
        assert!(p.waiting());
        p.next(0);
        p.update(&mut f, 0.0, 0, PACE, true);
        assert!(!p.running);
    }
}
