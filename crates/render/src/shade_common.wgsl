struct Look {
    view_proj: mat4x4<f32>,
    inverse: mat4x4<f32>,
    sun_proj: mat4x4<f32>,
    /// w: 1 when every ray is parallel.
    eye: vec4<f32>,
    /// w: height of the studio floor.
    toward: vec4<f32>,
    /// w: size of one shadow pixel in blocks.
    sun: vec4<f32>,
    sun_color: vec4<f32>,
    /// w: strength of light from lamps.
    zenith: vec4<f32>,
    /// w: brightness of the lamps themselves.
    horizon: vec4<f32>,
    /// Width, height, sample number, 1 for the studio.
    size: vec4<f32>,
    /// Sections in the grid.
    dim: vec4<i32>,
    /// First block of the grid.
    base: vec4<i32>,
    /// Atlas page size, reflection blur x and z, haze distance.
    extra: vec4<f32>,
    /// Points of light on the studio floor: first x and z, distance apart, how many along each side.
    ground: vec4<f32>,
    /// Kind of water (0 reflects, 1 plain, 2 smooth), clouds, haze, bloom.
    style: vec4<f32>,
    /// Brightness, strength of colour.
    tone: vec4<f32>,
}
@group(0) @binding(0) var<uniform> look: Look;

fn pcg(v: u32) -> u32 {
    let s = v * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}
