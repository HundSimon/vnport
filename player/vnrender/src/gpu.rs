// SPDX-License-Identifier: GPL-3.0-or-later
//! Drawing with wgpu, on Vulkan or OpenGL ES 3.
//!
//! Quads and meshes are collected and drawn in as few calls as their order allows. The
//! window's picture is drawn on a texture first and copied to the window by
//! `present`, so that it can be read back and does not depend on the format
//! the window has.

use crate::{to_light, Blend, Effect, IRect, Log, Point, Quad, Renderer, Tex};
use raw_window_handle::{DisplayHandle, HandleError, HasDisplayHandle, RawDisplayHandle};
use sdl2::video::Window;
use std::collections::HashMap;
use std::sync::Arc;
use wgpu::{BindGroup, Buffer, CurrentSurfaceTexture, RenderPipeline, SurfaceTargetUnsafe, Texture, TextureFormat, TextureUsages, TextureView};

/// Of pictures and targets. The second makes the GPU blend light.
fn format_of(linear: bool) -> TextureFormat {
    if linear {
        TextureFormat::Rgba8UnormSrgb
    } else {
        TextureFormat::Rgba8Unorm
    }
}

/// The connection to the display server, which lives as long as the program.
#[derive(Debug)]
struct Display(RawDisplayHandle);
// SAFETY: only wgpu uses it, from the thread that draws.
unsafe impl Send for Display {}
unsafe impl Sync for Display {}
impl HasDisplayHandle for Display {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        // SAFETY: SDL keeps the connection open until it quits.
        Ok(unsafe { DisplayHandle::borrow_raw(self.0) })
    }
}

struct Entry {
    /// The picture, or the three planes of a video.
    planes: Vec<Texture>,
    view: TextureView,
    bind: BindGroup,
    w: u32,
    h: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Vertex {
    pos: [f32; 3],
    uv: [f32; 2],
    color: [f32; 4],
}
const VERTEX: usize = std::mem::size_of::<Vertex>();

#[derive(Clone, Copy, PartialEq, Eq)]
struct State {
    /// None is the plain white texture.
    tex: Option<Tex>,
    video: bool,
    blend: Blend,
    clip: Option<IRect>,
    /// Which effect, and a number of its own so that no two are taken for one.
    effect: Option<(usize, u32)>,
}

/// Triangles that go to the GPU in one call.
struct Batch {
    state: State,
    bind: BindGroup,
    /// An effect's numbers.
    numbers: Option<BindGroup>,
    first: u32,
    count: u32,
}

/// Everything drawn on one texture until the target changes.
struct Pass {
    view: TextureView,
    size: (u32, u32),
    clear: Option<[u8; 4]>,
    batches: Vec<Batch>,
}

struct Pipelines {
    /// By blend mode.
    picture: [RenderPipeline; 5],
    video: [RenderPipeline; 2],
    effect: [RenderPipeline; 5],
    window: RenderPipeline,
}

pub struct Gpu {
    // The surface goes before the window it is made for.
    surface: Option<wgpu::Surface<'static>>,
    instance: wgpu::Instance,
    config: wgpu::SurfaceConfiguration,
    device: wgpu::Device,
    queue: wgpu::Queue,
    name: String,
    max: u32,
    pipelines: Pipelines,
    picture_layout: wgpu::BindGroupLayout,
    video_layout: wgpu::BindGroupLayout,
    number_layout: wgpu::BindGroupLayout,
    linear: bool,
    effects: u32,
    sampler: wgpu::Sampler,
    tex: HashMap<u32, Entry>,
    next: u32,
    white: Entry,
    screen: Entry,
    target: Option<Tex>,
    clip: Option<IRect>,
    passes: Vec<Pass>,
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
    vertex_buffer: Buffer,
    index_buffer: Buffer,
    log: Log,
    window: Window,
}

fn make_surface(instance: &wgpu::Instance, window: &Window) -> Result<wgpu::Surface<'static>, String> {
    // SAFETY: `Gpu` drops the surface before the window, and makes a new one
    // when Android replaces what is behind the window.
    unsafe {
        let target = SurfaceTargetUnsafe::from_display_and_window(window, window).map_err(|e| e.to_string())?;
        instance.create_surface_unsafe(target).map_err(|e| e.to_string())
    }
}

/// Set the surface up for a new size. wgpu stops the program when a surface
/// that failed here is drawn on.
fn configure(surface: &wgpu::Surface, device: &wgpu::Device, config: &wgpu::SurfaceConfiguration) -> Result<(), String> {
    let errors = device.push_error_scope(wgpu::ErrorFilter::Validation);
    surface.configure(device, config);
    match pollster::block_on(errors.pop()) {
        Some(e) => Err(e.to_string()),
        None => Ok(()),
    }
}

fn buffer(device: &wgpu::Device, size: usize, usage: wgpu::BufferUsages) -> Buffer {
    device.create_buffer(&wgpu::BufferDescriptor { label: None, size: size as u64, usage: usage | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })
}

fn plane(device: &wgpu::Device, w: u32, h: u32, format: TextureFormat, usage: TextureUsages) -> Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: usage | TextureUsages::TEXTURE_BINDING,
        texture_binding_view_dimension: None,
        view_formats: &[],
    })
}

fn entry(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, sampler: &wgpu::Sampler, planes: Vec<Texture>) -> Entry {
    let views: Vec<TextureView> = planes.iter().map(|t| t.create_view(&Default::default())).collect();
    let mut entries = vec![wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Sampler(sampler) }];
    entries.extend(views.iter().enumerate().map(|(i, v)| wgpu::BindGroupEntry { binding: i as u32 + 1, resource: wgpu::BindingResource::TextureView(v) }));
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout, entries: &entries });
    let (w, h) = (planes[0].width(), planes[0].height());
    Entry { view: views[0].clone(), bind, w, h, planes }
}

fn bind_layout(device: &wgpu::Device, textures: u32) -> wgpu::BindGroupLayout {
    let item = |binding, ty| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty, count: None };
    let texture = wgpu::BindingType::Texture {
        sample_type: wgpu::TextureSampleType::Float { filterable: true },
        view_dimension: wgpu::TextureViewDimension::D2,
        multisampled: false,
    };
    let mut entries = vec![item(0, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering))];
    entries.extend((1..=textures).map(|i| item(i, texture)));
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &entries })
}

fn blend_state(blend: Blend) -> wgpu::BlendState {
    use wgpu::{BlendComponent, BlendFactor as F, BlendOperation::Add};
    let part = |src_factor, dst_factor| BlendComponent { src_factor, dst_factor, operation: Add };
    match blend {
        Blend::Alpha => wgpu::BlendState { color: part(F::SrcAlpha, F::OneMinusSrcAlpha), alpha: part(F::One, F::OneMinusSrcAlpha) },
        Blend::Add => wgpu::BlendState { color: part(F::SrcAlpha, F::One), alpha: part(F::Zero, F::One) },
        Blend::Premul => wgpu::BlendState { color: part(F::One, F::OneMinusSrcAlpha), alpha: part(F::One, F::OneMinusSrcAlpha) },
        Blend::Multiply => wgpu::BlendState { color: part(F::Dst, F::OneMinusSrcAlpha), alpha: part(F::Zero, F::One) },
        Blend::Screen => wgpu::BlendState { color: part(F::One, F::OneMinusSrc), alpha: part(F::Zero, F::One) },
    }
}

fn number_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let ty = wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None };
    let entries = [wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::FRAGMENT, ty, count: None }];
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &entries })
}

fn pipelines(device: &wgpu::Device, picture: &wgpu::BindGroupLayout, video: &wgpu::BindGroupLayout, numbers: &wgpu::BindGroupLayout, linear: bool, window: TextureFormat) -> Pipelines {
    let module = device.create_shader_module(wgpu::include_wgsl!("quad.wgsl"));
    let make = |layouts: &[Option<&wgpu::BindGroupLayout>], fragment: &str, format, blend, write_mask| {
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: layouts, immediate_size: 0 });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(fragment),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("corner"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: VERTEX as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Float32x4],
                })],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some(fragment),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask })],
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    let (all, format) = (wgpu::ColorWrites::ALL, format_of(linear));
    let draw = |layout, fragment, b| make(&[Some(layout)], fragment, format, Some(blend_state(b)), all);
    let effect = |fragment, b: Option<Blend>| make(&[Some(picture), Some(numbers)], fragment, format, b.map(blend_state), all);
    Pipelines {
        picture: [
            draw(picture, "draw_picture", Blend::Alpha),
            draw(picture, "draw_picture", Blend::Add),
            draw(picture, "draw_premul", Blend::Premul),
            draw(picture, "draw_premul", Blend::Multiply),
            draw(picture, "draw_premul", Blend::Screen),
        ],
        video: [Blend::Alpha, Blend::Add].map(|b| draw(video, if linear { "draw_video_light" } else { "draw_video" }, b)),
        effect: [
            effect("blur", None),
            effect("split", None),
            effect("vignette", Some(Blend::Multiply)),
            effect("fog", Some(Blend::Alpha)),
            effect("eyelids", Some(Blend::Alpha)),
        ],
        // The window stays opaque whatever alpha the picture has.
        window: make(&[Some(picture)], if linear { "show_light" } else { "draw_picture" }, window, None, wgpu::ColorWrites::COLOR),
    }
}

/// Which pipeline paints an effect, and its numbers as the shader reads them.
fn effect_numbers(e: &Effect, size: (u32, u32)) -> (usize, [f32; 16]) {
    let mut n = [0.0; 16];
    let mut put = |v: &[f32]| n[..v.len()].copy_from_slice(v);
    let kind = match *e {
        Effect::Blur { offset } => {
            put(&[offset / size.0 as f32, offset / size.1 as f32]);
            0
        }
        Effect::Split { center: [x, y], strength, falloff } => {
            put(&[x, y, strength, falloff]);
            1
        }
        Effect::Vignette { center: [x, y], color: [r, g, b], intensity, smoothness, aspect } => {
            put(&[x, y, intensity, smoothness, r, g, b, aspect]);
            2
        }
        Effect::Fog { color: [r, g, b], density, haze, noise_scale, rise, sway, fade: [f0, f1] } => {
            put(&[r, g, b, density, haze, noise_scale, rise, sway, f0, f1]);
            3
        }
        Effect::Eyelids { upper, lower, meet, curvature, softness } => {
            put(&[upper, lower, meet, curvature, softness]);
            4
        }
    };
    (kind, n)
}

fn overlap(a: IRect, b: IRect) -> Option<IRect> {
    let (x0, y0) = (a.x.max(b.x), a.y.max(b.y));
    let (x1, y1) = ((a.x + a.w).min(b.x + b.w), (a.y + a.h).min(b.y + b.h));
    (x1 > x0 && y1 > y0).then(|| IRect::new(x0, y0, x1 - x0, y1 - y0))
}

fn tint(c: [u8; 4], linear: bool) -> [f32; 4] {
    let [r, g, b, a] = c.map(|v| v as f32 / 255.0);
    if linear {
        [to_light(r), to_light(g), to_light(b), a]
    } else {
        [r, g, b, a]
    }
}

/// The corners of a quad on a target of `size`: top left, top right, bottom
/// left, bottom right. None when nothing of it shows.
fn corners(q: &Quad, tex: (u32, u32), size: (u32, u32), linear: bool) -> Option<[Vertex; 4]> {
    if q.dst.w <= 0 || q.dst.h <= 0 {
        return None;
    }
    let all = IRect::new(0, 0, tex.0 as i32, tex.1 as i32);
    let src = q.src.map_or(Some(all), |s| overlap(s, all))?;
    let (tw, th) = (tex.0 as f32, tex.1 as f32);
    let (mut u0, mut u1) = (src.x as f32 / tw, (src.x + src.w) as f32 / tw);
    let (mut v0, mut v1) = (src.y as f32 / th, (src.y + src.h) as f32 / th);
    if q.flip_h {
        std::mem::swap(&mut u0, &mut u1);
    }
    if q.flip_v {
        std::mem::swap(&mut v0, &mut v1);
    }
    let (hw, hh) = (q.dst.w as f32 / 2.0, q.dst.h as f32 / 2.0);
    let (cx, cy) = (q.dst.x as f32 + hw, q.dst.y as f32 + hh);
    let (sin, cos) = if q.angle == 0.0 { (0.0, 1.0) } else { q.angle.to_radians().sin_cos() };
    let color = tint(q.color, linear);
    let corner = |dx: f32, dy: f32, u: f32, v: f32| {
        let (x, y) = (cx + dx * cos - dy * sin, cy + dx * sin + dy * cos);
        Vertex { pos: [x / size.0 as f32 * 2.0 - 1.0, 1.0 - y / size.1 as f32 * 2.0, 1.0], uv: [u, v], color }
    };
    Some([corner(-hw, -hh, u0, v0), corner(hw, -hh, u1, v0), corner(-hw, hh, u0, v1), corner(hw, hh, u1, v1)])
}

impl Gpu {
    /// Gives the window back if this kind of drawing does not work here. A
    /// software renderer only counts when it is asked for (`any`).
    pub fn new(window: Window, backend: wgpu::Backends, any: bool, linear: bool, log: Log) -> Result<Gpu, (Window, String)> {
        match Self::start(&window, backend, any, linear, log) {
            Ok(make) => Ok(make(window)),
            Err(e) => Err((window, e)),
        }
    }

    fn start(window: &Window, backends: wgpu::Backends, any: bool, linear: bool, log: Log) -> Result<impl FnOnce(Window) -> Gpu, String> {
        let display = window.display_handle().map_err(|e| e.to_string())?.as_raw();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor { backends, display: Some(Box::new(Display(display))), ..wgpu::InstanceDescriptor::new_without_display_handle() });
        let surface = make_surface(&instance, window)?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .map_err(|e| e.to_string())?;
        let info = adapter.get_info();
        if info.device_type == wgpu::DeviceType::Cpu && !any {
            return Err(format!("{} is a software renderer", info.name));
        }
        let limits = wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits());
        let max = limits.max_texture_dimension_2d;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: limits,
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..Default::default()
        }))
        .map_err(|e| e.to_string())?;
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| log(&format!("drawing: {e}"))));

        let caps = surface.get_capabilities(&adapter);
        // Colours go to the window as they are, so not a format that converts them.
        let format = [TextureFormat::Bgra8Unorm, TextureFormat::Rgba8Unorm].into_iter().find(|f| caps.formats.contains(f)).ok_or("no plain 8-bit window format")?;
        // The same switch as for SDL's renderer; tests run faster without.
        let vsync = sdl2::hint::get("SDL_RENDER_VSYNC").as_deref() != Some("0");
        let opaque = caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque);
        let (w, h) = drawable(window);
        let config = wgpu::SurfaceConfiguration {
            format,
            present_mode: if vsync { wgpu::PresentMode::AutoVsync } else { wgpu::PresentMode::AutoNoVsync },
            alpha_mode: if opaque { wgpu::CompositeAlphaMode::Opaque } else { wgpu::CompositeAlphaMode::Auto },
            ..surface.get_default_config(&adapter, w, h).ok_or("the window cannot be drawn on")?
        };
        configure(&surface, &device, &config)?;

        let (picture_layout, video_layout) = (bind_layout(&device, 1), bind_layout(&device, 3));
        let number_layout = number_layout(&device);
        let pipelines = pipelines(&device, &picture_layout, &video_layout, &number_layout, linear, format);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        let white = plane(&device, 1, 1, format_of(linear), TextureUsages::COPY_DST);
        upload(&queue, &white, &[255; 4], 4);
        let white = entry(&device, &picture_layout, &sampler, vec![white]);
        let screen = canvas(&device, &picture_layout, &sampler, linear, w, h);
        let vertex_buffer = buffer(&device, 1024 * VERTEX, wgpu::BufferUsages::VERTEX);
        let index_buffer = buffer(&device, 256 * 24, wgpu::BufferUsages::INDEX);
        Ok(move |window| Gpu {
            surface: Some(surface),
            instance,
            config,
            device,
            queue,
            name: format!("{} ({})", info.backend, info.name),
            max,
            pipelines,
            picture_layout,
            video_layout,
            number_layout,
            linear,
            effects: 0,
            sampler,
            tex: HashMap::new(),
            next: 1,
            white,
            screen,
            target: None,
            clip: None,
            passes: Vec::new(),
            vertices: Vec::new(),
            indices: Vec::new(),
            vertex_buffer,
            index_buffer,
            log,
            window,
        })
    }

    fn keep(&mut self, e: Entry) -> Tex {
        let id = self.next;
        self.next += 1;
        self.tex.insert(id, e);
        Tex(id)
    }

    fn fits(&self, w: u32, h: u32) -> bool {
        (1..=self.max).contains(&w) && (1..=self.max).contains(&h)
    }

    fn canvas_entry(&self) -> &Entry {
        self.target.and_then(|t| self.tex.get(&t.0)).unwrap_or(&self.screen)
    }

    fn begin(&mut self, clear: Option<[u8; 4]>) {
        let e = self.canvas_entry();
        let pass = Pass { view: e.view.clone(), size: (e.w, e.h), clear, batches: Vec::new() };
        self.passes.push(pass);
    }

    /// Send what was drawn so far to the GPU.
    fn flush(&mut self) {
        let mut passes = std::mem::take(&mut self.passes);
        passes.retain(|p| p.clear.is_some() || !p.batches.is_empty());
        if passes.is_empty() {
            self.vertices.clear();
            self.indices.clear();
            return;
        }
        self.upload_vertices();
        let mut encoder = self.device.create_command_encoder(&Default::default());
        for p in &passes {
            let load = match p.clear {
                Some(c) => {
                    let [r, g, b, a] = tint(c, self.linear).map(f64::from);
                    wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a })
                }
                None => wgpu::LoadOp::Load,
            };
            let mut rp = render_pass(&mut encoder, &p.view, load);
            rp.set_vertex_buffer(0, self.vertex_buffer.slice(..));
            rp.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            for b in &p.batches {
                let window = IRect::new(0, 0, p.size.0 as i32, p.size.1 as i32);
                let Some(c) = overlap(b.state.clip.unwrap_or(window), window) else { continue };
                let blend = b.state.blend as usize;
                rp.set_pipeline(match b.state.effect {
                    Some((kind, _)) => &self.pipelines.effect[kind],
                    None if b.state.video => &self.pipelines.video[blend % 2],
                    None => &self.pipelines.picture[blend],
                });
                rp.set_scissor_rect(c.x as u32, c.y as u32, c.w as u32, c.h as u32);
                rp.set_bind_group(0, &b.bind, &[]);
                if let Some(n) = &b.numbers {
                    rp.set_bind_group(1, n, &[]);
                }
                rp.draw_indexed(b.first..b.first + b.count, 0, 0..1);
            }
        }
        self.queue.submit([encoder.finish()]);
    }

    fn upload_vertices(&mut self) {
        fn send<T: Copy>(device: &wgpu::Device, queue: &wgpu::Queue, to: &mut Buffer, from: &mut Vec<T>, usage: wgpu::BufferUsages) {
            // SAFETY: vertices and indices are plain numbers without padding.
            let bytes = unsafe { std::slice::from_raw_parts(from.as_ptr().cast::<u8>(), std::mem::size_of_val(&from[..])) };
            if bytes.len() as u64 > to.size() {
                *to = buffer(device, bytes.len().next_power_of_two(), usage);
            }
            if !bytes.is_empty() {
                queue.write_buffer(to, 0, bytes);
            }
            from.clear();
        }
        send(&self.device, &self.queue, &mut self.vertex_buffer, &mut self.vertices, wgpu::BufferUsages::VERTEX);
        send(&self.device, &self.queue, &mut self.index_buffer, &mut self.indices, wgpu::BufferUsages::INDEX);
    }

    fn push_quad(&mut self, quad: [Vertex; 4]) {
        let at = self.vertices.len() as u32;
        self.vertices.extend(quad);
        self.indices.extend([0, 1, 2, 2, 1, 3].map(|k| at + k));
    }

    /// Make the triangles that were added since `first` part of the picture.
    fn add(&mut self, state: State, bind: BindGroup, numbers: Option<BindGroup>, first: usize) {
        let (first, count) = (first as u32, (self.indices.len() - first) as u32);
        let Some(pass) = self.passes.last_mut() else { return };
        match pass.batches.last_mut().filter(|b| b.state == state) {
            Some(b) => b.count += count,
            None => pass.batches.push(Batch { state, bind, numbers, first, count }),
        }
    }

    /// Points as the GPU takes them, on the current target.
    fn push_points(&mut self, points: &[Point]) {
        let (w, h) = self.passes.last().map_or((1.0, 1.0), |p| (p.size.0 as f32, p.size.1 as f32));
        self.vertices.extend(points.iter().map(|p| Vertex { pos: [p.at[0] / w * 2.0 - 1.0, 1.0 - p.at[1] / h * 2.0, p.at[2]], uv: p.uv, color: p.color }));
    }

    fn picture(&self, tex: Option<Tex>) -> Option<&Entry> {
        match tex {
            Some(t) => self.tex.get(&t.0),
            None => Some(&self.white),
        }
    }

    /// The window's next picture to draw on.
    fn next_picture(&mut self) -> Option<wgpu::SurfaceTexture> {
        let (w, h) = drawable(&self.window);
        for _ in 0..2 {
            if self.surface.is_none() {
                self.surface = make_surface(&self.instance, &self.window).ok();
                (self.config.width, self.config.height) = (0, 0);
            }
            let surface = self.surface.as_ref()?;
            if (self.config.width, self.config.height) != (w, h) {
                (self.config.width, self.config.height) = (w, h);
                if let Err(e) = configure(surface, &self.device, &self.config) {
                    (self.log)(&format!("no picture for the window: {e}"));
                    self.surface = None;
                    return None;
                }
            }
            match surface.get_current_texture() {
                CurrentSurfaceTexture::Success(t) => return Some(t),
                CurrentSurfaceTexture::Suboptimal(t) => {
                    // Good for this frame; set up again for the next one.
                    self.config.width = 0;
                    return Some(t);
                }
                CurrentSurfaceTexture::Outdated => self.config.width = 0,
                CurrentSurfaceTexture::Lost | CurrentSurfaceTexture::Validation => self.surface = None,
                CurrentSurfaceTexture::Timeout | CurrentSurfaceTexture::Occluded => return None,
            }
        }
        None
    }
}

/// Size of the window in pixels, never zero.
fn drawable(window: &Window) -> (u32, u32) {
    let (w, h) = window.drawable_size();
    (w.max(1), h.max(1))
}

fn canvas(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, sampler: &wgpu::Sampler, linear: bool, w: u32, h: u32) -> Entry {
    entry(device, layout, sampler, vec![plane(device, w, h, format_of(linear), TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC)])
}

fn upload(queue: &wgpu::Queue, t: &Texture, data: &[u8], stride: usize) {
    let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride as u32), rows_per_image: None };
    queue.write_texture(t.as_image_copy(), data, layout, t.size());
}

fn render_pass<'a>(encoder: &'a mut wgpu::CommandEncoder, view: &TextureView, load: wgpu::LoadOp<wgpu::Color>) -> wgpu::RenderPass<'a> {
    let ops = wgpu::Operations { load, store: wgpu::StoreOp::Store };
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops })],
        ..Default::default()
    })
}

impl Renderer for Gpu {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn window(&self) -> &Window {
        &self.window
    }
    fn window_mut(&mut self) -> &mut Window {
        &mut self.window
    }
    fn size(&self) -> (u32, u32) {
        drawable(&self.window)
    }
    fn max_texture(&self) -> u32 {
        self.max
    }
    fn linear(&self) -> bool {
        self.linear
    }

    fn texture(&mut self, w: u32, h: u32, rgba: &[u8]) -> Option<Tex> {
        if !self.fits(w, h) || rgba.len() < w as usize * h as usize * 4 {
            return None;
        }
        let t = plane(&self.device, w, h, format_of(self.linear), TextureUsages::COPY_DST);
        upload(&self.queue, &t, rgba, w as usize * 4);
        let e = entry(&self.device, &self.picture_layout, &self.sampler, vec![t]);
        Some(self.keep(e))
    }
    fn target(&mut self, w: u32, h: u32) -> Option<Tex> {
        if !self.fits(w, h) {
            return None;
        }
        let e = canvas(&self.device, &self.picture_layout, &self.sampler, self.linear, w, h);
        self.passes.push(Pass { view: e.view.clone(), size: (w, h), clear: Some([0, 0, 0, 255]), batches: Vec::new() });
        let t = self.keep(e);
        // Go on drawing where we were.
        self.begin(None);
        Some(t)
    }
    fn video(&mut self, w: u32, h: u32) -> Option<Tex> {
        if !self.fits(w, h) {
            return None;
        }
        let half = (w.div_ceil(2), h.div_ceil(2));
        let planes = [(w, h), half, half].map(|(w, h)| plane(&self.device, w, h, TextureFormat::R8Unorm, TextureUsages::COPY_DST));
        let e = entry(&self.device, &self.video_layout, &self.sampler, planes.into());
        Some(self.keep(e))
    }
    fn update_video(&mut self, tex: Tex, y: &[u8], u: &[u8], v: &[u8], stride: usize) {
        let Some(e) = self.tex.get(&tex.0) else { return };
        if let [ty, tu, tv] = &e.planes[..] {
            upload(&self.queue, ty, y, stride);
            upload(&self.queue, tu, u, stride / 2);
            upload(&self.queue, tv, v, stride / 2);
        }
    }
    fn free(&mut self, tex: Tex) {
        // Quads that wait to be drawn keep their own reference to it.
        self.tex.remove(&tex.0);
    }

    fn set_target(&mut self, tex: Option<Tex>) {
        self.target = tex;
        self.clip = None;
        let (w, h) = self.size();
        let (w, h) = (w.min(self.max), h.min(self.max));
        if tex.is_none() && (self.screen.w, self.screen.h) != (w, h) {
            self.screen = canvas(&self.device, &self.picture_layout, &self.sampler, self.linear, w, h);
        }
        self.begin(None);
    }
    fn clear(&mut self, color: [u8; 4]) {
        self.begin(Some(color));
    }
    fn clip(&mut self, clip: Option<IRect>) {
        self.clip = clip;
    }
    fn draw(&mut self, q: &Quad) {
        let Some(e) = self.picture(q.tex) else { return };
        let state = State { tex: q.tex, video: e.planes.len() > 1, blend: q.blend, clip: self.clip, effect: None };
        let (bind, tex_size) = (e.bind.clone(), (e.w, e.h));
        if self.passes.is_empty() {
            self.begin(None);
        }
        let Some(size) = self.passes.last().map(|p| p.size) else { return };
        let Some(quad) = corners(q, tex_size, size, self.linear) else { return };
        let first = self.indices.len();
        self.push_quad(quad);
        self.add(state, bind, None, first);
    }
    fn mesh(&mut self, tex: Option<Tex>, points: &[Point], corners: &[u32], blend: Blend) {
        let Some(e) = self.picture(tex).filter(|e| e.planes.len() == 1) else { return };
        let bind = e.bind.clone();
        if corners.is_empty() || corners.iter().any(|&c| c as usize >= points.len()) {
            return;
        }
        if self.passes.is_empty() {
            self.begin(None);
        }
        let (first, at) = (self.indices.len(), self.vertices.len() as u32);
        self.push_points(points);
        self.indices.extend(corners.iter().map(|c| at + c));
        self.add(State { tex, video: false, blend, clip: self.clip, effect: None }, bind, None, first);
    }
    fn effect(&mut self, e: &Effect, src: Option<Tex>, area: Option<[Point; 4]>) {
        let Some(bind) = self.picture(src).map(|e| e.bind.clone()) else { return };
        if self.passes.is_empty() {
            self.begin(None);
        }
        let Some(size) = self.passes.last().map(|p| p.size) else { return };
        let (kind, n) = effect_numbers(e, size);
        let numbers = buffer(&self.device, 64, wgpu::BufferUsages::UNIFORM);
        let bytes: Vec<u8> = n.iter().flat_map(|v| v.to_ne_bytes()).collect();
        self.queue.write_buffer(&numbers, 0, &bytes);
        let numbers = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.number_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: numbers.as_entire_binding() }],
        });
        let (w, h) = (size.0 as f32, size.1 as f32);
        let point = |u: f32, v: f32| Point { at: [u * w, v * h, 1.0], uv: [u, v], color: [1.0; 4] };
        let first = self.indices.len();
        let at = self.vertices.len() as u32;
        self.push_points(&area.unwrap_or([point(0.0, 0.0), point(1.0, 0.0), point(0.0, 1.0), point(1.0, 1.0)]));
        self.indices.extend([0, 1, 2, 2, 1, 3].map(|k| at + k));
        self.effects = self.effects.wrapping_add(1);
        self.add(State { tex: src, video: false, blend: Blend::Alpha, clip: self.clip, effect: Some((kind, self.effects)) }, bind, Some(numbers), first);
    }
    fn read(&mut self) -> Option<(u32, u32, Vec<u8>)> {
        self.flush();
        let e = self.canvas_entry();
        let (w, h) = (e.w, e.h);
        let stride = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let out = buffer(&self.device, stride as usize * h as usize, wgpu::BufferUsages::MAP_READ);
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: None };
        encoder.copy_texture_to_buffer(e.planes[0].as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &out, layout }, e.planes[0].size());
        self.queue.submit([encoder.finish()]);
        out.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        self.device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        let data = out.slice(..).get_mapped_range().ok()?;
        let px = data.chunks(stride as usize).flat_map(|row| &row[..w as usize * 4]).copied().collect();
        Some((w, h, px))
    }
    fn present(&mut self) {
        self.flush();
        let Some(picture) = self.next_picture() else {
            // Nothing to wait for the screen's rhythm with.
            std::thread::sleep(std::time::Duration::from_millis(16));
            return;
        };
        let size = (picture.texture.width(), picture.texture.height());
        let full = Quad::new(Tex(0), IRect::new(0, 0, size.0 as i32, size.1 as i32));
        if let Some(quad) = corners(&full, (self.screen.w, self.screen.h), size, false) {
            self.push_quad(quad);
        }
        self.upload_vertices();
        let view = picture.texture.create_view(&Default::default());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut rp = render_pass(&mut encoder, &view, wgpu::LoadOp::Clear(wgpu::Color::BLACK));
            rp.set_pipeline(&self.pipelines.window);
            rp.set_vertex_buffer(0, self.vertex_buffer.slice(..));
            rp.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            rp.set_bind_group(0, &self.screen.bind, &[]);
            rp.draw_indexed(0..6, 0, 0..1);
        }
        self.queue.submit([encoder.finish()]);
        self.queue.present(picture);
    }
    fn window_replaced(&mut self) {
        (self.log)("the window is new: drawing on it again");
        self.surface = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_outside_the_picture_is_not_drawn() {
        let q = Quad::new(Tex(1), IRect::new(0, 0, 10, 10)).src(Some(IRect::new(50, 0, 10, 10)));
        assert!(corners(&q, (40, 40), (100, 100), false).is_none());
    }

    #[test]
    fn a_quarter_turn_is_clockwise() {
        let q = Quad { angle: 90.0, ..Quad::new(Tex(1), IRect::new(0, 0, 100, 100)) };
        let top_left = corners(&q, (10, 10), (100, 100), false).unwrap()[0].pos;
        // To the top right.
        assert!((top_left[0] - 1.0).abs() < 1e-5 && (top_left[1] - 1.0).abs() < 1e-5, "{top_left:?}");
    }
}
