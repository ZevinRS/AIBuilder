struct Frame {
    view_proj: mat4x4<f32>,
    sky_factor: f32,
    block_factor: f32,
    gamma: f32,
    page: f32,
    sky_color: vec4<f32>,
    ambient: vec4<f32>,
    /// Above 0, every block is shown at full brightness.
    fullbright: vec4<f32>,
}
@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var pages: texture_2d_array<f32>;
@group(0) @binding(2) var samp: sampler;

struct In {
    @location(0) pos: vec4<u32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) light: vec4<f32>,
    @location(4) origin: vec3<i32>,
}
struct Out {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) light: vec2<f32>,
    @location(3) @interpolate(flat) page: u32,
}

@vertex
fn vs(v: In) -> Out {
    var o: Out;
    let local = vec3<f32>(v.pos.xyz) / 2048.0 - 8.0;
    o.clip = frame.view_proj * vec4<f32>(local + vec3<f32>(v.origin), 1.0);
    o.uv = v.uv;
    o.color = v.color;
    o.light = v.light.xy;
    o.page = v.pos.w;
    return o;
}

fn brightness(level: f32) -> f32 { return level / (4.0 - 3.0 * level); }

// Same calculation as the game's lightmap shader.
fn lightmap(block: f32, sky: f32) -> vec3<f32> {
    if (frame.fullbright.x > 0.0) { return vec3<f32>(1.0); }
    var c = frame.ambient.rgb + frame.sky_color.rgb * brightness(sky) * frame.sky_factor;
    let m = (2.0 * block - 1.0) * (2.0 * block - 1.0);
    c += mix(vec3<f32>(1.0, 0.85, 0.69), vec3<f32>(1.0), 0.9 * m) * brightness(block) * frame.block_factor;
    c = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    let top = max(max(c.r, c.g), max(c.b, 0.0001));
    let inv = 1.0 - top;
    return mix(c, c * ((1.0 - inv * inv * inv * inv) / top), frame.gamma);
}

// The game's crisp-pixel sampling: sharp texels with antialiased edges.
fn sample_texel(uv: vec2<f32>, page: u32) -> vec4<f32> {
    let px = 1.0 / frame.page;
    let du = dpdx(uv);
    let dv = dpdy(uv);
    let size = max(sqrt(du * du + dv * dv), vec2<f32>(1e-9));
    let t = uv / px;
    let center = round(t) - 0.5;
    let off = clamp((t - center - 0.5) * px / size + 0.5, vec2<f32>(0.0), vec2<f32>(1.0));
    return textureSampleGrad(pages, samp, (center + off) * px, page, du, dv);
}

@fragment
fn fs(v: Out) -> @location(0) vec4<f32> {
    var c = sample_texel(v.uv, v.page & 0xffu);
    if ((v.page & 0x100u) != 0u) {
        if (c.a < 0.5) { discard; }
        c.a = 1.0;
    }
    return vec4<f32>(c.rgb * v.color.rgb * lightmap(v.light.x, v.light.y), c.a * v.color.a);
}
