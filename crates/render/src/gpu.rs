//! Headless drawing with wgpu.
use crate::camera::Camera;
use crate::mesh::{Mesh, STEPS, Vertex};
use aib_assets::{Atlas, atlas::PAGE};
use aib_core::IVec3;
use anyhow::{Context, Result};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3, Vec4};
use image::RgbaImage;
use rayon::prelude::*;
use wgpu::util::DeviceExt;

pub(crate) const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
pub(crate) const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const MIPS: u32 = 5;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Frame {
    view_proj: [[f32; 4]; 4],
    sky_factor: f32,
    block_factor: f32,
    gamma: f32,
    page: f32,
    sky_color: [f32; 4],
    ambient: [f32; 4],
    fullbright: [f32; 4],
}

pub(crate) struct Buffers {
    pub(crate) origin: IVec3,
    pub(crate) opaque: Option<(wgpu::Buffer, u32)>,
    pub(crate) translucent: Option<(wgpu::Buffer, u32)>,
    /// Middle of each blended quad, for sorting.
    centers: Vec<Vec3>,
    /// Its blended faces from back to front, and the eye they were sorted for.
    sorted: std::sync::Mutex<Option<(Vec3, wgpu::Buffer)>>,
    /// Every corner's place and direction, for baking light: opaque faces, then blended ones.
    pub(crate) corners: Vec<[u32; 4]>,
    /// Where its corners start among those of all sections, opaque then blended.
    pub(crate) first: [u32; 2],
}

/// Where a view is drawn.
pub struct Target {
    pub color: wgpu::Texture,
    pub(crate) depth: wgpu::Texture,
    pub width: u32,
    pub height: u32,
}

pub struct Renderer {
    /// Shared with the viewer window, which draws on the same device.
    pub instance: wgpu::Instance,
    pub gpu: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub(crate) layout: wgpu::BindGroupLayout,
    opaque: wgpu::RenderPipeline,
    translucent: wgpu::RenderPipeline,
    frame: wgpu::Buffer,
    pub(crate) sampler: wgpu::Sampler,
    pub(crate) pages: Option<(wgpu::Texture, u32)>,
    pub(crate) indices: (wgpu::Buffer, u32),
    pub(crate) sections: Vec<Buffers>,
    /// Goes up whenever the sections change.
    pub(crate) revision: u64,
    pub(crate) shader: Option<crate::shade::Shader>,
    pub(crate) movers: crate::movers::Movers,
    pub(crate) effects: Option<crate::effects::Effects>,
    pub adapter: String,
}

impl Renderer {
    pub fn new() -> Result<Renderer> {
        // Starting every backend at once takes seconds, so only fall back to DirectX when needed.
        let (instance, adapter) = [wgpu::Backends::VULKAN, wgpu::Backends::DX12]
            .into_iter()
            .find_map(|backends| {
                let instance = wgpu::Instance::new(wgpu::InstanceDescriptor { backends, ..wgpu::InstanceDescriptor::new_without_display_handle() });
                pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() })).ok().map(|a| (instance, a))
            })
            .context("no usable graphics adapter")?;
        let limits = adapter.limits();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor { required_limits: limits, ..Default::default() }))?;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(concat!(include_str!("shader.wgsl"), include_str!("slot.wgsl"), include_str!("texel.wgsl")).into()) });
        let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry { binding, visibility, ty, count: None };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT, wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }),
                entry(1, wgpu::ShaderStages::FRAGMENT, wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2Array, multisampled: false }),
                entry(2, wgpu::ShaderStages::FRAGMENT, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let pipeline = |blend: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[
                        Some(wgpu::VertexBufferLayout {
                            array_stride: size_of::<Vertex>() as u64,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &wgpu::vertex_attr_array![0 => Uint16x4, 1 => Unorm16x2, 2 => Unorm8x4, 3 => Unorm8x4],
                        }),
                        Some(wgpu::VertexBufferLayout { array_stride: 12, step_mode: wgpu::VertexStepMode::Instance, attributes: &wgpu::vertex_attr_array![4 => Sint32x3] }),
                    ],
                },
                primitive: wgpu::PrimitiveState { cull_mode: Some(wgpu::Face::Back), ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState { format: DEPTH, depth_write_enabled: Some(!blend), depth_compare: Some(wgpu::CompareFunction::GreaterEqual), stencil: Default::default(), bias: Default::default() }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format: COLOR, blend: blend.then_some(wgpu::BlendState::ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let (opaque, translucent) = (pipeline(false), pipeline(true));
        let frame = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: size_of::<Frame>() as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, mipmap_filter: wgpu::MipmapFilterMode::Linear, ..Default::default() });
        let indices = index_buffer(&device, 4096);
        let info = adapter.get_info();
        let movers = crate::movers::Movers::new(&device, &layout);
        Ok(Renderer { movers, effects: None, layout, opaque, translucent, frame, sampler, pages: None, indices, sections: vec![], revision: 0, shader: None, adapter: format!("{} ({:?})", info.name, info.backend), instance, gpu: adapter, device, queue })
    }

    /// Uploads changed texture pages with their mipmaps.
    pub fn sync_atlas(&mut self, atlas: &mut Atlas) {
        let n = atlas.pages.len() as u32;
        if self.pages.as_ref().is_none_or(|(_, have)| *have < n) {
            let t = self.device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d { width: PAGE, height: PAGE, depth_or_array_layers: n },
                mip_level_count: MIPS,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: COLOR,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            self.pages = Some((t, n));
            atlas.dirty.fill(true);
        }
        let texture = &self.pages.as_ref().unwrap().0;
        for (i, page) in atlas.pages.iter().enumerate().filter(|(i, _)| atlas.dirty[*i]) {
            let mut img = page.clone();
            for level in 0..MIPS {
                if level > 0 {
                    img = halve(&img);
                }
                let (w, h) = img.dimensions();
                self.queue.write_texture(
                    wgpu::TexelCopyTextureInfo { texture, mip_level: level, origin: wgpu::Origin3d { x: 0, y: 0, z: i as u32 }, aspect: wgpu::TextureAspect::All },
                    &img,
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) },
                    wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                );
            }
        }
        atlas.dirty.fill(false);
    }

    /// Replaces every section.
    pub fn set_sections(&mut self, meshes: Vec<(IVec3, Mesh)>) {
        self.sections.clear();
        self.update_sections(meshes);
    }

    /// Replaces the sections given and keeps the rest. An empty mesh removes one.
    pub fn update_sections(&mut self, mut meshes: Vec<(IVec3, Mesh)>) {
        let given: rustc_hash::FxHashSet<IVec3> = meshes.iter().map(|(k, _)| *k * 16).collect();
        self.sections.retain(|s| !given.contains(&s.origin));
        meshes.retain(|(_, m)| !m.opaque.is_empty() || !m.translucent.is_empty());
        let quads = meshes.iter().map(|(_, m)| m.opaque.len().max(m.translucent.len()) as u32 / 4).max().unwrap_or(0);
        self.fit_indices(quads);
        let buffer = |v: &[Vertex]| (!v.is_empty()).then(|| (self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(v), usage: wgpu::BufferUsages::VERTEX }), v.len() as u32 / 4 * 6));
        let made: Vec<Buffers> = meshes
            .par_iter()
            .map(|(k, m)| Buffers {
                first: [0; 2],
                sorted: Default::default(),
                origin: *k * 16,
                opaque: buffer(&m.opaque),
                translucent: buffer(&m.translucent),
                centers: m.translucent.chunks_exact(4).map(|q| {
                    let sum = q.iter().fold(Vec3::ZERO, |s, v| s + Vec3::new(v.pos[0] as f32, v.pos[1] as f32, v.pos[2] as f32));
                    sum / 4.0 / STEPS - 8.0 + (*k * 16).as_vec3()
                }).collect(),
                corners: m.opaque.chunks_exact(4).chain(m.translucent.chunks_exact(4)).flat_map(|q| corners(*k * 16, q)).collect(),
            })
            .collect();
        self.sections.extend(made);
        let mut total = 0;
        for s in &mut self.sections {
            s.first = [total, total + s.opaque.as_ref().map_or(0, |o| o.1 / 6 * 4)];
            total += s.corners.len() as u32;
        }
        self.revision += 1;
    }

    /// Makes sure this many faces can be drawn in one go.
    pub(crate) fn fit_indices(&mut self, quads: u32) {
        if quads > self.indices.1 {
            self.indices = index_buffer(&self.device, quads.next_power_of_two());
        }
    }

    pub fn target(&self, width: u32, height: u32) -> Target {
        let make = |format, usage| {
            self.device.create_texture(&wgpu::TextureDescriptor { label: None, size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage, view_formats: &[] })
        };
        Target { color: make(COLOR, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING), depth: make(DEPTH, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING), width, height }
    }

    /// Sections in the order blended faces need drawing, back to front, each with an index buffer
    /// putting its own blended faces in that order. Given a camera matrix, sections it cannot see
    /// are left out.
    pub(crate) fn back_to_front(&self, eye: Vec3, seen: Option<Mat4>) -> Vec<(&Buffers, Option<wgpu::Buffer>)> {
        let distance = |b: &Buffers| (b.origin.as_vec3() + 8.0).distance(eye);
        let mut order: Vec<&Buffers> = self.sections.iter().filter(|s| seen.is_none_or(|m| in_view(m, s.origin.as_vec3()))).collect();
        order.sort_by(|a, b| distance(b).total_cmp(&distance(a)));
        order
            .into_par_iter()
            .map(|s| {
                if s.centers.is_empty() {
                    return (s, None);
                }
                let mut kept = s.sorted.lock().unwrap();
                // Far away, a small move hardly changes which face is in front.
                if let Some((from, b)) = &*kept && from.distance(eye) <= (distance(s) - 24.0).max(0.0) / 16.0 {
                    return (s, Some(b.clone()));
                }
                let mut quads: Vec<(f32, u32)> = s.centers.iter().enumerate().map(|(i, c)| (c.distance_squared(eye), i as u32 * 4)).collect();
                quads.sort_by(|a, b| b.0.total_cmp(&a.0));
                let list: Vec<u32> = quads.iter().flat_map(|(_, i)| [0, 1, 2, 0, 2, 3].map(|n| i + n)).collect();
                let b = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&list), usage: wgpu::BufferUsages::INDEX });
                *kept = Some((eye, b.clone()));
                (s, Some(b))
            })
            .collect()
    }

    /// Draws the current sections into `target`.
    pub fn draw(&self, camera: &Camera, target: &Target, background: [f32; 3], fullbright: bool) -> Result<()> {
        let frame = Frame {
            view_proj: camera.matrix(target.width as f32 / target.height as f32).to_cols_array_2d(),
            sky_factor: 1.0,
            block_factor: 1.5,
            gamma: 0.5,
            page: PAGE as f32,
            sky_color: [1.0, 1.0, 1.0, 1.0],
            ambient: [0.04, 0.04, 0.04, 0.0],
            fullbright: [fullbright as u8 as f32, 0.0, 0.0, 0.0],
        };
        self.queue.write_buffer(&self.frame, 0, bytemuck::bytes_of(&frame));
        let pages = &self.pages.as_ref().context("no textures uploaded")?.0;
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.frame.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&pages.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() })) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        });
        let order = self.back_to_front(camera.eye, Some(camera.matrix(target.width as f32 / target.height as f32)));
        let origins: Vec<[i32; 3]> = order.iter().map(|(b, _)| b.origin.to_array()).chain([[0; 3]]).collect();
        let origins = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&origins), usage: wgpu::BufferUsages::VERTEX });
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let (cv, dv) = (target.color.create_view(&Default::default()), target.depth.create_view(&Default::default()));
            let [r, g, b] = background.map(f64::from);
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &cv, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a: 1.0 }), store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &dv, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }), stencil_ops: None }),
                ..Default::default()
            });
            pass.set_bind_group(0, &bind, &[]);
            pass.set_vertex_buffer(1, origins.slice(..));
            let moving = self.movers.bind(&self.device);
            for blend in [false, true] {
                if blend {
                    self.movers.draw(&mut pass, &self.movers.plain, &moving, &self.indices.0);
                    pass.set_vertex_buffer(1, origins.slice(..));
                }
                pass.set_pipeline(if blend { &self.translucent } else { &self.opaque });
                pass.set_index_buffer(self.indices.0.slice(..), wgpu::IndexFormat::Uint32);
                for (i, (s, sorted)) in order.iter().enumerate() {
                    if let Some((buf, n)) = if blend { &s.translucent } else { &s.opaque } {
                        if let (true, Some(b)) = (blend, sorted) {
                            pass.set_index_buffer(b.slice(..), wgpu::IndexFormat::Uint32);
                        }
                        pass.set_vertex_buffer(0, buf.slice(..));
                        pass.draw_indexed(0..*n, 0, i as u32..i as u32 + 1);
                    }
                }
            }
        }
        self.queue.submit([enc.finish()]);
        Ok(())
    }

    /// Draws at twice the size and averages down, for smooth edges.
    pub fn render(&self, camera: &Camera, width: u32, height: u32, background: [f32; 3]) -> Result<RgbaImage> {
        self.render_lit(camera, width, height, background, false)
    }

    pub fn render_lit(&self, camera: &Camera, width: u32, height: u32, background: [f32; 3], fullbright: bool) -> Result<RgbaImage> {
        let (w, h) = (width * 2, height * 2);
        let target = self.target(w, h);
        self.draw(camera, &target, background, fullbright)?;
        let (data, stride) = self.read(&target)?;
        let mut img = RgbaImage::new(width, height);
        img.par_chunks_mut(width as usize * 4).enumerate().for_each(|(y, row)| {
            for x in 0..width as usize {
                for c in 0..4 {
                    let at = |dx: usize, dy: usize| data[(y * 2 + dy) * stride + (x * 2 + dx) * 4 + c] as u32;
                    row[x * 4 + c] = ((at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1) + 2) / 4) as u8;
                }
            }
        });
        Ok(img)
    }

    /// The pixels of a finished picture, and how many bytes each row takes.
    pub(crate) fn read(&self, target: &Target) -> Result<(Vec<u8>, usize)> {
        let (w, h) = (target.width, target.height);
        let stride = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let out = self.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: stride as u64 * h as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            target.color.as_image_copy(),
            wgpu::TexelCopyBufferInfo { buffer: &out, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: Some(h) } },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit([enc.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        out.slice(..).map_async(wgpu::MapMode::Read, move |r| _ = tx.send(r));
        self.device.poll(wgpu::PollType::wait_indefinitely())?;
        rx.recv()??;
        let data = out.slice(..).get_mapped_range()?;
        Ok((data.to_vec(), stride as usize))
    }
}

/// The corners of one face as shader mode lights them.
/// Whether any of a section could be on screen. Its faces reach up to 8 blocks past it.
fn in_view(m: Mat4, origin: Vec3) -> bool {
    let at: [Vec4; 8] = std::array::from_fn(|i| m * (origin - 8.0 + 32.0 * Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2) as f32)).extend(1.0));
    let beyond = |f: fn(&Vec4) -> bool| at.iter().all(f);
    !(beyond(|p| p.x > p.w) || beyond(|p| p.x < -p.w) || beyond(|p| p.y > p.w) || beyond(|p| p.y < -p.w))
}

fn corners(origin: IVec3, q: &[Vertex]) -> [[u32; 4]; 4] {
    let p: [Vec3; 4] = std::array::from_fn(|i| Vec3::from_array(std::array::from_fn(|a| q[i].pos[a] as f32)) / STEPS - 8.0 + origin.as_vec3());
    let plant = q[0].light[2] & 15 == crate::mesh::material::PLANT;
    let n = if plant { Vec3::Y } else { (p[1] - p[0]).cross(p[2] - p[0]).normalize_or(Vec3::Y) };
    let middle = (p[0] + p[2]) / 2.0;
    let [x, y, z] = n.to_array().map(|v| (v * 127.0).round() as i8 as u8);
    let facing = u32::from_le_bytes([x, y, z, if plant { 0 } else { 127 }]);
    p.map(|p| {
        let [x, y, z] = if plant { middle } else { p }.to_array().map(f32::to_bits);
        [x, y, z, facing]
    })
}

fn index_buffer(device: &wgpu::Device, quads: u32) -> (wgpu::Buffer, u32) {
    let data: Vec<u32> = (0..quads).flat_map(|q| [0, 1, 2, 0, 2, 3].map(|i| q * 4 + i)).collect();
    (device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&data), usage: wgpu::BufferUsages::INDEX }), quads)
}

/// Half-size copy. Colours are weighted by alpha so holes do not darken edges.
fn halve(img: &RgbaImage) -> RgbaImage {
    let (w, h) = (img.width() / 2, img.height() / 2);
    let src = img.as_raw();
    let mut out = RgbaImage::new(w, h);
    out.par_chunks_mut(w as usize * 4).enumerate().for_each(|(y, row)| {
        for x in 0..w as usize {
            let px = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dy)| {
                let i = ((y * 2 + dy) * w as usize * 2 + x * 2 + dx) * 4;
                [src[i] as u32, src[i + 1] as u32, src[i + 2] as u32, src[i + 3] as u32]
            });
            let a: u32 = px.iter().map(|p| p[3]).sum();
            for c in 0..3 {
                row[x * 4 + c] = (px.iter().map(|p| p[c] * p[3]).sum::<u32>() / a.max(1)) as u8;
            }
            row[x * 4 + 3] = (a / 4) as u8;
        }
    });
    out
}
