// SPDX-License-Identifier: GPL-3.0-or-later
//! The part of a player that does not depend on the engine it plays.
//!
//! `Host` owns the window, the renderer, the sound and the save folder. An
//! engine's frontend is a `Player`: once per frame `run` hands it the input
//! that came in, and it updates its game and draws.

pub mod audio;
pub mod film;
pub mod glyph;
pub mod image;
mod mpeg1;

use sdl2::event::{Event, WindowEvent};
use sdl2::mouse::MouseButton;
use sdl2::video::FullscreenType;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use vnpak::Pak;
use vnrender::{IRect, Renderer};

pub use sdl2::keyboard::Keycode;
pub use vnrender as render;

pub const ANDROID: bool = cfg!(target_os = "android");

pub fn log(msg: &str) {
    #[cfg(target_os = "android")]
    {
        let s = std::ffi::CString::new(msg.replace('\0', " ")).unwrap();
        // SAFETY: both strings end in a zero byte.
        unsafe {
            sdl2::sys::SDL_LogMessage(0, sdl2::sys::SDL_LogPriority::SDL_LOG_PRIORITY_INFO, b"%s\0".as_ptr() as *const _, s.as_ptr());
        }
    }
    #[cfg(not(target_os = "android"))]
    eprintln!("{msg}");
}

/// Seconds that local time is ahead of UTC.
pub fn utc_offset() -> i64 {
    // SAFETY: plain libc calls on local variables.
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

/// The game pack: a file, by default next to the program, or the APK's own.
pub fn open_pak(path: Option<&str>) -> Result<Pak, String> {
    #[cfg(target_os = "android")]
    {
        let _ = path;
        // SDL reads APK assets through RWops (stored uncompressed).
        let rw = sdl2::rwops::RWops::from_file("game.pak", "rb")?;
        Pak::open(Box::new(rw)).map_err(|e| e.to_string())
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

/// The language the system is set to, such as "en".
pub fn language() -> Option<String> {
    // SAFETY: the list is SDL's until it is freed, and each name ends in a zero byte.
    unsafe {
        let list = sdl2::sys::SDL_GetPreferredLocales();
        if list.is_null() {
            return None;
        }
        let first = (*list).language;
        let name = (!first.is_null()).then(|| std::ffi::CStr::from_ptr(first).to_string_lossy().into_owned());
        sdl2::sys::SDL_free(list as *mut _);
        name
    }
}

/// The folder for a game's saves. The first part of the path is fixed: it is
/// where the saves of installed games are.
pub fn save_dir(id: &str) -> Result<PathBuf, String> {
    sdl2::filesystem::pref_path("VNPort", id).map(PathBuf::from).map_err(|e| e.to_string())
}

/// Milliseconds since the start. VNPORT_STEP=n makes every frame n ms long
/// however fast it is drawn, so that test runs can be repeated.
struct Clock {
    timer: sdl2::TimerSubsystem,
    step: Option<u64>,
    at: u64,
}

impl Clock {
    fn new(timer: sdl2::TimerSubsystem) -> Clock {
        let step = std::env::var("VNPORT_STEP").ok().and_then(|v| v.parse().ok());
        Clock { timer, step, at: 0 }
    }
    fn now(&self) -> u64 {
        if self.step.is_some() { self.at } else { self.timer.ticks64() }
    }
    fn frame(&mut self) {
        self.at += self.step.unwrap_or(0);
    }
}

/// How the game's screen sits in the window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// Window pixels per game unit.
    pub scale: f32,
    /// Where the game's top left corner is, in window pixels.
    pub off: (f32, f32),
}

impl View {
    /// As large as fits, in the middle.
    pub fn fit((gw, gh): (f32, f32), (ow, oh): (u32, u32)) -> View {
        let scale = (ow as f32 / gw).min(oh as f32 / gh);
        View { scale, off: ((ow as f32 - gw * scale) / 2.0, (oh as f32 - gh * scale) / 2.0) }
    }
    pub fn to_game(&self, x: f32, y: f32) -> (f32, f32) {
        ((x - self.off.0) / self.scale, (y - self.off.1) / self.scale)
    }
    /// The window pixels a part of the game's screen covers.
    pub fn rect(&self, x: f32, y: f32, w: f32, h: f32) -> IRect {
        let (x0, y0) = ((self.off.0 + x * self.scale).round() as i32, (self.off.1 + y * self.scale).round() as i32);
        let (x1, y1) = ((self.off.0 + (x + w) * self.scale).round() as i32, (self.off.1 + (y + h) * self.scale).round() as i32);
        IRect::new(x0, y0, x1 - x0, y1 - y0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
}

/// Input, with places in game units. Touches come as the left button.
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    Quit,
    Down { button: Button, x: f32, y: f32 },
    Up { button: Button, x: f32, y: f32 },
    Move { x: f32, y: f32, left: bool },
    Wheel { x: f32, y: f32, dy: f32 },
    Key { key: Keycode, repeat: bool, alt: bool },
    KeyUp { key: Keycode },
    Text(String),
    Focus(bool),
    /// The app goes out of view: the last chance to save.
    Background,
    Foreground,
}

pub struct Setup {
    pub title: String,
    /// The game's screen, in its own units.
    pub size: (f32, f32),
    /// The window's size in points.
    pub window: (u32, u32),
    pub fullscreen: bool,
    /// Whether colours blend as light, as in games made that way.
    pub linear: bool,
}

pub struct Host {
    pub r: Box<dyn Renderer>,
    pub mixer: audio::Shared,
    video: sdl2::VideoSubsystem,
    events: sdl2::EventPump,
    clock: Clock,
    size: (f32, f32),
    fullscreen: bool,
    _sound: Option<sdl2::audio::AudioDevice<audio::Mixer>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Go,
    Quit,
}

/// An engine's frontend.
pub trait Player {
    fn frame(&mut self, h: &mut Host, input: Vec<Input>) -> Result<Flow, String>;
}

/// Starts SDL; the first thing a program does.
pub fn init() -> Result<sdl2::Sdl, String> {
    if ANDROID {
        // Nobody sees what goes to stderr there.
        std::panic::set_hook(Box::new(|p| log(&format!("vnplayer: {p}"))));
    }
    sdl2::hint::set("SDL_RENDER_SCALE_QUALITY", "1");
    sdl2::hint::set("SDL_TOUCH_MOUSE_EVENTS", "1");
    // The games are landscape; keep Android from rotating to portrait.
    sdl2::hint::set("SDL_IOS_ORIENTATIONS", "LandscapeLeft LandscapeRight");
    sdl2::hint::set("SDL_ANDROID_TRAP_BACK_BUTTON", "1");
    sdl2::init()
}

/// The size of the desktop, if it is known.
pub fn desktop_size(sdl: &sdl2::Sdl) -> Option<(f32, f32)> {
    let d = sdl.video().ok()?.desktop_display_mode(0).ok()?;
    Some((d.w as f32, d.h as f32))
}

pub fn run(h: &mut Host, p: &mut dyn Player) -> Result<(), String> {
    loop {
        h.clock.frame();
        let input = h.input();
        if p.frame(h, input)? == Flow::Quit {
            return Ok(());
        }
    }
}

impl Host {
    pub fn new(sdl: &sdl2::Sdl, s: Setup) -> Result<Host, String> {
        let video = sdl.video()?;
        let mixer: audio::Shared = Arc::new(Mutex::new(audio::MixerState { master: 1.0, ..Default::default() }));
        let spec = sdl2::audio::AudioSpecDesired { freq: Some(44100), channels: Some(2), samples: Some(2048) };
        let sound = sdl
            .audio()?
            .open_playback(None, &spec, |got| {
                mixer.lock().unwrap().out_rate = got.freq as u32;
                audio::Mixer { state: mixer.clone() }
            })
            .ok();
        if let Some(d) = &sound {
            d.resume();
        }
        let mut wb = video.window(&s.title, s.window.0, s.window.1);
        wb.position_centered().resizable().allow_highdpi();
        if s.fullscreen {
            wb.fullscreen_desktop();
        }
        let r = vnrender::open(&mut wb, s.linear, log)?;
        log(&format!("vnplayer: drawing with {}", r.name()));
        video.text_input().stop();
        Ok(Host { r, mixer, events: sdl.event_pump()?, clock: Clock::new(sdl.timer()?), video, size: s.size, fullscreen: s.fullscreen, _sound: sound })
    }

    /// Milliseconds since the start.
    pub fn now(&self) -> u64 {
        self.clock.now()
    }
    pub fn view(&self) -> View {
        View::fit(self.size, self.r.size())
    }
    pub fn fullscreen(&self) -> bool {
        self.fullscreen
    }
    pub fn set_fullscreen(&mut self, on: bool) {
        self.fullscreen = on;
        let _ = self.r.window_mut().set_fullscreen(if on { FullscreenType::Desktop } else { FullscreenType::Off });
    }
    pub fn minimized(&self) -> bool {
        self.r.window().window_flags() & sdl2::sys::SDL_WindowFlags::SDL_WINDOW_MINIMIZED as u32 != 0
    }
    /// Take text input; `at` is where the text goes, in game units, so that a
    /// soft keyboard leaves it in view.
    pub fn start_text(&mut self, at: Option<(f32, f32, f32, f32)>) {
        let text = self.video.text_input();
        if let Some((x, y, w, h)) = at {
            let r = self.view().rect(x, y, w, h);
            text.set_rect(sdl2::rect::Rect::new(r.x, r.y, r.w.max(1) as u32, r.h.max(1) as u32));
        }
        text.start();
    }
    pub fn stop_text(&mut self) {
        self.video.text_input().stop();
    }
    /// The picture in the window as a PNG file.
    pub fn screenshot(&mut self) -> Option<Vec<u8>> {
        let (w, h, px) = self.r.read()?;
        image::encode_png(w, h, &px)
    }

    fn input(&mut self) -> Vec<Input> {
        let view = self.view();
        // The mouse counts in window points, which may be larger than pixels.
        let dpi = self.r.size().0 as f32 / self.r.window().size().0.max(1) as f32;
        let at = |x: i32, y: i32| view.to_game(x as f32 * dpi, y as f32 * dpi);
        let button = |b: MouseButton| match b {
            MouseButton::Left => Some(Button::Left),
            MouseButton::Right => Some(Button::Right),
            _ => None,
        };
        let raw: Vec<Event> = self.events.poll_iter().collect();
        if raw.iter().any(|e| matches!(e, Event::AppDidEnterForeground { .. })) {
            self.r.window_replaced();
        }
        let mut out = Vec::with_capacity(raw.len());
        for ev in raw {
            out.extend(match ev {
                Event::Quit { .. } => Some(Input::Quit),
                Event::MouseButtonDown { mouse_btn, x, y, .. } => {
                    let (x, y) = at(x, y);
                    button(mouse_btn).map(|button| Input::Down { button, x, y })
                }
                Event::MouseButtonUp { mouse_btn, x, y, .. } => {
                    let (x, y) = at(x, y);
                    button(mouse_btn).map(|button| Input::Up { button, x, y })
                }
                Event::MouseMotion { x, y, mousestate, .. } => {
                    let (x, y) = at(x, y);
                    Some(Input::Move { x, y, left: mousestate.left() })
                }
                Event::MouseWheel { y: dy, .. } => {
                    let m = self.events.mouse_state();
                    let (x, y) = at(m.x(), m.y());
                    Some(Input::Wheel { x, y, dy: dy as f32 })
                }
                Event::KeyDown { keycode: Some(key), repeat, keymod, .. } => {
                    use sdl2::keyboard::Mod;
                    Some(Input::Key { key, repeat, alt: keymod.intersects(Mod::LALTMOD | Mod::RALTMOD) })
                }
                Event::KeyUp { keycode: Some(key), .. } => Some(Input::KeyUp { key }),
                Event::TextInput { text, .. } => Some(Input::Text(text)),
                Event::Window { win_event: WindowEvent::FocusLost, .. } => Some(Input::Focus(false)),
                Event::Window { win_event: WindowEvent::FocusGained, .. } => Some(Input::Focus(true)),
                Event::AppWillEnterBackground { .. } => Some(Input::Background),
                Event::AppDidEnterForeground { .. } => Some(Input::Foreground),
                _ => None,
            });
        }
        out
    }
}

/// Write a file so that a crash leaves the old one or the new one, not half of it.
pub fn write_file(path: &Path, data: &[u8]) {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    if std::fs::write(&tmp, data).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

pub fn open_url(url: &str) {
    let _ = sdl2::url::open_url(url);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_centres_the_game() {
        let v = View::fit((1920.0, 1080.0), (1600, 720));
        assert_eq!(v.off, (160.0, 0.0));
        assert_eq!(v.rect(0.0, 0.0, 1920.0, 1080.0), IRect::new(160, 0, 1280, 720));
        assert_eq!(v.to_game(800.0, 360.0), (960.0, 540.0));
    }
}
