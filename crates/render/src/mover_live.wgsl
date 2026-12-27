/// Lowest cell and size of the grid of probes, each followed by an unused number, then the number of
/// each cell's probe plus one, or 0.
@group(1) @binding(1) var<storage, read> probe_cells: array<i32>;
/// Light arriving at each probe from +x, -x, +y, -y, +z and -z.
@group(1) @binding(2) var<storage, read> probes: array<vec4<f32>>;

fn soft_light(pos: vec3<f32>, n: vec3<f32>) -> vec4<f32> {
    let lo = vec3<i32>(probe_cells[0], probe_cells[1], probe_cells[2]);
    let dim = vec3<i32>(probe_cells[4], probe_cells[5], probe_cells[6]);
    let p = pos - 0.5;
    let base = vec3<i32>(floor(p));
    let f = fract(p);
    let share = n * n;
    let side = vec3<u32>(select(0u, 1u, n.x < 0.0), select(2u, 3u, n.y < 0.0), select(4u, 5u, n.z < 0.0));
    var sum = vec4<f32>(0.0);
    for (var i = 0; i < 8; i++) {
        let o = vec3<i32>(i & 1, (i >> 1u) & 1, i >> 2u);
        let c = base + o - lo;
        if (any(c < vec3<i32>(0)) || any(c >= dim)) { continue; }
        let id = probe_cells[8 + (c.y * dim.z + c.z) * dim.x + c.x];
        if (id == 0) { continue; }
        let w = mix(1.0 - f, f, vec3<f32>(o));
        let near = w.x * w.y * w.z + 1e-4;
        let first = u32(id - 1) * 6u;
        for (var a = 0u; a < 3u; a++) {
            let b = probes[first + side[a]];
            if (b.w > 0.0) { sum += vec4<f32>(b.rgb / b.w, 1.0) * near * share[a]; }
        }
    }
    return select(vec4<f32>(0.0), vec4<f32>(sum.rgb / max(sum.w, 1e-6), 1.0), sum.w > 1e-6);
}

@vertex
fn vs_mover_live(v: MoverIn) -> Live {
    var o: Live;
    o.local = placed(v) - vec3<f32>(look.base.xyz);
    o.clip = look.view_proj * vec4<f32>(o.local, 1.0);
    o.origin = vec3<f32>(0.0);
    o.uv = v.uv;
    o.color = vec4<f32>(v.tint.rgb, min(v.tint.a, 1.0));
    o.slot = slot_of(v.uv, v.facts.x, look.extra.x);
    o.facts = vec3<u32>(v.facts.x, select(0u, 240u, v.tint.a > 1.5), 0u);
    o.quad = vec2<f32>(0.0);
    let around = soft_light(placed(v), turned(v));
    o.l0 = around;
    o.l1 = around;
    o.l2 = around;
    o.l3 = around;
    return o;
}
