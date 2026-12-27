// Things that move: each corner follows one joint, and many copies are drawn at once.
struct MoverIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    /// Page and flags, then the joint.
    @location(3) facts: vec2<u32>,
    @location(4) first: u32,
    @location(5) light: vec2<f32>,
    @location(6) tint: vec4<f32>,
    /// The part of the texture page its face may use, in pixels: first and last corner.
    @location(7) within: vec4<u32>,
}
/// Rows of each joint's matrix.
@group(1) @binding(0) var<storage, read> joints: array<mat3x4<f32>>;

fn placed(v: MoverIn) -> vec3<f32> { return vec4<f32>(v.pos, 1.0) * joints[v.first + v.facts.y]; }
fn turned(v: MoverIn) -> vec3<f32> { return normalize(vec4<f32>(v.normal, 0.0) * joints[v.first + v.facts.y]); }
