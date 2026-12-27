struct Fx {
    view_proj: mat4x4<f32>,
    inverse: mat4x4<f32>,
    model: mat4x4<f32>,
    back: mat4x4<f32>,
    /// Then 1 if the camera is inside the shape.
    eye: vec4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    /// Then how far it has faded in.
    color: vec4<f32>,
    amounts: vec4<f32>,
    /// Scene time, age, seconds left, form.
    time: vec4<f32>,
    /// Width, height, seed, and the length of one of its units in blocks.
    size: vec4<f32>,
}
@group(0) @binding(0) var<uniform> fx: Fx;
@group(0) @binding(1) var picture_before: texture_2d<f32>;
@group(0) @binding(2) var depth_before: texture_depth_2d;
@group(0) @binding(3) var smooth_sampler: sampler;

struct Pixel {
    uv: vec2<f32>,
    place: vec3<f32>,
    world: vec3<f32>,
    normal: vec3<f32>,
    view: vec3<f32>,
    beyond: f32,
    screen: vec2<f32>,
    time: f32,
    age: f32,
    left: f32,
    seed: f32,
    color: vec3<f32>,
    amounts: vec4<f32>,
}

fn glow(rgb: vec3<f32>) -> vec4<f32> { return vec4<f32>(rgb, 0.0); }
fn cover(rgb: vec3<f32>, amount: f32) -> vec4<f32> { return vec4<f32>(rgb * amount, amount); }
fn hash(p: vec3<f32>) -> f32 {
    var q = fract(p * vec3<f32>(0.1031, 0.1030, 0.0973));
    q += dot(q, q.yxz + 33.33);
    return fract((q.x + q.y) * q.z);
}
fn noise(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let e = vec2<f32>(0.0, 1.0);
    let low = mix(mix(hash(i), hash(i + e.yxx), u.x), mix(hash(i + e.xyx), hash(i + e.yyx), u.x), u.y);
    let high = mix(mix(hash(i + e.xxy), hash(i + e.yxy), u.x), mix(hash(i + e.xyy), hash(i + e.yyy), u.x), u.y);
    return mix(low, high, u.z);
}
fn clouds(p: vec3<f32>) -> f32 {
    return noise(p) * 0.533 + noise(p * 2.03 + 7.1) * 0.267 + noise(p * 4.01 + 3.7) * 0.133 + noise(p * 8.05 + 1.3) * 0.067;
}
fn rim(p: Pixel, power: f32) -> f32 { return pow(clamp(1.0 - abs(dot(p.normal, p.view)), 0.0, 1.0), power); }
fn picture(at: vec2<f32>) -> vec3<f32> { return textureSampleLevel(picture_before, smooth_sampler, clamp(at, vec2<f32>(0.001), vec2<f32>(0.999)), 0.0).rgb; }
fn world_at(at: vec2<f32>) -> vec3<f32> {
    let px = vec2<i32>(clamp(at, vec2<f32>(0.0), vec2<f32>(0.99999)) * fx.size.xy);
    // The sky counts as very far away.
    let d = max(textureLoad(depth_before, px, 0), 1e-5);
    let q = fx.inverse * vec4<f32>(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, d, 1.0);
    return q.xyz / q.w;
}

struct Drawn {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) place: vec3<f32>,
    @location(3) uv: vec2<f32>,
}

const ORB = 0u; const BOX = 1u; const CARD = 2u; const GROUND = 3u; const BEAM = 4u; const SCREEN = 5u; const SKIN = 6u; const AROUND = 7u;
const TURN = 6.2831853;

@vertex
fn vs_shape(@builtin(vertex_index) i: u32) -> Drawn {
    var o: Drawn;
    let form = u32(fx.time.w);
    let k = i % 6u;
    let c = vec2<f32>(f32(k == 1u || k == 2u || k == 4u), f32(k == 2u || k == 4u || k == 5u));
    let q = i / 6u;
    if (form == SCREEN) {
        o.uv = c;
        o.clip = vec4<f32>(c.x * 2.0 - 1.0, 1.0 - c.y * 2.0, 0.5, 1.0);
        o.place = vec3<f32>(c * 2.0 - 1.0, 0.0);
        return o;
    }
    var p: vec3<f32>;
    var n: vec3<f32>;
    if (form == ORB || form == AROUND) {
        let at = (vec2<f32>(f32(q % 32u), f32(q / 32u)) + c) / vec2<f32>(32.0, 16.0);
        let a = at * vec2<f32>(TURN, TURN / 2.0);
        n = vec3<f32>(sin(a.y) * cos(a.x), cos(a.y), sin(a.y) * sin(a.x));
        // Flat faces would otherwise cut slightly into the sphere.
        p = n * select(1.0, 1.02, form == AROUND);
        o.uv = at;
    } else if (form == BOX) {
        let s = select(-1.0, 1.0, q % 2u == 0u);
        let e = c * 2.0 - 1.0;
        let axis = q / 2u;
        n = vec3<f32>(f32(axis == 0u), f32(axis == 1u), f32(axis == 2u)) * s;
        p = select(select(vec3<f32>(e, s), vec3<f32>(e.x, s, e.y), axis == 1u), vec3<f32>(s, e.y, e.x), axis == 0u);
        o.uv = vec2<f32>(c.x, 1.0 - c.y);
    } else if (form == BEAM) {
        let at = (vec2<f32>(f32(q), 0.0) + c) / vec2<f32>(24.0, 1.0);
        n = vec3<f32>(cos(at.x * TURN), 0.0, sin(at.x * TURN));
        p = n + vec3<f32>(0.0, at.y * 2.0 - 1.0, 0.0);
        o.uv = at;
    } else if (form == GROUND) {
        p = vec3<f32>(c.x * 2.0 - 1.0, 0.0, c.y * 2.0 - 1.0);
        n = vec3<f32>(0.0, 1.0, 0.0);
        o.uv = c;
    } else {
        p = vec3<f32>(c.x * 2.0 - 1.0, 1.0 - c.y * 2.0, 0.0);
        o.uv = c;
        o.world = fx.model[3].xyz + fx.right.xyz * p.x * length(fx.model[0].xyz) + fx.up.xyz * p.y * length(fx.model[1].xyz);
        o.normal = cross(fx.right.xyz, fx.up.xyz);
        o.place = p;
        o.clip = fx.view_proj * vec4<f32>(o.world, 1.0);
        return o;
    }
    o.place = p;
    o.world = (fx.model * vec4<f32>(p, 1.0)).xyz;
    o.normal = normalize(n * mat3x3<f32>(fx.back[0].xyz, fx.back[1].xyz, fx.back[2].xyz));
    o.clip = fx.view_proj * vec4<f32>(o.world, 1.0);
    return o;
}

@vertex
fn vs_skin(v: MoverIn) -> Drawn {
    var o: Drawn;
    o.normal = turned(v);
    o.world = placed(v) + o.normal * SHELL;
    o.place = (fx.back * vec4<f32>(o.world, 1.0)).xyz;
    o.uv = v.uv;
    o.clip = fx.view_proj * vec4<f32>(o.world, 1.0);
    return o;
}
const SHELL = 0.012;

@fragment
fn fs_effect(v: Drawn) -> @location(0) vec4<f32> {
    let form = u32(fx.time.w);
    let at = v.clip.xy / fx.size.xy;
    let there = world_at(at);
    let across = cross(dpdy(there), dpdx(there));
    var p: Pixel;
    p.screen = at;
    p.uv = v.uv;
    p.time = fx.time.x;
    p.age = fx.time.y;
    p.left = fx.time.z;
    p.seed = fx.size.z;
    p.color = fx.color.rgb;
    p.amounts = fx.amounts;
    let far = distance(there, fx.eye.xyz);
    if (form == SCREEN || form == AROUND) {
        p.world = there;
        p.view = (there - fx.eye.xyz) / max(far, 1e-4);
        p.normal = across / max(length(across), 1e-12);
        if (dot(p.normal, p.view) > 0.0) { p.normal = -p.normal; }
        p.beyond = far;
        p.place = v.place;
    } else {
        p.world = v.world;
        p.view = normalize(v.world - fx.eye.xyz);
        p.normal = normalize(v.normal);
        p.place = v.place;
        p.beyond = far - distance(v.world, fx.eye.xyz);
    }
    if (form == AROUND) {
        p.place = (fx.back * vec4<f32>(there, 1.0)).xyz;
        if (length(p.place) > 1.0) { discard; }
    }
    let inside = fx.eye.w > 0.5;
    if (form == ORB || form == BOX || form == AROUND) {
        // One side only: the near one, or the far one from within.
        let side = dot(normalize(v.normal), normalize(v.world - fx.eye.xyz));
        if ((side > 0.0) != inside) { discard; }
    }
    if (form == SKIN && p.beyond > 0.12) { discard; }
    if (form != SCREEN && form != AROUND && !(inside && (form == ORB || form == BOX)) && p.beyond < 0.0) { discard; }
    let c = effect(p) * fx.color.a;
    return vec4<f32>(max(c.rgb, vec3<f32>(0.0)), clamp(c.a, 0.0, 1.0));
}
