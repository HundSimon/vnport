// SPDX-License-Identifier: GPL-3.0-or-later
//! Unistage on the screen: the stage in perspective, and the interface over it.

use crate::canvas::{Canvas, Faces, Pen};
use crate::us_actor::{Actors, Figure};
use crate::us_ahead::{Ahead, Made};
use crate::us_script::Script;
use crate::Game;
use uscore::app::{App, Ask, Event, Key};
use uscore::play::{Play as Story, Res};
use uscore::stage::{Fog, Item, Kind, Look, Stage};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use vnhost::{audio, write_file, Button, Flow, Host, Input, Keycode, Player, Setup, View, ANDROID};
use vnpak::Pak;
use vnrender::{to_light, Blend, Effect, IRect, Point, Quad, Renderer, Tex};

const SIZE: (f32, f32) = (1920.0, 1080.0);
/// Nothing nearer to the camera than this is seen.
const NEAR: f32 = 0.3;
/// How many lines ahead of the reader things are made ready.
const LINES_AHEAD: usize = 8;

/// A picture's size in pixels, pixels per unit, and the point it stands on.
#[derive(Debug, Clone, Copy, Deserialize)]
struct Pic {
    w: f32,
    h: f32,
    ppu: f32,
    pivot: [f32; 2],
}

/// What the engine reads from.
struct Files {
    pak: Pak,
    faces: Arc<Faces>,
}

impl Res for Files {
    fn read(&mut self, name: &str) -> Option<Vec<u8>> {
        self.pak.read(name)
    }
    fn advance(&mut self, font: &str, letter: char) -> f32 {
        self.faces.advance(font, letter)
    }
}

pub type Mat = [[f32; 3]; 3];

fn mul(a: &Mat, b: &Mat) -> Mat {
    let mut m = [[0.0; 3]; 3];
    for (i, row) in m.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    m
}

pub fn turn(m: &Mat, v: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}

/// Unity's angles in degrees: about z first, then x, then y.
pub fn rotation(deg: [f32; 3]) -> Mat {
    let [(sx, cx), (sy, cy), (sz, cz)] = deg.map(|d| d.to_radians().sin_cos());
    let x = [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]];
    let y = [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]];
    let z = [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]];
    mul(&mul(&y, &x), &z)
}

/// The camera, and where the picture is on the target.
struct Eye {
    at: [f32; 3],
    /// From the world to the camera.
    inv: Mat,
    /// Pixels for a slope of 1, and the middle of the picture.
    focal: f32,
    mid: [f32; 2],
}

/// A corner of something in the world.
#[derive(Clone, Copy)]
struct Corner {
    at: [f32; 3],
    uv: [f32; 2],
    color: [f32; 4],
}

impl Eye {
    fn new(at: [f32; 3], turned: [f32; 3], own: [f32; 3], fov: f32, view: View) -> Eye {
        let m = mul(&rotation(own), &rotation(turned));
        let inv = [0, 1, 2].map(|i| [m[0][i], m[1][i], m[2][i]]);
        let half = SIZE.1 / 2.0 * view.scale;
        Eye { at, inv, focal: half / (fov.to_radians() / 2.0).tan(), mid: [view.off.0 + SIZE.0 / 2.0 * view.scale, view.off.1 + half] }
    }

    fn distance(&self, p: [f32; 3]) -> f32 {
        (0..3).map(|k| (p[k] - self.at[k]).powi(2)).sum::<f32>().sqrt()
    }

    fn see(&self, c: &Corner) -> Corner {
        Corner { at: turn(&self.inv, [0, 1, 2].map(|k| c.at[k] - self.at[k])), ..*c }
    }

    fn point(&self, c: &Corner) -> Point {
        let k = self.focal / c.at[2];
        Point { at: [self.mid[0] + c.at[0] * k, self.mid[1] - c.at[1] * k, c.at[2]], uv: c.uv, color: c.color }
    }

    /// The part of a flat shape that is in front of the camera.
    fn shape(&self, corners: &[Corner]) -> Vec<Point> {
        let c: Vec<Corner> = corners.iter().map(|c| self.see(c)).collect();
        let mut out = Vec::new();
        for (i, a) in c.iter().enumerate() {
            let b = &c[(i + 1) % c.len()];
            if a.at[2] >= NEAR {
                out.push(self.point(a));
            }
            if (a.at[2] >= NEAR) != (b.at[2] >= NEAR) {
                let k = (NEAR - a.at[2]) / (b.at[2] - a.at[2]);
                let mix = |a: f32, b: f32| a + (b - a) * k;
                out.push(self.point(&Corner {
                    at: [mix(a.at[0], b.at[0]), mix(a.at[1], b.at[1]), NEAR],
                    uv: [mix(a.uv[0], b.uv[0]), mix(a.uv[1], b.uv[1])],
                    color: [0, 1, 2, 3].map(|i| mix(a.color[i], b.color[i])),
                }));
            }
        }
        out
    }
}

/// Something in the world, to be drawn from far to near.
enum Thing<'a> {
    Item(&'a Item),
    Figure(Figure),
    Fog([f32; 3], [f32; 3], Fog),
}

fn fog_effect(f: &Fog, time: f32) -> Effect {
    let c = f.color.map(to_light);
    Effect::Fog {
        color: [c[0], c[1], c[2]],
        density: f.density,
        haze: f.haze,
        noise_scale: f.noise_scale,
        rise: time * f.rise_speed,
        sway: (time * f.sway_speed).sin() * f.sway_amplitude,
        fade: [f.fade_bottom, f.fade_top],
    }
}

struct Scene {
    canvas: Canvas,
    pics: HashMap<String, Pic>,
    actors: Actors,
    ahead: Ahead,
    /// What was made ready for the coming lines. Asked for once, even if there is no room for it.
    readied: HashSet<String>,
    /// The stage, when it has to be worked on before it is shown, and a second one to work with.
    layers: Vec<(Tex, u32, u32)>,
}

struct Unistage {
    app: App,
    files: Files,
    scene: Scene,
    save: PathBuf,
    /// The sounds that were started, by number.
    playing: HashSet<u64>,
    sounds: HashMap<String, Arc<Vec<u8>>>,
    last: u64,
    paused: bool,
    typing: bool,
    script: Script,
}

/// The system's language, as the game counts them: Chinese, English, Japanese.
fn system_language() -> usize {
    match vnhost::language().as_deref() {
        Some("zh") => 0,
        Some("ja") => 2,
        _ => 1,
    }
}

pub fn run(sdl: &sdl2::Sdl, game: Game) -> Result<(), String> {
    let Game { mut pak, info, .. } = game;
    let title = info["title"].as_str().unwrap_or("vnport").to_string();
    let save = vnhost::save_dir(info["id"].as_str().unwrap_or(&title))?.join("save.json");
    let pics = serde_json::from_slice(&pak.read("pics.json").ok_or("no pics.json")?).map_err(|e| format!("pics.json: {e}"))?;
    let actors = Actors::new(&mut pak)?;
    let faces = Arc::new(Faces::load(&mut pak)?);
    let mut files = Files { faces: faces.clone(), pak };
    let touch = ANDROID || std::env::var("US_TOUCH").is_ok();
    let saved = std::fs::read(&save).ok();
    let app = App::new(&mut files, info["patch"].as_bool() == Some(true), saved.as_deref(), system_language(), touch)?;
    let window = app.settings.size;
    let mut host = Host::new(sdl, Setup { title, size: SIZE, window, fullscreen: ANDROID || app.settings.fullscreen, linear: true })?;
    let budget = if ANDROID { 256 << 20 } else { 768 << 20 };
    let mut p = Unistage {
        app,
        files,
        scene: Scene { canvas: Canvas::new(faces, budget), pics, actors, ahead: Ahead::new(), readied: HashSet::new(), layers: Vec::new() },
        save,
        playing: HashSet::new(),
        sounds: HashMap::new(),
        last: host.now(),
        paused: false,
        typing: false,
        script: Script::new(),
    };
    vnhost::run(&mut host, &mut p)
}

fn key(k: Keycode) -> Option<Key> {
    Some(match k {
        Keycode::Return | Keycode::KpEnter | Keycode::Space => Key::Enter,
        Keycode::Escape | Keycode::AcBack => Key::Back,
        Keycode::W | Keycode::Up => Key::Up,
        Keycode::S | Keycode::Down => Key::Down,
        Keycode::A | Keycode::Left => Key::Left,
        Keycode::D | Keycode::Right => Key::Right,
        Keycode::Q => Key::PreviousTab,
        Keycode::E => Key::NextTab,
        Keycode::LCtrl | Keycode::RCtrl => Key::Skip,
        Keycode::LAlt | Keycode::RAlt => Key::Auto,
        _ => return None,
    })
}

impl Unistage {
    fn save(&self) {
        write_file(&self.save, &self.app.save());
    }

    fn input(&mut self, h: &mut Host, e: Input) {
        let (app, files) = (&mut self.app, &mut self.files);
        match e {
            Input::Focus(on) => self.paused = !on && ANDROID,
            Input::Foreground => self.paused = false,
            Input::Background => {
                self.paused = true;
                self.save();
            }
            Input::Move { x, y, .. } => app.event(files, Event::Move(x, y)),
            Input::Down { button: Button::Left, x, y } => app.event(files, Event::Down(x, y)),
            Input::Up { button: Button::Left, x, y } => app.event(files, Event::Up(x, y)),
            Input::Up { button: Button::Right, .. } => app.event(files, Event::Key(Key::Back)),
            Input::Wheel { dy, .. } => app.event(files, Event::Wheel(dy)),
            Input::Text(s) => app.event(files, Event::Text(s)),
            Input::Key { key: Keycode::Backspace, .. } => app.event(files, Event::Erase),
            Input::Key { key: Keycode::Return, alt: true, repeat: false } if !ANDROID => {
                app.settings.fullscreen = !h.fullscreen();
                app.asks.push(Ask::Window(!h.fullscreen(), app.settings.size));
            }
            // While a name is typed, letters are letters.
            Input::Key { key: k, .. } if self.typing && !matches!(k, Keycode::Return | Keycode::KpEnter | Keycode::Escape | Keycode::AcBack) => {}
            Input::Key { key: k, repeat, .. } => {
                if let Some(k) = key(k).filter(|k| !repeat || matches!(k, Key::Up | Key::Down | Key::Left | Key::Right)) {
                    app.event(files, Event::Key(k));
                }
            }
            Input::KeyUp { key: k } => {
                if let Some(k) = key(k) {
                    app.event(files, Event::KeyUp(k));
                }
            }
            _ => {}
        }
    }

    fn asks(&mut self, h: &mut Host) -> Flow {
        for a in std::mem::take(&mut self.app.asks) {
            match a {
                Ask::Quit => {
                    self.save();
                    return Flow::Quit;
                }
                Ask::Save => self.save(),
                Ask::Window(full, (w, ht)) if !ANDROID => {
                    if full != h.fullscreen() {
                        h.set_fullscreen(full);
                    }
                    if !full {
                        let _ = h.r.window_mut().set_size(w, ht);
                    }
                }
                Ask::Window(..) => {}
                Ask::Type(Some(at)) => {
                    h.start_text(Some((at.x, at.y, at.w, at.h)));
                    self.typing = true;
                }
                Ask::Type(None) => {
                    h.stop_text();
                    self.typing = false;
                }
                Ask::Open(url) => vnhost::open_url(&url),
            }
        }
        Flow::Go
    }

    /// Bring the mixer in line with what the story plays.
    fn sound(&mut self, h: &Host) {
        let mut now = HashSet::new();
        let mut over = Vec::new();
        for s in self.app.play.sounds() {
            let (name, volume) = (s.serial.to_string(), s.volume() * self.app.settings.volume(&s.kind));
            now.insert(s.serial);
            if self.playing.insert(s.serial) {
                let file = s.file();
                let data = match self.sounds.get(&file) {
                    Some(d) => d.clone(),
                    None => match self.files.pak.read(&file) {
                        Some(d) => {
                            let d = Arc::new(d);
                            self.sounds.insert(file, d.clone());
                            d
                        }
                        None => {
                            vnhost::log(&format!("no {file}"));
                            over.push(s.serial);
                            continue;
                        }
                    },
                };
                audio::play(&h.mixer, &name, data, volume, 0.0, s.looped, 0);
            } else {
                audio::set_volume(&h.mixer, &name, volume);
                if !s.looped && !audio::state(&h.mixer, &name).0 {
                    over.push(s.serial);
                }
            }
        }
        let gone: Vec<u64> = self.playing.difference(&now).copied().collect();
        for serial in gone {
            audio::stop(&h.mixer, &serial.to_string(), 0);
            self.playing.remove(&serial);
        }
        for serial in over {
            self.app.play.sound_over(serial);
        }
        // Keep what plays now; the next scene's files are other ones.
        let used: HashSet<String> = self.app.play.sounds().iter().map(|s| s.file()).collect();
        self.sounds.retain(|k, _| used.contains(k));
        audio::gc(&h.mixer);
    }
}

impl Scene {
    /// Two textures of the window's size.
    fn layers(&mut self, r: &mut dyn Renderer) -> Option<[Tex; 2]> {
        let (w, h) = r.size();
        if self.layers.first().is_some_and(|l| (l.1, l.2) != (w, h)) {
            for l in self.layers.drain(..) {
                r.free(l.0);
            }
        }
        while self.layers.len() < 2 {
            self.layers.push((r.target(w, h)?, w, h));
        }
        Some([self.layers[0].0, self.layers[1].0])
    }

    /// How large a thing's picture is, and the size the stage gives it.
    fn frame(&self, i: &Item) -> Option<(Pic, [f32; 3])> {
        let p = *self.pics.get(&i.file)?;
        let mut scale = i.scale.now();
        if i.fitted {
            // Just larger than what the camera sees from its usual place.
            let tall = 80.0 * 30f32.to_radians().tan() + 1.0;
            let wide = 80.0 * 30f32.to_radians().tan() * (SIZE.0 / SIZE.1) + 1.0;
            scale = [(wide / (p.w / p.ppu)).max(tall / (p.h / p.ppu)); 3];
        }
        Some((p, scale))
    }

    fn sprite(&mut self, pen: &mut Pen, eye: &Eye, i: &Item) {
        let Some((p, scale)) = self.frame(i) else { return };
        let Some(img) = self.canvas.image(pen, &format!("pic/{}.png", i.file)) else { return };
        let (m, pos, a) = (rotation(i.rot.now()), i.pos.now(), i.alpha.now()[0].clamp(0.0, 1.0));
        let corners = [(0.0, 1.0), (1.0, 1.0), (1.0, 0.0), (0.0, 0.0)].map(|(u, v): (f32, f32)| {
            let at = turn(&m, [(u - p.pivot[0]) * p.w / p.ppu * scale[0], (v - p.pivot[1]) * p.h / p.ppu * scale[1], 0.0]);
            Corner { at: [0, 1, 2].map(|k| at[k] + pos[k]), uv: [u, 1.0 - v], color: [1.0, 1.0, 1.0, a] }
        });
        let points = eye.shape(&corners);
        let fan: Vec<u32> = (2..points.len() as u32).flat_map(|k| [0, k - 1, k]).collect();
        pen.r.mesh(Some(img.tex), &points, &fan, Blend::Alpha);
    }

    /// Prepare what the next lines show, a little in each frame.
    fn prepare(&mut self, r: &mut dyn Renderer, play: &Story, pak: &mut Pak) {
        match self.ahead.take() {
            Some(Made::Picture(name, pixels)) => drop(self.canvas.images.get(r, &name, || pixels)),
            Some(Made::Rig(file, rig)) => self.actors.keep_rig(file, rig),
            None => {}
        }
        if self.ahead.full() {
            return;
        }
        let mut wanted = HashSet::new();
        for (kind, file, skin) in play.ahead(LINES_AHEAD) {
            match kind {
                Kind::Character if !self.actors.has_rig(&file) => self.ahead.rig(pak, &file),
                Kind::Character => wanted.extend(self.actors.pages(&file, &skin)),
                _ => drop(wanted.insert(format!("pic/{file}.png"))),
            }
        }
        self.readied.retain(|p| wanted.contains(p));
        for p in wanted {
            if !self.ahead.full() && self.readied.insert(p.clone()) && self.canvas.images.peek(&p).is_none() {
                self.ahead.picture(pak, &p);
            }
        }
    }

    fn figure(&mut self, pen: &mut Pen, eye: &Eye, f: &Figure) {
        for c in &f.cloth {
            let Some(img) = self.canvas.image(pen, &c.page) else { continue };
            let seen: Vec<Corner> = c.points.iter().map(|&(at, uv, color)| eye.see(&Corner { at, uv, color })).collect();
            let points: Vec<Point> = seen.iter().map(|c| eye.point(c)).collect();
            if seen.iter().all(|c| c.at[2] >= NEAR) {
                pen.r.mesh(Some(img.tex), &points, &c.triangles, c.blend);
            }
        }
    }

    fn world(&mut self, pen: &mut Pen, stage: &Stage, look: &Look) {
        let (at, turned, own) = stage.view();
        let eye = Eye::new(at, turned, own, stage.camera.fov.now()[0], pen.view);
        let mut things: Vec<(f32, Thing)> = stage
            .items
            .iter()
            .filter(|i| matches!(i.kind, Kind::Background | Kind::Object | Kind::Character) && i.alpha.now()[0] > 0.0)
            .filter_map(|i| match i.kind {
                Kind::Character => self.actors.figure(i, stage).map(|f| (eye.distance(f.middle), Thing::Figure(f))),
                _ => Some((eye.distance(i.pos.now()), Thing::Item(i))),
            })
            .collect();
        if let Some((at, size, fog)) = look.back_fog {
            things.push((eye.distance(at), Thing::Fog(at, size, fog)));
        }
        things.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (_, t) in things {
            match t {
                Thing::Figure(f) => self.figure(pen, &eye, &f),
                Thing::Item(i) => self.sprite(pen, &eye, i),
                Thing::Fog(at, size, fog) => {
                    let area = [(-0.5, 0.5), (0.5, 0.5), (-0.5, -0.5), (0.5, -0.5)].map(|(x, y)| {
                        let local = [x * size[0], y * size[1]];
                        eye.see(&Corner { at: [at[0] + local[0], at[1] + local[1], at[2]], uv: local, color: [1.0; 4] })
                    });
                    if area.iter().all(|c| c.at[2] >= NEAR) {
                        pen.r.effect(&fog_effect(&fog, stage.time), None, Some(area.map(|c| eye.point(&c))));
                    }
                }
            }
        }
    }

    fn draw(&mut self, h: &mut Host, app: &App, pak: &mut Pak) {
        self.canvas.images.tick();
        let view = h.view();
        let r = h.r.as_mut();
        let stage = app.play.stage();
        let look = stage.look();
        let (blur, time) = (app.blur, stage.time);
        let split = look.aberration.filter(|a| a.intensity > 0.0);
        let layers = if blur > 0.0 || split.is_some() { self.layers(r) } else { None };
        r.set_target(layers.map(|l| l[0]));
        r.clear([0, 0, 0, 255]);
        let area = view.rect(0.0, 0.0, SIZE.0, SIZE.1);
        let mut load = |n: &str| pak.read(n);
        r.clip(Some(area));
        self.world(&mut Pen { r, view, load: &mut load }, stage, &look);
        // The whole picture, as corners for an effect.
        let whole = |uv: [[f32; 2]; 4]| {
            let (x, y, w, h) = (area.x as f32, area.y as f32, area.w as f32, area.h as f32);
            let at = [[x, y], [x + w, y], [x, y + h], [x + w, y + h]];
            Some([0, 1, 2, 3].map(|i| Point { at: [at[i][0], at[i][1], 1.0], uv: uv[i], color: [1.0; 4] }))
        };
        let unit = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];
        if let Some([a, b]) = layers {
            let (mut from, mut to) = (a, b);
            let mut pass = |r: &mut dyn Renderer, e: Effect| {
                r.set_target(Some(to));
                r.effect(&e, Some(from), None);
                std::mem::swap(&mut from, &mut to);
            };
            if let Some(s) = split {
                pass(r, Effect::Split { center: s.center, strength: s.intensity * 10.0, falloff: s.falloff });
            }
            for i in 0..if blur > 0.0 { 4 } else { 0 } {
                pass(r, Effect::Blur { offset: (i as f32 + 0.5) * blur * 1.5 * view.scale });
            }
            r.set_target(None);
            r.clear([0, 0, 0, 255]);
            let (w, ht) = r.size();
            r.draw(&Quad::new(from, IRect::new(0, 0, w as i32, ht as i32)));
        }
        r.clip(Some(area));
        if let Some(f) = look.front_fog.filter(|f| f.density > 0.0) {
            let wide = SIZE.0 / SIZE.1;
            r.effect(&fog_effect(&f, time), None, whole([[0.0, 1.0], [wide, 1.0], [0.0, 0.0], [wide, 0.0]]));
        }
        if let Some(e) = look.eyelids {
            r.effect(&Effect::Eyelids { upper: e.upper, lower: e.lower, meet: e.meet, curvature: e.curvature, softness: e.softness }, None, whole(unit));
        }
        if let Some(v) = look.vignette.filter(|v| v.intensity > 0.0) {
            let e = Effect::Vignette {
                center: v.center,
                color: [v.color[0], v.color[1], v.color[2]],
                intensity: v.intensity * 3.0,
                smoothness: v.smoothness * 5.0,
                aspect: if v.rounded { SIZE.0 / SIZE.1 } else { 1.0 },
            };
            r.effect(&e, None, whole(unit));
        }
        let mut pen = Pen { r, view, load: &mut load };
        self.pictures(&mut pen, stage);
        let nodes = app.ui.draw_order(&app.ui.roots);
        self.canvas.caret = app.caret;
        self.canvas.draw(&mut pen, &app.ui, &nodes, &|n| app.shown_on(n));
    }

    /// The full pictures, which are part of the interface.
    fn pictures(&mut self, pen: &mut Pen, stage: &Stage) {
        let mut list: Vec<&Item> = stage.items.iter().filter(|i| i.kind == Kind::Cg).collect();
        list.sort_by(|a, b| a.pos.target()[2].total_cmp(&b.pos.target()[2]));
        for i in list {
            let Some(p) = self.pics.get(&i.file).copied() else { continue };
            let Some(img) = self.canvas.image(pen, &format!("pic/{}.png", i.file)) else { continue };
            let (pos, scale, a) = (i.pos.now(), i.scale.now(), i.alpha.now()[0]);
            let k = 100.0 / p.ppu;
            let (w, h) = (p.w * k * scale[0], p.h * k * scale[1]);
            let at = pen.view.rect(SIZE.0 / 2.0 + pos[0] - w / 2.0, SIZE.1 / 2.0 - pos[1] - h / 2.0, w, h);
            pen.r.clip(Some(pen.view.rect(0.0, 0.0, SIZE.0, SIZE.1)));
            pen.r.draw(&Quad { angle: -i.rot.now()[2], ..Quad::new(img.tex, at).alpha((a.clamp(0.0, 1.0) * 255.0).round() as u8) });
        }
    }
}

impl Player for Unistage {
    fn frame(&mut self, h: &mut Host, input: Vec<Input>) -> Result<Flow, String> {
        for e in input {
            if e == Input::Quit {
                self.save();
                return Ok(Flow::Quit);
            }
            self.input(h, e);
        }
        let start = std::time::Instant::now();
        let now = h.now();
        let dt = ((now - self.last) as f32 / 1000.0).min(0.1);
        self.last = now;
        if self.paused {
            std::thread::sleep(std::time::Duration::from_millis(50));
            return Ok(Flow::Go);
        }
        if self.script.step(&mut self.app, &mut self.files) == Flow::Quit {
            return Ok(Flow::Quit);
        }
        self.app.update(&mut self.files, dt);
        if self.asks(h) == Flow::Quit {
            return Ok(Flow::Quit);
        }
        self.sound(h);
        self.scene.actors.update(self.app.play.stage(), &mut self.files.pak);
        self.scene.prepare(h.r.as_mut(), &self.app.play, &mut self.files.pak);
        self.scene.draw(h, &self.app, &mut self.files.pak);
        self.script.shoot(h);
        self.script.slowest = self.script.slowest.max(start.elapsed().as_secs_f32() * 1000.0);
        h.r.present();
        Ok(Flow::Go)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_camera_sees_what_unity_shows() {
        let view = View { scale: 1.0, off: (0.0, 0.0) };
        let c = |at| Corner { at, uv: [0.0; 2], color: [1.0; 4] };
        let see = |e: &Eye, at| {
            let p = e.shape(&[c(at)])[0].at;
            (p[0].round(), p[1].round(), p[2].round())
        };
        let e = Eye::new([0.0, 0.0, -10.0], [0.0; 3], [0.0; 3], 60.0, view);
        assert_eq!(see(&e, [0.0, 0.0, 30.0]), (960.0, 540.0, 40.0));
        // Half the height is 40 tan 30°.
        assert_eq!(see(&e, [0.0, 23.094, 30.0]), (960.0, 0.0, 40.0));
        // Turned to the right, things go left; turned down, they go up.
        let e = Eye::new([0.0; 3], [0.0; 3], [0.0, 10.0, 0.0], 60.0, view);
        assert!(see(&e, [0.0, 0.0, 30.0]).0 < 960.0);
        let e = Eye::new([0.0; 3], [0.0; 3], [10.0, 0.0, 0.0], 60.0, view);
        assert!(see(&e, [0.0, 0.0, 30.0]).1 < 540.0);
    }

    #[test]
    fn a_shape_is_cut_at_the_camera() {
        let e = Eye::new([0.0; 3], [0.0; 3], [0.0; 3], 60.0, View { scale: 1.0, off: (0.0, 0.0) });
        let c = [[-1.0, 0.0, -1.0], [-1.0, 0.0, 5.0], [1.0, 0.0, 5.0], [1.0, 0.0, -1.0]].map(|at| Corner { at, uv: [0.0; 2], color: [1.0; 4] });
        let p = e.shape(&c);
        assert_eq!(p.len(), 4);
        assert!(p.iter().all(|p| p.at[2] >= NEAR));
    }
}
