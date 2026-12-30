use alloc::{borrow::Cow, boxed::Box, string::{String, ToString}, sync::Arc, vec, vec::Vec};
use core::{any::Any, ops::Range, sync::atomic::{AtomicBool, AtomicU64, Ordering}};
use parking_lot::Mutex;

use crate::{
    binding_model::{BindGroupEntry, BindGroupLayoutDescriptor, PipelineLayoutDescriptor, ResolvedBindGroupDescriptor, ResolvedBindingResource},
    command::{
        ArcCommand, ArcComputeCommand, ArcRenderCommand, ArcRenderPassColorAttachment, BasePass,
        CommandBufferMutable, CommandEncoder, CommandEncoderStatus, ComputeCommand, DrawCommandFamily,
        EncodingApi, IdReferences, Rect, RenderCommand, StoreOp,
    },
    device::{queue::Queue, Device},
    global::Global,
    id::Id,
    instance::Adapter,
    pipeline::{
        ComputePipelineDescriptor, FragmentState, GeneralRenderPipelineDescriptor,
        ProgrammableStageDescriptor, RenderPipelineVertexProcessor, ShaderModuleDescriptor,
        ShaderModuleSource, VertexState,
    },
    resource::{Buffer, Texture, TextureView},
};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Event {
    CopyBuf,
    CopyBufToTex,
    TexBarriers(Vec<(wgt::TextureUses, wgt::TextureUses)>),
    Compute(Option<String>),
    Render(Option<String>),
    WriteTs,
    CopyQuery,
}

struct Relay {
    strict: AtomicBool,
    next: AtomicU64,
    on_pass_end: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}
impl Relay {
    fn new() -> Self { Self { strict: AtomicBool::new(false), next: AtomicU64::new(1), on_pass_end: Mutex::new(None) } }
    fn enable(&self) { self.strict.store(true, Ordering::Release); }
    fn advance(&self) { if self.strict.load(Ordering::Acquire) { self.next.fetch_add(1, Ordering::AcqRel); } }
    fn capture(&self) -> Option<u64> { self.strict.load(Ordering::Acquire).then(|| self.next.load(Ordering::Acquire)) }
    fn on_end(&self, f: impl FnOnce() + Send + 'static) { *self.on_pass_end.lock() = Some(Box::new(f)); }
    fn fire_end(&self) { if let Some(f) = self.on_pass_end.lock().take() { f(); } }
}

#[derive(Debug)]
struct RecordedCb { label: Option<String>, events: Vec<Event>, relay_wait: Option<u64> }
impl hal::DynResource for RecordedCb {
    fn as_any(&self) -> &dyn Any { self }
    fn as_any_mut(&mut self) -> &mut dyn Any { self }
}
impl hal::DynCommandBuffer for RecordedCb {}

struct RecordingEncoder { relay: Arc<Relay>, label: Option<String>, events: Vec<Event>, wait: Option<u64> }
impl core::fmt::Debug for RecordingEncoder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result { f.write_str("RecordingEncoder") }
}
impl hal::DynResource for RecordingEncoder {
    fn as_any(&self) -> &dyn Any { self }
    fn as_any_mut(&mut self) -> &mut dyn Any { self }
}
impl hal::DynCommandEncoder for RecordingEncoder {
    unsafe fn begin_encoding(&mut self, label: hal::Label) -> Result<(), hal::DeviceError> {
        self.label = label.map(ToString::to_string);
        self.events.clear();
        self.wait = self.relay.capture();
        Ok(())
    }
    unsafe fn discard_encoding(&mut self) { self.label = None; self.events.clear(); self.wait = None; }
    unsafe fn end_encoding(&mut self) -> Result<Box<dyn hal::DynCommandBuffer>, hal::DeviceError> {
        Ok(Box::new(RecordedCb { label: self.label.take(), events: core::mem::take(&mut self.events), relay_wait: self.wait.take() }))
    }
    unsafe fn reset_all(&mut self, _: Vec<Box<dyn hal::DynCommandBuffer>>) {}
    unsafe fn transition_buffers(&mut self, _: &[hal::BufferBarrier<'_, dyn hal::DynBuffer>]) {}
    unsafe fn transition_textures(&mut self, barriers: &[hal::TextureBarrier<'_, dyn hal::DynTexture>]) {
        if !barriers.is_empty() { self.events.push(Event::TexBarriers(barriers.iter().map(|b| (b.usage.from, b.usage.to)).collect())); }
    }
    unsafe fn clear_buffer(&mut self, _: &dyn hal::DynBuffer, _: hal::MemoryRange) {}
    unsafe fn copy_buffer_to_buffer(&mut self, _: &dyn hal::DynBuffer, _: &dyn hal::DynBuffer, _: &[hal::BufferCopy]) { self.events.push(Event::CopyBuf); }
    unsafe fn copy_texture_to_texture(&mut self, _: &dyn hal::DynTexture, _: wgt::TextureUses, _: &dyn hal::DynTexture, _: &[hal::TextureCopy]) {}
    unsafe fn copy_buffer_to_texture(&mut self, _: &dyn hal::DynBuffer, _: &dyn hal::DynTexture, _: &[hal::BufferTextureCopy]) { self.events.push(Event::CopyBufToTex); }
    unsafe fn copy_texture_to_buffer(&mut self, _: &dyn hal::DynTexture, _: wgt::TextureUses, _: &dyn hal::DynBuffer, _: &[hal::BufferTextureCopy]) {}
    unsafe fn set_bind_group(&mut self, _: &dyn hal::DynPipelineLayout, _: u32, _: &dyn hal::DynBindGroup, _: &[wgt::DynamicOffset]) {}
    unsafe fn set_immediates(&mut self, _: &dyn hal::DynPipelineLayout, _: u32, _: &[u32]) {}
    unsafe fn insert_debug_marker(&mut self, _: &str) {}
    unsafe fn begin_debug_marker(&mut self, _: &str) {}
    unsafe fn end_debug_marker(&mut self) {}
    unsafe fn begin_query(&mut self, _: &dyn hal::DynQuerySet, _: u32) {}
    unsafe fn end_query(&mut self, _: &dyn hal::DynQuerySet, _: u32) {}
    unsafe fn write_timestamp(&mut self, _: &dyn hal::DynQuerySet, _: u32) { self.events.push(Event::WriteTs); }
    unsafe fn reset_queries(&mut self, _: &dyn hal::DynQuerySet, _: Range<u32>) {}
    unsafe fn copy_query_results(&mut self, _: &dyn hal::DynQuerySet, _: Range<u32>, _: &dyn hal::DynBuffer, _: wgt::BufferAddress, _: wgt::BufferSize) { self.events.push(Event::CopyQuery); }
    unsafe fn begin_render_pass(&mut self, d: &hal::RenderPassDescriptor<dyn hal::DynQuerySet, dyn hal::DynTextureView>) -> Result<(), hal::DeviceError> {
        self.events.push(Event::Render(d.label.map(ToString::to_string)));
        Ok(())
    }
    unsafe fn end_render_pass(&mut self) { self.relay.fire_end(); }
    unsafe fn set_render_pipeline(&mut self, _: &dyn hal::DynRenderPipeline) {}
    unsafe fn set_index_buffer<'a>(&mut self, _: hal::BufferBinding<'a, dyn hal::DynBuffer>, _: wgt::IndexFormat) {}
    unsafe fn set_vertex_buffer<'a>(&mut self, _: u32, _: hal::BufferBinding<'a, dyn hal::DynBuffer>) {}
    unsafe fn set_viewport(&mut self, _: &hal::Rect<f32>, _: Range<f32>) {}
    unsafe fn set_scissor_rect(&mut self, _: &hal::Rect<u32>) {}
    unsafe fn set_stencil_reference(&mut self, _: u32) {}
    unsafe fn set_blend_constants(&mut self, _: &[f32; 4]) {}
    unsafe fn draw(&mut self, _: u32, _: u32, _: u32, _: u32) {}
    unsafe fn draw_indexed(&mut self, _: u32, _: u32, _: i32, _: u32, _: u32) {}
    unsafe fn draw_mesh_tasks(&mut self, _: u32, _: u32, _: u32) {}
    unsafe fn draw_indirect(&mut self, _: &dyn hal::DynBuffer, _: wgt::BufferAddress, _: u32) {}
    unsafe fn draw_indexed_indirect(&mut self, _: &dyn hal::DynBuffer, _: wgt::BufferAddress, _: u32) {}
    unsafe fn draw_mesh_tasks_indirect(&mut self, _: &dyn hal::DynBuffer, _: wgt::BufferAddress, _: u32) {}
    unsafe fn draw_indirect_count(&mut self, _: &dyn hal::DynBuffer, _: wgt::BufferAddress, _: &dyn hal::DynBuffer, _: wgt::BufferAddress, _: u32) {}
    unsafe fn draw_indexed_indirect_count(&mut self, _: &dyn hal::DynBuffer, _: wgt::BufferAddress, _: &dyn hal::DynBuffer, _: wgt::BufferAddress, _: u32) {}
    unsafe fn draw_mesh_tasks_indirect_count(&mut self, _: &dyn hal::DynBuffer, _: wgt::BufferAddress, _: &dyn hal::DynBuffer, _: wgt::BufferAddress, _: u32) {}
    unsafe fn begin_compute_pass(&mut self, d: &hal::ComputePassDescriptor<dyn hal::DynQuerySet>) { self.events.push(Event::Compute(d.label.map(ToString::to_string))); }
    unsafe fn end_compute_pass(&mut self) { self.relay.fire_end(); }
    unsafe fn set_compute_pipeline(&mut self, _: &dyn hal::DynComputePipeline) {}
    unsafe fn dispatch_workgroups(&mut self, _: [u32; 3]) {}
    unsafe fn dispatch_workgroups_indirect(&mut self, _: &dyn hal::DynBuffer, _: wgt::BufferAddress) {}
    unsafe fn begin_ray_tracing_pass(&mut self, _: &hal::RayTracingPassDescriptor) {}
    unsafe fn end_ray_tracing_pass(&mut self) {}
    unsafe fn trace_rays(&mut self, _: [u32; 3], _: hal::PipelineGroupData<dyn hal::DynBuffer>, _: hal::PipelineGroupData<dyn hal::DynBuffer>, _: hal::PipelineGroupData<dyn hal::DynBuffer>) {}
    unsafe fn set_ray_tracing_pipeline(&mut self, _: &dyn hal::DynRayTracingPipeline) {}
    unsafe fn build_acceleration_structures<'a>(&mut self, _: &'a [hal::BuildAccelerationStructureDescriptor<'a, dyn hal::DynBuffer, dyn hal::DynAccelerationStructure>]) {}
    unsafe fn place_acceleration_structure_barrier(&mut self, _: hal::AccelerationStructureBarrier) {}
    unsafe fn copy_acceleration_structure_to_acceleration_structure(&mut self, _: &dyn hal::DynAccelerationStructure, _: &dyn hal::DynAccelerationStructure, _: wgt::AccelerationStructureCopy) {}
    unsafe fn read_acceleration_structure_compact_size(&mut self, _: &dyn hal::DynAccelerationStructure, _: &dyn hal::DynBuffer) {}
    unsafe fn set_acceleration_structure_dependencies(&self, _: &[Box<dyn hal::DynCommandBuffer>], _: &[&dyn hal::DynAccelerationStructure]) {}
}

struct RelayQueue(Box<dyn hal::DynQueue>, Arc<Relay>);
impl hal::DynResource for RelayQueue {
    fn as_any(&self) -> &dyn Any { self.0.as_any() }
    fn as_any_mut(&mut self) -> &mut dyn Any { self.0.as_any_mut() }
}
impl hal::DynQueue for RelayQueue {
    unsafe fn submit(&self, c: &[&dyn hal::DynCommandBuffer], t: &[&dyn hal::DynSurfaceTexture], f: (&dyn hal::DynFence, hal::FenceValue)) -> Result<(), hal::DeviceError> {
        self.1.advance();
        unsafe { self.0.submit(c, t, f) }
    }
    fn uses_strict_event_sync(&self) -> bool { self.1.strict.load(Ordering::Acquire) }
    unsafe fn present(&self, s: &dyn hal::DynSurface, t: Box<dyn hal::DynSurfaceTexture>) -> Result<(), hal::SurfaceError> { unsafe { self.0.present(s, t) } }
    unsafe fn get_timestamp_period(&self) -> f32 { unsafe { self.0.get_timestamp_period() } }
    unsafe fn wait_for_idle(&self) -> Result<(), hal::DeviceError> { unsafe { self.0.wait_for_idle() } }
}

struct RelayAdapter(Box<dyn hal::DynAdapter>, Arc<Relay>);
impl hal::DynResource for RelayAdapter {
    fn as_any(&self) -> &dyn Any { self }
    fn as_any_mut(&mut self) -> &mut dyn Any { self }
}
impl hal::DynAdapter for RelayAdapter {
    unsafe fn open(&self, f: wgt::Features, l: &wgt::Limits, h: &wgt::MemoryHints) -> Result<hal::DynOpenDevice, hal::DeviceError> {
        let mut o = unsafe { self.0.open(f, l, h) }?;
        o.queue = Box::new(RelayQueue(o.queue, self.1.clone()));
        Ok(o)
    }
    unsafe fn texture_format_capabilities(&self, f: wgt::TextureFormat) -> hal::TextureFormatCapabilities { unsafe { self.0.texture_format_capabilities(f) } }
    unsafe fn surface_capabilities(&self, s: &dyn hal::DynSurface) -> Option<hal::SurfaceCapabilities> { unsafe { self.0.surface_capabilities(s) } }
    unsafe fn surface_display_hdr_info(&self, s: &dyn hal::DynSurface) -> Option<wgt::DisplayHdrInfo> { unsafe { self.0.surface_display_hdr_info(s) } }
    unsafe fn get_presentation_timestamp(&self) -> wgt::PresentationTimestamp { unsafe { self.0.get_presentation_timestamp() } }
    fn get_ordered_buffer_usages(&self) -> wgt::BufferUses { wgt::BufferUses::INCLUSIVE | wgt::BufferUses::MAP_WRITE }
    fn get_ordered_texture_usages(&self) -> wgt::TextureUses { wgt::TextureUses::INCLUSIVE | wgt::TextureUses::COLOR_TARGET }
}

fn test_device(backend: wgt::Backend, features: wgt::Features) -> (Arc<Device>, Arc<Queue>, Arc<Relay>) {
    let relay = Arc::new(Relay::new());
    let mut options = wgt::BackendOptions::default();
    options.noop.enable = true;
    options.noop.limits = Some(wgt::Limits::default());
    let inst = unsafe { <hal::noop::Context as hal::Instance>::init(&hal::InstanceDescriptor {
        name: "plain pass", flags: wgt::InstanceFlags::empty(), memory_budget_thresholds: Default::default(), backend_options: options, telemetry: None, display: None,
    }) }.unwrap();
    let mut exp: hal::DynExposedAdapter = unsafe { <hal::noop::Context as hal::Instance>::enumerate_adapters(&inst, None) }.remove(0).into();
    exp.info.backend = backend;
    exp.adapter = Box::new(RelayAdapter(exp.adapter, relay.clone()));
    let (dev, q) = Arc::new(Adapter::new(exp)).create_device_and_queue(&wgt::DeviceDescriptor {
        label: None, required_features: features, required_limits: wgt::Limits::default(),
        experimental_features: Default::default(), memory_hints: Default::default(), trace: wgt::Trace::Off,
    }, wgt::InstanceFlags::empty()).unwrap();
    (dev, q, relay)
}

fn buf(d: &Arc<Device>, usage: wgt::BufferUsages) -> Arc<Buffer> {
    d.create_buffer(&wgt::BufferDescriptor { label: None, size: 64, usage, mapped_at_creation: false }).unwrap()
}

fn tex(d: &Arc<Device>, usage: wgt::TextureUsages, mips: u32) -> (Arc<Texture>, Arc<TextureView>) {
    let (t, err) = d.create_texture(&wgt::TextureDescriptor {
        label: None, size: wgt::Extent3d { width: 4 << (mips - 1), height: 4 << (mips - 1), depth_or_array_layers: 1 },
        mip_level_count: mips, sample_count: 1, dimension: wgt::TextureDimension::D2, format: wgt::TextureFormat::Rgba8Unorm, view_formats: vec![], usage,
    });
    assert!(err.is_none(), "{err:?}");
    let v = d.create_texture_view(&t, &crate::resource::TextureViewDescriptor {
        dimension: Some(wgt::TextureViewDimension::D2),
        range: wgt::ImageSubresourceRange { aspect: wgt::TextureAspect::All, base_mip_level: mips - 1, mip_level_count: Some(1), base_array_layer: 0, array_layer_count: Some(1) },
        ..Default::default()
    }).unwrap();
    (t, v)
}

fn empty_compute_pipe(d: &Arc<Device>) -> Arc<crate::pipeline::ComputePipeline> {
    let mut m = naga::Module::default();
    m.entry_points.push(naga::EntryPoint {
        name: "main".into(), stage: naga::ShaderStage::Compute, early_depth_test: None,
        workgroup_size: [1, 1, 1], workgroup_size_overrides: None, function: naga::Function::default(),
        mesh_info: None, task_payload: None, incoming_ray_payload: None,
    });
    let sm = d.create_shader_module(&ShaderModuleDescriptor { label: None, runtime_checks: Default::default() }, ShaderModuleSource::Naga(Cow::Owned(m))).unwrap();
    let (p, err) = d.create_compute_pipeline(ComputePipelineDescriptor {
        label: None, layout: None, stage: ProgrammableStageDescriptor { module: sm, entry_point: Some(Cow::Borrowed("main")), constants: Default::default(), zero_initialize_workgroup_memory: false }, cache: None,
    });
    assert!(err.is_none(), "{err:?}");
    p
}

fn empty_render_pipe(d: &Arc<Device>) -> Arc<crate::pipeline::RenderPipeline> {
    let mut m = naga::Module::default();
    let v4 = m.types.insert(naga::Type { name: None, inner: naga::TypeInner::Vector { size: naga::VectorSize::Quad, scalar: naga::Scalar::F32 } }, naga::Span::UNDEFINED);
    for (name, stage, binding) in [
        ("vs", naga::ShaderStage::Vertex, naga::Binding::BuiltIn(naga::BuiltIn::Position { invariant: false })),
        ("fs", naga::ShaderStage::Fragment, naga::Binding::Location { location: 0, interpolation: None, sampling: None, blend_src: None, per_primitive: false }),
    ] {
        let mut f = naga::Function { result: Some(naga::FunctionResult { ty: v4, binding: Some(binding) }), ..Default::default() };
        let z = f.expressions.append(naga::Expression::ZeroValue(v4), naga::Span::UNDEFINED);
        f.body.push(naga::Statement::Return { value: Some(z) }, naga::Span::UNDEFINED);
        m.entry_points.push(naga::EntryPoint { name: name.into(), stage, early_depth_test: None, workgroup_size: [0, 0, 0], workgroup_size_overrides: None, function: f, mesh_info: None, task_payload: None, incoming_ray_payload: None });
    }
    let sm = d.create_shader_module(&ShaderModuleDescriptor { label: None, runtime_checks: Default::default() }, ShaderModuleSource::Naga(Cow::Owned(m))).unwrap();
    let (p, err) = d.create_render_pipeline(GeneralRenderPipelineDescriptor {
        label: None, layout: None,
        vertex: RenderPipelineVertexProcessor::Vertex(VertexState { stage: ProgrammableStageDescriptor { module: sm.clone(), entry_point: Some(Cow::Borrowed("vs")), constants: Default::default(), zero_initialize_workgroup_memory: false }, buffers: Cow::Borrowed(&[]) }),
        primitive: Default::default(), depth_stencil: None, multisample: Default::default(),
        fragment: Some(FragmentState { stage: ProgrammableStageDescriptor { module: sm, entry_point: Some(Cow::Borrowed("fs")), constants: Default::default(), zero_initialize_workgroup_memory: false }, targets: Cow::Borrowed(&[Some(wgt::ColorTargetState { format: wgt::TextureFormat::Rgba8Unorm, blend: None, write_mask: wgt::ColorWrites::ALL })]) }),
        multiview_mask: None, cache: None,
    });
    assert!(err.is_none(), "{err:?}");
    p
}

fn cpass(label: &str, commands: Vec<ArcComputeCommand>) -> ArcCommand {
    ArcCommand::RunComputePass { pass: BasePass { label: Some(label.into()), error: None, commands, dynamic_offsets: vec![], string_data: vec![], immediates_data: vec![] }, timestamp_writes: None }
}

fn rpass(label: &str, view: Arc<TextureView>, store_op: StoreOp, commands: Vec<ArcRenderCommand>) -> ArcCommand {
    let mut color_attachments = crate::command::ColorAttachments::new();
    color_attachments.push(Some(ArcRenderPassColorAttachment { view, depth_slice: None, resolve_target: None, load_op: wgt::LoadOp::Clear(wgt::Color::BLACK), store_op }));
    ArcCommand::RunRenderPass { pass: BasePass { label: Some(label.into()), error: None, commands, dynamic_offsets: vec![], string_data: vec![], immediates_data: vec![] }, color_attachments, depth_stencil_attachment: None, timestamp_writes: None, occlusion_query_set: None, multiview_mask: None }
}

fn encode_recorded(d: &Arc<Device>, relay: &Arc<Relay>, label: &str, commands: Vec<ArcCommand>) -> CommandBufferMutable {
    let enc = Arc::new(CommandEncoder::new(d, &Some(Cow::Borrowed(label))));
    {
        let mut status = enc.data.lock();
        let CommandEncoderStatus::Recording(data) = &mut *status else { panic!() };
        data.encoder.raw = super::NativeEncoder(Some(Box::new(RecordingEncoder { relay: relay.clone(), label: None, events: vec![], wait: None })));
        data.commands = commands;
    }
    let (cb, err) = enc.finish(&wgt::CommandBufferDescriptor { label: Some(Cow::Borrowed(label)) });
    assert!(err.is_none(), "{err:?}");
    cb.take_finished().unwrap()
}

fn cbs(baked: &CommandBufferMutable) -> Vec<(Option<String>, Vec<Event>, Option<u64>)> {
    baked.encoder.list.iter().map(|cb| {
        let r = cb.as_any().downcast_ref::<RecordedCb>().unwrap();
        (r.label.clone(), r.events.clone(), r.relay_wait)
    }).collect()
}

#[test]
fn plain_metal_predicate_table() {
    let (id_b, id_q) = (Id::zip(0, 1), Id::zip(0, 1));
    let plain_c: Vec<ComputeCommand<IdReferences>> = vec![
        ComputeCommand::SetPipeline(Id::zip(0, 1)),
        ComputeCommand::SetBindGroup { index: 0, num_dynamic_offsets: 0, bind_group: None },
        ComputeCommand::SetImmediate { offset: 0, size_bytes: 4, values_offset: 0 },
        ComputeCommand::DispatchWorkgroups([1, 1, 1]),
    ];
    let c_fn = super::compute::can_encode_plain_metal_compute_pass::<IdReferences>;
    assert!(c_fn(wgt::Backend::Metal, EncodingApi::Wgpu, true, false, false, 0, false, &plain_c));
    for b in [wgt::Backend::Vulkan, wgt::Backend::Dx12, wgt::Backend::Gl, wgt::Backend::BrowserWebGpu, wgt::Backend::Noop] {
        assert!(!c_fn(b, EncodingApi::Wgpu, true, false, false, 0, false, &plain_c));
    }
    for (api, allow, strict, disc, depth, ts) in [
        (EncodingApi::Raw, true, false, false, 0, false),
        (EncodingApi::Wgpu, false, false, false, 0, false),
        (EncodingApi::Wgpu, true, true, false, 0, false),
        (EncodingApi::Wgpu, true, false, true, 0, false),
        (EncodingApi::Wgpu, true, false, false, 1, false),
        (EncodingApi::Wgpu, true, false, false, 0, true),
    ] {
        assert!(!c_fn(wgt::Backend::Metal, api, allow, strict, disc, depth, ts, &plain_c));
    }
    for cmd in [
        ComputeCommand::DispatchWorkgroupsIndirect { buffer: id_b, offset: 0 },
        ComputeCommand::PushDebugGroup { color: 0, len: 1 }, ComputeCommand::PopDebugGroup, ComputeCommand::InsertDebugMarker { color: 0, len: 1 },
        ComputeCommand::WriteTimestamp { query_set: id_q, query_index: 0 },
        ComputeCommand::BeginPipelineStatisticsQuery { query_set: id_q, query_index: 0 }, ComputeCommand::EndPipelineStatisticsQuery,
        ComputeCommand::TransitionResources { buffer_transitions: vec![], texture_transitions: vec![] },
    ] {
        assert!(!c_fn(wgt::Backend::Metal, EncodingApi::Wgpu, true, false, false, 0, false, &[cmd]));
    }

    let plain_r: Vec<RenderCommand<IdReferences>> = vec![
        RenderCommand::SetPipeline(Id::zip(0, 1)),
        RenderCommand::SetBindGroup { index: 0, num_dynamic_offsets: 0, bind_group: None },
        RenderCommand::SetIndexBuffer { buffer: id_b, index_format: wgt::IndexFormat::Uint16, offset: 0, size: None },
        RenderCommand::SetVertexBuffer { slot: 0, buffer: Some(id_b), offset: 0, size: None },
        RenderCommand::SetBlendConstant(wgt::Color::BLACK), RenderCommand::SetStencilReference(0),
        RenderCommand::SetViewport { rect: Rect { x: 0.0, y: 0.0, w: 4.0, h: 4.0 }, depth_min: 0.0, depth_max: 1.0 },
        RenderCommand::SetImmediate { offset: 0, size_bytes: 4, values_offset: Some(0) },
        RenderCommand::SetScissor(Rect { x: 0, y: 0, w: 4, h: 4 }),
        RenderCommand::Draw { vertex_count: 3, instance_count: 1, first_vertex: 0, first_instance: 0 },
        RenderCommand::DrawIndexed { index_count: 3, instance_count: 1, first_index: 0, base_vertex: 0, first_instance: 0 },
    ];
    let r_fn = super::render::can_encode_plain_metal_render_pass::<IdReferences>;
    assert!(r_fn(wgt::Backend::Metal, EncodingApi::Wgpu, true, false, false, 0, false, false, false, false, false, &plain_r));
    for b in [wgt::Backend::Vulkan, wgt::Backend::Dx12, wgt::Backend::Gl, wgt::Backend::BrowserWebGpu, wgt::Backend::Noop] {
        assert!(!r_fn(b, EncodingApi::Wgpu, true, false, false, 0, false, false, false, false, false, &plain_r));
    }
    for (api, allow, strict, disc, depth, ts, occ, mv, res, da) in [
        (EncodingApi::Raw, true, false, false, 0, false, false, false, false, false),
        (EncodingApi::Wgpu, false, false, false, 0, false, false, false, false, false),
        (EncodingApi::Wgpu, true, true, false, 0, false, false, false, false, false),
        (EncodingApi::Wgpu, true, false, true, 0, false, false, false, false, false),
        (EncodingApi::Wgpu, true, false, false, 1, false, false, false, false, false),
        (EncodingApi::Wgpu, true, false, false, 0, true, false, false, false, false),
        (EncodingApi::Wgpu, true, false, false, 0, false, true, false, false, false),
        (EncodingApi::Wgpu, true, false, false, 0, false, false, true, false, false),
        (EncodingApi::Wgpu, true, false, false, 0, false, false, false, true, false),
        (EncodingApi::Wgpu, true, false, false, 0, false, false, false, false, true),
    ] {
        assert!(!r_fn(wgt::Backend::Metal, api, allow, strict, disc, depth, ts, occ, mv, res, da, &plain_r));
    }
    for cmd in [
        RenderCommand::DrawMeshTasks { group_count_x: 1, group_count_y: 1, group_count_z: 1 },
        RenderCommand::DrawIndirect { buffer: id_b, offset: 0, count: 1, family: DrawCommandFamily::Draw, vertex_or_index_limit: None, instance_limit: None },
        RenderCommand::MultiDrawIndirectCount { buffer: id_b, offset: 0, count_buffer: id_b, count_buffer_offset: 0, max_count: 1, family: DrawCommandFamily::Draw },
        RenderCommand::PushDebugGroup { color: 0, len: 1 }, RenderCommand::PopDebugGroup, RenderCommand::InsertDebugMarker { color: 0, len: 1 },
        RenderCommand::WriteTimestamp { query_set: id_q, query_index: 0 },
        RenderCommand::BeginOcclusionQuery { query_index: 0 }, RenderCommand::EndOcclusionQuery,
        RenderCommand::BeginPipelineStatisticsQuery { query_set: id_q, query_index: 0 }, RenderCommand::EndPipelineStatisticsQuery,
        RenderCommand::ExecuteBundle(Id::zip(0, 1)),
    ] {
        assert!(!r_fn(wgt::Backend::Metal, EncodingApi::Wgpu, true, false, false, 0, false, false, false, false, false, &[cmd]));
    }
}

#[test]
fn metal_in_place_strict_events_sticky_bit_and_query_resolves() {
    let ts_f = wgt::Features::TIMESTAMP_QUERY | wgt::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
    let (dev, _q, relay) = test_device(wgt::Backend::Metal, ts_f);
    let (cp, rp) = (empty_compute_pipe(&dev), empty_render_pipe(&dev));
    let (_t, view) = tex(&dev, wgt::TextureUsages::RENDER_ATTACHMENT, 1);
    let s = buf(&dev, wgt::BufferUsages::COPY_SRC | wgt::BufferUsages::COPY_DST);
    let d = buf(&dev, wgt::BufferUsages::COPY_SRC | wgt::BufferUsages::COPY_DST);
    let qb = buf(&dev, wgt::BufferUsages::QUERY_RESOLVE | wgt::BufferUsages::COPY_SRC);
    let ts = dev.create_query_set(&wgt::QuerySetDescriptor { label: None, ty: wgt::QueryType::Timestamp, count: 2 }).unwrap();
    let occ = dev.create_query_set(&wgt::QuerySetDescriptor { label: None, ty: wgt::QueryType::Occlusion, count: 1 }).unwrap();
    let disp = |l| cpass(l, vec![ArcComputeCommand::SetPipeline(cp.clone()), ArcComputeCommand::DispatchWorkgroups([1, 1, 1])]);
    let draw = |l| rpass(l, view.clone(), StoreOp::Store, vec![ArcRenderCommand::SetPipeline(rp.clone()), ArcRenderCommand::Draw { vertex_count: 3, instance_count: 1, first_vertex: 0, first_instance: 0 }]);
    let copy = |sz| ArcCommand::CopyBufferToBuffer { src: s.clone(), src_offset: 0, dst: d.clone(), dst_offset: 0, size: Some(sz) };
    let pos = |v: &[(Option<String>, Vec<Event>, Option<u64>)], e: Event| v.iter().position(|c| c.1.contains(&e)).unwrap();

    assert_eq!(cbs(&encode_recorded(&dev, &relay, "frame", vec![copy(64), disp("c"), draw("r"), copy(64)])).len(), 1);

    let ts0 = cbs(&encode_recorded(&dev, &relay, "ts0", vec![
        ArcCommand::WriteTimestamp { query_set: ts.clone(), query_index: 0 },
        ArcCommand::ClearBuffer { dst: d.clone(), offset: 0, size: Some(64) },
        copy(0),
        disp("p"),
    ]));
    assert_ne!(pos(&ts0, Event::WriteTs), pos(&ts0, Event::Compute(Some("p".into()))));

    let dir = cbs(&encode_recorded(&dev, &relay, "dir", vec![
        ArcCommand::WriteTimestamp { query_set: ts.clone(), query_index: 0 },
        ArcCommand::ResolveQuerySet { query_set: ts.clone(), start_query: 0, query_count: 1, destination: qb.clone(), destination_offset: 0 },
        disp("p"),
    ]));
    assert_ne!(pos(&dir, Event::CopyQuery), pos(&dir, Event::Compute(Some("p".into()))));

    let def_ts_b = encode_recorded(&dev, &relay, "def_ts", vec![
        copy(64), ArcCommand::ResolveQuerySet { query_set: ts, start_query: 0, query_count: 1, destination: qb.clone(), destination_offset: 0 }, disp("p"),
    ]);
    assert_eq!(def_ts_b.deferred_query_set_resolves.len(), 1);
    let def_ts = cbs(&def_ts_b);
    assert!(pos(&def_ts, Event::Compute(Some("p".into()))) >= 2);

    let def_occ_b = encode_recorded(&dev, &relay, "def_occ", vec![
        copy(64), ArcCommand::ResolveQuerySet { query_set: occ, start_query: 0, query_count: 1, destination: qb, destination_offset: 0 }, disp("p"), copy(64),
    ]);
    assert_eq!(def_occ_b.deferred_query_set_resolves.len(), 1);
    let def_occ = cbs(&def_occ_b);
    assert_eq!(def_occ.len(), 2);
    assert!(def_occ[1].1.contains(&Event::CopyBuf));

    let rh = relay.clone();
    relay.on_end(move || { rh.enable(); rh.advance(); });
    let act_pp = cbs(&encode_recorded(&dev, &relay, "act_pp", vec![disp("a"), disp("b")]));
    assert_eq!((act_pp[pos(&act_pp, Event::Compute(Some("a".into())))].2, act_pp[pos(&act_pp, Event::Compute(Some("b".into())))].2), (None, Some(2)));

    let rh = relay.clone();
    relay.on_end(move || rh.advance());
    let on_pp = cbs(&encode_recorded(&dev, &relay, "on_pp", vec![disp("a"), disp("b")]));
    assert_eq!((on_pp[pos(&on_pp, Event::Compute(Some("a".into())))].2, on_pp[pos(&on_pp, Event::Compute(Some("b".into())))].2), (Some(2), Some(3)));

    let rh = relay.clone();
    relay.on_end(move || rh.advance());
    let on_pb = cbs(&encode_recorded(&dev, &relay, "on_pb", vec![draw("r"), copy(64)]));
    assert_eq!((on_pb[pos(&on_pb, Event::Render(Some("r".into())))].2, on_pb[pos(&on_pb, Event::CopyBuf)].2), (Some(3), Some(4)));

    let (d2, _q2, r2) = test_device(wgt::Backend::Metal, wgt::Features::empty());
    let (_t2, v2) = tex(&d2, wgt::TextureUsages::RENDER_ATTACHMENT, 1);
    let rh2 = r2.clone();
    r2.on_end(move || { rh2.enable(); rh2.advance(); });
    let act_pb = cbs(&encode_recorded(&d2, &r2, "act_pb", vec![
        rpass("r", v2, StoreOp::Store, vec![ArcRenderCommand::SetPipeline(empty_render_pipe(&d2)), ArcRenderCommand::Draw { vertex_count: 3, instance_count: 1, first_vertex: 0, first_instance: 0 }]),
        ArcCommand::CopyBufferToBuffer { src: buf(&d2, wgt::BufferUsages::COPY_SRC), src_offset: 0, dst: buf(&d2, wgt::BufferUsages::COPY_DST), dst_offset: 0, size: Some(64) },
    ]));
    assert_eq!((act_pb[pos(&act_pb, Event::Render(Some("r".into())))].2, act_pb[pos(&act_pb, Event::CopyBuf)].2), (None, Some(2)));

    let (d3, q3, r3) = test_device(wgt::Backend::Metal, wgt::Features::empty());
    let cp3 = empty_compute_pipe(&d3);
    let g = Arc::new(Global::new("qhal", wgt::InstanceDescriptor { backends: wgt::Backends::empty(), flags: wgt::InstanceFlags::empty(), memory_budget_thresholds: Default::default(), backend_options: Default::default(), display: None }, None));
    let qid = g.hub.queues.prepare(None).assign(q3);
    let g_hook = g.clone();
    r3.on_end(move || { let _ = unsafe { g_hook.queue_as_hal::<hal::api::Noop>(qid) }; });
    let exp = cbs(&encode_recorded(&d3, &r3, "exp", vec![
        cpass("a", vec![ArcComputeCommand::SetPipeline(cp3.clone()), ArcComputeCommand::DispatchWorkgroups([1, 1, 1])]),
        ArcCommand::CopyBufferToBuffer { src: buf(&d3, wgt::BufferUsages::COPY_SRC), src_offset: 0, dst: buf(&d3, wgt::BufferUsages::COPY_DST), dst_offset: 0, size: Some(64) },
        cpass("b", vec![ArcComputeCommand::SetPipeline(cp3), ArcComputeCommand::DispatchWorkgroups([1, 1, 1])]),
    ]));
    assert!(pos(&exp, Event::Compute(Some("a".into()))) < pos(&exp, Event::CopyBuf) && pos(&exp, Event::CopyBuf) < pos(&exp, Event::Compute(Some("b".into()))));
}

fn img_compute_pipe(d: &Arc<Device>, storage: bool, view: &Arc<TextureView>) -> (Arc<crate::pipeline::ComputePipeline>, Arc<crate::binding_model::BindGroup>) {
    let class = if storage {
        naga::ImageClass::Storage { format: naga::StorageFormat::Rgba8Unorm, access: naga::StorageAccess::STORE }
    } else {
        naga::ImageClass::Sampled { kind: naga::ScalarKind::Float, multi: false }
    };
    let mut m = naga::Module::default();
    let ty = m.types.insert(naga::Type { name: None, inner: naga::TypeInner::Image { dim: naga::ImageDimension::D2, arrayed: false, class } }, naga::Span::UNDEFINED);
    let var = m.global_variables.append(naga::GlobalVariable {
        name: Some("t".into()), space: naga::AddressSpace::Handle,
        binding: Some(naga::ResourceBinding { group: 0, binding: 0 }), ty, init: None, memory_decorations: naga::MemoryDecorations::empty(),
    }, naga::Span::UNDEFINED);
    let mut f = naga::Function::default();
    let e = f.expressions.append(naga::Expression::GlobalVariable(var), naga::Span::UNDEFINED);
    let q = f.expressions.append(naga::Expression::ImageQuery { image: e, query: naga::ImageQuery::Size { level: None } }, naga::Span::UNDEFINED);
    f.body.push(naga::Statement::Emit(naga::Range::new_from_bounds(q, q)), naga::Span::UNDEFINED);
    m.entry_points.push(naga::EntryPoint {
        name: "main".into(), stage: naga::ShaderStage::Compute, early_depth_test: None,
        workgroup_size: [1, 1, 1], workgroup_size_overrides: None, function: f, mesh_info: None, task_payload: None, incoming_ray_payload: None,
    });
    let bty = if storage {
        wgt::BindingType::StorageTexture { access: wgt::StorageTextureAccess::WriteOnly, format: wgt::TextureFormat::Rgba8Unorm, view_dimension: wgt::TextureViewDimension::D2 }
    } else {
        wgt::BindingType::Texture { sample_type: wgt::TextureSampleType::Float { filterable: true }, view_dimension: wgt::TextureViewDimension::D2, multisampled: false }
    };
    let (bgl, e1) = d.create_bind_group_layout(&BindGroupLayoutDescriptor { label: None, entries: Cow::Borrowed(&[wgt::BindGroupLayoutEntry { binding: 0, visibility: wgt::ShaderStages::COMPUTE, ty: bty, count: None }]) });
    assert!(e1.is_none(), "{e1:?}");
    let (pl, e2) = d.create_pipeline_layout(&PipelineLayoutDescriptor { label: None, bind_group_layouts: Cow::Borrowed(&[Some(bgl.clone())]), immediate_size: 0 });
    assert!(e2.is_none(), "{e2:?}");
    let sm = d.create_shader_module(&ShaderModuleDescriptor { label: None, runtime_checks: Default::default() }, ShaderModuleSource::Naga(Cow::Owned(m))).unwrap();
    let (p, err) = d.create_compute_pipeline(ComputePipelineDescriptor {
        label: None, layout: Some(pl), stage: ProgrammableStageDescriptor { module: sm, entry_point: Some(Cow::Borrowed("main")), constants: Default::default(), zero_initialize_workgroup_memory: false }, cache: None,
    });
    assert!(err.is_none(), "{err:?}");
    let bg = d.create_bind_group(ResolvedBindGroupDescriptor { label: None, layout: bgl, entries: Cow::Owned(vec![BindGroupEntry { binding: 0, resource: ResolvedBindingResource::TextureView(view.clone()) }]) }).unwrap();
    (p, bg)
}

#[test]
fn non_metal_empty_pre_pass_ordering_and_closed_fallback() {
    for backend in [wgt::Backend::Vulkan, wgt::Backend::Dx12] {
        let (dev, _q, relay) = test_device(backend, wgt::Features::empty());
        let (cp, rp) = (empty_compute_pipe(&dev), empty_render_pipe(&dev));
        let (s, d) = (buf(&dev, wgt::BufferUsages::COPY_SRC), buf(&dev, wgt::BufferUsages::COPY_DST));
        let (_pt, pv) = tex(&dev, wgt::TextureUsages::RENDER_ATTACHMENT, 1);

        let closed = cbs(&encode_recorded(&dev, &relay, "closed", vec![
            cpass("c", vec![ArcComputeCommand::SetPipeline(cp), ArcComputeCommand::DispatchWorkgroups([1, 1, 1])]),
            ArcCommand::CopyBufferToBuffer { src: s.clone(), src_offset: 0, dst: d.clone(), dst_offset: 0, size: Some(64) },
        ]));
        assert_eq!((closed.len(), closed[0].0.as_deref(), closed[1].0.as_deref()), (2, Some("c"), Some("closed")));
        assert_eq!(cbs(&encode_recorded(&dev, &relay, "r1", vec![
            rpass("r", pv, StoreOp::Store, vec![ArcRenderCommand::SetPipeline(rp.clone()), ArcRenderCommand::Draw { vertex_count: 3, instance_count: 1, first_vertex: 0, first_instance: 0 }]),
        ])).len(), 1);

        let (_dt, dv) = tex(&dev, wgt::TextureUsages::RENDER_ATTACHMENT | wgt::TextureUsages::TEXTURE_BINDING, 1);
        let (sp, sbg) = img_compute_pipe(&dev, false, &dv);
        let disc = cbs(&encode_recorded(&dev, &relay, "disc", vec![
            rpass("dr", dv, StoreOp::Discard, vec![ArcRenderCommand::SetPipeline(rp), ArcRenderCommand::Draw { vertex_count: 3, instance_count: 1, first_vertex: 0, first_instance: 0 }]),
            cpass("sr", vec![ArcComputeCommand::SetPipeline(sp), ArcComputeCommand::SetBindGroup { index: 0, num_dynamic_offsets: 0, bind_group: Some(sbg) }, ArcComputeCommand::DispatchWorkgroups([1, 1, 1])]),
        ]));
        let sr_i = disc.iter().position(|c| c.1.contains(&Event::Compute(Some("sr".into())))).unwrap();
        let pre = &disc[sr_i - 1];
        assert_eq!(pre.0.as_deref(), Some("(wgpu internal) Pre Pass"));
        let clear_i = pre.1.iter().position(|e| matches!(e, Event::Render(_) | Event::CopyBufToTex)).unwrap();
        let bar_i = pre.1.iter().rposition(|e| matches!(e, Event::TexBarriers(ts) if ts.iter().any(|(_, to)| *to == wgt::TextureUses::RESOURCE))).unwrap();
        assert!(clear_i < bar_i, "{backend:?}: {pre:?}");

        let (_st, sv) = tex(&dev, wgt::TextureUsages::STORAGE_BINDING, 1);
        let (wp, wbg) = img_compute_pipe(&dev, true, &sv);
        let wo = cbs(&encode_recorded(&dev, &relay, "wo", vec![
            cpass("w1", vec![ArcComputeCommand::SetPipeline(wp.clone()), ArcComputeCommand::SetBindGroup { index: 0, num_dynamic_offsets: 0, bind_group: Some(wbg.clone()) }, ArcComputeCommand::DispatchWorkgroups([1, 1, 1])]),
            cpass("w2", vec![ArcComputeCommand::SetPipeline(wp), ArcComputeCommand::SetBindGroup { index: 0, num_dynamic_offsets: 0, bind_group: Some(wbg) }, ArcComputeCommand::DispatchWorkgroups([1, 1, 1])]),
        ]));
        assert_eq!((wo.len(), wo[1].0.as_deref()), (3, Some("(wgpu internal) Pre Pass")));
        assert!(wo[1].1.iter().any(|e| matches!(e, Event::TexBarriers(ts) if ts.contains(&(wgt::TextureUses::STORAGE_WRITE_ONLY, wgt::TextureUses::STORAGE_WRITE_ONLY)))));

        let (mt, mv1) = tex(&dev, wgt::TextureUsages::COPY_DST | wgt::TextureUsages::STORAGE_BINDING | wgt::TextureUsages::TEXTURE_BINDING, 2);
        let (msrc, _) = tex(&dev, wgt::TextureUsages::COPY_SRC, 1);
        let ((mwp, mwbg), (mrp, mrbg)) = (img_compute_pipe(&dev, true, &mv1), img_compute_pipe(&dev, false, &mv1));
        let mip_b = encode_recorded(&dev, &relay, "mip", vec![
            ArcCommand::CopyTextureToTexture {
                src: wgt::TexelCopyTextureInfo { texture: msrc.clone(), mip_level: 0, origin: wgt::Origin3d::ZERO, aspect: wgt::TextureAspect::All },
                dst: wgt::TexelCopyTextureInfo { texture: mt.clone(), mip_level: 0, origin: wgt::Origin3d::ZERO, aspect: wgt::TextureAspect::All },
                size: wgt::Extent3d { width: 4, height: 4, depth_or_array_layers: 1 },
            },
            cpass("m1", vec![
                ArcComputeCommand::SetPipeline(mwp), ArcComputeCommand::SetBindGroup { index: 0, num_dynamic_offsets: 0, bind_group: Some(mwbg) }, ArcComputeCommand::DispatchWorkgroups([1, 1, 1]),
                ArcComputeCommand::SetPipeline(mrp), ArcComputeCommand::SetBindGroup { index: 0, num_dynamic_offsets: 0, bind_group: Some(mrbg) }, ArcComputeCommand::DispatchWorkgroups([1, 1, 1]),
            ]),
        ]);
        assert_eq!(cbs(&mip_b).len(), 2);
        let mut sub = crate::track::DeviceTextureTracker::new(dev.ordered_texture_usages);
        sub.insert_single(&msrc, wgt::TextureUses::UNINITIALIZED);
        sub.insert_single(&mt, wgt::TextureUses::UNINITIALIZED);
        let g = dev.snatchable_lock.read();
        let entering: Vec<_> = sub.set_from_tracker_and_drain_transitions(&mip_b.trackers.textures, &g).filter(|b| b.range.base_mip_level == 1).map(|b| b.usage.to).collect();
        assert_eq!(entering, [wgt::TextureUses::STORAGE_WRITE_ONLY]);
    }
}

#[cfg(metal)]
#[test]
fn metal_hardware_plain_passes_coalesce_into_one_native_cb_before_submit() {
    let inst = unsafe { <hal::metal::Instance as hal::Instance>::init(&hal::InstanceDescriptor {
        name: "metal plain pass", flags: wgt::InstanceFlags::empty(), memory_budget_thresholds: Default::default(), backend_options: Default::default(), telemetry: None, display: None,
    }) }.unwrap();
    let exp: hal::DynExposedAdapter = unsafe { <hal::metal::Instance as hal::Instance>::enumerate_adapters(&inst, None) }.remove(0).into();
    let ts_f = wgt::Features::TIMESTAMP_QUERY | wgt::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
    let wanted = exp.features & ts_f;
    let (dev, q) = Arc::new(Adapter::new(exp)).create_device_and_queue(&wgt::DeviceDescriptor {
        label: None, required_features: wanted, required_limits: wgt::Limits::default(), experimental_features: Default::default(), memory_hints: Default::default(), trace: wgt::Trace::Off,
    }, wgt::InstanceFlags::empty()).unwrap();
    let (cp, rp) = (empty_compute_pipe(&dev), empty_render_pipe(&dev));
    let (_t, view) = tex(&dev, wgt::TextureUsages::RENDER_ATTACHMENT, 1);
    let (s, d) = (buf(&dev, wgt::BufferUsages::COPY_SRC | wgt::BufferUsages::COPY_DST), buf(&dev, wgt::BufferUsages::COPY_SRC | wgt::BufferUsages::COPY_DST));
    let finish = |label: &str, commands: Vec<ArcCommand>| -> usize {
        let enc = dev.create_command_encoder(&Some(Cow::Borrowed(label))).unwrap();
        {
            let mut st = enc.data.lock();
            let CommandEncoderStatus::Recording(data) = &mut *st else { panic!() };
            data.commands = commands;
        }
        let (cb, err) = enc.finish(&wgt::CommandBufferDescriptor { label: Some(Cow::Borrowed(label)) });
        assert!(err.is_none(), "{err:?}");
        cb.take_finished().unwrap().encoder.list.len()
    };
    assert_eq!(finish("frame", vec![
        ArcCommand::CopyBufferToBuffer { src: s.clone(), src_offset: 0, dst: d.clone(), dst_offset: 0, size: Some(64) },
        cpass("c", vec![ArcComputeCommand::SetPipeline(cp.clone()), ArcComputeCommand::DispatchWorkgroups([1, 1, 1])]),
        rpass("r", view, StoreOp::Store, vec![ArcRenderCommand::SetPipeline(rp), ArcRenderCommand::Draw { vertex_count: 3, instance_count: 1, first_vertex: 0, first_instance: 0 }]),
        ArcCommand::CopyBufferToBuffer { src: d.clone(), src_offset: 0, dst: s.clone(), dst_offset: 0, size: Some(64) },
    ]), 1);
    if wanted.contains(ts_f) {
        let ts = dev.create_query_set(&wgt::QuerySetDescriptor { label: None, ty: wgt::QueryType::Timestamp, count: 2 }).unwrap();
        assert!(finish("ts0", vec![
            ArcCommand::WriteTimestamp { query_set: ts, query_index: 0 },
            ArcCommand::CopyBufferToBuffer { src: s.clone(), src_offset: 0, dst: d.clone(), dst_offset: 0, size: Some(0) },
            cpass("p", vec![ArcComputeCommand::SetPipeline(cp.clone()), ArcComputeCommand::DispatchWorkgroups([1, 1, 1])]),
        ]) >= 2);
    }
    q.raw().as_any().downcast_ref::<hal::metal::Queue>().unwrap().enable_strict_event_sync().unwrap();
    assert!(finish("strict", vec![
        cpass("a", vec![ArcComputeCommand::SetPipeline(cp.clone()), ArcComputeCommand::DispatchWorkgroups([1, 1, 1])]),
        cpass("b", vec![ArcComputeCommand::SetPipeline(cp), ArcComputeCommand::DispatchWorkgroups([1, 1, 1])]),
        ArcCommand::CopyBufferToBuffer { src: s, src_offset: 0, dst: d, dst_offset: 0, size: Some(64) },
    ]) >= 3);
}

#[test]
fn native_encoders_that_only_a_burst_needed_are_destroyed_by_later_submissions() {
    let (dev, q, _) = test_device(wgt::Backend::Vulkan, wgt::Features::empty());
    let submit = |count: usize| {
        let buffers = (0..count).map(|_| dev.create_command_encoder(&None).unwrap().finish(&wgt::CommandBufferDescriptor { label: None }).0).collect::<Vec<_>>();
        let index = q.submit(&buffers).unwrap();
        dev.poll(wgt::PollType::Wait { submission_index: Some(index), timeout: None }).unwrap();
        dev.command_allocator.free()
    };
    let steady = submit(2);
    let burst = submit(24);
    assert!(burst >= 24, "the burst used {burst} native encoders");
    assert_eq!(submit(2), burst, "one small submission already destroyed native encoders");
    for _ in 0..64 { submit(2); }
    assert!(submit(2) <= steady, "unused native encoders stay in the pool");
}

#[test]
fn retained_unfinished_encoders_check_out_no_native_encoder_until_they_are_finished() {
    let (dev, q, _) = test_device(wgt::Backend::Vulkan, wgt::Features::empty());
    let cp = empty_compute_pipe(&dev);
    let retire = |index| { dev.poll(wgt::PollType::Wait { submission_index: Some(index), timeout: None }).unwrap(); };
    retire(q.submit(&[]).unwrap());
    let leases = || dev.command_allocator.acquisitions_and_leases();
    let recorded = |count: usize| -> Vec<Arc<CommandEncoder>> {
        (0..count).map(|_| {
            let enc = dev.create_command_encoder(&None).unwrap();
            {
                let mut status = enc.data.lock();
                let CommandEncoderStatus::Recording(data) = &mut *status else { panic!() };
                data.commands.push(cpass("c", vec![ArcComputeCommand::SetPipeline(cp.clone()), ArcComputeCommand::DispatchWorkgroups([1, 1, 1])]));
            }
            enc
        }).collect()
    };
    let [_, idle] = leases();
    let stream = |count: usize| -> usize {
        let [before, _] = leases();
        let encoders = recorded(count);
        assert_eq!(leases(), [before, idle], "{count} recording encoders checked out native encoders");
        let mut highest = 0;
        for (finished, enc) in encoders.into_iter().enumerate() {
            let (cb, err) = enc.finish(&wgt::CommandBufferDescriptor { label: None });
            assert!(err.is_none(), "{err:?}");
            assert_eq!(leases()[0], before + finished + 1, "finishing checks out exactly one native encoder");
            highest = highest.max(leases()[1]);
            retire(q.submit(&[cb]).unwrap());
            assert_eq!(leases()[1], idle, "a retired submission returns its native encoder");
        }
        highest
    };
    assert_eq!([stream(256), stream(2048)], [idle + 1; 2], "the number of retained encoders raised the high-water mark");

    let before = leases();
    drop(recorded(64));
    assert_eq!(leases(), before, "dropping unfinished encoders checked out or returned native encoders");

    let done = Arc::new(AtomicBool::new(false));
    let (cb, err) = dev.create_command_encoder(&None).unwrap().finish(&wgt::CommandBufferDescriptor { label: None });
    assert!(err.is_none(), "{err:?}");
    let index = q.submit(&[cb]).unwrap();
    let flag = done.clone();
    q.on_submitted_work_done(Box::new(move || flag.store(true, Ordering::Release)));
    retire(index);
    assert!(done.load(Ordering::Acquire), "an empty encoder's submission did not complete its callback");
    assert_eq!(leases(), [before[0] + 1, idle]);

    let raw = dev.create_command_encoder(&None).unwrap();
    assert_eq!(leases()[0], before[0] + 1);
    assert!(raw.data.lock().record_as_hal_mut(|data| data.unwrap().encoder.open().is_ok()));
    assert_eq!(leases(), [before[0] + 2, idle + 1], "raw access checks out its native encoder when it opens");
    let (cb, err) = raw.finish(&wgt::CommandBufferDescriptor { label: None });
    assert!(err.is_none(), "{err:?}");
    assert_eq!(leases()[0], before[0] + 2, "finishing a raw encoder checked out a second native encoder");
    retire(q.submit(&[cb]).unwrap());
    assert_eq!(leases()[1], idle);
    let opened = dev.create_command_encoder(&None).unwrap();
    assert!(opened.data.lock().record_as_hal_mut(|data| data.unwrap().encoder.open().is_ok()));
    drop(opened);
    assert_eq!(leases(), [before[0] + 3, idle], "dropping a raw-opened encoder did not return its native encoder once");

    let [acquired, _] = leases();
    let pending = recorded(8);
    let _ = dev.handle_hal_error(hal::DeviceError::Lost);
    for enc in pending {
        assert!(enc.finish(&wgt::CommandBufferDescriptor { label: None }).1.is_some(), "a lost device finished an encoder");
    }
    assert_eq!(leases(), [acquired, idle], "a lost device checked out native encoders");

    let (dev, q, _) = test_device(wgt::Backend::Vulkan, wgt::Features::empty());
    let orphan = dev.create_command_encoder(&None).unwrap();
    drop(q);
    let [acquired, _] = dev.command_allocator.acquisitions_and_leases();
    assert!(orphan.finish(&wgt::CommandBufferDescriptor { label: None }).1.is_some(), "an encoder finished after its queue was dropped");
    assert_eq!(dev.command_allocator.acquisitions_and_leases()[0], acquired, "an encoder without a queue checked out a native encoder");
}

#[test]
fn disjoint_storage_writes_skips_same_write_barrier_but_keeps_source_and_ordinary_barriers() {
    assert!(crate::command::compute::can_encode_plain_metal_compute_pass::<IdReferences>(
        wgt::Backend::Metal, EncodingApi::Wgpu, true, false, false, 0, false,
        &[ComputeCommand::DispatchWorkgroupsDisjointStorageWrites([1, 1, 1])],
    ));
    for backend in [wgt::Backend::Vulkan, wgt::Backend::Dx12] {
        let (dev, _q, relay) = test_device(backend, wgt::Features::empty());
        let (_ot, ov) = tex(&dev, wgt::TextureUsages::STORAGE_BINDING, 1);
        let (_mt, mv) = tex(&dev, wgt::TextureUsages::STORAGE_BINDING | wgt::TextureUsages::TEXTURE_BINDING, 1);
        let (wp, wbg) = img_compute_pipe(&dev, true, &ov);
        let (mwp, mwbg) = img_compute_pipe(&dev, true, &mv);
        let rw_pipe = {
            let mut m = naga::Module::default();
            let s_ty = m.types.insert(naga::Type { name: None, inner: naga::TypeInner::Image { dim: naga::ImageDimension::D2, arrayed: false, class: naga::ImageClass::Sampled { kind: naga::ScalarKind::Float, multi: false } } }, naga::Span::UNDEFINED);
            let w_ty = m.types.insert(naga::Type { name: None, inner: naga::TypeInner::Image { dim: naga::ImageDimension::D2, arrayed: false, class: naga::ImageClass::Storage { format: naga::StorageFormat::Rgba8Unorm, access: naga::StorageAccess::STORE } } }, naga::Span::UNDEFINED);
            let s_var = m.global_variables.append(naga::GlobalVariable { name: Some("s".into()), space: naga::AddressSpace::Handle, binding: Some(naga::ResourceBinding { group: 0, binding: 0 }), ty: s_ty, init: None, memory_decorations: naga::MemoryDecorations::empty() }, naga::Span::UNDEFINED);
            let w_var = m.global_variables.append(naga::GlobalVariable { name: Some("w".into()), space: naga::AddressSpace::Handle, binding: Some(naga::ResourceBinding { group: 0, binding: 1 }), ty: w_ty, init: None, memory_decorations: naga::MemoryDecorations::empty() }, naga::Span::UNDEFINED);
            let mut f = naga::Function::default();
            let es = f.expressions.append(naga::Expression::GlobalVariable(s_var), naga::Span::UNDEFINED);
            let ew = f.expressions.append(naga::Expression::GlobalVariable(w_var), naga::Span::UNDEFINED);
            let qs = f.expressions.append(naga::Expression::ImageQuery { image: es, query: naga::ImageQuery::Size { level: None } }, naga::Span::UNDEFINED);
            let qw = f.expressions.append(naga::Expression::ImageQuery { image: ew, query: naga::ImageQuery::Size { level: None } }, naga::Span::UNDEFINED);
            f.body.push(naga::Statement::Emit(naga::Range::new_from_bounds(qs, qw)), naga::Span::UNDEFINED);
            m.entry_points.push(naga::EntryPoint { name: "main".into(), stage: naga::ShaderStage::Compute, early_depth_test: None, workgroup_size: [1, 1, 1], workgroup_size_overrides: None, function: f, mesh_info: None, task_payload: None, incoming_ray_payload: None });
            let (bgl, e1) = dev.create_bind_group_layout(&BindGroupLayoutDescriptor { label: None, entries: Cow::Borrowed(&[
                wgt::BindGroupLayoutEntry { binding: 0, visibility: wgt::ShaderStages::COMPUTE, ty: wgt::BindingType::Texture { sample_type: wgt::TextureSampleType::Float { filterable: true }, view_dimension: wgt::TextureViewDimension::D2, multisampled: false }, count: None },
                wgt::BindGroupLayoutEntry { binding: 1, visibility: wgt::ShaderStages::COMPUTE, ty: wgt::BindingType::StorageTexture { access: wgt::StorageTextureAccess::WriteOnly, format: wgt::TextureFormat::Rgba8Unorm, view_dimension: wgt::TextureViewDimension::D2 }, count: None },
            ]) });
            assert!(e1.is_none(), "{e1:?}");
            let (pl, e2) = dev.create_pipeline_layout(&PipelineLayoutDescriptor { label: None, bind_group_layouts: Cow::Borrowed(&[Some(bgl.clone())]), immediate_size: 0 });
            assert!(e2.is_none(), "{e2:?}");
            let sm = dev.create_shader_module(&ShaderModuleDescriptor { label: None, runtime_checks: Default::default() }, ShaderModuleSource::Naga(Cow::Owned(m))).unwrap();
            let (p, err) = dev.create_compute_pipeline(ComputePipelineDescriptor { label: None, layout: Some(pl), stage: ProgrammableStageDescriptor { module: sm, entry_point: Some(Cow::Borrowed("main")), constants: Default::default(), zero_initialize_workgroup_memory: false }, cache: None });
            assert!(err.is_none(), "{err:?}");
            let bg = dev.create_bind_group(ResolvedBindGroupDescriptor { label: None, layout: bgl, entries: Cow::Owned(vec![
                BindGroupEntry { binding: 0, resource: ResolvedBindingResource::TextureView(mv.clone()) },
                BindGroupEntry { binding: 1, resource: ResolvedBindingResource::TextureView(ov.clone()) },
            ]) }).unwrap();
            (p, bg)
        };

        let mut cmds = vec![
            ArcComputeCommand::SetPipeline(wp.clone()),
            ArcComputeCommand::SetBindGroup { index: 0, num_dynamic_offsets: 0, bind_group: Some(wbg.clone()) },
            ArcComputeCommand::DispatchWorkgroups([1, 1, 1]),
        ];
        cmds.extend(std::iter::repeat_n(ArcComputeCommand::DispatchWorkgroupsDisjointStorageWrites([1, 1, 1]), 15));
        let recorded = cbs(&encode_recorded(&dev, &relay, "disjoint16", vec![cpass("d16", cmds)]));
        let pass_events = &recorded.iter().find(|c| c.1.contains(&Event::Compute(Some("d16".into())))).unwrap().1;
        assert!(!pass_events.iter().any(|e| matches!(e, Event::TexBarriers(_))), "{backend:?}: disjoint writes emitted intra-pass barriers: {pass_events:?}");

        let ord = cbs(&encode_recorded(&dev, &relay, "ord", vec![cpass("ord", vec![
            ArcComputeCommand::SetPipeline(wp.clone()),
            ArcComputeCommand::SetBindGroup { index: 0, num_dynamic_offsets: 0, bind_group: Some(wbg.clone()) },
            ArcComputeCommand::DispatchWorkgroups([1, 1, 1]),
            ArcComputeCommand::DispatchWorkgroupsDisjointStorageWrites([1, 1, 1]),
            ArcComputeCommand::DispatchWorkgroups([1, 1, 1]),
        ])]));
        let ord_barriers: Vec<_> = ord.iter().find(|c| c.1.contains(&Event::Compute(Some("ord".into())))).unwrap().1
            .iter().filter_map(|e| match e { Event::TexBarriers(ts) => Some(ts.clone()), _ => None }).collect();
        assert_eq!(ord_barriers, vec![vec![(wgt::TextureUses::STORAGE_WRITE_ONLY, wgt::TextureUses::STORAGE_WRITE_ONLY)]], "{backend:?}: {ord_barriers:?}");

        let src_bar = cbs(&encode_recorded(&dev, &relay, "src", vec![cpass("src", vec![
            ArcComputeCommand::SetPipeline(mwp),
            ArcComputeCommand::SetBindGroup { index: 0, num_dynamic_offsets: 0, bind_group: Some(mwbg) },
            ArcComputeCommand::DispatchWorkgroups([1, 1, 1]),
            ArcComputeCommand::SetPipeline(wp),
            ArcComputeCommand::SetBindGroup { index: 0, num_dynamic_offsets: 0, bind_group: Some(wbg) },
            ArcComputeCommand::DispatchWorkgroups([1, 1, 1]),
            ArcComputeCommand::SetPipeline(rw_pipe.0),
            ArcComputeCommand::SetBindGroup { index: 0, num_dynamic_offsets: 0, bind_group: Some(rw_pipe.1) },
            ArcComputeCommand::DispatchWorkgroupsDisjointStorageWrites([1, 1, 1]),
        ])]));
        let src_barriers: Vec<_> = src_bar.iter().find(|c| c.1.contains(&Event::Compute(Some("src".into())))).unwrap().1
            .iter().filter_map(|e| match e { Event::TexBarriers(ts) => Some(ts.clone()), _ => None }).collect();
        assert_eq!(src_barriers, vec![vec![(wgt::TextureUses::STORAGE_WRITE_ONLY, wgt::TextureUses::RESOURCE)]], "{backend:?}: {src_barriers:?}");
    }
}
