// SPDX-License-Identifier: GPL-3.0-or-later
//! SDL2 frontend for lmcore: window, rendering, audio, input, saves.
//!
//! Desktop: `vnplayer [game.pak]`. Android: SDLActivity loads libmain.so
//! and calls `SDL_main`, which opens `game.pak` from the APK assets.

mod audio;
mod film;
mod mpeg1;
mod ut;

use lmcore::engine::{AudioCmd, DrawItem, DrawKind};
use lmcore::{Engine, Host, Pak};
use sdl2::event::{Event, WindowEvent};
use sdl2::keyboard::Keycode;
use sdl2::mouse::MouseButton;
use sdl2::pixels::{Color, PixelFormatEnum};
use sdl2::rect::Rect;
use sdl2::render::{BlendMode, Canvas, Texture, TextureCreator};
use sdl2::video::{Window, WindowContext};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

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

struct HostImpl {
    pak: Rc<RefCell<Pak>>,
    font: Rc<Font>,
    mixer: audio::Shared,
    save_dir: PathBuf,
}

impl Host for HostImpl {
    fn save_images(&mut self) -> Vec<(String, i32, i32)> {
        let Ok(rd) = std::fs::read_dir(&self.save_dir) else { return Vec::new() };
        rd.flatten()
            .filter_map(|ent| {
                let name = ent.file_name().into_string().ok()?;
                let stem = name.strip_prefix("thumb_")?.strip_suffix(".png")?.to_string();
                let f = std::fs::File::open(ent.path()).ok()?;
                let r = png::Decoder::new(std::io::BufReader::new(f)).read_info().ok()?;
                let i = r.info();
                Some((format!("save:{stem}"), i.width as i32, i.height as i32))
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
        let p = self.save_dir.join(format!("{slot}.json"));
        let tmp = self.save_dir.join(format!("{slot}.json.tmp"));
        if std::fs::write(&tmp, data).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    }
    fn save_read(&mut self, slot: &str) -> Option<Vec<u8>> {
        std::fs::read(self.save_dir.join(format!("{slot}.json"))).ok()
    }
    fn log(&mut self, msg: &str) {
        log(msg);
    }
    fn utc_offset(&self) -> i64 {
        unsafe {
            let t = libc::time(std::ptr::null_mut());
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&t, &mut tm).is_null() {
                0
            } else {
                tm.tm_gmtoff as i64
            }
        }
    }
}

pub fn log(msg: &str) {
    #[cfg(target_os = "android")]
    {
        let s = std::ffi::CString::new(msg.replace('\0', " ")).unwrap();
        unsafe {
            sdl2::sys::SDL_LogMessage(0, sdl2::sys::SDL_LogPriority::SDL_LOG_PRIORITY_INFO, b"%s\0".as_ptr() as *const _, s.as_ptr());
        }
    }
    #[cfg(not(target_os = "android"))]
    eprintln!("{msg}");
}

/// Milliseconds since the start. VNPORT_STEP=n makes every frame n ms long
/// however fast it is drawn, so that test runs can be repeated.
pub(crate) struct Clock {
    timer: sdl2::TimerSubsystem,
    step: Option<u64>,
    at: u64,
}

impl Clock {
    pub fn new(timer: sdl2::TimerSubsystem) -> Clock {
        let step = std::env::var("VNPORT_STEP").ok().and_then(|v| v.parse().ok());
        Clock { timer, step, at: 0 }
    }
    pub fn now(&self) -> u64 {
        if self.step.is_some() { self.at } else { self.timer.ticks64() }
    }
    /// Called once per frame.
    pub fn frame(&mut self) {
        self.at += self.step.unwrap_or(0);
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
    save_dir: PathBuf,
    tc: TextureCreator<WindowContext>,
    tex: HashMap<String, (Texture, u32, u32, u64)>,
    bytes: usize,
    budget: usize,
    glyphs: HashMap<(char, i32), Option<(Texture, i32, i32, i32, i32)>>,
    frame: u64,
    ascent: HashMap<i32, f32>,
}

impl Gfx {
    fn image(&mut self, pak: &Rc<RefCell<Pak>>, path: &str, frame: u32) -> Option<&mut (Texture, u32, u32, u64)> {
        let key = if path.starts_with("mem:") || path.starts_with("save:") { path.to_string() } else { format!("img/{path}#{frame}.png") };
        if !self.tex.contains_key(&key) {
            let data = if key.starts_with("save:") {
                std::fs::read(save_image_file(&self.save_dir, &key)).ok()?
            } else {
                pak.borrow_mut().read(&key)?
            };
            let dec = png::Decoder::new(std::io::Cursor::new(data));
            let mut dec = dec;
            dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
            let mut r = dec.read_info().ok()?;
            let mut buf = vec![0; r.output_buffer_size()];
            let info = r.next_frame(&mut buf).ok()?;
            let (w, h) = (info.width, info.height);
            let rgba: Vec<u8> = match info.color_type {
                png::ColorType::Rgba => buf[..info.buffer_size()].to_vec(),
                png::ColorType::Rgb => buf[..info.buffer_size()].chunks(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
                png::ColorType::GrayscaleAlpha => buf[..info.buffer_size()].chunks(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
                png::ColorType::Grayscale => buf[..info.buffer_size()].iter().flat_map(|p| [*p, *p, *p, 255]).collect(),
                _ => return None,
            };
            let mut t = self.tc.create_texture_static(PixelFormatEnum::ABGR8888, w, h).ok()?;
            t.update(None, &rgba, w as usize * 4).ok()?;
            t.set_blend_mode(BlendMode::Blend);
            self.bytes += (w * h * 4) as usize;
            self.tex.insert(key.clone(), (t, w, h, self.frame));
            self.evict();
        }
        let e = self.tex.get_mut(&key)?;
        e.3 = self.frame;
        Some(e)
    }

    fn evict(&mut self) {
        if self.bytes <= self.budget {
            return;
        }
        let mut v: Vec<(u64, String, usize)> = self
            .tex
            .iter()
            .filter(|(k, _)| !k.starts_with("mem:") && !k.starts_with("save:"))
            .map(|(k, t)| (t.3, k.clone(), (t.1 * t.2 * 4) as usize))
            .collect();
        v.sort();
        for (used, k, sz) in v {
            if self.bytes <= self.budget * 3 / 4 || used + 2 >= self.frame {
                break;
            }
            if let Some((t, ..)) = self.tex.remove(&k) {
                unsafe { t.destroy() };
                self.bytes -= sz;
            }
        }
    }

    fn glyph(&mut self, font: &Font, ch: char, size: i32) -> Option<&mut (Texture, i32, i32, i32, i32)> {
        if !self.glyphs.contains_key(&(ch, size)) {
            let (m, cov) = font.font.rasterize(ch, size as f32);
            let g = if m.width == 0 || m.height == 0 {
                None
            } else {
                let rgba: Vec<u8> = cov.iter().flat_map(|a| [255, 255, 255, *a]).collect();
                let mut t = self.tc.create_texture_static(PixelFormatEnum::ABGR8888, m.width as u32, m.height as u32).ok()?;
                t.update(None, &rgba, m.width * 4).ok()?;
                t.set_blend_mode(BlendMode::Blend);
                Some((t, m.xmin, m.ymin, m.width as i32, m.height as i32))
            };
            self.glyphs.insert((ch, size), g);
        }
        self.glyphs.get_mut(&(ch, size)).and_then(|g| g.as_mut())
    }

    fn ascent(&mut self, font: &Font, size: i32) -> f32 {
        {
        // LiveMaker layouts assume MS Gothic-like metrics (baseline ~0.88 em).
        let _ = font;
        *self.ascent.entry(size).or_insert(size as f32 * 0.88)
    }
    }
}

fn rgb(c: u32) -> (u8, u8, u8) {
    ((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

fn draw(canvas: &mut Canvas<Window>, gfx: &mut Gfx, pak: &Rc<RefCell<Pak>>, font: &Font, list: &[DrawItem]) {
    for d in list {
        let a = (d.alpha.clamp(0.0, 1.0) * 255.0) as u8;
        match &d.kind {
            DrawKind::Rect { color } => {
                let (r, g, b) = rgb(*color);
                canvas.set_blend_mode(BlendMode::Blend);
                canvas.set_draw_color(Color::RGBA(r, g, b, a));
                let _ = canvas.fill_rect(Rect::new(d.x.round() as i32, d.y.round() as i32, d.w.max(0.0) as u32, d.h.max(0.0) as u32));
            }
            DrawKind::Image { path, frame } => {
                let Some((t, tw, th, _)) = gfx.image(pak, path, *frame) else { continue };
                let (tw, th) = (*tw, *th);
                t.set_alpha_mod(a);
                let b = d.brightness;
                if b < 0 {
                    let v = (255 + b.max(-255)) as u8;
                    t.set_color_mod(v, v, v);
                } else {
                    t.set_color_mod(255, 255, 255);
                }
                let src = d.src.map(|(x, y, w, h)| Rect::new(x as i32, y as i32, (w as u32).min(tw).max(1), (h as u32).min(th).max(1)));
                let dst = Rect::new(d.x.round() as i32, d.y.round() as i32, d.w.max(1.0) as u32, d.h.max(1.0) as u32);
                if d.angle != 0.0 || d.flip_h || d.flip_v {
                    let _ = canvas.copy_ex(t, src, dst, d.angle as f64, None, d.flip_h, d.flip_v);
                } else {
                    let _ = canvas.copy(t, src, dst);
                }
                if b > 0 {
                    t.set_blend_mode(BlendMode::Add);
                    t.set_alpha_mod(((b.min(255) as f32) * d.alpha) as u8);
                    let _ = canvas.copy(t, src, dst);
                    t.set_blend_mode(BlendMode::Blend);
                }
            }
            DrawKind::Tile { path, scroll_x, scroll_y } => {
                let Some((t, tw, th, _)) = gfx.image(pak, path, 0) else { continue };
                let (tw, th) = (*tw as i32, *th as i32);
                t.set_alpha_mod(a);
                t.set_color_mod(255, 255, 255);
                let (x0, y0, w, h) = (d.x as i32, d.y as i32, d.w as i32, d.h as i32);
                canvas.set_clip_rect(Rect::new(x0, y0, w.max(1) as u32, h.max(1) as u32));
                let sx = scroll_x.rem_euclid(tw.max(1));
                let sy = scroll_y.rem_euclid(th.max(1));
                let mut y = y0 - sy;
                while y < y0 + h {
                    let mut x = x0 - sx;
                    while x < x0 + w {
                        let _ = canvas.copy(t, None, Rect::new(x, y, tw as u32, th as u32));
                        x += tw.max(1);
                    }
                    y += th.max(1);
                }
                canvas.set_clip_rect(None);
            }
            DrawKind::Glyph { ch, size, color, border, shadow } => {
                let asc = gfx.ascent(font, *size);
                let Some((t, xmin, ymin, gw, gh)) = gfx.glyph(font, *ch, *size) else { continue };
                let gx = d.x + *xmin as f32;
                let gy = d.y + asc - (*gh + *ymin) as f32;
                let dst = |ox: i32, oy: i32| Rect::new(gx.round() as i32 + ox, gy.round() as i32 + oy, *gw as u32, *gh as u32);
                t.set_alpha_mod(a);
                if let Some(s) = shadow {
                    let (r, g, b) = rgb(*s);
                    t.set_color_mod(r, g, b);
                    let _ = canvas.copy(t, None, dst(2, 2));
                }
                if let Some(bc) = border {
                    let (r, g, b) = rgb(*bc);
                    t.set_color_mod(r, g, b);
                    for (ox, oy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, 1), (-1, 1), (1, -1)] {
                        let _ = canvas.copy(t, None, dst(ox, oy));
                    }
                }
                let (r, g, b) = rgb(*color);
                t.set_color_mod(r, g, b);
                let _ = canvas.copy(t, None, dst(0, 0));
            }
        }
    }
}

fn open_pak(path: Option<&str>) -> Result<Pak, String> {
    #[cfg(target_os = "android")]
    {
        let _ = path;
        // SDL reads APK assets through RWops (stored uncompressed).
        let rw = sdl2::rwops::RWops::from_file("game.pak", "rb")?;
        return Pak::open(Box::new(rw)).map_err(|e| e.to_string());
    }
    #[cfg(not(target_os = "android"))]
    {
        let p = match path {
            Some(p) => PathBuf::from(p),
            None => {
                let exe = std::env::current_exe().map_err(|e| e.to_string())?;
                exe.with_file_name("game.pak")
            }
        };
        Pak::open_file(&p.to_string_lossy()).map_err(|e| format!("{}: {e}", p.display()))
    }
}

pub fn run(path: Option<&str>) -> Result<(), String> {
    sdl2::hint::set("SDL_RENDER_SCALE_QUALITY", "1");
    sdl2::hint::set("SDL_TOUCH_MOUSE_EVENTS", "1");
    // The games are 4:3 landscape; keep Android from rotating to portrait.
    sdl2::hint::set("SDL_IOS_ORIENTATIONS", "LandscapeLeft LandscapeRight");
    sdl2::hint::set("SDL_ANDROID_TRAP_BACK_BUTTON", "1");
    let sdl = sdl2::init()?;
    let video = sdl.video()?;
    let mut pak = open_pak(path)?;
    if ut::is_utage(&mut pak) {
        let again = path.map(String::from);
        return ut::run(&sdl, pak, std::sync::Arc::new(move || open_pak(again.as_deref()).ok()));
    }
    let pak = Rc::new(RefCell::new(pak));
    let font_data = pak.borrow_mut().read("font.ttf").ok_or("pack has no font.ttf")?;
    let font = Rc::new(Font {
        font: fontdue::Font::from_bytes(font_data, fontdue::FontSettings::default()).map_err(|e| e.to_string())?,
        metrics: RefCell::new(HashMap::new()),
    });
    let game_j: lmcore_json::Value = lmcore_json::from_slice(&pak.borrow_mut().read("game.json").ok_or("no game.json")?).map_err(|e| e.to_string())?;
    let title = game_j["title"].as_str().unwrap_or("LiveMaker").to_string();
    let gw = game_j["width"].as_u64().unwrap_or(800) as u32;
    let gh = game_j["height"].as_u64().unwrap_or(600) as u32;
    let id: String = title.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    // "VNPort" is the project's old name; kept so existing saves stay where they are.
    let save_dir = PathBuf::from(sdl2::filesystem::pref_path("VNPort", if id.is_empty() { "game" } else { &id }).map_err(|e| e.to_string())?);

    // Audio.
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

    // Window: as large as fits, keeping the aspect ratio.
    let (mut ww, mut wh) = (gw, gh);
    if let Ok(dm) = video.desktop_display_mode(0) {
        let s = ((dm.w as f32 * 0.9) / gw as f32).min((dm.h as f32 * 0.9) / gh as f32).min(1.5);
        if s < 1.0 || cfg!(target_os = "android") {
            ww = (gw as f32 * s) as u32;
            wh = (gh as f32 * s) as u32;
        }
    }
    let mut wb = video.window(&title, ww, wh);
    wb.position_centered().resizable().allow_highdpi();
    if cfg!(target_os = "android") {
        wb.fullscreen_desktop();
    }
    let window = wb.build().map_err(|e| e.to_string())?;
    let mut canvas = window.into_canvas().accelerated().present_vsync().target_texture().build().map_err(|e| e.to_string())?;
    canvas.set_logical_size(gw, gh).map_err(|e| e.to_string())?;
    let tc = canvas.texture_creator();
    let mut scene = tc.create_texture_target(PixelFormatEnum::ARGB8888, gw, gh).map_err(|e| e.to_string())?;
    let mut prev = tc.create_texture_target(PixelFormatEnum::ARGB8888, gw, gh).map_err(|e| e.to_string())?;
    prev.set_blend_mode(BlendMode::Blend);
    let budget = if cfg!(target_os = "android") { 96 << 20 } else { 384 << 20 };
    let mut gfx = Gfx { save_dir: save_dir.clone(), tc, tex: HashMap::new(), bytes: 0, budget, glyphs: HashMap::new(), frame: 0, ascent: HashMap::new() };

    let host = HostImpl { pak: pak.clone(), font: font.clone(), mixer: mixer.clone(), save_dir: save_dir.clone() };
    let mut e = Engine::new(Box::new(host))?;
    let mut events = sdl.event_pump()?;
    let mut clock = Clock::new(sdl.timer()?);
    let mut last = clock.now();
    let mut last_save = last;
    let mut seen_transition: Option<u64> = None;
    let mut text_on = false;
    let mut touch_start: Option<(u64, i32, i32)> = None;
    let mut fullscreen = cfg!(target_os = "android");
    let mut focus_muted = false;
    video.text_input().stop();
    // Debug hooks for automated checks (no effect unless set).
    let env_ms = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<u64>().ok());
    let autoclick = env_ms("LM_AUTOCLICK");
    let exit_at = env_ms("LM_EXIT_AT");
    let mut shots: Vec<u64> = std::env::var("LM_SHOT_AT").ok().map(|v| v.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_default();
    let shot_dir = std::env::var("LM_SHOT_DIR").unwrap_or_else(|_| ".".into());
    let start = clock.now();
    let mut next_click = autoclick.unwrap_or(0);
    // LM_SCRIPT="ms:click:x:y,ms:type:text,ms:key:vk,ms:jump:page:pc" scripted input.
    let mut script: Vec<(u64, Vec<String>)> = std::env::var("LM_SCRIPT")
        .ok()
        .map(|v| v.split(',').filter_map(|it| { let p: Vec<String> = it.split(':').map(|s| s.to_string()).collect(); Some((p.first()?.parse().ok()?, p[1..].to_vec())) }).collect())
        .unwrap_or_default();
    let script_end = script.last().map(|x| x.0).unwrap_or(0);
    let mut pending_release = false;
    let mut pending_press = false;

    'main: loop {
        clock.frame();
        let elapsed = clock.now() - start;
        if pending_release {
            pending_release = false;
            e.input.l_down = false;
            e.input.l_released = true;
        }
        if pending_press {
            pending_press = false;
            e.input.l_pressed = true;
            e.input.l_down = true;
            pending_release = true;
        }
        while let Some((t, args)) = script.first().cloned() {
            if elapsed < t {
                break;
            }
            script.remove(0);
            match args.first().map(|s| s.as_str()) {
                Some("click") if args.len() >= 3 => {
                    e.input.mouse_x = args[1].parse().unwrap_or(0);
                    e.input.mouse_y = args[2].parse().unwrap_or(0);
                    pending_press = true;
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
        if let Some(ac) = autoclick {
            if elapsed >= next_click && elapsed > script_end + ac && !pending_press && !pending_release {
                next_click = elapsed + ac;
                e.input.mouse_x = gw as i32 / 2;
                e.input.mouse_y = gh as i32 * 3 / 4;
                pending_press = true;
            }
        }
        if exit_at.map(|t| elapsed >= t).unwrap_or(false) {
            break 'main;
        }
        for ev in events.poll_iter() {
            match ev {
                Event::Quit { .. } => break 'main,
                Event::MouseMotion { x, y, .. } => {
                    e.input.mouse_x = x;
                    e.input.mouse_y = y;
                }
                Event::MouseButtonDown { mouse_btn, x, y, .. } => {
                    e.input.mouse_x = x;
                    e.input.mouse_y = y;
                    match mouse_btn {
                        MouseButton::Left => {
                            e.input.l_down = true;
                            e.input.l_pressed = true;
                            touch_start = Some((clock.now(), x, y));
                        }
                        MouseButton::Right => {
                            e.input.r_down = true;
                            e.input.r_pressed = true;
                        }
                        _ => {}
                    }
                }
                Event::MouseButtonUp { mouse_btn, x, y, .. } => {
                    e.input.mouse_x = x;
                    e.input.mouse_y = y;
                    match mouse_btn {
                        MouseButton::Left => {
                            e.input.l_down = false;
                            // A long press acts as a right click (opens the menu).
                            let long = touch_start.map(|(t, sx, sy)| clock.now() - t > 600 && (sx - x).abs() < 24 && (sy - y).abs() < 24).unwrap_or(false);
                            if long && cfg!(target_os = "android") {
                                e.input.r_pressed = true;
                                e.input.r_released = true;
                            } else {
                                e.input.l_released = true;
                            }
                            touch_start = None;
                        }
                        MouseButton::Right => {
                            e.input.r_down = false;
                            e.input.r_released = true;
                        }
                        _ => {}
                    }
                }
                Event::MouseWheel { y, .. } => {
                    if y > 0 {
                        e.input.wheel_up = true;
                    } else if y < 0 {
                        e.input.wheel_down = true;
                    }
                }
                Event::KeyDown { keycode: Some(k), repeat, keymod, .. } => {
                    if k == Keycode::F11 || (k == Keycode::Return && keymod.intersects(sdl2::keyboard::Mod::LALTMOD | sdl2::keyboard::Mod::RALTMOD)) {
                        fullscreen = !fullscreen;
                        let _ = canvas.window_mut().set_fullscreen(if fullscreen { sdl2::video::FullscreenType::Desktop } else { sdl2::video::FullscreenType::Off });
                        continue;
                    }
                    if k == Keycode::AcBack {
                        // Android back = right click (system menu / close).
                        e.input.r_pressed = true;
                        e.input.r_released = true;
                        continue;
                    }
                    if let Some(v) = vk(k) {
                        if !repeat {
                            e.input.keys_pressed.insert(v);
                        }
                        e.input.keys_down.insert(v);
                    }
                }
                Event::KeyUp { keycode: Some(k), .. } => {
                    if let Some(v) = vk(k) {
                        e.input.keys_down.remove(&v);
                    }
                }
                Event::TextInput { text, .. } => e.input.text.push_str(&text),
                Event::Window { win_event: WindowEvent::FocusLost, .. } | Event::AppWillEnterBackground { .. } => {
                    e.input.keys_down.clear();
                    e.save_persistent();
                    focus_muted = cfg!(target_os = "android");
                }
                Event::Window { win_event: WindowEvent::FocusGained, .. } | Event::AppDidEnterForeground { .. } => {
                    focus_muted = false;
                }
                _ => {}
            }
        }

        let now = clock.now();
        let dt = (now - last).min(100);
        last = now;
        e.skipping = e.input.keys_down.contains(&17);
        e.tick(dt);
        if e.quit {
            break;
        }
        if let Ok(mut m) = mixer.lock() {
            m.muted = !e.sound_on || focus_muted;
        }
        for cmd in std::mem::take(&mut e.audio) {
            match cmd {
                AudioCmd::Play { ch, path, volume, pan, repeat, repeat_pos } => {
                    if let Some(d) = pak.borrow_mut().read(&path) {
                        audio::play(&mixer, &ch, Arc::new(d), volume, pan, repeat, repeat_pos);
                    } else {
                        log(&format!("[lm] missing sound {path}"));
                    }
                }
                AudioCmd::Stop { ch, fade_ms } => audio::stop(&mixer, &ch, fade_ms),
                AudioCmd::Volume { ch, volume } => audio::set_volume(&mixer, &ch, volume),
                AudioCmd::Pause { ch, paused } => audio::set_paused(&mixer, &ch, paused),
            }
        }
        if gfx.frame % 60 == 0 {
            audio::gc(&mixer);
        }
        for u in std::mem::take(&mut e.urls) {
            let _ = sdl2::url::open_url(&u);
        }
        // Soft keyboard only while an edit box has focus.
        let want_text = e.compos.get(&e.active_compo).map(|c| c.kind == lmcore::compo::CompoKind::Edit).unwrap_or(false);
        if want_text != text_on {
            if want_text {
                // Tell the OS where the box is, so the soft keyboard
                // leaves it visible.
                if let Some(c) = e.compos.get(&e.active_compo) {
                    let (x, y) = e.compos.abs_pos(&e.active_compo);
                    let (w, h) = lmcore::compo::size_of(&e, c);
                    let (ow, oh) = canvas.output_size().unwrap_or((gw, gh));
                    let sc = (ow as f32 / gw as f32).min(oh as f32 / gh as f32);
                    let ox = (ow as f32 - gw as f32 * sc) / 2.0;
                    let oy = (oh as f32 - gh as f32 * sc) / 2.0;
                    video.text_input().set_rect(sdl2::rect::Rect::new(
                        (ox + x * sc) as i32,
                        (oy + y * sc) as i32,
                        ((w as f32 * sc) as u32).max(1),
                        ((h as f32 * sc) as u32).max(1),
                    ));
                }
                video.text_input().start();
            } else {
                video.text_input().stop();
            }
            text_on = want_text;
        }

        // A new transition starts from the last presented frame.
        let tr = e.transition.clone();
        if let Some(t) = &tr {
            if seen_transition != Some(t.start) {
                seen_transition = Some(t.start);
                let _ = canvas.with_texture_canvas(&mut prev, |c| {
                    let _ = c.copy(&scene, None, None);
                });
            }
        } else {
            seen_transition = None;
        }

        gfx.frame += 1;
        let list = e.display_list();
        let _ = canvas.with_texture_canvas(&mut scene, |c| {
            c.set_draw_color(Color::BLACK);
            c.clear();
            draw(c, &mut gfx, &pak, &font, &list);
        });

        // SaveScreen requests: scaled copies of the scene.
        for (key, w, h) in std::mem::take(&mut e.screenshots) {
            if let Ok(mut t) = gfx.tc.create_texture_target(PixelFormatEnum::ARGB8888, w as u32, h as u32) {
                let src = if seen_transition.is_some() { &prev } else { &scene };
                let _ = canvas.with_texture_canvas(&mut t, |c| {
                    let _ = c.copy(src, None, None);
                });
                t.set_blend_mode(BlendMode::Blend);
                if let Some((old, ..)) = gfx.tex.insert(key, (t, w as u32, h as u32, gfx.frame)) {
                    unsafe { old.destroy() };
                }
            }
        }

        // Image copies (save thumbnails): copy the texture and keep it on disk.
        for (from, to) in std::mem::take(&mut e.image_copies) {
            let Some((w, h)) = gfx.tex.get(&from).map(|t| (t.1, t.2)) else { continue };
            let Ok(mut t) = gfx.tc.create_texture_target(PixelFormatEnum::ABGR8888, w, h) else { continue };
            let mut pixels = None;
            {
                let src = &gfx.tex[&from].0;
                let _ = canvas.with_texture_canvas(&mut t, |c| {
                    let _ = c.copy(src, None, None);
                    pixels = c.read_pixels(sdl2::rect::Rect::new(0, 0, w, h), PixelFormatEnum::ABGR8888).ok();
                });
            }
            t.set_blend_mode(BlendMode::Blend);
            if let Some(px) = pixels {
                let path = save_image_file(&gfx.save_dir, &to);
                let tmp = path.with_extension("png.tmp");
                if let Ok(f) = std::fs::File::create(&tmp) {
                    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w, h);
                    enc.set_color(png::ColorType::Rgba);
                    enc.set_depth(png::BitDepth::Eight);
                    match enc.write_header().and_then(|mut wr| wr.write_image_data(&px).and_then(|_| wr.finish())) {
                        Ok(()) => {
                            let _ = std::fs::rename(&tmp, &path);
                        }
                        Err(err) => {
                            eprintln!("thumbnail {to}: {err} ({}x{h}, {} bytes)", w, px.len());
                            let _ = std::fs::remove_file(&tmp);
                        }
                    }
                }
            }
            if let Some((old, ..)) = gfx.tex.insert(to, (t, w, h, gfx.frame)) {
                unsafe { old.destroy() };
            }
        }

        canvas.set_draw_color(Color::BLACK);
        canvas.clear();
        let _ = canvas.copy(&scene, None, None);
        if let Some(t) = &tr {
            let p = ((e.now.saturating_sub(t.start)) as f32 / t.time.max(1) as f32).clamp(0.0, 1.0);
            prev.set_alpha_mod(((1.0 - p) * 255.0) as u8);
            let _ = canvas.copy(&prev, None, None);
        }
        if let Some(&t) = shots.first() {
            if elapsed >= t {
                log(&format!("[shot] {t} now={} transition={:?} items={} active={:?} hist={}", e.now, tr.as_ref().map(|x| (x.start, x.time)), list.len(), e.active_compo, e.history.len()));
                if std::env::var("LM_HIT").is_ok() {
                    for c in e.compos.map.values() {
                        log(&format!("   {:?} {} shown={} cab={:?} pos=({},{}) t={} playing={} src={}", c.kind, c.name, e.compos.shown(&c.name), c.cabinet, c.int(lmcore::props::PR_LEFT), c.int(lmcore::props::PR_TOP), c.rt.anim_acc, c.rt.playing, c.prop_str(lmcore::props::PR_SOURCE)));
                    }
                    for d in list.iter().take(12) {
                        log(&format!("   draw {:?} at ({},{}) {}x{} a={}", d.kind, d.x, d.y, d.w, d.h, d.alpha));
                    }
                }
                shots.remove(0);
                if let Ok(px) = canvas.read_pixels(None, PixelFormatEnum::ABGR8888) {
                    let (w, h) = canvas.output_size().unwrap_or((gw, gh));
                    let path = format!("{shot_dir}/shot_{t}.png");
                    if let Ok(f) = std::fs::File::create(&path) {
                        let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w, h);
                        enc.set_color(png::ColorType::Rgba);
                        if let Ok(mut wr) = enc.write_header() {
                            let _ = wr.write_image_data(&px);
                        }
                    }
                }
            }
        }
        canvas.present();

        if now - last_save > 15_000 {
            last_save = now;
            e.save_persistent();
        }
        if cfg!(target_os = "android") || !canvas.window().is_minimized() {
            // vsync paces the loop
        } else {
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
    }
    e.save_persistent();
    let _ = &mut scene;
    Ok(())
}

use lmcore::json as lmcore_json;

/// Android entry point called by SDLActivity.
#[no_mangle]
#[allow(non_snake_case)]
pub extern "C" fn SDL_main(_argc: i32, _argv: *const *const i8) -> i32 {
    match std::panic::catch_unwind(|| run(None)) {
        Ok(Ok(())) => 0,
        Ok(Err(e)) => {
            log(&format!("vnplayer: {e}"));
            1
        }
        Err(_) => {
            log("vnplayer: panic");
            2
        }
    }
}
