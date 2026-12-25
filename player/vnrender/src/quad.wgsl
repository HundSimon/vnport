// SPDX-License-Identifier: GPL-3.0-or-later

struct Corner {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
    @location(1) color: vec4f,
}

@vertex
fn corner(@location(0) pos: vec2f, @location(1) uv: vec2f, @location(2) color: vec4f) -> Corner {
    return Corner(vec4f(pos, 0.0, 1.0), uv, color);
}

@group(0) @binding(0) var smooth_sampler: sampler;
// A picture, or the brightness of a video.
@group(0) @binding(1) var picture: texture_2d<f32>;

@fragment
fn draw_picture(in: Corner) -> @location(0) vec4f {
    return textureSample(picture, smooth_sampler, in.uv) * in.color;
}

@group(0) @binding(2) var blue: texture_2d<f32>;
@group(0) @binding(3) var red: texture_2d<f32>;

// BT.709, limited range.
@fragment
fn draw_video(in: Corner) -> @location(0) vec4f {
    let y = 1.164384 * (textureSample(picture, smooth_sampler, in.uv).r - 16.0 / 255.0);
    let u = textureSample(blue, smooth_sampler, in.uv).r - 128.0 / 255.0;
    let v = textureSample(red, smooth_sampler, in.uv).r - 128.0 / 255.0;
    let rgb = vec3f(y + 1.792741 * v, y - 0.213249 * u - 0.532909 * v, y + 2.112402 * u);
    return vec4f(clamp(rgb, vec3f(0.0), vec3f(1.0)), 1.0) * in.color;
}
