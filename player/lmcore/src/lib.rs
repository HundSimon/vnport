// SPDX-License-Identifier: GPL-3.0-or-later
//! LiveMaker 3 runtime: runs the scripts and components of a packed game.
//!
//! The crate has no platform code. A frontend feeds it time and input,
//! applies the audio commands it emits, and draws its display list.

pub mod compo;
pub mod engine;
pub mod funcs;
pub mod lcm;
pub mod props;
pub mod save;
pub mod script;
pub mod text;
pub mod value;

pub use engine::{AudioCmd, DrawItem, Engine, Host, Input};
pub use serde_json as json;
pub use vnpak::Pak;
