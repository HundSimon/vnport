// SPDX-License-Identifier: GPL-3.0-or-later

struct Corner {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
    @location(1) color: vec4f,
}

@vertex
fn corner(@location(0) pos: vec3f, @location(1) uv: vec2f, @location(2) color: vec4f) -> Corner {
    // The third number is how far away the corner is.
    return Corner(vec4f(pos.xy * pos.z, 0.0, pos.z), uv, color);
}

@group(0) @binding(0) var smooth_sampler: sampler;
// A picture, or the brightness of a video.
@group(0) @binding(1) var picture: texture_2d<f32>;

@fragment
fn draw_picture(in: Corner) -> @location(0) vec4f {
    return textureSample(picture, smooth_sampler, in.uv) * in.color;
}

@fragment
fn draw_premul(in: Corner) -> @location(0) vec4f {
    let c = textureSample(picture, smooth_sampler, in.uv);
    return vec4f(c.rgb * c.a, c.a) * in.color;
}

// Light as sRGB, for a window that shows bytes as they are.
@fragment
fn show_light(in: Corner) -> @location(0) vec4f {
    let c = clamp(textureSample(picture, smooth_sampler, in.uv).rgb, vec3f(0.0), vec3f(1.0));
    return vec4f(select(1.055 * pow(c, vec3f(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3f(0.0031308)), 1.0);
}

@group(0) @binding(2) var blue: texture_2d<f32>;
@group(0) @binding(3) var red: texture_2d<f32>;

// BT.709, limited range.
fn video_color(uv: vec2f) -> vec3f {
    let y = 1.164384 * (textureSample(picture, smooth_sampler, uv).r - 16.0 / 255.0);
    let u = textureSample(blue, smooth_sampler, uv).r - 128.0 / 255.0;
    let v = textureSample(red, smooth_sampler, uv).r - 128.0 / 255.0;
    let rgb = vec3f(y + 1.792741 * v, y - 0.213249 * u - 0.532909 * v, y + 2.112402 * u);
    return clamp(rgb, vec3f(0.0), vec3f(1.0));
}

@fragment
fn draw_video(in: Corner) -> @location(0) vec4f {
    return vec4f(video_color(in.uv), 1.0) * in.color;
}

@fragment
fn draw_video_light(in: Corner) -> @location(0) vec4f {
    let c = video_color(in.uv);
    return vec4f(select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(0.04045)), 1.0) * in.color;
}

// ---- effects ----

@group(1) @binding(0) var<uniform> n: array<vec4f, 4>;

@fragment
fn blur(in: Corner) -> @location(0) vec4f {
    let o = n[0].xy;
    return 0.25 * (textureSample(picture, smooth_sampler, in.uv + o)
        + textureSample(picture, smooth_sampler, in.uv - o)
        + textureSample(picture, smooth_sampler, in.uv + vec2f(o.x, -o.y))
        + textureSample(picture, smooth_sampler, in.uv + vec2f(-o.x, o.y)));
}

@fragment
fn split(in: Corner) -> @location(0) vec4f {
    let d = in.uv - n[0].xy;
    let o = d * n[0].z * pow(max(length(d), 1e-4), n[0].w);
    return vec4f(textureSample(picture, smooth_sampler, in.uv - o).r,
        textureSample(picture, smooth_sampler, in.uv).g,
        textureSample(picture, smooth_sampler, in.uv + o).b, 1.0);
}

@fragment
fn vignette(in: Corner) -> @location(0) vec4f {
    let d = abs(in.uv - n[0].xy) * n[0].z * vec2f(n[1].w, 1.0);
    let light = pow(clamp(1.0 - dot(d, d), 0.0, 1.0), n[0].w);
    return vec4f(mix(n[1].rgb, vec3f(1.0), light), 1.0);
}

fn wrap(x: f32) -> f32 {
    return x - 289.0 * trunc(x / 289.0);
}

fn slope(at: vec2f) -> vec2f {
    let p = vec2f(wrap(at.x), wrap(at.y));
    var x = wrap((34.0 * p.x + 1.0) * p.x) + p.y;
    x = wrap((34.0 * x + 1.0) * x);
    x = fract(x / 41.0) * 2.0 - 1.0;
    return normalize(vec2f(x - floor(x + 0.5), abs(x) - 0.5));
}

fn noise(p: vec2f) -> f32 {
    let i = floor(p);
    let f = p - i;
    let a = dot(slope(i), f);
    let b = dot(slope(i + vec2f(0.0, 1.0)), f - vec2f(0.0, 1.0));
    let c = dot(slope(i + vec2f(1.0, 0.0)), f - vec2f(1.0, 0.0));
    let d = dot(slope(i + vec2f(1.0, 1.0)), f - vec2f(1.0, 1.0));
    let k = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    return mix(mix(a, b, k.y), mix(c, d, k.y), k.x) + 0.5;
}

@fragment
fn fog(in: Corner) -> @location(0) vec4f {
    let scale = n[1].y;
    let p = in.uv - vec2f(n[1].w, n[1].z);
    let n1 = noise(p * scale);
    let n2 = noise(vec2f(p.x + 17.3, p.y - 0.4 * n[1].z + 5.1) * scale * 2.3);
    let k = clamp((0.65 * n1 + 0.35 * n2 - 0.2) * 1.53846, 0.0, 1.0);
    let thick = mix(n[1].x, 1.0, k * k * (3.0 - 2.0 * k));
    return vec4f(n[0].rgb, thick * (1.0 - smoothstep(n[2].x, n[2].y, in.uv.y)) * n[0].w);
}

@fragment
fn eyelids(in: Corner) -> @location(0) vec4f {
    let upper = n[0].x;
    let lower = n[0].y;
    let meet = n[0].z;
    let curve = n[0].w;
    let soft = max(n[1].x, 1e-4);
    let v = 1.0 - in.uv.y;
    let k = (2.0 * in.uv.x - 1.0) * (2.0 * in.uv.x - 1.0);
    let half_soft = 0.5 * soft;
    let low = lower * (soft + curve + meet) - (half_soft + curve) + curve * k;
    let high = (half_soft + curve + 1.0) + upper * ((meet - half_soft) - (half_soft + curve + 1.0)) - curve * k;
    let shut = max(1.0 - smoothstep(low - half_soft, low + half_soft, v), smoothstep(high - half_soft, high + half_soft, v));
    return vec4f(0.0, 0.0, 0.0, shut);
}
