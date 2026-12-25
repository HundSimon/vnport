// SPDX-License-Identifier: GPL-3.0-or-later
//! Check that saving and loading in the middle of a scenario changes nothing.
//!
//! Usage: utsave <game.pak> <label> <every> <window> [choice index ...]
//! Plays the label. At every `every`-th page it saves, plays `window` more
//! stops, loads the save and plays the same stretch again. Each stop (text,
//! speaker, stage, music, parameters, choices) must match the first time.

use utcore::{text, Engine, Wait};

type Stop = String;

/// Run to the next stop; None when the script ends or a choice has no pick.
fn stop(e: &mut Engine, picks: &mut std::vec::IntoIter<usize>, take: bool) -> Option<Stop> {
    for _ in 0..200_000 {
        e.update(0.05);
        e.audio.clear();
        let kind = match e.wait {
            Wait::Page if !e.typing => "page",
            Wait::Choice => "choice",
            Wait::NameInput => "name",
            Wait::Idle => return None,
            Wait::Page => {
                e.tap();
                continue;
            }
            _ => continue,
        };
        let stage: Vec<_> = e.stage().iter().filter(|s| s.alpha > 0.0).map(|s| format!("{}@{:.0},{:.0}", s.key, s.x, s.y)).collect();
        let s = format!(
            "{kind}|{}|{}|{}|{}|{:?}|{:?}|{:?}|{:?}",
            e.name,
            text::plain(&e.glyphs),
            e.window_on,
            e.menu_on,
            stage,
            e.bgm.as_ref().map(|b| &b.0),
            e.params,
            e.choices.iter().map(|c| c.text.clone()).collect::<Vec<_>>()
        );
        match e.wait {
            Wait::Page => e.tap(),
            Wait::Choice => {
                if !take {
                    return Some(s);
                }
                let i = picks.next()?;
                e.choose(i.min(e.choices.len().saturating_sub(1)));
            }
            Wait::NameInput => e.name_entered("player_name", ""),
            _ => {}
        }
        return Some(s);
    }
    None
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 5 {
        eprintln!("usage: utsave <game.pak> <label> <every> <window> [choice index ...]");
        std::process::exit(2);
    }
    let every: usize = a[3].parse().unwrap();
    let window: usize = a[4].parse().unwrap();
    let picks: Vec<usize> = a[5..].iter().map(|s| s.parse().unwrap_or(0)).collect();
    let pak = vnpak::Pak::open_file(&a[1]).expect("open pak");
    let mut e = Engine::new(Box::new(pak)).expect("engine");
    e.start(&a[2]);
    let mut it = picks.clone().into_iter();
    let (mut n, mut tested, mut bad) = (0usize, 0usize, 0usize);
    while let Some(cur) = stop(&mut e, &mut it, true) {
        n += 1;
        if n % every != 0 || !cur.starts_with("page") {
            continue;
        }
        let Some(snap) = e.save_state() else { continue };
        // Play on without loading, using a copy of the remaining picks.
        let mut it1 = it.clone();
        let mut first = Vec::new();
        for _ in 0..window {
            match stop(&mut e, &mut it1, true) {
                Some(s) => first.push(s),
                None => break,
            }
        }
        e.restore(&snap);
        let mut it2 = it.clone();
        let mut second = Vec::new();
        for _ in 0..=first.len() {
            match stop(&mut e, &mut it2, true) {
                Some(s) => second.push(s),
                None => break,
            }
        }
        tested += 1;
        let mut ok = second.first() == Some(&cur);
        ok &= second.len() == first.len() + 1 && second[1..] == first[..];
        if !ok {
            bad += 1;
            if bad <= 5 {
                println!("MISMATCH after stop {n}:");
                let want: Vec<&Stop> = std::iter::once(&cur).chain(first.iter()).collect();
                for (i, (w, g)) in want.iter().zip(second.iter()).enumerate() {
                    if *w != g {
                        println!("  +{i} saved-run: {w}\n  +{i} loaded   : {g}");
                        break;
                    }
                }
                if want.len() != second.len() {
                    println!("  lengths {} vs {}", want.len(), second.len());
                }
            }
        }
        // Carry on from the loaded state (same as the original run).
        it = it2;
        let _ = &mut it1;
    }
    println!("{}: {} stops, {} save/load checks, {} mismatches", a[2], n, tested, bad);
}
