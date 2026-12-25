@group(0) @binding(1) var g_color: texture_2d<f32>;
@group(0) @binding(2) var g_pos: texture_2d<f32>;
@group(0) @binding(3) var g_normal: texture_2d<f32>;
@group(0) @binding(16) var mirror_pages: texture_2d_array<f32>;
@group(0) @binding(17) var mirror_samp: sampler;
@group(0) @binding(12) var<storage, read_write> total: array<vec4<f32>>;

const PI = 3.14159265;
const LAMP = 9.0;
var<private> seed: u32;
var<private> turn: u32;
/// Which sample this is.
var<private> nth: f32;

// Early choices step evenly through their range from sample to sample, which clears noise faster.
fn rnd() -> f32 {
    var steps = array<f32, 8>(0.6180340, 0.7548777, 0.5698403, 0.4142136, 0.7320508, 0.2360680, 0.6457513, 0.3166248);
    let k = turn;
    turn += 1u;
    if (k < 8u) { return fract(f32(pcg(seed + k)) / 4294967296.0 + nth * steps[k]); }
    return f32(pcg(seed + k * 7919u + u32(nth) * 104729u)) / 4294967296.0;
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

/// Light from one nearby lantern, torch or glowing block, chosen by how much it could matter.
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
    return color * sum * (f32(cell.y) / f32(tries)) * bitcast<f32>(cell.z) * LAMP * look.zenith.w;
}

fn scatter(n: vec3<f32>) -> vec3<f32> {
    let a = rnd() * 2.0 * PI;
    let y = rnd() * 2.0 - 1.0;
    let r = sqrt(max(1.0 - y * y, 0.0));
    return normalize(n * 1.001 + vec3<f32>(r * cos(a), y, r * sin(a)));
}

/// Light arriving at a point and leaving a white surface there. `direct` 0 leaves out the first sunlight.
fn gather(pos_in: vec3<f32>, n_in: vec3<f32>, bounces: i32, direct: i32) -> vec3<f32> {
    var pos = pos_in;
    var n = n_in;
    var through = vec3<f32>(1.0);
    var sum = vec3<f32>(0.0);
    for (var i = 0; i <= bounces; i++) {
        sum += through * lamplight(pos, n);
        if (i + direct > 0) { sum += through * sunlight(pos, n); }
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
    let h = glimpse(pos + n * 0.01, d, 1e6, distance(pos, look.eye.xyz), 0.0);
    if (!h.found) { return backdrop(at, d); }
    return h.color * gather(h.pos, h.normal, 0, 1) + h.glow;
}

@compute @workgroup_size(8, 8)
fn light(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<u32>(look.size.xy);
    if (any(id.xy >= size)) { return; }
    seed = pcg(id.x + pcg(id.y * 65537u));
    nth = look.size.z;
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
            out = back * gather(floor_at + up * 0.002, up, 1, 1) / open;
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
            shiny = 0.16 + 0.5 * rim;
            tint = mix(color / max(max(color.r, color.g), max(color.b, 0.05)), vec3<f32>(1.0), 0.3);
            rough = 0.12;
        } else if (kind == 5u) {
            shiny = 0.025 + 0.2 * rim;
            rough = 0.35;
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
            out = color * gather(g.xyz, n, 2, 1);
        }
        if (c.a > 0.0) {
            out += shining(color, c.a);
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

/// Block corners: position as float bits, then the packed direction it faces and whether to spread.
@group(0) @binding(13) var<storage, read> corners: array<vec4<u32>>;

/// Adds a few samples of everything but direct sunlight to each corner. Corners in the same place get
/// the same samples, so faces meet without a seam.
@compute @workgroup_size(64)
fn bake(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + u32(look.dim.w);
    if (i >= arrayLength(&corners)) { return; }
    let c = corners[i];
    let facing = unpack4x8snorm(c.w);
    let n = normalize(facing.xyz);
    seed = pcg(c.x + pcg(c.y + pcg(c.z + pcg(c.w))));
    let at = bitcast<vec3<f32>>(c.xyz) - vec3<f32>(look.base.xyz);
    let side = normalize(cross(n, select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.y) > 0.7)));
    let other = cross(n, side);
    var sum = vec4<f32>(0.0);
    for (var k = 0; k < look.base.w; k++) {
        nth = look.size.z + f32(k);
        turn = 0u;
        // Averaging the area around a corner keeps light smooth from one block to the next.
        let p = at + (side * (rnd() - 0.5) + other * (rnd() - 0.5)) * facing.w;
        let cell = vec3<i32>(floor(p + n * 0.02));
        if (any(cell < vec3<i32>(0)) || any(cell >= look.dim.xyz * 16)) { continue; }
        let id = voxel(cell);
        if (id != 0u && id != 0xffffffffu && materials[id].color.a >= 1.0) { continue; }
        let light = gather(p, n, 2, 0);
        let top = max(max(light.r, light.g), light.b);
        sum += vec4<f32>(light * min(1.0, 14.0 / max(top, 1e-4)), 1.0);
    }
    total[i] += sum;
}
