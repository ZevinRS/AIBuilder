@group(0) @binding(2) var source: texture_2d<f32>;
@group(0) @binding(3) var smooth_samp: sampler;

struct Full { @builtin(position) clip: vec4<f32>, @location(0) @interpolate(flat) exposure: f32 }

fn mean(p: vec2<i32>) -> vec4<f32> {
    let size = vec2<i32>(look.size.xy);
    let q = clamp(p, vec2<i32>(0), size - 1);
    return pixel(q);
}

fn corner(i: u32) -> vec4<f32> { return vec4<f32>(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0); }

@group(0) @binding(4) var meter: texture_2d<f32>;

// Brightens dark rooms and calms bright scenes. The background counts a little, so the picture
// eases over to it as the build leaves the view instead of jumping.
@fragment
fn fs_meter(v: Full) -> @location(0) vec4<f32> {
    var sum = vec2<f32>(0.0);
    for (var i = 0; i < 16; i++) {
        let p = (floor(v.clip.xy) + (vec2<f32>(f32(i % 4), f32(i / 4)) + 0.5) / 4.0) / 256.0;
        let c = mean(vec2<i32>(p * look.size.xy));
        let weight = max(c.a, 0.04);
        sum += vec2<f32>(log2(max(dot(c.rgb, vec3<f32>(0.21, 0.72, 0.07)), 0.002)), 1.0) * weight;
    }
    return vec4<f32>(sum / 16.0, 0.0, 1.0);
}

fn expose() -> f32 {
    let m = textureLoad(meter, vec2<i32>(0), 0).xy;
    return clamp(pow(0.2 / exp2(m.x / m.y), 0.6), 0.35, 4.0);
}

@vertex
fn vs(@builtin(vertex_index) i: u32) -> Full { return Full(corner(i), 1.0); }
@vertex
fn vs_final(@builtin(vertex_index) i: u32) -> Full { return Full(corner(i), expose()); }

@fragment
fn fs_bright(v: Full) -> @location(0) vec4<f32> {
    let p = vec2<i32>(v.clip.xy) * 2;
    let c = (mean(p) + mean(p + vec2<i32>(1, 0)) + mean(p + vec2<i32>(0, 1)) + mean(p + vec2<i32>(1, 1))) / 4.0;
    let top = max(max(c.r, c.g), c.b);
    return vec4<f32>(c.rgb * smoothstep(1.0, 3.0, top), 1.0);
}

@fragment
fn fs_down(v: Full) -> @location(0) vec4<f32> {
    let px = 1.0 / vec2<f32>(textureDimensions(source));
    let uv = v.clip.xy * 2.0 * px;
    var c = vec3<f32>(0.0);
    for (var i = 0; i < 9; i++) {
        let o = vec2<f32>(f32(i % 3) - 1.0, f32(i / 3) - 1.0);
        c += textureSampleLevel(source, smooth_samp, uv + o * px * 1.4, 0.0).rgb * (2.0 - abs(o.x)) * (2.0 - abs(o.y));
    }
    return vec4<f32>(c / 16.0, 1.0);
}

fn soft(uv: vec2<f32>, level: f32) -> vec3<f32> {
    let px = 1.0 / vec2<f32>(textureDimensions(source, i32(level)));
    var c = vec3<f32>(0.0);
    for (var i = 0; i < 9; i++) {
        let o = vec2<f32>(f32(i % 3) - 1.0, f32(i / 3) - 1.0);
        c += textureSampleLevel(source, smooth_samp, uv + o * px * 0.7, level).rgb * (2.0 - abs(o.x)) * (2.0 - abs(o.y));
    }
    return c / 16.0;
}

// Keeps colours rich and only pales the very brightest.
fn film(c_in: vec3<f32>) -> vec3<f32> {
    var c = c_in;
    let low = min(c.r, min(c.g, c.b));
    c -= select(0.04, low - 6.25 * low * low, low < 0.08);
    let peak = max(c.r, max(c.g, c.b));
    let start = 0.76;
    if (peak < start) { return c; }
    let d = 1.0 - start;
    let now = 1.0 - d * d / (peak + d - start);
    c *= now / peak;
    return mix(c, vec3<f32>(now), 1.0 - 1.0 / (0.15 * (peak - now) + 1.0));
}

@fragment
fn fs_final(v: Full) -> @location(0) vec4<f32> {
    var c = mean(vec2<i32>(v.clip.xy)).rgb;
    let uv = v.clip.xy / look.size.xy;
    c += (soft(uv, 0.0) + soft(uv, 1.0) + soft(uv, 2.0) + soft(uv, 3.0) + soft(uv, 4.0)) * 0.05;
    c *= v.exposure;
    let grey = dot(c, vec3<f32>(0.21, 0.72, 0.07));
    c = max(mix(vec3<f32>(grey), c, 0.97), vec3<f32>(0.0));
    c = film(c);
    c = pow(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(1.0 / 2.2));
    c = mix(c, c * c * (3.0 - 2.0 * c), 0.25);
    // Hides steps in smooth gradients.
    let noise = f32(pcg(u32(v.clip.x) + pcg(u32(v.clip.y)))) / 4294967296.0 - 0.5;
    return vec4<f32>(c + noise / 255.0, 1.0);
}
