//! Check characters: `strain dir name...` reads each, prints how far its links
//! are from rest, plays every animation in every skin and times it.

use std::sync::Arc;
use vnspine::{Puppet, Rig};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    for name in &args[2..] {
        let read = |end: &str| std::fs::read(format!("{}/{name}{end}", args[1])).unwrap();
        let rig = match Rig::read(&read(".json"), &String::from_utf8(read(".atlas")).unwrap()) {
            Ok(r) => Arc::new(r),
            Err(e) => {
                println!("{name}: {e}");
                continue;
            }
        };
        println!("{name}: {} bones, {} links, {} pictures", rig.bones.len(), rig.links.len(), rig.pictures.len());
        let mut p = Puppet::new(rig.clone());
        for (link, from, to, off) in p.strain().into_iter().filter(|s| s.3.abs() > 0.05) {
            println!("  {link}: {from:?} to {to:?} is off by {off}");
        }
        let (mut frames, start) = (0, std::time::Instant::now());
        for skin in &rig.skins {
            for m in &rig.moves {
                let mut p = Puppet::new(rig.clone());
                p.wear(&skin.name);
                p.play(0, "idle", true, 0.0);
                p.play(1, &m.name, true, 0.2);
                let mut widest = 0f32;
                for _ in 0..300 {
                    p.update(1.0 / 60.0);
                    frames += 1;
                    for q in p.patches().iter().flat_map(|q| &q.points) {
                        assert!(q.at[0].is_finite() && q.at[1].is_finite(), "{} {}", skin.name, m.name);
                        widest = widest.max(q.at[0].abs());
                    }
                }
                if widest > 2500.0 {
                    println!("  {} {} is {widest} wide", skin.name, m.name);
                }
            }
        }
        println!("  {:.3} ms a frame", start.elapsed().as_secs_f64() * 1000.0 / f64::from(frames));
    }
}
