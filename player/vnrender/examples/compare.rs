// SPDX-License-Identifier: GPL-3.0-or-later
//! Draws the same made-up picture with every renderer that works here and says
//! how far each is from SDL's: `cargo run --release -p vnrender --example compare`.

use vnrender::{Blend, IRect, Quad, Renderer};

const SIZE: (u32, u32) = (640, 360);

fn pattern(w: u32, h: u32, alpha: bool) -> Vec<u8> {
    let px = |x: u32, y: u32| [(x * 255 / w) as u8, (y * 255 / h) as u8, ((x / 8 + y / 8) % 2 * 200) as u8, if alpha { ((x + y) * 255 / (w + h)) as u8 } else { 255 }];
    (0..h).flat_map(|y| (0..w).flat_map(move |x| px(x, y))).collect()
}

fn scene(r: &mut dyn Renderer) -> Vec<(&'static str, Vec<u8>)> {
    let mut out = Vec::new();
    let opaque = r.texture(200, 120, &pattern(200, 120, false)).unwrap();
    let soft = r.texture(64, 64, &pattern(64, 64, true)).unwrap();
    let mut shot = |r: &mut dyn Renderer, name, draw: &mut dyn FnMut(&mut dyn Renderer)| {
        r.set_target(None);
        r.clear([30, 60, 90, 255]);
        draw(r);
        out.push((name, r.read().unwrap().2));
        r.present();
    };
    shot(r, "same size", &mut |r| r.draw(&Quad::new(opaque, IRect::new(10, 10, 200, 120))));
    shot(r, "larger", &mut |r| r.draw(&Quad::new(opaque, IRect::new(-20, 5, 601, 333))));
    shot(r, "smaller", &mut |r| r.draw(&Quad::new(opaque, IRect::new(50, 50, 77, 41))));
    shot(r, "part", &mut |r| r.draw(&Quad::new(opaque, IRect::new(50, 50, 300, 200)).src(Some(IRect::new(20, 30, 60, 40)))));
    shot(r, "part past the edge", &mut |r| r.draw(&Quad::new(opaque, IRect::new(50, 50, 300, 200)).src(Some(IRect::new(150, 90, 100, 100)))));
    shot(r, "tint and alpha", &mut |r| r.draw(&Quad::new(soft, IRect::new(50, 50, 200, 200)).color([255, 128, 40, 180])));
    shot(r, "add", &mut |r| r.draw(&Quad { blend: Blend::Add, ..Quad::new(soft, IRect::new(50, 50, 200, 200)) }));
    shot(r, "flips", &mut |r| {
        r.draw(&Quad::new(opaque, IRect::new(0, 0, 200, 120)).flip(true));
        r.draw(&Quad { flip_v: true, ..Quad::new(opaque, IRect::new(220, 0, 200, 120)) });
    });
    shot(r, "turned", &mut |r| r.draw(&Quad { angle: 30.0, ..Quad::new(opaque, IRect::new(200, 100, 200, 120)) }));
    shot(r, "clip", &mut |r| {
        r.clip(Some(IRect::new(40, 40, 50, 60)));
        r.draw(&Quad::new(opaque, IRect::new(10, 10, 200, 120)));
        r.clip(Some(IRect::default()));
        r.draw(&Quad::fill(IRect::new(0, 0, 640, 360), [255; 4]));
        r.clip(None);
        r.draw(&Quad::fill(IRect::new(300, 100, 80, 80), [255, 0, 0, 100]));
    });
    let target = r.target(100, 80).unwrap();
    shot(r, "target", &mut |r| {
        r.set_target(Some(target));
        r.clear([0, 200, 0, 255]);
        r.draw(&Quad::new(soft, IRect::new(10, 10, 64, 64)));
        r.set_target(None);
        r.draw(&Quad::new(target, IRect::new(20, 20, 300, 240)).alpha(200));
    });
    let film = r.video(320, 180).unwrap();
    let y: Vec<u8> = (0..180).flat_map(|y| (0..336).map(move |x| (16 + (x * 219 / 336 + y) % 220) as u8)).collect();
    let chroma = |f: fn(u32, u32) -> u32| -> Vec<u8> { (0..90).flat_map(|y| (0..168).map(move |x| (16 + f(x, y) % 225) as u8)).collect() };
    r.update_video(film, &y, &chroma(|x, _| x * 224 / 168), &chroma(|_, y| y * 224 / 90), 336);
    shot(r, "video", &mut |r| r.draw(&Quad::new(film, IRect::new(0, 0, 640, 360))));
    shot(r, "video, half seen", &mut |r| r.draw(&Quad::new(film, IRect::new(100, 40, 320, 180)).alpha(128)));
    // A texture that goes while a quad with it waits to be drawn.
    let gone = r.texture(8, 8, &[200; 256]).unwrap();
    shot(r, "freed early", &mut |r| {
        r.draw(&Quad::new(gone, IRect::new(5, 5, 80, 80)));
        r.free(gone);
    });
    out
}

fn main() -> Result<(), String> {
    let sdl = sdl2::init()?;
    let (video, mut events) = (sdl.video()?, sdl.event_pump()?);
    sdl2::hint::set("SDL_RENDER_SCALE_QUALITY", "1");
    let mut base: Vec<(&str, Vec<u8>)> = Vec::new();
    for name in ["sdl", "vulkan", "gl"] {
        std::env::set_var("VNPORT_RENDERER", name);
        let window = video.window("compare", SIZE.0, SIZE.1).build().map_err(|e| e.to_string())?;
        let mut r = vnrender::open(window, |m| eprintln!("{m}"))?;
        println!("{name}: {}", r.name());
        let got = scene(r.as_mut());
        for ((what, a), (_, b)) in got.iter().zip(&base) {
            let diff: Vec<u8> = a.chunks(4).zip(b.chunks(4)).map(|(a, b)| (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap()).collect();
            let off = diff.iter().filter(|d| **d > 2).count() as f32 * 100.0 / diff.len() as f32;
            println!("  {what:20} largest difference {:3}, {off:.3}% of pixels off by more than 2", diff.iter().max().unwrap());
        }
        if base.is_empty() {
            base = got;
        }
        // The window changes size, then is replaced by another as on Android.
        for (w, h) in [(800, 500), (333, 777)] {
            r.window_mut().set_size(w, h).map_err(|e| e.to_string())?;
            events.poll_iter().for_each(drop);
            for _ in 0..3 {
                r.set_target(None);
                r.clear([9, 9, 9, 255]);
                r.draw(&Quad::fill(IRect::new(w as i32 - 10, h as i32 - 10, 10, 10), [255; 4]));
                let (gw, gh, px) = r.read().ok_or("nothing to read")?;
                assert_eq!(((gw, gh), px.last_chunk()), (r.size(), Some(&[255; 4])));
                r.present();
            }
            r.window_replaced();
        }
        println!("  sizes and new windows: ok");
    }
    Ok(())
}
