// The window's version of shader mode: soft light is worked out once per block corner and kept, so
// drawing a frame only adds sun, shine and haze. Nothing here is random, so nothing is grainy.
fn rnd() -> f32 { return 0.5; }

/// Light collected at each distinct corner and how many samples it holds. The studio floor's points come last.
@group(0) @binding(12) var<storage, read> baked: array<vec4<f32>>;
@group(0) @binding(14) var shade_samp: sampler_comparison;
/// Which entry of `baked` each vertex uses.
@group(0) @binding(15) var<storage, read> ids: array<u32>;

struct LiveIn {
    @location(0) pos: vec4<u32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) light: vec4<f32>,
    @location(4) origin: vec4<i32>,
    @builtin(vertex_index) index: u32,
}
struct Live {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) local: vec3<f32>,
    @location(3) quad: vec2<f32>,
    @location(4) @interpolate(flat) origin: vec3<f32>,
    @location(5) @interpolate(flat) slot: vec3<f32>,
    /// Page and flags, material, 1 when mirrored.
    @location(6) @interpolate(flat) facts: vec3<u32>,
    @location(7) @interpolate(flat) l0: vec4<f32>,
    @location(8) @interpolate(flat) l1: vec4<f32>,
    @location(9) @interpolate(flat) l2: vec4<f32>,
    @location(10) @interpolate(flat) l3: vec4<f32>,
}

fn kept(i: u32) -> vec4<f32> {
    let b = baked[i];
    return select(vec4<f32>(0.0), vec4<f32>(b.rgb / max(b.w, 1.0), 1.0), b.w > 0.0);
}

fn live(v: LiveIn) -> Live {
    let b = vertex(In(v.pos, v.uv, v.color, v.light, v.origin.xyz));
    var o: Live;
    o.uv = b.uv;
    o.color = b.color;
    o.local = b.local;
    o.origin = b.origin;
    o.slot = b.slot;
    o.facts = vec3<u32>(b.page, b.material, 0u);
    // All four corners go to every pixel, which blends them without a crease along the diagonal.
    let k = v.index & 3u;
    let first = u32(v.origin.w) + v.index - k;
    o.quad = vec2<f32>(f32(k == 1u || k == 2u), f32(k >= 2u));
    o.l0 = kept(ids[first]);
    o.l1 = kept(ids[first + 1u]);
    o.l2 = kept(ids[first + 2u]);
    o.l3 = kept(ids[first + 3u]);
    return o;
}

@vertex
fn vs_live(v: LiveIn) -> Live {
    var o = live(v);
    o.clip = look.view_proj * vec4<f32>(o.local + o.origin, 1.0);
    return o;
}
@vertex
fn vs_live_mirror(v: LiveIn) -> Live {
    var o = live(v);
    var p = o.local + o.origin;
    p.y = 2.0 * look.toward.w - p.y;
    o.clip = look.view_proj * vec4<f32>(p, 1.0);
    o.facts.z = 1u;
    return o;
}

/// Direct sun with softened shadow edges. The samples lie in the surface, so it never shades itself.
fn sun_at(pos: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let slope = dot(n, look.sun.xyz);
    if (slope <= 0.0 || look.sun_color.w <= 0.0) { return vec3<f32>(0.0); }
    let side = normalize(cross(n, select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.y) > 0.7)));
    let p = look.sun_proj * vec4<f32>(pos + n * (0.02 + look.sun.w * 1.5), 1.0);
    let a = look.sun_proj * vec4<f32>(side * 0.07, 0.0);
    let b = look.sun_proj * vec4<f32>(cross(n, side) * 0.07, 0.0);
    // Past the far end of the shadow picture nothing is in the way.
    var lit = 0.0;
    for (var i = 0; i < 12; i++) {
        let r = sqrt((f32(i) + 0.5) / 12.0);
        let t = f32(i) * 2.3999632;
        let q = p.xyz + a.xyz * (r * cos(t)) + b.xyz * (r * sin(t));
        lit += textureSampleCompareLevel(sun_depth, shade_samp, q.xy * vec2<f32>(0.5, -0.5) + 0.5, min(q.z, 1.0) - 1e-5);
    }
    if (lit <= 0.0) { return vec3<f32>(0.0); }
    let tint = textureSampleLevel(sun_tint, samp, p.xy * vec2<f32>(0.5, -0.5) + 0.5, 0.0).rgb;
    return look.sun_color.rgb * slope * linear(tint) * lit / 12.0;
}

fn mirror_ray(pos: vec3<f32>, n: vec3<f32>, d: vec3<f32>, around: vec3<f32>, at: vec2<f32>, rough: f32) -> vec3<f32> {
    let h = glimpse(pos + n * 0.01, d, 96.0, distance(pos, look.eye.xyz), rough);
    if (!h.found) { return backdrop(at, d); }
    return h.color * (around + sun_at(h.pos, h.normal)) + h.glow;
}

fn shade(v: Live, blended: bool) -> vec4<f32> {
    let c = sample_texel(v.uv, v.facts.x, v.slot, look.extra.x);
    var n = normalize(cross(dpdx(v.local), dpdy(v.local)));
    let edge = fwidth(c.a);
    var cover = 1.0;
    if ((v.facts.x & 0x100u) != 0u) {
        cover = clamp((c.a - 0.5) / max(edge, 1e-3) + 0.5, 0.0, 1.0);
        if (cover <= 0.0) { discard; }
    }
    let pos = v.local + v.origin;
    var eye = look.eye.xyz;
    var view = look.toward.xyz;
    if (v.facts.z == 1u) {
        eye.y = 2.0 * look.toward.w - eye.y;
        view.y = -view.y;
    }
    if (look.eye.w < 0.5) { view = normalize(pos - eye); }
    if (max(max(abs(n.x), abs(n.y)), abs(n.z)) > 0.995) { n = round(n); }
    if (dot(n, view) > 0.0) { n = -n; }
    let kind = v.facts.y & 15u;
    if (kind == 4u) { n = vec3<f32>(0.0, 1.0, 0.0); }

    let q = clamp(v.quad, vec2<f32>(0.0), vec2<f32>(1.0));
    let sum = mix(mix(v.l0, v.l1, q.x), mix(v.l3, v.l2, q.x), q.y);
    // Corners buried in blocks hold nothing, so the others speak for them.
    let around = select(look.zenith.rgb * 0.2, sum.rgb / max(sum.w, 1e-3), sum.w > 1e-3);
    let color = linear(c.rgb * v.color.rgb);
    var out = color * (around + sun_at(pos, n));

    let facing = clamp(-dot(n, view), 0.0, 1.0);
    let rim = pow(1.0 - facing, 5.0);
    var keep = 1.0;
    var shiny = 0.0;
    var rough = 0.0;
    var tint = vec3<f32>(1.0);
    var m = n;
    if (blended) {
        keep = select(c.a * v.color.a, 0.6, kind == 1u);
        shiny = 0.03 + 0.97 * rim;
        if (kind == 1u && n.y > 0.5) {
            let w = pos.xz + vec2<f32>(look.base.xz & vec2<i32>(1023));
            m = normalize(vec3<f32>(0.03 * sin(w.x * 2.1 + w.y * 1.3) + 0.02 * sin(w.x * 5.3 - w.y * 3.7), 1.0, 0.03 * sin(w.y * 2.7 - w.x * 0.9) + 0.02 * sin(w.y * 6.1 + w.x * 2.9)));
        }
    } else if (kind == 3u) {
        shiny = 0.16 + 0.5 * rim;
        rough = 0.05;
        tint = mix(color / max(max(color.r, color.g), max(color.b, 0.05)), vec3<f32>(1.0), 0.3);
    } else if (kind == 5u) {
        shiny = 0.025 + 0.2 * rim;
        rough = 0.3;
    }
    if (v.facts.y >= 16u) {
        out += shining(color, f32(v.facts.y >> 4u) / 15.0);
    }
    out *= keep;
    var alpha = keep;
    if (shiny > 0.02) {
        var d = reflect(view, m);
        if (dot(d, n) < 0.02) { d = normalize(d + n * (0.02 - dot(d, n))); }
        out = mix(out, tint * mirror_ray(pos, n, d, around, v.clip.xy, rough), shiny);
        alpha = mix(keep, 1.0, shiny);
    }
    if (look.size.w < 0.5 && look.eye.w < 0.5) {
        let away = max(distance(pos, look.eye.xyz) - look.extra.w, 0.0) / look.extra.w;
        out = mix(sky(vec3<f32>(view.x, 0.02, view.z)) * alpha, out, exp(-away * 0.35));
    }
    let top = max(max(out.r, out.g), out.b);
    return vec4<f32>(out * min(1.0, 14.0 / max(top, 1e-4)), select(cover, alpha, blended));
}

@fragment
fn fs_live(v: Live) -> @location(0) vec4<f32> { return shade(v, false); }
@fragment
fn fs_live_clear(v: Live) -> @location(0) vec4<f32> { return shade(v, true); }

@vertex
fn vs_far(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

fn ray_from(at: vec2<f32>) -> array<vec3<f32>, 2> {
    let ndc = vec2<f32>(at.x / look.size.x * 2.0 - 1.0, 1.0 - at.y / look.size.y * 2.0);
    let a = look.inverse * vec4<f32>(ndc, 1.0, 1.0);
    let b = look.inverse * vec4<f32>(ndc, 0.01, 1.0);
    let p = a.xyz / a.w;
    return array<vec3<f32>, 2>(p, normalize(b.xyz / b.w - p));
}

@fragment
fn fs_far(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let ray = ray_from(at.xy);
    return vec4<f32>(backdrop(at.xy, ray[1]), 0.0);
}

/// The studio floor: the backdrop darkened by shadows and lit by lamps, over the mirrored build.
@fragment
fn fs_ground(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let ray = ray_from(at.xy);
    if (ray[1].y > -1e-4 || ray[0].y < look.toward.w) { discard; }
    let p = ray[0] + ray[1] * ((look.toward.w - ray[0].y) / ray[1].y);
    let up = vec3<f32>(0.0, 1.0, 0.0);
    var around = look.zenith.rgb;
    let n = look.ground.w;
    let g = (p.xz - look.ground.xy) / look.ground.z;
    if (all(g > vec2<f32>(0.0)) && all(g < vec2<f32>(n - 1.0))) {
        let i = vec2<u32>(floor(g));
        let f = fract(g);
        let w = u32(n);
        let first = arrayLength(&baked) - w * w + i.y * w + i.x;
        let sum = mix(mix(kept(first), kept(first + 1u), f.x), mix(kept(first + w), kept(first + w + 1u), f.x), f.y);
        let rim = min(min(g.x, g.y), min(n - 1.0 - g.x, n - 1.0 - g.y)) / n;
        around = mix(around, sum.rgb / max(sum.w, 1e-3), smoothstep(0.0, 0.08, rim) * f32(sum.w > 1e-3));
    }
    let open = look.sun_color.rgb * look.sun.y + look.zenith.rgb;
    let shine = 0.12 + 0.6 * pow(1.0 + ray[1].y, 3.0);
    return vec4<f32>(backdrop(at.xy, ray[1]) * (around + sun_at(p, up)) / open, 1.0) * (1.0 - shine);
}
