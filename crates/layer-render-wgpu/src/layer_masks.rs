//! Sparse working visibility masks. Geometry and brush instances stay GPU-resident.
use super::*;
use std::collections::BTreeMap;
use wgpu::util::DeviceExt;

#[derive(Clone)]
pub(super) struct MaskPage {
    pixels: crate::resident::Resident<MaskPixels>,
    _charge: Option<Arc<crate::residency::Charge>>,
}
#[derive(Clone)]
pub(super) struct MaskPixels {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
}
impl crate::resident::Storage for MaskPixels {
    fn storage_bytes(&self)->u64 {texture_bytes(&self.texture)}
}
impl crate::resident::TextureStorage for MaskPixels {
    fn texture(&self)->&wgpu::Texture {&self.texture}
    fn view(&self)->&wgpu::TextureView {&self.view}
}
impl MaskPage {
    pub fn new(device: &PipelineDevice, tier: &Arc<crate::residency::Tier>) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sparse layer mask page"),
            size: wgpu::Extent3d {
                width: PAGE_SIZE,
                height: PAGE_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: device.scalar_format(),
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST
                | if device.scalar_format() == wgpu::TextureFormat::R32Float {
                    wgpu::TextureUsages::STORAGE_BINDING
                } else { wgpu::TextureUsages::empty() },
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let charge = Arc::new(tier.charge(texture_bytes(&texture)));
        Self { pixels: crate::resident::Resident::unwritten(MaskPixels {texture,view}), _charge: Some(charge) }
    }
    pub fn discharge(&mut self) { self._charge = None; }
    pub fn read(&self,name:impl Into<layer_core::raster::ContentVersion>,submission:Option<&submission::Submission>)
        ->Result<crate::resident::Read<'_,MaskPixels>,GpuRasterError> {
        self.pixels.read(name,submission).ok_or(GpuRasterError::NotReady)
    }
    pub fn initialize<'a>(&'a mut self,submission:&'a submission::Submission)->Result<crate::resident::RasterWrite<'a,MaskPixels>,GpuRasterError> {
        self.pixels.initialize(submission).ok_or(GpuRasterError::Invariant("prepared output was already initialized"))
    }
    pub fn write<'a>(&'a mut self,intent:&crate::raster::contents::Intent,submission:&'a submission::Submission)
        ->Result<crate::resident::RasterWrite<'a,MaskPixels>,GpuRasterError> {
        self.pixels.write(intent,submission).ok_or(GpuRasterError::Invariant("accepted destination is not writable"))
    }
    pub fn storage_bytes(&self)->u64 {self.pixels.storage_bytes()}
    pub fn allocation_identity(&self)->usize {self.pixels.allocation_identity()}
    pub fn has_name(&self,name:&layer_core::raster::ContentVersion)->bool {self.pixels.has_name(name)}
    pub fn revise<'a>(&'a mut self,name:&layer_core::raster::ContentVersion,submission:&'a submission::Submission)
        ->Result<crate::resident::RasterWrite<'a,MaskPixels>,GpuRasterError> {
        self.pixels.revise(name,submission).ok_or(GpuRasterError::Invariant("accepted destination is not writable"))
    }
    pub fn pixels_mut(&mut self) -> &mut crate::resident::Resident<MaskPixels> { &mut self.pixels }
    pub fn clear(&mut self,encoder:&mut submission::CommandEncoder,value:f64,name:impl Into<layer_core::raster::ContentVersion>)->Result<(),GpuRasterError> {
        let receipt=encoder.submission();let write=self.pixels.overwrite(&receipt).ok_or(GpuRasterError::Invariant("accepted destination is not writable"))?;
        drop(encoder.color_pass("mask materialization",&write.value().view,wgpu::LoadOp::Clear(wgpu::Color {r:value,g:value,b:value,a:value})));
        write.publish(name);Ok(())
    }
}
pub(super) type CommandCoverage = (SourceTarget, u32, bool);
pub(super) const SETTLE_COMMAND: u32 = u32::MAX;
pub(super) fn preview_command(index: usize) -> u32 { SETTLE_COMMAND - 1 - index as u32 }

pub(super) fn underfill_coverage(operation: &layer_core::RasterOperation) -> Option<layer_core::CoverageSnapshot> {
    let layer_core::RasterOperationKind::Fill { underfill: Some(selection), .. } = &operation.kind else { return None; };
    let mut coverage = layer_core::CoverageSnapshot::reveal_all(operation.coverage.target, operation.coverage.source.domain, [0; 2]);
    coverage.source.default_coverage = f32::from(selection.inverted);
    coverage.selection = Some(selection.clone());
    Some(coverage)
}

pub(super) fn command_page_needed(coverage:&layer_core::CoverageSnapshot,underfill:bool,coordinate:[u32;2])->bool {
    let Some(selection)=&coverage.selection else {return false;};
    let page=page_rect(coordinate);
    if page.intersect(pixel_rect(selection.bounds(),coverage.source.domain)).is_empty() {return false;}
    if underfill && coverage.source.default_coverage==0. && coverage.use_.offset==[0;2] && !coverage.use_.inverted
        && !selection.inverted && selection.affine==layer_core::Affine::IDENTITY
        && let layer_core::SelectionShape::Pixels(pixels)=&selection.shape {
        return pixels.coverage_bounds_in([page.min_x(),page.min_y(),page.max_x(),page.max_y()])!=[0;4];
    }
    true
}

#[derive(Clone, Default)]
pub(super) struct SnapshotMasks {
    pub definitions: BTreeMap<SourceTarget, layer_core::CoverageSource>,
    pub pages: BTreeMap<(SourceTarget, [u32; 2]), MaskPage>,
    previews:BTreeMap<(SourceTarget,[u32;2]),MaskPreview>,
    pub(crate) _lease: Option<Arc<effect_analysis::Lease>>,
}

#[derive(Clone)]
pub(super) struct MaskPreview {
    pub page:MaskPage,
    pub base:layer_core::raster::ContentVersion,
    pub version:layer_core::raster::ContentVersion,
}
impl MaskPreview {
    pub fn matches(&self,selected:&layer_core::raster::ContentVersion)->bool {
        match self.base.matches(selected) {
            Some(equal)=>equal,
            None=>self.base.authored()==selected.authored(),
        }
    }
}

pub(super) struct MaskRenderer {
    pub definitions: BTreeMap<SourceTarget, layer_core::authored::CoverageSource>,
    pub pages: BTreeMap<(SourceTarget, [u32; 2]), MaskPage>,
    pub command_pages: BTreeMap<(CommandCoverage, [u32; 2]), MaskPage>,
    pub(super) previews: BTreeMap<(SourceTarget, [u32; 2]), MaskPreview>,
    command_definitions: BTreeMap<CommandCoverage, layer_core::CoverageSnapshot>,
    pub snapshots: BTreeMap<CommandCoverage, SnapshotMasks>,
    pipelines: Arc<Pipelines>,
    tier: Arc<crate::residency::Tier>,
}
pub(super) struct Pipelines {
    pub(super) brush: [Deferred<wgpu::RenderPipeline>; 6],
    pub(super) initialize: Deferred<wgpu::RenderPipeline>,
    init_layout: crate::bindings::Layout,
    empty_selection: wgpu::Buffer,
}
impl MaskRenderer {
    pub(super) fn brush_index(style: &layer_render::DabStyle) -> usize {
        let shape = if style.hard_contact() { 2 } else { usize::from(style.contact.is_some_and(|c| c.dry.is_some())) };
        shape * 2 + usize::from(style.mode == DabMode::Erase)
    }
    pub fn from_pipelines(pipelines: Arc<Pipelines>, tier: &Arc<crate::residency::Tier>) -> Self {
        Self { definitions: BTreeMap::new(), pages: BTreeMap::new(), command_pages: BTreeMap::new(),
            previews: BTreeMap::new(), command_definitions: BTreeMap::new(), snapshots: BTreeMap::new(), pipelines, tier: tier.clone() }
    }
}
impl std::ops::Deref for MaskRenderer {
    type Target = Pipelines;
    fn deref(&self) -> &Self::Target { &self.pipelines }
}
impl Pipelines {
    pub fn new(device: &PipelineDevice, style: &wgpu::BindGroupLayout, target: &wgpu::BindGroupLayout,
        advanced_texture: &wgpu::BindGroupLayout) -> Self {
        let shader = {
            let device = device.for_recipe();
            Deferred::new(move || {
                device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("mask coverage brush"),
                    source: wgpu::ShaderSource::Wgsl(compose_wgsl(&[
                        include_str!("round_fade.wgsl"),
                        include_str!("analytic_coverage.wgsl"),
                        include_str!("brush.wgsl"),
                        include_str!("selection_clip.wgsl"),
                        include_str!("symmetry.wgsl"),
                    ])),
                })
            })
        };
        let analytic = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mask analytic layout"),
            bind_group_layouts: &[Some(style), Some(target)],
            immediate_size: 0,
        });
        let relief_shader = advanced_brush_shader(device);
        let hard_shader = Deferred::wgsl(device, "hard contact mask brush", dry_material::hard_mask_source());
        let contact = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mask relief contact layout"),
            bind_group_layouts: &[Some(style), Some(target), Some(advanced_texture)],
            immediate_size: 0,
        });
        let brush = std::array::from_fn(|i| {
            let blend = wgpu::BlendComponent {
                src_factor: if i % 2 == 0 {
                    wgpu::BlendFactor::One
                } else {
                    wgpu::BlendFactor::Zero
                },
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            };
            let (device, analytic, contact, shader) = (
                device.for_recipe(),
                analytic.clone(),
                contact.clone(),
                [&shader, &relief_shader, &hard_shader][i / 2].clone(),
            );
            Deferred::pipeline(move |mode| {
                brush_pipeline_format_recipe(
                    mode,
                    &device,
                    if i < 2 { &analytic } else { &contact },
                    &shader,
                    ["analytic_fragment", "coverage_fragment", "contact_fragment"][i / 2],
                    wgpu::BlendState {
                        color: blend,
                        alpha: blend,
                    },
                    if device.portable_blend() { wgpu::TextureFormat::Rgba32Float } else { device.scalar_format() },
                    "mask coverage brush",
                )
            })
        });
        let init_layout = crate::bindings::layout(device, "selection coverage layout", &[
            crate::bindings::buffer(
                0,
                wgpu::ShaderStages::FRAGMENT,
                wgpu::BufferBindingType::Uniform,
                false,
                None,
            ),
            crate::bindings::buffer(
                1,
                wgpu::ShaderStages::FRAGMENT,
                wgpu::BufferBindingType::Storage { read_only: true },
                false,
                None,
            ),
        ]);
        let init_shader = {
            let device = device.for_recipe();
            Deferred::new(move || {
                device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("polygon selection coverage"),
                    source: wgpu::ShaderSource::Wgsl(compose_wgsl(&[
                        include_str!("selection.wgsl"),
                        &include_str!("selection_clip.wgsl").replace("@group(1)", "@group(0)"),
                    ])),
                })
            })
        };
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("selection initialization"),
            bind_group_layouts: &[Some(&init_layout)],
            immediate_size: 0,
        });
        let initialize = {
            let (device, layout, init_shader) =
                (device.for_recipe(), layout.clone(), init_shader.clone());
            Deferred::pipeline(move |mode| {
                fullscreen_pipeline_recipe(
                    mode,
                    &device,
                    &layout,
                    &init_shader,
                    "fragment_main",
                    None,
                    device.scalar_format(),
                    "antialiased mask selection",
                )
            })
        };
        Self {
            brush,
            initialize,
            init_layout,
            empty_selection: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("empty mask selection"),
                size: 48,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            }),
        }
    }
}
impl MaskRenderer {
    pub fn bind_snapshot(&mut self, command: CommandCoverage) -> Option<SnapshotMasks> {
        let snapshot = self.snapshots.get_mut(&command)?;
        Some(SnapshotMasks {
            definitions: std::mem::replace(&mut self.definitions, std::mem::take(&mut snapshot.definitions)),
            pages: std::mem::replace(&mut self.pages, std::mem::take(&mut snapshot.pages)),
            previews:std::mem::replace(&mut self.previews,std::mem::take(&mut snapshot.previews)),
            _lease: None,
        })
    }
    pub fn restore_snapshot(&mut self, command: CommandCoverage, live: SnapshotMasks) {
        let snapshot = self.snapshots.get_mut(&command).expect("prepared bake mask inventory");
        snapshot.definitions = std::mem::replace(&mut self.definitions, live.definitions);
        snapshot.pages = std::mem::replace(&mut self.pages, live.pages);
        snapshot.previews=std::mem::replace(&mut self.previews,live.previews);
    }
    pub fn is_mask(_scene: SceneView<'_>, target: SourceTarget) -> bool { matches!(target, SourceTarget::Coverage(_)) }
    pub fn prepare(
        &mut self,
        device: &PipelineDevice,
        encoder: &mut crate::submission::CommandEncoder,
        inputs: (SceneView<'_>, &[DabBatch],Option<&layer_render::FillPreview>),
        extent: [u32; 2],
        reset: bool,
        selections: &mut selection_clip::SelectionClip,
    ) -> Result<(), GpuRasterError> {
        self.prepare_regions(device, encoder, inputs, extent, reset, selections, None)
    }
    /// Prepare only the mask-local pages needed by an isolated region capture.
    /// Existing GPU polygon/pixel coverage rules are shared with live editing.
    #[expect(clippy::too_many_arguments, reason = "Mask preparation borrows device, inputs, selection storage, and dirty regions independently")]
    pub fn prepare_regions(
        &mut self,
        device: &PipelineDevice,
        encoder: &mut crate::submission::CommandEncoder,
        inputs: (SceneView<'_>, &[DabBatch],Option<&layer_render::FillPreview>),
        _extent: [u32; 2],
        reset: bool,
        selections: &mut selection_clip::SelectionClip,
        regions: Option<&std::collections::HashMap<SourceTarget, PixelRect>>,
    ) -> Result<(), GpuRasterError> {
        let (scene,batches,fill)=inputs;
        if reset {
            self.previews.clear();
            self.pages.clear();
            self.command_pages.clear();
        }
        let commands: BTreeMap<_, _> = batches.iter().filter_map(|batch| {
            let DabBatchKind::RasterOperation(index) = batch.kind else { return None; };
            let operation = scene.operations(batch.target)?.get(index as usize)?;
            Some(((batch.target, index, false), operation))
        }).chain(fill.into_iter().flat_map(|fill|fill.operations.iter().enumerate().map(|(index,operation)|((fill.target,preview_command(index),false),operation)))).collect();
        let coverages: BTreeMap<_, _> = commands.iter().flat_map(|(key, operation)| {
            std::iter::once((*key, operation.coverage.clone())).chain(underfill_coverage(operation).map(|coverage| ((key.0, key.1, true), coverage)))
        }).collect();
        let same = |stored: Option<&layer_core::CoverageSnapshot>, coverage: &layer_core::CoverageSnapshot|
            stored.is_some_and(|stored| stored.source == coverage.source && stored.selection == coverage.selection);
        self.command_pages.retain(|(key, coordinate), page| coverages.get(key).is_some_and(|coverage|
            crate::raster::contents::command_mask(&coverage.source, coverage.selection.as_ref(), *coordinate).map_or(true, |name| page.has_name(&name))));
        for (key, coverage) in &coverages {
            let source = &coverage.source;
            let authored = SourceTarget::Coverage(coverage.use_.source);
            if !same(self.command_definitions.get(key), coverage) && coverage.selection.is_none() && self.definitions.get(&authored) == Some(source) {
                for ((target, coordinate), page) in &self.pages {
                    if *target == authored { self.command_pages.insert((*key, *coordinate), page.clone()); }
                }
            }
            let mut needed:std::collections::BTreeSet<_> = coverage.selection.as_ref().map_or_else(Default::default,
                |selection| page_coordinates(pixel_rect(selection.bounds(), source.domain)).collect());
            needed.retain(|coordinate|command_page_needed(coverage,key.2,*coordinate));
            initialize_pages(&mut self.command_pages, *key, source, coverage.selection.as_ref(), needed, regions.is_some(),
                device, &self.tier, encoder, selections, &self.pipelines.initialize, &self.pipelines.init_layout, &self.pipelines.empty_selection)?;
        }
        self.snapshots.retain(|key, _| commands.get(key).is_some_and(|operation| matches!(operation.kind,
            layer_core::RasterOperationKind::Bake { .. } | layer_core::RasterOperationKind::FrequencyDetail { .. })));
        for (key, operation) in &commands {
            let (snapshot, scope) = match &operation.kind {
                layer_core::RasterOperationKind::Bake { scene, scope, .. }
                | layer_core::RasterOperationKind::FrequencyDetail { scene, scope, .. } => (scene, scope),
                _ => continue,
            };
            let retained = snapshot.view().with_scope(scope);
            let definitions: BTreeMap<_, _> = retained.artwork().coverage.iter().filter(|(handle, _, _)| {
                retained.source_owner(SourceTarget::Coverage(*handle)).is_some_and(|owner| retained.visible(owner))
            }).map(|(handle, _, source)| (SourceTarget::Coverage(handle), source.clone())).collect();
            let stored = self.snapshots.entry(*key).or_default();
            stored.pages.retain(|(target, _), _| stored.definitions.get(target) == definitions.get(target)
                && definitions.contains_key(target));
            for (&target, source) in &definitions {
                if stored.definitions.get(&target) != Some(source) && self.definitions.get(&target) == Some(source) {
                    for ((id, coordinate), page) in &self.pages {
                        if *id == target { stored.pages.insert((target, *coordinate), page.clone()); }
                    }
                }
            }
            stored.definitions = definitions;
        }
        self.command_definitions = coverages;
        let definitions: BTreeMap<_, _> = scene.artwork().coverage.iter()
            .filter(|(h, _, _)| scene.source_owner(SourceTarget::Coverage(*h)).is_some())
            .map(|(h, _, source)| (SourceTarget::Coverage(h), source.clone())).collect();
        self.pages.retain(|(id, coordinate), _| {
            definitions.contains_key(id)
                && regions.is_none_or(|regions| {
                    regions.get(id).is_some_and(|region| !page_rect(*coordinate).intersect(*region).is_empty())
                })
        });
        self.definitions = definitions;
        for (&target, mask) in &self.definitions {
            let extent = mask.domain;
            let mut needed = std::collections::BTreeSet::new();
            let transforms = |batch: &DabBatch| {
                matches!(batch.kind, DabBatchKind::RasterOperation(index)
                    if mask.operations.get(index as usize)
                        .is_some_and(|op| matches!(op.kind, layer_core::RasterOperationKind::Transform(_))))
            };
            for batch in batches.iter().filter(|b| {
                b.target == target
                    && !transforms(b)
                    && !(is_stamp_batch(b) && b.style.is_stamp() && !b.stroke_end)
            }) {
                needed.extend(page_coordinates(batch_pixel_rect(batch, extent)));
            }
            initialize_pages(&mut self.pages, target, mask, None, needed, regions.is_some(),
                device, &self.tier, encoder, selections, &self.pipelines.initialize, &self.pipelines.init_layout, &self.pipelines.empty_selection)?;
        }
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
fn initialize_pages<K: Copy + Ord>(
    pages: &mut BTreeMap<(K, [u32; 2]), MaskPage>, target: K,
    source: &layer_core::CoverageSource, selection: Option<&layer_core::Selection>, needed: std::collections::BTreeSet<[u32; 2]>, bounded: bool,
    device: &PipelineDevice, tier: &Arc<crate::residency::Tier>, encoder: &mut crate::submission::CommandEncoder,
    selections: &mut selection_clip::SelectionClip, initialize: &Deferred<wgpu::RenderPipeline>,
    init_layout: &crate::bindings::Layout, empty_selection: &wgpu::Buffer,
) -> Result<(), GpuRasterError> {
    let extent = source.domain;
    let missing: Vec<_> = needed
        .into_iter()
        .filter(|c| !pages.contains_key(&(target, *c)))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    if let Some(selection) = selection {
        let region = bounded.then(|| {
            missing
                .iter()
                .fold(PixelRect::EMPTY, |region, c| region.union(page_rect(*c)))
                .intersect(PixelRect::full(extent))
        });
        selections.prepare_region(
            device,
            encoder,
            extent,
            &std::sync::Arc::new(selection.clone()),
            region,
        )?;
    }
    let coverage = if selection.is_some() {
        selections.buffer.as_ref().unwrap()
    } else {
        empty_selection
    };
    for coordinate in missing {
        let mut page=MaskPage::new(device, tier);
        let receipt=encoder.submission();
        let write=page.initialize(&receipt)?;
        let data = [
            coordinate[0] as f32 * PAGE_SIZE as f32,
            coordinate[1] as f32 * PAGE_SIZE as f32,
            f32::from(selection.is_some()),
            source.default_coverage,
        ];
        let bytes: Vec<u8> = data.iter().flat_map(|v| v.to_ne_bytes()).collect();
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mask page initialization"),
            contents: &bytes,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let binding = crate::bindings::group(device, "mask initial coverage", init_layout, [
            buffer.as_entire_binding(),
            coverage.as_entire_binding(),
        ]);
        let mut pass = encoder.color_pass(
            "mask initialize page",
            &write.value().view,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        );
        pass.set_pipeline(initialize);
        pass.set_bind_group(0, &binding, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        let name=if selection.is_some() {crate::raster::contents::command_mask(source,selection,coordinate)?}
            else {crate::raster::contents::mask_default(source.domain,source.default_coverage,coordinate)};
        write.publish(name);
        pages.insert((target, coordinate), page);
    }
    Ok(())
}

impl WgpuRasterizer {
    #[cfg(not(target_arch="wasm32"))]
    pub(crate) fn restore_mask_page(&mut self,blob:&Arc<layer_core::raster::TileBlob>,name:layer_core::raster::ContentVersion)->Result<MaskPage,GpuRasterError> {
        let mut page=MaskPage::new(&self.device,&self.raster_tiers.paint);
        self.submit_restore(|r,scene,encoder| {
            if r.source_tiles.borrow().uploads_full(crate::residency::Class::Authored) {scene::Scene::submit_source_uploads(r,encoder,crate::residency::Class::Authored)?;}
            let receipt=encoder.submission();let write=page.initialize(&receipt)?;
            scene.restore_native_scalars(r,&[crate::native_tiles::scalar::NativeScalarRestore {blob,working:&write.value().texture}],encoder)?;
            write.publish(name);Ok(())
        })?;
        Ok(page)
    }

    pub(super) fn apply_coverage_fill_preview(
        &mut self,
        packet: FramePacket<'_>,
        fill: &layer_render::FillPreview,
        operation: &layer_core::RasterOperation,
        encoder: &mut crate::submission::CommandEncoder,
    ) -> Result<(), GpuRasterError> {
        let extent = packet.scene.target_extent(fill.target);
        let damage = pixel_rect(operation.bounds(extent), extent);
        for coordinate in page_coordinates(damage) {
            let key = (fill.target, coordinate);
            let receipt = encoder.submission();
            let intent = self.raster_intent(fill.target, layer_core::raster::RasterPlane::Mask, coordinate)?;
            let version = self.preview_expected(
                fill.target,
                layer_core::raster::RasterPlane::Mask,
                coordinate,
                scene::PreviewStage::Final,
            )?;
            if self.layer_masks.previews.get(&key)
                .is_some_and(|preview| preview.matches(intent.version()) && preview.page.read(&version, Some(&receipt)).is_ok())
            {
                continue;
            }
            let Some(source) = self.layer_masks.command_pages.get(&((fill.target, preview_command(0), false), coordinate)).cloned() else {
                continue;
            };
            let name = crate::raster::contents::command_mask(
                &operation.coverage.source,
                operation.coverage.selection.as_ref(),
                coordinate,
            )?;
            let read = source.read(name, Some(&receipt))?;
            let mut page = self.layer_masks.previews.get(&key)
                .map_or_else(|| MaskPage::new(&self.device, &self.raster_tiers.paint), |preview| preview.page.clone());
            let write = page.pixels.overwrite(&receipt)
                .ok_or(GpuRasterError::Invariant("accepted destination is not writable"))?;
            encoder.copy_texture_to_texture(
                read.value().texture.as_image_copy(),
                write.value().texture.as_image_copy(),
                wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 },
            );
            write.encoded(&version).publish(&receipt);
            self.layer_masks.previews.insert(key, MaskPreview { page, base: intent.version().clone(), version });
        }
        Ok(())
    }

    pub(super) fn encode_mask_dabs(
        &mut self,
        encoder: &mut crate::submission::CommandEncoder,
        packet: FramePacket<'_>,
        batches: &[DabBatch],
        committed: &[(SourceTarget, u32)],
        stamp_lead: Option<&[crate::stamp_lead::StampLead]>,
    ) -> Result<(), GpuRasterError> {
        let prediction = stamp_lead.is_some();
        let scene = packet.scene;
        for (index, batch) in batches
            .iter()
            .enumerate()
            .filter(|(_, b)| MaskRenderer::is_mask(scene, b.target) && (b.kind==DabBatchKind::Preview)==prediction)
        {
            if let DabBatchKind::RasterOperation(op) = batch.kind {
                if !committed.contains(&(batch.target, op)) {
                    let operation = &scene.operations(batch.target)
                        .ok_or(GpuRasterError::MissingPaintLayer(batch.target))?
                        [op as usize];
                    if operation.kind == layer_core::RasterOperationKind::Coverage {
                        for coordinate in page_coordinates(batch_pixel_rect(batch, self.target_extent(batch.target))) {
                            if let Some(page) = self.layer_masks.command_pages.get(&((batch.target, op, false), coordinate)).cloned() {
                                let receipt=encoder.submission();let intent=self.raster_intent(batch.target,layer_core::raster::RasterPlane::Mask,coordinate)?;
                                let name=crate::raster::contents::command_mask(&operation.coverage.source,operation.coverage.selection.as_ref(),coordinate)?;
                                let written=page.read(name,Some(&receipt))?.replace(&intent,&receipt);
                                self.layer_masks.pages.insert((batch.target, coordinate), page);
                                self.record_raster_write(batch.target,written)?;
                            }
                        }
                        continue;
                    }
                    if !matches!(operation.kind, layer_core::RasterOperationKind::Transform(_)) {
                        let mut compositor = self.scene.take().map(Ok).unwrap_or_else(|| scene::Scene::new(self))?;
                        let damage = batch_pixel_rect(batch, self.target_extent(batch.target));
                        let result = compositor.apply_operation(self, packet, batch.target, scene::PaintOperation::Stored(op as usize), damage, encoder);
                        self.scene = Some(compositor);
                        result?;
                        continue;
                    }
                    let mut transforms = self.transforms.take().unwrap();
                    let result = transforms.apply(
                        self,
                        encoder,
                        batch.target,
                        op,
                        operation,
                    );
                    self.transforms = Some(transforms);
                    result?;
                }
                continue;
            }
            if is_stamp_batch(batch) {
                let handled_by_live_preview = prediction
                    && self.live_edit_frame.is_some_and(|live| {
                        live.mode == layer_render::LiveEditFrameMode::Preview && live.target == batch.target
                    });
                if !handled_by_live_preview {
                    if batch.dab_count > 0 {
                        if let Some(lead) = stamp_lead {
                            self.encode_stamp_preview(encoder, FramePacket { dab_batches: batches, ..packet }, batch, lead, false)?;
                        } else {
                            self.encode_stamp_batch(encoder, batch, packet.dabs, false, packet.view, false)?;
                        }
                    }
                    if !prediction && batch.stroke_end {
                        let cooperative = packet.commit_rasters
                            && batches[index + 1..].iter().all(|b| b.kind == DabBatchKind::Preview);
                        self.begin_stamp_merge(encoder, batch.target, batch.stroke_id, cooperative)?;
                    }
                }
                continue;
            }
            if batch.dab_count == 0 {
                continue;
            }
            self.prepare_target_selection(encoder, &batch.style, self.target_extent(batch.target))?;
            let damage = batch_pixel_rect(batch, self.target_extent(batch.target));
            for coordinate in page_coordinates(damage) {
                let default=self.layer_masks.definitions.get(&batch.target).map_or(1.,|mask|mask.default_coverage);
                self.accepted_raster_output(batch.target,RasterOutput::Mask(coordinate,default.to_bits()))?;
                let key = (batch.target, coordinate);
                let receipt=encoder.submission();let intent=self.raster_intent(batch.target,layer_core::raster::RasterPlane::Mask,coordinate)?;
                let predicted=batch.kind==DabBatchKind::Preview;
                let mut version=if predicted {self.preview_expected(batch.target,layer_core::raster::RasterPlane::Mask,coordinate,scene::PreviewStage::BeforeBatch(index))?}
                    else {intent.version().clone()};
                if predicted && !self.layer_masks.previews.get(&key).is_some_and(|preview|preview.page.read(&version,Some(&receipt)).is_ok()) {
                    let seed=self.preview_expected(batch.target,layer_core::raster::RasterPlane::Mask,coordinate,scene::PreviewStage::Seed)?;
                    if version.matches(&seed)!=Some(true) {return Err(GpuRasterError::Invariant("prepared encode mask dabs state is inconsistent"));}
                    let base=self.layer_masks.pages.get(&key).ok_or(GpuRasterError::Invariant("prepared encode mask dabs state is inconsistent"))?;
                    let read=base.read(intent.version(),Some(&receipt))?;
                    let mut preview=self.layer_masks.previews.get(&key).map_or_else(||MaskPage::new(&self.device,&self.raster_tiers.paint),|preview|preview.page.clone());
                    let write=preview.pixels.overwrite(&receipt).ok_or(GpuRasterError::Invariant("accepted destination is not writable"))?;
                    encoder.copy_texture_to_texture(read.value().texture.as_image_copy(), write.value().texture.as_image_copy(),
                        wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 });
                    write.encoded(&seed).publish(&encoder.submission());
                    self.layer_masks.previews.insert(key,MaskPreview {page:preview,base:intent.version().clone(),version:seed});
                }
                let mut page=if predicted {self.layer_masks.previews.remove(&key).map(|preview|preview.page)}else {self.layer_masks.pages.remove(&key)}
                    .ok_or(GpuRasterError::Invariant("prepared encode mask dabs state is inconsistent"))?;
                let result=(|| {
                let write=if predicted {page.revise(&version,&receipt)?}else {page.write(&intent,&receipt)?};
                let pixels=write.value();
                let brush = MaskRenderer::brush_index(&batch.style);
                let pipeline = &self.layer_masks.brush[brush];
                let source = self.device.portable_blend().then(|| self.portable_blend.source(&self.device,&pixels.view,wgpu::TextureFormat::Rgba32Float));
                let count = if source.is_some() { batch.dab_count } else { 1 };
                for dab in 0..count {
                let mut pass = encoder.color_pass(
                    "incremental visibility mask brush",
                    source.as_ref().unwrap_or(&pixels.view),
                    if source.is_some() { wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT) } else { wgpu::LoadOp::Load },
                );
                let local = damage
                    .intersect(page_rect(coordinate))
                    .page_local(coordinate);
                pass.set_scissor_rect(local.min_x(), local.min_y(), local.width(), local.height());
                pass.set_pipeline(pipeline);
                pass.set_bind_group(
                    0,
                    &self.style_bind_group,
                    &[index as u32 * self.style_stride as u32],
                );
                pass.set_bind_group(
                    1,
                    self.paint_target_binding(&batch.style),
                    &[self.layer_target_offset(batch.target, coordinate)],
                );
                if brush >= 2 {
                    let key = Self::texture_set_key(&batch.style);
                    pass.set_bind_group(2, &self.texture_sets.iter().find(|s| s.key == key)
                        .expect("mask contact textures are prepared before encoding").bind_group, &[]);
                }
                let start = batch.first_dab as u64 * mem::size_of::<DabGpu>() as u64;
                pass.set_vertex_buffer(
                    0,
                    self.dab_buffer.slice(
                        start..start + batch.dab_count as u64 * mem::size_of::<DabGpu>() as u64,
                    ),
                );
                pass.draw(0..4, if source.is_some() { dab..dab+1 } else { 0..batch.dab_count });
                drop(pass);
                if let Some(source) = &source {
                    self.portable_blend.apply(&self.device,encoder,source,&pixels.view,local,u32::from(batch.style.mode == DabMode::Erase));
                }
                }
                version=if predicted {self.preview_expected(batch.target,layer_core::raster::RasterPlane::Mask,coordinate,scene::PreviewStage::AfterBatch(index))?}
                    else {layer_core::raster::ContentName::fresh().into()};
                let written=write.encoded(&version).publish(&encoder.submission());
                if !predicted {self.record_raster_write(batch.target,written)?;}
                Ok::<(),GpuRasterError>(())
                })();
                if predicted {self.layer_masks.previews.insert(key,MaskPreview {page,base:intent.version().clone(),version});}
                else {
                    self.layer_masks.pages.insert(key,page);
                    if result.is_ok() {self.layer_masks.previews.remove(&key);}
                }
                result?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layer_tests::placement;

    #[test]
    fn a_fill_preview_with_an_equal_new_selection_reads_pages_named_for_that_selection() {
        let extent=[512,256];
        let document=placement::paint_document(extent,"Enclosed fill");
        let target=placement::target(&document);
        let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        r.compilation.blocking(||r.layer_masks.pipelines.initialize.compile());
        let enclosed=||layer_core::Selection::pixels(Arc::new(layer_core::SelectionPixels::bytes(extent,[0,0,512,256],vec![255;512*256/4]).unwrap()));
        let preview=|selection:layer_core::Selection| {
            let mut coverage=layer_core::CoverageSnapshot::reveal_all(document.artwork.coverage.next_handle(),extent,[0;2]);
            coverage.source.default_coverage=0.;coverage.selection=Some(selection);
            layer_render::FillPreview {transaction:1,revision:1,target,operations:vec![layer_core::RasterOperation {placement:layer_core::Affine::IDENTITY,coverage,
                kind:layer_core::RasterOperationKind::Fill {color:[0.1,0.4,0.7,1.],texture:Default::default(),alpha_locked:false,edges:None,underfill:None}}]}
        };
        for fill in [preview(enclosed()),preview(enclosed())] {
            let mut encoder=submission::CommandEncoder::new(&r.device,&Default::default());
            r.layer_masks.prepare(&r.device,&mut encoder,(document.scene(),&[],Some(&fill)),extent,false,&mut r.selection_clip).unwrap();
            let coverage=&fill.operations[0].coverage;
            for coordinate in [[0,0],[1,0]] {
                let name=crate::raster::contents::command_mask(&coverage.source,coverage.selection.as_ref(),coordinate).unwrap();
                assert!(r.layer_masks.command_pages[&((target,preview_command(0),false),coordinate)].read(name,Some(&encoder.submission())).is_ok(),
                    "the preview's page {coordinate:?} holds its own selection's name");
            }
            r.uploads.finish(&encoder);encoder.submit(&r.queue);
        }
    }

    #[test]
    fn a_mask_page_cloned_into_the_command_and_snapshot_maps_is_charged_once() {
        let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let (paint,resident)=(r.raster_tiers.paint.used(),r.resident_bytes());
        let page=MaskPage::new(&r.device,&r.raster_tiers.paint);
        let bytes=page.storage_bytes();
        let target=SourceTarget::default();
        r.layer_masks.pages.insert((target,[0;2]),page.clone());
        r.layer_masks.command_pages.insert(((target,0,false),[0;2]),page.clone());
        r.layer_masks.snapshots.entry((target,1,false)).or_default().pages.insert((target,[0;2]),page);
        assert_eq!(r.raster_tiers.paint.used()-paint,bytes,"the mask texture is charged to the paint tier");
        assert_eq!(r.resident_bytes()-resident,bytes,"aliases of one texture are counted once");
    }

    #[test]
    fn background_underfill_keeps_only_band_pages_and_matches_explicit_zero_pages() {
        let extent=[768;2];
        let selection=|contains:fn(u32,u32)->bool| {
            let mut words=vec![0;extent[0] as usize*extent[1] as usize/4];
            for y in 0..extent[1] {for x in 0..extent[0] {if contains(x,y) {
                words[((y*extent[0]+x)/4) as usize]|=255<<((x%4)*8);
            }}}
            layer_core::Selection::pixels(Arc::new(layer_core::SelectionPixels::bytes(extent,[0,0,768,768],words).unwrap()))
        };
        let background=selection(|_,_|true);
        let band=selection(|x,y|(x==128 || x==640) && (128..=640).contains(&y)
            || (y==128 || y==640) && (128..=640).contains(&x));
        let mut results=Vec::new();
        for explicit_zero in [false,true] {
            let mut document=placement::paint_document(extent,"Background band");
            let target=placement::target(&document);
            placement::set_source(&mut document,layer_core::color::source::rgba8_source(extent,|_,_|[128,64,32,128]));
            let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
            crate::test_support::submit_ready(&mut r,FramePacket {reset_layers:true,..crate::test_support::packet(document.scene(),extent)}).unwrap();
            let mut coverage=layer_core::CoverageSnapshot::reveal_all(document.artwork.coverage.next_handle(),extent,[0;2]);
            coverage.source.default_coverage=0.;coverage.selection=Some(background.clone());
            let operation=layer_core::RasterOperation {placement:layer_core::Affine::IDENTITY,coverage,
                kind:layer_core::RasterOperationKind::Fill {color:[0.1,0.4,0.7,1.],texture:Default::default(),alpha_locked:false,
                    edges:None,underfill:Some(band.clone())}};
            let batch=DabBatch {kind:DabBatchKind::RasterOperation(0),dab_count:0,damage:operation.bounds(extent),
                ..crate::test_support::dab_batch(target,crate::tests::test_style(BrushExecution::Dry),layer_core::Rect::from_extent(extent))};
            placement::paint_mut(&mut document).operations=Arc::new(vec![operation]);
            let packet=FramePacket {dab_batches:std::slice::from_ref(&batch),..crate::test_support::packet(document.scene(),extent)};
            r.compilation.blocking(||r.layer_masks.pipelines.initialize.compile());
            let mut encoder=submission::CommandEncoder::new(&r.device,&Default::default());
            r.layer_masks.prepare(&r.device,&mut encoder,(packet.scene,packet.dab_batches,None),extent,false,&mut r.selection_clip).unwrap();
            assert_eq!(r.layer_masks.command_pages.keys().filter(|(key,_)|!key.2).count(),9);
            assert_eq!(r.layer_masks.command_pages.keys().filter(|(key,_)|key.2).count(),8);
            assert!(!r.layer_masks.command_pages.contains_key(&((target,0,true),[1,1])));
            if explicit_zero {
                let mut page=MaskPage::new(&r.device,&r.raster_tiers.paint);
                let coverage=underfill_coverage(&document.scene().operations(target).unwrap()[0]).unwrap();
                page.clear(&mut encoder,0.,crate::raster::contents::command_mask(&coverage.source,coverage.selection.as_ref(),[1,1]).unwrap()).unwrap();
                r.layer_masks.command_pages.insert(((target,0,true),[1,1]),page);
            }
            r.uploads.finish(&encoder);encoder.submit(&r.queue);
            crate::test_support::submit_ready(&mut r,packet).unwrap();
            let pixels=r.readback_srgb_rgba8().unwrap();
            let center=((384*extent[0]+384)*4) as usize;
            let edge=((384*extent[0]+128)*4) as usize;
            assert_eq!(pixels[center+3],255);
            assert_eq!(pixels[((384*extent[0]+128)*4+3) as usize],255);
            assert_ne!(&pixels[center..center+4],&pixels[edge..edge+4]);
            results.push(pixels);
        }
        assert_eq!(results[0],results[1]);
    }

    #[test]
    fn a_dry_mask_completion_covers_what_the_same_painted_completion_deposits() {
        let extent=[256;2];
        let style=crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::Pencil);
        assert!(crate::dry_material::dry_flow(&style));
        for (incoming,weight) in [([-1.,0.],1.),([1.,0.],1.),([-1.,0.],0.)] {
            let mut document=placement::paint_document(extent,"Completion mask");
            let mut mask=placement::reveal_all(extent,[0;2]);
            mask.source.default_coverage=0.;
            placement::set_mask(&mut document,mask);
            let body=layer_render::Dab {center:layer_core::Point {x:128.,y:128.},radii:[12.;2],previous:[12.,12.,1.,0.],motion:[6.,0.],
                contact:[1.,0.,0.,0.],previous_contact:[1.,0.,0.,0.],..crate::layer_tests::dab([1.;4])};
            let end=[body.completion(incoming,[0.;2],weight)];
            let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
            crate::test_support::submit_ready(&mut r,FramePacket {reset_layers:true,..crate::test_support::packet(document.scene(),extent)}).unwrap();
            let covered=SourceTarget::Coverage(placement::mask_snapshot(&document).target);
            let painted=placement::target(&document);
            for (stroke,target) in [(1,covered),(2,painted)] {
                let mut batch=crate::test_support::dab_batch(target,style.clone(),end[0].bounds());
                batch.stroke_id=layer_core::StrokeId(stroke);
                crate::test_support::submit_ready(&mut r,FramePacket {dabs:&end,dab_batches:std::slice::from_ref(&batch),
                    ..crate::test_support::packet(document.scene(),extent)}).unwrap();
            }
            let coverage:Vec<f32>=crate::test_support::mask_page_bytes(&r,covered,[0,0]).as_chunks::<4>().0.iter().map(|v|f32::from_le_bytes(*v)).collect();
            let page=r.paint_layers.iter().find(|layer|layer.id==painted).unwrap().pages.at([0,0]).unwrap();
            let deposit=crate::test_support::float_pixels(&r,&r.read_color_page(painted,page,false,None).unwrap().value().texture);
            let peak=deposit.iter().map(|p|p[3]).fold(0f32,f32::max);
            assert_eq!(peak>0.1,weight>0.,"incoming={incoming:?} weight={weight}: the painted completion deposits {peak}");
            for side in [-1f32,1.] {
                let at=((128*PAGE_SIZE) as f32+128.+side*9.) as usize;
                assert!((coverage[at]-deposit[at][3]).abs()<2e-3,
                    "incoming={incoming:?} weight={weight} side={side}: mask {} against painted {}",coverage[at],deposit[at][3]);
            }
            let error=coverage.iter().zip(&deposit).map(|(c,p)|(c-p[3]).abs()).fold(0f32,f32::max);
            assert!(error<2e-3,"incoming={incoming:?} weight={weight}: the mask differs from the painted completion by {error}");
        }
    }

    #[test]
    fn a_soft_round_tip_fades_out_without_a_rim_on_paint_and_masks() {
        let (extent,radius)=([256;2],100f64);
        for hardness in [0.05f32,0.5,1.] {
            let style=crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::Airbrush);
            let mut document=placement::paint_document(extent,"Soft round");
            let mut mask=placement::reveal_all(extent,[0;2]);
            mask.source.default_coverage=0.;
            placement::set_mask(&mut document,mask);
            let tap=[layer_render::Dab {center:layer_core::Point {x:128.5,y:128.5},radii:[radius as f32;2],hardness,flow:1.,..crate::layer_tests::dab([1.;4])}];
            let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
            crate::test_support::submit_ready(&mut r,FramePacket {reset_layers:true,..crate::test_support::packet(document.scene(),extent)}).unwrap();
            let covered=SourceTarget::Coverage(placement::mask_snapshot(&document).target);
            let painted=placement::target(&document);
            for (stroke,target) in [(1,covered),(2,painted)] {
                let mut batch=crate::test_support::dab_batch(target,style.clone(),tap[0].bounds());
                batch.stroke_id=layer_core::StrokeId(stroke);
                crate::test_support::submit_ready(&mut r,FramePacket {dabs:&tap,dab_batches:std::slice::from_ref(&batch),
                    ..crate::test_support::packet(document.scene(),extent)}).unwrap();
            }
            let coverage:Vec<f32>=crate::test_support::mask_page_bytes(&r,covered,[0,0]).as_chunks::<4>().0.iter().map(|v|f32::from_le_bytes(*v)).collect();
            let page=r.paint_layers.iter().find(|layer|layer.id==painted).unwrap().pages.at([0,0]).unwrap();
            let paint=crate::test_support::float_pixels(&r,&r.read_color_page(painted,page,false,None).unwrap().value().texture);
            let edge=(1.-f64::from(hardness)).max(1./radius);
            for off in 0..=radius as usize {
                let expected=crate::test_support::round_fade(((1.-off as f64/radius)/edge).clamp(0.,1.),edge*radius);
                let at=128*PAGE_SIZE as usize+128+off;
                for (kind,got) in [("mask",coverage[at]),("paint",paint[at][3])] {
                    assert!((f64::from(got)-expected).abs()<3e-3,"hardness {hardness}, {off} px out: {kind} {got}, expected {expected}");
                }
            }
            let rim=paint[128*PAGE_SIZE as usize+128+(radius as usize-5)][3];
            let straight=(5./(edge*radius)) as f32;
            assert!(hardness==1.||rim<0.7*straight,"hardness {hardness}: {rim} is left 5 px inside the edge, a straight fade leaves {straight}");
        }
    }
}
