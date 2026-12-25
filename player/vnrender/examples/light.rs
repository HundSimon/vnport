// SPDX-License-Identifier: GPL-3.0-or-later
//! Checks blending of light, meshes and effects on the GPU against numbers
//! worked out by hand. Run it once per renderer with VNPORT_RENDERER set.

use vnrender::{to_light, Blend, Effect, IRect, Point, Quad, Renderer};

const SIDE: u32 = 64;

fn square(x: f32, y: f32, s: f32, color: [f32; 4]) -> [Point; 4] {
    [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)].map(|(u, v)| Point { at: [x + u * s, y + v * s, 1.0], uv: [u, v], color })
}

fn main() -> Result<(), String> {
    let sdl = sdl2::init()?;
    let video = sdl.video()?;
    let mut r = vnrender::open(video.window("light", 320, 200).hidden(), true, |m| eprintln!("{m}"))?;
    println!("{}", r.name());
    if !r.linear() {
        return Err("no light here".into());
    }
    let t = r.target(SIDE, SIDE).ok_or("target")?;
    // Half see-through sRGB orange, to tell the blend modes apart.
    let orange = r.texture(1, 1, &[255, 128, 0, 128]).ok_or("texture")?;
    let o = [1.0, to_light(128.0 / 255.0), 0.0];
    let a = 128.0 / 255.0;
    let mut bad = 0;
    let mut check = |r: &mut dyn Renderer, what: &str, at: (u32, u32), want: [f32; 3]| {
        let (w, _, px) = r.read().unwrap();
        let i = ((at.1 * w + at.0) * 4) as usize;
        let want = want.map(|c| (vnrender::from_light(c.clamp(0.0, 1.0)) * 255.0).round() as i32);
        let got = [px[i] as i32, px[i + 1] as i32, px[i + 2] as i32];
        let ok = (0..3).all(|k| (got[k] - want[k]).abs() <= 2);
        println!("{} {what}: {got:?}, expected {want:?}", if ok { "ok " } else { "BAD" });
        bad += !ok as i32;
    };
    let grey = to_light(100.0 / 255.0);
    let mix = |f: &dyn Fn(f32) -> f32| o.map(f);
    let draw = |r: &mut dyn Renderer, blend, color| {
        r.set_target(Some(t));
        r.clear([100, 100, 100, 255]);
        r.mesh(Some(orange), &square(0.0, 0.0, 64.0, color), &[0, 1, 2, 2, 1, 3], blend);
    };
    draw(&mut *r, Blend::Alpha, [1.0; 4]);
    check(&mut *r, "alpha", (5, 5), mix(&|c| c * a + grey * (1.0 - a)));
    draw(&mut *r, Blend::Premul, [0.5, 0.5, 0.5, 1.0]);
    check(&mut *r, "premultiplied", (5, 5), mix(&|c| c * a * 0.5 + grey * (1.0 - a)));
    draw(&mut *r, Blend::Premul, [1.0, 1.0, 1.0, 0.0]);
    check(&mut *r, "glow", (5, 5), mix(&|c| c * a + grey));
    draw(&mut *r, Blend::Multiply, [1.0; 4]);
    check(&mut *r, "multiply", (5, 5), mix(&|c| c * a * grey + grey * (1.0 - a)));
    draw(&mut *r, Blend::Screen, [1.0; 4]);
    check(&mut *r, "screen", (5, 5), mix(&|c| c * a + grey * (1.0 - c * a)));

    r.set_target(Some(t));
    r.clear([0, 0, 0, 255]);
    r.draw(&Quad::fill(IRect::new(0, 0, 64, 64), [255, 255, 255, 128]));
    check(&mut *r, "a flat colour", (5, 5), [a; 3]);
    // The far side of a picture turned away: its middle is not halfway.
    let two = r.texture(2, 1, &[255, 0, 0, 255, 0, 255, 0, 255]).ok_or("texture")?;
    let mut turned = square(0.0, 0.0, 64.0, [1.0; 4]);
    turned[1].at[2] = 3.0;
    turned[3].at[2] = 3.0;
    r.mesh(Some(two), &turned, &[0, 1, 2, 2, 1, 3], Blend::Alpha);
    // u = (x/3) / ((1-x) + x/3); a quarter of the texture is solid red.
    check(&mut *r, "a turned picture, near side", (30, 30), [1.0, 0.0, 0.0]);

    r.clear([255, 255, 255, 255]);
    r.effect(&Effect::Vignette { center: [0.5, 0.5], color: [0.0; 3], intensity: 1.35, smoothness: 2.0, aspect: 1.0 }, None, None);
    let d = (1.5 / 64.0f32 - 0.5).abs() * 1.35;
    check(&mut *r, "vignette corner", (1, 1), [(1.0 - 2.0 * d * d).max(0.0).powi(2); 3]);
    check(&mut *r, "vignette middle", (32, 32), [1.0; 3]);

    r.clear([255, 255, 255, 255]);
    r.effect(&Effect::Eyelids { upper: 1.0, lower: 1.0, meet: 0.4, curvature: 0.1, softness: 0.05 }, None, None);
    check(&mut *r, "eyes shut", (20, 38), [0.0; 3]);
    r.clear([255, 255, 255, 255]);
    r.effect(&Effect::Eyelids { upper: 0.0, lower: 0.0, meet: 0.4, curvature: 0.1, softness: 0.05 }, None, None);
    check(&mut *r, "eyes open", (20, 2), [1.0; 3]);

    // A white left half, blurred on another target.
    r.clear([0, 0, 0, 255]);
    r.draw(&Quad::fill(IRect::new(0, 0, 32, 64), [255; 4]));
    let t2 = r.target(SIDE, SIDE).ok_or("target")?;
    r.set_target(Some(t2));
    r.effect(&Effect::Blur { offset: 4.0 }, Some(t), None);
    check(&mut *r, "blurred edge", (31, 20), [0.5; 3]);
    r.effect(&Effect::Split { center: [0.0, 0.5], strength: 0.2, falloff: 0.0 }, Some(t), None);
    check(&mut *r, "colours apart", (36, 32), [1.0, 0.0, 0.0]);
    let c = |v: f32| [v; 3];
    r.clear([0, 0, 0, 255]);
    let fog = Effect::Fog { color: [1.0; 3], density: 0.35, haze: 1.0, noise_scale: 1.4, rise: 0.3, sway: 0.0, fade: [2.0, 3.0] };
    r.effect(&fog, None, Some(square(0.0, 0.0, 64.0, [1.0; 4])));
    check(&mut *r, "even fog", (32, 32), c(0.35));
    // The first texture still draws after all this.
    r.draw(&Quad::new(orange, IRect::new(0, 0, 8, 8)));
    check(&mut *r, "a picture at the end", (3, 3), mix(&|c| c * a + 0.35 * (1.0 - a)));
    if bad > 0 {
        return Err(format!("{bad} wrong"));
    }
    Ok(())
}
