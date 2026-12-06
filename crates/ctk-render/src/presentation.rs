use crate::{BackdropBinding, PassTarget, UiRenderer};
use ctk_scene::PixelRect;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ChromeWorkingSpace {
    #[default]
    Srgb,
    Rec2100Pq,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum OutputPrimaries { #[default] Srgb, DisplayP3, Bt2020 }

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum OutputTransfer { #[default] Srgb, Gamma22, Gamma28 }

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ChromeOutput {
    pub primaries: OutputPrimaries,
    pub transfer: OutputTransfer,
}

impl ChromeWorkingSpace {
    pub fn encodes(self, output: ChromeOutput) -> bool {
        self == Self::Rec2100Pq || output == ChromeOutput::default()
    }
}

pub struct SurfaceComposition {
    format: wgpu::TextureFormat,
    space: ChromeWorkingSpace,
    output: ChromeOutput,
    resolve: Option<ColorResolve>,
    changed: bool,
}

impl SurfaceComposition {
    pub fn new(format: wgpu::TextureFormat) -> Self {
        Self { format, space: ChromeWorkingSpace::Srgb, output: ChromeOutput::default(), resolve: None, changed: false }
    }

    pub fn set_color_policy(&mut self, space: ChromeWorkingSpace, output: ChromeOutput) -> bool {
        let output = if space.encodes(output) { output } else { ChromeOutput::default() };
        if self.space == space && self.output == output { return false; }
        self.space = space;
        self.output = output;
        self.resolve = None;
        self.changed = true;
        true
    }

    pub(crate) fn needs_full_redraw(&self, extent: [u32; 2]) -> bool {
        self.changed || (self.space == ChromeWorkingSpace::Rec2100Pq &&
            self.resolve.as_ref().and_then(|resolve| resolve.working.as_ref()).is_none_or(|(view, _)| {
                [view.texture().width(), view.texture().height()] != extent
            }))
    }

    pub fn select(&self, renderer: &mut UiRenderer, device: &wgpu::Device) {
        renderer.select_working_space(device, self.space);
    }

    pub fn encode(&mut self, renderer: &UiRenderer, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder,
        target: PassTarget<'_>, backdrop: Option<BackdropBinding<'_>>, timestamps: Option<wgpu::RenderPassTimestampWrites<'_>>,
    ) -> u32 {
        self.changed = false;
        if self.space == ChromeWorkingSpace::Srgb {
            return renderer.encode_pass(device, encoder, target, backdrop, timestamps);
        }
        let resolve = self.resolve.get_or_insert_with(|| ColorResolve::new(device, self.format, self.output));
        let extent = target.view.texture().size();
        resolve.ensure_buffer(device, extent);
        let (view, group) = resolve.working.as_ref().unwrap();
        let draws = renderer.encode_pass(device, encoder, PassTarget { view, ..target }, backdrop, timestamps);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("UI color resolve"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target.view, resolve_target: None, depth_slice: None,
                ops: wgpu::Operations {
                    load: if target.is_full { wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT) } else { wgpu::LoadOp::Load },
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&resolve.pipeline);
        pass.set_bind_group(0, group, &[]);
        for &PixelRect { x, y, width, height } in target.redraw_rects {
            if width == 0 || height == 0 { continue; }
            pass.set_scissor_rect(x, y, width, height);
            pass.draw(0..3, 0..1);
        }
        draws + target.redraw_rects.len() as u32
    }
}

struct ColorResolve {
    pipeline: wgpu::RenderPipeline,
    working: Option<(wgpu::TextureView, wgpu::BindGroup)>,
}

impl ColorResolve {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat, output: ChromeOutput) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("UI working color to surface"),
            source: wgpu::ShaderSource::Wgsl(crate::shaders::resolve_pq_shader(format, output).into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("UI working color to surface"), layout: None,
            vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_main"), compilation_options: Default::default(), buffers: &[] },
            fragment: Some(wgpu::FragmentState {
                module: &shader, entry_point: Some("fs_main"), compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            }),
            primitive: Default::default(), depth_stencil: None, multisample: Default::default(), multiview_mask: None, cache: None,
        });
        Self { pipeline, working: None }
    }

    fn ensure_buffer(&mut self, device: &wgpu::Device, size: wgpu::Extent3d) {
        if let Some((view, _)) = &self.working && view.texture().size() == size {
            return;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("UI working color"), size, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("UI working color"), layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) }],
        });
        self.working = Some((view, group));
    }
}
