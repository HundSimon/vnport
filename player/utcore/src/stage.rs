// SPDX-License-Identifier: GPL-3.0-or-later
//! Pictures on the stage and how they move.
//!
//! Every layer holds one default object (a background or a character, which a
//! new one replaces) and any number of named ones (sprites). Positions are in
//! screen units from the centre, y up. `Engine` decides what is shown where;
//! this module fades and moves it.

use serde::{Deserialize, Serialize};

/// An image on the stage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pic {
    /// "img/...png", "dice/...json#pattern", "vid/<name>" or "obj/<prefab>".
    pub key: String,
    /// Position of the layer plus that of the texture setting.
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    /// Where the picture's anchor sits: "BottomCenter" etc. ("" = centre).
    pub align: String,
    /// A video that stops at its end.
    #[serde(default)]
    pub once: bool,
}

/// A picture that a rule texture wipes in or out.
#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub key: String,
    /// Width of the soft edge, as a share of the rule's range.
    pub vague: f32,
    /// How much is shown, 0 to 1.
    pub shown: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Motion {
    /// From one position to another.
    Move { from: [f32; 2], to: [f32; 2] },
    /// Swings out by this much and settles back.
    Punch([f32; 2]),
    PunchScale([f32; 2]),
    /// Random offsets up to this much, fading out.
    Shake([f32; 2]),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tween {
    pub motion: Motion,
    pub ease: String,
    pub delay: f32,
    pub t: f32,
    pub len: f32,
    /// The script waits for it.
    pub waits: bool,
}

/// What is happening to a picture; not saved.
#[derive(Debug, Clone, PartialEq)]
pub struct Anim {
    /// Seconds since the object appeared.
    pub age: f32,
    pub alpha: f32,
    /// Alpha from, to, seconds run, length.
    fade: Option<[f32; 4]>,
    /// Goes away when its fade ends.
    pub gone: bool,
    /// The picture this one dissolves from: seconds run and length.
    pub over: Option<(Pic, f32, f32)>,
    /// Rule picture, soft edge, seconds run, length, and whether it wipes out.
    rule: Option<(String, f32, f32, f32, bool)>,
    tweens: Vec<Tween>,
    /// Offset and scale the running punches and shakes add.
    pub off: [f32; 2],
    pub size: [f32; 2],
}

impl Default for Anim {
    fn default() -> Self {
        Anim { age: 0.0, alpha: 1.0, fade: None, gone: false, over: None, rule: None, tweens: Vec::new(), off: [0.0; 2], size: [1.0; 2] }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Slot {
    pub pic: Pic,
    pub label: String,
    /// The object's name: scripts move and remove it by this.
    #[serde(default)]
    pub name: String,
    /// Where commands and tweens have put it, relative to its layer.
    #[serde(default)]
    pub pos: [f32; 2],
    #[serde(skip)]
    pub anim: Anim,
}

impl Slot {
    pub fn new(name: &str, label: &str, pic: Pic) -> Slot {
        Slot { pic, label: label.into(), name: name.into(), pos: [0.0; 2], anim: Anim::default() }
    }

    pub fn fade_in(&mut self, secs: f32) {
        if secs > 0.0 {
            self.anim.alpha = 0.0;
            self.anim.fade = Some([0.0, 1.0, 0.0, secs]);
        }
    }

    pub fn fade_out(&mut self, secs: f32) {
        self.anim.gone = true;
        self.anim.fade = Some([self.anim.alpha, 0.0, 0.0, secs]);
    }

    /// Stay as it is, then disappear (a background under the next one).
    pub fn drop_after(&mut self, secs: f32) {
        self.anim.gone = true;
        self.anim.fade = Some([self.anim.alpha, self.anim.alpha, 0.0, secs]);
    }

    pub fn change(&mut self, pic: Pic, secs: f32) {
        let old = std::mem::replace(&mut self.pic, pic);
        self.anim.over = (secs > 0.0).then_some((old, 0.0, secs));
    }

    pub fn wipe(&mut self, rule: String, vague: f32, secs: f32, out: bool) {
        self.anim.gone |= out;
        self.anim.rule = Some((rule, vague.max(0.001), 0.0, secs, out));
    }

    pub fn tween(&mut self, tw: Tween) {
        // A new move takes over from the one before it.
        if matches!(tw.motion, Motion::Move { .. }) {
            self.anim.tweens.retain(|t| !matches!(t.motion, Motion::Move { .. }));
            if let Motion::Move { from, .. } = tw.motion {
                if tw.delay <= 0.0 {
                    self.pos = from;
                }
            }
        }
        self.anim.tweens.push(tw);
    }

    /// The script is waiting for this object's movement or wipe.
    pub fn busy(&self) -> bool {
        self.anim.rule.is_some() || self.anim.tweens.iter().any(|t| t.waits)
    }

    pub fn rule(&self) -> Option<Rule> {
        self.anim.rule.as_ref().map(|(key, vague, t, len, out)| {
            let k = if *len > 0.0 { (t / len).min(1.0) } else { 1.0 };
            Rule { key: key.clone(), vague: *vague, shown: if *out { 1.0 - k } else { k } }
        })
    }

    /// Put it where its movements end (for a save).
    pub fn settle(&mut self) {
        for t in &self.anim.tweens {
            if let Motion::Move { to, .. } = t.motion {
                self.pos = to;
            }
        }
        self.anim = Anim::default();
    }

    /// Advance time. Returns false once the object is to be removed.
    pub fn step(&mut self, dt: f32) -> bool {
        let a = &mut self.anim;
        a.age += dt;
        if let Some([from, to, t, len]) = &mut a.fade {
            *t += dt;
            let k = if *len > 0.0 { (*t / *len).min(1.0) } else { 1.0 };
            a.alpha = *from + (*to - *from) * k;
            if k >= 1.0 {
                a.fade = None;
            }
        }
        if let Some((_, t, len)) = &mut a.over {
            *t += dt;
            if *t >= *len {
                a.over = None;
            }
        }
        let mut wiped = false;
        if let Some((_, _, t, len, out)) = &mut a.rule {
            *t += dt;
            if *t >= *len {
                wiped = *out;
                a.rule = None;
            }
        }
        a.off = [0.0; 2];
        a.size = [1.0; 2];
        let mut i = 0;
        while i < a.tweens.len() {
            let tw = &mut a.tweens[i];
            if tw.delay > 0.0 {
                tw.delay -= dt;
                if tw.delay > 0.0 {
                    i += 1;
                    continue;
                }
                tw.t = -tw.delay;
            } else {
                tw.t += dt;
            }
            let k = if tw.len > 0.0 { (tw.t / tw.len).min(1.0) } else { 1.0 };
            match tw.motion {
                Motion::Move { from, to } => {
                    let e = if k >= 1.0 { 1.0 } else { ease(&tw.ease, k) };
                    self.pos = [from[0] + (to[0] - from[0]) * e, from[1] + (to[1] - from[1]) * e];
                }
                Motion::Punch(p) => {
                    a.off[0] += p[0] * punch(k);
                    a.off[1] += p[1] * punch(k);
                }
                Motion::PunchScale(p) => {
                    a.size[0] += p[0] * punch(k);
                    a.size[1] += p[1] * punch(k);
                }
                Motion::Shake(p) => {
                    let n = noise((tw.t.max(0.0) * 60.0) as u64);
                    a.off[0] += p[0] * n[0] * (1.0 - k);
                    a.off[1] += p[1] * n[1] * (1.0 - k);
                }
            }
            if k >= 1.0 {
                a.tweens.remove(i);
            } else {
                i += 1;
            }
        }
        !(wiped || a.gone && a.fade.is_none() && a.rule.is_none())
    }
}

/// Two values in -1..1 for step `k` of a shake.
pub fn noise(k: u64) -> [f32; 2] {
    [0u64, 1].map(|i| {
        let mut z = (k * 2 + i).wrapping_add(0x9E3779B97F4A7C15).wrapping_mul(0xBF58476D1CE4E5B9);
        z ^= z >> 31;
        z = z.wrapping_mul(0x94D049BB133111EB);
        z ^= z >> 29;
        (z >> 11) as f32 / (1u64 << 53) as f32 * 2.0 - 1.0
    })
}

/// A damped swing: 0 at both ends, about 3.3 swings on the way.
fn punch(k: f32) -> f32 {
    if k <= 0.0 || k >= 1.0 {
        return 0.0;
    }
    (2f32).powf(-10.0 * k) * (k * std::f32::consts::TAU / 0.3).sin()
}

/// The standard easing curves by the names tweens use ("" = easeOutExpo).
pub fn ease(name: &str, k: f32) -> f32 {
    use std::f32::consts::{FRAC_PI_2, PI};
    let n = name.to_ascii_lowercase();
    let (mode, curve) = if let Some(c) = n.strip_prefix("easeinout") {
        (2, c)
    } else if let Some(c) = n.strip_prefix("easein") {
        (0, c)
    } else if let Some(c) = n.strip_prefix("easeout") {
        (1, c)
    } else if n == "linear" {
        return k;
    } else {
        (1, "expo")
    };
    let f = |t: f32| match curve {
        "quad" => t * t,
        "cubic" => t * t * t,
        "quart" => t.powi(4),
        "quint" => t.powi(5),
        "sine" => 1.0 - (t * FRAC_PI_2).cos(),
        "circ" => 1.0 - (1.0 - t * t).max(0.0).sqrt(),
        "back" => t * t * (2.70158 * t - 1.70158),
        "bounce" => {
            let u = 1.0 - t;
            1.0 - if u < 1.0 / 2.75 {
                7.5625 * u * u
            } else if u < 2.0 / 2.75 {
                7.5625 * (u - 1.5 / 2.75).powi(2) + 0.75
            } else if u < 2.5 / 2.75 {
                7.5625 * (u - 2.25 / 2.75).powi(2) + 0.9375
            } else {
                7.5625 * (u - 2.625 / 2.75).powi(2) + 0.984375
            }
        }
        "elastic" => {
            if t <= 0.0 || t >= 1.0 {
                t
            } else {
                -(2f32).powf(10.0 * (t - 1.0)) * ((t - 1.075) * 2.0 * PI / 0.3).sin()
            }
        }
        _ => (2f32).powf(10.0 * (t - 1.0)),
    };
    match mode {
        0 => f(k),
        1 => 1.0 - f(1.0 - k),
        _ if k < 0.5 => f(k * 2.0) / 2.0,
        _ => 1.0 - f(2.0 - k * 2.0) / 2.0,
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LayerState {
    /// The default object: the background, or the character standing here.
    pub cur: Option<Slot>,
    /// Named objects, the latest on top.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objs: Vec<Slot>,
    /// Earlier default objects on their way out.
    #[serde(skip)]
    pub old: Vec<Slot>,
}

impl LayerState {
    pub fn step(&mut self, dt: f32) {
        if self.cur.as_mut().is_some_and(|c| !c.step(dt)) {
            self.cur = None;
        }
        self.old.retain_mut(|s| s.step(dt));
        self.objs.retain_mut(|s| s.step(dt));
    }
    /// Everything here, bottom to top.
    pub fn all(&self) -> impl Iterator<Item = &Slot> {
        self.old.iter().chain(&self.cur).chain(&self.objs)
    }
    /// The objects scripts can still reach.
    pub fn live(&self) -> impl Iterator<Item = &Slot> {
        self.cur.iter().chain(&self.objs).filter(|s| !s.anim.gone)
    }
    pub fn find(&mut self, name: &str) -> Option<&mut Slot> {
        self.cur.iter_mut().chain(&mut self.objs).find(|s| !s.anim.gone && s.name == name)
    }
    pub fn off(&mut self, name: Option<&str>, secs: f32) {
        if self.cur.as_ref().is_some_and(|c| name.map_or(true, |n| c.name == n)) {
            if let Some(mut c) = self.cur.take() {
                c.fade_out(secs);
                self.old.push(c);
            }
        }
        for o in self.objs.iter_mut().filter(|o| !o.anim.gone && name.map_or(true, |n| o.name == n)) {
            o.fade_out(secs);
        }
        if secs <= 0.0 {
            self.step(0.0);
        }
    }
}

/// What the stage looks like: drawn bottom to top.
#[derive(Debug, Clone)]
pub struct StageItem {
    pub key: String,
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    pub align: String,
    pub alpha: f32,
    /// Extra scale about a point (screen units from the centre, y up).
    pub stretch: [f32; 2],
    pub about: [f32; 2],
    pub flip: bool,
    /// On the UI camera: drawn among the canvases, by `order`.
    pub ui: bool,
    pub order: i32,
    pub rule: Option<Rule>,
    pub age: f32,
    pub once: bool,
}

/// The stage camera: 1 shows everything; more looks closer at a point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Zoom {
    pub scale: f32,
    pub at: [f32; 2],
    #[serde(skip)]
    pub run: Option<ZoomRun>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZoomRun {
    from: (f32, [f32; 2]),
    to: (f32, [f32; 2]),
    t: f32,
    len: f32,
}

impl Default for Zoom {
    fn default() -> Self {
        Zoom { scale: 1.0, at: [0.0; 2], run: None }
    }
}

impl Zoom {
    pub fn go(&mut self, scale: f32, at: [f32; 2], len: f32) {
        // From the whole view the camera closes in on the point itself.
        if self.scale == 1.0 {
            self.at = at;
        }
        self.run = Some(ZoomRun { from: (self.scale, self.at), to: (scale, at), t: 0.0, len });
        self.step(0.0);
    }
    pub fn step(&mut self, dt: f32) {
        let Some(r) = &mut self.run else { return };
        r.t += dt;
        let k = if r.len > 0.0 { (r.t / r.len).min(1.0) } else { 1.0 };
        self.scale = r.from.0 + (r.to.0 - r.from.0) * k;
        self.at = std::array::from_fn(|i| r.from.1[i] + (r.to.1[i] - r.from.1[i]) * k);
        if k >= 1.0 {
            self.settle();
        }
    }
    pub fn settle(&mut self) {
        if let Some(r) = self.run.take() {
            (self.scale, self.at) = r.to;
        }
        if self.scale == 1.0 {
            self.at = [0.0; 2];
        }
    }
    /// How far the view has moved from the centre.
    pub fn offset(&self) -> [f32; 2] {
        self.at.map(|v| v * (1.0 - 1.0 / self.scale.max(0.01)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot() -> Slot {
        Slot::new("a", "a", Pic { key: "img/a.png".into(), x: 0.0, y: 0.0, scale: 1.0, align: String::new(), once: false })
    }

    #[test]
    fn moves_and_leaves() {
        let mut s = slot();
        s.tween(Tween { motion: Motion::Move { from: [0.0; 2], to: [100.0, 0.0] }, ease: "linear".into(), delay: 0.5, t: 0.0, len: 1.0, waits: true });
        assert!(s.step(0.4) && s.busy() && s.pos[0] == 0.0);
        s.step(0.6);
        assert!((s.pos[0] - 50.0).abs() < 0.1, "{:?}", s.pos);
        s.step(0.6);
        assert!(!s.busy() && s.pos[0] == 100.0);
        s.fade_out(0.2);
        assert!(s.step(0.1) && (s.anim.alpha - 0.5).abs() < 0.01);
        assert!(!s.step(0.11));
    }

    #[test]
    fn easing_ends_where_it_should() {
        for c in ["", "linear", "easeInQuad", "easeInOutSine", "easeOutBounce", "easeOutElastic", "easeInOutBack", "easeInCirc"] {
            assert!(ease(c, 0.0).abs() < 0.002 && (ease(c, 1.0) - 1.0).abs() < 0.002, "{c}");
        }
    }

    #[test]
    fn old_saves_load() {
        let l: LayerState = serde_json::from_str(r#"{"cur":{"pic":{"key":"img/a.png","x":0,"y":0,"scale":1,"align":""},"label":"a"}}"#).unwrap();
        assert!(l.cur.is_some_and(|c| c.anim.alpha == 1.0) && l.objs.is_empty());
    }
}
