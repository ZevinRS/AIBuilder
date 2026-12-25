// The square of the texture page one sprite may use: corner, then size, in pixels.
fn slot_of(uv: vec2<f32>, flags: u32, page: f32) -> vec3<f32> {
    let size = exp2(f32((flags >> 9u) & 15u));
    return vec3<f32>(floor(uv * page / size) * size, size);
}

