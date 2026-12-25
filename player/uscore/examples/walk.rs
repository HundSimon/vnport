// SPDX-License-Identifier: GPL-3.0-or-later
//! Runs a pack's whole story without a window, taking every choice in turn,
//! and prints what the engine could not follow or find.

use uscore::play::{Pace, Play, Res, START};
use uscore::stage::{Kind, Stage};
use std::collections::BTreeSet;

struct P(vnpak::Pak);
impl Res for P {
    fn read(&mut self, name: &str) -> Option<Vec<u8>> {
        self.0.read(name)
    }
}

fn main() {
    let path = std::env::args().nth(1).expect("walk <game.pak>");
    let mut res = P(vnpak::Pak::open_file(&path).expect("pack"));
    let pace = Pace { text: 1.0, auto: 1.0, skip_unseen: true, skip_past_choices: true };
    let mut notes = BTreeSet::new();
    for pick in 0..3 {
        let mut play = Play::new(&mut res, Stage::default(), true).expect("play");
        play.start(&mut res, START);
        let (mut time, mut lines, mut still, mut choices) = (0.0f32, 0, 0.0f32, 0);
        let mut last = String::new();
        while play.running {
            play.update(&mut res, 0.05, 1, pace, true);
            play.update_sounds(0.05);
            time += 0.05;
            still += 0.05;
            if play.place() != last {
                last = play.place();
                still = 0.0;
            }
            if play.waiting() {
                lines += 1;
                play.next(1);
                play.next(1);
            }
            if !play.choices().is_empty() {
                choices += 1;
                let open: Vec<usize> = (0..play.choices().len()).filter(|&i| play.choices()[i].enabled).collect();
                play.choose(&mut res, open[pick.min(open.len() - 1)]);
            }
            for s in play.sounds().iter().filter(|s| !s.looped).map(|s| s.serial).collect::<Vec<_>>() {
                play.sound_over(s);
            }
            let mut need = Vec::new();
            for s in play.sounds() {
                need.push(s.file());
            }
            for i in &play.stage().items {
                match i.kind {
                    Kind::Character => need.push(format!("spine/{}.json", i.file)),
                    Kind::Effect => {}
                    _ => need.push(format!("pic/{}.png", i.file)),
                }
            }
            for n in need.into_iter().filter(|n| !res.0.contains(n)) {
                notes.insert(format!("missing {n}"));
            }
            if still > 30.0 {
                let screen = play.stage().items.iter().filter(|i| i.kind == Kind::Effect).map(|i| i.key.clone()).collect::<Vec<_>>();
                let hidden: Vec<_> = screen.iter().filter(|k| k.contains("NameInput") || k.contains("Wishlist")).cloned().collect();
                if hidden.is_empty() {
                    println!("stuck at {last}, with {screen:?}");
                    break;
                }
                for k in hidden {
                    println!("  closed {k} at {last}");
                    play.stage_mut().hide(Kind::Effect, &k, 0.0);
                }
                still = 0.0;
            }
        }
        notes.extend(play.notes.iter().cloned());
        println!("way {pick}: {lines} lines, {choices} choices, {time:.0} s of waiting, ended at {last}; left on stage: {}", play.stage().items.len());
    }
    for n in notes {
        println!("{n}");
    }
}
