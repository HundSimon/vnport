// SPDX-License-Identifier: GPL-3.0-or-later
//! What a character is made of, read from its JSON file and its atlas.

use crate::curve::{Curve, Ease, Key};
use crate::matrix::Frame;
use serde_json::{Map, Value};
use std::collections::HashMap;

/// A bone's place against its parent. Angles are in degrees.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub turn: f32,
    pub wide: f32,
    pub tall: f32,
    pub lean_x: f32,
    pub lean_y: f32,
}

/// How many numbers a place has.
pub const PLACE: usize = 7;

impl Place {
    pub fn list(&self) -> [f32; PLACE] {
        [self.x, self.y, self.turn, self.wide, self.tall, self.lean_x, self.lean_y]
    }

    pub fn from(v: &[f32]) -> Place {
        Place { x: v[0], y: v[1], turn: v[2], wide: v[3], tall: v[4], lean_x: v[5], lean_y: v[6] }
    }

    pub fn frame(&self) -> Frame {
        let (sx, cx) = (self.turn + self.lean_x).to_radians().sin_cos();
        let (sy, cy) = (self.turn + self.lean_y).to_radians().sin_cos();
        Frame { x: [cx * self.wide, sx * self.wide], y: [-sy * self.tall, cy * self.tall], o: [self.x, self.y] }
    }
}

pub struct Bone {
    pub name: String,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub length: f32,
    pub place: Place,
    /// Neither turned nor mirrored by its parent.
    pub upright: bool,
    /// Only there with a skin that has it.
    pub skin_only: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blend {
    Normal,
    Add,
    Multiply,
    Screen,
}

pub struct Slot {
    pub name: String,
    pub bone: usize,
    pub picture: Option<String>,
    pub blend: Blend,
}

/// Part of a page, stretched over bones.
#[derive(Clone)]
pub struct Picture {
    pub page: usize,
    pub color: [f32; 4],
    pub uv: Vec<[f32; 2]>,
    /// For each corner, where its bones end in the list below.
    pub ends: Vec<u32>,
    /// Bone, place on the bone, weight.
    pub held: Vec<(usize, [f32; 2], f32)>,
    pub triangles: Vec<u32>,
    /// Over the whole picture, before it was cut out for the page.
    whole: Vec<[f32; 2]>,
}

#[derive(Default)]
pub struct Skin {
    pub name: String,
    pub pictures: HashMap<(usize, String), usize>,
    pub bones: Vec<usize>,
    pub links: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prop {
    Turn,
    X,
    Y,
    Wide,
    Tall,
}

/// One number of a bone that follows a number of another one.
#[derive(Debug, Clone)]
pub struct Pull {
    pub from: Prop,
    pub from_at: f32,
    pub to: Prop,
    pub to_at: f32,
    pub rate: f32,
}

#[derive(Debug, Clone)]
pub enum Act {
    /// One or two bones that reach for another.
    Reach { target: usize, bones: Vec<usize>, mix: f32, softness: f32, bend: f32 },
    /// Bones that follow another. The strengths are for turn, x, y, width, height.
    Follow { source: usize, bones: Vec<usize>, pulls: Vec<Pull>, mix: [f32; 5], turned: f32, local_source: bool, local_target: bool },
    /// A bone that swings. The strengths are for turn, x, y.
    Swing { bone: usize, mix: [f32; 3], step: f32, inertia: f32, strength: f32, damping: f32, mass: f32, gravity: f32, limit: f32 },
}

pub struct Link {
    pub name: String,
    pub act: Act,
    pub skin_only: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    /// A number of a bone's place, in the order of `Place::list`.
    Bone(usize, usize),
    /// How strongly a link moves y.
    MixY(usize),
    Gravity(usize),
}

pub struct Move {
    pub name: String,
    pub length: f32,
    pub curves: Vec<(Channel, Curve)>,
    /// Which picture a slot shows from when on.
    pub swaps: Vec<(usize, Vec<(f32, Option<String>)>)>,
}

pub struct Rig {
    pub bones: Vec<Bone>,
    pub slots: Vec<Slot>,
    pub pictures: Vec<Picture>,
    pub skins: Vec<Skin>,
    pub links: Vec<Link>,
    pub moves: Vec<Move>,
    /// File names of the pages.
    pub pages: Vec<String>,
}

/// A picture on a page.
#[derive(Debug, Clone, Default, PartialEq)]
struct Region {
    page: usize,
    page_size: [f32; 2],
    /// Its corner on the page and its size when upright.
    at: [f32; 2],
    size: [f32; 2],
    /// What was cut off at the left and the bottom, and the size before that.
    cut: [f32; 2],
    whole: [f32; 2],
    /// Laid on its side, the top to the left.
    lying: bool,
}

impl Region {
    /// The place on the page of a place on the whole picture, both from 0 to 1 and from the top.
    fn uv(&self, p: [f32; 2]) -> [f32; 2] {
        let x = p[0] * self.whole[0] - self.cut[0];
        let y = p[1] * self.whole[1] - (self.whole[1] - self.cut[1] - self.size[1]);
        let (x, y) = if self.lying { (y, self.size[0] - x) } else { (x, y) };
        [(self.at[0] + x) / self.page_size[0], (self.at[1] + y) / self.page_size[1]]
    }
}

fn read_atlas(text: &str) -> Result<(Vec<String>, HashMap<String, Region>), String> {
    let (mut pages, mut regions) = (Vec::new(), HashMap::new());
    let mut page_size = [1.0; 2];
    let mut name: Option<String> = None;
    let mut region = Region::default();
    let mut in_page = false;
    let numbers = |v: &str| -> Result<Vec<f32>, String> { v.split(',').map(|n| n.trim().parse().map_err(|_| format!("the atlas has {v:?}"))).collect() };
    for line in text.lines().chain([""]) {
        let line = line.trim();
        // Names may contain anything, but only these words are followed by numbers.
        let known = ["size", "filter", "format", "repeat", "pma", "scale", "bounds", "offsets", "rotate", "index", "xy", "orig", "offset", "split", "pad"];
        let pair = line.split_once(':').filter(|(k, _)| known.contains(k));
        if let Some((k, v)) = pair {
            match (k, in_page) {
                ("size", true) => {
                    let n = numbers(v)?;
                    page_size = [n[0], *n.get(1).unwrap_or(&n[0])];
                }
                ("bounds", false) => {
                    let n = numbers(v)?;
                    let [x, y, w, h] = n[..] else { return Err(format!("the atlas has {line:?}")) };
                    (region.at, region.size) = ([x, y], [w, h]);
                    if region.whole == [0.0; 2] {
                        region.whole = [w, h];
                    }
                }
                ("offsets", false) => {
                    let n = numbers(v)?;
                    let [x, y, w, h] = n[..] else { return Err(format!("the atlas has {line:?}")) };
                    (region.cut, region.whole) = ([x, y], [w, h]);
                }
                ("rotate", false) => match v.trim() {
                    "90" | "true" => region.lying = true,
                    "0" | "false" => {}
                    _ => return Err(format!("the atlas has {line:?}")),
                },
                ("xy" | "orig" | "offset", _) => return Err("the atlas is in an old format".into()),
                _ => {}
            }
            continue;
        }
        if let Some(n) = name.take() {
            let r = std::mem::take(&mut region);
            regions.insert(n, Region { page: pages.len() - 1, page_size, ..r });
        }
        if line.is_empty() {
            in_page = false;
            if pages.is_empty() {
                continue;
            }
            page_size = [0.0; 2];
        } else if pages.is_empty() || page_size == [0.0; 2] {
            pages.push(line.to_string());
            page_size = [1.0; 2];
            in_page = true;
        } else {
            in_page = false;
            name = Some(line.to_string());
        }
    }
    Ok((pages, regions))
}

fn num(v: &Value, key: &str, or: f32) -> f32 {
    v[key].as_f64().map_or(or, |n| n as f32)
}

fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str, String> {
    v[key].as_str().ok_or_else(|| format!("a {key} is missing"))
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map_or(&[], |a| a)
}

fn floats(v: &Value) -> Vec<f32> {
    v.as_array().map_or(Vec::new(), |a| a.iter().map(|n| n.as_f64().unwrap_or(0.0) as f32).collect())
}

fn color(hex: Option<&str>) -> [f32; 4] {
    let part = |i: usize| hex.and_then(|h| h.get(i * 2..i * 2 + 2)).and_then(|h| u8::from_str_radix(h, 16).ok()).map_or(1.0, |n| f32::from(n) / 255.0);
    [part(0), part(1), part(2), part(3)]
}

fn prop(name: &str) -> Result<Prop, String> {
    Ok(match name {
        "rotate" => Prop::Turn,
        "x" => Prop::X,
        "y" => Prop::Y,
        "scaleX" => Prop::Wide,
        "scaleY" => Prop::Tall,
        _ => return Err(format!("a bone follows {name}, which is not supported")),
    })
}

type Names = HashMap<String, usize>;

fn find(names: &Names, name: &str) -> Result<usize, String> {
    names.get(name).copied().ok_or_else(|| format!("nothing is called {name}"))
}

/// A list of keys, taken apart into one curve for each of its numbers.
fn curves(keys: &Value, parts: &[(&str, f32)]) -> Vec<Curve> {
    let mut out = vec![Curve::default(); parts.len()];
    for k in keys.as_array().into_iter().flatten() {
        let bends = floats(&k["curve"]);
        for (i, (name, or)) in parts.iter().enumerate() {
            let ease = match bends.get(i * 4..i * 4 + 4) {
                Some(b) => Ease::Bend([b[0], b[1], b[2], b[3]]),
                None if k["curve"] == "stepped" => Ease::Hold,
                None => Ease::Line,
            };
            out[i].0.push(Key { time: num(k, "time", 0.0), value: num(k, name, *or), ease });
        }
    }
    out
}

fn read_move(name: &str, v: &Value, bones: &Names, slots: &Names, links: &Names) -> Result<Move, String> {
    let mut m = Move { name: name.to_string(), length: 0.0, curves: Vec::new(), swaps: Vec::new() };
    let empty = Map::new();
    let group = |g: &str| v[g].as_object().unwrap_or(&empty).iter();
    for (bone, lines) in group("bones") {
        let b = find(bones, bone)?;
        for (kind, keys) in lines.as_object().into_iter().flatten() {
            let (at, parts): (usize, &[(&str, f32)]) = match kind.as_str() {
                "rotate" => (2, &[("value", 0.0)]),
                "translate" => (0, &[("x", 0.0), ("y", 0.0)]),
                "translatex" => (0, &[("value", 0.0)]),
                "translatey" => (1, &[("value", 0.0)]),
                "scale" => (3, &[("x", 1.0), ("y", 1.0)]),
                "scalex" => (3, &[("value", 1.0)]),
                "scaley" => (4, &[("value", 1.0)]),
                "shear" => (5, &[("x", 0.0), ("y", 0.0)]),
                "shearx" => (5, &[("value", 0.0)]),
                "sheary" => (6, &[("value", 0.0)]),
                _ => return Err(format!("{name} changes a bone's {kind}, which is not supported")),
            };
            m.curves.extend(curves(keys, parts).into_iter().enumerate().map(|(i, c)| (Channel::Bone(b, at + i), c)));
        }
    }
    for (link, keys) in group("transform") {
        let l = find(links, link)?;
        m.curves.extend(curves(keys, &[("mixY", 1.0)]).into_iter().map(|c| (Channel::MixY(l), c)));
    }
    for (link, lines) in group("physics") {
        let l = find(links, link)?;
        for (kind, keys) in lines.as_object().into_iter().flatten() {
            if kind != "gravity" {
                return Err(format!("{name} changes the {kind} of a swing, which is not supported"));
            }
            m.curves.extend(curves(keys, &[("value", 0.0)]).into_iter().map(|c| (Channel::Gravity(l), c)));
        }
    }
    for (slot, lines) in group("slots") {
        let s = find(slots, slot)?;
        for (kind, keys) in lines.as_object().into_iter().flatten() {
            if kind != "attachment" {
                return Err(format!("{name} changes a slot's {kind}, which is not supported"));
            }
            m.swaps.push((s, keys.as_array().into_iter().flatten().map(|k| (num(k, "time", 0.0), k["name"].as_str().map(String::from))).collect()));
        }
    }
    if let Some(other) = v.as_object().into_iter().flatten().map(|(k, _)| k).find(|k| !["bones", "slots", "transform", "physics"].contains(&k.as_str())) {
        return Err(format!("{name} changes {other}, which is not supported"));
    }
    let ends = m.curves.iter().map(|(_, c)| c.end()).chain(m.swaps.iter().filter_map(|(_, k)| k.last().map(|k| k.0)));
    m.length = ends.fold(0.0, f32::max);
    Ok(m)
}

fn read_link(v: &Value, bones: &Names) -> Result<Link, String> {
    let name = text(v, "name")?.to_string();
    let group = || list(v, "bones").iter().map(|b| find(bones, b.as_str().unwrap_or_default())).collect::<Result<Vec<usize>, String>>();
    let mix = num(v, "mix", 1.0);
    let act = match text(v, "type")? {
        "ik" => {
            let bones2 = group()?;
            if bones2.is_empty() || bones2.len() > 2 || v["stretch"] == true || v["compress"] == true {
                return Err(format!("{name} is a kind of reach that is not supported"));
            }
            Act::Reach {
                target: find(bones, text(v, "target")?)?,
                bones: bones2,
                mix,
                softness: num(v, "softness", 0.0),
                bend: if v["bendPositive"] == false { -1.0 } else { 1.0 },
            }
        }
        "transform" => {
            if let Some(k) = ["additive", "clamp", "x", "y", "scaleX", "scaleY", "shearY"].iter().find(|k| !v[**k].is_null()) {
                return Err(format!("{name} has {k}, which is not supported"));
            }
            let mut pulls = Vec::new();
            for (from, f) in v["properties"].as_object().into_iter().flatten() {
                for (to, t) in f["to"].as_object().into_iter().flatten() {
                    pulls.push(Pull { from: prop(from)?, from_at: num(f, "offset", 0.0), to: prop(to)?, to_at: num(t, "offset", 0.0), rate: num(t, "scale", 1.0) });
                }
            }
            let (x, wide) = (num(v, "mixX", 1.0), num(v, "mixScaleX", 1.0));
            Act::Follow {
                source: find(bones, text(v, "source")?)?,
                bones: group()?,
                pulls,
                mix: [num(v, "mixRotate", 1.0), x, num(v, "mixY", x), wide, num(v, "mixScaleY", wide)],
                turned: num(v, "rotation", 0.0),
                local_source: v["localSource"] == true,
                local_target: v["localTarget"] == true,
            }
        }
        "physics" => {
            if let Some(k) = ["scaleX", "shearX", "wind"].iter().find(|k| num(v, k, 0.0) != 0.0) {
                return Err(format!("{name} has {k}, which is not supported"));
            }
            Act::Swing {
                bone: find(bones, text(v, "bone")?)?,
                mix: ["rotate", "x", "y"].map(|k| num(v, k, 0.0) * mix),
                step: 1.0 / num(v, "fps", 60.0),
                inertia: num(v, "inertia", 0.5),
                strength: num(v, "strength", 100.0),
                damping: num(v, "damping", 0.85),
                mass: num(v, "mass", 1.0),
                gravity: num(v, "gravity", 0.0),
                limit: num(v, "limit", 5000.0),
            }
        }
        other => return Err(format!("{name} is a {other} constraint, which is not supported")),
    };
    Ok(Link { name, act, skin_only: v["skin"] == true })
}

/// A picture's shape, before it is known where it lies on a page.
fn read_picture(v: &Value, bone: usize) -> Result<Picture, String> {
    let mut p = Picture {
        page: 0,
        color: color(v["color"].as_str()),
        uv: Vec::new(),
        ends: Vec::new(),
        held: Vec::new(),
        triangles: Vec::new(),
        whole: Vec::new(),
    };
    match v["type"].as_str().unwrap_or("region") {
        "region" => {
            let place = Place {
                x: num(v, "x", 0.0),
                y: num(v, "y", 0.0),
                turn: num(v, "rotation", 0.0),
                wide: num(v, "scaleX", 1.0) * num(v, "width", 0.0),
                tall: num(v, "scaleY", 1.0) * num(v, "height", 0.0),
                lean_x: 0.0,
                lean_y: 0.0,
            };
            let f = place.frame();
            for c in [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]] {
                p.whole.push(c);
                p.held.push((bone, f.point([c[0] - 0.5, 0.5 - c[1]]), 1.0));
                p.ends.push(p.held.len() as u32);
            }
            p.triangles = vec![0, 1, 2, 0, 2, 3];
        }
        "mesh" => {
            p.whole = floats(&v["uvs"]).chunks_exact(2).map(|c| [c[0], c[1]]).collect();
            let n = floats(&v["vertices"]);
            if n.len() == p.whole.len() * 2 {
                p.held = n.chunks_exact(2).map(|c| (bone, [c[0], c[1]], 1.0)).collect();
                p.ends = (1..=p.held.len() as u32).collect();
            } else {
                let mut i = 0;
                while i < n.len() {
                    let count = n[i] as usize;
                    for c in n.get(i + 1..i + 1 + count * 4).ok_or("a mesh ends too early")?.chunks_exact(4) {
                        p.held.push((c[0] as usize, [c[1], c[2]], c[3]));
                    }
                    i += 1 + count * 4;
                    p.ends.push(p.held.len() as u32);
                }
            }
            p.triangles = floats(&v["triangles"]).iter().map(|&n| n as u32).collect();
            if p.ends.len() != p.whole.len() || p.triangles.iter().any(|&t| t as usize >= p.whole.len()) {
                return Err("a mesh does not fit together".into());
            }
        }
        other => return Err(format!("a {other} is not supported")),
    }
    Ok(p)
}

impl Rig {
    pub fn read(json: &[u8], atlas: &str) -> Result<Rig, String> {
        let v: Value = serde_json::from_slice(json).map_err(|e| e.to_string())?;
        let (pages, regions) = read_atlas(atlas)?;

        let mut bones: Vec<Bone> = Vec::new();
        let mut bone_names = Names::new();
        for b in list(&v, "bones") {
            let name = text(b, "name")?.to_string();
            let parent = b["parent"].as_str().map(|p| find(&bone_names, p)).transpose()?;
            let upright = match b["inherit"].as_str() {
                None | Some("normal") => false,
                Some("noRotationOrReflection") => true,
                Some(other) => return Err(format!("{name} inherits {other}, which is not supported")),
            };
            let place = Place {
                x: num(b, "x", 0.0),
                y: num(b, "y", 0.0),
                turn: num(b, "rotation", 0.0),
                wide: num(b, "scaleX", 1.0),
                tall: num(b, "scaleY", 1.0),
                lean_x: num(b, "shearX", 0.0),
                lean_y: num(b, "shearY", 0.0),
            };
            if let Some(p) = parent {
                let me = bones.len();
                bones[p].children.push(me);
            }
            bone_names.insert(name.clone(), bones.len());
            bones.push(Bone { name, parent, children: Vec::new(), length: num(b, "length", 0.0), place, upright, skin_only: b["skin"] == true });
        }

        let (mut slots, mut slot_names) = (Vec::new(), Names::new());
        for s in list(&v, "slots") {
            let name = text(s, "name")?.to_string();
            let blend = match s["blend"].as_str() {
                None | Some("normal") => Blend::Normal,
                Some("additive") => Blend::Add,
                Some("multiply") => Blend::Multiply,
                Some("screen") => Blend::Screen,
                Some(other) => return Err(format!("{name} blends with {other}")),
            };
            slot_names.insert(name.clone(), slots.len());
            slots.push(Slot { name, bone: find(&bone_names, text(s, "bone")?)?, picture: s["attachment"].as_str().map(String::from), blend });
        }

        let (mut links, mut link_names) = (Vec::new(), Names::new());
        for c in list(&v, "constraints") {
            let link = read_link(c, &bone_names)?;
            link_names.insert(link.name.clone(), links.len());
            links.push(link);
        }

        let mut pictures: Vec<Picture> = Vec::new();
        let mut skins: Vec<Skin> = Vec::new();
        // Pictures with another one's shape: which, whose skin, whose name.
        let mut borrowed: Vec<(usize, usize, String, String, [f32; 4])> = Vec::new();
        let mut on_page: Vec<String> = Vec::new();
        for s in list(&v, "skins") {
            let mut skin = Skin { name: text(s, "name")?.to_string(), ..Default::default() };
            for b in list(s, "bones") {
                skin.bones.push(find(&bone_names, b.as_str().unwrap_or_default())?);
            }
            for l in ["ik", "transform", "physics"].iter().flat_map(|k| list(s, k)) {
                skin.links.push(find(&link_names, l.as_str().unwrap_or_default())?);
            }
            for (slot, all) in s["attachments"].as_object().into_iter().flatten() {
                let slot = find(&slot_names, slot)?;
                for (key, a) in all.as_object().into_iter().flatten() {
                    let name = a["name"].as_str().unwrap_or(key);
                    on_page.push(a["path"].as_str().unwrap_or(name).to_string());
                    skin.pictures.insert((slot, key.clone()), pictures.len());
                    if a["type"] == "linkedmesh" {
                        let source = a["source"].as_str().or(a["parent"].as_str()).ok_or_else(|| format!("{key} has no source"))?;
                        borrowed.push((pictures.len(), slot, a["skin"].as_str().unwrap_or("default").to_string(), source.to_string(), color(a["color"].as_str())));
                        pictures.push(Picture { page: 0, color: [1.0; 4], uv: vec![], ends: vec![], held: vec![], triangles: vec![], whole: vec![] });
                    } else {
                        pictures.push(read_picture(a, slots[slot].bone).map_err(|e| format!("{key}: {e}"))?);
                    }
                }
            }
            skins.push(skin);
        }
        for (me, slot, skin, source, color) in borrowed {
            let from = skins.iter().find(|s| s.name == skin).and_then(|s| s.pictures.get(&(slot, source.clone()))).ok_or_else(|| format!("no {source} in {skin}"))?;
            pictures[me] = Picture { color, ..pictures[*from].clone() };
        }
        for (p, name) in pictures.iter_mut().zip(&on_page) {
            let r = regions.get(name).ok_or_else(|| format!("{name} is on no page"))?;
            p.page = r.page;
            // Nothing is drawn where the picture was cut off, so a quad may stay whole.
            p.uv = p.whole.iter().map(|&c| r.uv(c)).collect();
            if p.triangles.len() == 6 && p.whole[0] == [0.0; 2] && p.whole.len() == 4 && p.held.len() == 4 && r.size != r.whole {
                p.trim(r);
            }
            if p.held.iter().any(|h| h.0 >= bones.len()) {
                return Err(format!("{name} hangs on a bone that is not there"));
            }
        }

        let mut moves = Vec::new();
        for (name, m) in v["animations"].as_object().into_iter().flatten() {
            moves.push(read_move(name, m, &bone_names, &slot_names, &link_names)?);
        }
        Ok(Rig { bones, slots, pictures, skins, links, moves, pages })
    }

    pub fn skin(&self, name: &str) -> Option<usize> {
        self.skins.iter().position(|s| s.name == name)
    }

    /// The pages that a skin's pictures and the default ones are on.
    pub fn pages_of(&self, skin: &str) -> Vec<usize> {
        let mut pages: Vec<usize> = self
            .skins
            .iter()
            .filter(|s| s.name == skin || s.name == "default")
            .flat_map(|s| s.pictures.values().map(|&p| self.pictures[p].page))
            .collect();
        pages.sort_unstable();
        pages.dedup();
        pages
    }

    pub fn find_move(&self, name: &str) -> Option<usize> {
        self.moves.iter().position(|m| m.name == name)
    }
}

impl Picture {
    /// Make a rectangle as small as what is left of its picture, so that it
    /// does not show its neighbours on the page.
    fn trim(&mut self, r: &Region) {
        let (left, top) = (r.cut[0] / r.whole[0], (r.whole[1] - r.cut[1] - r.size[1]) / r.whole[1]);
        let (right, bottom) = (left + r.size[0] / r.whole[0], top + r.size[1] / r.whole[1]);
        let corner = |i: usize| self.held[i].1;
        let (o, x, y) = (corner(0), corner(1), corner(3));
        let place = |u: f32, v: f32| [0, 1].map(|k| o[k] + (x[k] - o[k]) * u + (y[k] - o[k]) * v);
        let new = [(left, top), (right, top), (right, bottom), (left, bottom)];
        let places = new.map(|(u, v)| place(u, v));
        for (i, (u, v)) in new.into_iter().enumerate() {
            self.held[i].1 = places[i];
            self.uv[i] = r.uv([u, v]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ATLAS: &str = "p.png\nsize:100,50\nfilter:Linear,Linear\nhead: big\nbounds:10,20,30,10\noffsets:1,2,40,20\nside\nbounds:50,0,20,40\nrotate:90\n\nq.png\nsize:10,10\nlast\nbounds:0,0,10,10\n";

    #[test]
    fn atlas() {
        let (pages, r) = read_atlas(ATLAS).unwrap();
        assert_eq!(pages, ["p.png", "q.png"]);
        assert_eq!(r.len(), 3);
        let head = &r["head: big"];
        assert_eq!((head.size, head.cut, head.whole, head.page), ([30.0, 10.0], [1.0, 2.0], [40.0, 20.0], 0));
        // The left edge of what is left, 8 from the top of the whole.
        assert_eq!(head.uv([1.0 / 40.0, 8.0 / 20.0]), [0.1, 0.4]);
        // On its side: the top left corner is at the bottom left.
        let side = &r["side"];
        assert_eq!(side.uv([0.0, 0.0]), [0.5, 0.4]);
        assert_eq!(side.uv([1.0, 1.0]), [0.9, 0.0]);
        assert_eq!(r["last"].page, 1);
    }
}
