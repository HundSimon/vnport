// SPDX-License-Identifier: GPL-3.0-or-later
//! Print what the player shows at every stop of a scenario, one JSON object
//! per line, so two implementations can be compared with `diff`.
//!
//! Usage: uttrace <game.pak> <label> [choice index ...]
//! A stop is a page waiting for a tap, a choice, a name prompt or the end.
//! Choices are taken from the list (the trace ends when they run out). Timing is left out
//! on purpose: only the order of events and the state at each stop count.
//!
//! Trace line fields (the same set a trace from the original must give):
//!   n       stop number         at     "Sheet:line" of the last row run
//!   kind    page|choice|name|end
//!   name    speaker             text   page text without tags
//!   win     message window on   menu   menu button on
//!   face    speaker icon key    bg      picture keys on the stage, bottom to top, with x,y,scale
//!   bgm     current music file  audio  sound commands since the last stop
//!   choices choice texts        params non-system parameters
//!   rows    "line command" of every row run since the last stop (If/Else rows included)

use serde_json::{json, Value};
use utcore::{text, AudioCmd, Engine, Wait};

fn r(v: f32) -> f64 {
    (v as f64 * 10.0).round() / 10.0
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: uttrace <game.pak> <label> [choice index ...]");
        std::process::exit(2);
    }
    let pak = lmcore::Pak::open_file(&args[1]).expect("open pak");
    let mut e = Engine::new(Box::new(pak)).expect("engine");
    let mut picks = args[3..].iter().map(|s| s.parse::<usize>().unwrap_or(0));
    e.trace_rows = Some(Vec::new());
    if let Ok(lang) = std::env::var("UTLANG") {
        e.set_language(&lang);
    }
    e.start(&args[2]);
    let mut audio: Vec<Value> = Vec::new();
    let (mut n, mut steps) = (0, 0);
    let mut clock = 0.0f32;
    while steps < 500_000 {
        steps += 1;
        e.update(0.05);
        clock += 0.05;
        for a in e.audio.drain(..) {
            audio.push(match a {
                AudioCmd::Play { ch, file, looped, volume, .. } => json!(format!("play {ch} {file} v={volume:.2}{}", if looped { " loop" } else { "" })),
                AudioCmd::Stop { ch, .. } => json!(format!("stop {ch}")),
            });
        }
        // UTROWS=1 prints each script row with the time it ran, for comparing pacing.
        if std::env::var_os("UTROWS").is_some() {
            for (pc, line, cmd) in e.trace_rows.as_mut().map(|t| t.drain(..).collect::<Vec<_>>()).unwrap_or_default() {
                eprintln!("{clock:.2} {}:{} {cmd}", e.scen.rows.sheet(pc), line + 1);
            }
        }
        // A page that continues by itself types first; a player's tap finishes it (the
        // reference tracer taps whenever the original is typing).
        if e.wait == Wait::Typing && e.typing {
            e.tap();
            continue;
        }
        let kind = match e.wait {
            Wait::Page => "page",
            Wait::Choice => "choice",
            Wait::NameInput => "name",
            Wait::Idle => "end",
            _ => continue,
        };
        if kind == "page" && e.typing {
            e.tap(); // the first tap only finishes the typing
            continue;
        }
        n += 1;
        let at = e.scen.rows.get(e.pc.saturating_sub(1)).map(|w| format!("{}:{}", w.sheet, w.line)).unwrap_or_default();
        let stage: Vec<Value> =
            e.stage().iter().filter(|s| s.alpha > 0.0).map(|s| json!([s.key, r(s.x), r(s.y), r(s.scale)])).collect();
        // Where each layer's target picture sits, as the renderer places it: centre from the middle of the
        // 1920x1080 stage (y up) and size.
        let pics: Vec<(String, utcore::stage::Pic)> =
            e.layers.iter().flat_map(|(n, l)| l.live().map(|s| (n.clone(), s.pic.clone()))).collect();
        let boxes: Vec<Value> = pics
            .into_iter()
            .map(|(layer, p)| {
                let (w, h) = e.pic_size(&p.key);
                let (w, h) = (w * p.scale, h * p.scale);
                let al = p.align.to_ascii_lowercase();
                let cx = if al.contains("left") { p.x + w / 2.0 - 960.0 } else if al.contains("right") { 960.0 + p.x - w / 2.0 } else { p.x };
                let cy = if al.starts_with("bottom") { p.y + h / 2.0 - 540.0 } else if al.starts_with("top") { p.y - h / 2.0 + 540.0 } else { p.y };
                json!([layer, p.key, r(cx), r(cy), r(w), r(h)])
            })
            .collect();
        let params: Value = e.params.iter().map(|(k, v)| (k.clone(), json!(v.text()))).collect::<serde_json::Map<_, _>>().into();
        let line = json!({
            "n": n, "t": r(clock), "at": at, "kind": kind, "name": e.name,
            "text": if kind == "page" { text::plain(&e.glyphs) } else { String::new() },
            "face": e.face,
            "box": boxes, "win": e.window_on, "menu": e.menu_on, "bg": stage,
            "cur": e.layers.values().flat_map(|l| l.live()).map(|s| s.pic.key.clone()).collect::<Vec<_>>(),
            "bgm": e.bgm.as_ref().map(|b| b.0.clone()), "bgmv": e.bgm.as_ref().map(|b| b.1), "audio": audio,
            "choices": e.choices.iter().map(|c| c.text.clone()).collect::<Vec<_>>(),
            "params": params,
            "rows": e.trace_rows.as_mut().map(|t| t.drain(..).map(|(pc, l, c)| format!("{}:{} {}", e.scen.rows.sheet(pc), l + 1, c)).collect::<Vec<_>>()).unwrap_or_default(),
        });
        println!("{line}");
        audio.clear();
        match e.wait {
            Wait::Page => e.tap(),
            Wait::Choice => {
                // The trace ends where the supplied choices run out.
                let Some(i) = picks.next() else { break };
                e.choose(i.min(e.choices.len().saturating_sub(1)));
            }
            Wait::NameInput => e.name_entered("player_name", ""),
            _ => break,
        }
    }
}
