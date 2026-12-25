// SPDX-License-Identifier: GPL-3.0-or-later
//! The game's UI scene (ui.json): a tree of rect nodes with components.
//!
//! The tree lives in an arena so prefabs (choice buttons, save slots, log
//! lines) can be instantiated at run time. Layout follows the rules of
//! Unity's RectTransform: anchors relative to the parent rect, a size delta,
//! a pivot and an anchored position; layout groups place their children.
//! Coordinates here are canvas units with y pointing down, origin top left.

pub mod text;

use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub type NodeId = usize;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.w && py < self.y + self.h
    }
    pub fn intersect(&self, o: &Rect) -> Rect {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = (self.x + self.w).min(o.x + o.w);
        let y1 = (self.y + self.h).min(o.y + o.h);
        Rect { x: x0, y: y0, w: (x1 - x0).max(0.0), h: (y1 - y0).max(0.0) }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RectT {
    pub amin: [f32; 2],
    pub amax: [f32; 2],
    pub apos: [f32; 2],
    pub size: [f32; 2],
    pub pivot: [f32; 2],
    pub scale: [f32; 2],
    /// Turned half way round (a rotation of 180 degrees in the plane).
    pub turned: bool,
    /// Plain Transform (no RectTransform): only the local position counts.
    pub plain: bool,
    pub pos: [f32; 2],
}

#[derive(Debug, Clone)]
pub struct Comp {
    pub kind: String,
    /// Id from ui.json (unique per instance after cloning).
    pub id: String,
    pub enabled: bool,
    pub data: Value,
}

#[derive(Debug, Clone)]
pub struct Node {
    pub name: String,
    pub active: bool,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub rect: RectT,
    pub comps: Vec<Comp>,
    /// Computed each layout pass.
    pub world: Rect,
    pub clip: Option<Rect>,
    pub alpha: f32,
    /// Scroll offset applied to children (ScrollRect content).
    pub scroll: [f32; 2],
    /// The scroll the last layout placed the children with.
    pub laid_scroll: [f32; 2],
    /// Runtime text override (message text, names, labels).
    pub text: Option<String>,
    /// Runtime image override: a pak image key.
    pub image: Option<String>,
    pub tint: Option<[f32; 4]>,
    /// Runtime position from the screen centre, y up (GuiPosition); an axis
    /// left out stays where the layout puts it.
    pub screen_pos: Option<[Option<f32>; 2]>,
    /// The node's (Rect)Transform id: references to it mean this node.
    pub tf: Option<String>,
    /// Accumulated transform scale (text and images inside scaled nodes).
    pub gscale: f32,
    /// Mirrored left to right (a negative scale).
    pub flip: bool,
    /// Turned half way round, by its own turn or a parent's.
    pub turned: bool,
    pub dead: bool,
}

/// A Unity bool that may be stored as true/false or 1/0; missing means true.
fn flag(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_i64() != Some(0),
        _ => true,
    }
}

fn f2(v: &Value) -> [f32; 2] {
    match v.as_array() {
        Some(a) if a.len() >= 2 => [a[0].as_f64().unwrap_or(0.0) as f32, a[1].as_f64().unwrap_or(0.0) as f32],
        _ => [0.0, 0.0],
    }
}

/// Unity stores flags as numbers, but some exports have true and false.
fn numbers(v: &Value) -> Value {
    match v {
        Value::Bool(b) => Value::from(*b as i64),
        Value::Array(a) => Value::Array(a.iter().map(numbers).collect()),
        Value::Object(m) => Value::Object(m.iter().map(|(k, v)| (k.clone(), numbers(v))).collect()),
        v => v.clone(),
    }
}

pub fn fnum(v: &Value) -> f32 {
    v.as_f64().unwrap_or(0.0) as f32
}

pub fn color(v: &Value) -> [f32; 4] {
    if v.is_null() {
        return [1.0; 4];
    }
    [fnum(&v["r"]), fnum(&v["g"]), fnum(&v["b"]), v["a"].as_f64().unwrap_or(1.0) as f32]
}

pub struct Ui {
    pub nodes: Vec<Node>,
    pub roots: Vec<NodeId>,
    /// ui.json node id -> arena index (scene and prefab originals).
    pub by_src: HashMap<String, NodeId>,
    /// Component id -> (node, index in comps).
    pub comp_at: HashMap<String, (NodeId, usize)>,
    /// Transform id -> node.
    pub tf_at: HashMap<String, NodeId>,
    pub sprites: HashMap<String, [f32; 4]>,
    /// Tight sprites: [left, top, w, h, full w, full h] of the stored image
    /// inside the sprite's full rect.
    pub trims: HashMap<String, [f32; 6]>,
    pub assets: Value,
    /// TextMeshPro font assets that matter to drawing: name -> scale and own characters.
    pub tmp_fonts: HashMap<String, (f32, Arc<HashSet<char>>)>,
    pub width: f32,
    pub height: f32,
    next_clone: usize,
}

impl Ui {
    pub fn load(j: &Value, width: f32, height: f32) -> Ui {
        let mut ui = Ui {
            nodes: Vec::new(),
            roots: Vec::new(),
            by_src: HashMap::new(),
            comp_at: HashMap::new(),
            tf_at: HashMap::new(),
            sprites: HashMap::new(),
            trims: HashMap::new(),
            assets: j["assets"].clone(),
            tmp_fonts: j["tmp_fonts"].as_object().map_or_else(HashMap::new, |m| {
                m.iter()
                    .map(|(k, v)| (k.clone(), (v["scale"].as_f64().unwrap_or(1.0) as f32, Arc::new(v["chars"].as_str().unwrap_or("").chars().collect()))))
                    .collect()
            }),
            width,
            height,
            next_clone: 0,
        };
        if let Some(m) = j["sprites"].as_object() {
            for (k, v) in m {
                let b = &v["border"];
                let f = |i: usize| b.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
                ui.sprites.insert(k.clone(), [f(0), f(1), f(2), f(3)]);
                if let Some(t) = v["trim"].as_array().filter(|t| t.len() == 6) {
                    let g = |i: usize| t[i].as_f64().unwrap_or(0.0) as f32;
                    if g(4) > 0.0 && g(5) > 0.0 {
                        ui.trims.insert(k.clone(), [g(0), g(1), g(2), g(3), g(4), g(5)]);
                    }
                }
            }
        }
        let nodes = match j["nodes"].as_object() {
            Some(n) => n,
            None => return ui,
        };
        for (id, n) in nodes {
            if n.is_null() {
                continue;
            }
            let idx = ui.nodes.len();
            ui.by_src.insert(id.clone(), idx);
            let r = &n["rect"];
            let plain = r["amin"].is_null();
            let rect = RectT {
                amin: f2(&r["amin"]),
                amax: f2(&r["amax"]),
                apos: f2(&r["apos"]),
                size: f2(&r["size"]),
                pivot: if plain { [0.5, 0.5] } else { f2(&r["pivot"]) },
                turned: r["rot"][2].as_f64().is_some_and(|z| z.abs() > 0.999),
                scale: {
                    let s = f2(&r["scale"]);
                    if s == [0.0, 0.0] && r["scale"].is_null() {
                        [1.0, 1.0]
                    } else {
                        s
                    }
                },
                plain,
                pos: f2(&r["pos"]),
            };
            let comps = n["comps"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|c| Comp {
                            kind: c["type"].as_str().unwrap_or("").to_string(),
                            id: match &c["id"] {
                                Value::String(s) => s.clone(),
                                v => v.to_string(),
                            },
                            enabled: flag(&c["enabled"]),
                            data: numbers(c),
                        })
                        .collect()
                })
                .unwrap_or_default();
            ui.nodes.push(Node {
                name: n["name"].as_str().unwrap_or("").to_string(),
                active: flag(&n["active"]),
                parent: None,
                children: Vec::new(),
                rect,
                comps,
                world: Rect::default(),
                clip: None,
                alpha: 1.0,
                scroll: [0.0, 0.0],
                laid_scroll: [0.0, 0.0],
                text: None,
                image: None,
                tint: None,
                screen_pos: None,
                gscale: 1.0,
                flip: false,
                turned: false,
                tf: n["tf"].as_str().map(|s| s.to_string()).or_else(|| n["tf"].as_i64().map(|x| x.to_string())),
                dead: false,
            });
        }
        for (id, n) in nodes {
            let Some(&idx) = ui.by_src.get(id) else { continue };
            let kids: Vec<NodeId> = n["children"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|c| {
                            let k = match c {
                                Value::String(s) => s.clone(),
                                v => v.to_string(),
                            };
                            ui.by_src.get(&k).copied()
                        })
                        .collect()
                })
                .unwrap_or_default();
            for &k in &kids {
                ui.nodes[k].parent = Some(idx);
            }
            ui.nodes[idx].children = kids;
        }
        if let Some(r) = j["root"].as_array() {
            for id in r {
                let k = match id {
                    Value::String(s) => s.clone(),
                    v => v.to_string(),
                };
                if let Some(&i) = ui.by_src.get(&k) {
                    ui.roots.push(i);
                }
            }
        }
        ui.index_comps();
        ui
    }

    fn index_comps(&mut self) {
        self.comp_at.clear();
        for (i, n) in self.nodes.iter().enumerate() {
            if n.dead {
                continue;
            }
            for (j, c) in n.comps.iter().enumerate() {
                self.comp_at.insert(c.id.clone(), (i, j));
            }
            if let Some(t) = &n.tf {
                self.tf_at.insert(t.clone(), i);
            }
        }
    }

    /// Resolve a {"node": id} or {"comp": id} reference to a node.
    pub fn ref_node(&self, v: &Value) -> Option<NodeId> {
        let key = |x: &Value| match x {
            Value::String(s) => s.clone(),
            v => v.to_string(),
        };
        if !v["node"].is_null() {
            return self.by_src.get(&key(&v["node"])).copied();
        }
        if !v["comp"].is_null() {
            let k = key(&v["comp"]);
            return self.comp_at.get(&k).map(|&(n, _)| n).or_else(|| self.tf_at.get(&k).copied());
        }
        None
    }

    pub fn ref_comp(&self, v: &Value) -> Option<(NodeId, usize)> {
        let k = match &v["comp"] {
            Value::String(s) => s.clone(),
            Value::Null => return None,
            v => v.to_string(),
        };
        self.comp_at.get(&k).copied()
    }

    pub fn comp(&self, n: NodeId, kind: &str) -> Option<&Comp> {
        self.nodes[n].comps.iter().find(|c| c.kind == kind)
    }
    pub fn has(&self, n: NodeId, kind: &str) -> bool {
        self.comp(n, kind).is_some()
    }

    /// First node (depth first from the roots) with a name.
    pub fn find(&self, name: &str) -> Option<NodeId> {
        let mut stack: Vec<NodeId> = self.roots.iter().rev().copied().collect();
        while let Some(n) = stack.pop() {
            if self.nodes[n].dead {
                continue;
            }
            if self.nodes[n].name == name {
                return Some(n);
            }
            stack.extend(self.nodes[n].children.iter().rev());
        }
        None
    }

    /// A descendant of `root` with this name.
    pub fn find_in(&self, root: NodeId, name: &str) -> Option<NodeId> {
        let mut stack = vec![root];
        while let Some(n) = stack.pop() {
            if self.nodes[n].name == name && n != root {
                return Some(n);
            }
            stack.extend(self.nodes[n].children.iter().rev());
        }
        None
    }

    /// The first node with a component of this type.
    pub fn find_comp(&self, kind: &str) -> Option<NodeId> {
        let mut stack: Vec<NodeId> = self.roots.iter().rev().copied().collect();
        while let Some(n) = stack.pop() {
            if self.nodes[n].comps.iter().any(|c| c.kind == kind) {
                return Some(n);
            }
            stack.extend(self.nodes[n].children.iter().rev());
        }
        None
    }

    pub fn descendants_with(&self, root: NodeId, kind: &str) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![root];
        while let Some(n) = stack.pop() {
            if self.nodes[n].comps.iter().any(|c| c.kind == kind) {
                out.push(n);
            }
            stack.extend(self.nodes[n].children.iter().rev());
        }
        out
    }

    /// Active in the hierarchy: this node and all its parents are active.
    pub fn visible(&self, mut n: NodeId) -> bool {
        loop {
            if !self.nodes[n].active || self.nodes[n].dead {
                return false;
            }
            match self.nodes[n].parent {
                Some(p) => n = p,
                None => return self.roots.contains(&n),
            }
        }
    }

    pub fn set_active(&mut self, n: NodeId, on: bool) {
        self.nodes[n].active = on;
    }

    /// Copy a prefab (or any subtree) under a parent. Returns the new root.
    pub fn instantiate(&mut self, src: NodeId, parent: NodeId) -> NodeId {
        self.next_clone += 1;
        let tag = format!("#{}", self.next_clone);
        let mut map: HashMap<NodeId, NodeId> = HashMap::new();
        let mut order = vec![src];
        let mut i = 0;
        while i < order.len() {
            let n = order[i];
            order.extend(self.nodes[n].children.clone());
            i += 1;
        }
        for &n in &order {
            let mut c = self.nodes[n].clone();
            c.children.clear();
            for comp in &mut c.comps {
                comp.id = format!("{}{tag}", comp.id);
            }
            c.tf = c.tf.map(|t| format!("{t}{tag}"));
            map.insert(n, self.nodes.len());
            self.nodes.push(c);
        }
        // Component ids inside the copy point at the copy.
        let ids: HashMap<String, String> = order
            .iter()
            .flat_map(|&n| {
                let node = &self.nodes[n];
                node.comps.iter().map(|c| c.id.clone()).chain(node.tf.clone()).map(|id| (id.clone(), format!("{id}{tag}"))).collect::<Vec<_>>()
            })
            .collect();
        let node_ids: HashMap<String, String> = self
            .by_src
            .iter()
            .filter(|(_, &v)| map.contains_key(&v))
            .map(|(k, _)| (k.clone(), format!("{k}{tag}")))
            .chain(std::iter::empty())
            .collect();
        for (&old, &new) in &map {
            self.nodes[new].children = self.nodes[old].children.iter().map(|c| map[c]).collect();
            for &c in &self.nodes[new].children.clone() {
                self.nodes[c].parent = Some(new);
            }
            for comp in &mut self.nodes[new].comps {
                remap(&mut comp.data, &ids, &node_ids);
            }
        }
        for (k, v) in node_ids {
            let orig = self.by_src[&k];
            self.by_src.insert(v, map[&orig]);
        }
        let root = map[&src];
        self.nodes[root].parent = Some(parent);
        self.nodes[root].active = true;
        self.nodes[parent].children.push(root);
        for &new in map.values() {
            for (j, c) in self.nodes[new].comps.iter().enumerate() {
                self.comp_at.insert(c.id.clone(), (new, j));
            }
            if let Some(t) = self.nodes[new].tf.clone() {
                self.tf_at.insert(t, new);
            }
        }
        root
    }

    /// Remove instantiated children of a node.
    pub fn clear_children(&mut self, parent: NodeId) {
        let kids = std::mem::take(&mut self.nodes[parent].children);
        let mut stack = kids;
        while let Some(n) = stack.pop() {
            self.nodes[n].dead = true;
            for c in &self.nodes[n].comps {
                self.comp_at.remove(&c.id);
            }
            stack.extend(self.nodes[n].children.clone());
        }
    }

    pub fn remove(&mut self, n: NodeId) {
        if let Some(p) = self.nodes[n].parent {
            self.nodes[p].children.retain(|&c| c != n);
        }
        let mut stack = vec![n];
        while let Some(x) = stack.pop() {
            self.nodes[x].dead = true;
            for c in &self.nodes[x].comps {
                self.comp_at.remove(&c.id);
            }
            stack.extend(self.nodes[x].children.clone());
        }
    }

    // ---- layout ----

    /// A canvas with no canvas above it: it covers the screen.
    pub fn is_root_canvas(&self, n: NodeId) -> bool {
        if !self.is_canvas(n) {
            return false;
        }
        let mut p = self.nodes[n].parent;
        while let Some(q) = p {
            if self.is_canvas(q) {
                return false;
            }
            p = self.nodes[q].parent;
        }
        true
    }

    pub fn layout(&mut self) {
        let screen = Rect { x: 0.0, y: 0.0, w: self.width, h: self.height };
        for r in self.roots.clone() {
            self.layout_node(r, screen, None, 1.0);
        }
        // Scroll views whose scrollbar auto-hides show it only when the content overflows.
        let mut changed = false;
        for n in 0..self.nodes.len() {
            if self.nodes[n].dead || !self.nodes[n].active {
                continue;
            }
            let Some(c) = self.comp(n, "ScrollRect") else { continue };
            let autohide = c.data["m_VerticalScrollbarVisibility"].as_i64().unwrap_or(0) != 0;
            let (content, bar) = (self.ref_node(&c.data["m_Content"]), self.ref_node(&c.data["m_VerticalScrollbar"]));
            // The handle shows the visible fraction and the scroll position (top = 1).
            if let (Some(content), Some(bar)) = (content, bar) {
                let view = self.nodes[n].world.h.max(1.0);
                let (top, bottom) = self.content_bounds(content);
                let size = (view / (bottom - top).max(view)).clamp(0.0, 1.0);
                let (lo, hi) = self.scroll_range(self.nodes[n].world, content);
                let value = if hi - lo > 0.5 { ((self.nodes[content].scroll[1] - lo) / (hi - lo)).clamp(0.0, 1.0) } else { 1.0 };
                if let Some(h) = self.comp(bar, "Scrollbar").and_then(|sb| self.ref_node(&sb.data["m_HandleRect"])) {
                    let lo = (1.0 - size) * value;
                    let (amin, amax) = ([0.0, lo], [1.0, lo + size]);
                    if self.nodes[h].rect.amin != amin || self.nodes[h].rect.amax != amax {
                        self.nodes[h].rect.amin = amin;
                        self.nodes[h].rect.amax = amax;
                        changed = true;
                    }
                }
            }
            if !autohide {
                continue;
            }
            if let (Some(content), Some(bar)) = (content, bar) {
                let (top, bottom) = self.content_bounds(content);
                let need = bottom - top > self.nodes[n].world.h + 0.5;
                if self.nodes[bar].active != need {
                    self.nodes[bar].active = need;
                    changed = true;
                }
            }
        }
        if changed {
            for r in self.roots.clone() {
                self.layout_node(r, screen, None, 1.0);
            }
        }
    }

    fn layout_node(&mut self, n: NodeId, parent: Rect, clip: Option<Rect>, alpha: f32) {
        let world = if self.is_root_canvas(n) {
            Rect { x: 0.0, y: 0.0, w: self.width, h: self.height }
        } else if let Some([x, y]) = self.nodes[n].screen_pos {
            let r = place(&self.nodes[n].rect, parent);
            let p = self.nodes[n].rect.pivot;
            Rect {
                x: x.map_or(r.x, |x| self.width / 2.0 + x - r.w * p[0]),
                y: y.map_or(r.y, |y| self.height / 2.0 - y - r.h * (1.0 - p[1])),
                w: r.w,
                h: r.h,
            }
        } else {
            place(&self.nodes[n].rect, parent)
        };
        self.nodes[n].world = world;
        self.nodes[n].clip = clip;
        self.nodes[n].gscale = 1.0;
        self.nodes[n].flip = false;
        self.nodes[n].turned = false;
        let mut a = alpha;
        if let Some(cg) = self.comp(n, "CanvasGroup") {
            a *= cg.data["m_Alpha"].as_f64().unwrap_or(1.0) as f32;
        }
        self.nodes[n].alpha = a;
        let mut child_clip = clip;
        if self.comp(n, "Mask").is_some_and(|c| c.enabled) || self.comp(n, "RectMask2D").is_some_and(|c| c.enabled) {
            child_clip = Some(match clip {
                Some(c) => c.intersect(&world),
                None => world,
            });
        }
        let kids = self.nodes[n].children.clone();
        let scroll = self.nodes[n].scroll;
        self.nodes[n].laid_scroll = scroll;
        let inner = Rect { x: world.x + scroll[0], y: world.y + scroll[1], ..world };
        // Layout groups size and place their children first.
        let placed = self.group_layout(n, inner, &kids);
        for (i, &k) in kids.iter().enumerate() {
            if !self.nodes[k].active || self.nodes[k].dead {
                continue;
            }
            match placed.as_ref().and_then(|p| p.get(i).copied().flatten()) {
                Some(r) => {
                    self.nodes[k].world = r;
                    self.layout_children_of(k, r, child_clip, a);
                }
                None => self.layout_node(k, inner, child_clip, a),
            }
        }
        self.apply_scale(n);
        self.apply_turn(n);
    }

    /// Scale a laid-out subtree about the node's pivot (its localScale).
    fn apply_scale(&mut self, n: NodeId) {
        let s = self.nodes[n].rect.scale;
        // Root canvases are sized to the screen; their stored scale is meaningless.
        if self.is_root_canvas(n) {
            return;
        }
        if (s[0] - 1.0).abs() < 1e-4 && (s[1] - 1.0).abs() < 1e-4 {
            return;
        }
        let w = self.nodes[n].world;
        let pv = self.nodes[n].rect.pivot;
        let (px, py) = (w.x + w.w * pv[0], w.y + w.h * (1.0 - pv[1]));
        let f = |r: Rect| Rect { x: px + (r.x - px) * s[0], y: py + (r.y - py) * s[1], w: r.w * s[0], h: r.h * s[1] };
        let mut stack = vec![n];
        while let Some(k) = stack.pop() {
            let nd = &mut self.nodes[k];
            nd.world = f(nd.world);
            if k != n {
                nd.clip = nd.clip.map(f);
            }
            nd.gscale *= s[1].abs();
            if s[0] < 0.0 {
                nd.flip = !nd.flip;
                nd.world.x += nd.world.w;
                nd.world.w = -nd.world.w;
            }
            stack.extend(self.nodes[k].children.iter().copied());
        }
    }

    /// Turn a laid-out subtree half way round the node's pivot. Only places
    /// move: a picture is still drawn upright, which is right for one turned
    /// twice, such as a page icon inside its root.
    fn apply_turn(&mut self, n: NodeId) {
        if !self.nodes[n].rect.turned || self.is_root_canvas(n) {
            return;
        }
        let w = self.nodes[n].world;
        let pv = self.nodes[n].rect.pivot;
        let about = (w.x + w.w * pv[0], w.y + w.h * (1.0 - pv[1]));
        let mut stack = vec![n];
        while let Some(k) = stack.pop() {
            let nd = &mut self.nodes[k];
            nd.world = turn(nd.world, about);
            nd.turned = !nd.turned;
            if k != n {
                nd.clip = nd.clip.map(|c| turn(c, about));
            }
            stack.extend(nd.children.iter().copied());
        }
    }

    fn layout_children_of(&mut self, n: NodeId, world: Rect, clip: Option<Rect>, alpha: f32) {
        self.nodes[n].clip = clip;
        self.nodes[n].gscale = 1.0;
        self.nodes[n].flip = false;
        self.nodes[n].turned = false;
        let mut a = alpha;
        if let Some(cg) = self.comp(n, "CanvasGroup") {
            a *= cg.data["m_Alpha"].as_f64().unwrap_or(1.0) as f32;
        }
        self.nodes[n].alpha = a;
        let mut child_clip = clip;
        if self.comp(n, "Mask").is_some_and(|c| c.enabled) {
            child_clip = Some(match clip {
                Some(c) => c.intersect(&world),
                None => world,
            });
        }
        let kids = self.nodes[n].children.clone();
        let placed = self.group_layout(n, world, &kids);
        for (i, &k) in kids.iter().enumerate() {
            if !self.nodes[k].active || self.nodes[k].dead {
                continue;
            }
            match placed.as_ref().and_then(|p| p.get(i).copied().flatten()) {
                Some(r) => {
                    self.nodes[k].world = r;
                    self.layout_children_of(k, r, child_clip, a);
                }
                None => self.layout_node(k, world, child_clip, a),
            }
        }
        self.apply_scale(n);
        self.apply_turn(n);
    }

    /// Lay out a prefab on its own: its parent's centre is at `at`, and one
    /// of its units is `unit` canvas units.
    pub fn layout_alone(&mut self, n: NodeId, at: (f32, f32), unit: f32, alpha: f32) {
        let r = &self.nodes[n].rect;
        let ([dx, dy], [w, h]) = if r.plain { (r.pos, [0.0, 0.0]) } else { (r.apos, r.size) };
        let world = Rect { x: at.0 + dx - w * r.pivot[0], y: at.1 - dy - h * (1.0 - r.pivot[1]), w, h };
        self.nodes[n].world = world;
        self.layout_children_of(n, world, None, alpha);
        let mut stack = vec![n];
        while let Some(k) = stack.pop() {
            let nd = &mut self.nodes[k];
            let f = |r: Rect| Rect { x: at.0 + (r.x - at.0) * unit, y: at.1 + (r.y - at.1) * unit, w: r.w * unit, h: r.h * unit };
            nd.world = f(nd.world);
            nd.clip = nd.clip.map(f);
            nd.gscale *= unit;
            stack.extend(nd.children.iter().copied());
        }
    }

    fn is_canvas(&self, n: NodeId) -> bool {
        self.has(n, "Canvas")
    }

    /// The preferred size of a child in a layout group.
    fn preferred(&self, n: NodeId) -> [f32; 2] {
        let r = &self.nodes[n].rect;
        let mut s = r.size;
        if let Some(le) = self.comp(n, "LayoutElement") {
            let pw = fnum(&le.data["m_PreferredWidth"]);
            let ph = fnum(&le.data["m_PreferredHeight"]);
            let mw = fnum(&le.data["m_MinWidth"]);
            let mh = fnum(&le.data["m_MinHeight"]);
            if pw > 0.0 {
                s[0] = pw;
            } else if mw > 0.0 {
                s[0] = s[0].max(mw);
            }
            if ph > 0.0 {
                s[1] = ph;
            } else if mh > 0.0 {
                s[1] = s[1].max(mh);
            }
        }
        s
    }

    fn group_layout(&self, n: NodeId, area: Rect, kids: &[NodeId]) -> Option<Vec<Option<Rect>>> {
        let node = &self.nodes[n];
        // Utage's align groups: children keep their own size and are stacked.
        if let Some(g) = node.comps.iter().find(|c| c.enabled && matches!(c.kind.as_str(), "UguiVerticalAlignGroup" | "UguiHorizontalAlignGroup")) {
            let d = &g.data;
            let vertical = g.kind == "UguiVerticalAlignGroup";
            let space = fnum(&d["space"]);
            let reverse = d["direction"].as_i64() == Some(1);
            let mut out = vec![None; kids.len()];
            let mut cur = if vertical { area.y + fnum(&d["paddingTop"]) } else { area.x + fnum(&d["paddingLeft"]) };
            let idx: Vec<usize> = if reverse { (0..kids.len()).rev().collect() } else { (0..kids.len()).collect() };
            for i in idx {
                let k = kids[i];
                if !self.nodes[k].active || self.nodes[k].dead {
                    continue;
                }
                let mut r = place(&self.nodes[k].rect, area);
                if vertical {
                    r.y = cur;
                    cur += r.h + space;
                } else {
                    r.x = cur;
                    cur += r.w + space;
                }
                out[i] = Some(r);
            }
            // isAutoResize: the group shrinks or grows to its content around its pivot.
            if d["isAutoResize"].as_i64().unwrap_or(0) != 0 || d["isAutoResize"].as_bool() == Some(true) {
                let start = if vertical { area.y + fnum(&d["paddingTop"]) } else { area.x + fnum(&d["paddingLeft"]) };
                let used = (cur - start - space).max(0.0)
                    + if vertical { fnum(&d["paddingTop"]) + fnum(&d["paddingBottom"]) } else { fnum(&d["paddingLeft"]) + fnum(&d["paddingRight"]) };
                let pv = node.rect.pivot;
                let shift = if vertical { (area.h - used) * (1.0 - pv[1]) } else { (area.w - used) * pv[0] };
                for r in out.iter_mut().flatten() {
                    if vertical {
                        r.y += shift;
                    } else {
                        r.x += shift;
                    }
                }
            }
            return Some(out);
        }
        let g = node.comps.iter().find(|c| {
            c.enabled && matches!(c.kind.as_str(), "VerticalLayoutGroup" | "HorizontalLayoutGroup" | "GridLayoutGroup")
        })?;
        let d = &g.data;
        let pad = &d["m_Padding"];
        let (pl, pr, pt, pb) = (fnum(&pad["m_Left"]), fnum(&pad["m_Right"]), fnum(&pad["m_Top"]), fnum(&pad["m_Bottom"]));
        let spacing = d["m_Spacing"].clone();
        let align = d["m_ChildAlignment"].as_i64().unwrap_or(0);
        let (ax, ay) = ((align % 3) as f32 * 0.5, (align / 3) as f32 * 0.5);
        let inner = Rect { x: area.x + pl, y: area.y + pt, w: area.w - pl - pr, h: area.h - pt - pb };
        let live: Vec<usize> = kids
            .iter()
            .enumerate()
            .filter(|(_, &k)| {
                self.nodes[k].active
                    && !self.nodes[k].dead
                    && !self.comp(k, "LayoutElement").is_some_and(|le| le.data["m_IgnoreLayout"].as_i64() == Some(1))
            })
            .map(|(i, _)| i)
            .collect();
        let mut out = vec![None; kids.len()];
        if g.kind == "GridLayoutGroup" {
            let cell = [fnum(&d["m_CellSize"]["x"]), fnum(&d["m_CellSize"]["y"])];
            let sp = [fnum(&spacing["x"]), fnum(&spacing["y"])];
            let constraint = d["m_Constraint"].as_i64().unwrap_or(0);
            let count = d["m_ConstraintCount"].as_i64().unwrap_or(1).max(1) as usize;
            let cols = match constraint {
                1 => count,
                2 => live.len().div_ceil(count).max(1),
                _ => (((inner.w + sp[0]) / (cell[0] + sp[0])).floor() as usize).max(1),
            };
            let rows = live.len().div_ceil(cols).max(1);
            let tw = cols as f32 * cell[0] + (cols as f32 - 1.0) * sp[0];
            let th = rows as f32 * cell[1] + (rows as f32 - 1.0) * sp[1];
            let ox = inner.x + (inner.w - tw) * ax;
            let oy = inner.y + (inner.h - th) * ay;
            let vertical_first = d["m_StartAxis"].as_i64() == Some(1);
            for (k, &i) in live.iter().enumerate() {
                let (c, r) = if vertical_first { (k / rows, k % rows) } else { (k % cols, k / cols) };
                out[i] = Some(Rect { x: ox + c as f32 * (cell[0] + sp[0]), y: oy + r as f32 * (cell[1] + sp[1]), w: cell[0], h: cell[1] });
            }
            return Some(out);
        }
        let vertical = g.kind == "VerticalLayoutGroup";
        let sp = fnum(&spacing);
        let ctrl_w = d["m_ChildControlWidth"].as_i64() == Some(1);
        let ctrl_h = d["m_ChildControlHeight"].as_i64() == Some(1);
        let exp_w = d["m_ChildForceExpandWidth"].as_i64() == Some(1);
        let exp_h = d["m_ChildForceExpandHeight"].as_i64() == Some(1);
        let sizes: Vec<[f32; 2]> = live.iter().map(|&i| self.preferred(kids[i])).collect();
        let main_total: f32 = sizes.iter().map(|s| if vertical { s[1] } else { s[0] }).sum::<f32>() + sp * (live.len().max(1) - 1) as f32;
        let main_len = if vertical { inner.h } else { inner.w };
        let expand_main = if vertical { exp_h && ctrl_h } else { exp_w && ctrl_w };
        let extra = if expand_main && !live.is_empty() { ((main_len - main_total) / live.len() as f32).max(0.0) } else { 0.0 };
        let used = main_total + extra * live.len() as f32;
        let mut cur = if vertical { inner.y + (inner.h - used) * ay } else { inner.x + (inner.w - used) * ax };
        for (k, &i) in live.iter().enumerate() {
            let s = sizes[k];
            if vertical {
                let h = s[1] + extra;
                let w = if ctrl_w && exp_w { inner.w } else if ctrl_w { s[0].min(inner.w) } else { s[0] };
                let x = inner.x + (inner.w - w) * ax;
                out[i] = Some(Rect { x, y: cur, w, h });
                cur += h + sp;
            } else {
                let w = s[0] + extra;
                let h = if ctrl_h && exp_h { inner.h } else if ctrl_h { s[1].min(inner.h) } else { s[1] };
                let y = inner.y + (inner.h - h) * ay;
                out[i] = Some(Rect { x: cur, y, w, h });
                cur += w + sp;
            }
        }
        Some(out)
    }

    /// The top and bottom of a scroll view's content and its children, as
    /// if unscrolled. Content may grow down (a gallery grid) or up from a
    /// bottom pivot (the backlog), so both edges count.
    pub fn content_bounds(&self, n: NodeId) -> (f32, f32) {
        let w = self.nodes[n].world;
        let ls = self.nodes[n].laid_scroll[1];
        let (mut top, mut bottom) = (w.y, w.y + w.h);
        for &k in &self.nodes[n].children {
            if !self.nodes[k].active || self.nodes[k].dead {
                continue;
            }
            let r = self.nodes[k].world;
            top = top.min(r.y - ls);
            bottom = bottom.max(r.y + r.h - ls);
        }
        (top, bottom)
    }

    /// The allowed values of `scroll[1]` for content shown in `view`: the
    /// content must cover the view. (0, 0) when it fits.
    pub fn scroll_range(&self, view: Rect, content: NodeId) -> (f32, f32) {
        let (top, bottom) = self.content_bounds(content);
        if bottom - top <= view.h + 0.5 {
            return (0.0, 0.0);
        }
        ((view.y + view.h - bottom).min(0.0), (view.y - top).max(0.0))
    }

    /// The total size the children of a layout group need (for scrolling),
    /// measured as if unscrolled: the children's rects include the scroll
    /// they were laid out with, which may be older than `scroll`.
    pub fn content_extent(&self, n: NodeId) -> [f32; 2] {
        let w = self.nodes[n].world;
        let mut max = [w.x + w.w, w.y + w.h];
        for &k in &self.nodes[n].children {
            if !self.nodes[k].active || self.nodes[k].dead {
                continue;
            }
            let r = self.nodes[k].world;
            max[0] = max[0].max(r.x + r.w);
            max[1] = max[1].max(r.y + r.h);
        }
        let s = self.nodes[n].laid_scroll;
        [max[0] - s[0] - w.x, max[1] - s[1] - w.y]
    }

    /// Topmost visible node under a point that has one of the components.
    pub fn hit(&self, x: f32, y: f32, kinds: &[&str]) -> Option<NodeId> {
        let mut best = (i64::MIN, None);
        for &r in &self.roots {
            self.hit_walk(r, x, y, kinds, (false, 0), &mut best);
        }
        best.1
    }

    /// The same, looking only inside one node.
    pub fn hit_in(&self, root: NodeId, x: f32, y: f32, kinds: &[&str]) -> Option<NodeId> {
        let mut best = (i64::MIN, None);
        self.hit_walk(root, x, y, kinds, (false, 0), &mut best);
        best.1
    }

    fn hit_walk(&self, n: NodeId, x: f32, y: f32, kinds: &[&str], (mut handled, mut layer): (bool, i64), best: &mut (i64, Option<NodeId>)) {
        let node = &self.nodes[n];
        if !node.active || node.dead {
            return;
        }
        if let Some(cg) = self.comp(n, "CanvasGroup") {
            if cg.data["m_BlocksRaycasts"].as_i64() == Some(0) || cg.data["m_Interactable"].as_i64() == Some(0) {
                return;
            }
        }
        // Canvases stack by their sorting order, not by their place in the scene.
        if let Some(c) = self.comp(n, "Canvas") {
            let nested = node.parent.is_some_and(|p| self.canvas_above(p));
            if !nested || c.data["m_OverrideSorting"].as_i64() == Some(1) {
                layer = c.data["m_SortingOrder"].as_i64().unwrap_or(0);
            }
        }
        if node.comps.iter().any(|c| c.enabled && kinds.contains(&c.kind.as_str())) {
            // Unity hits graphics, then hands the click to the nearest
            // handler above. A handler with no graphic of its own is hit
            // through its children's (a gallery tile's frame and picture).
            let own = node.world.contains(x, y) && node.clip.map_or(true, |c| c.contains(x, y));
            // So is the part of a label that sticks out of its button.
            let inside = own && (self.has_ray_graphic(n) || !self.subtree_has_graphic(n)) || node.children.iter().any(|&k| self.graphic_at(k, x, y));
            if inside && layer >= best.0 {
                *best = (layer, Some(n));
            }
            handled = true;
        } else if !handled && layer >= best.0 && self.has_ray_graphic(n) && node.world.contains(x, y) && node.clip.map_or(true, |c| c.contains(x, y)) {
            // A window drawn on top keeps clicks from what lies beneath it.
            *best = (layer, None);
        }
        for &k in &node.children {
            self.hit_walk(k, x, y, kinds, (handled, layer), best);
        }
    }

    fn canvas_above(&self, n: NodeId) -> bool {
        let mut at = Some(n);
        while let Some(i) = at {
            if self.has(i, "Canvas") {
                return true;
            }
            at = self.nodes[i].parent;
        }
        false
    }

    const GRAPHICS: [&'static str; 5] = ["Image", "RawImage", "TextMeshProUGUI", "Text", "UguiNovelText"];

    /// A graphic on the node that takes clicks (raycast target).
    fn has_ray_graphic(&self, n: NodeId) -> bool {
        self.nodes[n].comps.iter().any(|c| {
            c.enabled && Self::GRAPHICS.contains(&c.kind.as_str()) && c.data["m_RaycastTarget"].as_i64() != Some(0)
        })
    }

    fn subtree_has_graphic(&self, n: NodeId) -> bool {
        let node = &self.nodes[n];
        node.active && !node.dead && (self.has_ray_graphic(n) || node.children.iter().any(|&k| self.subtree_has_graphic(k)))
    }

    /// A visible click-taking graphic at the point, in this subtree.
    fn graphic_at(&self, n: NodeId, x: f32, y: f32) -> bool {
        let node = &self.nodes[n];
        if !node.active || node.dead {
            return false;
        }
        if let Some(cg) = self.comp(n, "CanvasGroup") {
            if cg.data["m_BlocksRaycasts"].as_i64() == Some(0) {
                return false;
            }
        }
        let here = node.world.contains(x, y) && node.clip.map_or(true, |c| c.contains(x, y));
        (here && self.has_ray_graphic(n)) || node.children.iter().any(|&k| self.graphic_at(k, x, y))
    }

    /// Draw order: every visible node, parents before children.
    pub fn draw_order(&self, roots: &[NodeId]) -> Vec<NodeId> {
        let mut out = Vec::new();
        for &r in roots {
            self.order_walk(r, &mut out);
        }
        out
    }

    fn order_walk(&self, n: NodeId, out: &mut Vec<NodeId>) {
        let node = &self.nodes[n];
        if !node.active || node.dead {
            return;
        }
        out.push(n);
        for &k in &node.children {
            self.order_walk(k, out);
        }
    }

    /// The text a TMP or legacy Text component shows now.
    pub fn text_of(&self, n: NodeId) -> Option<String> {
        let node = &self.nodes[n];
        if let Some(t) = &node.text {
            return Some(t.clone());
        }
        for c in &node.comps {
            match c.kind.as_str() {
                "TextMeshProUGUI" => return c.data["m_text"].as_str().map(String::from),
                "Text" => return c.data["m_Text"].as_str().map(String::from),
                _ => {}
            }
        }
        None
    }

    pub fn set_text(&mut self, n: NodeId, s: &str) {
        self.nodes[n].text = Some(s.to_string());
    }
}

fn remap(v: &mut Value, comps: &HashMap<String, String>, nodes: &HashMap<String, String>) {
    match v {
        Value::Object(m) => {
            if m.len() == 1 {
                if let Some(Value::String(s)) = m.get_mut("comp") {
                    if let Some(n) = comps.get(s.as_str()) {
                        *s = n.clone();
                    }
                    return;
                }
                if let Some(Value::String(s)) = m.get_mut("node") {
                    if let Some(n) = nodes.get(s.as_str()) {
                        *s = n.clone();
                    }
                    return;
                }
            }
            for x in m.values_mut() {
                remap(x, comps, nodes);
            }
        }
        Value::Array(a) => {
            for x in a {
                remap(x, comps, nodes);
            }
        }
        _ => {}
    }
}

/// Place a RectTransform inside its parent rect (y down).
pub fn place(r: &RectT, parent: Rect) -> Rect {
    if r.plain {
        return Rect { x: parent.x + r.pos[0], y: parent.y - r.pos[1], w: parent.w, h: parent.h };
    }
    // Unity anchors are measured from the bottom left, y up.
    let pmin_y = parent.y + parent.h;
    let ax0 = parent.x + r.amin[0] * parent.w;
    let ax1 = parent.x + r.amax[0] * parent.w;
    let ay0 = pmin_y - r.amin[1] * parent.h; // bottom edge (screen y)
    let ay1 = pmin_y - r.amax[1] * parent.h; // top edge
    let w = (ax1 - ax0) + r.size[0];
    let h = (ay0 - ay1) + r.size[1];
    // Pivot position: anchor reference point plus anchored position.
    let px = ax0 + (ax1 - ax0) * r.pivot[0] + r.apos[0];
    let py = ay0 - (ay0 - ay1) * r.pivot[1] - r.apos[1];
    // localScale is applied to the whole subtree afterwards (Ui::apply_scale).
    Rect { x: px - w * r.pivot[0], y: py - h * (1.0 - r.pivot[1]), w, h }
}

/// A rect turned half way round a point.
fn turn(r: Rect, (x, y): (f32, f32)) -> Rect {
    Rect { x: 2.0 * x - r.x - r.w, y: 2.0 * y - r.y - r.h, ..r }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stretch_and_center() {
        let p = Rect { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 };
        let full = RectT { amin: [0.0, 0.0], amax: [1.0, 1.0], pivot: [0.5, 0.5], scale: [1.0, 1.0], ..Default::default() };
        assert_eq!(place(&full, p), p);
        let c = RectT { amin: [0.5, 0.5], amax: [0.5, 0.5], size: [100.0, 50.0], apos: [10.0, 20.0], pivot: [0.5, 0.5], scale: [1.0, 1.0], ..Default::default() };
        let r = place(&c, p);
        assert_eq!((r.x, r.y, r.w, r.h), (920.0, 495.0, 100.0, 50.0));
    }

    #[test]
    fn an_icon_turned_twice_follows_the_text() {
        let icon = {
            let root = RectT { amin: [0.5; 2], amax: [0.5; 2], size: [100.0; 2], pivot: [0.5; 2], ..Default::default() };
            let kid = RectT { apos: [-40.0, -30.0], size: [32.0; 2], pivot: [1.0; 2], ..root.clone() };
            let r = place(&root, Rect { x: 0.0, y: 0.0, w: 200.0, h: 200.0 });
            let k = place(&kid, r);
            // The child turns about its own corner, then with its root about the middle.
            let k = turn(k, (k.x + k.w, k.y));
            turn(k, (r.x + r.w / 2.0, r.y + r.h / 2.0))
        };
        // Right of the end of the text at (100, 100), and standing on its line.
        assert_eq!(icon, Rect { x: 108.0, y: 70.0, w: 32.0, h: 32.0 });
    }
}
