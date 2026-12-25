// SPDX-License-Identifier: GPL-3.0-or-later
//! The characters on Unistage's stage: which animations they play, and the
//! light that falls on them.

use crate::us::{rotation, turn, Mat};
use crate::us_ahead::read_rig;
use uscore::stage::{Item, Kind, Lamp, Stage};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use vnpak::Pak;
use vnrender::{to_light, Blend};
use vnspine::{Puppet, Rig};

/// How the game sets a character up.
#[derive(Deserialize)]
struct Setup {
    /// Units for a point of its drawing.
    scale: f32,
    /// Seconds from one animation to the next.
    mix: f32,
}

struct Actor {
    file: String,
    puppet: Puppet,
    scale: f32,
    mix: f32,
    skin: String,
    /// The orders its tracks follow.
    orders: BTreeMap<usize, u64>,
    at: [f32; 3],
}

/// Triangles in the world.
pub struct Cloth {
    /// The picture they are cut from.
    pub page: String,
    pub blend: Blend,
    pub points: Vec<([f32; 3], [f32; 2], [f32; 4])>,
    pub triangles: Vec<u32>,
}

/// A character, ready to be drawn.
pub struct Figure {
    /// What its distance is measured to.
    pub middle: [f32; 3],
    pub cloth: Vec<Cloth>,
}

pub struct Actors {
    setups: HashMap<String, Setup>,
    rigs: HashMap<String, Option<Arc<Rig>>>,
    list: HashMap<String, Actor>,
    time: f32,
}

/// Where the pack has a page of a character's atlas.
fn page_file(file: &str, page: &str) -> String {
    let dir = file.rsplit_once('/').map_or(String::new(), |d| format!("{}/", d.0));
    format!("spine/{dir}{}", page.to_lowercase())
}

impl Actors {
    pub fn new(pak: &mut Pak) -> Result<Actors, String> {
        let setups = serde_json::from_slice(&pak.read("spine.json").ok_or("no spine.json")?).map_err(|e| format!("spine.json: {e}"))?;
        Ok(Actors { setups, rigs: HashMap::new(), list: HashMap::new(), time: 0.0 })
    }

    fn rig(&mut self, pak: &mut Pak, file: &str) -> Option<Arc<Rig>> {
        if let Some(r) = self.rigs.get(file) {
            return r.clone();
        }
        let r = match (pak.read(&format!("spine/{file}.json")), pak.read(&format!("spine/{file}.atlas"))) {
            (Some(json), Some(atlas)) => read_rig(&json, &atlas, file),
            _ => {
                vnhost::log(&format!("no character {file} in the pack"));
                None
            }
        };
        self.rigs.insert(file.to_string(), r.clone());
        r
    }

    pub fn has_rig(&self, file: &str) -> bool {
        self.rigs.contains_key(file)
    }

    pub fn keep_rig(&mut self, file: String, rig: Option<Arc<Rig>>) {
        self.rigs.insert(file, rig);
    }

    /// The pictures a character needs in a skin.
    pub fn pages(&self, file: &str, skin: &str) -> Vec<String> {
        let Some(Some(rig)) = self.rigs.get(file) else { return Vec::new() };
        rig.pages_of(skin).into_iter().map(|p| page_file(file, &rig.pages[p])).collect()
    }

    /// Bring the characters in line with the stage and let its time pass for them.
    pub fn update(&mut self, stage: &Stage, pak: &mut Pak) {
        // The stage's clock goes back when the story does.
        let dt = (stage.time - self.time).clamp(0.0, 0.1);
        self.time = stage.time;
        let here = |key: &str| stage.items.iter().any(|i| i.kind == Kind::Character && i.key == key);
        self.list.retain(|k, _| here(k));
        for i in stage.items.iter().filter(|i| i.kind == Kind::Character) {
            if self.list.get(&i.key).is_none_or(|a| a.file != i.file) {
                let Some(rig) = self.rig(pak, &i.file) else { continue };
                let (scale, mix) = self.setups.get(&i.file).map_or((0.01, 0.2), |s| (s.scale, s.mix));
                let puppet = Puppet::new(rig);
                let a = Actor { file: i.file.clone(), puppet, scale, mix, skin: String::new(), orders: BTreeMap::new(), at: i.pos.now() };
                self.list.insert(i.key.clone(), a);
            }
            if let Some(a) = self.list.get_mut(&i.key) {
                a.follow(i);
                a.puppet.update(dt);
            }
        }
    }

    pub fn figure(&self, i: &Item, stage: &Stage) -> Option<Figure> {
        let a = self.list.get(&i.key)?;
        let (m, pos, size) = (rotation(i.rot.now()), i.pos.now(), i.scale.now().map(|s| s * a.scale));
        let front = turn(&m, [0.0, 0.0, -1.0]);
        let lamps: Vec<Beam> = stage.lights.iter().map(Beam::new).filter(|b| b.color != [0.0; 3]).take(5).collect();
        let alpha = i.alpha.now()[0].clamp(0.0, 1.0);
        let (mut low, mut high) = ([f32::MAX; 3], [f32::MIN; 3]);
        let mut cloth = Vec::new();
        for p in a.puppet.patches() {
            let lit = matches!(p.blend, vnspine::Blend::Normal | vnspine::Blend::Add);
            let points = p
                .points
                .iter()
                .map(|c| {
                    let local = turn(&m, [c.at[0] * size[0], c.at[1] * size[1], 0.0]);
                    let at = [0, 1, 2].map(|k| local[k] + pos[k]);
                    for k in 0..3 {
                        (low[k], high[k]) = (low[k].min(at[k]), high[k].max(at[k]));
                    }
                    let a = c.color[3] * alpha;
                    let light = if lit { shine(&lamps, at, front) } else { [1.0; 3] };
                    let rgb = [0, 1, 2].map(|k| to_light(c.color[k] * a) * light[k]);
                    let cover = if p.blend == vnspine::Blend::Add { 0.0 } else { a };
                    (at, c.uv, [rgb[0], rgb[1], rgb[2], cover])
                })
                .collect();
            let blend = match p.blend {
                vnspine::Blend::Normal | vnspine::Blend::Add => Blend::Premul,
                vnspine::Blend::Multiply => Blend::Multiply,
                vnspine::Blend::Screen => Blend::Screen,
            };
            let page = page_file(&i.file, &a.puppet.rig().pages[p.page]);
            cloth.push(Cloth { page, blend, points, triangles: p.triangles });
        }
        (!cloth.is_empty()).then(|| Figure { middle: [0, 1, 2].map(|k| (low[k] + high[k]) / 2.0), cloth })
    }
}

impl Actor {
    fn follow(&mut self, i: &Item) {
        if self.skin != i.skin {
            self.skin = i.skin.clone();
            if !self.puppet.wear(&self.skin) {
                self.puppet.wear("default");
            }
        }
        let gone: Vec<usize> = self.orders.keys().filter(|t| !i.plays.contains_key(t)).copied().collect();
        for t in gone {
            self.orders.remove(&t);
            self.puppet.stop(t);
        }
        for (&track, play) in &i.plays {
            if self.orders.insert(track, play.serial) != Some(play.serial) && !self.play(track, &play.name) && !(track == 0 && self.play(0, "idle")) {
                self.puppet.stop(track);
            }
        }
        if self.puppet.playing(0).is_none() {
            self.play(0, "idle");
        }
        // What hangs loose stays behind when the character moves.
        let (to, size) = (i.pos.now(), i.scale.now());
        if to != self.at && size[0] != 0.0 && size[1] != 0.0 {
            self.puppet.carry([(to[0] - self.at[0]) / (size[0] * self.scale), (to[1] - self.at[1]) / (size[1] * self.scale)]);
            self.at = to;
        }
    }

    fn play(&mut self, track: usize, name: &str) -> bool {
        // Nobody is seen getting up from standing still.
        let fade = if self.puppet.playing(track) == Some("idle") { 0.0 } else { self.mix };
        self.puppet.play(track, name, true, fade)
    }
}

/// A light, with what does not depend on where it falls.
struct Beam {
    lamp: Lamp,
    color: [f32; 3],
    at: [f32; 3],
    /// Where it comes from: against the way it shines.
    back: [f32; 3],
    range: f32,
    /// Turns the cosine of an angle into brightness.
    cone: [f32; 2],
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

impl Beam {
    fn new(l: &uscore::stage::Light) -> Beam {
        let m: Mat = rotation(l.rot.now());
        let k = l.intensity.now()[0].max(0.0);
        let [inner, outer] = l.cone.now().map(|a| (a.to_radians() / 2.0).cos());
        let sharp = 1.0 / (inner - outer).max(0.001);
        Beam {
            lamp: l.lamp,
            color: l.color.now().map(|c| to_light(c) * k),
            at: l.pos.now(),
            back: turn(&m, [0.0, 0.0, -1.0]),
            range: l.range.now()[0].max(1e-3),
            cone: [sharp, -outer * sharp],
        }
    }

    fn on(&self, at: [f32; 3], front: [f32; 3]) -> f32 {
        if self.lamp == Lamp::Directional {
            return dot(front, self.back).max(0.0);
        }
        let way = [0, 1, 2].map(|k| self.at[k] - at[k]);
        let d2 = dot(way, way).max(6.1e-5);
        let way = way.map(|v| v / d2.sqrt());
        // As one over the square of the distance, but nothing at the end of its range.
        let end = (1.0 - (d2 / (self.range * self.range)).powi(2)).max(0.0);
        let mut k = dot(front, way).max(0.0) * end * end / d2;
        if self.lamp == Lamp::Spot {
            let s = (dot(self.back, way) * self.cone[0] + self.cone[1]).clamp(0.0, 1.0);
            k *= s * s;
        }
        k
    }
}

fn shine(lamps: &[Beam], at: [f32; 3], front: [f32; 3]) -> [f32; 3] {
    let mut sum = [0.0; 3];
    for l in lamps {
        let k = l.on(at, front);
        for (s, c) in sum.iter_mut().zip(l.color) {
            *s += c * k;
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lamps_shine() {
        let front = [0.0, 0.0, -1.0];
        let sun = Beam { lamp: Lamp::Directional, color: [1.0; 3], at: [0.0; 3], back: turn(&rotation([60.0, 0.0, 0.0]), [0.0, 0.0, -1.0]), range: 1.0, cone: [0.0; 2] };
        assert!((sun.on([3.0; 3], front) - 0.5).abs() < 1e-5);
        let bulb = Beam { lamp: Lamp::Point, at: [0.0, 0.0, -2.0], range: 10.0, ..sun };
        // A quarter at twice the distance, a little less for the range; nothing out of it or behind.
        assert!((bulb.on([0.0; 3], front) - 0.25).abs() < 0.002);
        assert_eq!(bulb.on([0.0, 0.0, 9.0], front), 0.0);
        assert_eq!(bulb.on([0.0, 0.0, -3.0], front), 0.0);
        let half = |deg: f32| (deg.to_radians() / 2.0).cos();
        let sharp = 1.0 / (half(20.0) - half(40.0));
        let spot = Beam { lamp: Lamp::Spot, back: [0.0, 0.0, -1.0], cone: [sharp, -half(40.0) * sharp], ..bulb };
        assert!(spot.on([0.1, 0.0, 0.0], front) > 0.2);
        assert_eq!(spot.on([1.0, 0.0, 0.0], front), 0.0);
    }
}
