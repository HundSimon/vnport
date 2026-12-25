// SPDX-License-Identifier: GPL-3.0-or-later
//! Drawing with SDL's own 2D renderer. It runs on anything, down to OpenGL ES 2.

use crate::{Blend, Effect, IRect, Point, Quad, Renderer, Tex};
use sdl2::pixels::{Color, PixelFormatEnum};
use sdl2::rect::Rect;
use sdl2::render::{BlendMode, Canvas, Texture, TextureCreator};
use sdl2::video::{Window, WindowContext};
use std::collections::HashMap;

pub struct Sdl {
    canvas: Canvas<Window>,
    tc: TextureCreator<WindowContext>,
    tex: HashMap<u32, Texture>,
    next: u32,
    target: Option<Tex>,
    max: u32,
}

fn rect(r: IRect) -> Rect {
    Rect::new(r.x, r.y, r.w.max(1) as u32, r.h.max(1) as u32)
}

/// How much a shadow darkens here.
const SHADOW: f32 = 0.35;

/// SDL cannot multiply a texture by its own alpha, so the last three are only near.
fn blend_mode(b: Blend) -> BlendMode {
    match b {
        Blend::Alpha | Blend::Premul | Blend::Multiply => BlendMode::Blend,
        Blend::Add | Blend::Screen => BlendMode::Add,
    }
}

impl Sdl {
    pub fn new(window: Window) -> Result<Sdl, String> {
        let canvas = window.into_canvas().accelerated().present_vsync().target_texture().build().map_err(|e| e.to_string())?;
        // The videos keep the HD colours of their sources.
        unsafe { sdl2::sys::SDL_SetYUVConversionMode(sdl2::sys::SDL_YUV_CONVERSION_MODE::SDL_YUV_CONVERSION_BT709) };
        let info = canvas.info();
        let max = match (info.max_texture_width, info.max_texture_height) {
            (0, _) | (_, 0) => 2048,
            (a, b) => a.min(b),
        };
        let tc = canvas.texture_creator();
        Ok(Sdl { canvas, tc, tex: HashMap::new(), next: 1, target: None, max })
    }

    fn keep(&mut self, mut t: Texture) -> Tex {
        t.set_blend_mode(BlendMode::Blend);
        let id = self.next;
        self.next += 1;
        self.tex.insert(id, t);
        Tex(id)
    }

    fn bind(&mut self, tex: Option<Tex>) {
        let raw = tex.and_then(|t| self.tex.get(&t.0)).map_or(std::ptr::null_mut(), |t| t.raw());
        // SAFETY: the texture is alive and belongs to this canvas.
        unsafe { sdl2::sys::SDL_SetRenderTarget(self.canvas.raw(), raw) };
    }
}

impl Renderer for Sdl {
    fn name(&self) -> String {
        format!("SDL ({})", self.canvas.info().name)
    }
    fn window(&self) -> &Window {
        self.canvas.window()
    }
    fn window_mut(&mut self) -> &mut Window {
        self.canvas.window_mut()
    }
    fn size(&self) -> (u32, u32) {
        if self.target.is_some() {
            // SDL gives the size of the current target.
            return self.canvas.window().drawable_size();
        }
        self.canvas.output_size().unwrap_or_else(|_| self.canvas.window().drawable_size())
    }
    fn max_texture(&self) -> u32 {
        self.max
    }
    fn linear(&self) -> bool {
        false
    }

    fn texture(&mut self, w: u32, h: u32, rgba: &[u8]) -> Option<Tex> {
        let mut t = self.tc.create_texture_static(PixelFormatEnum::ABGR8888, w, h).ok()?;
        t.update(None, rgba, w as usize * 4).ok()?;
        Some(self.keep(t))
    }
    fn target(&mut self, w: u32, h: u32) -> Option<Tex> {
        let t = self.tc.create_texture_target(PixelFormatEnum::ABGR8888, w, h).ok()?;
        let t = self.keep(t);
        self.bind(Some(t));
        self.canvas.set_draw_color(Color::RGB(0, 0, 0));
        self.canvas.clear();
        self.bind(self.target);
        Some(t)
    }
    fn video(&mut self, w: u32, h: u32) -> Option<Tex> {
        let t = self.tc.create_texture_streaming(PixelFormatEnum::IYUV, w, h).ok()?;
        Some(self.keep(t))
    }
    fn update_video(&mut self, tex: Tex, y: &[u8], u: &[u8], v: &[u8], stride: usize) {
        if let Some(t) = self.tex.get_mut(&tex.0) {
            let _ = t.update_yuv(None, y, stride, u, stride / 2, v, stride / 2);
        }
    }
    fn free(&mut self, tex: Tex) {
        if let Some(t) = self.tex.remove(&tex.0) {
            // SAFETY: the canvas lives as long as this renderer.
            unsafe { t.destroy() };
        }
    }

    fn set_target(&mut self, tex: Option<Tex>) {
        self.target = tex;
        self.bind(tex);
        self.canvas.set_clip_rect(None);
    }
    fn clear(&mut self, [r, g, b, a]: [u8; 4]) {
        self.canvas.set_draw_color(Color::RGBA(r, g, b, a));
        self.canvas.clear();
    }
    fn clip(&mut self, clip: Option<IRect>) {
        match clip {
            // SDL takes an empty rectangle for no clip at all.
            Some(c) if c.w <= 0 || c.h <= 0 => self.canvas.set_clip_rect(Rect::new(-10, -10, 1, 1)),
            Some(c) => self.canvas.set_clip_rect(rect(c)),
            None => self.canvas.set_clip_rect(None),
        }
    }
    fn draw(&mut self, q: &Quad) {
        if q.dst.w <= 0 || q.dst.h <= 0 {
            return;
        }
        let blend = blend_mode(q.blend);
        let [r, g, b, a] = q.color;
        let Some(tex) = q.tex else {
            self.canvas.set_blend_mode(blend);
            self.canvas.set_draw_color(Color::RGBA(r, g, b, a));
            let _ = self.canvas.fill_rect(rect(q.dst));
            return;
        };
        let Some(t) = self.tex.get_mut(&tex.0) else { return };
        t.set_blend_mode(blend);
        t.set_color_mod(r, g, b);
        t.set_alpha_mod(a);
        let (src, dst) = (q.src.map(rect), rect(q.dst));
        let _ = if q.angle != 0.0 || q.flip_h || q.flip_v {
            self.canvas.copy_ex(t, src, dst, q.angle as f64, None, q.flip_h, q.flip_v)
        } else {
            self.canvas.copy(t, src, dst)
        };
    }
    fn mesh(&mut self, tex: Option<Tex>, points: &[Point], corners: &[u32], blend: Blend) {
        use sdl2::sys::{SDL_Color, SDL_FPoint, SDL_RenderGeometry, SDL_Vertex};
        let mut raw = std::ptr::null_mut();
        if let Some(tex) = tex {
            let Some(t) = self.tex.get_mut(&tex.0) else { return };
            t.set_blend_mode(blend_mode(blend));
            t.set_color_mod(255, 255, 255);
            t.set_alpha_mod(255);
            raw = t.raw();
        } else {
            self.canvas.set_blend_mode(blend_mode(blend));
        }
        let premul = !matches!(blend, Blend::Alpha | Blend::Add);
        // A shadow in its own colour would be paler than what it falls on.
        let shadow = blend == Blend::Multiply;
        let vertices: Vec<SDL_Vertex> = points
            .iter()
            .map(|p| {
                let a = if shadow { p.color[3] * SHADOW } else { p.color[3] };
                let c = |i: usize| ((if shadow { 0.0 } else if premul && a > 0.0 { p.color[i] / a } else { p.color[i] }).clamp(0.0, 1.0) * 255.0).round() as u8;
                SDL_Vertex {
                    position: SDL_FPoint { x: p.at[0], y: p.at[1] },
                    color: SDL_Color { r: c(0), g: c(1), b: c(2), a: (a.clamp(0.0, 1.0) * 255.0).round() as u8 },
                    tex_coord: SDL_FPoint { x: p.uv[0], y: p.uv[1] },
                }
            })
            .collect();
        let corners: Vec<i32> = corners.iter().map(|&c| c as i32).collect();
        // SAFETY: SDL reads this many of each and checks the corners.
        unsafe { SDL_RenderGeometry(self.canvas.raw(), raw, vertices.as_ptr(), vertices.len() as i32, corners.as_ptr(), corners.len() as i32) };
    }
    /// Without programs of its own, SDL's renderer shows the picture unchanged.
    fn effect(&mut self, e: &Effect, src: Option<Tex>, _area: Option<[Point; 4]>) {
        let Some(src) = src.filter(|_| matches!(e, Effect::Blur { .. } | Effect::Split { .. })) else { return };
        let (w, h) = match self.target.and_then(|t| self.tex.get(&t.0)) {
            Some(t) => (t.query().width, t.query().height),
            None => self.size(),
        };
        self.draw(&Quad::new(src, IRect::new(0, 0, w as i32, h as i32)));
    }
    fn read(&mut self) -> Option<(u32, u32, Vec<u8>)> {
        let (w, h) = match self.target.and_then(|t| self.tex.get(&t.0)) {
            Some(t) => (t.query().width, t.query().height),
            None => self.size(),
        };
        let px = self.canvas.read_pixels(Rect::new(0, 0, w, h), PixelFormatEnum::ABGR8888).ok()?;
        Some((w, h, px))
    }
    fn present(&mut self) {
        self.canvas.present();
    }
}
