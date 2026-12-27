// Which way a surface faces, from how its position changes between pixels. Seen edge on there is
// nothing to go by, and dividing by that nothing would spoil every pixel the glow spreads it to.
fn facing_of(a: vec3<f32>, b: vec3<f32>, otherwise: vec3<f32>) -> vec3<f32> {
    let n = cross(a * 4096.0, b * 4096.0);
    let size = length(n);
    if (size > 1e-12 && size < 1e30) { return n / size; }
    return otherwise;
}

// The square of the texture page one sprite may use: its first and last corner, in pixels.
fn slot_of(uv: vec2<f32>, flags: u32, page: f32) -> vec4<f32> {
    let size = exp2(f32((flags >> 9u) & 15u));
    let first = floor(uv * page / size) * size;
    return vec4<f32>(first, first + size);
}

