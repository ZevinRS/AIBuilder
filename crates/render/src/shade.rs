//! Shader mode: traces sun, sky, lamps and bounced light, averaging many slightly different samples.
use crate::camera::{Camera, Projection};
use crate::gpu::{COLOR, DEPTH, Renderer, Target};
use crate::mesh::Vertex;
use crate::voxels::Voxels;
use aib_assets::atlas::PAGE;
use aib_core::IVec3;
use anyhow::{Context, Result};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use image::RgbaImage;
use wgpu::util::DeviceExt;

pub(crate) const SHADOW: u32 = 4096;
const POSITION: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
pub(crate) const HALF: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
pub(crate) const BLOOM_LEVELS: u32 = 5;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    /// A plain backdrop with a glossy floor, instead of open sky.
    pub studio: bool,
    /// Direction the sun shines from: degrees round from the south towards the east, then degrees
    /// above the horizon. Below 0 is night.
    pub sun: [f32; 2],
    /// How brightly lamps themselves shine, and how much they light what is around them. 1 is normal.
    pub glow: f32,
    pub lamps: f32,
    /// How the window draws water. Traced pictures always reflect.
    pub water: Water,
    /// These are all 1 normally: clouds, haze in the distance, the soft halo around bright things,
    /// brightness and strength of colour.
    pub clouds: f32,
    pub haze: f32,
    pub bloom: f32,
    pub brightness: f32,
    pub color: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Water {
    Reflections,
    Plain,
    /// Pale shallows, deep blue further out and broad soft waves, without the block pattern.
    Smooth,
}

impl Look {
    pub fn new(studio: bool, sun: [f32; 2]) -> Look {
        Look { studio, sun, glow: 1.0, lamps: 1.0, water: Water::Reflections, clouds: 1.0, haze: 1.0, bloom: 1.0, brightness: 1.0, color: 1.0 }
    }

    fn light_height(&self) -> f32 {
        if self.sun[1] < 0.0 { (-self.sun[1]).max(20.0) } else { self.sun[1].max(2.0) }
    }

    /// Towards the sun, or the moon at night.
    pub fn light_from(&self) -> Vec3 {
        Camera::back(self.sun[0], self.light_height())
    }

    /// The parts that change how light spreads, which is slow to work out again.
    pub(crate) fn lighting(&self) -> Look {
        Look { lamps: self.lamps, ..Look::new(self.studio, self.sun) }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Uniform {
    pub(crate) view_proj: [[f32; 4]; 4],
    pub(crate) inverse: [[f32; 4]; 4],
    pub(crate) sun_proj: [[f32; 4]; 4],
    pub(crate) eye: [f32; 4],
    pub(crate) toward: [f32; 4],
    pub(crate) sun: [f32; 4],
    pub(crate) sun_color: [f32; 4],
    pub(crate) zenith: [f32; 4],
    pub(crate) horizon: [f32; 4],
    pub(crate) size: [f32; 4],
    pub(crate) dim: [i32; 4],
    pub(crate) base: [i32; 4],
    pub(crate) extra: [f32; 4],
    pub(crate) ground: [f32; 4],
    pub(crate) style: [f32; 4],
    pub(crate) tone: [f32; 4],
}

impl Uniform {
    fn set_style(&mut self, look: &Look) {
        self.style = [look.water as u8 as f32, look.clouds, look.haze, look.bloom];
        self.tone = [look.brightness, look.color, 0.0, 0.0];
    }
}

pub(crate) struct Scene {
    pub(crate) lo: IVec3,
    pub(crate) dim: IVec3,
    pub(crate) bounds: (IVec3, IVec3),
    pub(crate) buffers: Vec<wgpu::Buffer>,
}

pub struct Shader {
    uniform: wgpu::Buffer,
    solid: wgpu::RenderPipeline,
    clear: wgpu::RenderPipeline,
    mirror_solid: wgpu::RenderPipeline,
    mirror_clear: wgpu::RenderPipeline,
    pub(crate) sun: wgpu::RenderPipeline,
    pub(crate) tint: wgpu::RenderPipeline,
    light: wgpu::ComputePipeline,
    mover: wgpu::RenderPipeline,
    pub(crate) mover_sun: wgpu::RenderPipeline,
    finish: Finish,
    shadow: [wgpu::TextureView; 2],
    pub(crate) scene: Option<Scene>,
    pub(crate) live: Option<crate::live::Live>,
}

/// Finishing passes read either the running total of samples or a drawn picture.
pub(crate) const FROM_TOTAL: &str = "@group(0) @binding(1) var<storage, read> total: array<vec4<f32>>;\nfn pixel(q: vec2<i32>) -> vec4<f32> { return total[u32(q.y * i32(look.size.x) + q.x)] / max(look.size.z, 1.0); }";

pub(crate) fn module(d: &wgpu::Device, parts: &[&str]) -> wgpu::ShaderModule {
    let code = [&[include_str!("shade_common.wgsl")], parts].concat().join("\n");
    d.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(code.into()) })
}

pub(crate) fn light_module(d: &wgpu::Device) -> wgpu::ShaderModule {
    let mirror = include_str!("shade_mirror.wgsl").replace("MIRROR_PAGES", "mirror_pages").replace("MIRROR_SAMP", "mirror_samp");
    module(d, &[include_str!("shade_world.wgsl"), include_str!("slot.wgsl"), &mirror, include_str!("shade_light.wgsl")])
}

/// A picture being built up sample by sample.
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub samples: u32,
    surfaces: [wgpu::TextureView; 3],
    depth: wgpu::TextureView,
    total: wgpu::Buffer,
    bloom: wgpu::Texture,
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn step(lo: f32, hi: f32, v: f32) -> f32 {
    let t = ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn wide(c: [f32; 3]) -> [f32; 4] {
    [c[0], c[1], c[2], 1.0]
}

/// Evenly spread points in 0..1, one per sample.
fn spread(i: u32, a: f64) -> f32 {
    ((i as f64 + 0.5) * a).fract() as f32
}

/// The last steps of a picture: brightness, glow and film colours.
pub(crate) struct Finish {
    bright: wgpu::RenderPipeline,
    down: wgpu::RenderPipeline,
    up: wgpu::RenderPipeline,
    finish: wgpu::RenderPipeline,
    measure: wgpu::RenderPipeline,
    smooth: wgpu::Sampler,
    /// Shrinks the picture's brightness down to one pixel.
    meter: Vec<wgpu::TextureView>,
}

impl Finish {
    /// `source` is code that declares binding 1 and `pixel`, which reads one unfinished pixel.
    pub(crate) fn new(d: &wgpu::Device, source: &str) -> Finish {
        let post = module(d, &[source, include_str!("shade_post.wgsl")]);
        let screen = |vs, fs, format, blend| {
            d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: None,
                vertex: wgpu::VertexState { module: &post, entry_point: Some(vs), compilation_options: Default::default(), buffers: &[] },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState { module: &post, entry_point: Some(fs), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })] }),
                multiview_mask: None,
                cache: None,
            })
        };
        let add = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
        Finish {
            bright: screen("vs", "fs_bright", HALF, None),
            down: screen("vs", "fs_down", HALF, None),
            up: screen("vs", "fs_up", HALF, Some(wgpu::BlendState { color: add, alpha: add })),
            finish: screen("vs_final", "fs_final", COLOR, None),
            measure: screen("vs", "fs_meter", HALF, None),
            meter: {
                let t = texture(d, 256, 256, 9, HALF, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING);
                (0..9).map(|i| t.create_view(&wgpu::TextureViewDescriptor { base_mip_level: i, mip_level_count: Some(1), ..Default::default() })).collect()
            },
            smooth: d.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() }),
        }
    }

    pub(crate) fn run(&self, d: &wgpu::Device, enc: &mut wgpu::CommandEncoder, uniform: &wgpu::Buffer, source: wgpu::BindingResource, bloom: &wgpu::Texture, target: &wgpu::Texture) {
        let level = |i| bloom.create_view(&wgpu::TextureViewDescriptor { base_mip_level: i, mip_level_count: Some(1), ..Default::default() });
        let levels: Vec<_> = (0..BLOOM_LEVELS).map(level).collect();
        let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
        let (uniform, source) = (entry(0, uniform.as_entire_binding()), entry(1, source));
        let smooth = entry(3, wgpu::BindingResource::Sampler(&self.smooth));
        let image = |v| entry(2, wgpu::BindingResource::TextureView(v));
        let mut screen = |pipeline: &wgpu::RenderPipeline, to: &wgpu::TextureView, entries: &[wgpu::BindGroupEntry]| {
            let add = std::ptr::eq(pipeline, &self.up);
            let bind = d.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &pipeline.get_bind_group_layout(0), entries });
            let mut color = attach(to, 0.0);
            if let (true, Some(c)) = (add, &mut color) {
                c.ops.load = wgpu::LoadOp::Load;
            }
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor { color_attachments: &[color], ..Default::default() });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.draw(0..3, 0..1);
        };
        screen(&self.bright, &levels[0], &[uniform.clone(), source.clone()]);
        for i in 1..levels.len() {
            screen(&self.down, &levels[i], &[image(&levels[i - 1]), smooth.clone()]);
        }
        for i in (1..levels.len()).rev() {
            screen(&self.up, &levels[i - 1], &[image(&levels[i]), smooth.clone()]);
        }
        screen(&self.measure, &self.meter[0], &[uniform.clone(), source.clone()]);
        for i in 1..self.meter.len() {
            screen(&self.down, &self.meter[i], &[image(&self.meter[i - 1]), smooth.clone()]);
        }
        let meter = entry(4, wgpu::BindingResource::TextureView(&self.meter[8]));
        screen(&self.finish, &target.create_view(&Default::default()), &[uniform, source, image(&levels[0]), smooth, meter]);
    }
}

impl Shader {
    fn new(r: &Renderer) -> Shader {
        let d = &r.device;
        let scene = module(d, &[include_str!("slot.wgsl"), include_str!("texel.wgsl"), include_str!("shade_scene.wgsl"), include_str!("mover.wgsl"), include_str!("mover_scene.wgsl")]);
        let light = light_module(d);
        let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&r.layout)], immediate_size: 0 });
        let plain = |format| Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL });
        let surfaces = [plain(COLOR), plain(POSITION), plain(HALF)];
        let multiply = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Dst, dst_factor: wgpu::BlendFactor::Zero, operation: wgpu::BlendOperation::Add };
        let untouched = [Some(wgpu::ColorTargetState { format: COLOR, blend: None, write_mask: wgpu::ColorWrites::empty() })];
        let tinted = [Some(wgpu::ColorTargetState { format: COLOR, blend: Some(wgpu::BlendState { color: multiply, alpha: multiply }), write_mask: wgpu::ColorWrites::ALL })];
        let both = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&r.layout), Some(&r.movers.layout)], immediate_size: 0 });
        let sections = [
            Some(wgpu::VertexBufferLayout { array_stride: size_of::<Vertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &wgpu::vertex_attr_array![0 => Uint16x4, 1 => Unorm16x2, 2 => Unorm8x4, 3 => Unorm8x4] }),
            Some(wgpu::VertexBufferLayout { array_stride: 12, step_mode: wgpu::VertexStepMode::Instance, attributes: &wgpu::vertex_attr_array![4 => Sint32x3] }),
        ];
        let make = |vs, fs, cull, compare, write, targets: &[Option<wgpu::ColorTargetState>], moving: bool| {
            d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: Some(if moving { &both } else { &layout }),
                vertex: wgpu::VertexState {
                    module: &scene,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: if moving { &crate::movers::BUFFERS } else { &sections },
                },
                primitive: wgpu::PrimitiveState { cull_mode: cull, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState { format: DEPTH, depth_write_enabled: Some(write), depth_compare: Some(compare), stencil: Default::default(), bias: Default::default() }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState { module: &scene, entry_point: Some(fs), compilation_options: Default::default(), targets }),
                multiview_mask: None,
                cache: None,
            })
        };
        let draw = |vs, fs, cull, compare, write, targets: &[Option<wgpu::ColorTargetState>]| make(vs, fs, cull, compare, write, targets, false);
        use wgpu::{CompareFunction::{GreaterEqual, LessEqual}, Face};
        let used = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        Shader {
            uniform: d.create_buffer(&wgpu::BufferDescriptor { label: None, size: size_of::<Uniform>() as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }),
            solid: draw("vs", "fs", Some(Face::Back), GreaterEqual, true, &surfaces),
            clear: draw("vs", "fs_clear", Some(Face::Back), GreaterEqual, true, &surfaces),
            mirror_solid: draw("vs_mirror", "fs", Some(Face::Front), GreaterEqual, true, &surfaces),
            mirror_clear: draw("vs_mirror", "fs_clear", Some(Face::Front), GreaterEqual, true, &surfaces),
            mover: make("vs_mover", "fs", None, GreaterEqual, true, &surfaces, true),
            mover_sun: make("vs_mover_sun", "fs_sun", None, LessEqual, true, &untouched, true),
            sun: draw("vs_sun", "fs_sun", None, LessEqual, true, &untouched),
            tint: draw("vs_sun", "fs_tint", None, LessEqual, false, &tinted),
            light: d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: None, layout: None, module: &light, entry_point: Some("light"), compilation_options: Default::default(), cache: None }),
            finish: Finish::new(d, FROM_TOTAL),
            shadow: [DEPTH, COLOR].map(|f| texture(d, SHADOW, SHADOW, 1, f, used).create_view(&Default::default())),
            scene: None,
            live: None,
        }
    }
}

pub(crate) fn texture(d: &wgpu::Device, width: u32, height: u32, mips: u32, format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> wgpu::Texture {
    d.create_texture(&wgpu::TextureDescriptor { label: None, size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 }, mip_level_count: mips, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage, view_formats: &[] })
}

pub(crate) fn attach(view: &wgpu::TextureView, clear: f64) -> Option<wgpu::RenderPassColorAttachment<'_>> {
    Some(wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r: clear, g: clear, b: clear, a: clear }), store: wgpu::StoreOp::Store } })
}

pub(crate) fn deep(view: &wgpu::TextureView, clear: f32) -> Option<wgpu::RenderPassDepthStencilAttachment<'_>> {
    Some(wgpu::RenderPassDepthStencilAttachment { view, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(clear), store: wgpu::StoreOp::Store }), stencil_ops: None })
}

impl Renderer {
    /// Uploads what shader mode needs beyond the meshes.
    pub fn set_voxels(&mut self, v: &Voxels) {
        let buffer = |bytes: &[u8]| {
            // Empty lists still need something to bind.
            let bytes = if bytes.is_empty() { &[0u8; 64][..] } else { bytes };
            self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytes, usage: wgpu::BufferUsages::STORAGE })
        };
        use bytemuck::cast_slice;
        let buffers = vec![buffer(cast_slice(&v.grid)), buffer(cast_slice(&v.bricks)), buffer(cast_slice(&v.materials)), buffer(cast_slice(&v.cells)), buffer(cast_slice(&v.light_ids)), buffer(cast_slice(&v.lights))];
        let mut s = self.shader.take().unwrap_or_else(|| Shader::new(self));
        s.live = s.live.take().map(crate::live::Live::forget);
        s.scene = Some(Scene { lo: v.lo, dim: v.dim, bounds: v.bounds, buffers });
        self.shader = Some(s);
    }

    pub fn canvas(&self, width: u32, height: u32) -> Canvas {
        let used = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let make = |f| texture(&self.device, width, height, 1, f, used).create_view(&Default::default());
        Canvas {
            width,
            height,
            samples: 0,
            surfaces: [COLOR, POSITION, HALF].map(make),
            depth: make(DEPTH),
            total: self.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: width as u64 * height as u64 * 16, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }),
            bloom: texture(&self.device, (width / 2).max(32), (height / 2).max(32), BLOOM_LEVELS, HALF, used),
        }
    }

    /// `i` picks a slightly different sample; `None` is the plain middle.
    pub(crate) fn uniform(&self, scene: &Scene, camera: &Camera, look: &Look, width: u32, height: u32, sample: Option<u32>) -> Uniform {
        let i = sample.unwrap_or(0);
        let wobble = sample.is_some() as u8 as f32;
        let base = scene.lo * 16;
        let (eye, target) = (camera.eye - base.as_vec3(), camera.target - base.as_vec3());
        let aspect = width as f32 / height as f32;
        // Shifting each sample by part of a pixel smooths edges.
        let nudge = Vec3::new((spread(i, 0.7548776662466927) * 2.0 - 1.0) / width as f32, (spread(i, 0.5698402909980532) * 2.0 - 1.0) / height as f32, 0.0);
        let view_proj = Mat4::from_translation(nudge * wobble) * Camera { eye, target, ..*camera }.matrix(aspect);

        let night = look.sun[1] < 0.0;
        let up = look.light_height();
        let middle = look.light_from();
        // A sun with some width gives shadows soft edges.
        let (a, r) = (spread(i, 0.6180339887498949) * std::f32::consts::TAU, spread(i, 0.4142135623730951).sqrt() * if look.studio { 0.09 } else { 0.022 } * wobble);
        let (x, y) = middle.any_orthonormal_pair();
        let sun = (middle + x * a.cos() * r + y * a.sin() * r).normalize();
        let (lo, hi) = ((scene.bounds.0 - base).as_vec3() - 0.5, (scene.bounds.1 - base).as_vec3() + 1.5);
        let center = (lo + hi) / 2.0;
        let radius = (hi - lo).length() / 2.0 + 1.0;
        let (sx, sy) = sun.any_orthonormal_pair();
        let reach = |v: Vec3| (hi - lo).dot(v.abs()) / 2.0;
        let (wx, wy) = (reach(sx), reach(sy));
        let texel = 2.0 * wx.max(wy) / SHADOW as f32;
        let sub = [spread(i, 0.7320508075688772) - 0.5, spread(i, 0.23606797749978969) - 0.5].map(|v| v * wobble);
        let sun_proj = Mat4::from_translation(Vec3::new(sub[0] * 2.0 / SHADOW as f32, sub[1] * 2.0 / SHADOW as f32, 0.0))
            * glam::camera::rh::proj::directx::orthographic(-wx, wx, -wy, wy, 0.0, radius * 2.0)
            * glam::camera::rh::view::look_to_mat4(center + sun * radius, -sun, sy);

        let (sun_color, zenith, horizon);
        if look.studio {
            (sun_color, zenith, horizon) = ([3.0, 2.35, 1.7], [0.62, 0.62, 0.74], [0.4, 0.29, 0.22]);
        } else if night {
            (sun_color, zenith, horizon) = ([0.14, 0.2, 0.36], [0.008, 0.014, 0.04], [0.016, 0.026, 0.065]);
        } else {
            let day = step(0.03, 0.55, up.to_radians().sin());
            sun_color = mix([3.4, 1.35, 0.45], [3.5, 2.95, 2.25], day);
            zenith = mix([0.16, 0.2, 0.46], [0.15, 0.33, 0.85], day);
            horizon = mix([0.62, 0.3, 0.12], [0.42, 0.62, 0.95], day);
        }
        let (a, r) = (spread(i, 0.6457513110645906) * std::f32::consts::TAU, spread(i, 0.3166247903553998).sqrt() * 0.05 * wobble);
        let toward = (target - eye).normalize_or(Vec3::NEG_Z);
        let ortho = matches!(camera.projection, Projection::Orthographic { .. });
        let mut u = Uniform {
            view_proj: view_proj.to_cols_array_2d(),
            inverse: view_proj.inverse().to_cols_array_2d(),
            sun_proj: sun_proj.to_cols_array_2d(),
            eye: eye.extend(ortho as u8 as f32).to_array(),
            toward: toward.extend((scene.bounds.0.y - base.y) as f32).to_array(),
            sun: sun.extend(texel).to_array(),
            sun_color: wide(sun_color),
            zenith: Vec3::from(zenith).extend(look.lamps).to_array(),
            horizon: Vec3::from(horizon).extend(look.glow).to_array(),
            size: [width as f32, height as f32, i as f32, look.studio as u8 as f32],
            dim: scene.dim.extend(0).to_array(),
            base: base.extend(0).to_array(),
            extra: [PAGE as f32, a.cos() * r, a.sin() * r, eye.distance(center).max(radius * 1.5)],
            ground: [0.0; 4],
            style: [0.0; 4],
            tone: [0.0; 4],
        };
        u.set_style(look);
        u
    }

    /// Adds samples to a canvas. Start a new canvas, or call [`Canvas::reset`], when anything changes.
    pub fn trace(&self, canvas: &mut Canvas, camera: &Camera, look: &Look, samples: u32) -> Result<()> {
        let s = self.shader.as_ref().context("shader mode has no scene")?;
        let scene = s.scene.as_ref().context("shader mode has no scene")?;
        let d = &self.device;
        let pages = &self.pages.as_ref().context("no textures uploaded")?.0;
        let pages = pages.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
        let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
        let view = |v| wgpu::BindingResource::TextureView(v);
        let bind = d.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &self.layout, entries: &[entry(0, s.uniform.as_entire_binding()), entry(1, view(&pages)), entry(2, wgpu::BindingResource::Sampler(&self.sampler))] });
        let mut entries = vec![entry(0, s.uniform.as_entire_binding())];
        entries.extend(canvas.surfaces.iter().chain(&s.shadow).enumerate().map(|(i, v)| entry(i as u32 + 1, view(v))));
        entries.extend(scene.buffers.iter().chain([&canvas.total]).enumerate().map(|(i, b)| entry(i as u32 + 6, b.as_entire_binding())));
        entries.extend([entry(16, view(&pages)), entry(17, wgpu::BindingResource::Sampler(&self.sampler))]);
        let lit = d.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &s.light.get_bind_group_layout(0), entries: &entries });
        let origins: Vec<[i32; 3]> = self.sections.iter().map(|b| b.origin.to_array()).chain([[0; 3]]).collect();
        let origins = d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&origins), usage: wgpu::BufferUsages::VERTEX });
        let build = |pass: &mut wgpu::RenderPass, pipelines: [&wgpu::RenderPipeline; 2]| {
            pass.set_bind_group(0, &bind, &[]);
            pass.set_vertex_buffer(1, origins.slice(..));
            pass.set_index_buffer(self.indices.0.slice(..), wgpu::IndexFormat::Uint32);
            for (k, p) in pipelines.into_iter().enumerate() {
                pass.set_pipeline(p);
                for (i, b) in self.sections.iter().enumerate() {
                    if let Some((buf, n)) = if k == 0 { &b.opaque } else { &b.translucent } {
                        pass.set_vertex_buffer(0, buf.slice(..));
                        pass.draw_indexed(0..*n, 0, i as u32..i as u32 + 1);
                    }
                }
            }
        };
        let moving = self.movers.bind(d);
        for n in 0..samples {
            let u = self.uniform(scene, camera, look, canvas.width, canvas.height, Some(canvas.samples));
            self.queue.write_buffer(&s.uniform, 0, bytemuck::bytes_of(&u));
            let mut enc = d.create_command_encoder(&Default::default());
            if canvas.samples == 0 {
                enc.clear_buffer(&canvas.total, 0, None);
            }
            {
                let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor { color_attachments: &[attach(&s.shadow[1], 1.0)], depth_stencil_attachment: deep(&s.shadow[0], 1.0), ..Default::default() });
                self.movers.draw_first(&mut pass, &s.mover_sun, &bind, &moving, &self.indices.0);
                build(&mut pass, [&s.sun, &s.tint]);
            }
            {
                let [a, b, c] = &canvas.surfaces;
                let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor { color_attachments: &[attach(a, 0.0), attach(b, 0.0), attach(c, 0.0)], depth_stencil_attachment: deep(&canvas.depth, 0.0), ..Default::default() });
                self.movers.draw_first(&mut pass, &s.mover, &bind, &moving, &self.indices.0);
                build(&mut pass, [&s.solid, &s.clear]);
                if look.studio {
                    build(&mut pass, [&s.mirror_solid, &s.mirror_clear]);
                }
            }
            {
                let mut pass = enc.begin_compute_pass(&Default::default());
                pass.set_pipeline(&s.light);
                pass.set_bind_group(0, &lit, &[]);
                pass.dispatch_workgroups(canvas.width.div_ceil(8), canvas.height.div_ceil(8), 1);
            }
            self.queue.submit([enc.finish()]);
            canvas.samples += 1;
            // Never queue so much that the rest of the desktop has to wait.
            if n % 8 == 7 {
                d.poll(wgpu::PollType::wait_indefinitely())?;
            }
        }
        Ok(())
    }

    /// Turns the samples so far into a finished picture.
    pub fn develop(&self, canvas: &Canvas, look: &Look, target: &Target) -> Result<()> {
        let s = self.shader.as_ref().context("shader mode has no scene")?;
        let d = &self.device;
        let mut u = Uniform::zeroed();
        u.size = [canvas.width as f32, canvas.height as f32, canvas.samples as f32, 0.0];
        u.set_style(look);
        self.queue.write_buffer(&s.uniform, 0, bytemuck::bytes_of(&u));
        let mut enc = d.create_command_encoder(&Default::default());
        s.finish.run(d, &mut enc, &s.uniform, canvas.total.as_entire_binding(), &canvas.bloom, &target.color);
        self.queue.submit([enc.finish()]);
        Ok(())
    }

    pub fn render_shaded(&self, camera: &Camera, look: &Look, width: u32, height: u32, samples: u32) -> Result<RgbaImage> {
        let mut canvas = self.canvas(width, height);
        self.trace(&mut canvas, camera, look, samples)?;
        let target = self.target(width, height);
        self.develop(&canvas, look, &target)?;
        self.picture(&target)
    }

    pub fn picture(&self, target: &Target) -> Result<RgbaImage> {
        let (data, stride) = self.read(target)?;
        let rows = data.chunks(stride).flat_map(|r| &r[..target.width as usize * 4]).copied().collect();
        RgbaImage::from_raw(target.width, target.height, rows).context("reading the picture")
    }
}

impl Canvas {
    pub fn reset(&mut self) {
        self.samples = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shaders_compile_and_draw_an_empty_studio() {
        let Ok(mut r) = Renderer::new() else { return };
        let mut atlas = aib_assets::Atlas::new();
        r.sync_atlas(&mut atlas);
        r.set_voxels(&Voxels { dim: IVec3::ONE, grid: vec![0], cells: vec![[0; 4]], ..Default::default() });
        let c = Camera { eye: Vec3::new(5.0, 5.0, 9.0), target: Vec3::ZERO, up: Vec3::Y, projection: Projection::Perspective { fov: 50.0 } };
        for studio in [true, false] {
            let img = r.render_shaded(&c, &Look::new(studio, [0.0, 40.0]), 64, 48, 4).unwrap();
            assert!(img.pixels().all(|p| p.0[0].max(p.0[2]) > 20), "black or invalid pixels");
            let t = r.target(64, 48);
            while r.draw_live(&c, &Look::new(studio, [0.0, 40.0]), &t).unwrap() {}
            let (data, stride) = r.read(&t).unwrap();
            assert!(data.chunks(stride).flat_map(|row| row[..256].chunks(4)).all(|p| p[0].max(p[2]) > 20), "black or invalid pixels in the window's version");
        }
    }
}
