//! Shader mode for the window. Shadows and soft light are worked out once and kept until the build
//! or the sun changes, so moving around costs about as much as the plain look and a still view
//! costs nothing.
use crate::camera::Camera;
use crate::gpu::{COLOR, DEPTH, Renderer, Target};
use crate::mesh::Vertex;
use crate::shade::{BLOOM_LEVELS, Finish, HALF, Look, SHADOW, Scene, Shader, Uniform, attach, deep, light_module, module, texture};
use anyhow::{Context, Result};
use rustc_hash::FxHashMap;
use wgpu::util::DeviceExt;

/// Samples each corner collects in the end.
const SAMPLES: u32 = 192;
/// Samples per corner in one go; the shader loops this many times.
const ROUND: u32 = 8;
/// Corner samples per frame, so the window stays smooth while light settles.
const BUDGET: u32 = 1 << 20;
/// Most points along each side of the studio floor.
const GROUND: i32 = 128;
const MSAA: u32 = 4;

const FROM_PICTURE: &str = "@group(0) @binding(1) var picture: texture_2d<f32>;\nfn pixel(q: vec2<i32>) -> vec4<f32> { return textureLoad(picture, q, 0); }";

struct Baked {
    /// The sections these corners came from.
    revision: u64,
    corners: wgpu::Buffer,
    total: wgpu::Buffer,
    ids: wgpu::Buffer,
    count: u32,
    ground: [f32; 4],
    look: Option<Look>,
    samples: u32,
    /// Corners already done in the current round.
    done: u32,
}

struct Screen {
    size: (u32, u32),
    color: wgpu::TextureView,
    depth: wgpu::TextureView,
    flat: wgpu::TextureView,
    bloom: wgpu::Texture,
}

pub(crate) struct Live {
    uniform: wgpu::Buffer,
    layout: wgpu::BindGroupLayout,
    /// Opaque then blended, plain then mirrored.
    build: [[wgpu::RenderPipeline; 2]; 2],
    far: wgpu::RenderPipeline,
    ground: wgpu::RenderPipeline,
    bake: wgpu::ComputePipeline,
    finish: Finish,
    compare: wgpu::Sampler,
    /// Shadows of the build alone, which are kept, and then with everything that moves.
    still: wgpu::Texture,
    moving: wgpu::Texture,
    /// Things that move never tint sunlight, but the pass that draws their shadows needs somewhere to.
    no_tint: wgpu::TextureView,
    mover: wgpu::RenderPipeline,
    shadow: [wgpu::TextureView; 2],
    /// Which probes are being lit, their samples, and how many are done in the current round.
    probed: (u64, u32, u32),
    baked: Option<Baked>,
    screen: Option<Screen>,
    /// Things have moved since their shadows were drawn.
    stale: bool,
    /// The view last drawn, and how settled its light was.
    shown: Option<(glam::Mat4, (u32, u32), Look, u32)>,
}

impl Live {
    /// Drops the light of a build that has changed.
    pub(crate) fn forget(mut self) -> Live {
        self.baked = None;
        self.shown = None;
        self
    }

    /// Makes the next frame draw even if the view is the same.
    pub(crate) fn redraw(&mut self) {
        self.shown = None;
        self.stale = true;
    }

    fn new(d: &wgpu::Device, movers: &crate::movers::Movers) -> Live {
        // Skins have see-through pixels right beside solid ones, so at the very edge of a face the
        // texture must be read from inside it.
        let own = include_str!("shade_live.wgsl").replacen("@location(0) uv: vec2<f32>,\n    @location(1) color: vec4<f32>,\n    @location(2) local", "@location(0) @interpolate(perspective, centroid) uv: vec2<f32>,\n    @location(1) color: vec4<f32>,\n    @location(2) local", 1);
        let load = |live: &str| module(d, &[include_str!("slot.wgsl"), include_str!("texel.wgsl"), include_str!("shade_scene.wgsl"), include_str!("shade_world.wgsl"), &include_str!("shade_mirror.wgsl").replace("MIRROR_PAGES", "pages").replace("MIRROR_SAMP", "samp"), live, include_str!("mover.wgsl"), include_str!("mover_live.wgsl")]);
        let (code, movers_code) = (load(include_str!("shade_live.wgsl")), load(&own));
        let light = light_module(d);
        let both = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry { binding, visibility: both, ty, count: None };
        let image = |sample_type, view_dimension| wgpu::BindingType::Texture { sample_type, view_dimension, multisampled: false };
        let color = wgpu::TextureSampleType::Float { filterable: true };
        let mut entries = vec![
            entry(0, wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }),
            entry(1, image(color, wgpu::TextureViewDimension::D2Array)),
            entry(2, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
            entry(4, image(wgpu::TextureSampleType::Depth, wgpu::TextureViewDimension::D2)),
            entry(5, image(color, wgpu::TextureViewDimension::D2)),
            entry(14, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison)),
        ];
        entries.extend([6, 7, 8, 9, 10, 11, 12, 15].map(|b| entry(b, wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None })));
        let layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &entries });
        let pipeline_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let with_movers = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout), Some(&movers.layout)], immediate_size: 0 });
        use wgpu::{BlendFactor::{One, OneMinusSrcAlpha, Zero}, CompareFunction::{Always, GreaterEqual}, Face};
        let over = |src_factor| wgpu::BlendComponent { src_factor, dst_factor: OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add };
        // The picture's alpha says how much a pixel counts when judging brightness.
        let glass = wgpu::BlendState { color: over(One), alpha: over(One) };
        let floor = wgpu::BlendState { color: over(One), alpha: over(Zero) };
        let draw = |vs: &'static str, fs, mesh: bool, cull_mode, blend: Option<wgpu::BlendState>, compare| {
            let buffers = [
                Some(wgpu::VertexBufferLayout { array_stride: size_of::<Vertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &wgpu::vertex_attr_array![0 => Uint16x4, 1 => Unorm16x2, 2 => Unorm8x4, 3 => Unorm8x4] }),
                Some(wgpu::VertexBufferLayout { array_stride: 16, step_mode: wgpu::VertexStepMode::Instance, attributes: &wgpu::vertex_attr_array![4 => Sint32x4] }),
            ];
            let moving = vs == "vs_mover_live";
            let code = if moving { &movers_code } else { &code };
            let solid = mesh && blend.is_none();
            d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: Some(if moving { &with_movers } else { &pipeline_layout }),
                vertex: wgpu::VertexState { module: code, entry_point: Some(vs), compilation_options: Default::default(), buffers: if moving { &crate::movers::BUFFERS } else if mesh { &buffers } else { &[] } },
                primitive: wgpu::PrimitiveState { cull_mode, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState { format: DEPTH, depth_write_enabled: Some(solid), depth_compare: Some(compare), stencil: Default::default(), bias: Default::default() }),
                multisample: wgpu::MultisampleState { count: MSAA, alpha_to_coverage_enabled: solid, ..Default::default() },
                fragment: Some(wgpu::FragmentState { module: code, entry_point: Some(fs), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: HALF, blend, write_mask: wgpu::ColorWrites::ALL })] }),
                multiview_mask: None,
                cache: None,
            })
        };
        let pair = |vs: &'static str, cull| [draw(vs, "fs_live", true, Some(cull), None, GreaterEqual), draw(vs, "fs_live_clear", true, Some(cull), Some(glass), GreaterEqual)];
        let used = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let linear = wgpu::FilterMode::Linear;
        let still = texture(d, SHADOW, SHADOW, 1, DEPTH, used | wgpu::TextureUsages::COPY_SRC);
        let moving = texture(d, SHADOW, SHADOW, 1, DEPTH, used | wgpu::TextureUsages::COPY_DST);
        Live {
            uniform: d.create_buffer(&wgpu::BufferDescriptor { label: None, size: size_of::<Uniform>() as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }),
            build: [pair("vs_live", Face::Back), pair("vs_live_mirror", Face::Front)],
            far: draw("vs_far", "fs_far", false, None, None, GreaterEqual),
            ground: draw("vs_far", "fs_ground", false, None, Some(floor), Always),
            bake: d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: None, layout: None, module: &light, entry_point: Some("bake"), compilation_options: Default::default(), cache: None }),
            finish: Finish::new(d, FROM_PICTURE),
            compare: d.create_sampler(&wgpu::SamplerDescriptor { mag_filter: linear, min_filter: linear, compare: Some(wgpu::CompareFunction::LessEqual), ..Default::default() }),
            shadow: [still.create_view(&Default::default()), texture(d, SHADOW, SHADOW, 1, COLOR, used).create_view(&Default::default())],
            no_tint: texture(d, SHADOW, SHADOW, 1, COLOR, wgpu::TextureUsages::RENDER_ATTACHMENT).create_view(&Default::default()),
            still,
            moving,
            mover: draw("vs_mover_live", "fs_live", true, None, None, GreaterEqual),
            layout,
            probed: (0, 0, 0),
            baked: None,
            screen: None,
            stale: true,
            shown: None,
        }
    }
}

fn screen(d: &wgpu::Device, (width, height): (u32, u32)) -> Screen {
    let used = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
    let many = |format| {
        let t = d.create_texture(&wgpu::TextureDescriptor { label: None, size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: MSAA, dimension: wgpu::TextureDimension::D2, format, usage: wgpu::TextureUsages::RENDER_ATTACHMENT, view_formats: &[] });
        t.create_view(&Default::default())
    };
    Screen {
        size: (width, height),
        color: many(HALF),
        depth: many(DEPTH),
        flat: texture(d, width, height, 1, HALF, used).create_view(&Default::default()),
        bloom: texture(d, (width / 2).max(32), (height / 2).max(32), BLOOM_LEVELS, HALF, used),
    }
}

impl Renderer {
    /// Draws the window's picture in shader mode. True while light is still settling, when the same
    /// view is worth drawing again.
    pub fn draw_live(&mut self, camera: &Camera, look: &Look, target: &Target) -> Result<bool> {
        let mut s = self.shader.take().context("shader mode has no scene")?;
        let mut live = s.live.take().unwrap_or_else(|| Live::new(&self.device, &self.movers));
        let r = match &s.scene {
            Some(scene) => self.live_frame(&s, scene, &mut live, camera, look, target),
            None => Err(anyhow::anyhow!("shader mode has no scene")),
        };
        s.live = Some(live);
        self.shader = Some(s);
        r
    }

    fn live_frame(&self, s: &Shader, scene: &Scene, live: &mut Live, camera: &Camera, look: &Look, target: &Target) -> Result<bool> {
        let d = &self.device;
        let size = (target.width, target.height);
        if live.screen.as_ref().is_none_or(|c| c.size != size) {
            live.screen = Some(screen(d, size));
        }
        if live.baked.as_ref().is_none_or(|b| b.revision != self.revision) {
            live.baked = Some(self.corners_to_bake(scene));
        }
        let (baked, screen) = (live.baked.as_mut().unwrap(), live.screen.as_ref().unwrap());
        let mut u = self.uniform(scene, camera, look, size.0, size.1, None);
        u.ground = baked.ground;
        let pages = &self.pages.as_ref().context("no textures uploaded")?.0;
        let pages = pages.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
        let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
        let view = |v| wgpu::BindingResource::TextureView(v);
        // The studio floor also shows what the camera itself cannot see.
        let seen = (!look.studio).then(|| camera.matrix(size.0 as f32 / size.1 as f32));
        let order = self.back_to_front(camera.eye, seen);
        let n = order.len() as u32;
        // Where each section stands and where its corners start, for opaque faces and then blended ones.
        let places: Vec<[i32; 4]> = [0, 1].iter().flat_map(|k| order.iter().map(|(b, _)| b.origin.extend(b.first[*k] as i32).to_array())).chain([[0; 4]]).collect();
        let places = d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&places), usage: wgpu::BufferUsages::VERTEX });
        let build = |pass: &mut wgpu::RenderPass, pipelines: &[wgpu::RenderPipeline; 2], blend: bool| {
            pass.set_pipeline(&pipelines[blend as usize]);
            pass.set_index_buffer(self.indices.0.slice(..), wgpu::IndexFormat::Uint32);
            // Solid faces go nearest first, so what they hide is never shaded.
            for k in 0..order.len() {
                let i = if blend { k } else { order.len() - 1 - k };
                let (b, sorted) = &order[i];
                if let Some((buf, count)) = if blend { &b.translucent } else { &b.opaque } {
                    let place = i as u32 + if blend { n } else { 0 };
                    if let (true, Some(s)) = (blend, sorted) {
                        pass.set_index_buffer(s.slice(..), wgpu::IndexFormat::Uint32);
                    }
                    pass.set_vertex_buffer(0, buf.slice(..));
                    pass.draw_indexed(0..*count, 0, place..place + 1);
                }
            }
        };

        if live.probed.0 != self.movers.probes.id || baked.look != Some(look.lighting()) {
            live.probed = (self.movers.probes.id, 0, 0);
            let mut enc = d.create_command_encoder(&Default::default());
            enc.clear_buffer(&self.movers.probes.total, 0, None);
            self.queue.submit([enc.finish()]);
        }
        // Most settings change nothing that is kept.
        let kept = look.lighting();
        if baked.look != Some(kept) {
            live.stale = true;
            (baked.look, baked.samples, baked.done) = (Some(kept), 0, 0);
            self.queue.write_buffer(&live.uniform, 0, bytemuck::bytes_of(&u));
            let bind = d.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &self.layout, entries: &[entry(0, live.uniform.as_entire_binding()), entry(1, view(&pages)), entry(2, wgpu::BindingResource::Sampler(&self.sampler))] });
            let origins: Vec<[i32; 3]> = self.sections.iter().map(|b| b.origin.to_array()).chain([[0; 3]]).collect();
            let origins = d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&origins), usage: wgpu::BufferUsages::VERTEX });
            let mut enc = d.create_command_encoder(&Default::default());
            enc.clear_buffer(&baked.total, 0, None);
            {
                let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor { color_attachments: &[attach(&live.shadow[1], 1.0)], depth_stencil_attachment: deep(&live.shadow[0], 1.0), ..Default::default() });
                pass.set_bind_group(0, &bind, &[]);
                pass.set_vertex_buffer(1, origins.slice(..));
                pass.set_index_buffer(self.indices.0.slice(..), wgpu::IndexFormat::Uint32);
                for (pipeline, blend) in [(&s.sun, false), (&s.tint, true)] {
                    pass.set_pipeline(pipeline);
                    for (i, b) in self.sections.iter().enumerate() {
                        if let Some((buf, count)) = if blend { &b.translucent } else { &b.opaque } {
                            pass.set_vertex_buffer(0, buf.slice(..));
                            pass.draw_indexed(0..*count, 0, i as u32..i as u32 + 1);
                        }
                    }
                }
            }
            self.queue.submit([enc.finish()]);
        }

        // The build's corners, then the points in the air that light whatever moves past them.
        let settle = |corners: &wgpu::Buffer, total: &wgpu::Buffer, count: u32, samples: &mut u32, done: &mut u32| {
            if *samples >= SAMPLES || count == 0 {
                return;
            }
            let mut entries: Vec<wgpu::BindGroupEntry> = [(0, live.uniform.as_entire_binding()), (4, wgpu::BindingResource::TextureView(&live.shadow[0])), (5, wgpu::BindingResource::TextureView(&live.shadow[1]))].into_iter().map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource }).collect();
            entries.extend(scene.buffers.iter().chain([total, corners]).enumerate().map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32 + 6, resource: b.as_entire_binding() }));
            let bind = d.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &live.bake.get_bind_group_layout(0), entries: &entries });
            let mut left = BUDGET / ROUND;
            while left >= 64 && *samples < SAMPLES {
                let now = (count - *done).min(left / 64 * 64);
                let mut u = u;
                u.size[2] = *samples as f32;
                u.dim[3] = *done as i32;
                u.base[3] = ROUND as i32;
                self.queue.write_buffer(&live.uniform, 0, bytemuck::bytes_of(&u));
                let mut enc = d.create_command_encoder(&Default::default());
                {
                    let mut pass = enc.begin_compute_pass(&Default::default());
                    pass.set_pipeline(&live.bake);
                    pass.set_bind_group(0, &bind, &[]);
                    pass.dispatch_workgroups(now.div_ceil(64), 1, 1);
                }
                self.queue.submit([enc.finish()]);
                left -= now.next_multiple_of(64).min(left);
                *done += now;
                if *done >= count {
                    *done = 0;
                    *samples += ROUND;
                }
            }
        };
        settle(&baked.corners, &baked.total, baked.count, &mut baked.samples, &mut baked.done);
        let probes = &self.movers.probes;
        let (_, have, done) = &mut live.probed;
        settle(&probes.corners, &probes.total, probes.count, have, done);

        // While light settles over a still view, draw again only once it holds twice the samples.
        let settling = baked.samples < SAMPLES || probes.count > 0 && live.probed.1 < SAMPLES;
        let now = camera.matrix(size.0 as f32 / size.1 as f32);
        if settling && live.shown.is_some_and(|(m, s, l, n)| (m, s, l) == (now, size, *look) && baked.samples < (n * 2).max(1)) {
            return Ok(true);
        }
        live.shown = Some((now, size, *look, baked.samples));

        self.queue.write_buffer(&live.uniform, 0, bytemuck::bytes_of(&u));
        let with_movers = live.moving.create_view(&Default::default());
        let mut entries = vec![
            entry(0, live.uniform.as_entire_binding()),
            entry(1, view(&pages)),
            entry(2, wgpu::BindingResource::Sampler(&self.sampler)),
            entry(4, view(if self.movers.any() { &with_movers } else { &live.shadow[0] })),
            entry(5, view(&live.shadow[1])),
            entry(14, wgpu::BindingResource::Sampler(&live.compare)),
            entry(15, baked.ids.as_entire_binding()),
        ];
        entries.extend(scene.buffers.iter().chain([&baked.total]).enumerate().map(|(i, b)| entry(i as u32 + 6, b.as_entire_binding())));
        let bind = d.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &live.layout, entries: &entries });
        let mut enc = d.create_command_encoder(&Default::default());
        let moving = self.movers.bind(d);
        if self.movers.any() && std::mem::take(&mut live.stale) {
            // The shadows of what stands still are copied, and the rest are added on top. They stay
            // as they are while only the camera moves.
            enc.copy_texture_to_texture(live.still.as_image_copy(), live.moving.as_image_copy(), live.still.size());
            let bind = d.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &self.layout, entries: &[entry(0, live.uniform.as_entire_binding()), entry(1, view(&pages)), entry(2, wgpu::BindingResource::Sampler(&self.sampler))] });
            let depth = wgpu::RenderPassDepthStencilAttachment { view: &with_movers, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }), stencil_ops: None };
            let mut unused = attach(&live.no_tint, 1.0);
            if let Some(c) = &mut unused { c.ops.store = wgpu::StoreOp::Discard }
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor { color_attachments: &[unused], depth_stencil_attachment: Some(depth), ..Default::default() });
            self.movers.draw_first(&mut pass, &s.mover_sun, &bind, &moving, &self.indices.0);
        }
        {
            let mut color = attach(&screen.color, 0.0).unwrap();
            color.resolve_target = Some(&screen.flat);
            color.ops.store = wgpu::StoreOp::Discard;
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor { color_attachments: &[Some(color)], depth_stencil_attachment: deep(&screen.depth, 0.0), ..Default::default() });
            pass.set_bind_group(0, &bind, &[]);
            pass.set_vertex_buffer(1, places.slice(..));
            let far = |pass: &mut wgpu::RenderPass, p| {
                pass.set_pipeline(p);
                pass.draw(0..3, 0..1);
            };
            let [plain, mirrored] = &live.build;
            if look.studio {
                far(&mut pass, &live.far);
                if u.eye[1] > u.toward[3] {
                    build(&mut pass, mirrored, false);
                    build(&mut pass, mirrored, true);
                    far(&mut pass, &live.ground);
                }
                build(&mut pass, plain, false);
            } else {
                build(&mut pass, plain, false);
                self.movers.draw(&mut pass, &live.mover, &moving, &self.indices.0);
                far(&mut pass, &live.far);
            }
            if look.studio {
                self.movers.draw(&mut pass, &live.mover, &moving, &self.indices.0);
            }
            pass.set_vertex_buffer(1, places.slice(..));
            build(&mut pass, plain, true);
        }
        live.finish.run(d, &mut enc, &live.uniform, view(&screen.flat), &screen.bloom, &target.color);
        self.queue.submit([enc.finish()]);
        Ok(settling)
    }

    /// Corners that share a place and direction share their light, which saves most of the work.
    fn corners_to_bake(&self, scene: &Scene) -> Baked {
        let d = &self.device;
        let mut seen: FxHashMap<[u32; 4], u32> = FxHashMap::default();
        let mut list = vec![];
        let mut ids: Vec<u32> = self.sections.iter().flat_map(|s| &s.corners).map(|c| *seen.entry(*c).or_insert_with(|| {
            list.push(*c);
            list.len() as u32 - 1
        })).collect();
        ids.push(0);
        // The studio floor, one point per block or more apart under big builds.
        let (lo, size) = ((scene.lo * 16).as_vec3(), (scene.dim * 16).as_vec3());
        let apart = (size.x.max(size.z) / (GROUND - 1) as f32).max(1.0);
        let up = u32::from_le_bytes([0, 127, 0, 127]);
        let height = scene.bounds.0.y as f32 + 0.002;
        list.extend((0..GROUND * GROUND).map(|i| [(lo.x + (i % GROUND) as f32 * apart).to_bits(), height.to_bits(), (lo.z + (i / GROUND) as f32 * apart).to_bits(), up]));
        let buffer = |contents: &[u8]| d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents, usage: wgpu::BufferUsages::STORAGE });
        Baked {
            total: d.create_buffer(&wgpu::BufferDescriptor { label: None, size: list.len() as u64 * 16, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }),
            corners: buffer(bytemuck::cast_slice(&list)),
            ids: buffer(bytemuck::cast_slice(&ids)),
            count: list.len() as u32,
            ground: [0.0, 0.0, apart, GROUND as f32],
            look: None,
            revision: self.revision,
            samples: 0,
            done: 0,
        }
    }
}
