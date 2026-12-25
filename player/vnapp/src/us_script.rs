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
    /// How long the longest frame took, in ms.
    pub slowest: f32,
    /// The lines and the choices that `read` went through.
    read: (u32, u32),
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
                *app.play.stage_mut() = Default::default();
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
            // Go on to the line with these words.
            ["find", words @ ..] => {
                let words = words.join(" ");
                for _ in 0..3000 {
                    let lang = app.lang();
                    if app.play.text(lang).contains(&words) {
                        break;
                    }
                    go_on(app, res, 0);
                }
            }
            ["choose", i] => {
                app.play.choose(res, i.parse().unwrap_or(0));
                run_on(app, res);
            }
            // Read on to the end, a line in each frame, and take this choice (or the last) each time.
            ["read", i] => {
                let i: usize = i.parse().unwrap_or(0);
                if app.screen() == Screen::Title {
                    eprintln!("DUMP read {} lines, {} choices", self.read.0, self.read.1);
                    return Flow::Go;
                }
                if app.play.choices().is_empty() {
                    self.read.0 += 1;
                } else {
                    self.read.1 += 1;
                }
                go_on(app, res, i);
                self.cmds.push_front(cmd);
            }
            // Let time pass at once.
            ["sim", secs] => {
                for _ in 0..(f(secs) * 20.0) as u32 {
                    app.update(res, 0.05);
                }
            }
            ["shot", f] => self.shot = Some(f.to_string()),
            // The longest frame since the last time.
            ["slow", what @ ..] => eprintln!("DUMP longest frame {:.1} ms {}", std::mem::take(&mut self.slowest), what.join(" ")),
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

/// Do what the story waits for: the next line, a name, or choice `i` (or the last).
fn go_on(app: &mut App, res: &mut dyn Res, i: usize) {
    match app.screen() {
        Screen::Name => {
            app.event(res, Event::Text("Mila".into()));
            app.event(res, Event::Key(Key::Enter));
            app.update(res, 1.0);
        }
        Screen::Wishlist => {
            eprintln!("DUMP the end at {}", app.play.place());
            app.event(res, Event::Key(Key::Back));
        }
        _ if !app.play.choices().is_empty() => {
            let open: Vec<usize> = (0..app.play.choices().len()).filter(|&k| app.play.choices()[k].enabled).collect();
            let k = open[i.min(open.len() - 1)];
            eprintln!("DUMP choice {:?} at {}", app.play.choices()[k].text[1], app.play.place());
            app.play.choose(res, k);
        }
        _ => {
            let lang = app.lang();
            app.play.finish_typing(lang);
            app.play.next(lang);
        }
    }
    run_on(app, res);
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
