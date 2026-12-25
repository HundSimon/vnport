// SPDX-License-Identifier: GPL-3.0-or-later
//! Write one entry of a pack to stdout. Usage: utdump <game.pak> <entry>
use std::io::Write;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 3 {
        eprintln!("usage: utdump <game.pak> <entry>");
        std::process::exit(2);
    }
    let mut pak = vnpak::Pak::open_file(&a[1]).expect("open pak");
    match pak.read(&a[2]) {
        Some(b) => std::io::stdout().write_all(&b).unwrap(),
        None => {
            eprintln!("no such entry");
            std::process::exit(1);
        }
    }
}
