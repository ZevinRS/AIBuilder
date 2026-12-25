struct Material { color: vec4<f32>, light: vec4<f32> }
struct Lamp { pos: vec4<f32>, color: vec4<f32> }
@group(0) @binding(1) var g_color: texture_2d<f32>;
@group(0) @binding(2) var g_pos: texture_2d<f32>;
@group(0) @binding(3) var g_normal: texture_2d<f32>;
@group(0) @binding(4) var sun_depth: texture_depth_2d;
@group(0) @binding(5) var sun_tint: texture_2d<f32>;
@group(0) @binding(6) var<storage, read> grid: array<u32>;
@group(0) @binding(7) var<storage, read> bricks: array<u32>;
@group(0) @binding(8) var<storage, read> materials: array<Material>;
@group(0) @binding(9) var<storage, read> cells: array<vec4<u32>>;
@group(0) @binding(10) var<storage, read> lamp_ids: array<u32>;
@group(0) @binding(11) var<storage, read> lamps: array<Lamp>;
@group(0) @binding(12) var<storage, read_write> total: array<vec4<f32>>;

const PI = 3.14159265;
const LAMP = 9.0;
var<private> seed: u32;
var<private> turn: u32;

// Early choices step evenly through their range start_at sample to sample, which clears noise faster.
fn rnd() -> f32 {
    var steps = array<f32, 8>(0.6180340, 0.7548777, 0.5698403, 0.4142136, 0.7320508, 0.2360680, 0.6457513, 0.3166248);
    let k = turn;
    turn += 1u;
    if (k < 8u) { return fract(f32(pcg(seed + k)) / 4294967296.0 + look.size.z * steps[k]); }
    return f32(pcg(seed + k * 7919u + u32(look.size.z) * 104729u)) / 4294967296.0;
}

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
    if (d.y < 0.01) { return behind; }
    let p = d.xz / (d.y + 0.12) * 1.5 + 11.0;
    let thick = smoothstep(0.5, 0.68, billow(p));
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
    return (bricks[(b - 1u) * 2048u + i / 2u] >> ((i & 1u) * 16u)) & 0xffffu;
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
        let id = voxel(c);
        var lo = vec3<f32>(c);
        var size = 1.0;
        if (id == 0xffffffffu) {
            lo = vec3<f32>((c >> vec3<u32>(4u)) * 16);
            size = 16.0;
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

fn sunlight(pos: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let slope = dot(n, look.sun.xyz);
    if (slope <= 0.0 || look.sun_color.w <= 0.0) { return vec3<f32>(0.0); }
    let p = look.sun_proj * vec4<f32>(pos + n * (0.02 + look.sun.w * 1.5), 1.0);
    let size = vec2<f32>(textureDimensions(sun_depth));
    let at = (p.xy * vec2<f32>(0.5, -0.5) + 0.5) * size;
    if (any(at < vec2<f32>(0.0)) || any(at >= size)) { return look.sun_color.rgb * slope; }
    if (textureLoad(sun_depth, vec2<i32>(at), 0) < p.z - 1e-5) { return vec3<f32>(0.0); }
    return look.sun_color.rgb * slope * linear(textureLoad(sun_tint, vec2<i32>(at), 0).rgb);
}

/// Light start_at one nearby lantern, torch or glowing block, chosen by how much it could matter.
fn lamplight(pos: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let s = vec3<i32>(floor(pos / 16.0));
    if (any(s < vec3<i32>(0)) || any(s >= look.dim.xyz)) { return vec3<f32>(0.0); }
    let cell = cells[u32((s.y * look.dim.z + s.z) * look.dim.x + s.x)];
    if (cell.y == 0u) { return vec3<f32>(0.0); }
    var sum = 0.0;
    var best = vec3<f32>(0.0);
    var color = vec3<f32>(0.0);
    var chosen = 0.0;
    let tries = min(cell.y, 6u);
    let first = u32(rnd() * f32(cell.y));
    let own = vec3<i32>(floor(pos - n * 0.02));
    for (var i = 0u; i < tries; i++) {
        var k = (first + i) % cell.y;
        if (cell.y > 6u && i > 0u) { k = min(u32(rnd() * f32(cell.y)), cell.y - 1u); }
        let l = lamps[lamp_ids[cell.x + k]];
        if (all(vec3<i32>(l.pos.xyz) == own)) { continue; }
        let to = l.pos.xyz + 0.5 - pos;
        let d2 = dot(to, to);
        let edge = max(1.0 - d2 * d2 / 65536.0, 0.0);
        let w = max(dot(n, to / sqrt(d2)), 0.0) * edge * edge / (d2 + 0.3) * dot(l.color.rgb, vec3<f32>(0.3, 0.5, 0.2));
        if (w <= 0.0) { continue; }
        sum += w;
        if (rnd() * sum <= w) {
            best = l.pos.xyz;
            color = l.color.rgb / dot(l.color.rgb, vec3<f32>(0.3, 0.5, 0.2));
            chosen = w;
        }
    }
    if (chosen <= 0.0) { return vec3<f32>(0.0); }
    let aim = best + 0.25 + 0.5 * vec3<f32>(rnd(), rnd(), rnd()) - pos;
    let far = length(aim);
    if (walk(pos + n * 0.01, aim / far, far, vec3<i32>(best)).found) { return vec3<f32>(0.0); }
    return color * sum * (f32(cell.y) / f32(tries)) * bitcast<f32>(cell.z) * LAMP;
}

fn scatter(n: vec3<f32>) -> vec3<f32> {
    let a = rnd() * 2.0 * PI;
    let y = rnd() * 2.0 - 1.0;
    let r = sqrt(max(1.0 - y * y, 0.0));
    return normalize(n * 1.001 + vec3<f32>(r * cos(a), y, r * sin(a)));
}

/// Light arriving at a point and leaving a white surface there.
fn gather(pos_in: vec3<f32>, n_in: vec3<f32>, bounces: i32) -> vec3<f32> {
    var pos = pos_in;
    var n = n_in;
    var through = vec3<f32>(1.0);
    var sum = vec3<f32>(0.0);
    for (var i = 0; i <= bounces; i++) {
        sum += through * (sunlight(pos, n) + lamplight(pos, n));
        let d = scatter(n);
        let h = walk(pos + n * 0.01, d, 1e6, vec3<i32>(-1));
        if (!h.found) {
            sum += through * sky(d);
            break;
        }
        through *= min(materials[h.id].color.rgb * 1.1, vec3<f32>(0.9));
        pos = h.pos;
        n = h.normal;
        // What lies beyond the last bounce, roughly.
        if (i == bounces) { sum += through * sky(vec3<f32>(0.0, 1.0, 0.0)) * 0.12; }
    }
    return sum;
}

fn reflection(pos: vec3<f32>, n: vec3<f32>, d: vec3<f32>, at: vec2<f32>) -> vec3<f32> {
    let h = walk(pos + n * 0.01, d, 1e6, vec3<i32>(-1));
    if (!h.found) { return backdrop(at, d); }
    let m = materials[h.id];
    return m.color.rgb * gather(h.pos, h.normal, 0) + m.light.rgb * 3.0;
}

@compute @workgroup_size(8, 8)
fn light(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<u32>(look.size.xy);
    if (any(id.xy >= size)) { return; }
    seed = pcg(id.x + pcg(id.y * 65537u));
    turn = 0u;
    let at = vec2<f32>(id.xy) + 0.5;
    let ndc = vec2<f32>(at.x / look.size.x * 2.0 - 1.0, 1.0 - at.y / look.size.y * 2.0);
    let p0 = look.inverse * vec4<f32>(ndc, 1.0, 1.0);
    let p1 = look.inverse * vec4<f32>(ndc, 0.01, 1.0);
    let start_at = p0.xyz / p0.w;
    let ray = normalize(p1.xyz / p1.w - start_at);

    let g = textureLoad(g_pos, id.xy, 0);
    let back = backdrop(at, ray);
    var out = back;
    var weight = 0.0;
    var view = ray;
    var seen = g.w == 1.0;
    var fade = 1.0;
    let studio = look.size.w > 0.5;
    if (studio && !seen && ray.y < -1e-4 && start_at.y > look.toward.w) {
        // The studio floor is the backdrop itself, darkened by shadows and lit by lamps.
        let floor_at = start_at + ray * ((look.toward.w - start_at.y) / ray.y);
        let shine = 0.12 + 0.6 * pow(1.0 + ray.y, 3.0);
        if (rnd() < shine) {
            seen = g.w == 2.0;
            view.y = -view.y;
        } else {
            let up = vec3<f32>(0.0, 1.0, 0.0);
            let open = look.sun_color.rgb * look.sun.y + look.zenith.rgb;
            out = back * gather(floor_at + up * 0.002, up, 1) / open;
        }
    }
    if (seen) {
        weight = 1.0;
        let c = textureLoad(g_color, id.xy, 0);
        let e = textureLoad(g_normal, id.xy, 0);
        let color = linear(c.rgb);
        let kind = u32(e.w);
        var n = e.xyz;
        let big = max(max(abs(n.x), abs(n.y)), abs(n.z));
        if (big > 0.995) { n = round(n); }
        if (dot(n, view) > 0.0) { n = -n; }
        n = normalize(n);
        if (kind == 4u) { n = vec3<f32>(0.0, 1.0, 0.0); }
        let facing = clamp(-dot(n, view), 0.0, 1.0);
        let rim = pow(1.0 - facing, 5.0);
        var shiny = 0.0;
        var tint = vec3<f32>(1.0);
        var rough = 0.0;
        if (kind == 1u || kind == 2u) {
            shiny = (0.03 + 0.97 * rim) / max(fract(e.w), 0.05);
        } else if (kind == 3u) {
            shiny = 0.22 + 0.5 * rim;
            tint = mix(color / max(max(color.r, color.g), max(color.b, 0.05)), vec3<f32>(1.0), 0.3);
            rough = 0.12;
        }
        if (rnd() < shiny) {
            var m = n;
            if (kind == 1u && n.y > 0.5) {
                let w = g.xz + vec2<f32>(look.base.xz & vec2<i32>(1023));
                m = normalize(vec3<f32>(0.03 * sin(w.x * 2.1 + w.y * 1.3) + 0.02 * sin(w.x * 5.3 - w.y * 3.7), 1.0, 0.03 * sin(w.y * 2.7 - w.x * 0.9) + 0.02 * sin(w.y * 6.1 + w.x * 2.9)));
            }
            var d = reflect(view, m);
            if (rough > 0.0) { d = normalize(d + rough * scatter(n)); }
            if (dot(d, n) < 0.02) { d = normalize(d + n * (0.02 - dot(d, n))); }
            out = tint * reflection(g.xyz, n, d, at);
        } else {
            out = color * gather(g.xyz, n, 2);
        }
        if (c.a > 0.0) {
            let top = max(max(color.r, color.g), color.b);
            out += color * smoothstep(0.12, 0.7, top) * (0.4 + c.a) * 3.2;
        }
        if (!studio) {
            let away = max(distance(g.xyz, look.eye.xyz) - look.extra.w, 0.0) / look.extra.w;
            fade = select(exp(-away * 0.35), 1.0, look.eye.w > 0.5);
            out = mix(sky(vec3<f32>(view.x, 0.02, view.z)), out, fade);
        }
    }
    // One stray bright sample must not leave a speck.
    let top = max(max(out.r, out.g), out.b);
    out *= min(1.0, 14.0 / max(top, 1e-4));
    let i = id.y * size.x + id.x;
    total[i] += vec4<f32>(out, weight);
}
