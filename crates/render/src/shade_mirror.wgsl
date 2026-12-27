// What a reflected ray sees: the real faces and textures of blocks, not just their average colour.
struct Glimpse { pos: vec3<f32>, normal: vec3<f32>, color: vec3<f32>, glow: vec3<f32>, found: bool }

/// Light a lit block's own surface gives off. Only the bright parts of its texture glow.
fn shining(color: vec3<f32>, level: f32) -> vec3<f32> {
    return color * smoothstep(0.12, 0.7, max(max(color.r, color.g), color.b)) * (0.4 + level) * 3.2 * look.horizon.w;
}

fn face_texel(uv: vec2<f32>, flags: u32, level: f32) -> vec4<f32> {
    let page = look.extra.x;
    let slot = slot_of(uv, flags, page);
    let inset = min(vec2<f32>(0.5 * exp2(ceil(level))), (slot.zw - slot.xy) * 0.5);
    let t = select(uv * page, floor(uv * page) + 0.5, level <= 0.0);
    return textureSampleLevel(MIRROR_PAGES, MIRROR_SAMP, clamp(t, slot.xy + inset, slot.zw - inset) / page, flags & 0xffu, level);
}

/// `rough` blurs what is further from the surface. `away` is how far the ray had already come from the eye, for choosing how much detail to read.
fn glimpse(start_at: vec3<f32>, d_in: vec3<f32>, reach: f32, away: f32, rough: f32) -> Glimpse {
    var h: Glimpse;
    let d = select(d_in, vec3<f32>(1e-7), abs(d_in) < vec3<f32>(1e-7));
    let inv = 1.0 / d;
    let end = vec3<f32>(look.dim.xyz * 16);
    let a = min(-start_at * inv, (end - start_at) * inv);
    let b = max(-start_at * inv, (end - start_at) * inv);
    let far = min(min(min(b.x, b.y), b.z), reach);
    var t = max(max(max(a.x, a.y), a.z), 0.0);
    var axis = 0u;
    let start = vec3<i32>(floor(start_at));
    for (var i = 0; i < 260; i++) {
        let c = vec3<i32>(floor(start_at + d * (t + 2e-4)));
        if (t >= far || any(c < vec3<i32>(0)) || any(c >= look.dim.xyz * 16)) { return h; }
        let at = step_at(c);
        let id = at.id;
        var lo = vec3<f32>(c);
        var size = 1.0;
        if (at.size > 1) {
            lo = vec3<f32>(c & vec3<i32>(-at.size));
            size = f32(at.size);
        } else if (id != 0u) {
            let m = materials[id];
            let first = u32(m.more.x);
            let count = u32(m.more.y);
            if (count == 0u) {
                // No flat faces to go by, as with chests and water.
                if (any(c != start) && m.color.a > 0.0 && (m.color.a >= 1.0 || rnd() < m.color.a)) {
                    h.pos = start_at + d * t;
                    h.normal[axis] = -sign(d[axis]);
                    h.color = m.color.rgb;
                    h.glow = m.light.rgb * look.horizon.w;
                    h.found = true;
                    return h;
                }
            }
            var best = 1e9;
            for (var k = 0u; k < count; k++) {
                let f = materials[first + k];
                let code = u32(f.more.w);
                let x = code >> 1u;
                let side = f32(code & 1u) * 2.0 - 1.0;
                if (side * d[x] >= 0.0) { continue; }
                let far_to = (lo[x] + f.last.x - start_at[x]) * inv[x];
                // Of two faces in the same place, the later one lies on top.
                if (far_to < 1e-3 || far_to > best) { continue; }
                let p = start_at + d * far_to - lo;
                let q = vec2<f32>(p[(x + 1u) % 3u], p[(x + 2u) % 3u]);
                if (any(q < f.color.xy - 1e-4) || any(q > f.color.zw + 1e-4)) { continue; }
                let level = clamp(log2(max(max((away + far_to) * 32.0 / look.size.y, rough * (1.0 + far_to) * 16.0), 1e-3)), 0.0, 4.0);
                let texel = face_texel(f.light.xy + f.light.zw * q.x + f.more.xy * q.y, u32(f.more.z), level);
                if (texel.a < 0.5) { continue; }
                best = far_to;
                h.pos = start_at + d * far_to;
                h.normal = vec3<f32>(0.0);
                h.normal[x] = side;
                h.color = linear(texel.rgb * f.last.yzw);
                h.found = true;
            }
            if (h.found) {
                h.glow = vec3<f32>(0.0);
                if (m.light.w > 0.0) { h.glow = shining(h.color, m.light.w); }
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
