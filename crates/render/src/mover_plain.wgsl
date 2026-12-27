@vertex
fn vs_mover(v: MoverIn) -> Out {
    var o: Out;
    o.clip = frame.view_proj * vec4<f32>(placed(v), 1.0);
    o.uv = v.uv;
    // The game lights creatures from two fixed directions.
    let n = turned(v);
    let a = max(dot(n, normalize(vec3<f32>(0.2, 1.0, -0.7))), 0.0) + max(dot(n, normalize(vec3<f32>(-0.2, 1.0, 0.7))), 0.0);
    o.color = vec4<f32>(v.tint.rgb * select(min(a * 0.6 + 0.4, 1.0), 1.0, v.tint.a > 1.5), min(v.tint.a, 1.0));
    o.light = v.light;
    o.page = v.facts.x;
    o.slot = slot_of(v.uv, v.facts.x, frame.page);
    return o;
}
