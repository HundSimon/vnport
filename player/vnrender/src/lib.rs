// SPDX-License-Identifier: GPL-3.0-or-later
//! Drawing for the players: textures and quads on the window or on a texture.
//!
//! Engines and frontends only see `Renderer`. Coordinates are pixels of the
//! current target, y down; colours are 8-bit sRGB values. They are blended as
//! they are, or as light when the renderer was opened with `linear`.

mod gpu;
mod sdl;

use sdl2::video::{Window, WindowBuilder};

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
    /// The next three first multiply the texture's colour by its alpha. The
    /// tint is not: with an alpha of 0 it adds light.
    Premul,
    /// Darkens what is below.
    Multiply,
    /// Lightens what is below.
    Screen,
}

/// A corner of a triangle in a mesh.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    /// Place on the target, and how far away it is, which only matters to how
    /// the texture is stretched in between: 1 everywhere for a flat picture.
    pub at: [f32; 3],
    /// 0 to 1 over the texture.
    pub uv: [f32; 2],
    /// Multiplied into the texture. Light, not sRGB, on a linear renderer.
    pub color: [f32; 4],
}

/// Something a small program on the GPU paints.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Effect {
    /// One round of blurring: the mean of four places this many pixels off.
    Blur { offset: f32 },
    /// Pulls the colours apart, more so further from the centre.
    Split { center: [f32; 2], strength: f32, falloff: f32 },
    /// Dark or coloured edges over the picture that is there.
    Vignette { center: [f32; 2], color: [f32; 3], intensity: f32, smoothness: f32, aspect: f32 },
    /// Drifting steam. The texture coordinates are its own, y up.
    Fog { color: [f32; 3], density: f32, haze: f32, noise_scale: f32, rise: f32, sway: f32, fade: [f32; 2] },
    /// Eyelids closing over the picture; 0 is open for each and 1 is shut.
    Eyelids { upper: f32, lower: f32, meet: f32, curvature: f32, softness: f32 },
}

/// sRGB, 0 to 1, as light.
pub fn to_light(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub fn from_light(c: f32) -> f32 {
    if c <= 0.0031308 {
        c.max(0.0) * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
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
    /// Whether colours blend as light. SDL's renderer never does.
    fn linear(&self) -> bool;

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
    /// Triangles; every three numbers in `corners` are one.
    fn mesh(&mut self, tex: Option<Tex>, points: &[Point], corners: &[u32], blend: Blend);
    /// Paint an effect. `src` is the picture for those that change one, and
    /// `area` is where, as two triangles in the order top left, top right,
    /// bottom left, bottom right; None is the whole target.
    fn effect(&mut self, e: &Effect, src: Option<Tex>, area: Option<[Point; 4]>);
    /// The pixels of the current target: width, height, RGBA.
    fn read(&mut self) -> Option<(u32, u32, Vec<u8>)>;
    /// Show the window's picture.
    fn present(&mut self);
    /// Android gives the app a new window when it comes back to the front.
    fn window_replaced(&mut self) {}
}

/// Where messages go.
pub type Log = fn(&str);

/// Android 10. Vulkan drivers from before it are often broken; Flutter draws the same line.
#[cfg(target_os = "android")]
const VULKAN_SINCE: i32 = 29;

#[cfg(target_os = "android")]
extern "C" {
    // Missing in the sdl2 crate.
    fn SDL_GetAndroidSDKVersion() -> i32;
}

/// Whether Vulkan is worth a try without being asked for.
fn trust_vulkan() -> bool {
    #[cfg(target_os = "android")]
    // SAFETY: asks for a number.
    return unsafe { SDL_GetAndroidSDKVersion() } >= VULKAN_SINCE;
    #[cfg(not(target_os = "android"))]
    true
}

/// Make the window and what draws on it: Vulkan, or else OpenGL ES 3, or else
/// SDL's own renderer. VNPORT_RENDERER=vulkan, gl or sdl asks for one of them.
/// `linear` asks for colours that blend as light, as in games made that way.
pub fn open(window: &mut WindowBuilder, linear: bool, log: Log) -> Result<Box<dyn Renderer>, String> {
    use wgpu::Backends;
    // On Android SDL would put its own OpenGL on every window, and a window
    // takes only one. Its renderer adds that later, if it comes to that. The
    // hint must not stay: with it, each pause of the app takes half a second.
    const OWN_CONTEXT: &str = "SDL_VIDEO_EXTERNAL_CONTEXT";
    sdl2::hint::set(OWN_CONTEXT, "1");
    let window = window.build().map_err(|e| e.to_string());
    sdl2::hint::set(OWN_CONTEXT, "0");
    let mut window = window?;
    let want = std::env::var("VNPORT_RENDERER").unwrap_or_default();
    for (name, backend) in [("vulkan", Backends::VULKAN), ("gl", Backends::GL)] {
        let asked = want == name;
        if !asked && (!want.is_empty() || (name == "vulkan" && !trust_vulkan())) {
            continue;
        }
        match gpu::Gpu::new(window, backend, asked, linear, log) {
            Ok(g) => return Ok(Box::new(g)),
            Err((w, e)) => {
                log(&format!("no {name}: {e}"));
                window = w;
            }
        }
    }
    Ok(Box::new(sdl::Sdl::new(window)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_and_back() {
        for i in 0..=255 {
            let c = i as f32 / 255.0;
            assert!((from_light(to_light(c)) - c).abs() < 1e-5);
        }
    }
}
