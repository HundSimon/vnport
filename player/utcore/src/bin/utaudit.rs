// SPDX-License-Identifier: GPL-3.0-or-later
//! Compare what a game's scenario sheets contain with what the player reads.
//!
//! Usage: utaudit <game.pak> [passes]
//! Plays every label `passes` times (different choice picks each time) while
//! recording the commands run and the arguments read, then prints:
//!   - commands in the sheets that never ran (unhandled, or just unreached),
//!   - arguments that hold values in the sheets but were never read,
//!   - how many rows never ran.

use std::collections::{BTreeMap, BTreeSet};
use utcore::{audit, Engine, Wait};

fn main() {
    let path = std::env::args().nth(1).expect("usage: utaudit <game.pak> [passes]");
    let passes: usize = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(4);
    let pak = lmcore::Pak::open_file(&path).expect("open pak");
    let mut e = Engine::new(Box::new(pak)).expect("engine");
    let mut starts: Vec<String> = e.scen.labels.keys().cloned().collect();
    starts.sort();
    audit::start();
    for pass in 0..passes {
        for (round, start) in starts.iter().enumerate() {
            e.start(start);
            let mut seed = (round + pass * 7919) as u64;
            let mut steps = 0;
            while !e.ended && steps < 200_000 {
                steps += 1;
                e.update(0.05);
                match e.wait {
                    Wait::Page => e.tap(),
                    Wait::Choice => {
                        let n = e.choices.len();
                        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                        e.choose(((seed >> 33) as usize) % n);
                    }
                    Wait::NameInput => e.name_entered("player_name", ""),
                    Wait::Idle => break,
                    _ => {}
                }
                e.audio.clear();
            }
        }
    }
    let seen = audit::take();

    // Inventory: per command, rows and how many have each argument filled in.
    let mut cmds: BTreeMap<String, (usize, [usize; 6], usize, usize)> = BTreeMap::new();
    let mut unrun = 0;
    for (i, r) in e.scen.rows.iter().enumerate() {
        let c = cmds.entry(audit::cmd_key(&r.cmd).to_string()).or_default();
        c.0 += 1;
        for k in 0..6 {
            if !r.args[k].trim().is_empty() {
                c.1[k] += 1;
            }
        }
        if !r.wait.is_empty() {
            c.2 += 1;
        }
        if !r.page.is_empty() {
            c.3 += 1;
        }
        if !seen.contains(&format!("row {i}")) {
            unrun += 1;
        }
    }
    println!("== commands ({} distinct) ==", cmds.len());
    let mut never = BTreeSet::new();
    for (c, (n, args, wait, page)) in &cmds {
        let ran = seen.contains(&format!("run {c}"));
        let used: Vec<String> = (0..6)
            .filter(|k| args[*k] > 0)
            .map(|k| {
                let read = seen.contains(&format!("arg {c}.{}", k + 1));
                format!("Arg{}x{}{}", k + 1, args[k], if read { "" } else { " UNREAD" })
            })
            .collect();
        println!("{:<22} rows {:>6} {:<8} {}{}{}", c, n, if ran { "ran" } else { "NEVER-RAN" }, used.join(" "),
            if *wait > 0 { format!(" WaitTypex{wait}") } else { String::new() },
            if *page > 0 { format!(" PageCtrlx{page}") } else { String::new() });
        if !ran {
            never.insert(c.to_string());
        }
    }
    println!("\n== unread argument values ==");
    for c in ["Shake", "ImageEffect", "ImageEffectOff"] {
        let mut vals = BTreeSet::new();
        for r in e.scen.rows.iter().filter(|r| r.cmd == c) {
            vals.insert(format!("{}|{}|{}|{}", r.args[0], r.args[1], r.args[2], r.page));
        }
        println!("{c}: {vals:?}");
    }
    println!("\n== rows never run ==");
    for (i, r) in e.scen.rows.iter().enumerate() {
        if !seen.contains(&format!("row {i}")) {
            println!("{}:{} [{}] {} {:?}", r.sheet, r.line, i, r.cmd, r.args);
        }
    }
    println!("\nrows never run: {} of {}", unrun, e.scen.rows.len());
    for u in &e.unknown {
        println!("unknown: {u}");
    }
    if !never.is_empty() {
        println!("commands never run: {}", never.into_iter().collect::<Vec<_>>().join(", "));
    }
}
