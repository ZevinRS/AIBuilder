@group(0) @binding(1) var pages: texture_2d_array<f32>;
@group(0) @binding(2) var samp: sampler;

struct In {
    @location(0) pos: vec4<u32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) light: vec4<f32>,
    @location(4) origin: vec3<i32>,
}
struct Out {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) local: vec3<f32>,
    @location(3) @interpolate(flat) page: u32,
    @location(4) @interpolate(flat) origin: vec3<f32>,
    @location(5) @interpolate(flat) material: u32,
    @location(6) @interpolate(flat) mirrored: u32,
}

fn vertex(v: In) -> Out {
    var o: Out;
    o.local = vec3<f32>(v.pos.xyz) / 2048.0 - 8.0;
    o.origin = vec3<f32>(v.origin - look.base.xyz);
    o.uv = v.uv;
    // Undo the game's own shading.
    o.color = vec4<f32>(min(v.color.rgb / max(v.light.w, 0.02), vec3<f32>(1.0)), v.color.a);
    o.page = v.pos.w;
    o.material = u32(v.light.z * 255.0 + 0.5);
    o.mirrored = 0u;
    return o;
}

@vertex
fn vs(v: In) -> Out {
    var o = vertex(v);
    o.clip = look.view_proj * vec4<f32>(o.local + o.origin, 1.0);
    return o;
}

// The build upside down below the studio floor, leaning a little differently in every sample so
// reflections blur more the higher up they come from.
@vertex
fn vs_mirror(v: In) -> Out {
    var o = vertex(v);
    var p = o.local + o.origin;
    let up = p.y - look.toward.w;
    p.y = look.toward.w - up;
    p.x += look.extra.y * up;
    p.z += look.extra.z * up;
    o.clip = look.view_proj * vec4<f32>(p, 1.0);
    o.mirrored = 1u;
    return o;
}

@vertex
fn vs_sun(v: In) -> Out {
    var o = vertex(v);
    o.clip = look.sun_proj * vec4<f32>(o.local + o.origin, 1.0);
    return o;
}

fn sample_texel(uv: vec2<f32>, page: u32) -> vec4<f32> {
    let px = 1.0 / look.extra.x;
    let du = dpdx(uv);
    let dv = dpdy(uv);
    let size = max(sqrt(du * du + dv * dv), vec2<f32>(1e-9));
    let t = uv / px;
    let center = round(t) - 0.5;
    let off = clamp((t - center - 0.5) * px / size + 0.5, vec2<f32>(0.0), vec2<f32>(1.0));
    return textureSampleGrad(pages, samp, (center + off) * px, page, du, dv);
}

struct Surface {
    /// Colour as stored in textures, and emitted light.
    @location(0) color: vec4<f32>,
    /// w: 1 for the build, 2 for its reflection.
    @location(1) pos: vec4<f32>,
    /// w: kind of surface, plus its opacity as a fraction.
    @location(2) normal: vec4<f32>,
}

fn surface(v: Out, see_through: bool) -> Surface {
    var c = sample_texel(v.uv, v.page & 0xffu);
    let n = cross(dpdx(v.local), dpdy(v.local));
    if ((v.page & 0x100u) != 0u && c.a < 0.5) { discard; }
    let kind = v.material & 15u;
    var keep = 1.0;
    if (see_through) {
        keep = c.a * v.color.a;
        if (kind == 1u) { keep = 0.6; }
        let at = v.local + v.origin;
        let look_dir = select(normalize(look.eye.xyz - at), -look.toward.xyz, look.eye.w > 0.5);
        let facing = abs(dot(normalize(n), look_dir));
        let fresnel = 0.03 + 0.97 * pow(1.0 - facing, 5.0);
        keep = fresnel + (1.0 - fresnel) * keep;
        // Each sample either hits the surface or passes through, which averages out to blending.
        let seed = pcg(u32(v.clip.x) + pcg(u32(v.clip.y) + pcg(u32(look.size.z) + pcg(bitcast<u32>(v.clip.z)))));
        if (f32(seed) / 4294967296.0 >= keep) { discard; }
    }
    var o: Surface;
    o.color = vec4<f32>(c.rgb * v.color.rgb, f32(v.material >> 4u) / 15.0);
    o.pos = vec4<f32>(v.local + v.origin, 1.0 + f32(v.mirrored));
    o.normal = vec4<f32>(normalize(n), f32(kind) + min(keep, 0.99));
    return o;
}

@fragment
fn fs(v: Out) -> Surface { return surface(v, false); }
@fragment
fn fs_clear(v: Out) -> Surface { return surface(v, true); }

@fragment
fn fs_sun(v: Out) -> @location(0) vec4<f32> {
    let c = sample_texel(v.uv, v.page & 0xffu);
    if ((v.page & 0x100u) != 0u && c.a < 0.5) { discard; }
    return vec4<f32>(1.0);
}
// Light passing through coloured glass and water takes on their colour.
@fragment
fn fs_tint(v: Out) -> @location(0) vec4<f32> {
    let c = sample_texel(v.uv, v.page & 0xffu);
    let color = c.rgb * v.color.rgb;
    let strength = select(min(c.a * 1.4, 1.0), 0.35, (v.material & 15u) == 1u);
    return vec4<f32>(mix(vec3<f32>(1.0), color, strength), 1.0);
}
