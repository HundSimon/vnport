// SPDX-License-Identifier: GPL-3.0-or-later
//! Player for visual novels made with the Utage engine for Unity.
//!
//! It reads the data that tools/utage_pack.py extracts from a game (scenario
//! sheets, pictures, sounds and the UI scene) and plays it. This is an
//! independent implementation that is compatible with Utage's data; it is
//! not affiliated with Utage or its authors. The crate has no platform code.

pub mod app;
pub mod audit;
pub mod engine;
pub mod expr;
mod kc;
pub mod scenario;
pub mod stage;
pub mod text;
pub use vnunity as ui;

pub use app::{App, Request};
pub use engine::{AudioCmd, Engine, Res, Wait};
