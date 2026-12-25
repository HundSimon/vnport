// SPDX-License-Identifier: GPL-3.0-or-later
//! The game around the story: title, menus, settings, history, and what the
//! pointer and the keys do. It works on the game's own UI scene (ui.json).

use crate::anim::{Ease, Moving};
use crate::play::{with_name, Pace, Play, Res, START};
use crate::stage::{Kind, Lamp, Part3, Stage};
use crate::story::{table, Table};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use vnunity::{fnum, text, Node, NodeId, Rect, Ui};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub master: f32,
    pub bgm: f32,
    pub se: f32,
    pub mute: bool,
    pub text_speed: f32,
    pub auto_speed: f32,
    /// None follows the system.
    pub language: Option<usize>,
    pub skip_unseen: bool,
    pub skip_past_choices: bool,
    pub fullscreen: bool,
    pub size: (u32, u32),
    pub hide_tips: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            master: 1.0,
            bgm: 0.7,
            se: 0.8,
            mute: false,
            text_speed: 0.5,
            auto_speed: 0.5,
            language: None,
            skip_unseen: false,
            skip_past_choices: false,
            fullscreen: true,
            size: (1920, 1080),
            hide_tips: false,
        }
    }
}

impl Settings {
    /// How loud a sound of this kind is, 0 to 1.
    pub fn volume(&self, kind: &str) -> f32 {
        let v = if kind == "BGM" { self.bgm } else { self.se };
        if self.mute {
            0.0
        } else {
            (self.master * v).powi(2)
        }
    }
}

/// What is kept between runs.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    settings: Settings,
    seen: BTreeMap<String, BTreeSet<i64>>,
}

const SIZES: [(u32, u32); 6] = [(1280, 720), (1366, 768), (1600, 900), (1920, 1080), (2560, 1440), (3840, 2160)];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Enter,
    Back,
    Up,
    Down,
    Left,
    Right,
    PreviousTab,
    NextTab,
    Skip,
    Auto,
}

/// What the player did. Places are in the game's units.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Move(f32, f32),
    Down(f32, f32),
    Up(f32, f32),
    /// Up is positive.
    Wheel(f32),
    Key(Key),
    KeyUp(Key),
    Text(String),
    Erase,
}

/// What the app wants from the program around it.
#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    Quit,
    Save,
    /// Full screen, or else this size.
    Window(bool, (u32, u32)),
    /// Take text for a field here, or no more.
    Type(Option<Rect>),
    Open(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Title,
    Story,
    Menu,
    History,
    Settings,
    Quit,
    Leave,
    /// The interface is hidden.
    Bare,
    Name,
    Wishlist,
}

/// A part of the interface that fades in and out.
struct Panel {
    screen: Screen,
    node: NodeId,
    alpha: Moving<1>,
    open: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Knob {
    Text,
    Auto,
    Master,
    Bgm,
    Se,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pick {
    SkipSeen,
    StopAtChoice,
    Language,
    Display,
    Mute,
}

struct Tab {
    button: NodeId,
    pinned: NodeId,
    page: NodeId,
}

/// What is held down: where it began, and what it was on.
struct Held {
    from: (f32, f32),
    last: (f32, f32),
    on: Option<NodeId>,
    moved: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Cover {
    No,
    /// Going back to the title: closing, then opening again.
    Closing,
    Opening,
}

pub struct App {
    pub ui: Ui,
    pub play: Play,
    pub settings: Settings,
    pub asks: Vec<Ask>,
    /// 0 to 1: how blurred the stage is behind a menu.
    pub blur: f32,
    /// A finger, not a mouse: nothing is pointed at without a touch.
    pub touch: bool,
    /// The game's page in a shop, if its pack names one.
    store: String,
    system_language: usize,
    names: Table,
    words: Table,
    title: Value,
    canvas: NodeId,
    at: HashMap<&'static str, NodeId>,
    panels: Vec<Panel>,
    stack: Vec<Screen>,
    options: Vec<NodeId>,
    offered: usize,
    knobs: Vec<(Knob, NodeId)>,
    picks: Vec<(Pick, Vec<NodeId>)>,
    tabs: Vec<Tab>,
    tab: usize,
    dialogues: [NodeId; 3],
    pointer: Option<(f32, f32)>,
    held: Option<Held>,
    chosen: Option<NodeId>,
    /// Where `chosen` was last given its first value: the screen, its tab, and how many choices there were.
    chosen_for: (Screen, usize, usize),
    /// The same for the last frame, whose places are known.
    laid_out: (Screen, usize, usize),
    /// What was chosen on the screens that are behind the present one.
    chosen_before: Vec<(Screen, NodeId)>,
    skip_held: Option<f32>,
    cover: Cover,
    shade: Moving<1>,
    name: String,
    name_time: f32,
    /// The text the caret stands behind, while it is lit.
    pub caret: Option<NodeId>,
    roll_wait: f32,
    hint: Option<usize>,
    hint_alpha: f32,
    hint_lang: usize,
    time: f32,
    sizes: HashMap<String, (f32, f32)>,
}

fn interactable(d: &Value) -> bool {
    d["m_Interactable"].as_i64() != Some(0)
}

const PRESSABLE: [&str; 4] = ["Button", "Toggle", "Slider", "TMP_InputField"];
/// The player's name is at most this wide; an East Asian letter counts double.
const NAME_WIDTH: usize = 16;
const EDGE: f32 = 250.0;

impl App {
    pub fn new(res: &mut dyn Res, patch: bool, saved: Option<&[u8]>, system_language: usize, touch: bool) -> Result<App, String> {
        let mut json = |name: &str| -> Result<Value, String> {
            let raw = res.read(name).ok_or_else(|| format!("no {name}"))?;
            serde_json::from_slice(&raw).map_err(|e| format!("{name}: {e}"))
        };
        let (scene, title) = (json("ui.json")?, json("title.json")?);
        let store = json("game.json")?["store"].as_str().unwrap_or("").to_string();
        let mut ui = Ui::load(&scene, 1920.0, 1080.0);
        let words = table(&res.read("loc/ui.json").ok_or("no loc/ui.json")?)?;
        let names = table(&res.read("loc/names.json").ok_or("no loc/names.json")?)?;
        let saved: Saved = saved.and_then(|s| serde_json::from_slice(s).ok()).unwrap_or_default();

        let root = ui.find("[Global_UI]").ok_or("no [Global_UI] in the scene")?;
        let canvas = ui.find_in(root, "Canvas").ok_or("no Canvas in the scene")?;
        let object = |ui: &Ui, name: &str| -> Result<NodeId, String> {
            scene["objects"][name].as_str().and_then(|id| ui.by_src.get(id).copied()).ok_or_else(|| format!("no {name} in the pack"))
        };
        for (name, home) in [("MainMenu", "MainMenuView"), ("Settings", "SettingsView"), ("QuitConfirm", "PopupView"), ("ReturnMainConfirm", "PopupView")] {
            let (n, home) = (object(&ui, name)?, ui.find_in(canvas, home).ok_or("a menu has no place in the scene")?);
            ui.nodes[n].parent = Some(home);
            ui.nodes[home].children.push(n);
        }
        let (name_box, wishlist) = (object(&ui, "Object_Common_PlayerNameInput")?, object(&ui, "Object_Common_Wishlist")?);
        ui.nodes[canvas].parent = None;
        ui.roots = vec![canvas, name_box, wishlist];

        let mut at = HashMap::new();
        for name in [
            "MainMenu", "MenuPanel", "BacklogPanel", "Settings", "QuitConfirm", "ReturnMainConfirm", "RestoreButton", "Scenario", "ChoiceView", "ChoicePanel",
            "OptionContainer", "ChoiceOptionPool", "AutoSkipView", "AutoPanel", "SkipPanel", "InGameMenuView", "Backdrop", "HideUIView", "BacklogView", "Scroll View",
            "Viewport", "Content", "BacklogEntryPool", "ButtonPromptView", "Items", "ButtonPromptPanel", "TransitionView_Scenario", "TransitionView_System", "DisplayableView",
        ] {
            at.insert(name, ui.find_in(canvas, name).ok_or_else(|| format!("no {name} in the scene"))?);
        }
        at.insert("Name", name_box);
        at.insert("Wishlist", wishlist);
        for (name, inside) in [("PlayerNamePanel", name_box), ("InputField (TMP)", name_box), ("ConfirmButton", name_box), ("ContentPanel", name_box), ("BackgroundImage", name_box)] {
            at.insert(name, ui.find_in(inside, name).ok_or_else(|| format!("no {name} in the pack"))?);
        }
        let mut dialogues = [0; 3];
        for n in ui.descendants_with(at["Scenario"], "DialogueView") {
            let i = ui.comp(n, "DialogueView").and_then(|c| c.data["_layoutIndex"].as_i64()).unwrap_or(0);
            *dialogues.get_mut(i as usize).ok_or("a dialogue layout too many")? = n;
        }

        let panel = |screen, node: NodeId, open| Panel { screen, node, alpha: Moving::new([if open { 1.0 } else { 0.0 }]), open };
        let panels = vec![
            panel(Screen::Title, at["MainMenu"], true),
            panel(Screen::Menu, at["MenuPanel"], false),
            panel(Screen::History, at["BacklogPanel"], false),
            panel(Screen::Settings, at["Settings"], false),
            panel(Screen::Quit, at["QuitConfirm"], false),
            panel(Screen::Leave, at["ReturnMainConfirm"], false),
            panel(Screen::Bare, at["RestoreButton"], false),
        ];

        let mut app = App {
            play: Play::new(res, Stage::default(), patch)?,
            settings: saved.settings,
            asks: Vec::new(),
            blur: 0.0,
            touch,
            store,
            system_language,
            names,
            words,
            title,
            canvas,
            at,
            panels,
            stack: vec![Screen::Story, Screen::Title],
            options: Vec::new(),
            offered: 0,
            knobs: Vec::new(),
            picks: Vec::new(),
            tabs: Vec::new(),
            tab: 0,
            dialogues,
            pointer: None,
            held: None,
            chosen: None,
            chosen_for: (Screen::Bare, 0, 0),
            laid_out: (Screen::Bare, 0, 0),
            chosen_before: Vec::new(),
            skip_held: None,
            cover: Cover::No,
            shade: Moving::new([0.0]),
            name: String::new(),
            name_time: 0.0,
            caret: None,
            roll_wait: 0.0,
            hint: None,
            hint_alpha: 0.0,
            hint_lang: usize::MAX,
            time: 0.0,
            sizes: HashMap::new(),
            ui,
        };
        app.play.seen = saved.seen;
        app.find_settings()?;
        app.set_title();
        app.translate();
        app.show_settings();
        app.show_tab();
        Ok(app)
    }

    /// What to write to the save file.
    pub fn save(&self) -> Vec<u8> {
        let saved = Saved { settings: self.settings.clone(), seen: self.play.seen.clone() };
        serde_json::to_vec(&saved).unwrap_or_default()
    }

    pub fn lang(&self) -> usize {
        self.settings.language.unwrap_or(self.system_language).min(2)
    }
    pub fn canvas(&self) -> NodeId {
        self.canvas
    }
    /// The node whose place in the order the CGs have.
    pub fn picture_node(&self) -> NodeId {
        self.at["DisplayableView"]
    }
    pub fn screen(&self) -> Screen {
        *self.stack.last().unwrap_or(&Screen::Story)
    }

    // ---- settings ----

    fn find_settings(&mut self) -> Result<(), String> {
        let root = self.at["Settings"];
        let ui = &self.ui;
        let field = |page: &str, field: &str| -> Result<Value, String> {
            let n = ui.descendants_with(root, page).first().copied().ok_or_else(|| format!("no {page} in the pack"))?;
            Ok(ui.comp(n, page).map_or(Value::Null, |c| c.data[field].clone()))
        };
        let slider = |page: &str, name: &str| ui.ref_node(&field(page, name)?).ok_or_else(|| format!("no {name} in the pack"));
        let row = |page: &str, name: &str| -> Result<Vec<NodeId>, String> {
            let n = ui.ref_node(&field(page, name)?).ok_or_else(|| format!("no {name} in the pack"))?;
            let list = ui.comp(n, "SettingsOptionRowObject").map_or(Value::Null, |c| c.data["_toggles"].clone());
            Ok(list.as_array().into_iter().flatten().filter_map(|t| ui.ref_node(t)).collect())
        };
        let (game, text, show, sound) = ("SettingsGamePageObject", "SettingsTextPageObject", "SettingsDisplayPageObject", "SettingsSoundPageObject");
        self.knobs = vec![
            (Knob::Text, slider(text, "_textSpeedSlider")?),
            (Knob::Auto, slider(text, "_autoSpeedSlider")?),
            (Knob::Master, slider(sound, "_masterVolumeSlider")?),
            (Knob::Bgm, slider(sound, "_bgmVolumeSlider")?),
            (Knob::Se, slider(sound, "_seVolumeSlider")?),
        ];
        self.picks = vec![
            (Pick::SkipSeen, row(game, "_skipStoppedAtUnseenRow")?),
            (Pick::StopAtChoice, row(game, "_skipStoppedAtChoiceRow")?),
            (Pick::Language, row(text, "_languageRow")?),
            (Pick::Display, row(show, "_displayModeRow")?),
            (Pick::Mute, vec![slider(sound, "_muteToggle")?]),
        ];
        for (name, key) in [("_previousResolutionButton", "PreviousSize"), ("_nextResolutionButton", "NextSize"), ("_resolutionText", "Size")] {
            let n = slider(show, name)?;
            self.at.insert(key, n);
        }
        // Not offered on a screen of the usual shape.
        let wide = ui.ref_node(&field(show, "_wideScreen")?);
        let mut tabs = Vec::new();
        for n in ui.descendants_with(root, "UITabObject") {
            let d = &ui.comp(n, "UITabObject").ok_or("no tab")?.data;
            let (Some(pinned), Some(page)) = (ui.ref_node(&d["_pinnedSelectable"]), ui.ref_node(&d["_page"])) else { continue };
            tabs.push(Tab { button: n, pinned, page });
        }
        self.at.insert("CloseSettings", ui.find_in(root, "CloseButton").ok_or("the settings have no way out")?);
        self.at.insert("CloseHistory", ui.find_in(self.at["BacklogPanel"], "CloseButton").ok_or("the history has no way out")?);
        if let Some(n) = wide {
            self.ui.set_active(n, false);
        }
        if self.touch {
            // A phone's window cannot be changed, and it has no keys to explain.
            let useless: Vec<usize> = (0..tabs.len()).filter(|&i| ["SettingsDisplay", "SettingsControl"].contains(&self.ui.nodes[tabs[i].page].name.as_str())).collect();
            let places: Vec<([f32; 2], [f32; 2])> = tabs.iter().map(|t| (self.holder(t.button).rect.apos, self.holder(t.button).rect.pivot)).collect();
            for i in useless.into_iter().rev() {
                let t = tabs.remove(i);
                for n in [t.button, t.pinned, t.page] {
                    self.ui.set_active(n, false);
                }
            }
            // The others move up.
            for (t, place) in tabs.iter().zip(places) {
                let r = &mut self.holder(t.button).rect;
                (r.apos, r.pivot) = place;
            }
            if let Some(n) = self.ui.find_in(self.at["MenuPanel"], "HideTipButton") {
                self.ui.set_active(n, false);
            }
        }
        self.tabs = tabs;
        Ok(())
    }

    /// The node around another one.
    fn holder(&mut self, n: NodeId) -> &mut Node {
        let n = self.ui.nodes[n].parent.unwrap_or(n);
        &mut self.ui.nodes[n]
    }

    fn knob(&mut self, k: Knob) -> &mut f32 {
        let s = &mut self.settings;
        match k {
            Knob::Text => &mut s.text_speed,
            Knob::Auto => &mut s.auto_speed,
            Knob::Master => &mut s.master,
            Knob::Bgm => &mut s.bgm,
            Knob::Se => &mut s.se,
        }
    }

    fn picked(&self, p: Pick) -> usize {
        let s = &self.settings;
        match p {
            Pick::SkipSeen => !s.skip_unseen as usize,
            Pick::StopAtChoice => !s.skip_past_choices as usize,
            Pick::Language => self.lang(),
            Pick::Display => 2 * !s.fullscreen as usize,
            Pick::Mute => !s.mute as usize,
        }
    }

    fn pick(&mut self, p: Pick, i: usize) {
        let s = &mut self.settings;
        match p {
            Pick::SkipSeen => s.skip_unseen = i == 0,
            Pick::StopAtChoice => s.skip_past_choices = i == 0,
            Pick::Language => {
                s.language = Some(i);
                self.play.finish_typing(i);
                self.translate();
            }
            Pick::Display => {
                s.fullscreen = i < 2;
                self.asks.push(Ask::Window(i < 2, self.settings.size));
            }
            Pick::Mute => s.mute = !s.mute,
        }
        self.show_settings();
    }

    /// Put the settings on their sliders and switches.
    fn show_settings(&mut self) {
        for i in 0..self.knobs.len() {
            let (k, n) = self.knobs[i];
            let v = self.knob(k).clamp(0.0, 1.0);
            let Some(d) = self.ui.comp(n, "Slider").map(|c| c.data.clone()) else { continue };
            if let Some(f) = self.ui.ref_node(&d["m_FillRect"]) {
                self.set(f, "Image", "m_FillAmount", v.into());
            }
            if let Some(h) = self.ui.ref_node(&d["m_HandleRect"]) {
                let r = &mut self.ui.nodes[h].rect;
                (r.amin[0], r.amax[0]) = (v, v);
            }
        }
        for i in 0..self.picks.len() {
            let on = self.picked(self.picks[i].0);
            for (j, n) in self.picks[i].1.clone().into_iter().enumerate() {
                let mark = self.ui.comp(n, "Toggle").map(|c| c.data["graphic"].clone()).unwrap_or_default();
                if let Some(m) = self.ui.ref_node(&mark) {
                    self.ui.set_active(m, j == on);
                }
                let [r, g, b] = if j == on { [255.0, 243.0, 211.0] } else { [180.0, 163.0, 129.0] };
                if let Some(t) = self.ui.nodes[n].children.iter().copied().find(|&t| self.ui.has(t, "TextMeshProUGUI")) {
                    self.ui.nodes[t].tint = Some([r / 255.0, g / 255.0, b / 255.0, 1.0]);
                }
            }
        }
        let (w, h) = self.settings.size;
        self.ui.set_text(self.at["Size"], &format!("{w} x {h}"));
    }

    fn show_tab(&mut self) {
        for (i, t) in self.tabs.iter().enumerate() {
            self.ui.nodes[t.button].active = i != self.tab;
            self.ui.nodes[t.pinned].active = i == self.tab;
            self.ui.nodes[t.page].active = i == self.tab;
        }
    }

    fn turn_tab(&mut self, by: usize) {
        self.tab = (self.tab + by) % self.tabs.len().max(1);
        self.show_tab();
    }

    // ---- words and pictures ----

    fn set(&mut self, n: NodeId, kind: &str, field: &str, v: Value) {
        if let Some(c) = self.ui.nodes[n].comps.iter_mut().find(|c| c.kind == kind) {
            c.data[field] = v;
        }
    }
    fn set_alpha(&mut self, n: NodeId, a: f32) {
        self.set(n, "CanvasGroup", "m_Alpha", a.into());
        self.set(n, "CanvasGroup", "m_BlocksRaycasts", ((a > 0.0) as i64).into());
    }

    fn word(&self, key: &str) -> String {
        self.words.get(key).map_or(String::new(), |w| w[self.lang()].clone())
    }

    fn font(&self) -> Value {
        self.font_of(self.lang())
    }

    fn font_of(&self, lang: usize) -> Value {
        let n = self.ui.nodes.iter().flat_map(|n| &n.comps).find(|c| c.kind == "LocalizationController");
        n.map_or(Value::Null, |c| c.data["_fonts"][lang].clone())
    }

    /// Put every text and picture in the player's language.
    fn translate(&mut self) {
        let (lang, font) = (self.lang(), self.font());
        let own: BTreeSet<NodeId> = self.ui.descendants_with(self.at["Settings"], "Toggle").into_iter().filter(|n| self.ui.nodes[*n].name.starts_with("Language")).collect();
        for n in 0..self.ui.nodes.len() {
            // The names of the languages stay in their own, and the sizes are numbers.
            let fixed = self.ui.nodes[n].parent.is_some_and(|p| own.contains(&p)) || self.ui.nodes[n].name.starts_with("ResolutionValue");
            if !fixed {
                self.set(n, "TextMeshProUGUI", "m_fontAsset", font.clone());
            }
            if let Some(key) = self.ui.comp(n, "LocalizationTextView").and_then(|c| c.data["_key"].as_str()).map(String::from) {
                let w = self.word(&key);
                self.ui.set_text(n, &w);
            }
            for kind in ["LocalizationImageView", "LocalizationButtonView"] {
                let Some(d) = self.ui.comp(n, kind).map(|c| c.data.clone()) else { continue };
                self.set(n, "Image", "m_Sprite", d["_sprites"][lang].clone());
                if d["_spriteStates"][lang].is_object() {
                    self.set(n, "Button", "m_SpriteState", d["_spriteStates"][lang].clone());
                }
            }
        }
        self.offered = usize::MAX;
    }

    /// A picture's size in its own pixels.
    fn picture_size(&mut self, res: &mut dyn Res, sprite: &str) -> (f32, f32) {
        if let Some(t) = self.ui.trims.get(sprite) {
            return (t[4], t[5]);
        }
        if let Some(s) = self.sizes.get(sprite) {
            return *s;
        }
        let raw = res.read(&format!("ui/{sprite}.png")).unwrap_or_default();
        let n = |i: usize| raw.get(i..i + 4).map_or(0.0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as f32);
        let size = (n(16), n(20));
        self.sizes.insert(sprite.into(), size);
        size
    }

    fn width(&self, res: &mut dyn Res, s: &str, size: f32) -> f32 {
        let font = self.font();
        let font = font["font"].as_str().unwrap_or("").to_string();
        text::letters(s).0.into_iter().map(|c| res.advance(&font, c) * size).sum()
    }

    // ---- screens ----

    fn panel(&mut self, s: Screen) -> Option<&mut Panel> {
        self.panels.iter_mut().find(|p| p.screen == s)
    }

    pub fn open(&mut self, res: &mut dyn Res, s: Screen) {
        if self.stack.contains(&s) {
            return;
        }
        if s == Screen::History {
            self.fill_history(res);
        }
        self.stack.push(s);
        if s != Screen::Menu {
            self.play.set_skip(false);
        }
        let secs = if matches!(s, Screen::Bare | Screen::Title) { 0.0 } else { 0.2 };
        if let Some(p) = self.panel(s) {
            p.open = true;
            p.alpha.go([1.0], secs, Ease::OutQuad);
        }
    }

    pub fn close(&mut self, s: Screen) {
        self.stack.retain(|x| *x != s);
        if s == Screen::Settings {
            self.asks.push(Ask::Save);
        }
        let secs = match s {
            Screen::Title => 1.5,
            Screen::Bare => 0.0,
            _ => 0.2,
        };
        if let Some(p) = self.panel(s) {
            p.open = false;
            p.alpha.go([0.0], secs, Ease::OutQuad);
        }
    }

    fn set_title(&mut self) {
        let stage = self.play.stage_mut();
        *stage = Stage::default();
        let t = &self.title;
        let xyz = |d: &Value, k: &str| ["X", "Y", "Z"].map(|a| fnum(&d[format!("{k}{a}")]));
        for d in t["Displayable"]["Displayables"].as_array().into_iter().flatten() {
            let key = d["Key"].as_str().unwrap_or("");
            let Some(kind) = Kind::of(d["Kind"].as_str().unwrap_or(""), key) else { continue };
            stage.shift(kind, key, Part3::Position, xyz(d, "Position"), 0.0);
            stage.shift(kind, key, Part3::Rotation, xyz(d, "Rotation"), 0.0);
            stage.shift(kind, key, Part3::Scale, xyz(d, "Scale"), 0.0);
            let a = fnum(&d["Alpha"]);
            stage.show(kind, key, (a, a), 0.0, &[], false);
        }
        let c = &t["Camera"];
        if c.is_object() {
            stage.camera.pos.set(xyz(c, "Position"));
            stage.camera.rot.set(xyz(c, "Rotation"));
            stage.camera.fov.set([fnum(&c["FieldOfView"])]);
        }
        for l in t["Light"]["Lights"].as_array().into_iter().flatten() {
            let rgb = ["ColorR", "ColorG", "ColorB"].map(|k| fnum(&l[k]));
            let i = fnum(&l["Intensity"]);
            stage.light_on(l["Key"].as_str().unwrap_or(""), Lamp::Directional, rgb, (i, i), 0.0);
        }
        for s in t["Audio"]["Sounds"].as_array().into_iter().flatten() {
            let v = fnum(&s["SystemVolume"]);
            self.play.play_sound(s["Kind"].as_str().unwrap_or("BGM"), s["Key"].as_str().unwrap_or(""), s["Loop"].as_bool() == Some(true), v, v, 0.0);
        }
    }

    fn leave_story(&mut self) {
        if self.cover == Cover::No {
            self.asks.push(Ask::Save);
            self.play.stop();
            self.play.stop_sounds(1.0);
            self.cover = Cover::Closing;
            self.shade.go([1.0], 1.0, Ease::OutQuad);
        }
    }

    /// The lines before this one.
    fn fill_history(&mut self, res: &mut dyn Res) {
        const PAGE: usize = 200;
        let home = self.at["Content"];
        self.ui.clear_children(home);
        let Some(proto) = self.pool("BacklogEntryPool") else { return };
        let lines: Vec<_> = self.play.log().rev().take(PAGE).cloned().collect();
        let view = self.ui.nodes[self.at["Viewport"]].rect.size[0] + self.ui.nodes[self.at["Scroll View"]].rect.size[0];
        let font = self.font();
        let name = font["font"].as_str().unwrap_or("").to_string();
        let line_height = font["face"][1].as_f64().unwrap_or(1.3) as f32;
        let (speaker_w, gap) = (200.0, 16.0);
        for l in lines.iter().rev() {
            let n = self.ui.instantiate(proto, home);
            let Some(&[who, what]) = self.ui.nodes[n].children.first_chunk::<2>() else { return };
            let speaker = self.speaker(&l.speaker);
            let body = with_name(&l.text[self.lang()], &self.play.name).trim().to_string();
            let mut tall = 0.0f32;
            for (k, s, w) in [(who, speaker, speaker_w), (what, body, view - speaker_w - gap)] {
                let size = self.ui.comp(k, "TextMeshProUGUI").map_or(36.0, |c| fnum(&c.data["m_fontSize"]));
                let (letters, _) = text::letters(&s);
                let rows = text::lines(&letters, |c| res.advance(&name, c) * size, Some(w)).len();
                tall = tall.max(rows as f32 * size * line_height);
                self.ui.set_text(k, &s);
                self.ui.nodes[k].rect.size[0] = w;
            }
            for k in [who, what] {
                self.ui.nodes[k].rect.size[1] = tall;
                self.set(k, "TextMeshProUGUI", "m_fontAsset", font.clone());
            }
            self.ui.nodes[n].rect.size = [view, tall];
            self.ui.nodes[n].active = true;
        }
        // The newest line is at the bottom.
        let all: f32 = self.ui.nodes[home].children.iter().map(|&k| self.ui.nodes[k].rect.size[1] + 14.0).sum();
        let tall = self.ui.nodes[self.at["Viewport"]].rect.size[1] + self.ui.nodes[self.at["Scroll View"]].rect.size[1];
        self.ui.nodes[home].rect.size[1] = all - 14.0;
        self.ui.nodes[home].scroll = [0.0, -(all - 14.0 - tall).max(0.0)];
    }

    fn pool(&self, name: &str) -> Option<NodeId> {
        self.ui.ref_node(&self.ui.comp(self.at[name], "GameObjectPool")?.data["_prefab"])
    }

    fn speaker(&self, key: &str) -> String {
        let s = self.names.get(key).map_or(key, |n| n[self.lang()].as_str());
        with_name(s, &self.play.name)
    }

    fn scroll(&mut self, by: f32) {
        let (view, content) = (self.ui.nodes[self.at["Viewport"]].world, self.at["Content"]);
        let (lo, hi) = self.ui.scroll_range(view, content);
        let s = &mut self.ui.nodes[content].scroll[1];
        *s = (*s + by).clamp(lo, hi);
    }

    // ---- input ----

    /// Whether the story takes clicks and goes on by itself.
    fn story_free(&self) -> bool {
        self.screen() == Screen::Story && self.cover == Cover::No && self.play.running
    }

    fn under(&self, x: f32, y: f32) -> Option<NodeId> {
        if self.cover != Cover::No {
            return None;
        }
        let n = self.ui.hit(x, y, &PRESSABLE)?;
        self.usable(n).then_some(n)
    }

    fn usable(&self, n: NodeId) -> bool {
        self.ui.nodes[n].comps.iter().any(|c| c.enabled && PRESSABLE.contains(&c.kind.as_str()) && interactable(&c.data))
    }

    pub fn event(&mut self, res: &mut dyn Res, e: Event) {
        match e {
            Event::Move(x, y) => {
                self.pointer = Some((x, y));
                if self.touch {
                    self.chosen = None;
                } else if self.held.is_none() {
                    // What was pointed at last stays chosen.
                    self.chosen = self.under(x, y).or(self.chosen);
                }
                self.drag(x, y);
                self.watch_edge(res, x, y);
            }
            Event::Down(x, y) => {
                self.pointer = Some((x, y));
                let on = self.under(x, y);
                self.chosen = on.filter(|_| !self.touch);
                self.held = Some(Held { from: (x, y), last: (x, y), on, moved: false });
                self.drag(x, y);
            }
            Event::Up(x, y) => {
                let Some(h) = self.held.take() else { return };
                let (dx, dy) = (x - h.from.0, y - h.from.1);
                let sideways = dx.abs() > 80.0 && dx.abs() > 2.0 * dy.abs();
                if self.touch && sideways && self.screen() == Screen::Story && h.from.0 > self.ui.width - EDGE && dx < 0.0 {
                    self.open(res, Screen::Menu);
                } else if sideways && self.screen() == Screen::Menu && dx > 0.0 {
                    self.close(Screen::Menu);
                } else if let Some(n) = self.under(x, y).filter(|n| Some(*n) == h.on && !(h.moved && self.touch)) {
                    self.press(res, n);
                } else if self.touch && self.screen() == Screen::Menu && !h.moved && !self.ui.nodes[self.at["MenuPanel"]].world.contains(x, y) {
                    self.close(Screen::Menu);
                }
                if self.touch {
                    self.pointer = None;
                }
            }
            Event::Wheel(by) if self.screen() == Screen::History => self.scroll(by * 100.0),
            Event::Wheel(by) if self.story_free() && self.roll_wait <= 0.0 => {
                self.roll_wait = 0.15;
                let lang = self.lang();
                if self.play.roll(if by > 0.0 { -1 } else { 1 }, lang) {
                    self.offered = usize::MAX;
                }
            }
            Event::Wheel(_) => {}
            Event::Key(k) => self.key(res, k),
            Event::KeyUp(Key::Skip) => {
                if self.skip_held.take().is_some_and(|t| t >= 0.3) {
                    self.play.set_skip(false);
                }
            }
            Event::KeyUp(_) => {}
            Event::Text(s) if self.screen() == Screen::Name => {
                for c in s.chars().filter(|c| !c.is_control() && !matches!(c, '<' | '>')) {
                    let wide = |c: char| if (c as u32) < 0x1100 { 1 } else { 2 };
                    if self.name.chars().map(wide).sum::<usize>() + wide(c) <= NAME_WIDTH {
                        self.name.push(c);
                    }
                }
            }
            Event::Text(_) => {}
            Event::Erase => drop(self.name.pop()),
        }
    }

    /// The menu of the running game comes in when the mouse goes to the right edge.
    fn watch_edge(&mut self, res: &mut dyn Res, x: f32, y: f32) {
        if self.touch {
            return;
        }
        if self.story_free() && x > self.ui.width - EDGE && self.held.is_none() {
            self.open(res, Screen::Menu);
        } else if self.screen() == Screen::Menu && !self.ui.nodes[self.at["MenuPanel"]].world.contains(x, y) && x < self.ui.width - EDGE {
            self.close(Screen::Menu);
        }
    }

    fn drag(&mut self, x: f32, y: f32) {
        let Some(h) = &mut self.held else { return };
        let by = y - h.last.1;
        h.last = (x, y);
        h.moved |= (x - h.from.0).abs().max((y - h.from.1).abs()) > 24.0;
        let (on, moved) = (h.on, h.moved);
        if let Some(&(k, n)) = self.knobs.iter().find(|(_, n)| Some(*n) == on) {
            let area = self.ui.comp(n, "Slider").and_then(|c| self.ui.ref_node(&c.data["m_HandleRect"])).and_then(|h| self.ui.nodes[h].parent);
            let r = self.ui.nodes[area.unwrap_or(n)].world;
            *self.knob(k) = ((x - r.x) / r.w.max(1.0)).clamp(0.0, 1.0);
            self.show_settings();
        } else if moved && self.screen() == Screen::History {
            self.scroll(by);
        }
    }

    /// What Esc, the right button and Android's back button do.
    fn back(&mut self, res: &mut dyn Res) {
        match self.screen() {
            Screen::Title => self.open(res, Screen::Quit),
            Screen::Story => self.open(res, Screen::Menu),
            Screen::Name => {}
            Screen::Wishlist => self.end_screen(Screen::Wishlist),
            s => self.close(s),
        }
    }

    fn key(&mut self, res: &mut dyn Res, k: Key) {
        if self.cover != Cover::No {
            return;
        }
        let lang = self.lang();
        match k {
            Key::Back => self.back(res),
            Key::Enter => match self.chosen {
                Some(n) => self.press(res, n),
                None if self.screen() == Screen::Name => self.press(res, self.at["ConfirmButton"]),
                None if self.screen() == Screen::Bare => self.close(Screen::Bare),
                None if self.story_free() && self.play.choices().is_empty() => self.play.next(lang),
                None => self.step(1, false),
            },
            Key::Skip if self.story_free() && self.skip_held.is_none() => {
                self.skip_held = Some(0.0);
                self.play.set_skip(!self.play.skip);
            }
            Key::Auto if self.story_free() => self.play.set_auto(!self.play.auto),
            Key::PreviousTab if self.screen() == Screen::Settings => self.turn_tab(self.tabs.len().max(1) - 1),
            Key::NextTab if self.screen() == Screen::Settings => self.turn_tab(1),
            Key::Up | Key::Down if self.screen() == Screen::History => self.scroll(if k == Key::Up { 100.0 } else { -100.0 }),
            Key::Left | Key::Right if self.chosen_knob().is_some() => {
                if let Some(k2) = self.chosen_knob() {
                    let v = self.knob(k2);
                    *v = (*v + if k == Key::Right { 0.1 } else { -0.1 }).clamp(0.0, 1.0);
                    self.show_settings();
                }
            }
            Key::Up => self.step(-1, false),
            Key::Down => self.step(1, false),
            Key::Left => self.step(-1, true),
            Key::Right => self.step(1, true),
            _ => {}
        }
    }

    fn chosen_knob(&self) -> Option<Knob> {
        self.knobs.iter().find(|(_, n)| Some(*n) == self.chosen).map(|(k, _)| *k)
    }

    /// What on the screen the keys go through, row by row.
    fn choosable(&self) -> Vec<Vec<NodeId>> {
        let root = match self.screen() {
            Screen::Story => Some(self.at["ChoicePanel"]),
            Screen::Name | Screen::Wishlist => None,
            s => self.panels.iter().find(|p| p.screen == s).map(|p| p.node),
        };
        let Some(root) = root.filter(|&r| self.ui.visible(r)) else { return Vec::new() };
        let place = |n: NodeId| (self.ui.nodes[n].world.x, self.ui.nodes[n].world.y + self.ui.nodes[n].world.h / 2.0);
        let mut list: Vec<NodeId> = self.ui.draw_order(&[root]).into_iter().filter(|&n| self.usable(n) && !self.tabs.iter().any(|t| t.button == n || t.pinned == n)).collect();
        list.sort_by(|&a, &b| place(a).1.total_cmp(&place(b).1));
        let mut rows: Vec<Vec<NodeId>> = Vec::new();
        for n in list {
            match rows.last_mut().filter(|r| place(n).1 - place(r[0]).1 < 20.0) {
                Some(r) => r.push(n),
                None => rows.push(vec![n]),
            }
        }
        for r in &mut rows {
            r.sort_by(|&a, &b| place(a).0.total_cmp(&place(b).0));
        }
        rows
    }

    /// Of switches that exclude each other, the one that is on; else the button itself.
    fn of_group(&self, n: NodeId) -> NodeId {
        self.picks.iter().find(|p| p.1.contains(&n)).and_then(|p| p.1.get(self.picked(p.0)).copied()).unwrap_or(n)
    }

    /// Without touch, something is chosen on each screen from the start: what
    /// was chosen there before, "No" where the question is whether to leave, or the first.
    fn choose_first(&mut self) {
        let now = (self.screen(), self.tab, self.play.choices().len());
        if now == self.chosen_for {
            return;
        }
        let old = self.chosen.take();
        let was = self.chosen_for.0;
        if old.is_some() && was != now.0 {
            self.chosen_before.retain(|(s, _)| *s != was);
            self.chosen_before.extend(old.map(|n| (was, n)));
        }
        if self.laid_out != now {
            // Its places are known after this frame.
            self.laid_out = now;
            return;
        }
        self.chosen_for = now;
        self.chosen_before.retain(|(s, _)| *s == now.0 || *s == Screen::Title || self.stack.contains(s));
        if self.touch {
            return;
        }
        let list: Vec<NodeId> = self.choosable().into_iter().flatten().filter(|&n| n != self.at["CloseSettings"]).collect();
        let before = self.chosen_before.iter().find(|(s, _)| *s == now.0).map(|x| x.1).filter(|n| list.contains(n));
        let no = list.iter().copied().find(|&n| self.ui.nodes[n].name == "NoButton");
        let first = list.first().map(|&n| self.of_group(n));
        let tab = self.tabs.get(self.tab).filter(|_| now.0 == Screen::Settings).map(|t| t.pinned);
        // What the mouse went to in the meantime stays.
        self.chosen = old.filter(|n| list.contains(n)).or(before).or(no).or(first).or(tab);
    }

    /// Go to the next thing on the screen that can be pressed, in this row or in another one.
    fn step(&mut self, by: i32, along: bool) {
        let rows = self.choosable();
        let Some(first) = rows.first() else { return };
        let on = self.chosen.and_then(|c| rows.iter().enumerate().find_map(|(i, r)| Some((i, r.iter().position(|x| *x == c)?))));
        let next = |i: usize, n: usize| (i as i32 + by).rem_euclid(n as i32) as usize;
        self.chosen = Some(match on {
            None => self.of_group(first[0]),
            Some((i, k)) if along => rows[i][next(k, rows[i].len())],
            Some((i, k)) => {
                let middle = |n: NodeId| self.ui.nodes[n].world.x + self.ui.nodes[n].world.w / 2.0;
                let x = middle(rows[i][k]);
                let r = &rows[next(i, rows.len())];
                let near = r.iter().copied().min_by(|&a, &b| (middle(a) - x).abs().total_cmp(&(middle(b) - x).abs())).unwrap_or(r[0]);
                self.of_group(near)
            }
        });
    }

    /// A button, a switch or a tab was pressed.
    fn press(&mut self, res: &mut dyn Res, n: NodeId) {
        let lang = self.lang();
        if let Some(i) = self.tabs.iter().position(|t| t.button == n) {
            self.tab = i;
            return self.show_tab();
        }
        if let Some((p, i)) = self.picks.iter().find_map(|(p, l)| l.iter().position(|x| *x == n).map(|i| (*p, i))) {
            return self.pick(p, i);
        }
        if let Some(i) = self.options.iter().position(|o| *o == n) {
            self.play.choose(res, i);
            return;
        }
        let screen = self.screen();
        match self.ui.nodes[n].name.as_str() {
            "NewGameButton" if screen == Screen::Title => {
                self.close(Screen::Title);
                self.stack = vec![Screen::Story];
            }
            "QuitButton" => self.open(res, Screen::Quit),
            "SettingsButton" => {
                self.close(Screen::Menu);
                self.open(res, Screen::Settings);
            }
            "NextButton" => self.play.next(lang),
            "HistoryButton" => {
                self.close(Screen::Menu);
                self.open(res, Screen::History);
            }
            "AutoButton" => {
                self.close(Screen::Menu);
                self.play.set_auto(!self.play.auto);
            }
            "SkipButton" => {
                self.close(Screen::Menu);
                self.play.set_skip(true);
            }
            "HideUIButton" => {
                self.close(Screen::Menu);
                self.play.set_auto(false);
                self.open(res, Screen::Bare);
            }
            "ReturnMainButton" => {
                self.close(Screen::Menu);
                self.open(res, Screen::Leave);
            }
            "HideTipButton" => {
                self.settings.hide_tips = !self.settings.hide_tips;
                self.asks.push(Ask::Save);
                self.close(Screen::Menu);
            }
            "RestoreButton" => self.close(Screen::Bare),
            "NoButton" => self.close(screen),
            "YesButton" if screen == Screen::Quit => self.asks.extend([Ask::Save, Ask::Quit]),
            "YesButton" => {
                self.close(Screen::Leave);
                self.leave_story();
            }
            "ConfirmButton" if !self.name.trim().is_empty() => {
                self.play.name = self.name.trim().into();
                self.end_screen(Screen::Name);
            }
            "InputField (TMP)" => self.asks.push(Ask::Type(Some(self.ui.nodes[n].world))),
            "WishlistButton" if !self.store.is_empty() => self.asks.push(Ask::Open(self.store.clone())),
            _ if n == self.at["CloseSettings"] || n == self.at["CloseHistory"] => self.close(screen),
            _ if n == self.at["PreviousSize"] || n == self.at["NextSize"] => {
                let now = SIZES.iter().position(|s| *s == self.settings.size).unwrap_or(3);
                let by = if n == self.at["NextSize"] { 1 } else { SIZES.len() - 1 };
                self.settings.size = SIZES[(now + by) % SIZES.len()];
                self.asks.push(Ask::Window(self.settings.fullscreen, self.settings.size));
                self.show_settings();
            }
            _ => {}
        }
    }

    /// The player is done with a screen that the story put up.
    fn end_screen(&mut self, s: Screen) {
        let kind = if s == Screen::Name { "PlayerNameInputObject" } else { "WishlistObject" };
        if let Some(key) = self.play.stage().screen(kind).map(|i| i.key.clone()) {
            // The story waits half a second for the name entry to go.
            self.play.stage_mut().hide(Kind::Effect, &key, if s == Screen::Name { 0.5 } else { 1.0 });
        }
        self.stack.retain(|x| *x != s);
        if s == Screen::Name {
            self.asks.push(Ask::Type(None));
        }
    }

    // ---- time ----

    pub fn update(&mut self, res: &mut dyn Res, dt: f32) {
        self.time += dt;
        self.roll_wait -= dt;
        if let Some(t) = &mut self.skip_held {
            *t += dt;
        }
        self.play.update_sounds(dt);
        let paused = self.stack.iter().any(|s| matches!(s, Screen::History | Screen::Settings | Screen::Quit | Screen::Leave));
        if !paused {
            let s = &self.settings;
            let pace = Pace { text: s.text_speed, auto: s.auto_speed, skip_unseen: s.skip_unseen, skip_past_choices: s.skip_past_choices };
            let was = self.play.running;
            let (lang, free) = (self.lang(), self.story_free());
            self.play.update(res, dt, lang, pace, free);
            if was && !self.play.running && self.cover == Cover::No {
                self.leave_story();
            }
        }
        if std::mem::take(&mut self.play.dirty) {
            self.asks.push(Ask::Save);
        }
        self.shade.step(dt);
        if !self.shade.busy() {
            match self.cover {
                Cover::Closing => {
                    self.set_title();
                    self.stack = vec![Screen::Story];
                    self.play.name.clear();
                    self.open(res, Screen::Title);
                    self.cover = Cover::Opening;
                    self.shade.go([0.0], 1.0, Ease::OutQuad);
                }
                Cover::Opening => self.cover = Cover::No,
                Cover::No => {}
            }
        }
        self.watch_screens(dt);
        self.step_panels(res, dt);
        self.show_story();
        self.choose_first();
        self.show_hints(res, dt);
        self.show_buttons();
        self.ui.layout();
    }

    /// The name entry and the last picture come and go with the story.
    fn watch_screens(&mut self, dt: f32) {
        self.caret = None;
        for (s, kind, node) in [(Screen::Name, "PlayerNameInputObject", "Name"), (Screen::Wishlist, "WishlistObject", "Wishlist")] {
            let item = self.play.stage().screen(kind).map(|i| (i.alpha.now()[0], i.closing));
            let n = self.at[node];
            self.ui.set_active(n, item.is_some());
            let Some((alpha, closing)) = item else {
                self.stack.retain(|x| *x != s);
                continue;
            };
            self.set_alpha(n, alpha);
            if !closing && !self.stack.contains(&s) {
                self.stack.push(s);
                self.play.set_skip(false);
                self.play.set_auto(false);
                if s == Screen::Name {
                    self.name.clear();
                    self.name_time = 0.0;
                    self.ui.set_active(self.at["PlayerNamePanel"], true);
                    // The phone's keyboard takes the lower half of the screen.
                    self.ui.nodes[self.at["PlayerNamePanel"]].rect.apos[1] = if self.touch { 330.0 } else { 0.0 };
                    let field = self.ui.nodes[self.at["InputField (TMP)"]].world;
                    self.asks.push(Ask::Type(Some(field)));
                }
            }
            if s == Screen::Name {
                self.name_time += dt;
                let spread = Ease::OutQuad.at((self.name_time / 0.7).min(1.0));
                let back = self.at["BackgroundImage"];
                self.ui.nodes[back].rect.scale = [0.75 + 0.25 * spread; 2];
                self.ui.nodes[back].tint = Some([1.0, 1.0, 1.0, spread]);
                let content = Ease::OutQuad.at(((self.name_time - 0.3) / 0.4).clamp(0.0, 1.0));
                for k in self.ui.nodes[self.at["ContentPanel"]].children.clone() {
                    for m in self.ui.draw_order(&[k]) {
                        self.ui.nodes[m].tint = Some([1.0, 1.0, 1.0, content]);
                    }
                }
                let field = self.at["InputField (TMP)"];
                if let Some(t) = self.ui.find_in(field, "Text") {
                    self.ui.set_text(t, &self.name);
                    self.caret = (!closing && self.time.fract() < 0.5).then_some(t);
                }
                let ready = !self.name.trim().is_empty();
                self.set(self.at["ConfirmButton"], "Button", "m_Interactable", (ready as i64).into());
            }
        }
    }

    fn step_panels(&mut self, res: &mut dyn Res, dt: f32) {
        let behind = self.stack.iter().any(|s| matches!(s, Screen::History | Screen::Settings | Screen::Quit | Screen::Leave | Screen::Name));
        self.blur = (self.blur + if behind { dt } else { -dt } / 0.3).clamp(0.0, 1.0);
        for i in 0..self.panels.len() {
            let p = &mut self.panels[i];
            let was = p.alpha.busy();
            p.alpha.step(dt);
            let (screen, node, a, open, over) = (p.screen, p.node, p.alpha.now()[0], p.open, was && !p.alpha.busy());
            self.ui.set_active(node, open || a > 0.0);
            self.set_alpha(node, a);
            self.set(node, "CanvasGroup", "m_Interactable", (open as i64).into());
            if screen == Screen::Menu {
                self.ui.nodes[node].rect.apos[0] = 440.0 + 60.0 * (1.0 - a);
            }
            if screen == Screen::Title && over && !open {
                self.play.name.clear();
                self.play.start(res, START);
            }
        }
        let front = 1.0 - Ease::OutQuad.at(self.blur);
        for n in self.dialogues.into_iter().chain([self.at["ChoicePanel"], self.ui.nodes[self.at["MainMenu"]].parent.unwrap_or(0)]) {
            self.set_alpha(n, front);
        }
        let bare = self.stack.contains(&Screen::Bare);
        for n in ["Scenario", "ChoiceView", "AutoSkipView", "InGameMenuView", "ButtonPromptView"] {
            self.ui.set_active(self.at[n], !bare);
        }
        let menu = self.stack.contains(&Screen::Menu);
        if let Some(n) = self.ui.nodes[self.at["InGameMenuView"]].children.first().copied() {
            self.ui.set_active(n, menu && !self.touch);
        }
        let shade = self.shade.now()[0];
        let curtain = &self.play.stage().curtain;
        for (view, rgb, a) in [("TransitionView_Scenario", curtain.color, curtain.alpha()), ("TransitionView_System", [0.0; 3], shade)] {
            let Some(n) = self.ui.nodes[self.at[view]].children.first().copied() else { continue };
            self.ui.set_active(n, a > 0.0);
            self.set(n, "Image", "m_Color", serde_json::json!({"r": rgb[0], "g": rgb[1], "b": rgb[2], "a": a}));
        }
    }

    /// The text on its panel, and the choices.
    fn show_story(&mut self) {
        let (layout, a) = (self.play.layout(), self.play.panel());
        let (speaker, body) = (self.speaker(&self.play.line().speaker), self.play.text(self.lang()));
        for (i, view) in self.dialogues.into_iter().enumerate() {
            let Some(&panel) = self.ui.nodes[view].children.first() else { continue };
            let on = i == layout && a > 0.0;
            self.ui.set_active(panel, on);
            if !on {
                continue;
            }
            self.set_alpha(panel, a);
            for n in self.ui.draw_order(&[panel]) {
                match self.ui.nodes[n].name.as_str() {
                    "DialogueSpeakerText (TMP)" => self.ui.set_text(n, &speaker),
                    "DialogueContentText (TMP)" => self.ui.set_text(n, &body),
                    _ => {}
                }
            }
        }
        let auto = (self.play.auto, self.play.skip);
        self.ui.set_active(self.at["AutoPanel"], auto.0);
        self.ui.set_active(self.at["SkipPanel"], auto.1);

        let count = self.play.choices().len();
        if count == self.offered {
            return;
        }
        self.offered = count;
        if self.screen() == Screen::Story {
            self.chosen = None;
            self.chosen_for.2 = usize::MAX;
        }
        let home = self.at["OptionContainer"];
        self.ui.clear_children(home);
        self.options.clear();
        self.ui.set_active(self.at["ChoicePanel"], count > 0);
        let Some(proto) = self.pool("ChoiceOptionPool") else { return };
        for c in self.play.choices().to_vec() {
            let n = self.ui.instantiate(proto, home);
            self.ui.nodes[n].active = true;
            self.set(n, "Button", "m_Interactable", (c.enabled as i64).into());
            if let Some(&t) = self.ui.nodes[n].children.first() {
                self.ui.set_text(t, &with_name(&c.text[self.lang()], &self.play.name));
                self.set(t, "TextMeshProUGUI", "m_fontAsset", self.font());
            }
            self.options.push(n);
        }
    }

    /// How many letters of the text on this node show; None for all.
    pub fn shown_on(&self, n: NodeId) -> Option<usize> {
        (self.ui.nodes[n].name == "DialogueContentText (TMP)" && self.play.typing()).then(|| self.play.shown())
    }

    /// The keys that do something now, at the bottom right.
    fn show_hints(&mut self, res: &mut dyn Res, dt: f32) {
        let view = self.at["ButtonPromptView"];
        let Some(rules) = self.ui.comp(view, "ButtonPromptView").map(|c| c.data["_rules"].clone()) else { return };
        let chosen = self.chosen.map_or("", |n| if self.ui.has(n, "Slider") { "Slider" } else if self.ui.has(n, "Toggle") { "Toggle" } else { "" });
        let (screen, on) = match self.screen() {
            Screen::Story if !self.play.running => ("", ""),
            Screen::Story if !self.play.choices().is_empty() => ("HUD", "ChoiceOptionObject"),
            Screen::Story if self.play.panel() > 0.0 => ("HUD", "Button"),
            Screen::Story => ("HUD", ""),
            Screen::Menu => ("InGameMenu", ""),
            Screen::History => ("Backlog", ""),
            Screen::Settings => ("Settings", chosen),
            Screen::Quit | Screen::Leave => ("Popup", ""),
            _ => ("", ""),
        };
        let hidden = self.touch || self.settings.hide_tips || self.cover != Cover::No;
        let want = rules.as_array().into_iter().flatten().position(|r| r["Screen"] == screen && (r["ComponentName"] == on || r["ComponentName"] == "")).filter(|_| !hidden);
        let secs = if want == self.hint { 0.05 } else { -0.1 };
        self.hint_alpha = (self.hint_alpha + dt / secs).clamp(0.0, 1.0);
        let items = self.at["Items"];
        if (want != self.hint && self.hint_alpha <= 0.0) || self.hint_lang != self.lang() {
            self.hint = want;
            self.hint_lang = self.lang();
            let list = want.map_or(Value::Null, |i| rules[i]["Prompts"].clone());
            let slots: Vec<NodeId> = self.ui.nodes[items].children.iter().copied().filter(|&n| self.ui.has(n, "ButtonPromptObject")).collect();
            let mut all = 0.0;
            for (i, n) in slots.into_iter().enumerate() {
                let p = &list[i];
                self.ui.set_active(n, p.is_object());
                let Some(&[glyph, label]) = self.ui.nodes[n].children.first_chunk::<2>().filter(|_| p.is_object()) else { continue };
                let size = self.picture_size(res, p["Glyph"]["sprite"].as_str().unwrap_or(""));
                self.set(glyph, "Image", "m_Sprite", p["Glyph"].clone());
                self.ui.nodes[glyph].rect.size = [size.0, size.1];
                let s = self.word(p["LabelKey"].as_str().unwrap_or(""));
                let w = self.width(res, &s, 24.0).ceil() + 1.0;
                self.ui.set_text(label, &s);
                if self.lang() == 2 {
                    // The Japanese font would put these too high; the game shows them with the Chinese one.
                    let font = self.font_of(0);
                    self.set(label, "TextMeshProUGUI", "m_fontAsset", font);
                }
                self.ui.nodes[label].rect.size = [w, 36.0];
                let wide = size.0 + 8.0 + w;
                self.ui.nodes[n].rect.size = [wide, size.1.max(36.0)];
                all += wide + 35.0;
            }
            self.ui.nodes[items].rect.size = [(all - 35.0f32).max(0.0), 36.0];
            self.ui.nodes[self.at["ButtonPromptPanel"]].rect.apos[0] = -(all - 35.0 + 100.0);
        }
        self.set_alpha(items, if self.hint.is_some() { self.hint_alpha } else { 0.0 });
        self.set(items, "CanvasGroup", "m_BlocksRaycasts", 0.into());
    }

    /// The picture each button has now: pointed at, pressed, or as it is.
    fn show_buttons(&mut self) {
        let over = self.pointer.filter(|_| !self.touch || self.held.is_some()).and_then(|(x, y)| self.under(x, y));
        let held = self.held.as_ref().and_then(|h| h.on);
        for n in 0..self.ui.nodes.len() {
            let Some(c) = self.ui.nodes[n].comps.iter().find(|c| PRESSABLE.contains(&c.kind.as_str())) else { continue };
            if self.ui.nodes[n].dead || c.data["m_Transition"].as_i64() != Some(2) {
                continue;
            }
            let state = if !interactable(&c.data) {
                "m_DisabledSprite"
            } else if held == Some(n) {
                "m_PressedSprite"
            } else if (over == Some(n) && held.is_none() && self.chosen.is_none()) || self.chosen == Some(n) || (self.ui.nodes[n].name == "InputField (TMP)" && self.stack.last() == Some(&Screen::Name)) {
                "m_HighlightedSprite"
            } else {
                ""
            };
            let image = c.data["m_SpriteState"][state]["sprite"].as_str().map(|s| format!("ui/{s}.png"));
            let target = self.ui.ref_node(&c.data["m_TargetGraphic"]).unwrap_or(n);
            self.ui.nodes[target].image = image;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volumes_are_squared() {
        let s = Settings { master: 0.5, bgm: 0.8, ..Default::default() };
        assert!((s.volume("BGM") - 0.16).abs() < 1e-6);
        assert_eq!(Settings { mute: true, ..s }.volume("SE"), 0.0);
    }

    #[test]
    fn an_old_save_keeps_what_it_has() {
        let s: Saved = serde_json::from_str(r#"{"settings":{"bgm":0.1},"seen":{"a":[1,2]}}"#).unwrap();
        assert_eq!((s.settings.bgm, s.settings.se), (0.1, 0.8));
        assert!(s.seen["a"].contains(&2));
    }
}
