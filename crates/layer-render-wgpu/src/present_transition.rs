use std::sync::Arc;
use crate::{PipelineDevice, SdrSurfaceColor, Uploads, GpuRasterError, Deferred, residency::Tier};

pub(crate) struct Charge { charge: Option<crate::residency::Charge>, memory: Option<layer_core::MemoryOwner>, retiring: std::sync::OnceLock<crate::residency::Hold> }
impl Charge {
    pub(crate) fn new(bytes:u64,tier:&Arc<Tier>,memory:Option<layer_core::MemoryOwner>)->Self {
        let charge=Self::detached(tier.charge(bytes),memory);report(charge.memory.as_ref(),tier);charge
    }
    pub(crate) fn detached(charge:crate::residency::Charge,memory:Option<layer_core::MemoryOwner>)->Self {Self {charge:Some(charge),memory,retiring:Default::default()}}
    #[cfg(not(target_arch="wasm32"))]
    pub(crate) fn report(&self) {if let Some(charge)=&self.charge {report(self.memory.as_ref(),charge.tier());}}
}
pub(crate) struct Shown(Arc<Charge>);
impl Drop for Shown {
    fn drop(&mut self) {
        if Arc::strong_count(&self.0)>1 && let Some(charge)=&self.0.charge {let _=self.0.retiring.set(charge.tier().heap().retire());}
    }
}
fn report(memory:Option<&layer_core::MemoryOwner>,tier:&Tier) {
    if let Some(memory)=memory {
        memory.report_pinned_gpu(tier.total());
    }
}
impl Drop for Charge {
    fn drop(&mut self) {
        let charge=self.charge.take().unwrap();let tier=charge.tier().clone();drop(charge);report(self.memory.as_ref(),&tier);
    }
}
#[derive(Clone)]
pub struct HeldCanvas {
    pub(crate) document: Option<layer_core::PortableId>,
    pub(crate) canvas: Option<wgpu::TextureView>,
    pub(crate) navigator: Option<(wgpu::TextureView, crate::pixel_rect::PixelRect)>,
    pub(crate) size: [u32; 2],
    pub(crate) papers: [crate::backdrop_blur::HeldPaperLayer; crate::backdrop_blur::MAX_HELD_PAPERS],
    pub(crate) paper_count: usize,
    pub(crate) quarter_turns: u32,
    pub(crate) generation: u64,
    pub(crate) crossfade_distinct: bool,
    pub(crate) format: wgpu::TextureFormat,
    pub(crate) encoding: SdrSurfaceColor,
    pub(crate) device: wgpu::Device,
    pub(crate) shown: Arc<Shown>,
}
impl HeldCanvas {
    pub(crate) fn capture(encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, draw: impl FnOnce(&mut wgpu::RenderPass<'_>)) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label:Some("capture held canvas"),color_attachments:&[Some(wgpu::RenderPassColorAttachment {
                view:target,depth_slice:None,resolve_target:None,ops:wgpu::Operations {
                    load:wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),store:wgpu::StoreOp::Store}})],
            depth_stencil_attachment:None,timestamp_writes:None,occlusion_query_set:None,multiview_mask:None});
        draw(&mut pass);
    }
    pub(crate) fn texture(device: &PipelineDevice, size: [u32; 2], format: wgpu::TextureFormat) -> wgpu::TextureView {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("held canvas"), size: wgpu::Extent3d {width:size[0],height:size[1],depth_or_array_layers:1},
            mip_level_count:1,sample_count:1,dimension:wgpu::TextureDimension::D2,format,
            usage:wgpu::TextureUsages::RENDER_ATTACHMENT|wgpu::TextureUsages::TEXTURE_BINDING|wgpu::TextureUsages::COPY_SRC|wgpu::TextureUsages::COPY_DST,view_formats:&[],
        }).create_view(&Default::default())
    }
    pub(crate) fn new(device: &PipelineDevice, size: [u32; 2], format: wgpu::TextureFormat, encoding: SdrSurfaceColor,
        document: Option<layer_core::PortableId>,
        canvas: Option<wgpu::TextureView>, navigator: Option<(wgpu::TextureView, crate::pixel_rect::PixelRect)>) -> Self {
        let bytes = canvas.iter().chain(navigator.iter().map(|(view,_)| view)).map(|view| crate::texture_bytes(view.texture())).sum();
        Self {
            document,
            canvas,
            navigator,
            size,
            papers: [crate::backdrop_blur::HeldPaperLayer {
                document_to_surface: [1., 0., 0., 1., 0., 0.],
                document_extent: [0, 0],
                weight: 1.0,
            }; crate::backdrop_blur::MAX_HELD_PAPERS],
            paper_count: 1,
            quarter_turns: 0,
            generation: 0,
            crossfade_distinct: false,
            format,
            encoding,
            device: (**device).clone(),
            shown: Arc::new(Shown(Arc::new(Charge::new(bytes, &device.transient_display, device.transient_memory.clone())))),
        }
    }
    pub(crate) fn with_blended_papers(
        mut self,
        layers: [crate::backdrop_blur::HeldPaperLayer; crate::backdrop_blur::MAX_HELD_PAPERS],
        count: usize,
        quarter_turns: u32,
        generation: u64,
    ) -> Self {
        self.papers = layers;
        self.paper_count = count.clamp(1, crate::backdrop_blur::MAX_HELD_PAPERS);
        self.quarter_turns = quarter_turns;
        self.generation = generation;
        self
    }
    pub(crate) fn combine_papers(
        current_transform: [f32; 6],
        current_extent: [u32; 2],
        old: Option<&Self>,
        old_alpha: Option<f32>,
    ) -> ([crate::backdrop_blur::HeldPaperLayer; crate::backdrop_blur::MAX_HELD_PAPERS], usize) {
        use crate::backdrop_blur::{HeldPaperLayer, MAX_HELD_PAPERS};
        let alpha = old_alpha.unwrap_or(0.0).clamp(0.0, 1.0);
        if alpha >= 1.0 && let Some(prev) = old {
            return (prev.papers, prev.paper_count.clamp(1, MAX_HELD_PAPERS));
        }
        let mut combined = Vec::with_capacity(MAX_HELD_PAPERS + 1);
        if 1.0 - alpha > 0.0 {
            combined.push(HeldPaperLayer {
                document_to_surface: current_transform,
                document_extent: current_extent,
                weight: 1.0 - alpha,
            });
        }
        if alpha > 0.0 && let Some(prev) = old {
            for layer in &prev.papers[..prev.paper_count.min(MAX_HELD_PAPERS)] {
                let w = layer.weight * alpha;
                if w <= 0.0 {
                    continue;
                }
                if let Some(existing) = combined.iter_mut().find(|entry| {
                    entry.document_to_surface == layer.document_to_surface
                        && entry.document_extent == layer.document_extent
                }) {
                    existing.weight += w;
                } else {
                    combined.push(HeldPaperLayer { weight: w, ..*layer });
                }
            }
        }
        if combined.is_empty() {
            combined.push(HeldPaperLayer {
                document_to_surface: current_transform,
                document_extent: current_extent,
                weight: 1.0,
            });
        }
        combined.sort_by(|a, b| b.weight.total_cmp(&a.weight));
        combined.truncate(MAX_HELD_PAPERS);
        let sum: f32 = combined.iter().map(|entry| entry.weight).sum();
        if sum > 0.0 {
            for entry in &mut combined {
                entry.weight /= sum;
            }
        }
        let mut out = [HeldPaperLayer::default(); MAX_HELD_PAPERS];
        let count = combined.len().min(MAX_HELD_PAPERS);
        for (dst, src) in out.iter_mut().zip(combined.into_iter().take(count)) {
            *dst = src;
        }
        (out, count)
    }
    pub(crate) fn paper_layers(&self) -> &[crate::backdrop_blur::HeldPaperLayer] {
        &self.papers[..self.paper_count.min(crate::backdrop_blur::MAX_HELD_PAPERS)]
    }
    pub fn with_crossfade_distinct(mut self, enabled: bool) -> Self {
        self.crossfade_distinct = enabled;
        self
    }
    pub fn canvas_texture(&self) -> Option<wgpu::Texture> {
        self.canvas.as_ref().map(|view| view.texture().clone())
    }
    pub(crate) fn covers(&self, document: Option<(u64, layer_core::PortableId)>, showing: bool) -> bool {
        !showing || self.crossfade_distinct || self.document.is_none_or(|held| document.is_some_and(|(_, current)| current == held))
    }
    pub(crate) fn compatible(&self, device:&PipelineDevice,size:[u32;2],format:wgpu::TextureFormat,encoding:SdrSurfaceColor,quarter_turns:u32,min_generation:u64)->bool {
        self.device == **device && self.size == size && self.format == format && self.encoding == encoding && self.quarter_turns == quarter_turns && self.generation >= min_generation
    }
    pub(crate) fn retain_until_complete(&self, device:&PipelineDevice, encoder:&wgpu::CommandEncoder) {
        let retained = self.shown.0.clone();
        #[cfg(not(target_arch = "wasm32"))]
        let retained = device.retirement(retained);
        device.on_encoder_done(encoder,move || {#[cfg(not(target_arch="wasm32"))] retained.complete();#[cfg(target_arch="wasm32")] drop(retained);});
    }
}

pub(crate) struct TransitionRecipes {
    pub layout:crate::bindings::Layout,
    pub pipeline:Deferred<wgpu::RenderPipeline>,
}
impl TransitionRecipes {
    pub fn new(device:&PipelineDevice,format:wgpu::TextureFormat)->Self {
        let layout=crate::bindings::layout(device,"held canvas bindings",&[
            crate::bindings::texture_of(0,wgpu::ShaderStages::FRAGMENT,wgpu::TextureSampleType::Float {filterable:false},wgpu::TextureViewDimension::D2),
            crate::bindings::buffer(1,wgpu::ShaderStages::FRAGMENT,wgpu::BufferBindingType::Uniform,true,wgpu::BufferSize::new(16)),
        ]);
        let pipeline_layout=device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {label:Some("held canvas"),bind_group_layouts:&[Some(&layout)],immediate_size:0});
        let shader=device.create_shader_module(wgpu::ShaderModuleDescriptor {label:Some("held canvas"),source:wgpu::ShaderSource::Wgsl(SHADER.into())});
        let pipeline=crate::present::surface_pipeline(device,"held canvas",&pipeline_layout,&shader,["vs","fs"],None,format,Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING));
        Self {layout,pipeline}
    }
}
pub(crate) struct TransitionDraw {
    canvas: Option<wgpu::BindGroup>,
    navigator: Option<wgpu::BindGroup>,
    origin: [f32; 2],
    uniform: wgpu::Buffer,
    fade: Option<(layer_render::CanvasFade, f32)>,
    sharp_fade: Option<(Option<f32>, [f32; 2])>,
}
impl TransitionDraw {
    pub fn new(device:&PipelineDevice,recipes:&TransitionRecipes,held:&HeldCanvas)->Self {
        let uniform=device.create_buffer(&wgpu::BufferDescriptor {label:Some("held canvas fade"),size:784,usage:wgpu::BufferUsages::UNIFORM|wgpu::BufferUsages::COPY_DST,mapped_at_creation:false});
        let group=|view: &wgpu::TextureView| device.create_bind_group(&wgpu::BindGroupDescriptor {label:Some("held canvas"),layout:&recipes.layout,entries:&[
            wgpu::BindGroupEntry {binding:0,resource:wgpu::BindingResource::TextureView(view)},
            wgpu::BindGroupEntry {binding:1,resource:wgpu::BindingResource::Buffer(wgpu::BufferBinding {buffer:&uniform,offset:0,size:wgpu::BufferSize::new(16)})},
        ]});
        Self {canvas:held.canvas.as_ref().map(group),navigator:held.navigator.as_ref().map(|(view,_)|group(view)),
            origin:held.navigator.as_ref().map_or([0.;2],|(_,rect)|[rect.min_x() as f32,rect.min_y() as f32]),uniform,fade:None,sharp_fade:None}
    }
    pub fn invalidate(&mut self) {
        self.fade = None;
        self.sharp_fade = None;
    }
    pub fn update(&mut self,uploads:&mut Uploads,encoder:&mut wgpu::CommandEncoder,fade:layer_render::CanvasFade,backdrop_margin:f32)->Result<(),GpuRasterError> {
        if self.fade==Some((fade, backdrop_margin)) {return Ok(());}
        for (offset,alpha,footprint,origin) in [(0,fade.drawing,1.,[0.;2]),(256,fade.drawing,4.,[backdrop_margin;2]),(512,fade.navigator,1.,self.origin)] {
            let values=[alpha.unwrap_or(0.).clamp(0.,1.),footprint,origin[0],origin[1]];
            let bytes: [u8;16] = std::array::from_fn(|i| values[i/4].to_ne_bytes()[i%4]);
            uploads.write_at(encoder,&self.uniform,offset,&bytes)?;
        }
        self.fade=Some((fade, backdrop_margin));Ok(())
    }
    pub fn update_sharp(&mut self,uploads:&mut Uploads,encoder:&mut wgpu::CommandEncoder,fade:layer_render::CanvasFade,strip_origin:[f32;2])->Result<(),GpuRasterError> {
        if self.sharp_fade==Some((fade.drawing, strip_origin)) {return Ok(());}
        let values=[fade.drawing.unwrap_or(0.).clamp(0.,1.),1.,-strip_origin[0],-strip_origin[1]];
        let bytes: [u8;16] = std::array::from_fn(|i| values[i/4].to_ne_bytes()[i%4]);
        uploads.write_at(encoder,&self.uniform,768,&bytes)?;
        self.sharp_fade=Some((fade.drawing, strip_origin));Ok(())
    }
    pub fn draw(&self,recipes:&TransitionRecipes,pass:&mut wgpu::RenderPass<'_>,slot:u32) {
        let Some(group)=(if slot==2 {&self.navigator}else{&self.canvas}) else {return;};
        pass.set_pipeline(&recipes.pipeline);pass.set_bind_group(0,group,&[slot*256]);pass.draw(0..3,0..1);
    }
}
pub(crate) const SHADER:&str=r#"
struct Uniform {alpha:f32, footprint:f32, origin:vec2<f32>}
@group(0) @binding(0) var held:texture_2d<f32>;
@group(0) @binding(1) var<uniform> fade:Uniform;
@vertex fn vs(@builtin(vertex_index) index:u32)->@builtin(position) vec4<f32> {
    let p=array<vec2<f32>,3>(vec2(-1.,-1.),vec2(3.,-1.),vec2(-1.,3.));
    return vec4(p[index],0.,1.);
}
@fragment fn fs(@builtin(position) position:vec4<f32>)->@location(0) vec4<f32> {
    let pixel=clamp(vec2<i32>(position.xy*fade.footprint)-vec2<i32>(fade.origin),vec2(0),vec2<i32>(textureDimensions(held))-vec2(1));
    return textureLoad(held,pixel,0)*fade.alpha;
}
"#;

#[cfg(test)]
#[path = "present_transition_tests.rs"]
mod tests;
