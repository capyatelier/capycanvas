use std::sync::{Arc, OnceLock};

use ctk_scene::{CustomDraw, CustomParamData, Rect};

pub const fn custom_cache_format(surface_format: wgpu::TextureFormat) -> wgpu::TextureFormat {
    match surface_format {
        wgpu::TextureFormat::Rgb10a2Unorm => wgpu::TextureFormat::Rgba16Float,
        other => other,
    }
}

pub struct CustomRenderInfo<'a> {
    pub(crate) space: crate::SurfaceColorSpace,
    pub(crate) format: wgpu::TextureFormat,
    pub(crate) cache_format: wgpu::TextureFormat,
    pub(crate) globals_layout: &'a wgpu::BindGroupLayout,
    pub storage_layout: &'a wgpu::BindGroupLayout,
    pub frag_storage_layout: &'a wgpu::BindGroupLayout,
    pub(crate) shader_prelude: &'a Arc<str>,
    pub(crate) pipeline_cache: Option<&'a wgpu::PipelineCache>,
}

#[derive(Default)]
pub struct PrewarmHandle {
    #[cfg(not(target_arch = "wasm32"))]
    thread: Option<std::thread::JoinHandle<()>>,
}

impl PrewarmHandle {
    pub fn wait(self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(thread) = self.thread {
            let _ = thread.join();
        }
    }
}

#[derive(Default)]
pub struct PrewarmQueue {
    #[cfg(not(target_arch = "wasm32"))]
    tasks: Vec<Box<dyn FnOnce() + Send + 'static>>,
}

impl PrewarmQueue {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn push(&mut self, task: impl FnOnce() + Send + 'static) {
        self.tasks.push(Box::new(task));
    }

    #[cfg(target_arch = "wasm32")]
    fn push(&mut self, _task: impl FnOnce() + 'static) {}

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn spawn(self) -> PrewarmHandle {
        if self.tasks.is_empty() {
            return PrewarmHandle { thread: None };
        }
        let tasks = self.tasks;
        let thread = std::thread::Builder::new()
            .name("ui-shader-prewarm".into())
            .spawn(move || {
                for task in tasks {
                    task();
                }
            })
            .ok();
        PrewarmHandle { thread }
    }

    #[cfg(target_arch = "wasm32")]
    fn spawn(self) -> PrewarmHandle {
        PrewarmHandle {}
    }
}

pub struct CustomDrawSpec<'a> {
    pub px_bounds: Rect,
    pub scale: f32,
    pub opacity: f32,
    pub clip_rect: [f32; 4],
    pub clip_radii: [f32; 4],
    pub cmd: &'a CustomDraw,
}

impl CustomDrawSpec<'_> {
    pub fn params<T: CustomParamData>(&self) -> Option<T> {
        self.cmd.params.decode::<T>()
    }
}

pub struct CustomStorageBuffer {
    label: &'static str,
    buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    capacity: u64,
}

fn create_storage_backing(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    label: &'static str,
    capacity: u64,
) -> (wgpu::Buffer, wgpu::BindGroup) {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: capacity,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }],
    });
    (buffer, bind_group)
}

impl CustomStorageBuffer {
    pub fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        label: &'static str,
        initial_bytes: u64,
    ) -> Self {
        let capacity = initial_bytes.max(256).next_power_of_two();
        let (buffer, bind_group) = create_storage_backing(device, layout, label, capacity);
        Self { label, buffer, bind_group, capacity }
    }

    pub fn upload_bytes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        bytes: &[u8],
        allocs: &mut u64,
    ) {
        if bytes.is_empty() {
            return;
        }
        let needed = bytes.len() as u64;
        if needed > self.capacity {
            self.capacity = needed.next_power_of_two().max(self.capacity * 2);
            (self.buffer, self.bind_group) = create_storage_backing(device, layout, self.label, self.capacity);
            *allocs = allocs.saturating_add(1);
        }
        queue.write_buffer(&self.buffer, 0, bytes);
    }

    pub(crate) fn upload_slice<T: Copy>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        data: &[T],
        allocs: &mut u64,
    ) {
        self.upload_bytes(device, queue, layout, crate::shaders::slice_as_bytes(data), allocs);
    }

    pub fn bind_group(&self) -> &wgpu::BindGroup { &self.bind_group }
    pub fn capacity(&self) -> u64 { self.capacity }
}

fn build_custom_layout_and_module(
    device: &wgpu::Device,
    globals_layout: &wgpu::BindGroupLayout,
    extra_layouts: &[&wgpu::BindGroupLayout],
    shader_prelude: &str,
    label: &str,
    wgsl_body: &str,
) -> (wgpu::PipelineLayout, wgpu::ShaderModule) {
    let mut layouts: Vec<Option<&wgpu::BindGroupLayout>> =
        Vec::with_capacity(1 + extra_layouts.len());
    layouts.push(Some(globals_layout));
    for layout in extra_layouts {
        layouts.push(Some(layout));
    }
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &layouts,
        immediate_size: 0,
    });
    let source = format!("{shader_prelude}\n{wgsl_body}");
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    (pipeline_layout, module)
}

#[allow(clippy::too_many_arguments)]
fn build_custom_pipeline_for_format(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    module: &wgpu::ShaderModule,
    label: &str,
    vs_entry: &str,
    fs_entry: &str,
    target_format: wgpu::TextureFormat,
    pipeline_cache: Option<&wgpu::PipelineCache>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some(vs_entry),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(fs_entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: target_format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: pipeline_cache,
    })
}

#[allow(clippy::too_many_arguments)]
fn create_custom_pipeline(
    device: &wgpu::Device,
    info: &CustomRenderInfo<'_>,
    label: &str,
    extra_layouts: &[&wgpu::BindGroupLayout],
    wgsl_body: &str,
    vs_entry: &str,
    fs_entry: &str,
    target_format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let (pipeline_layout, module) = build_custom_layout_and_module(
        device,
        info.globals_layout,
        extra_layouts,
        info.shader_prelude,
        label,
        wgsl_body,
    );
    build_custom_pipeline_for_format(
        device,
        &pipeline_layout,
        &module,
        label,
        vs_entry,
        fs_entry,
        target_format,
        info.pipeline_cache,
    )
}

#[derive(Default)]
struct PreparedPipelines {
    direct: Arc<OnceLock<wgpu::RenderPipeline>>,
    bake: Option<Arc<OnceLock<wgpu::RenderPipeline>>>,
    prewarm_queued: bool,
}

#[derive(Default)]
pub struct CustomPipelineSlot {
    active: Option<(wgpu::TextureFormat, crate::SurfaceColorSpace)>,
    retained: Vec<((wgpu::TextureFormat, crate::SurfaceColorSpace), PreparedPipelines)>,
    slots: PreparedPipelines,
}

impl CustomPipelineSlot {
    fn sync_slots(&mut self, info: &CustomRenderInfo<'_>) {
        let target = (info.format, info.space);
        if self.active != Some(target) {
            let next = self.retained.iter().position(|(key, _)| *key == target)
                .map(|index| self.retained.swap_remove(index).1).unwrap_or_default();
            let old = std::mem::replace(&mut self.slots, next);
            if let Some(key) = self.active.replace(target) { self.retained.push((key, old)); }
        }
        if info.cache_format != info.format && self.slots.bake.is_none() {
            self.slots.bake = Some(Arc::new(OnceLock::new()));
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prewarm(
        &mut self,
        device: &wgpu::Device,
        info: &CustomRenderInfo<'_>,
        queue: &mut PrewarmQueue,
        label: &'static str,
        extra_layouts: &[&wgpu::BindGroupLayout],
        wgsl_body: impl FnOnce() -> String,
        vs_entry: &'static str,
        fs_entry: &'static str,
    ) {
        self.sync_slots(info);
        if self.slots.prewarm_queued || self.is_ready() {
            return;
        }
        self.slots.prewarm_queued = true;

        #[cfg(target_arch = "wasm32")]
        {
            let _ = (device, queue, label, extra_layouts, wgsl_body, vs_entry, fs_entry);
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            let device = device.clone();
            let globals_layout = info.globals_layout.clone();
            let extra_owned: Vec<wgpu::BindGroupLayout> =
                extra_layouts.iter().map(|l| (*l).clone()).collect();
            let prelude = Arc::clone(info.shader_prelude);
            let cache = info.pipeline_cache.cloned();
            let format = info.format;
            let cache_format = info.cache_format;
            let body = wgsl_body();
            let direct_weak = Arc::downgrade(&self.slots.direct);
            let bake_weak = self.slots.bake.as_ref().map(Arc::downgrade);

            queue.push(move || {
                let Some(direct_slot) = direct_weak.upgrade() else {
                    return;
                };
                let bake_slot = match bake_weak {
                    Some(w) => match w.upgrade() {
                        Some(slot) => Some(slot),
                        None => return,
                    },
                    None => None,
                };
                if direct_slot.get().is_some()
                    && bake_slot.as_ref().is_none_or(|b| b.get().is_some())
                {
                    return;
                }
                let extra_refs: Vec<&wgpu::BindGroupLayout> = extra_owned.iter().collect();
                let (layout, module) = build_custom_layout_and_module(
                    &device,
                    &globals_layout,
                    &extra_refs,
                    &prelude,
                    label,
                    &body,
                );
                if let Some(slot) = bake_slot {
                    let _ = slot.get_or_init(|| {
                        build_custom_pipeline_for_format(
                            &device,
                            &layout,
                            &module,
                            label,
                            vs_entry,
                            fs_entry,
                            cache_format,
                            cache.as_ref(),
                        )
                    });
                }
                let _ = direct_slot.get_or_init(|| {
                    build_custom_pipeline_for_format(
                        &device,
                        &layout,
                        &module,
                        label,
                        vs_entry,
                        fs_entry,
                        format,
                        cache.as_ref(),
                    )
                });
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn ensure_bake(
        &mut self,
        device: &wgpu::Device,
        info: &CustomRenderInfo<'_>,
        label: &str,
        extra_layouts: &[&wgpu::BindGroupLayout],
        wgsl_body: impl FnOnce() -> String,
        vs_entry: &str,
        fs_entry: &str,
    ) -> &wgpu::RenderPipeline {
        self.sync_slots(info);
        let slot = self.slots.bake.as_ref().unwrap_or(&self.slots.direct);
        slot.get_or_init(|| {
            let body = wgsl_body();
            create_custom_pipeline(
                device,
                info,
                label,
                extra_layouts,
                &body,
                vs_entry,
                fs_entry,
                info.cache_format,
            )
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn ensure_direct(
        &mut self,
        device: &wgpu::Device,
        info: &CustomRenderInfo<'_>,
        label: &str,
        extra_layouts: &[&wgpu::BindGroupLayout],
        wgsl_body: impl FnOnce() -> String,
        vs_entry: &str,
        fs_entry: &str,
    ) -> &wgpu::RenderPipeline {
        self.sync_slots(info);
        self.slots.direct.get_or_init(|| {
            let body = wgsl_body();
            create_custom_pipeline(
                device,
                info,
                label,
                extra_layouts,
                &body,
                vs_entry,
                fs_entry,
                info.format,
            )
        })
    }

    pub fn bake(&self) -> Option<&wgpu::RenderPipeline> {
        self.slots.bake.as_ref().unwrap_or(&self.slots.direct).get()
    }

    pub fn direct(&self) -> Option<&wgpu::RenderPipeline> {
        self.slots.direct.get()
    }

    pub fn is_ready(&self) -> bool {
        self.slots.direct.get().is_some() && self.slots.bake.as_ref().is_none_or(|b| b.get().is_some())
    }
}

pub trait CustomRenderNode: wgpu::WasmNotSend {
    fn prewarm(
        &mut self,
        _device: &wgpu::Device,
        _info: &CustomRenderInfo<'_>,
        _queue: &mut PrewarmQueue,
    ) {
    }

    fn pipelines_ready(&self) -> bool {
        true
    }

    fn begin_frame(&mut self) {}

    fn prepare_bake(
        &mut self,
        device: &wgpu::Device,
        info: &CustomRenderInfo<'_>,
        spec: &CustomDrawSpec<'_>,
    ) -> u32;

    fn upload_bakes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        info: &CustomRenderInfo<'_>,
        allocs: &mut u64,
    );

    fn draw_bake<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, bake_index: u32);

    fn prepare_direct(
        &mut self,
        device: &wgpu::Device,
        info: &CustomRenderInfo<'_>,
        spec: &CustomDrawSpec<'_>,
    ) -> u32;

    fn compact_direct(&mut self, slices: &[(u32, u32)]) -> (u32, u32);

    fn upload_direct(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        info: &CustomRenderInfo<'_>,
        allocs: &mut u64,
    );

    fn draw_direct<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, start: u32, count: u32);

    fn estimated_gpu_bytes(&self) -> u64 {
        0
    }
}
