// SPDX-License-Identifier: GPL-3.0-or-later
//! Play every scenario of a pack without a screen and report problems.
//!
//! Usage: utheadless <game.pak> [part/parts]
//! With `part/parts` it plays only that share of the labels (1/8, 2/8, ...).
//! Starts at each sheet label, taps through pages, takes the first choice
//! (and every other choice on later runs), and lists unknown commands,
//! labels, textures and sounds.

use std::collections::BTreeSet;
use utcore::{Engine, Wait};

fn main() {
    let path = std::env::args().nth(1).expect("usage: utheadless <game.pak>");
    let mut pak = lmcore::Pak::open_file(&path).expect("open pak");
    let ui: serde_json::Value = pak.read("ui.json").and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
    let mut e = Engine::new(Box::new(pak)).expect("engine");
    if let Some(m) = ui["objects"].as_object() {
        e.add_objects(m.keys().map(|k| k.as_str()));
    }
    let share = std::env::args().nth(2).and_then(|a| {
        let (i, n) = a.split_once('/')?;
        Some((i.parse::<usize>().ok()?.max(1) - 1, n.parse::<usize>().ok()?.max(1)))
    });
    let (part, parts) = share.unwrap_or((0, 1));
    let mut starts: Vec<String> = e.scen.labels.keys().cloned().collect();
    starts.sort();
    let mut pages = 0usize;
    let mut stuck = BTreeSet::new();
    let mut pics = BTreeSet::new();
    for (round, start) in starts.iter().enumerate().filter(|(i, _)| i % parts == part) {
        e.start(start);
        let mut steps = 0;
        let mut choice_round = round;
        while !e.ended && steps < 200_000 {
            steps += 1;
            e.update(0.05);
            for s in e.stage() {
                pics.insert(s.key);
            }
            if let Some(f) = e.face.clone() {
                pics.insert(f);
            }
            match e.wait {
                Wait::Page => {
                    e.tap();
                    pages += 1;
                }
                Wait::Choice => {
                    let n = e.choices.len();
                    // Vary the pick so menus that loop back are left eventually.
                    choice_round = choice_round.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    e.choose((choice_round >> 33) % n);
                }
                Wait::NameInput => e.name_entered("player_name", ""),
                Wait::Idle => break,
                _ => {}
            }
            e.audio.clear();
        }
        if steps >= 200_000 {
            stuck.insert(start.clone());
        }
    }
    let mut missing = 0;
    // Prefabs and videos are not pictures.
    for p in pics.iter().filter(|p| !p.starts_with("obj/") && !p.starts_with("vid/")) {
        let w = e.pic_size(p);
        if w.0 == 0.0 {
            missing += 1;
            println!("bad picture {p}");
        }
    }
    println!("{} rows, {} labels, {} pages played, {} pictures ({} bad)", e.scen.rows.len(), starts.len(), pages, pics.len(), missing);
    println!("cg unlocked {}, scenes {}", e.sys.cg.len(), e.sys.scenes.len());
    for u in &e.unknown {
        println!("unknown: {u}");
    }
    for s in &stuck {
        println!("stuck (loop?) from {s}");
    }
    let mut msgs: Vec<_> = e.messages.iter().map(|m| format!("{} {} {}", m.0, m.1, m.2)).collect();
    msgs.sort();
    msgs.dedup();
    for m in msgs {
        println!("message: {m}");
    }
}
