// SPDX-License-Identifier: GPL-3.0-or-later
//! Frontend for LiveMaker packs: lmcore runs the game, this feeds it input,
//! plays its sounds and draws its display list.

use crate::Game;
use lmcore::compo::CompoKind;
use lmcore::engine::{AudioCmd, DrawItem, DrawKind};
use lmcore::Engine;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use vnhost::glyph::Glyphs;
use vnhost::image::{decode_png, encode_png, png_size, Image, Images};
use vnhost::render::{Blend, IRect, Quad, Renderer, Tex};
use vnhost::{audio, log, Button, Flow, Host, Input, Keycode, Player, Setup, View, ANDROID};
use vnpak::Pak;

struct Font {
    font: fontdue::Font,
    metrics: RefCell<HashMap<(char, i32), (i32, i32)>>,
}

impl Font {
    fn measure(&self, size: i32, ch: char) -> (i32, i32) {
        if let Some(m) = self.metrics.borrow().get(&(ch, size)) {
            return *m;
        }
        let m = self.font.metrics(ch, size as f32);
        let r = (m.advance_width.round() as i32, size);
        self.metrics.borrow_mut().insert((ch, size), r);
        r
    }
}

/// What lmcore asks of the machine it runs on.
struct Machine {
    pak: Rc<RefCell<Pak>>,
    font: Rc<Font>,
    mixer: audio::Shared,
    save_dir: PathBuf,
}

impl lmcore::Host for Machine {
    fn save_images(&mut self) -> Vec<(String, i32, i32)> {
        let Ok(rd) = std::fs::read_dir(&self.save_dir) else { return Vec::new() };
        rd.flatten()
            .filter_map(|ent| {
                let name = ent.file_name().into_string().ok()?;
                let stem = name.strip_prefix("thumb_")?.strip_suffix(".png")?.to_string();
                let (w, h) = png_size(&ent.path())?;
                Some((format!("save:{stem}"), w as i32, h as i32))
            })
            .collect()
    }
    fn measure(&mut self, size: i32, ch: char) -> (i32, i32) {
        self.font.measure(size, ch)
    }
    fn sound_state(&self, name: &str) -> (bool, i64, i64) {
        audio::state(&self.mixer, name)
    }
    fn read(&mut self, name: &str) -> Option<Vec<u8>> {
        self.pak.borrow_mut().read(name)
    }
    fn exists(&mut self, name: &str) -> bool {
        self.pak.borrow().contains(name)
    }
    fn save_write(&mut self, slot: &str, data: &[u8]) {
        vnhost::write_file(&self.save_dir.join(format!("{slot}.json")), data);
    }
    fn save_read(&mut self, slot: &str) -> Option<Vec<u8>> {
        std::fs::read(self.save_dir.join(format!("{slot}.json"))).ok()
    }
    fn log(&mut self, msg: &str) {
        log(msg);
    }
    fn utc_offset(&self) -> i64 {
        vnhost::utc_offset()
    }
}

/// Windows virtual-key code for an SDL key (what LiveMaker scripts test).
fn vk(k: Keycode) -> Option<u32> {
    Some(match k {
        Keycode::Backspace => 8,
        Keycode::Tab => 9,
        Keycode::Return | Keycode::KpEnter => 13,
        Keycode::LShift | Keycode::RShift => 16,
        Keycode::LCtrl | Keycode::RCtrl => 17,
        Keycode::LAlt | Keycode::RAlt => 18,
        Keycode::Escape | Keycode::AcBack => 27,
        Keycode::Space => 32,
        Keycode::PageUp => 33,
        Keycode::PageDown => 34,
        Keycode::End => 35,
        Keycode::Home => 36,
        Keycode::Left => 37,
        Keycode::Up => 38,
        Keycode::Right => 39,
        Keycode::Down => 40,
        Keycode::Delete => 46,
        k => {
            let c = k.into_i32();
            if (b'a' as i32..=b'z' as i32).contains(&c) {
                (c - 32) as u32
            } else if (b'0' as i32..=b'9' as i32).contains(&c) {
                c as u32
            } else if (Keycode::F1.into_i32()..=Keycode::F12.into_i32()).contains(&c) {
                112 + (c - Keycode::F1.into_i32()) as u32
            } else {
                return None;
            }
        }
    })
}

/// File in the save folder that holds a `save:` image.
fn save_image_file(dir: &std::path::Path, key: &str) -> PathBuf {
    let name: String = key.trim_start_matches("save:").chars().map(|c| if c == '/' || c == '\\' || c == ':' { '_' } else { c }).collect();
    dir.join(format!("thumb_{name}.png"))
}

struct Gfx {
    pak: Rc<RefCell<Pak>>,
    font: Rc<Font>,
    save_dir: PathBuf,
    images: Images,
    glyphs: Glyphs,
}

impl Gfx {
    fn image(&mut self, r: &mut dyn Renderer, path: &str, frame: u32) -> Option<Image> {
        let made = path.starts_with("mem:") || path.starts_with("save:");
        let key = if made { path.to_string() } else { format!("img/{path}#{frame}.png") };
        self.images.get(r, &key, || {
            let data = if key.starts_with("save:") {
                std::fs::read(save_image_file(&self.save_dir, &key)).ok()?
            } else {
                self.pak.borrow_mut().read(&key)?
            };
            decode_png(&data)
        })
    }
}

fn rgb(c: u32) -> [u8; 3] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

fn draw(r: &mut dyn Renderer, gfx: &mut Gfx, list: &[DrawItem]) {
    for d in list {
        let a = (d.alpha.clamp(0.0, 1.0) * 255.0) as u8;
        let dst = IRect::new(d.x.round() as i32, d.y.round() as i32, d.w.max(1.0) as i32, d.h.max(1.0) as i32);
        match &d.kind {
            DrawKind::Rect { color } => {
                let [red, green, blue] = rgb(*color);
                r.draw(&Quad::fill(dst, [red, green, blue, a]));
            }
            DrawKind::Image { path, frame } => {
                let Some(img) = gfx.image(r, path, *frame) else { continue };
                let v = (255 + d.brightness.clamp(-255, 0)) as u8;
                let src = d.src.map(|(x, y, w, h)| IRect::new(x as i32, y as i32, (w as i32).min(img.w as i32).max(1), (h as i32).min(img.h as i32).max(1)));
                let q = Quad { angle: d.angle, flip_h: d.flip_h, flip_v: d.flip_v, ..Quad::new(img.tex, dst).src(src).color([v, v, v, a]) };
                r.draw(&q);
                if d.brightness > 0 {
                    let glow = ((d.brightness.min(255) as f32) * d.alpha) as u8;
                    r.draw(&Quad { blend: Blend::Add, ..Quad::new(img.tex, dst).src(src).alpha(glow) });
                }
            }
            DrawKind::Tile { path, scroll_x, scroll_y } => {
                let Some(img) = gfx.image(r, path, 0) else { continue };
                let (tw, th) = (img.w as i32, img.h as i32);
                let (x0, y0, w, h) = (d.x as i32, d.y as i32, d.w as i32, d.h as i32);
                r.clip(Some(IRect::new(x0, y0, w.max(1), h.max(1))));
                let sx = scroll_x.rem_euclid(tw.max(1));
                let sy = scroll_y.rem_euclid(th.max(1));
                let mut y = y0 - sy;
                while y < y0 + h {
                    let mut x = x0 - sx;
                    while x < x0 + w {
                        r.draw(&Quad::new(img.tex, IRect::new(x, y, tw, th)).alpha(a));
                        x += tw.max(1);
                    }
                    y += th.max(1);
                }
                r.clip(None);
            }
            DrawKind::Glyph { ch, size, color, border, shadow } => {
                // LiveMaker layouts assume MS Gothic-like metrics (baseline ~0.88 em).
                let ascent = *size as f32 * 0.88;
                let Some(g) = gfx.glyphs.get(r, &gfx.font.font, (0, *ch, *size as u32, false), |a| a) else { continue };
                let Some(tex) = g.tex else { continue };
                let x = (d.x + g.xmin as f32).round() as i32;
                let y = (d.y + ascent - (g.h + g.ymin) as f32).round() as i32;
                let mut stamp = |ox: i32, oy: i32, c: u32| {
                    let [red, green, blue] = rgb(c);
                    r.draw(&Quad::new(tex, IRect::new(x + ox, y + oy, g.w, g.h)).color([red, green, blue, a]));
                };
                if let Some(c) = shadow {
                    stamp(2, 2, *c);
                }
                if let Some(c) = border {
                    for (ox, oy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, 1), (-1, 1), (1, -1)] {
                        stamp(ox, oy, *c);
                    }
                }
                stamp(0, 0, *color);
            }
        }
    }
}

/// Input and screenshots at set times, for automated checks.
struct Script {
    /// LM_SCRIPT="ms:click:x:y,ms:type:text,ms:key:vk,ms:jump:page:pc"
    steps: Vec<(u64, Vec<String>)>,
    end: u64,
    /// LM_AUTOCLICK=ms: click every so often.
    autoclick: Option<u64>,
    next_click: u64,
    exit_at: Option<u64>,
    shots: Vec<u64>,
    shot_dir: String,
    start: u64,
    press: bool,
    release: bool,
}

impl Script {
    fn new(start: u64) -> Script {
        let var = |k: &str| std::env::var(k).ok();
        let ms = |k: &str| var(k).and_then(|v| v.parse::<u64>().ok());
        let steps: Vec<(u64, Vec<String>)> = var("LM_SCRIPT")
            .map(|v| {
                v.split(',')
                    .filter_map(|it| {
                        let p: Vec<String> = it.split(':').map(|s| s.to_string()).collect();
                        Some((p.first()?.parse().ok()?, p[1..].to_vec()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Script {
            end: steps.last().map_or(0, |x| x.0),
            steps,
            autoclick: ms("LM_AUTOCLICK"),
            next_click: ms("LM_AUTOCLICK").unwrap_or(0),
            exit_at: ms("LM_EXIT_AT"),
            shots: var("LM_SHOT_AT").map(|v| v.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_default(),
            shot_dir: var("LM_SHOT_DIR").unwrap_or_else(|| ".".into()),
            start,
            press: false,
            release: false,
        }
    }

    /// Apply what is due; false once the run is over.
    fn step(&mut self, e: &mut Engine, now: u64, (gw, gh): (u32, u32)) -> bool {
        let elapsed = now - self.start;
        if self.release {
            self.release = false;
            e.input.l_down = false;
            e.input.l_released = true;
        }
        if self.press {
            self.press = false;
            e.input.l_pressed = true;
            e.input.l_down = true;
            self.release = true;
        }
        while self.steps.first().is_some_and(|s| s.0 <= elapsed) {
            let (_, args) = self.steps.remove(0);
            match args.first().map(|s| s.as_str()) {
                Some("click") if args.len() >= 3 => {
                    e.input.mouse_x = args[1].parse().unwrap_or(0);
                    e.input.mouse_y = args[2].parse().unwrap_or(0);
                    self.press = true;
                }
                Some("rclick") => {
                    e.input.r_pressed = true;
                    e.input.r_released = true;
                }
                Some("type") if args.len() >= 2 => e.input.text.push_str(&args[1]),
                // "jump:page:pc" moves the main thread inside `page` (debugging).
                Some("jump") if args.len() >= 3 => {
                    let pc: usize = args[2].parse().unwrap_or(0);
                    if let Some(th) = e.threads.iter_mut().find(|t| t.main) {
                        if let Some(i) = th.frames.iter().rposition(|f| &*f.script.name == args[1].as_str()) {
                            th.frames.truncate(i + 1);
                            th.frames[i].pc = pc;
                            th.block = lmcore::engine::Block::Run;
                            log(&format!("[jump] {} {pc}", args[1]));
                            // Text queued before the jump would play first.
                            for c in e.compos.map.values_mut() {
                                if let Some(tb) = c.text.as_mut() {
                                    tb.queue.clear();
                                    tb.at_page_break = false;
                                    tb.playing = false;
                                    let n = tb.base + tb.pages.len();
                                    tb.pages = vec![Default::default()];
                                    tb.base = n.saturating_sub(1);
                                    tb.index = 0;
                                }
                            }
                        }
                    }
                }
                Some("wheelup") => e.input.wheel_up = true,
                Some("wheeldown") => e.input.wheel_down = true,
                Some("key") if args.len() >= 2 => {
                    if let Ok(k) = args[1].parse() {
                        e.input.keys_pressed.insert(k);
                    }
                }
                _ => {}
            }
        }
        if let Some(ac) = self.autoclick {
            if elapsed >= self.next_click && elapsed > self.end + ac && !self.press && !self.release {
                self.next_click = elapsed + ac;
                e.input.mouse_x = gw as i32 / 2;
                e.input.mouse_y = gh as i32 * 3 / 4;
                self.press = true;
            }
        }
        self.exit_at.is_none_or(|t| elapsed < t)
    }

    /// Save the window's picture if one is due.
    fn shoot(&mut self, h: &mut Host, e: &Engine, list: &[DrawItem]) {
        let elapsed = h.now() - self.start;
        let Some(&t) = self.shots.first().filter(|t| elapsed >= **t) else { return };
        self.shots.remove(0);
        log(&format!("[shot] {t} now={} transition={:?} items={} active={:?} hist={}", e.now, e.transition.as_ref().map(|x| (x.start, x.time)), list.len(), e.active_compo, e.history.len()));
        if std::env::var("LM_HIT").is_ok() {
            use lmcore::props::{PR_LEFT, PR_SOURCE, PR_TOP};
            for c in e.compos.map.values() {
                log(&format!("   {:?} {} shown={} cab={:?} pos=({},{}) t={} playing={} src={}", c.kind, c.name, e.compos.shown(&c.name), c.cabinet, c.int(PR_LEFT), c.int(PR_TOP), c.rt.anim_acc, c.rt.playing, c.prop_str(PR_SOURCE)));
            }
            for d in list.iter().take(12) {
                log(&format!("   draw {:?} at ({},{}) {}x{} a={}", d.kind, d.x, d.y, d.w, d.h, d.alpha));
            }
        }
        if let Some(png) = h.screenshot() {
            let _ = std::fs::write(format!("{}/shot_{t}.png", self.shot_dir), png);
        }
    }
}

struct LiveMaker {
    e: Engine,
    gfx: Gfx,
    size: (u32, u32),
    /// The game's picture, and the one a transition starts from.
    scene: Tex,
    prev: Tex,
    /// Start time of the transition `prev` was kept for.
    transition: Option<u64>,
    last: u64,
    last_save: u64,
    frames: u64,
    text_on: bool,
    touch: Option<(u64, f32, f32)>,
    muted: bool,
    script: Script,
}

pub fn run(sdl: &sdl2::Sdl, mut game: Game) -> Result<(), String> {
    let font_data = game.pak.read("font.ttf").ok_or("pack has no font.ttf")?;
    let font = Rc::new(Font {
        font: fontdue::Font::from_bytes(font_data, fontdue::FontSettings::default()).map_err(|e| e.to_string())?,
        metrics: RefCell::new(HashMap::new()),
    });
    let title = game.info["title"].as_str().unwrap_or("LiveMaker").to_string();
    let (gw, gh) = (game.info["width"].as_u64().unwrap_or(800) as u32, game.info["height"].as_u64().unwrap_or(600) as u32);
    let id: String = title.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let save_dir = vnhost::save_dir(if id.is_empty() { "game" } else { &id })?;

    // As large as fits, but not larger than the game's own picture.
    let fit = vnhost::desktop_size(sdl).map_or(1.0, |(w, h)| (w * 0.9 / gw as f32).min(h * 0.9 / gh as f32).min(1.0));
    let window = ((gw as f32 * fit) as u32, (gh as f32 * fit) as u32);
    let mut h = Host::new(sdl, Setup { title, size: (gw as f32, gh as f32), window, fullscreen: ANDROID, linear: false })?;

    let pak = Rc::new(RefCell::new(game.pak));
    let e = Engine::new(Box::new(Machine { pak: pak.clone(), font: font.clone(), mixer: h.mixer.clone(), save_dir: save_dir.clone() }))?;
    let (scene, prev) = h.r.target(gw, gh).zip(h.r.target(gw, gh)).ok_or("no room for the game's picture")?;
    let budget = if ANDROID { 96 << 20 } else { 384 << 20 };
    let now = h.now();
    let mut player = LiveMaker {
        e,
        gfx: Gfx { pak, font, save_dir, images: Images::new(budget), glyphs: Glyphs::default() },
        size: (gw, gh),
        scene,
        prev,
        transition: None,
        last: now,
        last_save: now,
        frames: 0,
        text_on: false,
        touch: None,
        muted: false,
        script: Script::new(now),
    };
    vnhost::run(&mut h, &mut player)?;
    player.e.save_persistent();
    Ok(())
}

impl LiveMaker {
    fn right_click(&mut self) {
        self.e.input.r_pressed = true;
        self.e.input.r_released = true;
    }

    fn input(&mut self, h: &mut Host, ev: Input) {
        let i = &mut self.e.input;
        if let Input::Down { x, y, .. } | Input::Up { x, y, .. } | Input::Move { x, y, .. } = ev {
            (i.mouse_x, i.mouse_y) = (x as i32, y as i32);
        }
        match ev {
            Input::Down { button: Button::Left, x, y } => {
                i.l_down = true;
                i.l_pressed = true;
                self.touch = Some((h.now(), x, y));
            }
            Input::Down { button: Button::Right, .. } => {
                i.r_down = true;
                i.r_pressed = true;
            }
            Input::Up { button: Button::Left, x, y } => {
                i.l_down = false;
                // A long press acts as a right click (opens the menu).
                let long = self.touch.take().is_some_and(|(t, sx, sy)| h.now() - t > 600 && (sx - x).abs() < 24.0 && (sy - y).abs() < 24.0);
                if long && ANDROID {
                    self.right_click();
                } else {
                    i.l_released = true;
                }
            }
            Input::Up { button: Button::Right, .. } => {
                i.r_down = false;
                i.r_released = true;
            }
            Input::Wheel { dy, .. } => {
                i.wheel_up |= dy > 0.0;
                i.wheel_down |= dy < 0.0;
            }
            Input::Key { key, alt, .. } if key == Keycode::F11 || (key == Keycode::Return && alt) => h.set_fullscreen(!h.fullscreen()),
            // Android back = right click (system menu / close).
            Input::Key { key: Keycode::AcBack, .. } => self.right_click(),
            Input::Key { key, repeat, .. } => {
                if let Some(v) = vk(key) {
                    if !repeat {
                        i.keys_pressed.insert(v);
                    }
                    i.keys_down.insert(v);
                }
            }
            Input::KeyUp { key } => {
                if let Some(v) = vk(key) {
                    i.keys_down.remove(&v);
                }
            }
            Input::Text(t) => i.text.push_str(&t),
            Input::Focus(false) | Input::Background => {
                i.keys_down.clear();
                self.e.save_persistent();
                self.muted = ANDROID;
            }
            Input::Focus(true) | Input::Foreground => self.muted = false,
            _ => {}
        }
    }

    fn sound(&mut self, h: &Host) {
        let mixer = &h.mixer;
        if let Ok(mut m) = mixer.lock() {
            m.muted = !self.e.sound_on || self.muted;
        }
        for cmd in std::mem::take(&mut self.e.audio) {
            match cmd {
                AudioCmd::Play { ch, path, volume, pan, repeat, repeat_pos } => {
                    let data = self.gfx.pak.borrow_mut().read(&path);
                    match data {
                        Some(d) => audio::play(mixer, &ch, Arc::new(d), volume, pan, repeat, repeat_pos),
                        None => log(&format!("[lm] missing sound {path}")),
                    }
                }
                AudioCmd::Stop { ch, fade_ms } => audio::stop(mixer, &ch, fade_ms),
                AudioCmd::Volume { ch, volume } => audio::set_volume(mixer, &ch, volume),
                AudioCmd::Pause { ch, paused } => audio::set_paused(mixer, &ch, paused),
            }
        }
        if self.frames % 60 == 0 {
            audio::gc(mixer);
        }
    }

    /// Soft keyboard only while an edit box has focus.
    fn keyboard(&mut self, h: &mut Host) {
        let e = &self.e;
        let edit = e.compos.get(&e.active_compo).filter(|c| c.kind == CompoKind::Edit);
        if edit.is_some() == self.text_on {
            return;
        }
        self.text_on = !self.text_on;
        match edit {
            Some(c) => {
                let (x, y) = e.compos.abs_pos(&e.active_compo);
                let (w, ht) = lmcore::compo::size_of(e, c);
                h.start_text(Some((x, y, w as f32, ht as f32)));
            }
            None => h.stop_text(),
        }
    }

    /// A texture with a copy of another, `w` by `h`.
    fn copy(r: &mut dyn Renderer, from: Tex, w: u32, h: u32) -> Option<Tex> {
        let t = r.target(w, h)?;
        r.set_target(Some(t));
        r.clear([0; 4]);
        r.draw(&Quad::new(from, IRect::new(0, 0, w as i32, h as i32)));
        Some(t)
    }

    /// Pictures the script takes of the screen, and copies of them for saves.
    fn captures(&mut self, r: &mut dyn Renderer) {
        for (key, w, h) in std::mem::take(&mut self.e.screenshots) {
            let from = if self.transition.is_some() { self.prev } else { self.scene };
            let (w, h) = (w as u32, h as u32);
            if let Some(tex) = Self::copy(r, from, w, h) {
                self.gfx.images.pin(r, key, Image { tex, w, h });
            }
        }
        for (from, to) in std::mem::take(&mut self.e.image_copies) {
            let Some(src) = self.gfx.images.peek(&from) else { continue };
            let Some(tex) = Self::copy(r, src.tex, src.w, src.h) else { continue };
            // Kept on disk too.
            if let Some(png) = r.read().and_then(|(w, h, px)| encode_png(w, h, &px)) {
                vnhost::write_file(&save_image_file(&self.gfx.save_dir, &to), &png);
            }
            self.gfx.images.pin(r, to, Image { tex, ..src });
        }
    }

    fn draw(&mut self, h: &mut Host) {
        let (gw, gh) = (self.size.0 as i32, self.size.1 as i32);
        let full = IRect::new(0, 0, gw, gh);
        // A new transition starts from the last presented frame.
        let start = self.e.transition.as_ref().map(|t| t.start);
        if start.is_some() && start != self.transition {
            h.r.set_target(Some(self.prev));
            h.r.draw(&Quad::new(self.scene, full));
        }
        self.transition = start;

        self.gfx.images.tick();
        let list = self.e.display_list();
        h.r.set_target(Some(self.scene));
        h.r.clear([0, 0, 0, 255]);
        draw(h.r.as_mut(), &mut self.gfx, &list);
        self.captures(h.r.as_mut());

        h.r.set_target(None);
        h.r.clear([0, 0, 0, 255]);
        let View { scale, off } = h.view();
        let dst = IRect::new(off.0 as i32, off.1 as i32, (gw as f32 * scale) as i32, (gh as f32 * scale) as i32);
        h.r.draw(&Quad::new(self.scene, dst));
        if let Some(t) = &self.e.transition {
            let p = (self.e.now.saturating_sub(t.start) as f32 / t.time.max(1) as f32).clamp(0.0, 1.0);
            h.r.draw(&Quad::new(self.prev, dst).alpha(((1.0 - p) * 255.0) as u8));
        }
        self.script.shoot(h, &self.e, &list);
        h.r.present();
    }
}

impl Player for LiveMaker {
    fn frame(&mut self, h: &mut Host, input: Vec<Input>) -> Result<Flow, String> {
        let now = h.now();
        if !self.script.step(&mut self.e, now, self.size) || input.contains(&Input::Quit) {
            return Ok(Flow::Quit);
        }
        for ev in input {
            self.input(h, ev);
        }
        let dt = (now - self.last).min(100);
        self.last = now;
        self.e.skipping = self.e.input.keys_down.contains(&17);
        self.e.tick(dt);
        if self.e.quit {
            return Ok(Flow::Quit);
        }
        self.sound(h);
        for u in std::mem::take(&mut self.e.urls) {
            vnhost::open_url(&u);
        }
        self.keyboard(h);
        self.frames += 1;
        self.draw(h);
        if now - self.last_save > 15_000 {
            self.last_save = now;
            self.e.save_persistent();
        }
        if !ANDROID && h.minimized() {
            // Without a window to show, nothing else paces the loop.
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        Ok(Flow::Go)
    }
}
