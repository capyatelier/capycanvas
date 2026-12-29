use crate::pipeline_host::{PipelineHost, PipelineSlot};
use crate::{PassTarget, SurfaceColorSpace, UiRenderer};
use ctk_scene::PixelRect;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ChromeWorkingSpace {
    #[default]
    Srgb,
    ExtendedSrgb,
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

    pub(crate) fn surface_color(self) -> SurfaceColorSpace {
        match self {
            Self::Srgb => SurfaceColorSpace::Srgb,
            Self::ExtendedSrgb => SurfaceColorSpace::ExtendedSrgb,
            Self::Rec2100Pq => SurfaceColorSpace::Bt2100Pq,
        }
    }
}

pub struct SurfaceComposition {
    format: wgpu::TextureFormat,
    renderer_format: wgpu::TextureFormat,
    space: ChromeWorkingSpace,
    output: ChromeOutput,
    quarter_turns: u32,
    resolve: Option<ColorResolve>,
    cross_fade: Option<CrossFade>,
    changed: bool,
}

pub fn rotate_to_buffer(rect: PixelRect, logical: [u32; 2], quarter_turns: u32) -> PixelRect {
    let PixelRect { x, y, width, height } = rect;
    let [w, h] = logical;
    let (x, y, width, height) = match quarter_turns % 4 {
        1 => (h.saturating_sub(y + height), x, height, width),
        2 => (w.saturating_sub(x + width), h.saturating_sub(y + height), width, height),
        3 => (y, w.saturating_sub(x + width), height, width),
        _ => (x, y, width, height),
    };
    PixelRect { x, y, width, height }
}

impl SurfaceComposition {
    pub fn new(format: wgpu::TextureFormat) -> Self {
        Self { format, renderer_format: format, space: ChromeWorkingSpace::Srgb, output: ChromeOutput::default(), quarter_turns: 0, resolve: None, cross_fade: None, changed: false }
    }

    pub fn set_rotation(&mut self, quarter_turns: u32) -> bool {
        let quarter_turns = quarter_turns % 4;
        if self.quarter_turns == quarter_turns { return false; }
        self.quarter_turns = quarter_turns;
        self.resolve = None;
        self.changed = true;
        true
    }

    pub fn quarter_turns(&self) -> u32 { self.quarter_turns }

    pub fn reopen(&mut self) {
        self.resolve = None;
        self.cross_fade = None;
        self.changed = true;
    }

    pub fn space(&self) -> ChromeWorkingSpace { self.space }

    pub fn target_format(&self) -> wgpu::TextureFormat {
        if self.space == ChromeWorkingSpace::ExtendedSrgb { wgpu::TextureFormat::Rgba16Float } else { self.format }
    }

    fn working_format(&self) -> wgpu::TextureFormat {
        if self.space == ChromeWorkingSpace::Srgb { self.renderer_format } else { wgpu::TextureFormat::Rgba16Float }
    }

    pub fn set_color_policy(&mut self, space: ChromeWorkingSpace, output: ChromeOutput) -> bool {
        let output = if space.encodes(output) { output } else { ChromeOutput::default() };
        if self.space == space && self.output == output { return false; }
        self.space = space;
        self.output = output;
        self.resolve = None;
        self.cross_fade = None;
        self.changed = true;
        true
    }

    pub(crate) fn needs_full_redraw(&self, extent: [u32; 2]) -> bool {
        self.changed || self.fading() || (self.resolves() &&
            self.resolve.as_ref().and_then(|resolve| resolve.working.as_ref()).is_none_or(|(view, _)| {
                [view.texture().width(), view.texture().height()] != extent
            }))
    }

    fn fading(&self) -> bool {
        self.cross_fade.as_ref().is_some_and(|fade| fade.outgoing.is_some())
    }

    pub(crate) fn outgoing_target(&mut self, device: &wgpu::Device, host: &PipelineHost, extent: [u32; 2]) -> wgpu::TextureView {
        let format = self.working_format();
        let fade = self.cross_fade.get_or_insert_with(|| CrossFade::new(device, host, format));
        let size = wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 };
        let (view, group) = fade.pipeline.binding(device, "UI outgoing frame", size, format);
        fade.outgoing = Some((view.clone(), group));
        fade.opacity = 1.0;
        view
    }

    pub fn fade_outgoing(&mut self, opacity: Option<f32>) {
        let Some(fade) = self.cross_fade.as_mut().filter(|fade| fade.outgoing.is_some()) else { return };
        match opacity {
            Some(opacity) => fade.opacity = opacity,
            None => {
                fade.outgoing = None;
                self.changed = true;
            }
        }
    }

    fn resolves(&self) -> bool {
        self.space == ChromeWorkingSpace::Rec2100Pq || self.quarter_turns != 0 || self.renderer_format != self.target_format()
    }

    pub fn select(&mut self, renderer: &mut UiRenderer, device: &wgpu::Device) {
        renderer.select_working_space(device, self.space);
        self.renderer_format = renderer.pipeline_format();
        if self.resolves() && self.resolve.is_none() {
            let pq = self.space == ChromeWorkingSpace::Rec2100Pq;
            self.resolve = Some(ColorResolve::new(device, renderer.pipeline_host(), self.target_format(), self.working_format(), self.output, pq, self.quarter_turns));
        }
    }

    pub fn encode(&mut self, renderer: &UiRenderer, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder,
        target: PassTarget<'_>, timestamps: Option<wgpu::RenderPassTimestampWrites<'_>>,
    ) -> u32 {
        self.encode_layer(renderer, device, encoder, target, timestamps, true)
    }

    pub(crate) fn encode_layer(&mut self, renderer: &UiRenderer, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder,
        target: PassTarget<'_>, timestamps: Option<wgpu::RenderPassTimestampWrites<'_>>, apply_fade: bool,
    ) -> u32 {
        self.changed = false;
        if !self.resolves() {
            let draws = renderer.encode_pass(encoder, target, timestamps);
            return draws + if apply_fade { self.cross_fade.as_ref().map_or(0, |fade| fade.blend(encoder, target.view)) } else { 0 };
        }
        let (working_format, quarter_turns) = (self.working_format(), self.quarter_turns);
        let Some(resolve) = self.resolve.as_mut() else { return 0 };
        let buffer = target.view.texture().size();
        let extent = if quarter_turns % 2 == 1 {
            wgpu::Extent3d { width: buffer.height, height: buffer.width, ..buffer }
        } else {
            buffer
        };
        resolve.ensure_buffer(device, extent, working_format);
        let logical = [extent.width, extent.height];
        let (Some((view, group)), Some(pipeline)) = (resolve.working.as_ref(), resolve.pipeline.get()) else { return 0 };
        let draws = renderer.encode_pass(encoder, PassTarget { view, ..target }, timestamps)
            + if apply_fade { self.cross_fade.as_ref().map_or(0, |fade| fade.blend(encoder, view)) } else { 0 };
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
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, group, &[]);
        for &rect in target.redraw_rects {
            let PixelRect { x, y, width, height } = rotate_to_buffer(rect, logical, quarter_turns);
            if width == 0 || height == 0 { continue; }
            pass.set_scissor_rect(x, y, width, height);
            pass.draw(0..3, 0..1);
        }
        draws + target.redraw_rects.len() as u32
    }
}

struct ColorResolve {
    pipeline: TexelPipeline,
    working: Option<(wgpu::TextureView, wgpu::BindGroup)>,
}

impl ColorResolve {
    fn new(device: &wgpu::Device, host: &PipelineHost, target: wgpu::TextureFormat, working: wgpu::TextureFormat, output: ChromeOutput, pq: bool, quarter_turns: u32) -> Self {
        let source = crate::shaders::resolve_shader(target, working, output, pq, quarter_turns);
        Self { pipeline: TexelPipeline::new(device, host, "UI working color to surface", source, target, None), working: None }
    }

    fn ensure_buffer(&mut self, device: &wgpu::Device, size: wgpu::Extent3d, format: wgpu::TextureFormat) {
        if let Some((view, _)) = &self.working && view.texture().size() == size && view.texture().format() == format {
            return;
        }
        self.working = Some(self.pipeline.binding(device, "UI working color", size, format));
    }
}

const OUTGOING_BLEND: wgpu::BlendComponent = wgpu::BlendComponent {
    src_factor: wgpu::BlendFactor::Constant,
    dst_factor: wgpu::BlendFactor::OneMinusConstant,
    operation: wgpu::BlendOperation::Add,
};

struct CrossFade {
    pipeline: TexelPipeline,
    outgoing: Option<(wgpu::TextureView, wgpu::BindGroup)>,
    opacity: f32,
}

impl CrossFade {
    fn new(device: &wgpu::Device, host: &PipelineHost, format: wgpu::TextureFormat) -> Self {
        let source = crate::shaders::resolve_shader(format, format, ChromeOutput::default(), false, 0);
        let blend = wgpu::BlendState { color: OUTGOING_BLEND, alpha: OUTGOING_BLEND };
        Self { pipeline: TexelPipeline::new(device, host, "UI cross-fade", source, format, Some(blend)), outgoing: None, opacity: 1.0 }
    }

    fn blend(&self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) -> u32 {
        let (Some((view, group)), Some(pipeline)) = (&self.outgoing, self.pipeline.get()) else { return 0 };
        if view.texture().size() != target.texture().size() {
            return 0;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("UI cross-fade"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target, resolve_target: None, depth_slice: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        let opacity = f64::from(self.opacity);
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.set_blend_constant(wgpu::Color { r: opacity, g: opacity, b: opacity, a: opacity });
        pass.draw(0..3, 0..1);
        1
    }
}

#[derive(Clone)]
pub(crate) struct TexelPipeline {
    layout: wgpu::BindGroupLayout,
    slot: Arc<PipelineSlot>,
}

impl TexelPipeline {
    pub(crate) fn new(
        device: &wgpu::Device, host: &PipelineHost, label: &str, source: String, format: wgpu::TextureFormat, blend: Option<wgpu::BlendState>,
    ) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(label), bind_group_layouts: &[Some(&layout)], immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(source.into()) });
        let slot = Arc::<PipelineSlot>::default();
        slot.ensure(host, || host.compile(device, &wgpu::RenderPipelineDescriptor {
            label: Some(label), layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_main"), compilation_options: Default::default(), buffers: &[] },
            fragment: Some(wgpu::FragmentState {
                module: &shader, entry_point: Some("fs_main"), compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
            }),
            primitive: Default::default(), depth_stencil: None, multisample: Default::default(), multiview_mask: None, cache: None,
        }));
        Self { layout, slot }
    }

    pub(crate) fn get(&self) -> Option<&wgpu::RenderPipeline> {
        self.slot.get()
    }

    pub(crate) fn bind(&self, device: &wgpu::Device, label: &str, view: &wgpu::TextureView) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label), layout: &self.layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) }],
        })
    }

    fn binding(&self, device: &wgpu::Device, label: &str, size: wgpu::Extent3d, format: wgpu::TextureFormat) -> (wgpu::TextureView, wgpu::BindGroup) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label), size, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
            format, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let group = self.bind(device, label, &view);
        (view, group)
    }
}
