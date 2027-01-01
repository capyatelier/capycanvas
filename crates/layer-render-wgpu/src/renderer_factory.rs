use super::*;
use std::sync::{Mutex, OnceLock, atomic::{AtomicBool, Ordering}};

const MEMORY_SAMPLE_AGE: std::time::Duration = std::time::Duration::from_millis(500);
#[cfg(not(target_arch = "wasm32"))]
const HEADLESS_MEMORY_BYTES: u64 = 4 << 30;

#[cfg(target_arch = "wasm32")]
pub type RendererSetup = std::rc::Rc<dyn Fn(&mut WgpuRasterizer)>;
#[derive(Clone)]
pub struct RendererFactory(Arc<Factory>);
struct Factory {
    adapter: wgpu::Adapter,
    adapter_summary: Arc<layer_render::GpuAdapter>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    choices: Mutex<Vec<Arc<Choice>>>,
    shared: pipeline_device::DeviceRecipes,
    budget: layer_core::MemoryBudget,
    memory_device: layer_core::MemoryDevice,
    object_weights: Mutex<Option<Arc<object_network::Weights>>>,
    object_network_refused: AtomicBool,
    #[cfg(target_arch = "wasm32")]
    memory_summary: Mutex<Option<Arc<layer_render::MemoryBudgetSummary>>>,
    #[cfg(target_arch = "wasm32")]
    renderer_setup: Mutex<Option<RendererSetup>>,
    #[cfg(not(target_arch = "wasm32"))]
    memory: Mutex<std::sync::Weak<crate::memory_sample::MemorySampler>>,
    #[cfg(not(target_arch = "wasm32"))]
    fixed_memory: bool,
}
impl Drop for Factory {
    fn drop(&mut self) { self.budget.unregister_device(self.memory_device); }
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key { space: layer_core::color::RgbSpace, depth: layer_core::color::SampleDepth }
struct Choice { key: Key, device: PipelineDevice, recipes: OnceLock<Arc<Recipes>> }

impl RendererFactory {
    pub fn new(adapter: wgpu::Adapter, device: wgpu::Device, queue: wgpu::Queue) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        { Self::new_saved(adapter, device, queue, None) }
        #[cfg(target_arch = "wasm32")]
        { Self::with_device(adapter, &PipelineDevice::from(device), queue) }
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new_saved(adapter: wgpu::Adapter, device: wgpu::Device, queue: wgpu::Queue, saved: Option<Arc<SavedPipelines>>) -> Self {
        Self::with_device(adapter, &PipelineDevice::from(device).with_saved_pipelines(saved), queue)
    }
    pub(super) fn with_device(adapter: wgpu::Adapter, device: &PipelineDevice, queue: wgpu::Queue) -> Self {
        Self::in_budget(adapter, device, queue, layer_core::MemoryBudget::process(), None)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn headless(adapter: wgpu::Adapter, device: &PipelineDevice, queue: wgpu::Queue) -> Self {
        let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { override_bytes: Some(HEADLESS_MEMORY_BYTES), ..Default::default() });
        Self::in_budget(adapter, device, queue, budget, Some(layer_core::DeviceMemoryFacts { budget_bytes: Some(HEADLESS_MEMORY_BYTES), ..Default::default() }))
    }
    pub(super) fn in_budget(adapter: wgpu::Adapter, device: &PipelineDevice, queue: wgpu::Queue, budget: layer_core::MemoryBudget, fixed: Option<layer_core::DeviceMemoryFacts>) -> Self {
        #[cfg(not(target_arch="wasm32"))]
        device.bind_queue(&queue);
        let memory_device = budget.register_device(fixed.unwrap_or_else(|| {
            #[cfg(not(target_arch = "wasm32"))]
            { crate::display_memory::facts(device, crate::display_memory::usage(device)) }
            #[cfg(target_arch = "wasm32")]
            { layer_core::DeviceMemoryFacts { unified: true, ..Default::default() } }
        }));
        let adapter_info = adapter.get_info();
        let mut shared = pipeline_device::DeviceRecipes::from(device);
        shared.watercolor_carry = crate::watercolor::carry_variant_for_adapter(&adapter_info);
        shared.transient_memory = Some(budget.register_owner(layer_core::MemoryOwnerKind::Other, layer_core::MemoryClass::Pinned, Some(memory_device)));
        Self(Arc::new(Factory { adapter_summary: Arc::new(adapter_summary(&adapter_info)), adapter, device: (**device).clone(), queue, choices: Default::default(), shared, budget, memory_device, object_weights: Mutex::new(None), object_network_refused: AtomicBool::new(false),
            #[cfg(target_arch = "wasm32")] memory_summary: Default::default(),
            #[cfg(target_arch = "wasm32")] renderer_setup: Default::default(),
            #[cfg(not(target_arch = "wasm32"))] memory: Default::default(),
            #[cfg(not(target_arch = "wasm32"))] fixed_memory: fixed.is_some() }))
    }
    pub(super) fn pipeline_device(&self, color: layer_core::color::DocumentColor) -> PipelineDevice {
        PipelineDevice::from(self.device().clone()).with_device_recipes(&self.0.shared)
            .with_working_space(color.space).with_depth(color.depth)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn retire_device_services(self) -> std::io::Result<()> {
        crate::compile::retire_device_services(self.0.shared.poll_binding(), self)
    }
    #[cfg(target_arch = "wasm32")]
    pub fn retire_device_services(self) -> std::io::Result<()> { Ok(()) }
    #[cfg(target_arch = "wasm32")]
    pub fn set_renderer_setup(&self, setup: RendererSetup) {
        *self.0.renderer_setup.lock().unwrap() = Some(setup);
    }
    #[cfg(target_arch = "wasm32")]
    pub(super) fn renderer_setup(&self) -> Option<RendererSetup> {
        self.0.renderer_setup.lock().unwrap().clone()
    }
    pub fn adapter(&self) -> &wgpu::Adapter { &self.0.adapter }
    pub(super) fn adapter_summary(&self) -> Arc<layer_render::GpuAdapter> { self.0.adapter_summary.clone() }
    pub(super) fn object_weights_loaded(&self) -> bool {
        self.0.object_weights.lock().unwrap().is_some()
    }
    pub(super) fn object_weights(&self) -> Option<Arc<object_network::Weights>> {
        self.0.object_weights.lock().unwrap().clone()
    }
    pub(super) fn load_object_weights(&self, bytes: &[u8]) -> Result<(), GpuRasterError> {
        let loaded = object_network::Weights::from_bytes(&self.0.device, bytes)?;
        *self.0.object_weights.lock().unwrap() = Some(loaded);
        Ok(())
    }
    pub(super) fn snap_working_bytes(&self) -> u64 {
        let eb = if self.0.device.features().contains(wgpu::Features::SHADER_F16) { 2 } else { 4 };
        let weights_bytes = self.0.object_weights.lock().unwrap().as_ref().map(|w| w.buffer_bytes());
        object_network::snap_working_bytes(eb, weights_bytes)
    }
    pub(super) fn refuse_object_network(&self) { self.0.object_network_refused.store(true, Ordering::Release); }
    pub fn snap_selection_available(&self, extent: [u32; 2]) -> bool {
        if self.0.adapter.get_info().backend == wgpu::Backend::Gl
            || self.0.object_network_refused.load(Ordering::Acquire) {
            return false;
        }
        let limits = self.0.device.limits();
        if !object_network::snap_fits(extent, &limits) {
            return false;
        }
        self.0.budget.ram_limit_bytes() >= self.snap_working_bytes()
    }
    pub fn device(&self) -> &wgpu::Device { &self.0.device }
    pub fn on_device_lost(&self) -> impl Fn(String) + Send + Sync + 'static { let loss = self.0.shared.loss.clone(); move |message| loss.report(message) }
    pub fn memory_device(&self) -> layer_core::MemoryDevice { self.0.memory_device }
    pub fn queue(&self) -> &wgpu::Queue { &self.0.queue }
    pub fn submit(&self,commands:impl IntoIterator<Item=wgpu::CommandBuffer>)->Option<wgpu::SubmissionIndex> {
        self.pipeline_device(Default::default()).submit(self.queue(),commands)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn memory_samples(&self) -> Arc<crate::memory_sample::MemorySampler> {
        let mut cached=self.0.memory.lock().unwrap();
        if let Some(memory)=cached.upgrade() { return memory; }
        let (budget,device)=(self.0.budget.clone(),self.0.memory_device);
        let memory=Arc::new(if self.0.fixed_memory {crate::memory_sample::MemorySampler::of_budget(budget,device)}
            else {crate::memory_sample::MemorySampler::new(self.device().clone(),budget,device)});
        *cached=Arc::downgrade(&memory);
        memory
    }
    pub(super) fn memory_snapshot(&self) -> Option<layer_render::MemorySnapshot> {
        #[cfg(not(target_arch = "wasm32"))]
        { self.0.memory.lock().unwrap().upgrade().and_then(|memory| memory.snapshot()) }
        #[cfg(target_arch = "wasm32")]
        None
    }
    pub(super) fn memory_budget(&self) -> &layer_core::MemoryBudget { &self.0.budget }
    pub(super) fn device_memory_limit(&self)->Option<u64> {
        self.0.budget.snapshot().devices.into_iter().find(|device|device.device==self.0.memory_device)
            .map(|device|device.limit_bytes).filter(|limit|*limit!=0)
    }
    pub(super) fn unified_memory(&self)->bool {self.0.budget.snapshot().devices.iter().any(|device|device.device==self.0.memory_device && device.unified)}
    pub(super) fn memory_owner(&self, kind: layer_core::MemoryOwnerKind) -> layer_core::MemoryOwner {
        self.memory_owner_in(kind,layer_core::MemoryClass::Visible)
    }
    pub(super) fn memory_owner_in(&self,kind:layer_core::MemoryOwnerKind,class:layer_core::MemoryClass)->layer_core::MemoryOwner {
        self.0.budget.register_owner(kind,class,Some(self.0.memory_device))
    }
    pub(super) fn budget_snapshot(&self) -> Option<Arc<layer_render::MemoryBudgetSummary>> {
        let fresh = |summary: &Option<Arc<layer_render::MemoryBudgetSummary>>| summary.as_ref().is_some_and(|summary| summary.sampled_at.elapsed() < MEMORY_SAMPLE_AGE);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let memory = self.0.memory.lock().unwrap().upgrade()?;
            let summary = memory.budget_snapshot();
            if !fresh(&summary) {
                #[cfg(test)] crate::test_support::PassCounts {memory_updates:1,..Default::default()}.record();
                memory.request_update();
            }
            summary
        }
        #[cfg(target_arch = "wasm32")]
        {
            let mut summary = self.0.memory_summary.try_lock().ok()?;
            if !fresh(&summary) {
                self.0.budget.flush_reports();
                *summary = Some(Arc::new(layer_render::MemoryBudgetSummary::new(&self.0.budget.snapshot(), self.0.memory_device)));
            }
            summary.clone()
        }
    }
    pub fn rasterizer(&self, color: layer_core::color::DocumentColor) -> Result<Box<WgpuRasterizer>, GpuRasterError> {
        let device = self.pipeline_device(color);
        WgpuRasterizer::native_staged_on_factory(self.clone(), device, color)
    }
    pub(super) fn resources(&self, requested: &PipelineDevice) -> (PipelineDevice, Arc<Recipes>) {
        let key = Key { space: requested.working_space(), depth: requested.depth() };
        let choice = {
            let mut choices = self.0.choices.lock().unwrap();
            if let Some(choice) = choices.iter().find(|choice| choice.key == key) { choice.clone() }
            else {
                let device = self.pipeline_device(layer_core::color::DocumentColor { space: key.space, depth: key.depth });
                let choice = Arc::new(Choice { key, device, recipes: OnceLock::new() });
                choices.push(choice.clone()); choice
            }
        };
        let recipes = choice.recipes.get_or_init(|| Arc::new(Recipes::new(&choice.device))).clone();
        (requested.with_recipes(&choice.device), recipes)
    }
}

struct SurfaceChoice {
    format: wgpu::TextureFormat,
    color: SdrSurfaceColor,
    recipes: OnceLock<Arc<present::Recipes>>,
}

pub(super) struct Recipes {
    pub sampler: wgpu::Sampler,
    pub brush_sampler: wgpu::Sampler,
    pub brush_clamp_v_sampler: wgpu::Sampler,
    pub style_layout: crate::bindings::Layout,
    pub float_texture_layout: crate::bindings::Layout,
    pub advanced_texture_layout: crate::bindings::Layout,
    pub target_layout: crate::bindings::Layout,
    pub material_layout: crate::bindings::Layout,
    pub watercolor_layout: crate::bindings::Layout,
    pub pipelines: Arc<Pipelines>,
    pub scene: scene::Pipelines,
    pub transforms: Arc<paint_transform::Recipes>,
    pub masks: Arc<layer_masks::Pipelines>,
    pub selection: Arc<selection_clip::Pipelines>,
    pub effects: OnceLock<Arc<effects::Recipes>>,
    pub retouch: OnceLock<Arc<retouch_sources::Pipelines>>,
    pub liquify: OnceLock<Arc<liquify::Pipelines>>,
    pub display: display_mips::Pipelines,
    pub selection_paint: Arc<selection_paint::Pipelines>,
    pub paper: Arc<paper::Recipes>,
    pub paper_export: OnceLock<Arc<paper::ExportShade>>,
    surfaces: Mutex<Vec<Arc<SurfaceChoice>>>,
    _portable: Arc<portable_blend::Pipelines>,
}
impl Recipes {
    pub fn paper_export(&self, device: &PipelineDevice) -> Arc<paper::ExportShade> {
        self.paper_export.get_or_init(|| Arc::new(paper::ExportShade::new(device))).clone()
    }
    pub fn presentation(&self, device: &PipelineDevice, queue: &wgpu::Queue, format: wgpu::TextureFormat, color: SdrSurfaceColor) -> Arc<present::Recipes> {
        let choice = {
            let mut surfaces = self.surfaces.lock().unwrap();
            if let Some(choice) = surfaces.iter().find(|c| c.format == format && c.color == color) { choice.clone() }
            else {
                let choice = Arc::new(SurfaceChoice { format, color, recipes: OnceLock::new() });
                surfaces.push(choice.clone()); choice
            }
        };
        choice.recipes.get_or_init(|| Arc::new(present::Recipes::new(device, queue, format, color))).clone()
    }
    fn new(device: &PipelineDevice) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("layer linear clamp sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let brush_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("layer repeating brush sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let brush_clamp_v_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("layer stroke-aligned brush sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let style_layout = create_style_layout(device);
        let float_texture_layout = create_texture_layout(device, device.float32_filterable());
        let advanced_texture_layout = create_advanced_texture_layout(device);
        let target_layout = create_target_layout(device);
        let material_layout = create_material_layout(device);
        let watercolor_layout = bindings::layout(device, "layer watercolor pigment and wetness neighborhood",
            &(0..10).map(|i| bindings::texture(i, wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE, false)).collect::<Vec<_>>());
        let pipelines = create_pipelines(
            device,
            PipelineLayouts {
                style: &style_layout,
                float_texture: &float_texture_layout,
                advanced_texture: &advanced_texture_layout,
                target: &target_layout,
                material: &material_layout,
                watercolor: &watercolor_layout,
            },
        );
        let masks = Arc::new(layer_masks::Pipelines::new(device));
        let selection = Arc::new(selection_clip::Pipelines::new(device));
        let selection_paint = Arc::new(selection_paint::Pipelines::new(device, &advanced_texture_layout));
        let paper = Arc::new(paper::Recipes::new(device));
        let display = display_mips::Pipelines::new(device);
        let scene = scene::Pipelines::new(device);
        let transforms = paint_transform::PaintTransforms::new(device).recipes();
        let portable = Arc::new(portable_blend::Pipelines::new(&device.for_recipe()));
        *device.blend_pipelines.lock().unwrap() = Arc::downgrade(&portable);
        Self { sampler, brush_sampler, brush_clamp_v_sampler, style_layout, float_texture_layout, advanced_texture_layout, target_layout,
            material_layout, watercolor_layout, pipelines: Arc::new(pipelines), scene, transforms, masks, selection, selection_paint, paper, display, effects: OnceLock::new(), retouch: OnceLock::new(), liquify: OnceLock::new(), paper_export: OnceLock::new(), surfaces: Mutex::new(Vec::new()), _portable: portable }
    }
}
fn adapter_summary(info: &wgpu::AdapterInfo) -> layer_render::GpuAdapter {
    let api = match info.backend {
        wgpu::Backend::Vulkan => "Vulkan",
        wgpu::Backend::Metal => "Metal",
        wgpu::Backend::Dx12 => "Direct3D 12",
        wgpu::Backend::Gl => "OpenGL",
        wgpu::Backend::BrowserWebGpu => "WebGPU",
        _ => "",
    };
    let driver = [info.driver.trim(), info.driver_info.trim()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ");
    layer_render::GpuAdapter { name: info.name.trim().to_string(), api, driver }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_core::color::{DocumentColor, RgbSpace, SampleDepth};

    #[test]
    fn explicit_factory_owners_share_recipes_without_sharing_document_state() {
        let first = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
        let factory = first.renderer_factory();
        assert!(Arc::ptr_eq(&factory.0, &first.factory.0));
        let second = factory.rasterizer(DocumentColor::default()).unwrap();
        assert!(Arc::ptr_eq(&first.pipelines, &second.pipelines));
        pollster::block_on(first.compilation.prepare_all([&first.pipelines.export])).unwrap();
        let first_resolve = first.pipelines.stamp.color_resolve(
            crate::stamp::pool::StorageMode::Scalar,
            false,
            crate::stamp::pipelines::ResolveRoute::Plain,
        );
        let second_resolve = second.pipelines.stamp.color_resolve(
            crate::stamp::pool::StorageMode::Scalar,
            false,
            crate::stamp::pipelines::ResolveRoute::Plain,
        );
        pollster::block_on(first.compilation.prepare_all([&first.pipelines.stamp.accum[0][0], first_resolve])).unwrap();
        assert_eq!(first.pipelines.export.compile(), second.pipelines.export.compile());
        assert_eq!(first.pipelines.stamp.accum[0][0].compile(), second.pipelines.stamp.accum[0][0].compile());
        assert_ne!(first.pipelines.stamp.accum[0][0].compile(), second_resolve.compile());
        assert!(Arc::ptr_eq(&first.recipes.masks, &second.recipes.masks));
        assert!(Arc::ptr_eq(&first.recipes.selection, &second.recipes.selection));
        assert!(Arc::ptr_eq(&first.recipes.transforms, &second.recipes.transforms));
        assert!(!Arc::ptr_eq(&first.device.source_samples, &second.device.source_samples));
        assert!(!Arc::ptr_eq(&first.device.analysis_memory, &second.device.analysis_memory));
        assert!(!Arc::ptr_eq(&first.device.effect_resources, &second.device.effect_resources));
        assert_ne!(first.style_buffer, second.style_buffer);
        assert!(first.paint_layers.is_empty() && second.paint_layers.is_empty());
    }

    #[test]
    fn recipe_choices_isolate_working_color_depth_and_surface_encoding() {
        let renderer = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
        let factory = renderer.renderer_factory();
        let mut choices = Vec::new();
        for space in RgbSpace::ALL {
            for depth in [SampleDepth::U8, SampleDepth::U16, SampleDepth::F16, SampleDepth::F32] {
                let device = factory.pipeline_device(DocumentColor { space, depth });
                let (shared, recipes) = factory.resources(&device);
                let (_, again) = factory.resources(&device);
                assert!(Arc::ptr_eq(&recipes, &again));
                assert!(Arc::ptr_eq(&shared.bounds_pipeline, &renderer.device.bounds_pipeline));
                assert!(Arc::ptr_eq(&shared.levels_pipeline, &renderer.device.levels_pipeline));
                assert!(Arc::ptr_eq(&shared.statistics_pipeline, &renderer.device.statistics_pipeline));
                assert!(Arc::ptr_eq(&shared.sample_pipeline, &renderer.device.sample_pipeline));
                assert!(Arc::ptr_eq(&shared.native_publication, &renderer.device.native_publication));
                assert!(Arc::ptr_eq(&shared.native_transfers, &renderer.device.native_transfers));
                assert_eq!(shared.hdr(), depth.is_float());
                assert_eq!(shared.portable_blend(), device.portable_blend());
                assert!(choices.iter().all(|other| !Arc::ptr_eq(other, &recipes)));
                choices.push(recipes);
            }
        }
        let float = WgpuRasterizer::new_native_headless(DocumentColor { depth: SampleDepth::F32, ..DocumentColor::default() }).unwrap();
        let (_, matching) = float.factory.resources(&float.device);
        assert!(Arc::ptr_eq(&float.recipes, &matching));
        assert!(!Arc::ptr_eq(&float.factory.0, &renderer.factory.0));
        let recipes = &renderer.recipes;
        let srgb = recipes.presentation(&renderer.device, &renderer.queue, wgpu::TextureFormat::Rgba8UnormSrgb, SdrSurfaceColor::Srgb);
        let repeated = recipes.presentation(&renderer.device, &renderer.queue, wgpu::TextureFormat::Rgba8UnormSrgb, SdrSurfaceColor::Srgb);
        let hdr = recipes.presentation(&renderer.device, &renderer.queue, wgpu::TextureFormat::Rgba16Float, SdrSurfaceColor::ExtendedSrgb);
        assert!(Arc::ptr_eq(&srgb, &repeated));
        assert!(!Arc::ptr_eq(&srgb, &hdr));
    }

    #[test]
    fn shared_effect_recipes_keep_each_renderers_parameters_and_pixels_private() {
        use layer_core::{Document, DocumentNames, EffectValue, color::RgbColor, authored::PortableId};
        let color = DocumentColor::default();
        let mut first = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut second = first.renderer_factory().rasterizer(color).unwrap();
        second.finish_startup_catalog();
        let mut red = Document::new(PortableId::random(), 16, 16, DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let mut blue = red.clone();
        let paper = red.scene().order()[1];
        let set = |document: &mut Document, rgba| crate::tests::native_effects::set_effect(document, paper, "color",
            EffectValue::Color(RgbColor::from_linear(color.space, rgba).unwrap()));
        set(&mut red, [1., 0., 0., 1.]);
        set(&mut blue, [0., 0., 1., 1.]);
        let render = |renderer: &mut WgpuRasterizer, document: &Document| {
            crate::test_support::submit_settled(renderer, crate::test_support::packet(document.scene(), [16; 2]));
            renderer.readback_srgb_rgba8().unwrap()
        };
        let red_pixels = render(&mut first, &red);
        let blue_pixels = render(&mut second, &blue);
        assert!(Arc::ptr_eq(first.recipes.effects.get().unwrap(), second.recipes.effects.get().unwrap()));
        assert!(red_pixels.as_chunks::<4>().0.iter().all(|p| *p == [255, 0, 0, 255]));
        assert!(blue_pixels.as_chunks::<4>().0.iter().all(|p| *p == [0, 0, 255, 255]));
        set(&mut red, [0., 1., 0., 1.]);
        assert!(render(&mut first, &red).as_chunks::<4>().0.iter().all(|p| *p == [0, 255, 0, 255]));
        assert_eq!(second.readback_srgb_rgba8().unwrap(), blue_pixels);
    }

    #[test]
    fn shared_factory_preserves_linear_and_perceptual_composition() {
        use layer_core::{BlendSpace, Document, DocumentNames, EffectValue, color::RgbColor, authored::*};
        let reference = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
        let factory = reference.renderer_factory();
        for (blend, expected) in [(BlendSpace::Linear, 188u8), (BlendSpace::Perceptual, 128u8)] {
            let mut document = Document::new(PortableId::random(), 16, 16, DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
            let paper = document.scene().order()[1];
            let source = document.scene().effect_handle(paper).unwrap();
            let effect = document.artwork.effects.get(source).unwrap().clone();
            let effect = document.artwork.effects.insert(PortableId::random(), effect).unwrap();
            let mut black = document.artwork.occurrences.get(paper).unwrap().clone();
            black.content = OccurrenceContent::Effect(effect);
            black.opacity = 0.5;
            let black = document.artwork.occurrences.insert(PortableId::random(), black).unwrap();
            let root = document.artwork.compositions.get_mut(document.artwork.root).unwrap();
            root.blend = blend;
            document.artwork.stacks.get_mut(root.result).unwrap().entries.insert(0, black);
            let mut document = Document::from_artwork(document.artwork).unwrap();
            crate::tests::native_effects::set_effect(&mut document, black, "color",
                EffectValue::Color(RgbColor::from_linear(RgbSpace::Srgb, [0., 0., 0., 1.]).unwrap()));
            let mut renderer = factory.rasterizer(document.composition().color).unwrap();
            renderer.finish_startup_catalog();
            assert!(Arc::ptr_eq(&renderer.pipelines, &reference.pipelines));
            crate::test_support::submit_settled(&mut renderer, layer_render::FramePacket { blend_space: blend,
                ..crate::test_support::packet(document.scene(), [16; 2]) });
            for pixel in renderer.readback_srgb_rgba8().unwrap().as_chunks::<4>().0 {
                assert!(pixel[..3].iter().all(|code| code.abs_diff(expected) <= 1) && pixel[3] == 255, "{blend:?}: {pixel:?}");
            }
        }
    }

    #[test]
    fn recipes_and_raw_handles_do_not_keep_factory_or_renderer_owners_alive() {
        let renderer = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
        let factory = renderer.renderer_factory();
        let owner = Arc::downgrade(&factory.0);
        let raw = renderer.device().clone();
        let pipeline = renderer.compilation.blocking(||renderer.pipelines.export.compile().clone());
        drop(renderer);
        assert!(owner.upgrade().is_some());
        drop(factory);
        assert!(owner.upgrade().is_none());
        drop(pipeline);
        drop(raw);
    }
}
