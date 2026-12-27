fn mover(v: MoverIn) -> Out {
    var o: Out;
    o.local = placed(v) - vec3<f32>(look.base.xyz);
    o.origin = vec3<f32>(0.0);
    o.uv = v.uv;
    // Above 1, the last number says that it glows.
    o.color = vec4<f32>(v.tint.rgb, min(v.tint.a, 1.0));
    o.page = v.facts.x;
    o.slot = slot_of(v.uv, v.facts.x, look.extra.x);
    o.material = select(0u, 240u, v.tint.a > 1.5);
    o.mirrored = 0u;
    return o;
}
@vertex
fn vs_mover(v: MoverIn) -> Out {
    var o = mover(v);
    o.clip = look.view_proj * vec4<f32>(o.local, 1.0);
    return o;
}
@vertex
fn vs_mover_sun(v: MoverIn) -> Out {
    var o = mover(v);
    o.clip = look.sun_proj * vec4<f32>(o.local, 1.0);
    return o;
}
