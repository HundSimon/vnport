// SPDX-License-Identifier: GPL-3.0-or-later
//! Screens some games add to Utage's own: a deck of collected cards, hearts
//! that show how much a character likes the player, chapter progress, a side
//! menu that slides away, and small yes/no windows.
//!
//! The scene names the parts (component fields); parameters of the scenario
//! say what is unlocked.

use crate::app::{App, Request};
use crate::expr::Val;
use crate::ui::{fnum, NodeId};
use serde_json::Value;
use std::collections::BTreeMap;

/// Where the panels wait off the right edge of the screen.
const AWAY: f32 = 1930.0;
const PANEL_SECS: f32 = 0.5;

#[derive(Debug, Clone)]
struct Slide {
    node: NodeId,
    from: [f32; 2],
    to: [f32; 2],
    delay: f32,
    t: f32,
    len: f32,
}

#[derive(Debug, Clone, Copy)]
struct Fading {
    node: NodeId,
    from: f32,
    to: f32,
    t: f32,
    len: f32,
}

#[derive(Debug, Default)]
pub(crate) struct Panels {
    slides: Vec<Slide>,
    /// Nodes a slide has moved, and the position a script had given them then.
    pub(crate) moved: BTreeMap<NodeId, ([f32; 2], Option<[Option<f32>; 2]>)>,
    fades: Vec<Fading>,
    menu_away: bool,
    deck_open: bool,
    hearts_open: bool,
    /// The card folder on show, and the numbers behind its cards.
    folder: Option<NodeId>,
    numbers: Vec<NodeId>,
    /// The enlarged card: whose copy it is, and the copy.
    detail: Option<(NodeId, NodeId)>,
    /// The title picture is changing: seconds so far, and the one to show.
    title: Option<(f32, bool)>,
}

/// DOTween's default easing (quadratic, slowing down).
fn ease_out(k: f32) -> f32 {
    k * (2.0 - k)
}

fn truthy(v: Option<&Val>) -> bool {
    v.is_some_and(|v| v.truthy())
}

impl App {
    /// Arrange what the scene's own scripts arrange when the game boots.
    pub(crate) fn setup_panels(&mut self) {
        for n in 0..self.ui.nodes.len() {
            if let Some(c) = self.ui.comp(n, "CardLayoutManager").cloned() {
                let d = &c.data;
                let (dx, dy) = (fnum(&d["horizontalSpacing"]), fnum(&d["verticalSpacing"]));
                let (x, y) = (fnum(&d["startPosition"]["x"]), fnum(&d["startPosition"]["y"]));
                let per = d["cardsPerRow"].as_u64().unwrap_or(5).max(1) as usize;
                for f in d["cardFolders"].as_array().cloned().unwrap_or_default() {
                    let Some(f) = self.ui.ref_node(&f) else { continue };
                    let cards: Vec<NodeId> = self.ui.nodes[f].children.iter().copied().filter(|&c| !self.ui.nodes[c].name.contains("CardNo")).collect();
                    for (i, c) in cards.into_iter().enumerate() {
                        self.ui.nodes[c].rect.apos = [x + (i % per) as f32 * dx, y - (i / per) as f32 * dy];
                    }
                }
            }
            if let Some(c) = self.ui.comp(n, "CardMenuInitializer").cloned() {
                let s = &c.data["cardScale"];
                if let Some(area) = self.ui.ref_node(&c.data["cardContainer"]).filter(|_| c.data["applyScaleOnStart"].as_i64() != Some(0)) {
                    for b in self.ui.descendants_with(area, "Button") {
                        self.ui.nodes[b].rect.scale = [fnum(&s["x"]), fnum(&s["y"])];
                    }
                }
            }
            // Canvases that are only shown while the script runs.
            if self.ui.has(n, "AdvUguiManager") {
                self.ui.nodes[n].active = true;
            }
        }
    }

    /// Put every panel back where the scene has it.
    pub(crate) fn reset_panels(&mut self) {
        if let Some((_, copy)) = self.panels.detail.take() {
            self.ui.remove(copy);
        }
        if let Some(f) = self.panels.folder.take() {
            self.ui.nodes[f].active = false;
        }
        for n in std::mem::take(&mut self.panels.numbers) {
            self.ui.nodes[n].active = false;
        }
        for f in std::mem::take(&mut self.panels.fades) {
            self.set_group_alpha(f.node, f.to);
        }
        self.panels = Panels::default();
        self.show_progress(false);
        for w in ["Quit_Window", "BackChapterWindow", "BackTitleWindow"] {
            for n in 0..self.ui.nodes.len() {
                if self.ui.nodes[n].name == w {
                    self.ui.nodes[n].active = false;
                }
            }
        }
    }

    pub(crate) fn update_panels(&mut self, dt: f32) {
        for s in &mut self.panels.slides {
            s.t += dt;
            if s.t < s.delay {
                continue;
            }
            let k = ease_out(((s.t - s.delay) / s.len.max(0.001)).min(1.0));
            let p = [s.from[0] + (s.to[0] - s.from[0]) * k, s.from[1] + (s.to[1] - s.from[1]) * k];
            if let Some(m) = self.panels.moved.get_mut(&s.node) {
                m.0 = p;
            }
        }
        self.panels.slides.retain(|s| s.t < s.delay + s.len);
        let mut fades = std::mem::take(&mut self.panels.fades);
        for f in &mut fades {
            f.t += dt;
            let k = (f.t / f.len.max(0.001)).min(1.0);
            self.set_group_alpha(f.node, f.from + (f.to - f.from) * k);
        }
        fades.retain(|f| f.t < f.len && !self.ui.nodes[f.node].dead);
        self.panels.fades.extend(fades);
        self.update_title(dt);
        for (name, a, b) in std::mem::take(&mut self.e.messages) {
            self.message(&name, &a, &b);
        }
    }

    fn set_group_alpha(&mut self, n: NodeId, a: f32) {
        if let Some(c) = self.ui.nodes[n].comps.iter_mut().find(|c| c.kind == "CanvasGroup") {
            c.data["m_Alpha"] = Value::from(a as f64);
        }
    }

    /// A SendMessage row.
    fn message(&mut self, name: &str, a: &str, b: &str) {
        match name {
            "ChapterProgressOpen" => self.show_progress(true),
            "ChapterProgressClose" => self.show_progress(false),
            "LikabilityOpen" => self.open_hearts(true),
            "SetCardParam" => {
                self.e.set_param(a, Val::Bool(b.eq_ignore_ascii_case("true") || b == "1"));
                self.refresh_changers();
            }
            _ => {}
        }
    }

    // ---- sliding ----

    /// Slide a node to a new local position. Starts from where it is now.
    fn slide_to(&mut self, n: NodeId, to: [f32; 2], delay: f32, len: f32) {
        self.panels.slides.retain(|s| s.node != n);
        let given = self.e.gui.get(&self.ui.nodes[n].name).and_then(|g| g.pos);
        let from = match self.panels.moved.get(&n) {
            Some((p, _)) => *p,
            // A script may have put it somewhere, measured from the screen's centre.
            None => {
                let mut p = self.ui.nodes[n].rect.apos;
                if let (Some(g), Some(parent)) = (given, self.ui.nodes[n].parent) {
                    let w = self.ui.nodes[parent].world;
                    let c = [w.x + w.w / 2.0 - self.ui.width / 2.0, self.ui.height / 2.0 - w.y - w.h / 2.0];
                    for i in 0..2 {
                        if let Some(v) = g[i] {
                            p[i] = v - c[i];
                        }
                    }
                }
                p
            }
        };
        self.panels.moved.insert(n, (from, given));
        self.panels.slides.push(Slide { node: n, from, to, delay, t: 0.0, len });
    }

    /// Hold slid nodes in place; a later script position wins over the slide.
    pub(crate) fn place_panels(&mut self) {
        let gui = &self.e.gui;
        let nodes = &self.ui.nodes;
        self.panels.moved.retain(|&n, (_, given)| gui.get(&nodes[n].name).and_then(|g| g.pos) == *given);
        for (n, (p, _)) in self.panels.moved.clone() {
            self.keep_original(n);
            self.ui.nodes[n].rect.apos = p;
            self.ui.nodes[n].screen_pos = None;
        }
    }

    fn slide_menu(&mut self, node: NodeId) {
        let Some(c) = self.ui.comp(node, "MenuOnOff").cloned() else { return };
        self.panels.menu_away = !self.panels.menu_away;
        let away = self.panels.menu_away;
        let rows = [
            ("NextChoice", 960.0, 0.5),
            ("PrevChoice", 900.0, 0.45),
            ("ChapterMenu", 840.0, 0.4),
            ("Skip", 780.0, 0.4),
            ("Auto", 720.0, 0.35),
            ("Save", 660.0, 0.3),
            ("Load", 600.0, 0.25),
            ("Capture", 540.0, 0.2),
            ("Media", 480.0, 0.15),
            ("Config", 420.0, 0.05),
        ];
        for (field, y, delay) in rows {
            if let Some(n) = self.ui.ref_node(&c.data[field]) {
                if away {
                    self.slide_to(n, [1400.0, y], 0.2, 0.5);
                } else {
                    self.slide_to(n, [800.0, y], delay, 0.3);
                }
            }
        }
    }

    // ---- cards ----

    fn deck(&self) -> Option<NodeId> {
        (0..self.ui.nodes.len()).find_map(|n| self.ui.comp(n, "DeckOpen").and_then(|c| self.ui.ref_node(&c.data["Card_List"])))
    }

    fn open_deck(&mut self, open: bool) {
        let Some(n) = self.deck() else { return };
        self.panels.deck_open = open;
        self.set_blocks(n, open);
        let y = self.ui.nodes[n].rect.apos[1];
        self.slide_to(n, [if open { 0.0 } else { AWAY }, y], 0.0, PANEL_SECS);
        if open {
            if let Some(f) = self.panels.folder {
                self.fill_folder(f);
            }
        }
    }

    /// The panel that covers the screen: only its own buttons can be reached.
    pub(crate) fn cover(&self) -> Option<NodeId> {
        if !self.in_game() {
            None
        } else if self.panels.deck_open {
            self.deck()
        } else if self.panels.hearts_open {
            self.hearts_panel()
        } else {
            None
        }
    }

    fn show_folder(&mut self, button: NodeId) {
        let Some(c) = self.ui.comp(button, "CardEnable").cloned() else { return };
        let Some(folder) = self.ui.ref_node(&c.data["CardList"]) else { return };
        if let Some(t) = self.ui.ref_node(&c.data["ListTitle"]) {
            self.ui.nodes[t].active = true;
        }
        if let Some(old) = self.panels.folder.replace(folder) {
            self.ui.nodes[old].active = false;
        }
        self.ui.nodes[folder].active = true;
        self.fill_folder(folder);
        for card in self.ui.descendants_with(folder, "SelectionItemFade") {
            self.fade_in(card);
        }
    }

    /// Show the cards the player has; the numbers behind mark the others.
    fn fill_folder(&mut self, folder: NodeId) {
        let Some(c) = self.ui.comp(folder, "CardLoad").cloned() else { return };
        let numbers: Vec<NodeId> = ["CardNumber", "CardNumber_01", "CardNumber_02"].iter().filter_map(|k| self.ui.ref_node(&c.data[*k])).collect();
        for n in std::mem::replace(&mut self.panels.numbers, numbers.clone()) {
            self.ui.nodes[n].active = false;
        }
        for n in numbers {
            self.ui.nodes[n].active = true;
        }
        for i in 1..=10 {
            let Some(n) = self.ui.ref_node(&c.data[format!("CardLoad_{i:02}")]) else { continue };
            self.ui.nodes[n].active = truthy(self.e.params.get(&self.ui.nodes[n].name));
        }
        self.refresh_changers();
    }

    /// Cards with two pictures show the second once their parameter is set.
    pub(crate) fn refresh_changers(&mut self) {
        for n in 0..self.ui.nodes.len() {
            if self.ui.nodes[n].dead {
                continue;
            }
            let Some(d) = self.ui.comp(n, "CardChanger").map(|c| &c.data) else { continue };
            let on = truthy(self.e.params.get(d["paramName"].as_str().unwrap_or("")));
            let pick = if on { &d["spriteB"] } else { &d["spriteA"] };
            let image = pick["sprite"].as_str().map(|s| format!("ui/{s}.png"));
            if image.is_some() {
                self.ui.nodes[n].image = image;
            }
        }
    }

    pub(crate) fn fade_in(&mut self, n: NodeId) {
        let Some(len) = self.ui.comp(n, "SelectionItemFade").map(|c| fnum(&c.data["fadeInDuration"])) else { return };
        self.panels.fades.retain(|f| f.node != n);
        self.set_group_alpha(n, 0.0);
        self.panels.fades.push(Fading { node: n, from: 0.0, to: 1.0, t: 0.0, len });
    }

    /// Show a card large; the same card again puts it away.
    fn enlarge(&mut self, card: NodeId, area: NodeId) {
        let old = self.panels.detail.take();
        if let Some((_, copy)) = old {
            self.ui.remove(copy);
        }
        if old.is_some_and(|(c, copy)| c == card || copy == card) {
            return;
        }
        let copy = self.ui.instantiate(card, area);
        let nd = &mut self.ui.nodes[copy];
        nd.name.push_str("_Detail");
        nd.rect.amin = [0.5, 0.5];
        nd.rect.amax = [0.5, 0.5];
        nd.rect.apos = [0.0, 0.0];
        self.panels.detail = Some((card, copy));
        self.fade_in(copy);
    }

    /// A click on a button inside the card list; true if it was a card.
    pub(crate) fn card_click(&mut self, n: NodeId) -> bool {
        let init = (0..self.ui.nodes.len()).find_map(|i| self.ui.comp(i, "CardMenuInitializer").map(|c| c.data.clone()));
        let Some(d) = init else { return false };
        let (area, list) = (self.ui.ref_node(&d["cardContainer"]), self.ui.ref_node(&d["listContainer"]));
        let Some(detail) = self.ui.ref_node(&d["cardDetailArea"]) else { return false };
        let inside = |root: Option<NodeId>| {
            let mut cur = Some(n);
            while let Some(c) = cur {
                if Some(c) == root {
                    return true;
                }
                cur = self.ui.nodes[c].parent;
            }
            false
        };
        let (card, folder) = (inside(area) || inside(Some(detail)), inside(list));
        if card || folder {
            if let Some(clip) = d["clickSound"]["clip"].as_str() {
                self.e.audio.push(crate::AudioCmd::Play {
                    ch: "se".into(),
                    file: format!("ui/{clip}.ogg"),
                    volume: fnum(&d["soundVolume"]),
                    looped: false,
                    fade_in: 0.0,
                    fade_out: 0.0,
                });
            }
        }
        if card {
            self.enlarge(n, detail);
        }
        card
    }

    // ---- hearts and chapters ----

    fn hearts_panel(&self) -> Option<NodeId> {
        ["LikabilityOpen", "LikabilityList"]
            .iter()
            .find_map(|k| (0..self.ui.nodes.len()).find_map(|n| self.ui.comp(n, k).and_then(|c| self.ui.ref_node(&c.data["Likability_List"]))))
    }

    fn open_hearts(&mut self, open: bool) {
        let Some(panel) = self.hearts_panel() else { return };
        self.panels.hearts_open = open;
        if open {
            for n in self.ui.descendants_with(panel, "HeartsList") {
                let have = self.e.params.get(&self.ui.nodes[n].name).map_or(0, |v| v.num() as i64);
                let Some(d) = self.ui.comp(n, "HeartsList").map(|c| c.data.clone()) else { continue };
                for i in 1..=5 {
                    if let Some(h) = self.ui.ref_node(&d[format!("Heart_{i:02}")]) {
                        self.ui.nodes[h].active = have >= i;
                    }
                }
            }
        }
        let y = self.ui.nodes[panel].rect.apos[1];
        self.slide_to(panel, [if open { 0.0 } else { AWAY }, y], 0.0, PANEL_SECS);
    }

    /// The progress shown over the chapter menu.
    pub(crate) fn show_progress(&mut self, on: bool) {
        for r in self.refresh_progress() {
            self.set_shown(r, on);
        }
    }

    /// Bring the numbers of the chapter progress up to date; its roots.
    pub(crate) fn refresh_progress(&mut self) -> Vec<NodeId> {
        let mut roots = Vec::new();
        for n in 0..self.ui.nodes.len() {
            if self.ui.nodes[n].dead {
                continue;
            }
            let Some(d) = self.ui.comp(n, "Progress").map(|c| c.data.clone()) else { continue };
            let Some(p) = self.ui.nodes[n].parent else { continue };
            if self.ui.nodes[p].name != "ChapterProgress" {
                continue;
            }
            if !roots.contains(&p) {
                roots.push(p);
            }
            for (field, what) in [("Cards", "Cards_"), ("Hearts", "Hearts_")] {
                let v = self.e.params.get(&format!("{what}{}", self.ui.nodes[n].name)).map_or(0.0, |v| v.num());
                if let Some(t) = self.ui.ref_node(&d[field]) {
                    self.ui.set_text(t, &format!("{}", v as i64));
                }
            }
        }
        for &r in &roots {
            // The captions' boxes reach over the chapter buttons below them,
            // which on a touch screen feels like a button that is half dead.
            for t in self.ui.descendants_with(r, "Text") {
                for c in self.ui.nodes[t].comps.iter_mut().filter(|c| c.kind == "Text") {
                    c.data["m_RaycastTarget"] = 0.into();
                }
            }
        }
        roots
    }

    /// Leave the scene that is playing and go on from a label, keeping the parameters.
    fn go_to(&mut self, label: &str) {
        self.reset_game_ui();
        self.e.stop_sound();
        self.e.restart_at(label);
        self.open_view("UtageUguiMainGame");
    }

    /// The scenes with choices are labelled with numbers: go to the next or
    /// previous one, or start this one again if there is none.
    fn step_choice(&mut self, by: i64) {
        let Some(cur) = self.e.params.get("CurrentLabel").and_then(|v| v.text().trim().parse::<i64>().ok()) else { return };
        let mut next = cur + by;
        // The sequel numbers its scenes in tens, one ten to a chapter.
        let tens = self.ui.find_comp("CardMenuInitializer").is_some();
        if (tens && next.div_euclid(10) != cur.div_euclid(10)) || self.e.scen.label(&next.to_string()).is_none() {
            next = cur;
        }
        let label = next.to_string();
        if self.e.scen.label(&label).is_none() {
            return;
        }
        self.e.set_param("CurrentLabel", Val::Str(label.clone()));
        self.e.set_param("JumpKey", Val::Bool(true));
        self.go_to(&label);
    }

    // ---- small windows ----

    fn window_of(&self, node: NodeId, kind: &str, field: &str) -> Option<NodeId> {
        self.ui
            .nodes[node]
            .comps
            .iter()
            .filter(|c| c.kind == kind)
            .find_map(|c| self.ui.ref_node(&c.data[field]))
    }

    fn flip(&mut self, n: Option<NodeId>) {
        if let Some(n) = n {
            let on = !self.ui.nodes[n].active;
            self.ui.nodes[n].active = on;
        }
    }

    /// Close whatever these screens have open; false if nothing was.
    pub(crate) fn close_panels(&mut self) -> bool {
        for w in ["Quit_Window", "BackChapterWindow", "BackTitleWindow", "Dialog2Button_GalleryOpen"] {
            if let Some(n) = (0..self.ui.nodes.len()).find(|&n| self.ui.nodes[n].name == w && self.ui.visible(n)) {
                self.ui.nodes[n].active = false;
                return true;
            }
        }
        if !self.in_game() {
            return false;
        }
        if self.panels.deck_open {
            self.open_deck(false);
            return true;
        }
        if self.panels.hearts_open {
            self.open_hearts(false);
            return true;
        }
        false
    }

    // ---- settings ----

    /// Switches that belong to parameters, and those only the patch shows.
    pub(crate) fn refresh_switches(&mut self) {
        let patched = truthy(self.e.params.get("R18_patch"));
        for n in 0..self.ui.nodes.len() {
            if self.ui.nodes[n].dead {
                continue;
            }
            for k in ["SafeMode", "ImageMode", "EmoteSound"] {
                if self.ui.has(n, k) && self.ui.has(n, "Toggle") {
                    let on = self.e.params.get(k).is_some_and(|v| v.num() != 0.0);
                    self.set_toggle(n, on);
                }
            }
            if let Some(d) = self.ui.comp(n, "SafeModeSwitch").map(|c| c.data.clone()) {
                for f in ["SafeModeButton", "ImageModeButton"] {
                    if let Some(b) = self.ui.ref_node(&d[f]) {
                        self.ui.nodes[b].active = patched;
                    }
                }
            }
        }
    }

    fn flip_param(&mut self, name: &str) {
        let on = self.e.params.get(name).is_some_and(|v| v.num() != 0.0);
        self.e.set_param(name, Val::Num(if on { 0.0 } else { 1.0 }));
        self.refresh_switches();
        self.requests.push(Request::SaveSystem);
    }

    // ---- title ----

    /// The title has a second picture for players who have seen everything.
    pub(crate) fn refresh_title(&mut self) {
        let Some(d) = self.ui.find_comp("TitleImageToggle").and_then(|n| self.ui.comp(n, "TitleImageToggle")).map(|c| c.data.clone()) else { return };
        let clear = truthy(self.e.params.get("AllClear")) || truthy(self.e.sys.params.get("AllClear"));
        let second = clear && self.e.sys.prefs.get("title_image").is_none_or(|v| v != "0");
        self.title_picture(&d, second);
        if let Some(n) = self.ui.ref_node(&d["fadeBlack"]) {
            self.set_group_alpha(n, 0.0);
            self.set_blocks(n, false);
        }
        if let Some(t) = self.ui.ref_node(&d["toggle"]) {
            self.ui.nodes[t].active = clear;
            self.set_toggle(t, second);
        }
    }

    fn set_blocks(&mut self, n: NodeId, on: bool) {
        if let Some(c) = self.ui.nodes[n].comps.iter_mut().find(|c| c.kind == "CanvasGroup") {
            c.data["m_BlocksRaycasts"] = Value::from(on as i64);
        }
    }

    fn title_picture(&mut self, d: &Value, second: bool) {
        for (f, on) in [("titleA", !second), ("titleB", second)] {
            if let Some(n) = self.ui.ref_node(&d[f]) {
                self.set_group_alpha(n, if on { 1.0 } else { 0.0 });
            }
        }
    }

    /// Changing the title picture goes through black.
    fn update_title(&mut self, dt: f32) {
        let Some((t, second)) = self.panels.title else { return };
        let Some(d) = self.ui.find_comp("TitleImageToggle").and_then(|n| self.ui.comp(n, "TitleImageToggle")).map(|c| c.data.clone()) else { return };
        let len = fnum(&d["fadeTime"]).max(0.01);
        let now = t + dt;
        if t < len && now >= len {
            self.title_picture(&d, second);
        }
        let k = if now < len { now / len } else { (2.0 - now / len).max(0.0) };
        if let Some(n) = self.ui.ref_node(&d["fadeBlack"]) {
            self.set_group_alpha(n, k);
        }
        self.panels.title = (now < 2.0 * len).then_some((now, second));
    }

    // ---- calls from the scene ----

    /// A button of one of these screens; false if it is not one.
    pub(crate) fn panel_call(&mut self, kind: &str, method: &str, arg: &Value, node: NodeId) -> bool {
        match (kind, method) {
            ("DeckOpen", "OnClickDeckOpen") => self.open_deck(true),
            ("DeckOpen", "OnClickDeckClose" | "OnClickCloseCardList") => self.open_deck(false),
            ("DeckOpen", "OnClickToggleDeck") => self.open_deck(!self.panels.deck_open),
            ("CardEnable", "OnClickCardEnable") => self.show_folder(node),
            ("CardOpen", "OnClickCardOpen") => {
                if let Some(area) = self.ui.find("CardDetailArea") {
                    self.enlarge(node, area);
                }
            }
            ("LikabilityOpen" | "LikabilityList", "OnClickLikabilityOpen") => self.open_hearts(true),
            ("LikabilityOpen" | "LikabilityList", "OnClickLikabilityClose") => self.open_hearts(false),
            ("LikabilityScenario", "OnClickLikabilityScenario") => {
                let Some(p) = self.ui.nodes[node].parent else { return true };
                let label = format!("{}_{}", self.ui.nodes[p].name, self.ui.nodes[node].name);
                if self.e.scen.label(&label).is_some() {
                    let cur = self.e.params.get("CurrentLabel").map(|v| v.text()).unwrap_or_default();
                    self.e.sys.prefs.insert("last_label".into(), cur);
                    self.go_to(&label);
                }
            }
            ("LikabilityScenario", "OnClickLikabilityEnd") => {
                if let Some(l) = self.e.sys.prefs.get("last_label").cloned().filter(|l| self.e.scen.label(l).is_some()) {
                    self.e.set_param("JumpKey", Val::Bool(true));
                    self.go_to(&l);
                }
            }
            ("JumpChoices", "OnClickNextChoices") => self.step_choice(1),
            ("JumpChoices", "OnClickPrevChoices") => self.step_choice(-1),
            ("JumpChoices", "OnClickChapterMenu") => {
                let w = self.window_of(node, kind, "BackChapterWindow").or_else(|| self.ui.find("BackChapterWindow"));
                self.flip(w);
            }
            ("MenuOnOff", "OnClickMenuOnOff") => self.slide_menu(node),
            ("CloseButton", "OnClickCloseWindow") => self.hide_ui = true,
            ("CloseButton", "OnClickUnOpenWindow") => {}
            ("QuitButton", "OnClickQuit") => {
                let w = self.window_of(node, kind, "Quit_Window");
                self.flip(w);
            }
            ("QuitButton", "OnClickYes") => self.requests.push(Request::Quit),
            ("QuitButton", "OnClickNo" | "OnClickNoTitle") => {
                if let Some(w) = self.window_of(node, kind, "Quit_Window") {
                    self.ui.nodes[w].active = false;
                }
            }
            ("QuitButton", "OnClickYesTitle") => self.to_title(),
            ("QuitButton", "OnClickYesChapter") => self.go_to("PreChapterMenu_2"),
            ("BackToEpisodeList", "OnClickBackToEpisodeList") => {
                if self.e.scen.label("ChapterJump").is_some() {
                    self.go_to("ChapterJump");
                }
            }
            ("SafeMode", "OnClickSafeMode") => self.flip_param("SafeMode"),
            ("ImageMode", "OnClickImageMode") => self.flip_param("ImageMode"),
            ("EmoteSound", "OnClickEmoteSound") => self.flip_param("EmoteSound"),
            ("ChangeLanguage", m) => {
                if let Some(l) = m.strip_prefix("OnClickChange") {
                    if let Some(i) = crate::scenario::lang_index(l) {
                        self.set_language(crate::scenario::LANGS[i]);
                    }
                }
            }
            ("TitleImageToggle", "OnToggleChanged") => {
                let second = arg.as_bool().unwrap_or(arg.as_i64() == Some(1));
                self.e.sys.prefs.insert("title_image".into(), if second { "1" } else { "0" }.into());
                self.panels.title = Some((0.0, second));
                self.requests.push(Request::SaveSystem);
            }
            ("GameQuitter", "ShowConfirmDialog") => {
                if let Some(w) = self.window_of(node, kind, "confirmDialog") {
                    self.ui.nodes[w].active = true;
                }
            }
            ("GameQuitter", "QuitGame") => self.requests.push(Request::Quit),
            ("GameQuitter", "CancelQuit") => {
                if let Some(w) = self.window_of(node, kind, "confirmDialog") {
                    self.ui.nodes[w].active = false;
                }
            }
            ("AdvOpenGallery", "OpenAllCgGallery") => {
                self.e.unlock_gallery();
                self.requests.push(Request::SaveSystem);
            }
            _ => return false,
        }
        true
    }
}
