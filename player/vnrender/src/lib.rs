// SPDX-License-Identifier: GPL-3.0-or-later
//! Drawing for the players: textures and quads on the window or on a texture.
//!
//! Engines and frontends only see `Renderer`. Coordinates are pixels of the
//! current target, y down; colours are 8-bit sRGB values, blended as they are.

mod sdl;

use sdl2::video::Window;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl IRect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> IRect {
        IRect { x, y, w, h }
    }
}

/// A texture of the renderer that made it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Tex(pub(crate) u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Blend {
    #[default]
    Alpha,
    Add,
}

/// A rectangle to draw: a texture, or a flat colour without one.
#[derive(Debug, Clone, Copy)]
pub struct Quad {
    pub tex: Option<Tex>,
    /// Part of the texture in its pixels; None is all of it.
    pub src: Option<IRect>,
    pub dst: IRect,
    /// Multiplied into the texture.
    pub color: [u8; 4],
    pub blend: Blend,
    /// Degrees clockwise about the middle of `dst`.
    pub angle: f32,
    pub flip_h: bool,
    pub flip_v: bool,
}

impl Quad {
    pub fn new(tex: Tex, dst: IRect) -> Quad {
        Quad { tex: Some(tex), src: None, dst, color: [255; 4], blend: Blend::Alpha, angle: 0.0, flip_h: false, flip_v: false }
    }
    pub fn fill(dst: IRect, color: [u8; 4]) -> Quad {
        Quad { tex: None, color, ..Quad::new(Tex(0), dst) }
    }
    pub fn src(self, src: Option<IRect>) -> Quad {
        Quad { src, ..self }
    }
    pub fn color(self, color: [u8; 4]) -> Quad {
        Quad { color, ..self }
    }
    pub fn alpha(mut self, a: u8) -> Quad {
        self.color[3] = a;
        self
    }
    pub fn flip(self, flip_h: bool) -> Quad {
        Quad { flip_h, ..self }
    }
}

pub trait Renderer {
    /// What draws, for the log.
    fn name(&self) -> String;
    fn window(&self) -> &Window;
    fn window_mut(&mut self) -> &mut Window;
    /// Size of the window in pixels.
    fn size(&self) -> (u32, u32);
    /// Largest texture side.
    fn max_texture(&self) -> u32;

    /// A picture from RGBA bytes.
    fn texture(&mut self, w: u32, h: u32, rgba: &[u8]) -> Option<Tex>;
    /// A texture to draw on, opaque black at first.
    fn target(&mut self, w: u32, h: u32) -> Option<Tex>;
    /// A texture for the pictures of a video (BT.709, limited range).
    fn video(&mut self, w: u32, h: u32) -> Option<Tex>;
    /// New planes for a `video` texture; the chroma planes have half the stride.
    fn update_video(&mut self, tex: Tex, y: &[u8], u: &[u8], v: &[u8], stride: usize);
    fn free(&mut self, tex: Tex);

    /// Draw on a `target` texture, or on the window (None). Lifts the clip.
    fn set_target(&mut self, tex: Option<Tex>);
    fn clear(&mut self, color: [u8; 4]);
    /// Only draw inside this rectangle; an empty one hides everything.
    fn clip(&mut self, clip: Option<IRect>);
    fn draw(&mut self, q: &Quad);
    /// The pixels of the current target: width, height, RGBA.
    fn read(&mut self) -> Option<(u32, u32, Vec<u8>)>;
    /// Show the window's picture.
    fn present(&mut self);
}

/// The renderer for a window.
pub fn open(window: Window) -> Result<Box<dyn Renderer>, String> {
    Ok(Box::new(sdl::Sdl::new(window)?))
}
