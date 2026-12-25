// SPDX-License-Identifier: GPL-3.0-or-later
//! Test driver for Utage packs: UT_SCRIPT="wait 90; shot a.png; click 960 540; quit".

use crate::ut::{canvas_nodes, canvases, Editing};
use std::collections::{HashMap, HashSet, VecDeque};
use utcore::engine::Wait;
use utcore::App;
use vnhost::{Flow, Host};

#[derive(Default)]
pub struct Script {
    cmds: VecDeque<String>,
    /// Frames to wait before the next command.
    wait: u32,
    /// Where the next frame's picture goes.
    shot: Option<String>,
    /// A `play` run: steps left, and what it has seen.
    left: u64,
    started: bool,
    rev: bool,
    stuck: u32,
    pc: usize,
    seen: HashSet<String>,
    sheet: String,
}

impl Script {
    pub fn new() -> Script {
        let cmds = std::env::var("UT_SCRIPT").unwrap_or_default();
        Script { cmds: cmds.split(';').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(), pc: usize::MAX, ..Default::default() }
    }

    /// Engine steps per frame.
    pub fn speed(&self) -> u32 {
        if self.left > 0 { 16 } else { 1 }
    }

    /// Run the next command, if its time has come.
    pub fn step(&mut self, app: &mut App, editing: &mut Editing, h: &mut Host) -> Flow {
        if self.wait > 0 {
            self.wait -= 1;
            return Flow::Go;
        }
        // A `play` runs to its end before the next command.
        if self.left > 0 {
            return Flow::Go;
        }
        let Some(cmd) = self.cmds.pop_front() else { return Flow::Go };
        let w: Vec<&str> = cmd.split_whitespace().collect();
        match w.as_slice() {
            ["wait", n] => self.wait = n.parse().unwrap_or(1),
            ["click", x, y] => {
                let (x, y) = (x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0));
                app.press(x, y);
                app.click(x, y);
            }
            ["tap"] => app.e.tap(),
            // A swipe: press, move in steps, release (a touch drag on Android).
            ["drag", x0, y0, x1, y1] => {
                let f = |v: &str| v.parse::<f32>().unwrap_or(0.0);
                let (x0, y0, x1, y1) = (f(x0), f(y0), f(x1), f(y1));
                app.press(x0, y0);
                for i in 1..=10 {
                    let t = i as f32 / 10.0;
                    app.motion(x0 + (x1 - x0) * t, y0 + (y1 - y0) * t);
                }
                app.click(x1, y1);
            }
            ["wheel", x, y, dy] => app.wheel(x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0), dy.parse().unwrap_or(0.0)),
            ["name", rest @ ..] => {
                if let Some((p, _)) = editing.take() {
                    h.stop_text();
                    app.text_entered(&p, &rest.join(" "));
                }
            }
            ["back"] => app.back(),
            // Unlock every CG and scene (testing only; not saved unless something saves).
            // Name the node a click at (x, y) would reach, and its parents.
            ["hit", x, y] => {
                let (x, y) = (x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0));
                let mut cur = app.ui.hit(x, y, &App::CLICKABLE);
                let mut path = Vec::new();
                while let Some(n) = cur {
                    let nd = &app.ui.nodes[n];
                    path.push(format!("{}{:?}", nd.name, nd.clip.map(|c| (c.y, c.y + c.h))));
                    cur = nd.parent;
                }
                eprintln!("HIT {x},{y}: {}", path.join(" < "));
            }
            // Each active scroll view: its rect, its content's extent and scroll.
            ["scrolls"] => {
                for (i, nd) in app.ui.nodes.iter().enumerate() {
                    let Some(c) = nd.comps.iter().find(|c| c.kind == "ScrollRect") else { continue };
                    if !nd.active || nd.dead { continue; }
                    if let Some(ct) = app.ui.ref_node(&c.data["m_Content"]) {
                        let w = nd.world;
                        let cw = app.ui.nodes[ct].world;
                        eprintln!("HIT scroll {i} {} view y={:.0} h={:.0} content y={:.0} h={:.0} ext={:?} scroll={:?}", nd.name, w.y, w.h, cw.y, cw.h, app.ui.content_extent(ct), app.ui.nodes[ct].scroll);
                    }
                }
            }
            ["rects", prefix] => {
                for (i, nd) in app.ui.nodes.iter().enumerate() {
                    if nd.name.starts_with(prefix) && nd.active && !nd.dead {
                        let w = nd.world;
                        eprintln!("HIT rect {i} {} x={:.0} y={:.0} w={:.0} h={:.0}", nd.name, w.x, w.y, w.w, w.h);
                    }
                }
            }
            ["unlock"] => {
                let sc = &app.e.scen;
                let cg: Vec<String> = sc.texture_order.iter().filter(|l| sc.textures[*l].kind.eq_ignore_ascii_case("Event")).cloned().collect();
                let scenes: Vec<String> = sc.scenes.iter().map(|s| s.label.clone()).collect();
                eprintln!("UNLOCK {} cg, {} scenes", cg.len(), scenes.len());
                app.e.sys.cg.extend(cg);
                app.e.sys.scenes.extend(scenes);
            }
            ["skip", on] => app.e.skip = *on == "1",
            // Play on its own for n frames: skip, default name, choices
            // in an order that reaches every branch; stops at the title.
            ["play", n, mode @ ..] => {
                self.left = n.parse().unwrap_or(0);
                self.started = false;
                // "rev": prefer the last unseen choice, for the other branches.
                self.rev = mode.first() == Some(&"rev");
            }
            // Start a label and run to its n-th stop (page or choice, counted as `uttrace`
            // does), taking the given choices on the way. For screenshot comparisons.
            ["goto", label, n, picks @ ..] => {
                let mut picks = picks.iter().map(|p| p.parse::<usize>().unwrap_or(0));
                app.start_game(label);
                let (n, mut seen) = (n.parse().unwrap_or(1), 0usize);
                for _ in 0..500_000 {
                    app.update(0.05);
                    match app.e.wait {
                        Wait::Page if app.e.typing => app.e.tap(),
                        Wait::Page => {
                            seen += 1;
                            if seen >= n {
                                break;
                            }
                            app.e.tap();
                        }
                        Wait::Choice => {
                            seen += 1;
                            let Some(i) = picks.next().filter(|_| seen < n) else { break };
                            app.pick_choice(i);
                        }
                        Wait::Idle => break,
                        _ => {}
                    }
                }
                eprintln!("GOTO stopped at {seen}");
            }
            ["set", name, v] => {
                let v = match *v {
                    "TRUE" => utcore::expr::Val::Bool(true),
                    v => v.parse().map_or_else(|_| utcore::expr::Val::Str(v.into()), utcore::expr::Val::Num),
                };
                app.e.set_param(name, v);
            }
            // Let time pass at once.
            ["sim", secs] => {
                for _ in 0..(secs.parse::<f32>().unwrap_or(0.0) * 20.0) as u32 {
                    app.update(0.05);
                }
            }
            // Print what a click at every step of a grid lands on.
            ["hits", step] => {
                let step = step.parse::<usize>().unwrap_or(40).max(1);
                let mut got: HashMap<usize, (usize, usize, usize)> = HashMap::new();
                for y in (0..1080).step_by(step) {
                    for x in (0..1920).step_by(step) {
                        if let Some(n) = app.ui.hit(x as f32, y as f32, &App::CLICKABLE) {
                            got.entry(n).or_insert((x, y, 0)).2 += 1;
                        }
                    }
                }
                for n in 0..app.ui.nodes.len() {
                    let node = &app.ui.nodes[n];
                    if node.dead || !app.ui.visible(n) || !node.comps.iter().any(|c| c.enabled && App::CLICKABLE.contains(&c.kind.as_str())) {
                        continue;
                    }
                    let w = node.world;
                    if w.x + w.w <= 0.0 || w.x >= 1920.0 || w.y + w.h <= 0.0 || w.y >= 1080.0 {
                        continue;
                    }
                    let c = got.get(&n).map_or(0, |g| g.2);
                    eprintln!("HIT {} {c} {n} [{:.0} {:.0} {:.0} {:.0}] in {}", node.name, w.x, w.y, w.w, w.h, node.parent.map_or("", |p| app.ui.nodes[p].name.as_str()));
                }
            }
            // Click a node by its name, wherever it is.
            ["press", name] => {
                let n = (0..app.ui.nodes.len()).rev().find(|&n| app.ui.nodes[n].name == *name && !app.ui.nodes[n].dead && app.ui.visible(n));
                match n {
                    Some(n) => app.activate(n),
                    None => eprintln!("PRESS no {name}"),
                }
            }
            // Tap on to the next page, choice or name entry.
            // Go on from a row, by the number `dump` prints.
            ["pc", n] => {
                app.e.pc = n.parse().unwrap_or(0);
                app.e.wait = Wait::None;
            }
            ["lang", name] => app.set_language(name),
            ["next"] => {
                app.e.tap();
                for _ in 0..4000 {
                    app.update(0.05);
                    match app.e.wait {
                        Wait::Page if app.e.typing => app.e.tap(),
                        Wait::Page | Wait::Choice | Wait::NameInput | Wait::Idle => break,
                        _ => {}
                    }
                }
            }
            ["shot", f] => self.shot = Some(f.to_string()),
            ["dump"] => {
                eprintln!("unknown={:?} objects={}", app.e.unknown, app.objects.len());
                let st = app.e.stage();
                let row = app.e.scen.rows.get(app.e.pc).map(|r| format!("{}:{} {} {:?}", r.sheet, r.line, r.cmd, r.args)).unwrap_or_default();
                eprintln!(
                    "skip={} typing={} shown={} gl={} view={} wait={:?} pc={} row={} win={}/{} fade_ui={} fade_stage={} stage={:?} msg={:?}",
                    app.e.skip, app.e.typing, app.e.shown, app.e.glyphs.len(), app.view, app.e.wait, app.e.pc, row, app.e.window, app.e.window_on, app.e.fade_ui.alpha, app.e.fade_stage.alpha,
                    st.iter().map(|i| (i.key.clone(), i.alpha)).collect::<Vec<_>>(), app.message_text
                );
            }
            ["canvases"] => {
                for (o, _, r) in canvases(app) {
                    let ns = canvas_nodes(app, r);
                    eprintln!("canvas {} order={o} nodes={}", app.ui.nodes[r].name, ns.len());
                    for n in ns.iter().take(60) {
                        let nd = &app.ui.nodes[*n];
                        eprintln!("   {} {:?} a={} kinds={:?}", nd.name, nd.world, nd.alpha, nd.comps.iter().map(|c| c.kind.as_str()).collect::<Vec<_>>());
                    }
                }
            }
            ["quit"] => return Flow::Quit,
            _ => {}
        }
        Flow::Go
    }

    /// One step of a `play` run.
    pub fn play(&mut self, app: &mut App, editing: &mut Editing, h: &mut Host) {
        if self.left == 0 {
            return;
        }
        self.left -= 1;
        if app.in_game() {
            self.started = true;
            // Skip everything, read or not (a tap would end the skip).
            app.e.sys.skip_unread = true;
            app.e.skip = true;
            if let Some((p, _)) = editing.take() {
                h.stop_text();
                app.text_entered(&p, "");
            }
            if app.e.wait == Wait::Choice && !app.e.choices.is_empty() {
                let cs = &app.e.choices;
                let unseen = |c: &&utcore::engine::Choice| !self.seen.contains(&c.label);
                // The chapter menu always goes in order; story choices may go in reverse.
                let menu = cs.iter().any(|c| c.label.starts_with("*Epi"));
                let i = if self.rev && !menu { cs.iter().rposition(|c| unseen(&c)) } else { cs.iter().position(|c| unseen(&c)) }.unwrap_or(cs.len() - 1);
                let l = cs[i].label.clone();
                eprintln!("PLAY choose {i}/{} {l}", cs.len());
                self.seen.insert(l);
                app.pick_choice(i);
            }
            let sheet = app.e.scen.rows.get(app.e.pc).map(|r| r.sheet.clone()).unwrap_or_default();
            if sheet != self.sheet {
                self.sheet = sheet.clone();
                eprintln!("PLAY sheet {}", self.sheet);
            }
            if app.e.pc == self.pc {
                self.stuck += 1;
                if self.stuck == 600 {
                    eprintln!("PLAY stuck at {sheet}:{} wait {:?}", app.e.pc, app.e.wait);
                }
            } else {
                self.stuck = 0;
                self.pc = app.e.pc;
            }
        } else if self.started {
            eprintln!("PLAY back at title, {} frames left", self.left);
            self.left = 0;
        }
    }

    /// Save the window's picture if a `shot` asked for it.
    pub fn shoot(&mut self, h: &mut Host) {
        if let Some((to, png)) = self.shot.take().and_then(|f| Some((f, h.screenshot()?))) {
            let _ = std::fs::write(to, png);
        }
    }
}
