// The game's crisp-pixel sampling: sharp texels with antialiased edges. Smaller copies of the
// page blend wider areas, so samples stay far enough inside the slot to never reach a neighbour.
fn sample_texel(uv: vec2<f32>, flags: u32, slot: vec4<f32>, page: f32) -> vec4<f32> {
    let t = uv * page;
    let du = dpdx(t);
    let dv = dpdy(t);
    let size = max(sqrt(du * du + dv * dv), vec2<f32>(1e-5));
    let center = round(t) - 0.5;
    let q = center + clamp((t - center - 0.5) / size + 0.5, vec2<f32>(0.0), vec2<f32>(1.0));
    let level = clamp(0.5 * log2(max(max(dot(du, du), dot(dv, dv)), 1e-9)), 0.0, 4.0);
    let inset = min(vec2<f32>(0.5 * exp2(ceil(level))), (slot.zw - slot.xy) * 0.5);
    return textureSampleLevel(pages, samp, clamp(q, slot.xy + inset, slot.zw - inset) / page, flags & 0xffu, level);
}
