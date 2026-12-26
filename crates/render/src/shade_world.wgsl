// The build as light sees it. Users define `rnd`, a number from 0 to 1.
/// A block, or one of its flat faces, which are listed after the blocks.
/// Block: average colour and density; glow colour and light level; first face and how many.
/// Face: rectangle it covers; texture position at the block's corner and per block along the first
/// side; the same along the second side, texture page, direction; depth and tint.
struct Material { color: vec4<f32>, light: vec4<f32>, more: vec4<f32>, last: vec4<f32> }
struct Lamp { pos: vec4<f32>, color: vec4<f32> }
@group(0) @binding(4) var sun_depth: texture_depth_2d;
@group(0) @binding(5) var sun_tint: texture_2d<f32>;
@group(0) @binding(6) var<storage, read> grid: array<u32>;
@group(0) @binding(7) var<storage, read> bricks: array<u32>;
@group(0) @binding(8) var<storage, read> materials: array<Material>;
@group(0) @binding(9) var<storage, read> cells: array<vec4<u32>>;
@group(0) @binding(10) var<storage, read> lamp_ids: array<u32>;
@group(0) @binding(11) var<storage, read> lamps: array<Lamp>;

fn linear(c: vec3<f32>) -> vec3<f32> { return pow(c, vec3<f32>(2.2)); }

fn sky(d: vec3<f32>) -> vec3<f32> {
    if (look.size.w > 0.5) { return look.zenith.rgb * select(0.45, 1.0, d.y > 0.0); }
    let t = pow(1.0 - clamp(d.y, 0.0, 1.0), 3.5);
    var c = mix(look.zenith.rgb, look.horizon.rgb, t);
    if (d.y < 0.0) { c *= mix(1.0, 0.4, smoothstep(0.0, 0.5, -d.y)); }
    return c;
}

fn lattice(p: vec2<f32>) -> f32 {
    let i = vec2<i32>(floor(p));
    let f = p - floor(p);
    let u = f * f * (3.0 - 2.0 * f);
    let h = vec4<f32>(vec4<u32>(pcg(u32(i.x) + pcg(u32(i.y))), pcg(u32(i.x + 1) + pcg(u32(i.y))), pcg(u32(i.x) + pcg(u32(i.y + 1))), pcg(u32(i.x + 1) + pcg(u32(i.y + 1))))) / 4294967296.0;
    return mix(mix(h.x, h.y, u.x), mix(h.z, h.w, u.x), u.y);
}

fn billow(p: vec2<f32>) -> f32 {
    return lattice(p) * 0.5 + lattice(p * 2.1 + 7.0) * 0.26 + lattice(p * 4.3 + 3.0) * 0.14 + lattice(p * 8.9) * 0.1;
}

fn clouds(d: vec3<f32>, behind: vec3<f32>) -> vec3<f32> {
    if (d.y < 0.01 || look.style.y <= 0.0) { return behind; }
    let p = d.xz / (d.y + 0.12) * 1.5 + 11.0;
    let thick = smoothstep(0.5, 0.68, billow(p) + (look.style.y - 1.0) * 0.14) * min(look.style.y * 4.0, 1.0);
    // Thinner towards the sun means brighter on that side.
    let toward = smoothstep(0.42, 0.8, billow(p + look.sun.xz * 0.16));
    let lit = look.sun_color.rgb * mix(0.62, 0.2, toward) + look.horizon.rgb * 0.35;
    return mix(behind, lit, thick * smoothstep(0.01, 0.16, d.y) * 0.93);
}

fn backdrop(at: vec2<f32>, d: vec3<f32>) -> vec3<f32> {
    if (look.size.w > 0.5) {
        let c = mix(look.horizon.rgb, look.horizon.rgb * vec3<f32>(0.34, 0.32, 0.36), smoothstep(0.0, 1.0, at.y / look.size.y));
        let edge = at / look.size.xy - 0.5;
        return c * (1.0 - 0.6 * dot(edge, edge));
    }
    let s = max(dot(d, look.sun.xyz), 0.0);
    // Looking down, there is only haze that deepens.
    if (d.y < 0.0) { return look.horizon.rgb * mix(vec3<f32>(1.0), select(vec3<f32>(0.3, 0.42, 0.6), vec3<f32>(0.5, 0.42, 0.5), look.horizon.r > look.horizon.b), smoothstep(0.0, 0.8, -d.y)); }
    return clouds(d, sky(d)) + look.sun_color.rgb * (0.12 * pow(s, 12.0) + 0.5 * pow(s, 400.0));
}

fn voxel(c: vec3<i32>) -> u32 {
    let s = c >> vec3<u32>(4u);
    let b = grid[u32((s.y * look.dim.z + s.z) * look.dim.x + s.x)];
    if (b == 0u) { return 0xffffffffu; }
    let l = c & vec3<i32>(15);
    let i = u32((l.y * 16 + l.z) * 16 + l.x);
    return (bricks[(b - 1u) * 2050u + i / 2u] >> ((i & 1u) * 16u)) & 0xffffu;
}

/// How much empty space surrounds a cell: 16 for its whole section, 4 for its part of it, or 1.
struct Step { id: u32, size: i32 }

fn step_at(c: vec3<i32>) -> Step {
    let s = c >> vec3<u32>(4u);
    let b = grid[u32((s.y * look.dim.z + s.z) * look.dim.x + s.x)];
    if (b == 0u) { return Step(0u, 16); }
    let first = (b - 1u) * 2050u;
    let l = c & vec3<i32>(15);
    let q = l >> vec3<u32>(2u);
    let part = u32(q.y * 16 + q.z * 4 + q.x);
    if (((bricks[first + 2048u + (part >> 5u)] >> (part & 31u)) & 1u) == 0u) { return Step(0u, 4); }
    let i = u32((l.y * 16 + l.z) * 16 + l.x);
    return Step((bricks[first + i / 2u] >> ((i & 1u) * 16u)) & 0xffffu, 1);
}

struct Hit { pos: vec3<f32>, normal: vec3<f32>, id: u32, found: bool }

/// Walks through the blocks. Partial blocks stop a share of the rays. `goal` is never hit.
fn walk(start_at: vec3<f32>, d_in: vec3<f32>, reach: f32, goal: vec3<i32>) -> Hit {
    var h: Hit;
    let d = select(d_in, vec3<f32>(1e-7), abs(d_in) < vec3<f32>(1e-7));
    let inv = 1.0 / d;
    let end = vec3<f32>(look.dim.xyz * 16);
    let a = -start_at * inv;
    let b = (end - start_at) * inv;
    let near3 = min(a, b);
    let near = max(max(near3.x, near3.y), near3.z);
    let far3 = max(a, b);
    let far = min(min(min(far3.x, far3.y), far3.z), reach);
    var t = max(near, 0.0);
    if (t >= far) { return h; }
    var axis = 0u;
    if (near3.y == near) { axis = 1u; } else if (near3.z == near) { axis = 2u; }
    let start = vec3<i32>(floor(start_at));
    for (var i = 0; i < 260; i++) {
        let c = vec3<i32>(floor(start_at + d * (t + 2e-4)));
        if (t >= far || any(c < vec3<i32>(0)) || any(c >= look.dim.xyz * 16) || all(c == goal)) { return h; }
        let at = step_at(c);
        let id = at.id;
        var lo = vec3<f32>(c);
        var size = 1.0;
        if (at.size > 1) {
            lo = vec3<f32>(c & vec3<i32>(-at.size));
            size = f32(at.size);
        } else if (id != 0u && any(c != start)) {
            let density = materials[id].color.a;
            if (density > 0.0 && (density >= 1.0 || rnd() < density)) {
                h.pos = start_at + d * t;
                h.normal = vec3<f32>(0.0);
                h.normal[axis] = -sign(d[axis]);
                h.id = id;
                h.found = true;
                return h;
            }
        }
        let next = (select(lo, lo + size, d > vec3<f32>(0.0)) - start_at) * inv;
        let n = min(min(next.x, next.y), next.z);
        if (n == next.x) { axis = 0u; } else if (n == next.y) { axis = 1u; } else { axis = 2u; }
        t = max(n, t + 1e-4);
    }
    return h;
}

