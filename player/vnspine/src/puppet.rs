// SPDX-License-Identifier: GPL-3.0-or-later
//! A character that moves.

use crate::matrix::{near, Frame};
use crate::rig::{Act, Blend, Channel, Place, Prop, Pull, Rig, PLACE};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Sizes are drawn for this many units, which matters to forces that turn things.
const REFERENCE: f32 = 100.0;

/// An animation on a track. The ones below it on the same track fade out under it.
struct Play {
    what: Option<usize>,
    time: f32,
    looped: bool,
    /// How long it has been fading in, and how long that takes.
    faded: f32,
    fade: f32,
}

impl Play {
    fn weight(&self) -> f32 {
        if self.faded >= self.fade {
            1.0
        } else {
            self.faded / self.fade
        }
    }
}

/// A bone's swing: turn, x, y.
#[derive(Clone, Default)]
struct Swing {
    awake: bool,
    /// Where the unswung bone was.
    seen: [f32; 2],
    /// Where the swung bone began and ended.
    start: [f32; 2],
    tip: [f32; 2],
    offset: [f32; 3],
    speed: [f32; 3],
    /// What the last step added.
    last: [f32; 3],
    /// What was shown.
    shown: [f32; 3],
    left: f32,
}

/// Triangles on one page of the atlas.
#[derive(Debug, Clone)]
pub struct Patch {
    pub page: usize,
    pub blend: Blend,
    pub points: Vec<Corner>,
    pub triangles: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Corner {
    pub at: [f32; 2],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

pub struct Puppet {
    rig: Arc<Rig>,
    skin: Option<usize>,
    tracks: BTreeMap<usize, Vec<Play>>,
    /// Every number an animation can change: the bones' places, then y strength and gravity of each link.
    numbers: Vec<f32>,
    rest: Vec<f32>,
    /// Each bone in its parent.
    inner: Vec<Frame>,
    /// Each bone in the character, right unless stale. All bones under a stale one are stale.
    world: Vec<Frame>,
    stale: Vec<bool>,
    bones_on: Vec<bool>,
    links_on: Vec<bool>,
    swings: Vec<Swing>,
    shown: Vec<Option<usize>>,
}

fn sub(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn angle(v: [f32; 2]) -> f32 {
    v[1].atan2(v[0])
}

fn length(v: [f32; 2]) -> f32 {
    v[0].hypot(v[1])
}

impl Puppet {
    pub fn new(rig: Arc<Rig>) -> Puppet {
        let mut rest: Vec<f32> = rig.bones.iter().flat_map(|b| b.place.list()).collect();
        for l in &rig.links {
            rest.extend(match &l.act {
                Act::Follow { mix, .. } => [mix[2], 0.0],
                Act::Swing { gravity, .. } => [0.0, *gravity],
                Act::Reach { .. } => [0.0; 2],
            });
        }
        let (bones, links) = (rig.bones.len(), rig.links.len());
        let mut p = Puppet {
            skin: None,
            tracks: BTreeMap::new(),
            numbers: rest.clone(),
            rest,
            inner: vec![Frame::HOME; bones],
            world: vec![Frame::HOME; bones],
            stale: vec![true; bones],
            bones_on: Vec::new(),
            links_on: Vec::new(),
            swings: vec![Swing::default(); links],
            shown: vec![None; rig.slots.len()],
            rig,
        };
        p.dress();
        p.update(0.0);
        p
    }

    pub fn rig(&self) -> &Arc<Rig> {
        &self.rig
    }

    /// Wear a skin over the default one. False if there is none of that name.
    pub fn wear(&mut self, name: &str) -> bool {
        let Some(s) = self.rig.skin(name) else { return false };
        if self.skin != Some(s) {
            self.skin = Some(s);
            self.dress();
        }
        true
    }

    /// Find out which bones and links there are with this skin.
    fn dress(&mut self) {
        let rig = &self.rig;
        let skins: Vec<_> = [self.skin, rig.skin("default")].into_iter().flatten().map(|s| &rig.skins[s]).collect();
        self.bones_on = rig.bones.iter().map(|b| !b.skin_only).collect();
        for &b in skins.iter().flat_map(|s| &s.bones) {
            let mut at = Some(b);
            while let Some(b) = at {
                self.bones_on[b] = true;
                at = rig.bones[b].parent;
            }
        }
        self.links_on = rig
            .links
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let bone = match &l.act {
                    Act::Reach { target, .. } => *target,
                    Act::Follow { source, .. } => *source,
                    Act::Swing { bone, .. } => *bone,
                };
                self.bones_on[bone] && (!l.skin_only || skins.iter().any(|s| s.links.contains(&i)))
            })
            .collect();
        for (s, on) in self.swings.iter_mut().zip(&self.links_on) {
            s.awake &= on;
        }
    }

    /// Start an animation on a track, fading over from what plays there. False if there is none of that name.
    pub fn play(&mut self, track: usize, name: &str, looped: bool, fade: f32) -> bool {
        let Some(m) = self.rig.find_move(name) else { return false };
        self.start(track, Some(m), looped, fade);
        true
    }

    /// Stop a track at once.
    pub fn stop(&mut self, track: usize) {
        self.start(track, None, true, 0.0);
    }

    fn start(&mut self, track: usize, what: Option<usize>, looped: bool, fade: f32) {
        let plays = self.tracks.entry(track).or_default();
        let fade = if plays.is_empty() { 0.0 } else { fade };
        plays.push(Play { what, time: 0.0, looped, faded: 0.0, fade });
    }

    /// The animation that plays on a track.
    pub fn playing(&self, track: usize) -> Option<&str> {
        let m = self.tracks.get(&track)?.last()?.what?;
        Some(&self.rig.moves[m].name)
    }

    /// The character was moved by this much, in its own units: what swings lags behind.
    pub fn carry(&mut self, by: [f32; 2]) {
        for s in &mut self.swings {
            for p in [&mut s.seen, &mut s.start, &mut s.tip] {
                *p = sub(*p, by);
            }
        }
    }

    /// Forget how things swung.
    pub fn settle(&mut self) {
        self.swings.fill(Swing::default());
    }

    pub fn update(&mut self, dt: f32) {
        let rig = self.rig.clone();
        for plays in self.tracks.values_mut() {
            for p in plays.iter_mut() {
                p.time += dt;
                p.faded += dt;
            }
            // What lies under a finished fade cannot be seen any more.
            if let Some(i) = plays.iter().rposition(|p| p.weight() >= 1.0) {
                plays.drain(..i);
            }
        }
        self.animate(&rig);
        for (i, f) in self.inner.iter_mut().enumerate() {
            *f = Place::from(&self.numbers[i * PLACE..]).frame();
        }
        self.stale.fill(true);
        for i in 0..rig.links.len() {
            if self.links_on[i] {
                self.link(&rig, i, dt);
            }
        }
        for b in 0..rig.bones.len() {
            self.ready(&rig, b);
        }
    }

    fn animate(&mut self, rig: &Rig) {
        let find = |slot: usize, name: &str| {
            let key = (slot, name.to_string());
            [self.skin, rig.skin("default")].into_iter().flatten().find_map(|s| rig.skins[s].pictures.get(&key).copied())
        };
        for (i, s) in rig.slots.iter().enumerate() {
            self.shown[i] = s.picture.as_deref().and_then(|n| find(i, n));
        }
        self.numbers.copy_from_slice(&self.rest);
        let links = rig.bones.len() * PLACE;
        let apply = |p: &Play, out: &mut [f32]| {
            let Some(m) = p.what.map(|m| &rig.moves[m]) else { return };
            let time = moment(p, m.length);
            for (channel, curve) in &m.curves {
                let Some(v) = curve.at(time) else { continue };
                match *channel {
                    // Sizes are factors, the rest is added.
                    Channel::Bone(b, n @ 3..=4) => out[b * PLACE + n] = self.rest[b * PLACE + n] * v,
                    Channel::Bone(b, n) => out[b * PLACE + n] = self.rest[b * PLACE + n] + v,
                    Channel::MixY(l) => out[links + l * 2] = v,
                    Channel::Gravity(l) => out[links + l * 2 + 1] = v,
                }
            }
        };
        for plays in self.tracks.values() {
            if let [only] = &plays[..] {
                apply(only, &mut self.numbers);
            } else {
                let below = self.numbers.clone();
                for p in plays {
                    let mut to = below.clone();
                    apply(p, &mut to);
                    let k = p.weight();
                    for (i, (a, b)) in self.numbers.iter_mut().zip(to).enumerate() {
                        let turns = i < links && i % PLACE == 2;
                        let way = if turns { near((b - *a).to_radians()).to_degrees() } else { b - *a };
                        *a += way * k;
                    }
                }
            }
            // Pictures do not fade: the newest animation says which.
            if let Some((p, m)) = plays.last().and_then(|p| Some((p, &rig.moves[p.what?]))) {
                let time = moment(p, m.length);
                for (slot, keys) in &m.swaps {
                    if let Some((_, name)) = keys.iter().rev().find(|k| k.0 <= time) {
                        self.shown[*slot] = name.as_deref().and_then(|n| find(*slot, n));
                    }
                }
            }
        }
    }

    /// The frame a bone's own place is given in.
    fn holder(&mut self, rig: &Rig, b: usize) -> Frame {
        match rig.bones[b].parent {
            Some(p) => {
                self.ready(rig, p);
                self.world[p]
            }
            None => Frame::HOME,
        }
    }

    /// Bring a bone up to date.
    fn ready(&mut self, rig: &Rig, b: usize) {
        if !self.stale[b] {
            return;
        }
        let holder = self.holder(rig, b);
        let i = self.inner[b];
        self.world[b] = if rig.bones[b].upright {
            let up = holder.upright();
            Frame { x: up.along(i.x), y: up.along(i.y), o: holder.point(i.o) }
        } else {
            holder.around(&i)
        };
        self.stale[b] = false;
    }

    fn spoil(&mut self, rig: &Rig, b: usize) {
        if !self.stale[b] {
            self.stale[b] = true;
            for &c in &rig.bones[b].children {
                self.spoil(rig, c);
            }
        }
    }

    /// Put a bone somewhere in the character, and what hangs on it with it.
    fn set_world(&mut self, rig: &Rig, b: usize, to: Frame) {
        let holder = self.holder(rig, b);
        self.spoil(rig, b);
        (self.world[b], self.stale[b]) = (to, false);
        // A flattened parent leaves the bone's own place as it was.
        let Some(back) = holder.inverse() else { return };
        self.inner[b] = back.around(&to);
        if rig.bones[b].upright {
            if let Some(back) = holder.upright().inverse() {
                (self.inner[b].x, self.inner[b].y) = (back.along(to.x), back.along(to.y));
            }
        }
    }

    fn set_inner(&mut self, rig: &Rig, b: usize, to: Frame) {
        self.inner[b] = to;
        self.spoil(rig, b);
    }

    fn link(&mut self, rig: &Rig, i: usize, dt: f32) {
        let numbers = rig.bones.len() * PLACE + i * 2;
        match &rig.links[i].act {
            Act::Reach { target, bones, mix, softness, bend } => {
                self.ready(rig, *target);
                let aim = self.world[*target].o;
                match bones[..] {
                    [one] => self.point_at(rig, one, aim, *mix),
                    [one, two] => self.reach(rig, [one, two], aim, *mix, *softness, *bend),
                    _ => {}
                }
            }
            Act::Follow { source, bones, pulls, mix, turned, local_source, local_target } => {
                self.ready(rig, *source);
                let from = if *local_source { self.inner[*source] } else { self.world[*source] };
                let mut mix = *mix;
                mix[2] = self.numbers[numbers];
                for &b in bones {
                    self.ready(rig, b);
                    let old = if *local_target { self.inner[b] } else { self.world[b] };
                    let mut to = old;
                    for p in pulls {
                        follow(&from, &mut to, p, &mix, *turned);
                    }
                    if to != old {
                        if *local_target {
                            self.set_inner(rig, b, to);
                        } else {
                            self.set_world(rig, b, to);
                        }
                    }
                }
            }
            Act::Swing { bone, .. } => {
                self.ready(rig, *bone);
                let mut f = self.world[*bone];
                let gravity = self.numbers[numbers + 1];
                self.swings[i].update(&mut f, &rig.links[i].act, rig.bones[*bone].length, gravity, dt);
                self.set_world(rig, *bone, f);
            }
        }
    }

    /// The way from the character into the frame a bone's place is given in.
    fn inside(&mut self, rig: &Rig, b: usize, aim: [f32; 2]) -> Option<[f32; 2]> {
        let holder = self.holder(rig, b);
        let o = holder.point(self.inner[b].o);
        let axes = if rig.bones[b].upright { holder.upright() } else { holder };
        Some(axes.inverse()?.along(sub(aim, o)))
    }

    fn point_at(&mut self, rig: &Rig, b: usize, aim: [f32; 2], mix: f32) {
        let Some(way) = self.inside(rig, b, aim) else { return };
        let mut f = self.inner[b];
        f.turn(near(angle(way) - f.angle()) * mix);
        self.set_inner(rig, b, f);
    }

    /// Bend two bones like an arm, so that the second one ends at `aim`.
    fn reach(&mut self, rig: &Rig, [one, two]: [usize; 2], aim: [f32; 2], mix: f32, softness: f32, bend: f32) {
        let Some(way) = self.inside(rig, one, aim) else { return };
        let (mut upper, mut lower) = (self.inner[one], self.inner[two]);
        let elbow = upper.along(lower.o);
        let hand = upper.along(lower.x);
        let (a, b) = (length(elbow), length(hand) * rig.bones[two].length);
        let mut far = length(way);
        if a < 1e-4 || far < 1e-4 {
            return;
        }
        // Near full stretch, come to a soft stop.
        let over = far - (a + b - softness);
        if softness > 0.0 && over > 0.0 {
            let k = 1.0 - (over / (2.0 * softness)).min(1.0);
            far = a + b - softness * k * k;
        }
        let ahead = angle(way);
        let open = ((a * a + far * far - b * b) / (2.0 * a * far)).clamp(-1.0, 1.0).acos();
        let to_elbow = ahead - open * bend;
        let from_elbow = [far * ahead.cos() - a * to_elbow.cos(), far * ahead.sin() - a * to_elbow.sin()];
        let first = near(to_elbow - angle(elbow));
        let second = near(angle(from_elbow) - angle(hand) - first);
        upper.turn(first * mix);
        // A mirrored arm turns its hand the other way.
        lower.turn(second * mix * upper.area().signum());
        self.set_inner(rig, one, upper);
        self.set_inner(rig, two, lower);
    }

    /// The character as it is now, from back to front.
    pub fn patches(&self) -> Vec<Patch> {
        let mut out: Vec<Patch> = Vec::new();
        for (slot, shown) in self.rig.slots.iter().zip(&self.shown) {
            let Some(p) = shown.map(|p| &self.rig.pictures[p]) else { continue };
            if !self.bones_on[slot.bone] || p.color[3] == 0.0 {
                continue;
            }
            if out.last().is_none_or(|o| o.page != p.page || o.blend != slot.blend) {
                out.push(Patch { page: p.page, blend: slot.blend, points: Vec::new(), triangles: Vec::new() });
            }
            let o = out.last_mut().unwrap();
            let first = o.points.len() as u32;
            let mut start = 0;
            for (&uv, &end) in p.uv.iter().zip(&p.ends) {
                let mut at = [0.0; 2];
                for (bone, place, weight) in &p.held[start..end as usize] {
                    let q = self.world[*bone].point(*place);
                    at = [at[0] + q[0] * weight, at[1] + q[1] * weight];
                }
                start = end as usize;
                o.points.push(Corner { at, uv, color: p.color });
            }
            o.triangles.extend(p.triangles.iter().map(|t| t + first));
        }
        out
    }

    /// How far each link would move things in the rest pose. A character is
    /// built so that this is nothing for what follows.
    #[doc(hidden)]
    pub fn strain(&mut self) -> Vec<(String, Prop, Prop, f32)> {
        let rig = self.rig.clone();
        for (f, b) in self.inner.iter_mut().zip(&rig.bones) {
            *f = b.place.frame();
        }
        self.stale.fill(true);
        let mut out = Vec::new();
        for l in &rig.links {
            if let Act::Follow { source, pulls, turned, local_source, .. } = &l.act {
                self.ready(&rig, *source);
                let f = if *local_source { self.inner[*source] } else { self.world[*source] };
                out.extend(pulls.iter().map(|p| (l.name.clone(), p.from, p.to, read(&f, p, *turned) - p.from_at)));
            }
        }
        out
    }
}

/// When in the animation a play is.
fn moment(p: &Play, length: f32) -> f32 {
    if p.looped && length > 0.0 {
        p.time % length
    } else {
        p.time
    }
}

/// The number a pull follows.
fn read(f: &Frame, p: &Pull, turned: f32) -> f32 {
    match p.from {
        Prop::Turn => {
            let a = f.angle().to_degrees() + if f.area() >= 0.0 { turned } else { -turned };
            // Closest to where it is at rest, so that it never jumps by a whole turn.
            p.from_at + near((a - p.from_at).to_radians()).to_degrees()
        }
        Prop::X => f.o[0],
        Prop::Y => f.o[1],
        Prop::Wide => length(f.x),
        Prop::Tall => length(f.y),
    }
}

fn follow(from: &Frame, to: &mut Frame, p: &Pull, mix: &[f32; 5], turned: f32) {
    let want = p.to_at + (read(from, p, turned) - p.from_at) * p.rate;
    let stretch = |v: &mut [f32; 2], mix: f32| {
        let old = length(*v);
        if old > 0.0 {
            let k = 1.0 + (want - old) * mix / old;
            *v = [v[0] * k, v[1] * k];
        }
    };
    match p.to {
        Prop::Turn => to.turn(near(want.to_radians() - to.angle()) * mix[0]),
        Prop::X => to.o[0] += (want - to.o[0]) * mix[1],
        Prop::Y => to.o[1] += (want - to.o[1]) * mix[2],
        Prop::Wide => stretch(&mut to.x, mix[3]),
        Prop::Tall => stretch(&mut to.y, mix[4]),
    }
}

impl Swing {
    /// Move the bone from where the animation has it to where its swing has it.
    fn update(&mut self, f: &mut Frame, act: &Act, long: f32, gravity: f32, dt: f32) {
        let Act::Swing { mix, step, inertia, strength, damping, mass, limit, .. } = act else { return };
        let pose = f.angle();
        if self.awake {
            // The bone was moved. Part of that it does not follow yet.
            let most = limit * dt;
            let still = |was: f32, is: f32| (was - is).clamp(-most, most);
            for k in 0..2 {
                self.offset[k + 1] += still(self.seen[k], f.o[k]) * inertia;
            }
            self.seen = f.o;
            self.left += dt;
            let keep = damping.powf(60.0 * step);
            let steps = ((self.left / step) as u32).min(30);
            self.left %= step;
            for _ in 0..steps {
                self.step([1, 2], |k, offset| offset * strength + if k == 2 { gravity * REFERENCE } else { 0.0 }, *step, *mass, keep);
            }
            let k = self.left / step;
            for n in 1..3 {
                self.shown[n] = self.offset[n] - self.last[n] * (1.0 - k);
                f.o[n - 1] += self.shown[n] * mix[n];
            }
            if mix[0] != 0.0 {
                // The end of the bone stays behind in the same way.
                let tip = [0, 1].map(|k| still(self.start[k], f.o[k]) + self.tip[k] - self.start[k]);
                self.offset[0] += near(angle(tip) - pose - self.shown[0] * mix[0]) * inertia;
                for _ in 0..steps {
                    let falls = (pose + self.offset[0] * mix[0]).cos() * gravity * long / REFERENCE;
                    self.step([0, 0], |_, offset| offset * strength + falls, *step, *mass, keep);
                }
                self.shown[0] = self.offset[0] - self.last[0] * (1.0 - k);
                f.turn(self.shown[0] * mix[0]);
            }
        } else {
            *self = Swing { awake: true, seen: f.o, ..Default::default() };
        }
        self.start = f.o;
        let along = [f.x[0] * long, f.x[1] * long];
        self.tip = [f.o[0] + along[0], f.o[1] + along[1]];
    }

    /// One step of a spring with a brake.
    fn step(&mut self, which: [usize; 2], pull: impl Fn(usize, f32) -> f32, t: f32, mass: f32, keep: f32) {
        for n in which[0]..=which[1] {
            self.speed[n] -= pull(n, self.offset[n]) / mass * t;
            self.last[n] = self.speed[n] * t;
            self.offset[n] += self.last[n];
            self.speed[n] *= keep;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn puppet(json: &str) -> Puppet {
        Puppet::new(Arc::new(Rig::read(json.as_bytes(), "p.png\nsize:10,10\na\nbounds:0,0,10,10\nb\nbounds:0,0,5,5\n").unwrap()))
    }

    fn close(a: [f32; 2], b: [f32; 2]) -> bool {
        length(sub(a, b)) < 0.02
    }

    const ARM: &str = r#"{"bones":[{"name":"r"},{"name":"a","parent":"r","length":10},{"name":"b","parent":"a","x":10,"length":10},{"name":"t","parent":"r","x":10,"y":10}],
        "constraints":[{"type":"ik","name":"i","bones":["a","b"],"target":"t"BEND}]}"#;

    #[test]
    fn an_arm_reaches() {
        for (bend, elbow) in [("", [10.0, 0.0]), (r#","bendPositive":false"#, [0.0, 10.0])] {
            let p = puppet(&ARM.replace("BEND", bend));
            assert!(close(p.world[2].o, elbow), "{:?}", p.world[2].o);
            assert!(close(p.world[2].point([10.0, 0.0]), [10.0, 10.0]));
        }
        // Softly, it stops short of a hand it could just reach.
        let p = puppet(&ARM.replace("BEND", r#","softness":4"#).replace(r#""x":10,"y":10"#, r#""x":20"#));
        let hand = p.world[2].point([10.0, 0.0])[0];
        assert!((hand - 19.0).abs() < 0.02, "{hand}");
    }

    #[test]
    fn a_bone_follows() {
        let p = puppet(
            r#"{"bones":[{"name":"r"},{"name":"s","parent":"r","x":5},{"name":"f","parent":"r","y":3}],
            "constraints":[{"type":"transform","name":"c","source":"s","bones":["f"],"mixX":0.5,"properties":{"x":{"offset":1,"to":{"x":{"offset":2,"max":3}}},"rotate":{"to":{"y":{"max":100}}}}}]}"#,
        );
        // x wants to be 2 + (5 - 1), y wants to be 0; both go half the way.
        assert!(close(p.world[2].o, [3.0, 1.5]), "{:?}", p.world[2].o);
    }

    #[test]
    fn a_swing_lags_and_settles() {
        let mut p = puppet(r#"{"bones":[{"name":"r"},{"name":"a","parent":"r","rotation":-90,"length":50}],"constraints":[{"type":"physics","name":"p","bone":"a","rotate":1,"inertia":1}]}"#);
        let lean = |p: &Puppet| near(p.world[1].angle() + 90f32.to_radians());
        p.update(0.01);
        assert!(lean(&p).abs() < 1e-5);
        // Carried to the right, the end stays behind on the left.
        p.carry([20.0, 0.0]);
        p.update(0.01);
        assert!(lean(&p) < -0.2, "{}", lean(&p));
        for _ in 0..600 {
            p.update(0.01);
        }
        assert!(lean(&p).abs() < 1e-3);
    }

    #[test]
    fn the_frame_rate_does_not_matter_much() {
        let json = r#"{"bones":[{"name":"r"},{"name":"a","parent":"r","length":50}],"constraints":[{"type":"physics","name":"p","bone":"a","rotate":1,"fps":20,"gravity":5}]}"#;
        let angles = [30, 144].map(|fps| {
            let mut p = puppet(json);
            for _ in 0..fps / 2 {
                p.update(1.0 / fps as f32);
            }
            p.world[1].angle()
        });
        assert!(angles[0] < -0.01 && (angles[0] - angles[1]).abs() < 0.003, "{angles:?}");
    }

    #[test]
    fn animations_mix_and_swap() {
        let mut p = puppet(
            r#"{"bones":[{"name":"r"}],"slots":[{"name":"s","bone":"r","attachment":"a"}],
            "skins":[{"name":"default","attachments":{"s":{"a":{"width":10,"height":10},"b":{"width":10,"height":10}}}},{"name":"x","attachments":{"s":{"a":{"path":"b","width":4,"height":4}}}}],
            "animations":{"one":{"bones":{"r":{"translate":[{"x":10},{"time":1,"x":10}]}}},"two":{"slots":{"s":{"attachment":[{"time":0.5,"name":"b"},{"time":1}]}}}}}"#,
        );
        let wide = |p: &Puppet| p.patches().first().map(|p| p.points[1].at[0] - p.points[0].at[0]);
        assert_eq!(wide(&p), Some(10.0));
        assert!(p.wear("x") && !p.wear("y"));
        assert!(p.play(0, "one", true, 0.2));
        p.update(0.1);
        assert_eq!((wide(&p), p.world[0].o[0]), (Some(4.0), 10.0));
        assert!(p.play(0, "two", false, 0.2));
        p.update(0.05);
        assert!((p.world[0].o[0] - 7.5).abs() < 1e-3);
        p.update(0.5);
        assert_eq!((wide(&p), p.world[0].o[0]), (Some(10.0), 0.0));
        p.update(0.5);
        assert_eq!(wide(&p), None);
        p.stop(0);
        p.update(0.0);
        assert_eq!(wide(&p), Some(4.0));
    }
}
