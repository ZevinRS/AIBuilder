//! Things that move, such as characters. The build stays as it is while these change every frame:
//! shapes are uploaded once, and each frame only says where their joints are.
use crate::gpu::{COLOR, DEPTH, Renderer};
use aib_assets::{Atlas, SpriteId, atlas::PAGE};
use aib_core::IVec3;
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;

/// One corner of a face. Every four make a face.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct Corner {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    uv: [f32; 2],
    page: u32,
    pub joint: u32,
    /// The part of the page its face may use, so that its edges never show what lies next to it.
    within: [u16; 4],
}

impl Corner {
    /// Page of the atlas it takes its colour from, and where on it.
    pub fn texture(&self) -> (usize, [f32; 2]) {
        ((self.page & 0xff) as usize, self.uv)
    }

    /// The four corners of a face, given in the sprite's own 0..1 coordinates.
    pub fn face(atlas: &Atlas, sprite: SpriteId, pos: [Vec3; 4], uv: [[f32; 2]; 4], joints: [u32; 4]) -> [Corner; 4] {
        let s = atlas.sprite(sprite);
        let slot = s.w.max(s.h).max(16).next_power_of_two().ilog2();
        let page = s.page | slot << 9 | crate::mesh::FLAG_CUTOUT as u32;
        let normal = (pos[1] - pos[0]).cross(pos[2] - pos[0]).normalize_or(Vec3::Y).to_array();
        // Pulled in slightly so edges never show the neighbouring sprite.
        let at = |t: f32, from: u32, n: u32| (from as f32 + (t.clamp(0.0, 1.0) * n as f32).clamp(0.02, n as f32 - 0.02)) / PAGE as f32;
        let uv = uv.map(|[u, v]| [at(u, s.x, s.w), at(v, s.y, s.h)]);
        let ends = |k: usize| {
            let (lo, hi) = uv.iter().fold((f32::MAX, 0f32), |(lo, hi), p| (lo.min(p[k] * PAGE as f32), hi.max(p[k] * PAGE as f32)));
            (lo.floor() as u16, hi.ceil() as u16)
        };
        let ([x0, x1], [y0, y1]) = (<[u16; 2]>::from(ends(0)), <[u16; 2]>::from(ends(1)));
        std::array::from_fn(|i| Corner { pos: pos[i].to_array(), normal, uv: uv[i], page, joint: joints[i], within: [x0, y0, x1, y1] })
    }
}

/// One copy of a shape.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct Copy {
    /// Its first joint among those given with it.
    pub first: u32,
    /// Block and sky light from 0 to 1, for the plain look.
    pub light: [f32; 2],
    /// The last number is 1, or 2 for something that glows.
    pub tint: [f32; 4],
}

/// Where a joint puts the corners that follow it.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct Joint([[f32; 4]; 3]);

impl From<Mat4> for Joint {
    fn from(m: Mat4) -> Joint {
        Joint([m.row(0).to_array(), m.row(1).to_array(), m.row(2).to_array()])
    }
}

/// Points in open air where soft light is worked out, for things passing by.
pub(crate) struct Probes {
    /// Different for every set of probes.
    pub(crate) id: u64,
    pub(crate) grid: wgpu::Buffer,
    pub(crate) corners: wgpu::Buffer,
    pub(crate) total: wgpu::Buffer,
    pub(crate) count: u32,
    pub(crate) cells: rustc_hash::FxHashSet<IVec3>,
}

pub(crate) struct Movers {
    pub(crate) layout: wgpu::BindGroupLayout,
    pub(crate) plain: wgpu::RenderPipeline,
    shapes: Vec<(wgpu::Buffer, u32)>,
    joints: wgpu::Buffer,
    copies: wgpu::Buffer,
    /// Shape, then the range of copies.
    drawn: Vec<(usize, std::ops::Range<u32>)>,
    pub(crate) probes: Probes,
}

fn storage(d: &wgpu::Device, bytes: &[u8], more: wgpu::BufferUsages) -> wgpu::Buffer {
    d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytes, usage: wgpu::BufferUsages::STORAGE | more })
}

impl Probes {
    fn new(d: &wgpu::Device, cells: &[IVec3], id: u64) -> Probes {
        let mut list = cells.to_vec();
        list.sort_by_key(|c| (c.y, c.z, c.x));
        list.dedup();
        let lo = list.iter().copied().reduce(IVec3::min).unwrap_or_default();
        let dim = list.iter().copied().reduce(IVec3::max).map_or(IVec3::ZERO, |hi| hi - lo + 1);
        let mut grid = vec![0i32; 8 + dim.element_product().max(1) as usize];
        grid[..3].copy_from_slice(&lo.to_array());
        grid[4..7].copy_from_slice(&dim.to_array());
        let mut corners: Vec<[u32; 4]> = vec![];
        for (i, c) in list.iter().enumerate() {
            let k = *c - lo;
            grid[8 + ((k.y * dim.z + k.z) * dim.x + k.x) as usize] = i as i32 + 1;
            let [x, y, z] = (c.as_vec3() + 0.5).to_array().map(f32::to_bits);
            for (axis, by) in [(0, 127i8), (0, -127), (1, 127), (1, -127), (2, 127), (2, -127)] {
                let mut n = [0u8, 0, 0, 127];
                n[axis] = by as u8;
                corners.push([x, y, z, u32::from_le_bytes(n)]);
            }
        }
        let count = corners.len() as u32;
        corners.resize(corners.len().max(1), [0; 4]);
        Probes {
            grid: storage(d, bytemuck::cast_slice(&grid), wgpu::BufferUsages::empty()),
            total: storage(d, &vec![0; corners.len() * 16], wgpu::BufferUsages::COPY_DST),
            corners: storage(d, bytemuck::cast_slice(&corners), wgpu::BufferUsages::empty()),
            count,
            id,
            cells: list.into_iter().collect(),
        }
    }
}

pub(crate) const BUFFERS: [Option<wgpu::VertexBufferLayout>; 2] = [
    Some(wgpu::VertexBufferLayout { array_stride: size_of::<Corner>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2, 3 => Uint32x2, 7 => Uint16x4] }),
    Some(wgpu::VertexBufferLayout { array_stride: size_of::<Copy>() as u64, step_mode: wgpu::VertexStepMode::Instance, attributes: &wgpu::vertex_attr_array![4 => Uint32, 5 => Float32x2, 6 => Float32x4] }),
];

impl Movers {
    pub(crate) fn new(d: &wgpu::Device, frame: &wgpu::BindGroupLayout) -> Movers {
        let entry = |binding| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::VERTEX, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None }, count: None };
        let layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[0, 1, 2].map(entry) });
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(concat!(include_str!("shader.wgsl"), include_str!("slot.wgsl"), include_str!("texel.wgsl"), include_str!("mover.wgsl"), include_str!("mover_plain.wgsl")).into()) });
        let pipeline_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(frame), Some(&layout)], immediate_size: 0 });
        let plain = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_mover"), compilation_options: Default::default(), buffers: &BUFFERS },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState { format: DEPTH, depth_write_enabled: Some(true), depth_compare: Some(wgpu::CompareFunction::GreaterEqual), stencil: Default::default(), bias: Default::default() }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs"), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: COLOR, blend: None, write_mask: wgpu::ColorWrites::ALL })] }),
            multiview_mask: None,
            cache: None,
        });
        Movers {
            layout,
            plain,
            shapes: vec![],
            joints: storage(d, &[0; 48], wgpu::BufferUsages::COPY_DST),
            copies: storage(d, &[0; 64], wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::VERTEX),
            drawn: vec![],
            probes: Probes::new(d, &[], 0),
        }
    }

    pub(crate) fn shape(&self, i: usize) -> (&wgpu::Buffer, u32) {
        (&self.shapes[i].0, self.shapes[i].1)
    }

    pub(crate) fn any(&self) -> bool {
        !self.drawn.is_empty()
    }

    pub(crate) fn bind(&self, d: &wgpu::Device) -> wgpu::BindGroup {
        let buffers = [&self.joints, &self.probes.grid, &self.probes.total];
        let entries: Vec<_> = buffers.into_iter().enumerate().map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() }).collect();
        d.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &self.layout, entries: &entries })
    }

    pub(crate) fn draw_first(&self, pass: &mut wgpu::RenderPass, pipeline: &wgpu::RenderPipeline, frame: &wgpu::BindGroup, bind: &wgpu::BindGroup, indices: &wgpu::Buffer) {
        pass.set_bind_group(0, frame, &[]);
        self.draw(pass, pipeline, bind, indices);
    }

    /// Draws every copy. The first bind group must already be set.
    pub(crate) fn draw(&self, pass: &mut wgpu::RenderPass, pipeline: &wgpu::RenderPipeline, bind: &wgpu::BindGroup, indices: &wgpu::Buffer) {
        if !self.any() {
            return;
        }
        pass.set_pipeline(pipeline);
        pass.set_bind_group(1, bind, &[]);
        pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.set_vertex_buffer(1, self.copies.slice(..));
        for (shape, range) in &self.drawn {
            let (corners, n) = &self.shapes[*shape];
            pass.set_vertex_buffer(0, corners.slice(..));
            pass.draw_indexed(0..*n, 0, range.clone());
        }
    }
}

/// Writes into a buffer, making a bigger one when it no longer fits.
fn refill(d: &wgpu::Device, q: &wgpu::Queue, b: &mut wgpu::Buffer, bytes: &[u8]) {
    if b.size() < bytes.len() as u64 {
        *b = d.create_buffer(&wgpu::BufferDescriptor { label: None, size: (bytes.len() as u64).next_power_of_two(), usage: b.usage(), mapped_at_creation: false });
    }
    q.write_buffer(b, 0, bytes);
}

impl Renderer {
    /// Keeps a shape for drawing and returns its number.
    pub fn add_shape(&mut self, corners: &[Corner]) -> usize {
        self.fit_indices(corners.len() as u32 / 4);
        let bytes: &[u8] = if corners.is_empty() { &[0; 40] } else { bytemuck::cast_slice(corners) };
        let b = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytes, usage: wgpu::BufferUsages::VERTEX });
        self.movers.shapes.push((b, corners.len() as u32 / 4 * 6));
        self.movers.shapes.len() - 1
    }

    pub fn clear_shapes(&mut self) {
        self.movers.shapes.clear();
        self.movers.drawn.clear();
    }

    /// Replaces everything that moves: the joints of all copies, and the copies of each shape.
    pub fn set_movers(&mut self, joints: &[Joint], groups: &[(usize, Vec<Copy>)]) {
        let copies: Vec<Copy> = groups.iter().flat_map(|g| &g.1).copied().collect();
        let m = &mut self.movers;
        m.drawn.clear();
        let mut at = 0;
        for (shape, list) in groups.iter().filter(|g| !g.1.is_empty()) {
            m.drawn.push((*shape, at..at + list.len() as u32));
            at += list.len() as u32;
        }
        if !copies.is_empty() {
            refill(&self.device, &self.queue, &mut m.joints, bytemuck::cast_slice(joints));
            refill(&self.device, &self.queue, &mut m.copies, bytemuck::cast_slice(&copies));
        }
        if let Some(l) = self.shader.as_mut().and_then(|s| s.live.as_mut()) {
            l.redraw();
        }
    }

    /// Says which blocks of air things will move through, so shader mode can light them there.
    /// Light already worked out is kept when it covers them all.
    pub fn set_probes(&mut self, cells: &[IVec3]) {
        if cells.iter().any(|c| !self.movers.probes.cells.contains(c)) {
            self.movers.probes = Probes::new(&self.device, cells, self.movers.probes.id + 1);
        }
    }
}
