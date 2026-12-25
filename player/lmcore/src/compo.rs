// SPDX-License-Identifier: GPL-3.0-or-later
//! Screen components (LiveMaker "objects"): creation, properties, update,
//! input routing and the display list.

use crate::engine::{key, split_names, AudioCmd, Block, DrawItem, DrawKind, Engine};
use crate::props::*;
use crate::script::{Arg, Cmd};
use crate::value::Value;
use serde::{Deserialize, Serialize};
use serde_json::Value as J;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompoKind {
    Box,
    Image,
    Message,
    Menu,
    Edit,
    Caption,
    Button,
    Timer,
    Cinema,
    Tile,
    Slider,
    Scrollbar,
    CGCaption,
    PrevMenu,
    Sound,
    Movie,
    Other,
}

impl CompoKind {
    pub fn from_cmd(t: &str) -> CompoKind {
        match t {
            "BoxNew" => CompoKind::Box,
            "ImgNew" | "MapImgNew" | "WaveNew" | "ParticleNew" | "FireNew" => CompoKind::Image,
            "MesNew" => CompoKind::Message,
            "Menu" => CompoKind::Menu,
            "EditNew" | "MemoNew" => CompoKind::Edit,
            "Caption" => CompoKind::Caption,
            "Button" => CompoKind::Button,
            "Timer" => CompoKind::Timer,
            "Cinema" => CompoKind::Cinema,
            "TileNew" => CompoKind::Tile,
            "SliderNew" | "GaugeNew" => CompoKind::Slider,
            "ScrollbarNew" => CompoKind::Scrollbar,
            "CGCaption" => CompoKind::CGCaption,
            "PrevMenuNew" => CompoKind::PrevMenu,
            "Sound" => CompoKind::Sound,
            "Movie" => CompoKind::Movie,
            _ => CompoKind::Other,
        }
    }

    pub fn type_id(self) -> i64 {
        match self {
            CompoKind::Box => 1,
            CompoKind::Image => 2,
            CompoKind::Message => 3,
            CompoKind::Menu => 4,
            CompoKind::Edit => 5,
            CompoKind::Caption => 7,
            CompoKind::Button => 8,
            CompoKind::Timer => 9,
            CompoKind::Cinema => 10,
            CompoKind::Tile => 11,
            CompoKind::Slider => 12,
            CompoKind::Scrollbar => 13,
            CompoKind::CGCaption => 14,
            CompoKind::PrevMenu => 15,
            CompoKind::Sound => 16,
            CompoKind::Movie => 17,
            CompoKind::Other => 0,
        }
    }

    pub fn is_audio(self) -> bool {
        matches!(self, CompoKind::Sound | CompoKind::Movie)
    }

    pub fn is_visual(self) -> bool {
        !matches!(self, CompoKind::Sound | CompoKind::Timer)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Motion {
    pub name: String,
    pub prop: u16,
    pub from: f64,
    pub to: f64,
    pub start: u64,
    pub dur: u64,
    pub kind: i64,
}

/// Parent value that puts a component on the back page (LiveMaker's
/// BACKSURFACE). Back-page components are not drawn until a Flip.
pub const BACK_PAGE: &str = "\u{1}";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MenuItem {
    pub text: String,
    pub enabled: bool,
    pub checked: bool,
    pub visible: bool,
    pub selected: bool,
    pub group: i64,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    // PrevMenu image states
    pub img: String,
    pub img_in: String,
    pub img_down: String,
    pub img_dis: String,
    pub img_sel: String,
    pub img_sel_in: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MenuState {
    pub items: Vec<MenuItem>,
    pub hover: i32,
    pub bg: String,
    pub opened: bool,
    /// PrevMenu: (time, item) when ONPLAYEND fires after a click.
    pub pending_end: Option<(u64, usize)>,
    /// Menu: first visible row, visible row count (0 = all) and row height.
    #[serde(default)]
    pub scroll: i32,
    #[serde(default)]
    pub rows: i32,
    #[serde(default)]
    pub row_h: i32,
    /// Right/bottom border thickness (left/top are folded into item positions).
    #[serde(default)]
    pub pad: (i32, i32),
}

impl MenuState {
    /// Vertical offset of rows (scrolling) and whether row i is in view.
    pub fn row_visible(&self, i: usize) -> bool {
        self.rows <= 0 || (i as i32 >= self.scroll && (i as i32) < self.scroll + self.rows)
    }
    pub fn y_off(&self) -> i32 {
        self.scroll * self.row_h
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Rt {
    pub timer_acc: u64,
    pub anim_acc: u64,
    pub frame: u32,
    pub hover: bool,
    pub pressed: bool,
    pub started: bool,
    pub playing: bool,
    pub play_start: u64,
    pub fired_end: bool,
    pub dragging: bool,
    /// Measured text size for captions.
    #[serde(default)]
    pub tsize: (i32, i32),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Compo {
    pub name: String,
    pub kind: CompoKind,
    pub props: BTreeMap<u16, Value>,
    pub seq: u64,
    pub cabinet: Option<String>,
    pub rt: Rt,
    pub motions: Vec<Motion>,
    pub menu: Option<MenuState>,
    pub text: Option<crate::text::TextBox>,
    pub text_save: Option<crate::text::TextSave>,
}

impl Compo {
    pub fn prop(&self, p: u16) -> Value {
        self.props.get(&p).cloned().unwrap_or_else(|| default_prop(self.kind, p))
    }
    pub fn prop_str(&self, p: u16) -> String {
        self.prop(p).to_str().to_string()
    }
    pub fn int(&self, p: u16) -> i64 {
        self.prop(p).to_int()
    }
    pub fn flag(&self, p: u16) -> bool {
        self.prop(p).to_bool()
    }
    pub fn parent(&self) -> String {
        self.prop_str(PR_PARENT)
    }
}

pub fn default_prop(kind: CompoKind, p: u16) -> Value {
    match p {
        PR_VISIBLE => Value::Bool(true),
        PR_ALPHA => Value::Int(255),
        PR_ZOOMX | PR_ZOOMY => Value::Int(256),
        PR_COLOR => Value::Int(-1),
        PR_FONTCOLOR => Value::Int(0xFFFFFF),
        PR_FONTHEIGHT => Value::Int(20),
        PR_FONTBORDERCOLOR | PR_FONTSHADOWCOLOR => Value::Int(0),
        PR_FONTHOVERCOLOR => Value::Int(0x00FFFF),
        PR_HOVERCOLOR => Value::Int(-1),
        PR_TEXTDELAY => Value::Int(64),
        PR_VOLUME => Value::Int(1000),
        PR_MAX => Value::Int(100),
        PR_ROWCOUNT => Value::Int(0),
        PR_DELAY => match kind {
            CompoKind::Timer => Value::Int(1000),
            _ => Value::Int(0),
        },
        PR_GROUPINDEX => Value::Int(-1),
        PR_SOURCE | PR_NAME | PR_PARENT | PR_TEXT | PR_FONTNAME | PR_TAG | PR_HOVERSOURCE | PR_PRESSEDSOURCE
        | PR_THUMBSOURCE | PR_BUTTONSOURCE | PR_CHECKSOURCE => Value::str(""),
        p if is_event_prop(p) => Value::str(""),
        _ => Value::Int(0),
    }
}

pub fn is_event_prop(p: u16) -> bool {
    matches!(
        p,
        PR_ONPLAYING
            | PR_ONNOTIFY
            | PR_ONMOUSEMOVE
            | PR_ONMOUSEOUT
            | PR_ONLBTNDOWN
            | PR_ONLBTNUP
            | PR_ONRBTNDOWN
            | PR_ONRBTNUP
            | PR_ONWHEELDOWN
            | PR_ONWHEELUP
            | PR_ONPLAYEND
            | PR_ONLINK
            | PR_ONSELECT
            | PR_ONOPENING
            | PR_ONOPENED
            | PR_ONCLOSING
            | PR_ONCLOSED
            | PR_ONPLAYSTART
            | PR_ONMOUSEIN
            | PR_ONMAPIN
            | PR_ONMAPOUT
            | PR_ONIDLE
            | PR_ONHOLD
            | PR_ONRELEASE
            | PR_ONKEYDOWN
            | PR_ONKEYUP
            | PR_ONKEYREPEAT
            | PR_ONFOCUSIN
            | PR_ONFOCUSOUT
    )
}

#[derive(Default)]
pub struct Compos {
    pub map: HashMap<String, Compo>,
    pub seq: u64,
}

impl Compos {
    pub fn get(&self, name: &str) -> Option<&Compo> {
        self.map.get(&key(name))
    }
    pub fn get_mut(&mut self, name: &str) -> Option<&mut Compo> {
        self.map.get_mut(&key(name))
    }
    pub fn exists(&self, name: &str) -> bool {
        self.map.contains_key(&key(name))
    }
    /// A named PropMotion is an object of its own in LiveMaker: Exists sees it
    /// until it finishes and ObjDel stops it. Here it lives on its target.
    pub fn motion_exists(&self, name: &str) -> bool {
        let k = key(name);
        !k.is_empty() && self.map.values().any(|c| c.motions.iter().any(|m| key(&m.name) == k))
    }
    pub fn delete_motion(&mut self, name: &str) {
        let k = key(name);
        if k.is_empty() {
            return;
        }
        for c in self.map.values_mut() {
            c.motions.retain(|m| key(&m.name) != k);
        }
    }
    pub fn insert(&mut self, name: &str, kind: CompoKind, now: u64) -> &mut Compo {
        self.seq += 1;
        let k = key(name);
        let c = Compo {
            name: name.to_string(),
            kind,
            props: BTreeMap::new(),
            seq: self.seq,
            cabinet: None,
            rt: Rt { play_start: now, ..Default::default() },
            motions: Vec::new(),
            menu: None,
            text: None,
            text_save: None,
        };
        self.map.insert(k.clone(), c);
        self.map.get_mut(&k).unwrap()
    }

    /// Delete a component and all of its children.
    pub fn delete(&mut self, name: &str, audio: &mut Vec<AudioCmd>) {
        let k = key(name);
        let Some(c) = self.map.remove(&k) else { return };
        if c.kind.is_audio() || c.kind == CompoKind::Cinema {
            audio.push(AudioCmd::Stop { ch: k.clone(), fade_ms: 0 });
        }
        let kids: Vec<String> = self.map.values().filter(|x| key(&x.parent()) == k).map(|x| x.name.clone()).collect();
        for kid in kids {
            self.delete(&kid, audio);
        }
    }

    pub fn children(&self, name: &str) -> Vec<String> {
        let k = key(name);
        self.map.values().filter(|x| key(&x.parent()) == k).map(|x| x.name.clone()).collect()
    }

    /// Absolute screen position of a component's top-left corner.
    pub fn abs_pos(&self, name: &str) -> (f32, f32) {
        let mut x = 0.0;
        let mut y = 0.0;
        let mut cur = self.get(name);
        let mut guard = 0;
        while let Some(c) = cur {
            // OFFSETX/Y is the anchor (and zoom centre) that sits at
            // LEFT/TOP: the CG album centres its thumbnails this way and
            // zooms them in from that point.
            let zx = c.int(PR_ZOOMX) as f32 / 256.0;
            let zy = c.int(PR_ZOOMY) as f32 / 256.0;
            x += (c.int(PR_LEFT) + c.int(PR_PLUSX)) as f32 - c.int(PR_OFFSETX) as f32 * zx;
            y += (c.int(PR_TOP) + c.int(PR_PLUSY)) as f32 - c.int(PR_OFFSETY) as f32 * zy;
            let p = c.parent();
            guard += 1;
            if p.is_empty() || guard > 32 {
                break;
            }
            cur = self.get(&p);
        }
        (x, y)
    }

    /// Visible on screen: itself and all ancestors visible, none in a cabinet.
    pub fn shown(&self, name: &str) -> bool {
        let mut cur = self.get(name);
        let mut guard = 0;
        while let Some(c) = cur {
            if !c.flag(PR_VISIBLE) || c.cabinet.is_some() {
                return false;
            }
            let p = c.parent();
            guard += 1;
            if p == BACK_PAGE {
                return false;
            }
            if p.is_empty() || guard > 32 {
                return true;
            }
            cur = self.get(&p);
            if cur.is_none() {
                return true;
            }
        }
        false
    }

    /// The top ancestor of `name` (itself when it has no live parent).
    pub fn root_of(&self, name: &str) -> String {
        let mut n = name.to_string();
        for _ in 0..32 {
            let Some(c) = self.get(&n) else { break };
            let p = c.parent();
            if p.is_empty() || p == BACK_PAGE || !self.exists(&p) {
                break;
            }
            n = p;
        }
        n
    }

    /// On the back page: its top ancestor's parent is BACKSURFACE.
    pub fn on_back(&self, name: &str) -> bool {
        let r = self.root_of(name);
        self.get(&r).map(|c| c.parent() == BACK_PAGE).unwrap_or(false)
    }

    pub fn in_cabinet(&self, name: &str) -> bool {
        let mut cur = self.get(name);
        let mut guard = 0;
        while let Some(c) = cur {
            if c.cabinet.is_some() {
                return true;
            }
            let p = c.parent();
            guard += 1;
            if p.is_empty() || guard > 32 {
                return false;
            }
            cur = self.get(&p);
        }
        false
    }

    pub fn ignore_mouse(&self, name: &str) -> bool {
        self.get(name).map(|c| c.int(PR_IGNOREMOUSE) & 1 != 0).unwrap_or(true)
    }
}

// ------------------------------------------------------------------ images

/// Pack key for an image source path, frame 0.
pub fn image_key(e: &Engine, src: &str) -> Option<String> {
    let s = src.trim();
    if s.is_empty() {
        return None;
    }
    let mut n = crate::pak::norm(s);
    if !e.game.images.contains_key(&n) {
        let with = format!("{n}.gal");
        if e.game.images.contains_key(&with) {
            n = with;
        } else {
            return None;
        }
    }
    Some(n)
}

/// The LiveCinema timeline a Cinema source names, if it is a .lcm file.
pub fn cinema_lcm(e: &mut Engine, src: &str) -> Option<Rc<crate::lcm::Lcm>> {
    let n = crate::pak::norm(src.trim());
    if !n.ends_with(".lcm") {
        return None;
    }
    if let Some(l) = e.lcms.get(&n) {
        return l.clone();
    }
    let l = e.host.read(&n).and_then(|d| crate::lcm::parse(&d)).map(Rc::new);
    if l.is_none() {
        e.host.log(&format!("cannot read cinema {n}"));
    }
    e.lcms.insert(n, l.clone());
    l
}

pub fn image_size(e: &Engine, src: &str) -> Option<(i32, i32, u32)> {
    image_key(e, src).and_then(|k| e.game.images.get(&k).copied())
}

/// Natural size of a component (before any WIDTH/HEIGHT override).
fn natural_size(e: &Engine, c: &Compo) -> (i64, i64) {
    match c.kind {
        CompoKind::Cinema if crate::pak::norm(&c.prop_str(PR_SOURCE)).ends_with(".lcm") => e
            .lcms
            .get(&crate::pak::norm(c.prop_str(PR_SOURCE).trim()))
            .and_then(|l| l.as_ref())
            .map(|l| (l.width as i64, l.height as i64))
            .unwrap_or((0, 0)),
        CompoKind::Image | CompoKind::Button | CompoKind::Slider | CompoKind::Scrollbar | CompoKind::Cinema | CompoKind::Tile => {
            image_size(e, &c.prop_str(PR_SOURCE)).map(|(w, h, _)| (w as i64, h as i64)).unwrap_or((0, 0))
        }
        CompoKind::Caption | CompoKind::CGCaption => (c.rt.tsize.0 as i64, c.rt.tsize.1 as i64),
        CompoKind::PrevMenu => {
            let bg = c.menu.as_ref().map(|m| m.bg.clone()).unwrap_or_default();
            image_size(e, &bg).map(|(w, h, _)| (w as i64, h as i64)).unwrap_or((0, 0))
        }
        CompoKind::Menu => {
            let m = c.menu.as_ref();
            let pad = m.map(|m| m.pad).unwrap_or((0, 0));
            let w = m.map(|m| m.items.iter().map(|i| i.x + i.w).max().unwrap_or(0)).unwrap_or(0) + c.int(PR_MARGINX) as i32 + pad.0;
            let h = match m {
                Some(m) if m.rows > 0 => m.items.first().map(|i| i.y).unwrap_or(0) + m.rows * m.row_h + c.int(PR_MARGINY) as i32 + pad.1,
                Some(m) => m.items.iter().map(|i| i.y + i.h).max().unwrap_or(0) + c.int(PR_MARGINY) as i32 + pad.1,
                None => 0,
            };
            (w as i64, h as i64)
        }
        _ => (0, 0),
    }
}

pub fn size_of(e: &Engine, c: &Compo) -> (i64, i64) {
    let (nw, nh) = natural_size(e, c);
    let w = c.props.get(&PR_WIDTH).map(|v| v.to_int()).filter(|w| *w > 0).unwrap_or(nw);
    let h = c.props.get(&PR_HEIGHT).map(|v| v.to_int()).filter(|h| *h > 0).unwrap_or(nh);
    (w, h)
}

// --------------------------------------------------------------- properties

pub fn get_prop(e: &mut Engine, obj: &str, p: u16) -> Value {
    let Some(c) = e.compos.get(obj) else {
        return match p {
            PR_VISIBLE | PR_PLAYING => Value::Bool(false),
            _ => default_prop(CompoKind::Other, p),
        };
    };
    match p {
        PR_NAME => Value::string(c.name.clone()),
        PR_WIDTH | PR_ORIGWIDTH => Value::Int(size_of(e, c).0),
        PR_HEIGHT | PR_ORIGHEIGHT => {
            let c = e.compos.get(obj).unwrap();
            if c.kind == CompoKind::Message && p == PR_ORIGHEIGHT {
                return Value::Int(size_of(e, c).1);
            }
            Value::Int(size_of(e, c).1)
        }
        PR_COMPOTYPE => Value::Int(c.kind.type_id()),
        PR_PLAYING => {
            let kind = c.kind;
            let started = c.rt.started;
            let playing = c.rt.playing;
            if kind.is_audio() {
                let (pl, _, _) = e.host.sound_state(&key(obj));
                Value::Bool(started && pl)
            } else if kind == CompoKind::Message {
                let c = e.compos.get(obj).unwrap();
                Value::Bool(c.text.as_ref().map(|t| t.playing).unwrap_or(false))
            } else {
                Value::Bool(playing)
            }
        }
        PR_INDEX | PR_COUNT if c.kind.is_audio() => {
            let (_, pos, len) = e.host.sound_state(&key(obj));
            Value::Int(if p == PR_INDEX { pos } else { len })
        }
        PR_INDEX | PR_COUNT | PR_TEXT | PR_CARETX | PR_CARETY | PR_CARETHEIGHT if c.kind == CompoKind::Message => {
            crate::text::get_prop(e, obj, p)
        }
        PR_INDEX if c.kind == CompoKind::Image || c.kind == CompoKind::Cinema => Value::Int(c.rt.frame as i64),
        PR_COUNT if c.kind == CompoKind::Image => {
            Value::Int(image_size(e, &c.prop_str(PR_SOURCE)).map(|x| x.2 as i64).unwrap_or(1))
        }
        PR_TOPINDEX if c.kind == CompoKind::Menu => Value::Int(c.menu.as_ref().map(|m| m.scroll as i64).unwrap_or(0)),
        PR_COUNT if c.kind == CompoKind::Menu || c.kind == CompoKind::PrevMenu => {
            Value::Int(c.menu.as_ref().map(|m| m.items.len() as i64).unwrap_or(0))
        }
        _ => c.prop(p),
    }
}

pub fn set_prop(e: &mut Engine, obj: &str, p: u16, v: Value) {
    e.dirty = true;
    if p == PR_NAME {
        // Rename.
        let newn = v.to_str().to_string();
        if let Some(mut c) = e.compos.map.remove(&key(obj)) {
            let oldk = key(obj);
            c.name = newn.clone();
            for o in e.compos.map.values_mut() {
                if key(&o.parent()) == oldk {
                    o.props.insert(PR_PARENT, Value::string(newn.clone()));
                }
            }
            e.compos.map.insert(key(&newn), c);
        }
        return;
    }
    let kind = match e.compos.get(obj) {
        Some(c) => c.kind,
        None => return,
    };
    if kind == CompoKind::Message && matches!(p, PR_INDEX | PR_TEXT) {
        crate::text::set_prop(e, obj, p, v);
        return;
    }
    let old = e.compos.get(obj).map(|c| c.prop(p)).unwrap_or_default();
    if let Some(c) = e.compos.get_mut(obj) {
        c.props.insert(p, v.clone());
        if p == PR_SOURCE {
            c.rt.frame = 0;
            c.rt.anim_acc = 0;
            c.rt.playing = true;
            c.rt.fired_end = false;
        }
    }
    if kind.is_audio() {
        let k = key(obj);
        match p {
            PR_VOLUME => {
                let vol = v.to_float() as f32 / 1000.0;
                e.audio.push(AudioCmd::Volume { ch: k, volume: vol });
            }
            PR_PAUSED => {
                let paused = v.to_bool();
                let started = e.compos.get(obj).map(|c| c.rt.started).unwrap_or(false);
                if !paused && !started {
                    play_media(e, obj);
                } else if old.to_bool() != paused {
                    e.audio.push(AudioCmd::Pause { ch: k, paused });
                }
            }
            PR_SOURCE => {
                let started = e.compos.get(obj).map(|c| c.rt.started).unwrap_or(false);
                let paused = e.compos.get(obj).map(|c| c.flag(PR_PAUSED)).unwrap_or(true);
                if started || !paused {
                    play_media(e, obj);
                }
            }
            _ => {}
        }
    }
    if kind == CompoKind::Menu && p == PR_TEXT {
        layout_menu(e, obj);
    }
    if kind == CompoKind::Cinema && p == PR_SOURCE {
        // A new timeline starts from the beginning.
        let src = e.compos.get(obj).map(|c| c.prop_str(PR_SOURCE)).unwrap_or_default();
        if cinema_lcm(e, &src).is_some() {
            e.audio.push(AudioCmd::Stop { ch: key(obj), fade_ms: 0 });
            if let Some(c) = e.compos.get_mut(obj) {
                c.rt.anim_acc = 0;
                c.rt.started = false;
                c.rt.playing = true;
                c.rt.fired_end = false;
            }
        }
    }
    if kind == CompoKind::Menu && p == PR_TOPINDEX {
        if let Some(m) = e.compos.get_mut(obj).and_then(|c| c.menu.as_mut()) {
            let max = if m.rows > 0 { m.items.len() as i32 - m.rows } else { 0 };
            m.scroll = (v.to_int() as i32).clamp(0, max.max(0));
        }
    }
    if kind == CompoKind::Menu && matches!(p, PR_FONTHEIGHT | PR_MARGINX | PR_MARGINY | PR_LINESPACE) {
        layout_menu(e, obj);
    }
    if matches!(kind, CompoKind::Caption | CompoKind::CGCaption) && matches!(p, PR_TEXT | PR_FONTHEIGHT | PR_LINESPACE) {
        measure_caption(e, obj);
    }
}

/// Cache a caption's text block size (used as its natural size).
pub fn measure_caption(e: &mut Engine, name: &str) {
    let Some(c) = e.compos.get(name) else { return };
    let txt = c.prop_str(PR_TEXT);
    let size = c.int(PR_FONTHEIGHT).max(1) as i32;
    let space = c.int(PR_LINESPACE) as i32;
    let lines: Vec<&str> = txt.split("\r\n").flat_map(|l| l.split('\n')).collect();
    let mut w = 0;
    for l in &lines {
        let lw: i32 = l.chars().map(|ch| e.host.measure(size, ch).0).sum();
        w = w.max(lw);
    }
    let n = lines.len().max(1) as i32;
    let h = n * size + (n - 1) * space;
    if let Some(c) = e.compos.get_mut(name) {
        c.rt.tsize = (w, h);
    }
}

// ----------------------------------------------------------------- creation

pub fn create(e: &mut Engine, t: Option<usize>, c: &Cmd) {
    let kind = CompoKind::from_cmd(&c.t);
    let name = e.eval_cmd(t, c, "Name").to_str().to_string();
    if name.is_empty() {
        return;
    }
    let eval_prop = |e: &mut Engine, a: &Arg| -> Option<Value> {
        match a {
            Arg::Expr(ex) if !ex.is_empty() => {
                let ex = ex.clone();
                Some(e.eval(t, &ex))
            }
            Arg::Str(s) => Some(Value::Str(s.clone())),
            Arg::Int(i) => Some(Value::Int(*i)),
            _ => None,
        }
    };
    let mut prop_args: Vec<(u16, &Arg)> = c.args.iter().filter(|(k, _)| k.starts_with("PR_")).filter_map(|(k, a)| prop_id(k).map(|id| (id, a))).collect();
    // The args arrive sorted by name; parent and source go first so the
    // others can read the size they give.
    prop_args.sort_by_key(|(id, _)| match *id {
        PR_PARENT => 0,
        PR_SOURCE => 1,
        _ => 2,
    });
    let had = e.compos.exists(&name);
    let now = e.now;
    if had {
        // Re-creating: the args may read the old instance, so evaluate
        // them all before replacing it.
        let mut props: Vec<(u16, Value)> = Vec::new();
        for (id, a) in &prop_args {
            if let Some(v) = eval_prop(e, a) {
                props.push((*id, v));
            }
        }
        e.compos.delete(&name, &mut e.audio);
        let comp = e.compos.insert(&name, kind, now);
        for (id, v) in props {
            comp.props.insert(id, v);
        }
    } else {
        // New component: it exists while its args are evaluated, in order,
        // so an arg can read a property set before it (dialog frames place
        // their right and bottom edges from their own image size).
        e.compos.insert(&name, kind, now);
        for (id, a) in &prop_args {
            if let Some(v) = eval_prop(e, a) {
                if let Some(comp) = e.compos.get_mut(&name) {
                    comp.props.insert(*id, v);
                }
            }
        }
    }
    let Some(comp) = e.compos.get_mut(&name) else { return };
    if kind == CompoKind::Message {
        comp.text = Some(crate::text::TextBox::default());
    }
    comp.rt.playing = true;
    e.dirty = true;
    match kind {
        CompoKind::Caption | CompoKind::CGCaption => measure_caption(e, &name),
        CompoKind::Menu => {
            e.compos.get_mut(&name).unwrap().menu = Some(MenuState { hover: -1, ..Default::default() });
            layout_menu(e, &name);
            center_menu(e, &name);
            // Opening handler runs before the menu is shown.
            e.fire_sync(&name, PR_ONOPENING, vec![]);
        }
        CompoKind::PrevMenu => load_prevmenu(e, &name),
        CompoKind::Cinema => {
            // Load the timeline now so its size is known to the script.
            let src = e.compos.get(&name).map(|c| c.prop_str(PR_SOURCE)).unwrap_or_default();
            cinema_lcm(e, &src);
        }
        CompoKind::Sound | CompoKind::Movie => {
            let paused = e.compos.get(&name).map(|c| c.flag(PR_PAUSED)).unwrap_or(true);
            if !paused {
                play_media(e, &name);
            }
        }
        _ => {}
    }
}

fn split_items(s: &str) -> Vec<String> {
    if s.is_empty() {
        return Vec::new();
    }
    let s = s.strip_suffix("\r\n").unwrap_or(s);
    s.split("\r\n").map(|x| x.to_string()).collect()
}

pub fn layout_menu(e: &mut Engine, name: &str) {
    let Some(c) = e.compos.get(name) else { return };
    let text = c.prop_str(PR_TEXT);
    let size = c.int(PR_FONTHEIGHT).max(8) as i32;
    let space = c.int(PR_LINESPACE) as i32;
    let mx = c.int(PR_MARGINX) as i32;
    let my = c.int(PR_MARGINY) as i32;
    let old: Vec<MenuItem> = c.menu.as_ref().map(|m| m.items.clone()).unwrap_or_default();
    let (bl, bt, br, bb) = menu_borders(e, c);
    let mx = mx + bl;
    let labels = split_items(&text);
    let mut items = Vec::new();
    let mut y = my + bt;
    let mut maxw = 0;
    for (i, l) in labels.iter().enumerate() {
        let w: i32 = l.chars().map(|ch| e.host.measure(size, ch).0).sum();
        maxw = maxw.max(w);
        let o = old.get(i);
        items.push(MenuItem {
            text: l.clone(),
            enabled: o.map(|o| o.enabled).unwrap_or(true),
            checked: o.map(|o| o.checked).unwrap_or(false),
            visible: o.map(|o| o.visible).unwrap_or(true),
            x: mx,
            y,
            w: 0,
            h: size + space,
            ..Default::default()
        });
        y += size + space;
    }
    // Same check column as the renderer: half the CHECKSOURCE strip.
    let chk = c.prop_str(PR_CHECKSOURCE);
    let check_w = if chk.is_empty() { Some(size) } else { image_size(e, &chk).map(|(w, _, _)| w / 2) }.unwrap_or(0);
    for it in &mut items {
        it.w = maxw + check_w;
    }
    let n = items.len() as i32;
    let rc = c.int(PR_ROWCOUNT) as i32;
    let rows = if rc > 0 && rc < n { rc } else { 0 };
    let c = e.compos.get_mut(name).unwrap();
    let m = c.menu.get_or_insert_with(Default::default);
    m.items = items;
    m.rows = rows;
    m.row_h = size + space;
    m.pad = (br, bb);
    let max_scroll = if rows > 0 { n - rows } else { 0 };
    m.scroll = m.scroll.clamp(0, max_scroll.max(0));
}

/// Border thickness (left, top, right, bottom) from the frame images.
fn menu_borders(e: &Engine, c: &Compo) -> (i32, i32, i32, i32) {
    let sz = |p: u16| image_size(e, &c.prop_str(p)).map(|(w, h, _)| (w, h)).unwrap_or((0, 0));
    let (tl, tc, tr) = (sz(PR_BORDERSOURCETL), sz(PR_BORDERSOURCETC), sz(PR_BORDERSOURCETR));
    let (cl, cr) = (sz(PR_BORDERSOURCECL), sz(PR_BORDERSOURCECR));
    let (bl, bc, br) = (sz(PR_BORDERSOURCEBL), sz(PR_BORDERSOURCEBC), sz(PR_BORDERSOURCEBR));
    (
        cl.0.max(bl.0),
        tl.1.max(tc.1).max(tr.1),
        cr.0.max(br.0),
        bl.1.max(bc.1).max(br.1),
    )
}

/// Centre a menu that was created without a position inside its parent.
fn center_menu(e: &mut Engine, name: &str) {
    let Some(c) = e.compos.get(name) else { return };
    if c.props.contains_key(&PR_LEFT) || c.props.contains_key(&PR_TOP) {
        return;
    }
    let (w, h) = size_of(e, c);
    let parent = c.prop_str(PR_PARENT);
    let (pw, ph) = match e.compos.get(&parent) {
        Some(p) => size_of(e, p),
        None => (e.game.width as i64, e.game.height as i64),
    };
    let (pw, ph) = if pw <= 0 || ph <= 0 { (e.game.width as i64, e.game.height as i64) } else { (pw, ph) };
    let c = e.compos.get_mut(name).unwrap();
    c.props.insert(PR_LEFT, Value::Int(((pw - w) / 2).max(0)));
    c.props.insert(PR_TOP, Value::Int(((ph - h) / 2).max(0)));
}

fn load_prevmenu(e: &mut Engine, name: &str) {
    let src = e.compos.get(name).map(|c| c.prop_str(PR_SOURCE)).unwrap_or_default();
    let k = crate::pak::norm(&src);
    let data = e.host.read(&format!("{k}.json"));
    let Some(j) = data.and_then(|d| serde_json::from_slice::<J>(&d).ok()) else {
        e.warn(format!("missing preview menu {src}"));
        return;
    };
    let dir = match src.rfind(|c| c == '\\' || c == '/') {
        Some(i) => &src[..=i],
        None => "",
    };
    let p = |s: &J| -> String {
        let s = s.as_str().unwrap_or("");
        if s.is_empty() {
            String::new()
        } else {
            format!("{dir}{s}")
        }
    };
    let mut items = Vec::new();
    for it in j["Button"]["Item"].as_array().into_iter().flatten() {
        let num = |k: &str| it[k].as_str().and_then(|s| s.parse::<i32>().ok()).unwrap_or(0);
        let img = p(&it["Path"]);
        let (w, h) = image_size(e, &img).map(|(w, h, _)| (w, h)).unwrap_or((0, 0));
        items.push(MenuItem {
            text: it["Name"].as_str().unwrap_or("").to_string(),
            enabled: true,
            visible: true,
            group: num("Group") as i64,
            x: num("Left"),
            y: num("Top"),
            w,
            h,
            img,
            img_in: p(&it["InImagePath"]),
            img_down: p(&it["SettleImagePath"]),
            img_dis: p(&it["DisImagePath"]),
            img_sel: p(&it["DownImagePath"]),
            img_sel_in: p(&it["DownInImagePath"]),
            ..Default::default()
        });
    }
    let bg = p(&j["BGFile"]);
    if let Some(c) = e.compos.get_mut(name) {
        c.menu = Some(MenuState { items, hover: -1, bg, opened: true, ..Default::default() });
    }
}

// ------------------------------------------------------------------- media

pub fn play_media(e: &mut Engine, name: &str) {
    let Some(c) = e.compos.get_mut(name) else { return };
    c.rt.started = true;
    c.rt.playing = true;
    c.rt.fired_end = false;
    c.rt.play_start = e.now;
    c.rt.frame = 0;
    if !c.kind.is_audio() {
        return;
    }
    let src = c.prop_str(PR_SOURCE);
    let vol = c.int(PR_VOLUME) as f32 / 1000.0;
    let pan = c.int(PR_BALANCE) as f32 / 1000.0;
    let repeat = c.flag(PR_REPEAT);
    let repeat_pos = c.int(PR_REPEATPOS);
    let path = crate::pak::norm(&src);
    if !e.sound_on && !path.is_empty() {
        // Still "play" so PLAYING-based waits behave; the frontend mutes.
    }
    e.audio.push(AudioCmd::Play { ch: key(name), path, volume: vol, pan, repeat, repeat_pos });
}

pub fn stop_media(e: &mut Engine, name: &str, fade: i64) {
    for n in split_names(name) {
        if let Some(c) = e.compos.get_mut(&n) {
            c.rt.playing = false;
            if c.kind.is_audio() || c.kind == CompoKind::Cinema {
                e.audio.push(AudioCmd::Stop { ch: key(&n), fade_ms: fade.max(0) });
                c.rt.started = false;
            }
        }
    }
}

// --------------------------------------------------------------- cabinets

pub fn cabinet(e: &mut Engine, t: Option<usize>, c: &Cmd) {
    let cab = e.eval_cmd(t, c, "Name").to_str().to_string();
    let act = e.eval_cmd(t, c, "Act").to_bool();
    let mut targets: Vec<String> = Vec::new();
    if let Some(Arg::Exprs(es)) = c.arg("Targets") {
        for ex in es.clone() {
            let v = e.eval(t, &ex).to_str().to_string();
            targets.extend(split_names(&v));
        }
    }
    let tk: Vec<String> = targets.iter().map(|x| key(x)).collect();
    let ck = key(&cab);
    e.dirty = true;
    if &*c.t == "SaveCabinet" {
        // Act 0 stores the targets; Act 1 stores every back-page component
        // but the targets (menus first flip the scene to the back, then
        // store it).
        let names: Vec<String> = if act {
            e.compos
                .map
                .values()
                .filter(|x| x.cabinet.is_none() && x.kind.is_visual() && x.parent() == BACK_PAGE && !tk.contains(&key(&x.name)))
                .map(|x| x.name.clone())
                .collect()
        } else {
            targets.iter().filter(|n| e.compos.exists(n)).cloned().collect()
        };
        for n in &names {
            if let Some(x) = e.compos.get_mut(n) {
                x.cabinet = Some(ck.clone());
                x.rt.hover = false;
            }
        }
        let entry = e.cabinets.entry(ck).or_default();
        for n in names {
            if !entry.contains(&n) {
                entry.push(n);
            }
        }
    } else {
        let list = e.cabinets.get(&ck).cloned().unwrap_or_default();
        let mut keep = Vec::new();
        for n in list {
            let inlist = tk.contains(&key(&n));
            let sel = if tk.is_empty() { true } else if act { !inlist } else { inlist };
            if sel {
                // Restored components go to the back page.
                let top = e.compos.get(&n).map(|x| x.parent()).map(|p| p.is_empty() || p == BACK_PAGE || !e.compos.exists(&p)).unwrap_or(false);
                if let Some(x) = e.compos.get_mut(&n) {
                    x.cabinet = None;
                    if top {
                        x.props.insert(PR_PARENT, Value::str(BACK_PAGE));
                    }
                }
            } else if e.compos.exists(&n) {
                keep.push(n);
            }
        }
        if keep.is_empty() {
            e.cabinets.remove(&ck);
        } else {
            e.cabinets.insert(ck, keep);
        }
    }
}

// ------------------------------------------------------------- transitions

/// Transition request the frontend animates: it captures the last
/// presented frame and blends to the live scene over `time` ms.
#[derive(Clone, Debug)]
pub struct Transition {
    pub wipe: i64,
    pub time: u64,
    pub reverse: bool,
    pub start: u64,
    pub source: String,
}

pub fn flip(e: &mut Engine, t: Option<usize>, c: &Cmd) {
    let wipe = e.eval_cmd(t, c, "Wipe").to_int();
    let time = e.eval_cmd(t, c, "Time").to_int().max(0) as u64;
    let reverse = e.eval_cmd(t, c, "Reverse").to_bool();
    let act = e.eval_cmd(t, c, "Act").to_int();
    let del = e.eval_cmd(t, c, "Delete").to_bool();
    let source = e.eval_cmd(t, c, "Source").to_str().to_string();
    if e.eval_cmd(t, c, "StopEvent").to_bool() {
        // Input is ignored while the transition runs (this frame included).
        e.input.drop_events();
        e.input_block_until = e.input_block_until.max(e.now + time);
    }
    let mut targets = Vec::new();
    if let Some(Arg::Exprs(es)) = c.arg("Targets") {
        for ex in es.clone() {
            let v = e.eval(t, &ex).to_str().to_string();
            targets.extend(split_names(&v));
        }
    }
    // Swap the pages (LiveMaker フリップ). Act 0 (FL_OUT) sends only the
    // targets from the front to the back; Act 1 (FL_STAY) sends everything
    // but the targets. Every back-page component comes to the front. With
    // Delete, what leaves the front is destroyed instead of kept on the back.
    // Only top-level components move: children follow their parent, and
    // stored (cabinet) and non-visual components are not on either page.
    let tk: Vec<String> = targets.iter().map(|x| key(x)).collect();
    let mut to_back = Vec::new();
    let mut to_front = Vec::new();
    for x in e.compos.map.values() {
        if x.cabinet.is_some() || !x.kind.is_visual() {
            continue;
        }
        let p = x.parent();
        if p == BACK_PAGE {
            to_front.push(x.name.clone());
        } else if p.is_empty() || !e.compos.exists(&p) {
            let named = tk.contains(&key(&x.name));
            if named == (act == 0) {
                to_back.push(x.name.clone());
            }
        }
    }
    for n in to_back {
        if del {
            e.compos.delete(&n, &mut e.audio);
        } else if let Some(x) = e.compos.get_mut(&n) {
            x.props.insert(PR_PARENT, Value::str(BACK_PAGE));
            x.rt.hover = false;
        }
    }
    for n in to_front {
        if let Some(x) = e.compos.get_mut(&n) {
            x.props.insert(PR_PARENT, Value::str(""));
        }
    }
    e.dirty = true;
    if time == 0 || e.skip_transitions() {
        e.transition = None;
        return;
    }
    e.transition = Some(Transition { wipe, time, reverse, start: e.now, source });
    if let Some(ti) = t {
        let until = e.now + time;
        e.threads[ti].frames.last_mut().unwrap().pc += 1;
        e.threads[ti].block = Block::Until(until);
        e.flip_blocked = true;
    }
}

// ------------------------------------------------------------------ motion

pub fn prop_motion(e: &mut Engine, t: Option<usize>, c: &Cmd) {
    let mname = e.eval_cmd(t, c, "Name").to_str().to_string();
    let obj = e.eval_cmd(t, c, "ObjName").to_str().to_string();
    let prop = (e.eval_cmd(t, c, "ObjProp").to_int() + 1) as u16;
    let to = e.eval_cmd(t, c, "Value").to_float();
    let dur = e.eval_cmd(t, c, "Time").to_int().max(0) as u64;
    let kind = e.eval_cmd(t, c, "MoveType").to_int();
    let from = get_prop(e, &obj, prop).to_float();
    if dur == 0 {
        set_prop(e, &obj, prop, Value::Int(to.round() as i64));
        return;
    }
    let now = e.now;
    if let Some(cc) = e.compos.get_mut(&obj) {
        cc.motions.retain(|m| m.prop != prop && (mname.is_empty() || m.name != mname));
        cc.motions.push(Motion { name: mname, prop, from, to, start: now, dur, kind });
    }
}

fn ease(kind: i64, x: f64) -> f64 {
    match kind {
        1 => 1.0 - (1.0 - x) * (1.0 - x), // decelerate
        2 => x * x,                       // accelerate
        3 => x * x * (3.0 - 2.0 * x),
        _ => x,
    }
}

// ------------------------------------------------------------------ update

pub fn update(e: &mut Engine, dt: u64) {
    e.wake_yielded();
    if e.flip_blocked {
        if let Some(tr) = &e.transition {
            if e.now >= tr.start + tr.time {
                e.transition = None;
                e.flip_blocked = false;
            }
        } else {
            e.flip_blocked = false;
        }
    }
    let now = e.now;
    // Creation order, so timers created one after another fire in that order
    // (the map's own order changes from run to run).
    let mut names: Vec<(u64, String)> = e.compos.map.values().map(|c| (c.seq, c.name.clone())).collect();
    names.sort_unstable();
    let names: Vec<String> = names.into_iter().map(|(_, n)| n).collect();
    let mut fire: Vec<(String, u16, Vec<Value>)> = Vec::new();
    let mut sets: Vec<(String, u16, Value)> = Vec::new();
    for n in &names {
        let (kind, delay, paused, src, repeat, anipaused) = {
            let Some(c) = e.compos.get(n) else { continue };
            (c.kind, c.int(PR_DELAY), c.flag(PR_PAUSED), c.prop_str(PR_SOURCE), c.flag(PR_REPEAT), c.flag(PR_ANIPAUSED))
        };
        // Property motions.
        if let Some(c) = e.compos.get_mut(n) {
            let mut done = Vec::new();
            for (i, m) in c.motions.iter().enumerate() {
                let x = ((now.saturating_sub(m.start)) as f64 / m.dur as f64).min(1.0);
                let v = m.from + (m.to - m.from) * ease(m.kind, x);
                sets.push((n.clone(), m.prop, Value::Int(v.round() as i64)));
                if x >= 1.0 {
                    done.push(i);
                }
            }
            for i in done.into_iter().rev() {
                c.motions.remove(i);
            }
        }
        match kind {
            CompoKind::Timer => {
                if !paused && delay >= 0 {
                    let c = e.compos.get_mut(n).unwrap();
                    c.rt.timer_acc += dt;
                    let d = delay.max(1) as u64;
                    if c.rt.timer_acc >= d {
                        c.rt.timer_acc = if delay == 0 { 0 } else { c.rt.timer_acc % d };
                        fire.push((n.clone(), PR_ONNOTIFY, vec![]));
                    }
                }
            }
            CompoKind::Image | CompoKind::Button => {
                let frames = image_size(e, &src).map(|x| x.2).unwrap_or(1);
                let c = e.compos.get_mut(n).unwrap();
                if frames > 1 && !anipaused && !paused && c.rt.playing {
                    c.rt.anim_acc += dt;
                    let step = 100u64;
                    while c.rt.anim_acc >= step {
                        c.rt.anim_acc -= step;
                        c.rt.frame += 1;
                        if c.rt.frame >= frames {
                            if repeat {
                                c.rt.frame = 0;
                            } else {
                                c.rt.frame = frames - 1;
                                c.rt.playing = false;
                                if !c.rt.fired_end {
                                    c.rt.fired_end = true;
                                    fire.push((n.clone(), PR_ONPLAYEND, vec![]));
                                }
                                break;
                            }
                        }
                    }
                } else if frames <= 1 && c.rt.playing {
                    c.rt.playing = false;
                }
            }
            CompoKind::Cinema => {
                let src = e.compos.get(n).map(|c| c.prop_str(PR_SOURCE)).unwrap_or_default();
                if let Some(l) = cinema_lcm(e, &src) {
                    let c = e.compos.get_mut(n).unwrap();
                    if !c.rt.playing || paused {
                        continue;
                    }
                    let prev = c.rt.anim_acc;
                    let t = prev + dt;
                    c.rt.anim_acc = t;
                    let vol = c.int(PR_VOLUME).clamp(0, 1000) as f32 / 1000.0;
                    let first = !c.rt.started;
                    c.rt.started = true;
                    for (_, at, path, v) in l.sounds() {
                        if (at >= prev && at < t) || (first && at == 0) {
                            let path = crate::pak::norm(&crate::lcm::join(&src, path));
                            e.audio.push(AudioCmd::Play { ch: key(n), path, volume: v * vol, pan: 0.0, repeat: false, repeat_pos: 0 });
                        }
                    }
                    let c = e.compos.get_mut(n).unwrap();
                    if t >= l.length_ms() {
                        if repeat {
                            c.rt.anim_acc = 0;
                            c.rt.started = false;
                        } else {
                            c.rt.anim_acc = l.length_ms();
                            c.rt.playing = false;
                            if !c.rt.fired_end {
                                c.rt.fired_end = true;
                                fire.push((n.clone(), PR_ONPLAYEND, vec![]));
                            }
                        }
                    }
                    continue;
                }
                // A still image used as a cinema: done at once.
                let c = e.compos.get_mut(n).unwrap();
                if c.rt.playing && !paused {
                    c.rt.playing = false;
                    if !c.rt.fired_end {
                        c.rt.fired_end = true;
                        fire.push((n.clone(), PR_ONPLAYEND, vec![]));
                    }
                }
            }
            CompoKind::Sound | CompoKind::Movie => {
                let (pl, _, _) = e.host.sound_state(&key(n));
                let c = e.compos.get_mut(n).unwrap();
                if c.rt.started && !pl && c.rt.playing && now > c.rt.play_start + 50 {
                    c.rt.playing = false;
                    if !c.rt.fired_end {
                        c.rt.fired_end = true;
                        fire.push((n.clone(), PR_ONPLAYEND, vec![]));
                    }
                }
            }
            CompoKind::Message => {
                crate::text::update(e, n, dt, &mut fire);
            }
            CompoKind::PrevMenu => {
                let c = e.compos.get_mut(n).unwrap();
                if let Some(m) = c.menu.as_mut() {
                    if let Some((at, i)) = m.pending_end {
                        if now >= at {
                            m.pending_end = None;
                            let txt = m.items.get(i).map(|x| x.text.clone()).unwrap_or_default();
                            fire.push((n.clone(), PR_ONPLAYEND, vec![Value::string(txt), Value::Int(i as i64)]));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    for (n, p, v) in sets {
        set_prop(e, &n, p, v);
    }
    let mut scrap = Vec::new();
    for (n, p, params) in fire {
        e.fire(&n, p, params);
        if p == PR_ONPLAYEND {
            if let Some(c) = e.compos.get(&n) {
                if c.flag(PR_AUTOSCRAP) && c.kind != CompoKind::Message && c.kind != CompoKind::PrevMenu {
                    scrap.push(n.clone());
                }
            }
        }
    }
    for n in scrap {
        e.compos.delete(&n, &mut e.audio);
        e.dirty = true;
    }
}

/// Per-frame idle handlers (message boxes, menus).
pub fn fire_idle(e: &mut Engine) {
    let mut v: Vec<(u64, String)> = e
        .compos
        .map
        .values()
        .filter(|c| !c.prop_str(PR_ONIDLE).is_empty() && !c.flag(PR_PAUSED))
        .map(|c| (c.seq, c.name.clone()))
        .collect();
    v.sort();
    for (_, n) in v {
        e.fire(&n, PR_ONIDLE, vec![]);
    }
}

// ------------------------------------------------------------------- input

fn draw_order(e: &Engine) -> Vec<String> {
    // Depth-first: roots by (priority, seq); children after their parent.
    let mut kids: HashMap<String, Vec<(i64, u64, String)>> = HashMap::new();
    for c in e.compos.map.values() {
        let p = c.parent();
        let pk = if p.is_empty() || !e.compos.exists(&p) { String::new() } else { key(&p) };
        kids.entry(pk).or_default().push((c.int(PR_PRIORITY), c.seq, c.name.clone()));
    }
    for v in kids.values_mut() {
        v.sort();
    }
    let mut out = Vec::new();
    fn walk(k: &str, kids: &HashMap<String, Vec<(i64, u64, String)>>, out: &mut Vec<String>, depth: u32) {
        if depth > 32 {
            return;
        }
        if let Some(v) = kids.get(k) {
            for (_, _, n) in v {
                out.push(n.clone());
                walk(&key(n), kids, out, depth + 1);
            }
        }
    }
    walk("", &kids, &mut out, 0);
    out
}

fn hit(e: &Engine, n: &str, mx: f32, my: f32) -> bool {
    let Some(c) = e.compos.get(n) else { return false };
    if !c.kind.is_visual() {
        return false;
    }
    if matches!(c.kind, CompoKind::Menu | CompoKind::PrevMenu) && item_at(e, n, mx, my) >= 0 {
        return true;
    }
    let (x, y) = e.compos.abs_pos(n);
    let (w, h) = size_of(e, c);
    let (w, h) = if c.kind == CompoKind::Message && w == 0 { (e.game.width as i64, e.game.height as i64) } else { (w, h) };
    mx >= x && my >= y && mx < x + w as f32 && my < y + h as f32
}

fn item_at(e: &Engine, n: &str, mx: f32, my: f32) -> i32 {
    let Some(c) = e.compos.get(n) else { return -1 };
    let Some(m) = &c.menu else { return -1 };
    let (x, y) = e.compos.abs_pos(n);
    let yo = if c.kind == CompoKind::Menu { m.y_off() } else { 0 };
    for (i, it) in m.items.iter().enumerate() {
        if !it.visible || (c.kind == CompoKind::Menu && !m.row_visible(i)) {
            continue;
        }
        let ix = x + it.x as f32;
        let iy = y + (it.y - yo) as f32;
        if mx >= ix && my >= iy && mx < ix + it.w as f32 && my < iy + it.h as f32 {
            return i as i32;
        }
    }
    -1
}

/// Keyboard: typed text goes to the active edit box; key presses go to the
/// active component's ONKEYDOWN (edit boxes report keys via ONNOTIFY).
fn dispatch_keys(e: &mut Engine) {
    let active = e.active_compo.to_string();
    if active.is_empty() {
        return;
    }
    let Some(kind) = e.compos.get(&active).map(|c| c.kind) else { return };
    let keys: Vec<u32> = e.input.keys_pressed.iter().copied().collect();
    if kind == CompoKind::Edit {
        let ro = e.compos.get(&active).map(|c| c.flag(PR_READONLY)).unwrap_or(true);
        if !ro {
            let mut t = e.compos.get(&active).unwrap().prop_str(PR_TEXT);
            let typed = e.input.text.clone();
            t.push_str(&typed);
            if keys.contains(&8) {
                t.pop();
            }
            if !typed.is_empty() || keys.contains(&8) {
                e.compos.get_mut(&active).unwrap().props.insert(PR_TEXT, Value::string(t));
                e.dirty = true;
            }
        }
        for k in keys {
            if matches!(k, 13 | 27 | 9) {
                e.fire(&active, PR_ONNOTIFY, vec![Value::Int(k as i64)]);
            }
        }
    } else {
        for k in keys {
            e.fire(&active, PR_ONKEYDOWN, vec![Value::Int(k as i64)]);
        }
    }
}

pub fn dispatch_input(e: &mut Engine) {
    dispatch_keys(e);
    let mx = e.input.mouse_x as f32;
    let my = e.input.mouse_y as f32;
    let order = draw_order(e);
    // Topmost component under the mouse that takes mouse input.
    let mut target: Option<String> = None;
    for n in order.iter().rev() {
        if !e.compos.shown(n) || e.compos.ignore_mouse(n) {
            continue;
        }
        if hit(e, n, mx, my) {
            target = Some(n.clone());
            break;
        }
    }
    // Hover in/out.
    let names: Vec<String> = e.compos.map.values().filter(|c| c.rt.hover).map(|c| c.name.clone()).collect();
    for n in names {
        if Some(&n) != target.as_ref() {
            if let Some(c) = e.compos.get_mut(&n) {
                c.rt.hover = false;
                c.rt.pressed = false;
                if let Some(m) = c.menu.as_mut() {
                    m.hover = -1;
                }
            }
            e.fire(&n, PR_ONMOUSEOUT, vec![]);
        }
    }
    if e.input.l_pressed && std::env::var("LM_HIT").is_ok() {
        let msg = format!("[trace] press at ({mx},{my}) -> {target:?}");
        e.host.log(&msg);
        if target.is_none() {
            for n in order.iter().rev() {
                let c = e.compos.get(n).unwrap();
                let (x, y) = e.compos.abs_pos(n);
                let msg = format!("    {:?} {n} shown={} ign={} im={} pos=({x},{y}) size={:?} items={:?}", c.kind, e.compos.shown(n), e.compos.ignore_mouse(n), c.int(PR_IGNOREMOUSE), size_of(e, c), c.menu.as_ref().map(|m| m.items.iter().map(|i| (i.x, i.y, i.w, i.h, i.visible)).collect::<Vec<_>>()));
                e.host.log(&msg);
            }
        }
    }
    // Right click closes the newest menu that asks for it, wherever the mouse
    // is. A menu that ignores the mouse stays: the option menu does while a
    // submenu or slider box is open, and the right-click closes that instead.
    // The choice is made on button down, before the down handlers re-enable
    // the parent.
    if e.input.r_pressed {
        e.rclick_menu = e
            .compos
            .map
            .values()
            .filter(|c| c.kind == CompoKind::Menu && c.flag(PR_RCLICKSCRAP) && e.compos.shown(&c.name) && !e.compos.ignore_mouse(&c.name))
            .max_by_key(|c| c.seq)
            .map(|c| c.name.clone());
    }
    if e.input.r_released {
        let menu = e.rclick_menu.take().filter(|m| e.compos.exists(m));
        if std::env::var("LM_HIT").is_ok() {
            let all: Vec<String> = e.compos.map.values().filter(|c| c.kind == CompoKind::Menu).map(|c| format!("{} scrap={} shown={} cab={:?} vis={}", c.name, c.flag(PR_RCLICKSCRAP), e.compos.shown(&c.name), c.cabinet, c.int(PR_VISIBLE))).collect();
            let msg = format!("[trace] rclick target={target:?} menu={menu:?} all={all:?}");
            e.host.log(&msg);
        }
        if let Some(m) = menu {
            e.fire_sync(&m, PR_ONCLOSING, vec![]);
            let closed = e.compos.get(&m).map(|c| c.prop_str(PR_ONCLOSED)).unwrap_or_default();
            e.compos.delete(&m, &mut e.audio);
            if !closed.is_empty() {
                e.spawn(&closed, vec![], Rc::from(m.as_str()), None);
            }
            e.dirty = true;
            e.input.r_released = false;
            e.input.r_pressed = false;
        }
    }
    let Some(tn) = target else { return };
    // The right-click above may have closed the menu under the mouse.
    let Some((kind, was_hover)) = e.compos.get(&tn).map(|c| (c.kind, c.rt.hover)) else { return };
    if !was_hover {
        e.compos.get_mut(&tn).unwrap().rt.hover = true;
        e.fire(&tn, PR_ONMOUSEIN, vec![]);
        e.dirty = true;
    }
    if matches!(kind, CompoKind::Menu | CompoKind::PrevMenu) {
        let i = item_at(e, &tn, mx, my);
        let (old, txt) = {
            let c = e.compos.get(&tn).unwrap();
            let m = c.menu.as_ref().unwrap();
            (m.hover, m.items.get(i.max(0) as usize).map(|x| x.text.clone()).unwrap_or_default())
        };
        if i != old {
            e.compos.get_mut(&tn).unwrap().menu.as_mut().unwrap().hover = i;
            e.dirty = true;
            if i >= 0 {
                e.fire(&tn, PR_ONMAPIN, vec![Value::string(txt), Value::Int(i as i64)]);
            } else {
                e.fire(&tn, PR_ONMAPOUT, vec![]);
            }
        }
    }
    if e.input.l_pressed {
        if let Some(c) = e.compos.get_mut(&tn) {
            c.rt.pressed = true;
        }
        e.fire(&tn, PR_ONLBTNDOWN, vec![]);
        if matches!(kind, CompoKind::Slider | CompoKind::Scrollbar) {
            e.compos.get_mut(&tn).unwrap().rt.dragging = true;
        }
    }
    // Slider dragging.
    let dragging: Vec<String> = e.compos.map.values().filter(|c| c.rt.dragging).map(|c| c.name.clone()).collect();
    for n in dragging {
        if !e.input.l_down {
            e.compos.get_mut(&n).unwrap().rt.dragging = false;
            continue;
        }
        slider_set_from_mouse(e, &n, mx, my);
    }
    if e.input.l_released {
        let pressed = e.compos.get(&tn).map(|c| c.rt.pressed).unwrap_or(false);
        if let Some(c) = e.compos.get_mut(&tn) {
            c.rt.pressed = false;
        }
        e.fire(&tn, PR_ONLBTNUP, vec![]);
        match kind {
            CompoKind::Button if pressed => {
                let enabled = !e.compos.get(&tn).map(|c| c.flag(PR_PAUSED)).unwrap_or(false);
                if enabled {
                    let g = e.compos.get(&tn).map(|c| c.int(PR_GROUPINDEX)).unwrap_or(-1);
                    if g >= 0 {
                        let sel = e.compos.get(&tn).map(|c| c.flag(PR_SELECTED)).unwrap_or(false);
                        e.compos.get_mut(&tn).unwrap().props.insert(PR_SELECTED, Value::Bool(!sel));
                    }
                    e.fire(&tn, PR_ONNOTIFY, vec![]);
                    e.input.consumed = true;
                }
            }
            CompoKind::Menu | CompoKind::PrevMenu => {
                let i = item_at(e, &tn, mx, my);
                if i >= 0 {
                    select_item(e, &tn, i as usize);
                    e.input.consumed = true;
                }
            }
            _ => {}
        }
    }
    if e.input.r_pressed {
        e.fire(&tn, PR_ONRBTNDOWN, vec![]);
    }
    if e.input.r_released {
        e.fire(&tn, PR_ONRBTNUP, vec![]);
    }
    if e.input.wheel_up {
        e.fire(&tn, PR_ONWHEELUP, vec![]);
    }
    if e.input.wheel_down {
        e.fire(&tn, PR_ONWHEELDOWN, vec![]);
    }
}

pub fn select_item(e: &mut Engine, name: &str, i: usize) {
    let (kind, item) = {
        let Some(c) = e.compos.get(name) else { return };
        let Some(m) = &c.menu else { return };
        let Some(it) = m.items.get(i) else { return };
        (c.kind, it.clone())
    };
    if !item.enabled {
        return;
    }
    if kind == CompoKind::PrevMenu {
        if item.group < 0 {
            let c = e.compos.get_mut(name).unwrap();
            let it = &mut c.menu.as_mut().unwrap().items[i];
            it.selected = !it.selected;
        }
        e.fire(name, PR_ONSELECT, vec![Value::string(item.text.clone()), Value::Int(i as i64)]);
        let now = e.now;
        if let Some(m) = e.compos.get_mut(name).and_then(|c| c.menu.as_mut()) {
            m.pending_end = Some((now + 120, i));
        }
        e.dirty = true;
        return;
    }
    e.fire(name, PR_ONSELECT, vec![Value::string(item.text.clone()), Value::Int(i as i64)]);
    // Only AUTOSCRAP menus (story choices) close on a pick. The others stay
    // open: the option menu keeps showing behind its submenus, and the save
    // menu rewrites its own entry after saving.
    if !e.compos.get(name).map(|c| c.flag(PR_AUTOSCRAP)).unwrap_or(false) {
        e.dirty = true;
        return;
    }
    e.fire_sync(name, PR_ONCLOSING, vec![]);
    let closed = e.compos.get(name).map(|c| c.prop_str(PR_ONCLOSED)).unwrap_or_default();
    e.compos.delete(name, &mut e.audio);
    if !closed.is_empty() {
        e.spawn(&closed, vec![], Rc::from(name), None);
    }
    e.dirty = true;
}

fn slider_set_from_mouse(e: &mut Engine, n: &str, mx: f32, my: f32) {
    let Some(c) = e.compos.get(n) else { return };
    let (x, y) = e.compos.abs_pos(n);
    let (w, h) = size_of(e, c);
    let vert = c.int(PR_ORIENTATION) != 0;
    let (tw, th) = image_size(e, &c.prop_str(PR_THUMBSOURCE)).map(|(a, b, _)| (a as f32, b as f32)).unwrap_or((0.0, 0.0));
    let min = c.int(PR_MIN);
    let max = c.int(PR_MAX);
    let frac = if vert {
        ((my - y - th / 2.0) / (h as f32 - th).max(1.0)).clamp(0.0, 1.0)
    } else {
        ((mx - x - tw / 2.0) / (w as f32 - tw).max(1.0)).clamp(0.0, 1.0)
    };
    let v = min + ((max - min) as f32 * frac).round() as i64;
    if v != c.int(PR_VALUE) {
        e.compos.get_mut(n).unwrap().props.insert(PR_VALUE, Value::Int(v));
        e.dirty = true;
        e.fire(n, PR_ONNOTIFY, vec![Value::Int(v)]);
    }
}

pub fn clear_all(e: &mut Engine) {
    let names: Vec<String> = e.compos.map.values().map(|c| c.name.clone()).collect();
    for n in names {
        e.compos.delete(&n, &mut e.audio);
    }
    e.cabinets.clear();
    e.transition = None;
    e.dirty = true;
}

// ------------------------------------------------------------- display list

fn tcolor(c: i64) -> u32 {
    // Delphi TColor 0x00BBGGRR -> 0xRRGGBB
    let c = c as u32;
    ((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF)
}

/// Menu frame from the nine BORDERSOURCE images.
fn nine_slice(e: &Engine, out: &mut Vec<DrawItem>, base: &DrawItem, c: &Compo, x: f32, y: f32, w: f32, h: f32) {
    let src = |p: u16| c.prop_str(p);
    let sz = |p: u16| image_size(e, &src(p)).map(|(w, h, _)| (w as f32, h as f32));
    let (tlw, tlh) = sz(PR_BORDERSOURCETL).unwrap_or((0.0, 0.0));
    let (brw, brh) = sz(PR_BORDERSOURCEBR).unwrap_or((0.0, 0.0));
    if tlw == 0.0 && sz(PR_BORDERSOURCECC).is_none() {
        return;
    }
    let mut put = |p: u16, dx: f32, dy: f32, dw: f32, dh: f32| {
        if dw <= 0.0 || dh <= 0.0 {
            return;
        }
        let Some(k) = image_key(e, &src(p)) else { return };
        let mut d = base.clone();
        d.kind = DrawKind::Image { path: Rc::from(k.as_str()), frame: 0 };
        d.x = dx;
        d.y = dy;
        d.w = dw;
        d.h = dh;
        d.src = None;
        out.push(d);
    };
    let (iw, ih) = (w - tlw - brw, h - tlh - brh);
    put(PR_BORDERSOURCECC, x + tlw, y + tlh, iw, ih);
    put(PR_BORDERSOURCETC, x + tlw, y, iw, tlh);
    put(PR_BORDERSOURCEBC, x + tlw, y + h - brh, iw, brh);
    put(PR_BORDERSOURCECL, x, y + tlh, tlw, ih);
    put(PR_BORDERSOURCECR, x + w - brw, y + tlh, brw, ih);
    put(PR_BORDERSOURCETL, x, y, tlw, tlh);
    put(PR_BORDERSOURCETR, x + w - brw, y, brw, tlh);
    put(PR_BORDERSOURCEBL, x, y + h - brh, tlw, brh);
    put(PR_BORDERSOURCEBR, x + w - brw, y + h - brh, brw, brh);
}

pub fn display_list(e: &mut Engine) -> Vec<DrawItem> {
    let order = draw_order(e);
    let mut out = Vec::new();
    for n in order {
        if !e.compos.shown(&n) {
            continue;
        }
        let c = e.compos.get(&n).unwrap().clone();
        if !c.kind.is_visual() {
            continue;
        }
        let (x, y) = e.compos.abs_pos(&n);
        let alpha = effective_alpha(e, &n);
        if alpha <= 0.0 {
            continue;
        }
        let (w, h) = size_of(e, &c);
        let zx = c.int(PR_ZOOMX) as f32 / 256.0;
        let zy = c.int(PR_ZOOMY) as f32 / 256.0;
        let cinema = if c.kind == CompoKind::Cinema { cinema_lcm(e, &c.prop_str(PR_SOURCE)) } else { None };
        let base = DrawItem {
            kind: DrawKind::Rect { color: 0 },
            x,
            y,
            w: w as f32,
            h: h as f32,
            src: None,
            alpha,
            angle: c.int(PR_ANGLE) as f32,
            flip_h: c.flag(PR_FLIPH),
            flip_v: c.flag(PR_FLIPV),
            brightness: c.int(PR_BRIGHTNESS) as i32,
            clip: None,
        };
        let img = |path: &str, frame: u32, x: f32, y: f32, ww: f32, hh: f32| -> Option<DrawItem> {
            let k = image_key(e, path)?;
            let (iw, ih, frames) = e.game.images[&k];
            let mut d = base.clone();
            d.kind = DrawKind::Image { path: Rc::from(k.as_str()), frame: frame.min(frames.saturating_sub(1)) };
            d.x = x;
            d.y = y;
            let sw = if ww > 0.0 { ww.min(iw as f32) } else { iw as f32 };
            let sh = if hh > 0.0 { hh.min(ih as f32) } else { ih as f32 };
            d.src = Some((0.0, 0.0, sw, sh));
            d.w = sw * zx;
            d.h = sh * zy;
            Some(d)
        };
        match c.kind {
            CompoKind::Box => {
                let col = c.int(PR_COLOR);
                let src = c.prop_str(PR_SOURCE);
                if col >= 0 {
                    let mut d = base.clone();
                    d.kind = DrawKind::Rect { color: tcolor(col) };
                    out.push(d);
                } else if let Some(d) = img(&src, 0, x, y, w as f32, h as f32) {
                    out.push(d);
                }
                let bw = c.int(PR_BORDERWIDTH);
                if bw > 0 {
                    let bc = tcolor(c.int(PR_BORDERCOLOR));
                    for (bx, by, bwid, bh) in [
                        (x, y, w as f32, bw as f32),
                        (x, y + h as f32 - bw as f32, w as f32, bw as f32),
                        (x, y, bw as f32, h as f32),
                        (x + w as f32 - bw as f32, y, bw as f32, h as f32),
                    ] {
                        let mut d = base.clone();
                        d.kind = DrawKind::Rect { color: bc };
                        d.x = bx;
                        d.y = by;
                        d.w = bwid;
                        d.h = bh;
                        out.push(d);
                    }
                }
            }
            CompoKind::Cinema if cinema.is_some() => {
                let l = cinema.as_ref().unwrap();
                let src = c.prop_str(PR_SOURCE);
                for shot in l.frame(c.rt.anim_acc) {
                    match shot {
                        crate::lcm::Shot::Image { path, x: sx, y: sy, sx: kx, sy: ky, alpha: a } => {
                            let full = crate::lcm::join(&src, &path);
                            if let Some(mut d) = img(&full, 0, x + sx * zx, y + sy * zy, 0.0, 0.0) {
                                d.w *= kx;
                                d.h *= ky;
                                d.alpha *= a;
                                out.push(d);
                            }
                        }
                        crate::lcm::Shot::Rect { x: rx, y: ry, w: rw, h: rh, alpha: a } => {
                            let mut d = base.clone();
                            d.kind = DrawKind::Rect { color: 0 };
                            d.x = x + rx * zx;
                            d.y = y + ry * zy;
                            d.w = rw * zx;
                            d.h = rh * zy;
                            d.alpha *= a;
                            out.push(d);
                        }
                    }
                }
            }
            CompoKind::Image | CompoKind::Cinema => {
                let ww = c.props.get(&PR_WIDTH).map(|v| v.to_float() as f32).unwrap_or(0.0);
                let hh = c.props.get(&PR_HEIGHT).map(|v| v.to_float() as f32).unwrap_or(0.0);
                if let Some(d) = img(&c.prop_str(PR_SOURCE), c.rt.frame, x, y, ww, hh) {
                    out.push(d);
                }
            }
            CompoKind::Tile => {
                if let Some(k) = image_key(e, &c.prop_str(PR_SOURCE)) {
                    let mut d = base.clone();
                    d.kind = DrawKind::Tile { path: Rc::from(k.as_str()), scroll_x: c.int(PR_SCROLLX) as i32, scroll_y: c.int(PR_SCROLLY) as i32 };
                    out.push(d);
                }
            }
            CompoKind::Button => {
                let src = if c.rt.pressed && !c.prop_str(PR_PRESSEDSOURCE).is_empty() {
                    c.prop_str(PR_PRESSEDSOURCE)
                } else if c.flag(PR_SELECTED) && !c.prop_str(PR_PRESSEDSOURCE).is_empty() {
                    c.prop_str(PR_PRESSEDSOURCE)
                } else if c.rt.hover && !c.prop_str(PR_HOVERSOURCE).is_empty() {
                    c.prop_str(PR_HOVERSOURCE)
                } else {
                    c.prop_str(PR_SOURCE)
                };
                if let Some(d) = img(&src, c.rt.frame, x, y, 0.0, 0.0) {
                    out.push(d);
                }
                let txt = c.prop_str(PR_TEXT);
                if !txt.is_empty() {
                    // Button captions are centred both ways.
                    let size = c.int(PR_FONTHEIGHT).max(6) as f32;
                    let mut cc = c.clone();
                    cc.props.insert(PR_HALIGN, Value::Int(3));
                    text_line(e, &mut out, &base, &cc, &txt, x, y + (h as f32 - size) / 2.0, w as f32, h as f32, false);
                }
            }
            CompoKind::Slider | CompoKind::Scrollbar => {
                if let Some(d) = img(&c.prop_str(PR_SOURCE), 0, x, y, 0.0, 0.0) {
                    out.push(d);
                }
                let thumb = c.prop_str(PR_THUMBSOURCE);
                if let Some((tw, th, _)) = image_size(e, &thumb) {
                    let min = c.int(PR_MIN);
                    let max = c.int(PR_MAX).max(min + 1);
                    let f = (c.int(PR_VALUE) - min) as f32 / (max - min) as f32;
                    let vert = c.int(PR_ORIENTATION) != 0;
                    let (tx, ty) = if vert {
                        (x + (w as f32 - tw as f32) / 2.0, y + f * (h - th as i64) as f32)
                    } else {
                        (x + f * (w - tw as i64) as f32, y + (h as f32 - th as f32) / 2.0)
                    };
                    if let Some(d) = img(&thumb, 0, tx, ty, 0.0, 0.0) {
                        out.push(d);
                    }
                }
            }
            CompoKind::Caption | CompoKind::CGCaption => {
                let txt = c.prop_str(PR_TEXT);
                text_line(e, &mut out, &base, &c, &txt, x, y, 0.0, 0.0, false);
            }
            CompoKind::Edit => {
                let col = c.int(PR_COLOR);
                if col >= 0 {
                    let mut d = base.clone();
                    d.kind = DrawKind::Rect { color: tcolor(col) };
                    out.push(d);
                }
                let txt = c.prop_str(PR_TEXT);
                let size = c.int(PR_FONTHEIGHT).max(6) as f32;
                let ty = if h > 0 { y + ((h as f32 - size) / 2.0).max(0.0) } else { y + 2.0 };
                text_line(e, &mut out, &base, &c, &txt, x + 2.0, ty, 0.0, 0.0, false);
            }
            CompoKind::Menu => {
                let col = c.int(PR_COLOR);
                if col >= 0 {
                    let mut d = base.clone();
                    d.kind = DrawKind::Rect { color: tcolor(col) };
                    d.alpha = alpha;
                    out.push(d);
                }
                nine_slice(e, &mut out, &base, &c, x, y, w as f32, h as f32);
                if let Some(m) = &c.menu {
                    let hc = c.int(PR_HOVERCOLOR);
                    let yo = m.y_off() as f32;
                    // Scroll bar when not every row fits.
                    if m.rows > 0 {
                        let n = m.items.len() as f32;
                        let top = m.items.first().map(|i| i.y).unwrap_or(0) as f32;
                        let track = (m.rows * m.row_h) as f32;
                        let mut d = base.clone();
                        d.kind = DrawKind::Rect { color: 0x808080 };
                        d.x = x + w as f32 - m.pad.0 as f32 - 8.0;
                        d.y = y + top + track * m.scroll as f32 / n;
                        d.w = 4.0;
                        d.h = track * m.rows as f32 / n;
                        d.alpha = alpha * 0.8;
                        out.push(d);
                    }
                    for (i, it) in m.items.iter().enumerate() {
                        if !it.visible || !m.row_visible(i) {
                            continue;
                        }
                        let mut it = it.clone();
                        it.y -= yo as i32;
                        let it = &it;
                        let hov = m.hover == i as i32;
                        if hov && hc >= 0 {
                            let mut d = base.clone();
                            d.kind = DrawKind::Rect { color: tcolor(hc) };
                            d.x = x + it.x as f32;
                            d.y = y + it.y as f32;
                            d.w = it.w as f32;
                            d.h = it.h as f32;
                            out.push(d);
                        }
                        let size = c.int(PR_FONTHEIGHT) as f32;
                        let mut cc = c.clone();
                        if !it.enabled {
                            cc.props.insert(PR_FONTCOLOR, Value::Int(0x808080));
                        }
                        // CHECKSOURCE holds two states side by side (normal,
                        // hover). Every row keeps a column of that width for it.
                        let chk = c.prop_str(PR_CHECKSOURCE);
                        let chk_size = if chk.is_empty() { None } else { image_size(e, &chk) };
                        // A source that names a missing image (the load menu's
                        // セーブ画面2\新着.gal ships in none of the games) shows
                        // no mark at all.
                        let col = match chk_size {
                            Some((cw, _, _)) => (cw / 2) as f32,
                            None if it.checked && chk.is_empty() => size,
                            None => 0.0,
                        };
                        let tx = x + it.x as f32 + col;
                        let halign = c.int(PR_HALIGN);
                        let tw: f32 = it.text.chars().map(|ch| e.host.measure(size as i32, ch).0 as f32).sum();
                        let tx = match halign {
                            3 => x + it.x as f32 + (it.w as f32 - tw) / 2.0,
                            2 => x + it.x as f32 + it.w as f32 - tw,
                            _ => tx,
                        };
                        if it.checked {
                            match chk_size {
                                Some((cw, ch, _)) => {
                                    let half = (cw / 2) as f32;
                                    let mut d = base.clone();
                                    d.kind = DrawKind::Image { path: Rc::from(image_key(e, &chk).unwrap_or_default().as_str()), frame: 0 };
                                    d.x = x + it.x as f32;
                                    d.y = y + it.y as f32 + (it.h as f32 - ch as f32) / 2.0;
                                    d.w = half;
                                    d.h = ch as f32;
                                    d.src = Some((if hov { half } else { 0.0 }, 0.0, half, ch as f32));
                                    out.push(d);
                                }
                                None if chk.is_empty() => text_line(e, &mut out, &base, &cc, "✓", x + it.x as f32, y + it.y as f32, 0.0, 0.0, hov),
                                None => {}
                            }
                        }
                        text_line(e, &mut out, &base, &cc, &it.text, tx, y + it.y as f32, 0.0, 0.0, hov);
                    }
                }
            }
            CompoKind::PrevMenu => {
                if let Some(m) = &c.menu {
                    if let Some(d) = img(&m.bg, 0, x, y, 0.0, 0.0) {
                        out.push(d);
                    }
                    for (i, it) in m.items.iter().enumerate() {
                        if !it.visible {
                            continue;
                        }
                        let hov = m.hover == i as i32;
                        let path = if !it.enabled {
                            &it.img_dis
                        } else if it.selected {
                            if hov && !it.img_sel_in.is_empty() {
                                &it.img_sel_in
                            } else if !it.img_sel.is_empty() {
                                &it.img_sel
                            } else {
                                &it.img_down
                            }
                        } else if hov && c.rt.pressed && !it.img_down.is_empty() {
                            &it.img_down
                        } else if hov && !it.img_in.is_empty() {
                            &it.img_in
                        } else {
                            &it.img
                        };
                        let path = if path.is_empty() { &it.img } else { path };
                        if let Some(d) = img(path, 0, x + it.x as f32, y + it.y as f32, 0.0, 0.0) {
                            out.push(d);
                        }
                    }
                }
            }
            CompoKind::Message => {
                crate::text::draw(e, &n, &base, x, y, &mut out);
            }
            _ => {}
        }
    }
    out
}

fn effective_alpha(e: &Engine, n: &str) -> f32 {
    let mut a = 1.0f32;
    let mut cur = e.compos.get(n);
    let mut guard = 0;
    while let Some(c) = cur {
        a *= c.int(PR_ALPHA).clamp(0, 255) as f32 / 255.0;
        let p = c.parent();
        guard += 1;
        if p.is_empty() || guard > 32 {
            break;
        }
        cur = e.compos.get(&p);
    }
    a
}

#[allow(clippy::too_many_arguments)]
pub fn text_line(e: &mut Engine, out: &mut Vec<DrawItem>, base: &DrawItem, c: &Compo, txt: &str, x: f32, y: f32, w: f32, _h: f32, hover: bool) {
    let size = c.int(PR_FONTHEIGHT).max(6) as i32;
    let color = tcolor(if hover { c.int(PR_FONTHOVERCOLOR) } else { c.int(PR_FONTCOLOR) });
    let border = if c.int(PR_FONTBORDER) > 0 { Some(tcolor(c.int(PR_FONTBORDERCOLOR))) } else { None };
    let shadow = if c.int(PR_FONTSHADOW) > 0 { Some(tcolor(c.int(PR_FONTSHADOWCOLOR))) } else { None };
    let lines: Vec<&str> = txt.split("\r\n").collect();
    let mut cy = y;
    for line in lines {
        let lw: f32 = line.chars().map(|ch| e.host.measure(size, ch).0 as f32).sum();
        let mut cx = match c.int(PR_HALIGN) {
            3 if w > 0.0 => x + (w - lw) / 2.0,
            2 if w > 0.0 => x + w - lw,
            _ => x,
        };
        for ch in line.chars() {
            let (aw, _) = e.host.measure(size, ch);
            let mut d = base.clone();
            d.kind = DrawKind::Glyph { ch, size, color, border, shadow };
            d.x = cx;
            d.y = cy;
            d.w = aw as f32;
            d.h = size as f32;
            d.src = None;
            out.push(d);
            cx += aw as f32;
        }
        cy += (size + c.int(PR_LINESPACE) as i32) as f32;
    }
}
