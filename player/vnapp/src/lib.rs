// SPDX-License-Identifier: GPL-3.0-or-later
//! The player program: opens a pack and starts the engine it was made for.
//!
//! Desktop: `vnplayer [game.pak]`. Android: SDLActivity loads libmain.so
//! and calls `SDL_main`, which opens `game.pak` from the APK assets.

mod canvas;
mod lm;
mod us;
mod us_actor;
mod us_ahead;
mod us_script;
mod ut;
mod ut_script;

use serde_json::Value;
use std::sync::Arc;
use vnhost::film::Opener;
use vnhost::log;
use vnpak::Pak;

/// What an engine is started with.
pub(crate) struct Game {
    pub pak: Pak,
    /// game.json
    pub info: Value,
    /// Opens the pack once more.
    pub open: Opener,
}

type Start = fn(&sdl2::Sdl, Game) -> Result<(), String>;

/// The engines by the name game.json gives. Packs that name none are LiveMaker's.
const ENGINES: [(&str, Start); 3] = [("livemaker", lm::run), ("utage", ut::run), ("unistage", us::run)];

pub fn run(path: Option<&str>) -> Result<(), String> {
    let sdl = vnhost::init()?;
    let mut pak = vnhost::open_pak(path)?;
    let info: Value = serde_json::from_slice(&pak.read("game.json").ok_or("no game.json")?).map_err(|e| e.to_string())?;
    let engine = info["engine"].as_str().unwrap_or("livemaker").to_string();
    let (_, start) = ENGINES.iter().find(|e| e.0 == engine).ok_or(format!("this player has no engine \"{engine}\""))?;
    let again = path.map(String::from);
    start(&sdl, Game { pak, info, open: Arc::new(move || vnhost::open_pak(again.as_deref()).ok()) })
}

/// Android entry point called by SDLActivity.
#[no_mangle]
#[allow(non_snake_case)]
pub extern "C" fn SDL_main(_argc: i32, _argv: *const *const i8) -> i32 {
    match std::panic::catch_unwind(|| run(None)) {
        Ok(Ok(())) => 0,
        Ok(Err(e)) => {
            log(&format!("vnplayer: {e}"));
            1
        }
        // The reason is in the log already.
        Err(_) => 2,
    }
}
