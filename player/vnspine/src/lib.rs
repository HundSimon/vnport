// SPDX-License-Identifier: GPL-3.0-or-later
//! Characters in Spine's JSON format (version 4.3): bones, meshes, skins,
//! animations, and the constraints that make hair and clothes follow. Written
//! from the published description of the format; no code of Spine's runtimes is
//! in here. What a file uses and this does not know is an error, never ignored.

mod curve;
mod matrix;
mod puppet;
mod rig;

pub use puppet::{Corner, Patch, Puppet};
pub use rig::{Blend, Prop, Rig};
