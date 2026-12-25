// SPDX-License-Identifier: GPL-3.0-or-later
//! Find choice scripts that reach every branch of a scenario sheet.
//!
//! Usage: utcover <game.pak> <label> [max runs]
//! Walks the choice tree from the label. Each choice state (row and
//! parameters) is expanded once; a pick that leads back to a state already
//! seen ends a script there. Prints one script per line, "label<TAB>picks",
//! and the share of the sheet's rows the scripts run.

use std::collections::{BTreeSet, HashSet};
use utcore::{Engine, Wait};

enum End {
    /// The scenario ended or stopped without another choice.
    Done,
    /// A choice is waiting: (state key, option count, in the same sheet).
    Choice(String, usize, bool),
}

fn run(path: &str, label: &str, picks: &[usize], rows: &mut BTreeSet<usize>) -> End {
    let mut mine = BTreeSet::new();
    let r = run_inner(path, label, picks, &mut mine);
    rows.extend(mine.iter());
    LAST.with(|l| *l.borrow_mut() = mine);
    r
}

thread_local! {
    static LAST: std::cell::RefCell<BTreeSet<usize>> = const { std::cell::RefCell::new(BTreeSet::new()) };
}

fn run_inner(path: &str, label: &str, picks: &[usize], rows: &mut BTreeSet<usize>) -> End {
    let pak = vnpak::Pak::open_file(path).expect("open pak");
    let mut e = Engine::new(Box::new(pak)).expect("engine");
    e.trace_rows = Some(Vec::new());
    e.replay = e.scen.scenes.iter().any(|s| s.label == label);
    e.start(label);
    let sheet = e.scen.rows.get(*e.scen.labels.get(label).unwrap_or(&0)).map(|r| r.sheet.clone()).unwrap_or_default();
    let mut next = 0;
    for _ in 0..400_000 {
        e.update(0.05);
        e.audio.clear();
        if let Some(t) = e.trace_rows.as_mut() {
            rows.extend(t.drain(..).map(|x| x.0));
        }
        match e.wait {
            Wait::Page => e.tap(),
            Wait::Choice => {
                if next < picks.len() {
                    e.choose(picks[next].min(e.choices.len() - 1));
                    next += 1;
                } else {
                    let here = e.scen.rows.get(e.pc).map(|r| r.sheet.clone()).unwrap_or_default();
                    let key = format!("{}|{:?}", e.pc, e.params);
                    return End::Choice(key, e.choices.len(), here == sheet);
                }
            }
            Wait::NameInput => e.name_entered("player_name", ""),
            Wait::Idle => return End::Done,
            _ => {}
        }
        if e.ended {
            return End::Done;
        }
    }
    End::Done
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 3 {
        eprintln!("usage: utcover <game.pak> <label> [max runs]");
        std::process::exit(2);
    }
    let max_runs: usize = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(2000);
    let mut seen: HashSet<String> = HashSet::new();
    let mut rows = BTreeSet::new();
    let mut stack: Vec<Vec<usize>> = vec![vec![]];
    let mut scripts: Vec<(Vec<usize>, BTreeSet<usize>)> = Vec::new();
    let mut runs = 0;
    while let Some(p) = stack.pop() {
        if runs >= max_runs {
            eprintln!("run limit reached; {} prefixes left", stack.len() + 1);
            break;
        }
        runs += 1;
        match run(&a[1], &a[2], &p, &mut rows) {
            End::Done => scripts.push((p, LAST.with(|l| l.borrow().clone()))),
            End::Choice(key, n, same) => {
                if !same || !seen.insert(key) {
                    scripts.push((p, LAST.with(|l| l.borrow().clone())));
                } else {
                    for j in (0..n).rev() {
                        let mut q = p.clone();
                        q.push(j);
                        stack.push(q);
                    }
                }
            }
        }
    }
    let pak = vnpak::Pak::open_file(&a[1]).expect("open pak");
    let e = Engine::new(Box::new(pak)).expect("engine");
    let start = *e.scen.labels.get(&a[2]).unwrap_or(&0);
    let sheet = e.scen.rows.get(start).map(|r| r.sheet.clone()).unwrap_or_default();
    let total = e.scen.rows.iter().filter(|r| r.sheet == sheet).count();
    let got = rows.iter().filter(|i| e.scen.rows.get(**i).is_some_and(|r| r.sheet == sheet)).count();
    if let Ok(f) = std::env::var("UTCOVER_ROWS") {
        use std::io::Write;
        let mut o = std::fs::OpenOptions::new().create(true).append(true).open(f).unwrap();
        for r in &rows {
            let _ = writeln!(o, "{r}");
        }
    }
    for (s, r) in &scripts {
        println!(
            "{}\t{}\t{}",
            a[2],
            s.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(","),
            r.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(",")
        );
    }
    eprintln!("{}: {} scripts, {} runs, rows {}/{}", a[2], scripts.len(), runs, got, total);
}
