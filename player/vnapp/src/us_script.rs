// SPDX-License-Identifier: GPL-3.0-or-later
//! Test driver for Unistage packs:
//! US_SCRIPT="wait 90; press NewGameButton; line 3; shot a.png; quit".

use uscore::app::{App, Event, Key, Screen};
use uscore::play::Res;
use std::collections::VecDeque;
use vnhost::{Flow, Host};

#[derive(Default)]
pub struct Script {
    cmds: VecDeque<String>,
    /// Frames to wait before the next command.
    wait: u32,
    shot: Option<String>,
}

/// Longest time a command may take, in steps of a twentieth of a second.
const PATIENCE: u32 = 6000;

impl Script {
    pub fn new() -> Script {
        let cmds = std::env::var("US_SCRIPT").unwrap_or_default();
        Script { cmds: cmds.split(';').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(), ..Default::default() }
    }

    pub fn step(&mut self, app: &mut App, res: &mut dyn Res) -> Flow {
        if self.wait > 0 {
            self.wait -= 1;
            return Flow::Go;
        }
        let Some(cmd) = self.cmds.pop_front() else { return Flow::Go };
        let w: Vec<&str> = cmd.split_whitespace().collect();
        let f = |v: &str| v.parse::<f32>().unwrap_or(0.0);
        match w.as_slice() {
            ["wait", n] => self.wait = n.parse().unwrap_or(1),
            ["move", x, y] => app.event(res, Event::Move(f(x), f(y))),
            ["down", x, y] => app.event(res, Event::Down(f(x), f(y))),
            ["up", x, y] => app.event(res, Event::Up(f(x), f(y))),
            ["click", x, y] => click(app, res, f(x), f(y)),
            ["wheel", n] => app.event(res, Event::Wheel(f(n))),
            ["key", k] => {
                let k = match *k {
                    "enter" => Key::Enter,
                    "back" => Key::Back,
                    "up" => Key::Up,
                    "down" => Key::Down,
                    "left" => Key::Left,
                    "right" => Key::Right,
                    "q" => Key::PreviousTab,
                    "e" => Key::NextTab,
                    "skip" => Key::Skip,
                    _ => Key::Auto,
                };
                app.event(res, Event::Key(k));
                app.event(res, Event::KeyUp(k));
            }
            ["name", rest @ ..] => app.event(res, Event::Text(rest.join(" "))),
            // Click the middle of a node, by its name.
            ["press", name] => {
                let n = (0..app.ui.nodes.len()).rev().find(|&n| app.ui.nodes[n].name == *name && !app.ui.nodes[n].dead && app.ui.visible(n));
                match n.map(|n| app.ui.nodes[n].world) {
                    Some(r) => click(app, res, r.x + r.w / 2.0, r.y + r.h / 2.0),
                    None => eprintln!("PRESS no {name}"),
                }
            }
            // Start a scenario at a row.
            ["at", file, id] => {
                app.close(Screen::Title);
                for _ in 0..40 {
                    app.update(res, 0.05);
                }
                app.play.start_at(res, file, id.parse().unwrap_or(0));
            }
            // Go on by this many lines, or to the next choice or screen.
            ["line", n] => {
                for _ in 0..n.parse().unwrap_or(1) {
                    let lang = app.lang();
                    app.play.finish_typing(lang);
                    app.play.next(lang);
                    run_on(app, res);
                }
            }
            ["choose", i] => {
                app.play.choose(res, i.parse().unwrap_or(0));
                run_on(app, res);
            }
            // Let time pass at once.
            ["sim", secs] => {
                for _ in 0..(f(secs) * 20.0) as u32 {
                    app.update(res, 0.05);
                }
            }
            ["shot", f] => self.shot = Some(f.to_string()),
            ["dump"] => {
                let p = &app.play;
                eprintln!("DUMP {:?} at {} choices {} text {:?}", app.screen(), p.place(), p.choices().len(), p.text(app.lang()));
                for i in &p.stage().items {
                    eprintln!("DUMP  {:?} {} at {:?} scale {:?} alpha {:?} {} {:?}", i.kind, i.file, i.pos.now(), i.scale.now(), i.alpha.now(), i.skin, i.plays);
                }
                for n in &p.notes {
                    eprintln!("DUMP note {n}");
                }
            }
            ["quit"] => return Flow::Quit,
            _ => eprintln!("SCRIPT? {cmd}"),
        }
        Flow::Go
    }

    /// Save the window's picture if a `shot` asked for it.
    pub fn shoot(&mut self, h: &mut Host) {
        if let Some((to, png)) = self.shot.take().and_then(|f| Some((f, h.screenshot()?))) {
            let _ = std::fs::write(to, png);
        }
    }
}

fn run_on(app: &mut App, res: &mut dyn Res) {
    for _ in 0..PATIENCE {
        app.update(res, 0.05);
        if app.play.waiting() || !app.play.choices().is_empty() || app.screen() != Screen::Story {
            return;
        }
    }
    eprintln!("SCRIPT gave up at {}", app.play.place());
}

fn click(app: &mut App, res: &mut dyn Res, x: f32, y: f32) {
    app.event(res, Event::Move(x, y));
    app.event(res, Event::Down(x, y));
    app.event(res, Event::Up(x, y));
}
