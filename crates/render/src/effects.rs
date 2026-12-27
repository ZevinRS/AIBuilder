//! Effects with shaders of their own, drawn over a finished picture: orbs, shields, beams, light on
//! what is around, and changes to the whole picture. They know how far away everything behind them is.
use crate::camera::Camera;
use crate::gpu::{COLOR, Renderer, Target};
use crate::movers::Copy;
use anyhow::{Result, bail};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Form {
    Orb,
    Box,
    /// Flat, and always facing the camera.
    Card,
    /// Flat, facing up.
    Ground,
    /// A tube along its own y.
    Beam,
    Screen,
    /// The surface of something that moves.
    Skin,
    /// Whatever surfaces are within reach.
    Around,
}

pub struct Effect {
    pub shader: usize,
    pub form: Form,
    /// Shapes reach from -1 to 1 before this.
    pub at: Mat4,
    pub color: [f32; 3],
    pub fade: f32,
    pub amounts: [f32; 4],
    pub time: f32,
    pub age: f32,
    pub left: f32,
    pub seed: f32,
    /// For a skin: the shapes and joints, as given to `set_movers`.
    pub skin: Vec<(usize, Copy)>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Fx {
    view_proj: [[f32; 4]; 4],
    inverse: [[f32; 4]; 4],
    model: [[f32; 4]; 4],
    back: [[f32; 4]; 4],
    eye: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    color: [f32; 4],
    amounts: [f32; 4],
    time: [f32; 4],
    size: [f32; 4],
}

pub(crate) struct Effects {
    layout: wgpu::BindGroupLayout,
    smooth: wgpu::Sampler,
    /// For shapes, and for skins.
    shaders: Vec<[wgpu::RenderPipeline; 2]>,
    /// The scene drawn once more for its depth, and the picture as it was.
    behind: Option<(Target, wgpu::Texture)>,
}

fn full(code: &str) -> String {
    [include_str!("effects.wgsl"), include_str!("mover.wgsl"), code].join("\n")
}

/// Says what is wrong with an effect's code, with line numbers of its own.
pub fn check_effect(code: &str) -> Result<()> {
    use wgpu::naga;
    if !code.contains("fn effect(") { bail!("it needs a function: fn effect(p: Pixel) -> vec4<f32>") }
    let before = full("").lines().count() as u32;
    let all = full(code);
    let say = |text: String, line: Option<u32>| match line.filter(|l| *l > before) {
        Some(l) => anyhow::anyhow!("line {}: {text}", l - before),
        None => anyhow::anyhow!("{text}"),
    };
    let module = naga::front::wgsl::parse_str(&all).map_err(|e| say(e.to_string(), e.location(&all).map(|l| l.line_number)))?;
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty()).validate(&module).map_err(|e| {
        let line = e.spans().last().map(|s| s.0.location(&all).line_number);
        let mut why = e.to_string();
        let mut cause = std::error::Error::source(e.as_inner());
        while let Some(c) = cause {
            why += &format!(": {c}");
            cause = c.source();
        }
        say(why, line)
    })?;
    Ok(())
}

impl Effects {
    fn new(d: &wgpu::Device) -> Effects {
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::VERTEX_FRAGMENT, ty, count: None };
        let texture = |sample_type| wgpu::BindingType::Texture { sample_type, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false };
        let layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[
            entry(0, wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }),
            entry(1, texture(wgpu::TextureSampleType::Float { filterable: true })),
            entry(2, texture(wgpu::TextureSampleType::Depth)),
            entry(3, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
        ] });
        let smooth = d.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        Effects { layout, smooth, shaders: vec![], behind: None }
    }
}

impl Renderer {
    /// Compiles an effect and returns its number.
    pub fn add_effect(&mut self, code: &str) -> Result<usize> {
        check_effect(code)?;
        let d = &self.device;
        let fx = self.effects.get_or_insert_with(|| Effects::new(d));
        // Endless loops are cut short by the module's own checks.
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(full(code).into()) });
        let make = |vs, skin: bool| {
            let groups = [Some(&fx.layout), Some(&self.movers.layout)];
            let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &groups[..1 + skin as usize], immediate_size: 0 });
            // Colour is added, after taking away what the effect covers.
            let part = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add };
            d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: Some(&layout),
                vertex: wgpu::VertexState { module: &module, entry_point: Some(vs), compilation_options: Default::default(), buffers: if skin { &crate::movers::BUFFERS } else { &[] } },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs_effect"), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: COLOR, blend: Some(wgpu::BlendState { color: part, alpha: part }), write_mask: wgpu::ColorWrites::COLOR })] }),
                multiview_mask: None,
                cache: None,
            })
        };
        fx.shaders.push([make("vs_shape", false), make("vs_skin", true)]);
        Ok(fx.shaders.len() - 1)
    }

    /// Draws effects over the picture in `target`, which must show the same moment from the same camera.
    pub fn draw_effects(&mut self, camera: &Camera, target: &Target, list: &[Effect]) -> Result<()> {
        let Some(mut fx) = self.effects.take().filter(|_| !list.is_empty()) else { return Ok(()) };
        let r = self.effects_over(&mut fx, camera, target, list);
        self.effects = Some(fx);
        r
    }

    fn effects_over(&self, fx: &mut Effects, camera: &Camera, target: &Target, list: &[Effect]) -> Result<()> {
        let d = &self.device;
        let (w, h) = (target.width, target.height);
        if fx.behind.as_ref().is_none_or(|b| (b.0.width, b.0.height) != (w, h)) {
            let copy = crate::shade::texture(d, w, h, 1, COLOR, wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING);
            fx.behind = Some((self.target(w, h), copy));
        }
        let (deep, before) = fx.behind.as_ref().unwrap();
        self.draw(camera, deep, [0.0; 3], false)?;
        let view_proj = camera.matrix(w as f32 / h as f32);
        let way = (camera.target - camera.eye).normalize_or(Vec3::NEG_Z);
        let right = way.cross(camera.up).normalize_or(Vec3::X);
        let up = right.cross(way);
        // The farthest first, and changes to the whole picture last.
        let mut order: Vec<(f32, &Effect)> = list.iter().map(|e| (if e.form == Form::Screen { -1.0 } else { e.at.w_axis.truncate().distance(camera.eye) }, e)).collect();
        order.sort_by(|a, b| b.0.total_cmp(&a.0));
        let moving = self.movers.bind(d);
        let (color, depth) = (target.color.create_view(&Default::default()), deep.depth.create_view(&Default::default()));
        let before_view = before.create_view(&Default::default());
        let mut enc = d.create_command_encoder(&Default::default());
        for (i, (_, e)) in order.iter().enumerate() {
            // Each change to the whole picture sees what came before it.
            if i == 0 || e.form == Form::Screen {
                enc.copy_texture_to_texture(target.color.as_image_copy(), before.as_image_copy(), wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 });
            }
            let back = e.at.inverse();
            let local = back.transform_point3(camera.eye);
            let inside = match e.form { Form::Box => local.abs().max_element() < 1.02, _ => local.length() < 1.03 };
            let form = e.form as u32 as f32;
            let u = Fx {
                view_proj: view_proj.to_cols_array_2d(),
                inverse: view_proj.inverse().to_cols_array_2d(),
                model: e.at.to_cols_array_2d(),
                back: back.to_cols_array_2d(),
                eye: camera.eye.extend(inside as u8 as f32).to_array(),
                right: right.extend(0.0).to_array(),
                up: up.extend(0.0).to_array(),
                color: [e.color[0], e.color[1], e.color[2], e.fade],
                amounts: e.amounts,
                time: [e.time, e.age, e.left, form],
                size: [w as f32, h as f32, e.seed, e.at.x_axis.truncate().length()],
            };
            let u = d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::bytes_of(&u), usage: wgpu::BufferUsages::UNIFORM });
            let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
            let bind = d.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &fx.layout, entries: &[
                entry(0, u.as_entire_binding()),
                entry(1, wgpu::BindingResource::TextureView(&before_view)),
                entry(2, wgpu::BindingResource::TextureView(&depth)),
                entry(3, wgpu::BindingResource::Sampler(&fx.smooth)),
            ] });
            let copies: Vec<Copy> = e.skin.iter().map(|s| s.1).collect();
            let copies = (!copies.is_empty()).then(|| d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&copies), usage: wgpu::BufferUsages::VERTEX }));
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &color, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } })],
                ..Default::default()
            });
            pass.set_bind_group(0, &bind, &[]);
            let [shape, skin] = &fx.shaders[e.shader];
            if e.form == Form::Skin {
                let Some(copies) = &copies else { continue };
                pass.set_pipeline(skin);
                pass.set_bind_group(1, &moving, &[]);
                pass.set_index_buffer(self.indices.0.slice(..), wgpu::IndexFormat::Uint32);
                pass.set_vertex_buffer(1, copies.slice(..));
                for (k, (s, _)) in e.skin.iter().enumerate() {
                    let (corners, n) = self.movers.shape(*s);
                    pass.set_vertex_buffer(0, corners.slice(..));
                    pass.draw_indexed(0..n, 0, k as u32..k as u32 + 1);
                }
            } else {
                pass.set_pipeline(shape);
                let corners = match e.form { Form::Orb | Form::Around => 32 * 16 * 6, Form::Box => 36, Form::Beam => 24 * 6, _ => 6 };
                pass.draw(0..corners, 0..1);
            }
        }
        self.queue.submit([enc.finish()]);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mistakes_are_explained_with_their_own_line() {
        check_effect("fn effect(p: Pixel) -> vec4<f32> { return glow(p.color * clouds(p.place + p.time)); }").unwrap();
        let e = check_effect("fn effect(p: Pixel) -> vec4<f32> {\n    let a = 1.0;\n    return glow(p.nothing);\n}").unwrap_err().to_string();
        assert!(e.starts_with("line 3"), "{e}");
        let e = check_effect("fn effect(p: Pixel) -> vec4<f32> {\n    return p.color;\n}").unwrap_err().to_string();
        assert!(e.contains("line"), "{e}");
    }

    #[test]
    fn every_form_draws() {
        let Ok(mut r) = Renderer::new() else { return };
        r.sync_atlas(&mut aib_assets::Atlas::new());
        let n = r.add_effect("fn effect(p: Pixel) -> vec4<f32> { return cover(vec3<f32>(1.0, 0.0, 0.0), 1.0); }").unwrap();
        let c = Camera { eye: Vec3::new(0.0, 2.0, 6.0), target: Vec3::ZERO, up: Vec3::Y, projection: crate::camera::Projection::Perspective { fov: 60.0 } };
        for (form, least) in [(Form::Orb, 200), (Form::Box, 300), (Form::Card, 200), (Form::Ground, 60), (Form::Beam, 150), (Form::Screen, 64 * 64)] {
            let t = r.target(64, 64);
            r.draw(&c, &t, [0.0; 3], false).unwrap();
            r.draw_effects(&c, &t, &[Effect { shader: n, form, at: Mat4::IDENTITY, color: [1.0; 3], fade: 1.0, amounts: [0.0; 4], time: 0.0, age: 0.0, left: 1.0, seed: 0.0, skin: vec![] }]).unwrap();
            let red = r.picture(&t).unwrap().pixels().filter(|p| p.0[0] > 250 && p.0[1] == 0).count();
            assert!(red >= least, "{form:?} covers {red}");
        }
    }
}
