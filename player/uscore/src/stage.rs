// SPDX-License-Identifier: GPL-3.0-or-later
//! What stands on the stage: pictures, characters, lights, the camera and
//! effects. World units, x right, y up, z away from the camera.

use crate::anim::{near_angle, noise, stride, Curve, Ease, Moving};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Background,
    Object,
    /// An object that is no picture but does something, such as shake the camera.
    Effect,
    /// A full picture over the stage, in the interface's units.
    Cg,
    Character,
}

impl Kind {
    pub fn of(keyword: &str, key: &str) -> Option<Kind> {
        Some(match keyword {
            "背景" => Kind::Background,
            "物件" if key.ends_with(".prefab") => Kind::Effect,
            "物件" => Kind::Object,
            "CG" => Kind::Cg,
            "立繪" => Kind::Character,
            _ => return None,
        })
    }
}

/// A script's name for a file, as the pack has it.
pub fn file_key(kind: Kind, key: &str) -> String {
    let key = key.replace('\\', "/").to_lowercase();
    let stem = |s: &str| s.rsplit_once('.').map_or(s, |x| x.0).to_string();
    match kind {
        Kind::Background => format!("bg/{}", stem(&key)),
        Kind::Object => format!("object/{}", stem(&key)),
        Kind::Cg => format!("cg/{}", stem(&key)),
        Kind::Character => key.strip_suffix("_skeletondata.asset").unwrap_or(&key).to_string(),
        Kind::Effect => key,
    }
}

/// An animation a character plays on one of its tracks.
#[derive(Debug, Clone, PartialEq)]
pub struct Play {
    pub name: String,
    /// Tells apart two orders to play the same thing.
    pub serial: u64,
}

#[derive(Debug, Clone)]
pub struct Item {
    pub kind: Kind,
    pub key: String,
    /// Its name in the pack.
    pub file: String,
    pub pos: Moving<3>,
    /// Degrees.
    pub rot: Moving<3>,
    pub scale: Moving<3>,
    /// The size comes from the picture (a background covers the view) until the script gives one.
    pub fitted: bool,
    pub alpha: Moving<1>,
    pub closing: bool,
    pub skin: String,
    pub plays: BTreeMap<usize, Play>,
    pub fx: Vec<Fx>,
    pub once: bool,
}

/// A place given for something that is not on the stage yet.
#[derive(Debug, Clone, Default)]
struct Preset {
    pos: Option<[f32; 3]>,
    rot: Option<[f32; 3]>,
    scale: Option<[f32; 3]>,
}

/// One script of an effect prefab (fx.json).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Part {
    #[serde(rename = "type")]
    pub kind: String,
    pub at: [f32; 3],
    pub scale: [f32; 3],
    amplitude: [f32; 3],
    frequency: f32,
    one_shot_curve: Curve,
    one_shot_seconds: f32,
    angles: [f32; 3],
    curve_x: Curve,
    curve_y: Curve,
    curve_z: Curve,
    seconds: f32,
    step_seconds: f32,
    bob_amplitude: f32,
    sway_amplitude: f32,
    tilt_angle: f32,
    push_distance: f32,
    upper_curve: Curve,
    lower_curve: Curve,
    meet_height: f32,
    curvature: f32,
    softness: f32,
    volume: Volume,
    material: Option<Mist>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Volume {
    #[serde(rename = "Vignette")]
    vignette: Option<Vignette>,
    #[serde(rename = "CenterChromaticAberration")]
    aberration: Option<Aberration>,
    #[serde(rename = "FrontSteamFog")]
    fog: Option<Fog>,
}

/// Darkens or colours the picture's edges.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(default)]
pub struct Vignette {
    /// Linear light.
    pub color: [f32; 4],
    pub center: [f32; 2],
    pub intensity: f32,
    pub smoothness: f32,
    #[serde(deserialize_with = "number_flag")]
    pub rounded: bool,
}

impl Default for Vignette {
    fn default() -> Vignette {
        Vignette { color: [0.0, 0.0, 0.0, 1.0], center: [0.5, 0.5], intensity: 0.0, smoothness: 0.2, rounded: false }
    }
}

fn number_flag<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Bool(b) => b,
        v => v.as_f64().unwrap_or(0.0) != 0.0,
    })
}

/// Pulls red and blue apart, more so far from the centre.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Aberration {
    pub intensity: f32,
    pub center: [f32; 2],
    pub falloff: f32,
}

impl Default for Aberration {
    fn default() -> Aberration {
        Aberration { intensity: 0.0, center: [0.5, 0.5], falloff: 2.0 }
    }
}

/// Drifting steam, over the picture or on a surface in the world.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Fog {
    pub color: [f32; 4],
    pub density: f32,
    pub haze: f32,
    pub noise_scale: f32,
    pub rise_speed: f32,
    pub sway_amplitude: f32,
    pub sway_speed: f32,
    pub fade_bottom: f32,
    pub fade_top: f32,
}

/// The same numbers under a material's names.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(default)]
struct Mist {
    #[serde(rename = "_Color")]
    color: [f32; 4],
    #[serde(rename = "_Density")]
    density: f32,
    #[serde(rename = "_Haze")]
    haze: f32,
    #[serde(rename = "_NoiseScale")]
    noise_scale: f32,
    #[serde(rename = "_RiseSpeed")]
    rise_speed: f32,
    #[serde(rename = "_SwayAmplitude")]
    sway_amplitude: f32,
    #[serde(rename = "_SwaySpeed")]
    sway_speed: f32,
    #[serde(rename = "_FadeBottom")]
    fade_bottom: f32,
    #[serde(rename = "_FadeTop")]
    fade_top: f32,
}

/// Eyelids that close over the view. `upper` and `lower` are how far each is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Eyelids {
    pub upper: f32,
    pub lower: f32,
    pub meet: f32,
    pub curvature: f32,
    pub softness: f32,
}

/// An effect at work.
#[derive(Debug, Clone)]
pub struct Fx {
    part: Arc<Part>,
    once: bool,
    at: f32,
    seed: [f32; 3],
}

impl Fx {
    /// How long it goes on when it is shown once.
    fn length(&self) -> f32 {
        let p = &self.part;
        match p.kind.as_str() {
            "CameraRotateEffectObject" => p.seconds,
            "CameraResetEffectObject" | "CameraWalkEffectObject" | "MaterialEffectObject" => 0.0,
            // Screens stay until the player closes them.
            "PlayerNameInputObject" | "WishlistObject" => f32::INFINITY,
            _ => p.one_shot_seconds,
        }
    }

    /// Where the camera is moved and how it is turned, for a weight of 1.
    fn camera(&self) -> ([f32; 3], [f32; 3]) {
        let p = &self.part;
        let still = [0.0; 3];
        match p.kind.as_str() {
            "CameraShakeEffectObject" if self.once => {
                let k = p.one_shot_curve.at(self.at / p.one_shot_seconds.max(1e-3));
                (p.amplitude.map(|a| a * k), still)
            }
            "CameraShakeEffectObject" => {
                let n = |i: usize| (noise(self.seed[i], self.at * p.frequency) * 2.0 - 1.0) * p.amplitude[i];
                ([n(0), n(1), n(2)], still)
            }
            "CameraRotateEffectObject" => {
                let k = self.at / p.seconds.max(1e-3);
                let k = if self.once { k.min(1.0) } else { k.fract() };
                (still, [p.angles[0] * p.curve_x.at(k), p.angles[1] * p.curve_y.at(k), p.angles[2] * p.curve_z.at(k)])
            }
            "CameraWalkEffectObject" if !self.once && p.step_seconds > 0.0 => {
                let steps = self.at / p.step_seconds;
                let (i, f) = (steps.floor(), steps.fract());
                // Each step is a little longer or shorter than the last.
                let size = |i: f32| 0.85 + 0.3 * noise(i * 1.37 + self.seed[0], 0.5);
                let k = f * f * (3.0 - 2.0 * f);
                let size = size(i) + (size(i + 1.0) - size(i)) * k;
                let side = if i as i64 % 2 == 0 { 1.0 } else { -1.0 } * (f * std::f32::consts::PI).sin() * size;
                let bob = -(f * std::f32::consts::TAU).cos() * p.bob_amplitude * size;
                ([side * p.sway_amplitude, bob, p.push_distance], [0.0, 0.0, side * p.tilt_angle])
            }
            _ => (still, still),
        }
    }
}

/// Everything the effects do to the picture now.
#[derive(Debug, Clone, Default)]
pub struct Look {
    pub vignette: Option<Vignette>,
    pub aberration: Option<Aberration>,
    pub front_fog: Option<Fog>,
    /// Steam in the world: its middle, its size, and how it looks.
    pub back_fog: Option<([f32; 3], [f32; 3], Fog)>,
    pub eyelids: Option<Eyelids>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lamp {
    Directional,
    Point,
    Spot,
}

#[derive(Debug, Clone)]
pub struct Light {
    pub name: String,
    pub lamp: Lamp,
    /// sRGB.
    pub color: Moving<3>,
    pub intensity: Moving<1>,
    pub pos: Moving<3>,
    pub rot: Moving<3>,
    pub range: Moving<1>,
    /// Inner and outer angle in degrees.
    pub cone: Moving<2>,
    closing: bool,
}

impl Light {
    fn new(name: &str, lamp: Lamp, color: [f32; 3], intensity: f32) -> Light {
        Light {
            name: name.into(),
            lamp,
            color: Moving::new(color),
            intensity: Moving::new([intensity]),
            pos: Moving::new([0.0; 3]),
            rot: Moving::new([0.0; 3]),
            range: Moving::new([10.0]),
            cone: Moving::new([21.8021, 30.0]),
            closing: false,
        }
    }
    fn busy(&self) -> bool {
        self.color.busy() || self.intensity.busy() || self.pos.busy() || self.rot.busy() || self.range.busy() || self.cone.busy()
    }
}

/// "#RRGGBB" as 0 to 1.
pub fn color(hex: &str) -> Option<[f32; 3]> {
    let n = u32::from_str_radix(hex.strip_prefix('#')?.get(..6)?, 16).ok()?;
    Some([n >> 16, n >> 8, n].map(|c| (c & 255) as f32 / 255.0))
}

#[derive(Debug, Clone)]
pub struct Camera {
    pub pos: Moving<3>,
    pub rot: Moving<3>,
    pub fov: Moving<1>,
}

/// A colour over the stage.
#[derive(Debug, Clone)]
pub struct Curtain {
    pub color: [f32; 3],
    toggle: Moving<1>,
    fade: Moving<1>,
}

impl Curtain {
    pub fn alpha(&self) -> f32 {
        self.toggle.now()[0] * self.fade.now()[0]
    }
}

#[derive(Debug, Clone)]
pub struct Stage {
    pub items: Vec<Item>,
    presets: HashMap<(Kind, String), Preset>,
    pub lights: Vec<Light>,
    pub camera: Camera,
    pub curtain: Curtain,
    /// Seconds the stage has been running, for drifting things.
    pub time: f32,
    serial: u64,
}

/// What the script can move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part3 {
    Position,
    Rotation,
    Scale,
}

impl Default for Stage {
    fn default() -> Stage {
        Stage {
            items: Vec::new(),
            presets: HashMap::new(),
            lights: vec![Light::new("主光源", Lamp::Directional, [1.0; 3], 1.0)],
            camera: Camera { pos: Moving::new([0.0, 0.0, -10.0]), rot: Moving::new([0.0; 3]), fov: Moving::new([60.0]) },
            curtain: Curtain { color: [0.0; 3], toggle: Moving::new([0.0]), fade: Moving::new([1.0]) },
            time: 0.0,
            serial: 0,
        }
    }
}

impl Stage {
    pub fn find(&self, kind: Kind, key: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.kind == kind && i.key == key && !i.closing)
    }
    fn find_mut(&mut self, kind: Kind, key: &str) -> Option<&mut Item> {
        self.items.iter_mut().find(|i| i.kind == kind && i.key == key && !i.closing)
    }
    fn serial(&mut self) -> u64 {
        self.serial += 1;
        self.serial
    }

    /// Put something on the stage. Nothing happens if it is there already.
    pub fn show(&mut self, kind: Kind, key: &str, alpha: (f32, f32), secs: f32, parts: &[Arc<Part>], once: bool) {
        if self.find(kind, key).is_some() {
            return;
        }
        self.items.retain(|i| !(i.kind == kind && i.key == key));
        let p = self.presets.remove(&(kind, key.to_string())).unwrap_or_default();
        let place = match kind {
            Kind::Background => [0.0, 0.0, 30.0],
            Kind::Character => [0.0, -20.0, 10.0],
            _ => [0.0; 3],
        };
        let seed = self.serial() as f32;
        let mut item = Item {
            kind,
            key: key.into(),
            file: file_key(kind, key),
            pos: Moving::new(p.pos.unwrap_or(place)),
            rot: Moving::new(p.rot.unwrap_or_default()),
            scale: Moving::new(p.scale.unwrap_or(if kind == Kind::Character { [0.7; 3] } else { [1.0; 3] })),
            fitted: kind == Kind::Background && p.scale.is_none(),
            alpha: Moving::new([alpha.0]),
            closing: false,
            skin: "default".into(),
            plays: BTreeMap::new(),
            fx: parts.iter().map(|part| Fx { part: part.clone(), once, at: 0.0, seed: [seed * 7.31, seed * 3.17 + 11.0, seed * 5.71 + 23.0] }).collect(),
            once,
        };
        if alpha.0 != alpha.1 {
            item.alpha.go([alpha.1], secs, Ease::OutQuad);
        }
        if parts.iter().any(|p| p.kind == "CameraResetEffectObject") {
            // Whatever moves the camera now starts over.
            for fx in self.items.iter_mut().flat_map(|i| &mut i.fx).filter(|f| f.part.kind.starts_with("Camera")) {
                fx.at = 0.0;
            }
        }
        self.items.push(item);
    }

    pub fn hide(&mut self, kind: Kind, key: &str, secs: f32) {
        if let Some(i) = self.find_mut(kind, key) {
            i.closing = true;
            i.alpha.go([0.0], secs, Ease::OutQuad);
        }
        self.drop_closed();
    }

    /// Dress a character and set it going on one track.
    pub fn play(&mut self, key: &str, skin: &str, track: usize, animation: &str) {
        let serial = self.serial();
        if let Some(i) = self.find_mut(Kind::Character, key) {
            if !skin.is_empty() {
                i.skin = skin.into();
            }
            if !animation.is_empty() {
                i.plays.insert(track, Play { name: animation.into(), serial });
            }
        }
    }

    pub fn fade(&mut self, kind: Kind, key: &str, alpha: f32, secs: f32) {
        if let Some(i) = self.find_mut(kind, key) {
            i.alpha.go([alpha], secs, Ease::OutQuad);
        }
    }

    pub fn shift(&mut self, kind: Kind, key: &str, part: Part3, to: [f32; 3], secs: f32) {
        let Some(i) = self.find_mut(kind, key) else {
            let p = self.presets.entry((kind, key.into())).or_default();
            match part {
                Part3::Position => p.pos = Some(to),
                Part3::Rotation => p.rot = Some(to),
                Part3::Scale => p.scale = Some(to),
            }
            return;
        };
        match part {
            Part3::Position if kind == Kind::Character => {
                let path = stride(i.pos.now(), to, secs);
                i.pos.go(to, secs, path);
            }
            Part3::Position => i.pos.go(to, secs, Ease::OutQuad),
            Part3::Rotation => turn(&mut i.rot, to, secs),
            Part3::Scale => {
                i.fitted = false;
                i.scale.go(to, secs, Ease::OutQuad);
            }
        }
    }

    /// Whether a part of something is still on its way.
    pub fn moving(&self, kind: Kind, key: &str, part: Part3) -> bool {
        self.find(kind, key).is_some_and(|i| match part {
            Part3::Position => i.pos.busy(),
            Part3::Rotation => i.rot.busy(),
            Part3::Scale => i.scale.busy(),
        })
    }
    /// Whether it is still appearing or going away.
    pub fn fading(&self, kind: Kind, key: &str) -> bool {
        self.items.iter().any(|i| i.kind == kind && i.key == key && i.alpha.busy())
    }
    pub fn present(&self, kind: Kind, key: &str) -> bool {
        self.items.iter().any(|i| i.kind == kind && i.key == key)
    }

    pub fn light_on(&mut self, name: &str, lamp: Lamp, color: [f32; 3], intensity: (f32, f32), secs: f32) {
        self.lights.retain(|l| l.name != name);
        let mut l = Light::new(name, lamp, color, intensity.0);
        l.intensity.go([intensity.1], secs, Ease::OutQuad);
        self.lights.push(l);
    }
    pub fn light_off(&mut self, name: &str, secs: f32) {
        if let Some(l) = self.light(name) {
            l.closing = true;
            l.intensity.go([0.0], secs, Ease::OutQuad);
        }
        self.drop_closed();
    }
    pub fn light(&mut self, name: &str) -> Option<&mut Light> {
        self.lights.iter_mut().find(|l| l.name == name && !l.closing)
    }
    pub fn light_moving(&self, name: &str) -> bool {
        self.lights.iter().any(|l| l.name == name && l.busy())
    }

    pub fn curtain_on(&mut self, color: [f32; 3], start: f32, target: f32, secs: f32) {
        self.curtain.color = color;
        self.curtain.fade.set([1.0]);
        self.curtain.toggle.set([start]);
        self.curtain.toggle.go([target], secs, Ease::OutQuad);
    }
    pub fn curtain_off(&mut self, secs: f32) {
        self.curtain.toggle.go([0.0], secs, Ease::OutQuad);
    }
    pub fn curtain_fade(&mut self, alpha: f32, secs: f32) {
        self.curtain.fade.go([alpha], secs, Ease::OutQuad);
    }
    pub fn curtain_moving(&self) -> bool {
        self.curtain.toggle.busy() || self.curtain.fade.busy()
    }

    pub fn turn_camera(&mut self, to: [f32; 3], secs: f32) {
        turn(&mut self.camera.rot, to, secs);
    }

    fn drop_closed(&mut self) {
        self.items.retain(|i| !(i.closing && !i.alpha.busy()));
        self.lights.retain(|l| !(l.closing && !l.intensity.busy()));
    }

    pub fn step(&mut self, dt: f32) {
        self.time += dt;
        for i in &mut self.items {
            i.pos.step(dt);
            i.rot.step(dt);
            i.scale.step(dt);
            i.alpha.step(dt);
            for f in &mut i.fx {
                f.at += dt;
            }
            if i.once && !i.fx.is_empty() && i.fx.iter().all(|f| f.at >= f.length()) {
                i.closing = true;
                i.alpha.settle();
            }
        }
        for l in &mut self.lights {
            l.color.step(dt);
            l.intensity.step(dt);
            l.pos.step(dt);
            l.rot.step(dt);
            l.range.step(dt);
            l.cone.step(dt);
        }
        self.camera.pos.step(dt);
        self.camera.rot.step(dt);
        self.camera.fov.step(dt);
        self.curtain.toggle.step(dt);
        self.curtain.fade.step(dt);
        self.drop_closed();
    }

    /// Finish every movement, as a saved stage is.
    pub fn settle(&mut self) {
        for i in &mut self.items {
            i.pos.settle();
            i.rot.settle();
            i.scale.settle();
            i.alpha.settle();
        }
        for l in &mut self.lights {
            l.color.settle();
            l.intensity.settle();
            l.pos.settle();
            l.rot.settle();
            l.range.settle();
            l.cone.settle();
        }
        self.camera.pos.settle();
        self.camera.rot.settle();
        self.camera.fov.settle();
        self.curtain.toggle.settle();
        self.curtain.fade.settle();
        self.items.retain(|i| !i.closing && !i.once);
        self.drop_closed();
    }

    /// The camera's place and turns: its own, and what the effects add.
    pub fn view(&self) -> ([f32; 3], [f32; 3], [f32; 3]) {
        let (mut at, mut turned) = (self.camera.pos.now(), [0.0; 3]);
        for i in self.items.iter().filter(|i| i.kind == Kind::Effect) {
            let w = i.alpha.now()[0];
            for f in &i.fx {
                let (o, r) = f.camera();
                for k in 0..3 {
                    at[k] += o[k] * w;
                    turned[k] += r[k] * w;
                }
            }
        }
        (at, turned, self.camera.rot.now())
    }

    pub fn look(&self) -> Look {
        let mut look = Look::default();
        let mix = |a: f32, b: f32, w: f32| a + (b - a) * w;
        for i in self.items.iter().filter(|i| i.kind == Kind::Effect) {
            let alpha = i.alpha.now()[0].clamp(0.0, 1.0);
            for f in &i.fx {
                let p = &f.part;
                let w = if f.once { p.one_shot_curve.at(f.at / p.one_shot_seconds.max(1e-3)).clamp(0.0, 1.0) * alpha } else { alpha };
                if w <= 0.0 {
                    continue;
                }
                if let Some(v) = &p.volume.vignette {
                    let old = look.vignette.unwrap_or_default();
                    look.vignette = Some(Vignette {
                        color: [0, 1, 2, 3].map(|k| mix(old.color[k], v.color[k], w)),
                        center: [0, 1].map(|k| mix(old.center[k], v.center[k], w)),
                        intensity: mix(old.intensity, v.intensity, w),
                        smoothness: mix(old.smoothness, v.smoothness, w),
                        rounded: v.rounded || old.rounded,
                    });
                }
                if let Some(v) = &p.volume.aberration {
                    let old = look.aberration.unwrap_or_default();
                    look.aberration = Some(Aberration {
                        intensity: mix(old.intensity, v.intensity, w),
                        center: [0, 1].map(|k| mix(old.center[k], v.center[k], w)),
                        falloff: mix(old.falloff, v.falloff, w),
                    });
                }
                if let Some(v) = &p.volume.fog {
                    look.front_fog = Some(Fog { density: v.density * w, ..*v });
                }
                if let Some(m) = &p.material {
                    let fog = Fog {
                        color: m.color,
                        density: m.density * w,
                        haze: m.haze,
                        noise_scale: m.noise_scale,
                        rise_speed: m.rise_speed,
                        sway_amplitude: m.sway_amplitude,
                        sway_speed: m.sway_speed,
                        fade_bottom: m.fade_bottom,
                        fade_top: m.fade_top,
                    };
                    look.back_fog = Some((p.at, p.scale, fog));
                }
                if p.kind == "EyelidEffectObject" {
                    look.eyelids = Some(Eyelids { upper: p.upper_curve.at(w), lower: p.lower_curve.at(w), meet: p.meet_height, curvature: p.curvature, softness: p.softness });
                }
            }
        }
        look
    }

    /// The effect item that is a screen for the player, such as the name entry.
    pub fn screen(&self, kind: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.fx.iter().any(|f| f.part.kind == kind))
    }
}

/// Turn the short way round.
fn turn(m: &mut Moving<3>, to: [f32; 3], secs: f32) {
    if secs > 0.0 {
        let now = m.now();
        m.go([0, 1, 2].map(|i| near_angle(now[i], to[i])), secs, Ease::OutQuad);
    } else {
        m.set(to);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_given_early_counts_later() {
        let mut s = Stage::default();
        s.shift(Kind::Background, "a.png", Part3::Scale, [2.0; 3], 0.0);
        s.show(Kind::Background, "a.png", (0.0, 1.0), 0.5, &[], false);
        let i = s.find(Kind::Background, "a.png").unwrap();
        assert_eq!((i.scale.now(), i.fitted, i.file.as_str()), ([2.0; 3], false, "bg/a"));
        assert!(s.fading(Kind::Background, "a.png"));
        s.hide(Kind::Background, "a.png", 0.5);
        assert!(s.present(Kind::Background, "a.png"));
        s.step(1.0);
        assert!(!s.present(Kind::Background, "a.png"));
    }

    #[test]
    fn an_effect_shown_once_ends_by_itself() {
        let part: Part = serde_json::from_str(
            r#"{"type":"CameraShakeEffectObject","amplitude":[1,0,0],"frequency":10,"oneShotCurve":[[0,0,0,0],[0.5,1,0,0],[1,0,0,0]],"oneShotSeconds":0.4}"#,
        )
        .unwrap();
        let mut s = Stage::default();
        s.show(Kind::Effect, "x.prefab", (1.0, 1.0), 0.0, &[Arc::new(part)], true);
        s.step(0.2);
        assert!((s.view().0[0] - 1.0).abs() < 1e-5);
        s.step(0.3);
        assert!(!s.present(Kind::Effect, "x.prefab"));
    }

    #[test]
    fn colours() {
        assert_eq!(color("#FF0000"), Some([1.0, 0.0, 0.0]));
        assert_eq!(color("red"), None);
    }
}
