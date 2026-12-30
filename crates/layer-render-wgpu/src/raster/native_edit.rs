//! Native commit ownership for the Float32 renderer. Each frame quantizes every
//! changed page into immutable native outputs and canonical Float32 working
//! pixels. Optional in-place storage avoids candidate scratch;
//! other devices promote through bounded scratch. Readback follows presentation.
use super::*;
use crate::native_tiles::{
    MAX_BATCH_TILES, NativeTileEncoder, NativeTileRequest, NativeTransfer,
    promote::{NativePromoter, NativePromotion},
    scalar::{NativeScalarEncoder, NativeScalarRequest},
};
use layer_core::color::DocumentColor;

pub(crate) fn native_capture_candidates(
    contents:&super::contents::Contents, planned:impl IntoIterator<Item=TileKey>,
    mut descriptor:impl FnMut(TileKey)->layer_core::color::PixelDescriptor,
)->BTreeSet<TileKey> {
    let mut keys:BTreeSet<_>=planned.into_iter().collect();
    for coordinate in contents.modified_coordinates() {
        keys.extend([RasterPlane::Color,RasterPlane::Mask,RasterPlane::WatercolorWetness]
            .map(|plane|TileKey {plane,coordinate}));
    }
    keys.retain(|key| {
        let expected=descriptor(*key);
        contents.version(*key).matches(&contents.selected_version(*key))!=Some(true)
            || contents.data().tiles.get(key).is_some_and(|tile|tile.descriptor()!=expected)
    });keys
}

pub(crate) struct Recipes {
    in_place: bool,
    color: Arc<NativeTileEncoder>,
    scalar: Arc<NativeScalarEncoder>,
    promoter: Option<Arc<NativePromoter>>,
}
impl Recipes {
    fn shared(device: &PipelineDevice, in_place: bool) -> Arc<Self> {
        let mut cache = device.native_publication.lock().unwrap();
        if let Some(recipes) = cache.iter().find(|p| p.in_place == in_place) { return recipes.clone(); }
        let device = device.for_recipe();
        let recipes = Arc::new(Self { in_place,
            color: Arc::new(NativeTileEncoder::new(&device, in_place)),
            scalar: Arc::new(if in_place { NativeScalarEncoder::in_place(&device) } else { NativeScalarEncoder::with_device(&device) }),
            promoter: (!in_place).then(|| Arc::new(NativePromoter::with_device(&device))),
        });
        cache.push(recipes.clone());
        recipes
    }
}

pub(crate) struct NativeEdit {
    pub(crate) backing: BTreeMap<SourceTarget, Arc<RasterData>>,
    #[cfg(test)]
    pub image_pixel_bytes: Option<u64>,
    transfer: NativeTransfer,
    color: Arc<NativeTileEncoder>,
    scalar: Arc<NativeScalarEncoder>,
    promoter: Option<Arc<NativePromoter>>,
    colors: Vec<wgpu::Texture>,
    scalars: Vec<wgpu::Texture>,
}
impl NativeEdit {
    fn new(r: &WgpuRasterizer, transfer: NativeTransfer) -> Self {
        let in_place = !crate::native_tiles::native_in_place_features(&r.adapter).is_empty()
            && r.device
                .features()
                .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES);
        Self::with_admission(r,transfer,in_place)
    }
    fn with_admission(r:&WgpuRasterizer,transfer:NativeTransfer,in_place:bool)->Self {
        let scratch_count = if in_place || r.snapshot_worker { 0 } else { MAX_BATCH_TILES };
        let colors = (0..scratch_count)
            .map(|_| Self::scratch_texture(&r.device, wgpu::TextureFormat::Rgba32Float))
            .collect();
        let scalars = (0..scratch_count)
            .map(|_| Self::scratch_texture(&r.device, wgpu::TextureFormat::R32Float))
            .collect();
        let recipes = Recipes::shared(&r.device, in_place);
        Self {
            backing: BTreeMap::new(),
            #[cfg(test)]
            image_pixel_bytes: None,
            transfer,
            colors,
            scalars,
            color: recipes.color.clone(), scalar: recipes.scalar.clone(),
            promoter: recipes.promoter.clone(),
        }
    }
    fn scratch_texture(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("bounded native commit scratch"),
            size: wgpu::Extent3d { width: 256, height: 256, depth_or_array_layers: 1 },
            dimension: wgpu::TextureDimension::D2,
            format,
            mip_level_count: 1,
            sample_count: 1,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
    }
    fn reserve_scratch_for(&mut self, device: &wgpu::Device, is_mask: bool, count: usize) {
        if self.promoter.is_none() {
            return;
        }
        let (fmt, vec) = if is_mask {
            (wgpu::TextureFormat::R32Float, &mut self.scalars)
        } else {
            (wgpu::TextureFormat::Rgba32Float, &mut self.colors)
        };
        vec.extend((vec.len()..count).map(|_| Self::scratch_texture(device, fmt)));
    }
    fn reserve_scratch(&mut self, device: &wgpu::Device, pending: &std::collections::VecDeque<NativeInput>) {
        if self.promoter.is_none() { return; }
        for (scalar, format, textures) in [(false, wgpu::TextureFormat::Rgba32Float, &mut self.colors), (true, wgpu::TextureFormat::R32Float, &mut self.scalars)] {
            let count = (0..pending.len()).step_by(MAX_BATCH_TILES)
                .map(|start| pending.range(start..(start + MAX_BATCH_TILES).min(pending.len())).filter(|i| (i.tile().descriptor().channels == 1) == scalar).count())
                .max().unwrap_or(0);
            textures.extend((textures.len()..count).map(|_| Self::scratch_texture(device, format)));
        }
    }
    pub(crate) fn required_pipelines(&self, depth: layer_core::color::SampleDepth) -> impl Iterator<Item = &Deferred<wgpu::ComputePipeline>> {
        self.color.pipelines_for_depth(depth).iter()
            .chain(&self.scalar.pipelines)
            .chain(self.promoter.iter().flat_map(|p| p.pipelines.iter()))
    }
    pub(crate) fn private_pipelines(&self, depth: layer_core::color::SampleDepth, planes: &[RasterPlane]) -> Vec<Deferred<wgpu::ComputePipeline>> {
        let mut pipelines = Vec::new();
        if planes.contains(&RasterPlane::Color) {
            pipelines.push(self.color.private_pipeline(depth));
        }
        let scalar = planes.iter().filter(|&&p| p != RasterPlane::Color).count();
        if scalar != 0 { pipelines.push(self.scalar.private_pipeline(scalar)); }
        pipelines
    }
    pub fn storage_bytes(&self) -> u64 {
        self.promoter
            .as_ref()
            .map_or(0, |p| p.storage_bytes())
            + self.color.storage_bytes()
            + self.scalar.storage_bytes()
            + self.colors.iter().map(texture_bytes).sum::<u64>()
            + self.scalars.iter().map(texture_bytes).sum::<u64>()
        // Transfer storage is owned/accounted by the shared scene decoder cache.
    }

}

struct Publication {
    id: SourceTarget,
    revision: RasterRevision,
    data: RasterData,
    predecessor: Option<RasterRevision>,
}
pub(crate) struct NativeFrame {
    capture: Option<NativeCapture>,
    publications: Vec<Publication>,
    pub(crate) canonical_pages: Vec<(SourceTarget, [u32; 2])>,
}
enum NativeAccess<'a> {
    Write(crate::resident::RasterWrite<'a,source_access::RawTile>),
    Read(crate::resident::Read<'a,source_access::RawTile>),
    Private(&'a wgpu::Texture),
}
impl NativeAccess<'_> {
    fn texture(&self)->&wgpu::Texture {match self {Self::Write(write)=>crate::resident::TextureStorage::texture(write.value()),Self::Read(read)=>crate::resident::TextureStorage::texture(read.value()),Self::Private(texture)=>texture}}
    fn encoded(self,name:layer_core::raster::ContentVersion)->Option<crate::resident::Encoding> {
        match self {Self::Write(write)=>Some(write.encoded(name)),_=>None,}
    }
}
struct NativeCommitKeys {
    keys: BTreeSet<(SourceTarget, TileKey)>,
    bytes: u64,
    largest: u64,
}
pub(crate) struct NativeAdmission {
    allocation:crate::residency::Reservation,
    comparisons:Option<crate::native_tiles::comparison::CanonicalComparisons>,
    capacity:usize,
    bytes:u64,
    readback:u64,
    part_cap:u64,
}
impl NativeAdmission {
    fn whole(&self)->bool {
        self.comparisons.as_ref().map_or(0,|c|c.len())>=self.capacity
            && self.allocation.bytes()>=self.bytes.saturating_add(self.readback)
    }
}
fn tile_output_bytes(tile:&RasterTile)->u64 {tile.descriptor().byte_len([PAGE_SIZE;2]).unwrap() as u64}
fn capture_readback(bytes:u64,largest:u64,admitted:u64)->u64 {
    window_readback(bytes,0,largest,admitted,false)
}
fn window_readback(bytes:u64,count:usize,largest:u64,admitted:u64,compared:bool)->u64 {
    let cmp=crate::native_tiles::comparison::RESULT_BYTES*u64::from(compared);
    let unit=largest.saturating_add(cmp);
    let minimum=(largest+crate::native_tiles::comparison::RESULT_BYTES).next_power_of_two();
    let full=bytes.min(CAPTURE_CHUNK).next_power_of_two().max(minimum);
    let all=bytes.saturating_add(cmp.saturating_mul(count as u64));
    if admitted>=full.saturating_add(all) {return full;}
    full.min(1<<(admitted.saturating_sub(unit)/8).max(minimum).ilog2())
}
fn count_fitting(sizes:impl Iterator<Item=u64>,mut budget:u64,overhead:u64)->usize {
    sizes.take_while(|&size|budget.checked_sub(size.saturating_add(overhead)).inspect(|left|budget = *left).is_some()).count()
}
fn window_comparison_slots(sizes:impl Iterator<Item=u64>,largest:u64,budget:u64)->usize {
    let cmp=crate::native_tiles::comparison::RESULT_BYTES;
    count_fitting(sizes,budget,cmp).min((budget.saturating_sub(largest)/cmp) as usize).max(1)
}
const CAPTURE_PART_BYTES: u64 = 64 * 1024 * 1024;
fn native_part_bytes(sizes:impl Iterator<Item=u64>,bytes:u64,largest:u64,compared:bool)->Result<(u64,u64,usize),GpuRasterError> {
    let cmp=crate::native_tiles::comparison::RESULT_BYTES*u64::from(compared);
    let (mut part_bytes,mut part_tiles)=(0u64,0usize);
    if bytes<=CAPTURE_PART_BYTES {
        for size in sizes {part_bytes=part_bytes.saturating_add(size);part_tiles+=1;}
    } else {
        let max_chunks=(CAPTURE_PART_BYTES/CAPTURE_CHUNK).max(1);
        let (mut chunks,mut chunk_bytes)=(1u64,0u64);
        for size in sizes {
            let step=size.saturating_add(cmp);
            if chunk_bytes!=0 && chunk_bytes.saturating_add(step)>CAPTURE_CHUNK {
                if chunks>=max_chunks {break;}
                chunks+=1;chunk_bytes=0;
            }
            chunk_bytes=chunk_bytes.saturating_add(step);part_bytes=part_bytes.saturating_add(size);part_tiles+=1;
        }
    }
    let readback=if part_tiles==0 {0}else {window_readback(part_bytes,part_tiles,largest,u64::MAX,compared)};
    let status=if !compared || part_tiles==0 {0}else {crate::native_tiles::comparison::CanonicalComparisons::bytes(part_tiles)?};
    let total=part_bytes.checked_add(readback).and_then(|n|n.checked_add(status)).ok_or(GpuRasterError::SizeOverflow)?;
    Ok((total,part_bytes,part_tiles))
}
pub(crate) struct StampWindowPlan {
    pub(crate) max_destinations: usize,
    pub(crate) capture_bytes: u64,
    pub(crate) part_tiles: usize,
}
fn stamp_part_readback(count: usize, tile: u64) -> u64 {
    window_readback((count as u64).saturating_mul(tile), count, tile, u64::MAX, true)
}
pub(crate) fn stamp_part_bytes(count: usize, tile: u64) -> u64 {
    let bytes = (count as u64).saturating_mul(tile);
    let cmp = (count as u64).saturating_mul(crate::native_tiles::comparison::RESULT_BYTES);
    stamp_part_readback(count, tile).saturating_add(bytes).saturating_add(cmp)
}
fn stamp_capture_cost(capture_tiles: usize, part_tiles: usize, tile: u64, budget: u64) -> Option<u64> {
    let (mut total, mut remaining) = (0u64, capture_tiles);
    while remaining > 0 {
        let count = remaining.min(part_tiles);
        total = total.checked_add(stamp_part_bytes(count, tile))?;
        remaining -= count;
    }
    (total <= budget).then_some(total)
}
fn stamp_capture_plan(k: usize, pages: usize, tile: u64, budget: u64) -> Option<(u64, usize)> {
    let max_part = (CAPTURE_PART_BYTES / tile.max(1)).max(1) as usize;
    let part_tiles = if k < pages { k.div_ceil(2).min(max_part) } else { pages.min(max_part) };
    if k == pages && pages <= 3 * max_part
        && let Some(bytes) = stamp_capture_cost(pages, part_tiles, tile, budget)
    {
        return Some((bytes, part_tiles));
    }
    let capture_tiles = if k == 1 { 1 } else { 2 * part_tiles };
    stamp_capture_cost(capture_tiles, part_tiles, tile, budget).map(|bytes| (bytes, part_tiles))
}
enum NativeInput {
    Live {
        target:SourceTarget,
        key:TileKey,
        tile:RasterTile,
        canonical:Option<layer_core::raster::CanonicalWriter>,
        intent:crate::raster::contents::Intent,
    },
    Private {
        texture:wgpu::Texture,
        tile:RasterTile,
        canonical:Option<layer_core::raster::CanonicalWriter>,
        changes:Option<wgpu::Buffer>,
    },
}
impl NativeInput {
    fn tile(&self)->&RasterTile {match self {Self::Live {tile,..}|Self::Private {tile,..}=>tile}}
}
struct PendingInputs(std::collections::VecDeque<NativeInput>);
impl std::ops::Deref for PendingInputs {
    type Target = std::collections::VecDeque<NativeInput>;
    fn deref(&self) -> &Self::Target { &self.0 }
}
impl std::ops::DerefMut for PendingInputs {
    fn deref_mut(&mut self) -> &mut Self::Target { &mut self.0 }
}
impl Drop for PendingInputs {
    fn drop(&mut self) {
        let failure = RasterFailure::from("Native raster frame was abandoned".to_owned());
        for input in &self.0 {
            if input.tile().try_backing().is_none() {
                let _ = input.tile().fail(failure.clone());
            }
        }
    }
}
pub(crate) struct NativeJob {
    pub frame: NativeFrame,
    pending: PendingInputs,
    compared: bool,
    part_cap: u64,
    returned:Arc<std::sync::Mutex<crate::residency::Reservation>>,
    _live_pins: Vec<Arc<BTreeSet<[u32; 2]>>>,
    started: bool,
}
impl NativeJob {
    const TIMING_PASSES: usize = 4;
    pub fn complete(&self) -> bool { self.started && self.pending.is_empty() }
    pub(crate) fn remaining_tiles(&self) -> usize { self.pending.len() }
    pub(crate) fn outputs_empty(&self) -> bool {
        self.frame.capture.as_ref().is_none_or(|capture| capture.outputs.is_empty())
    }
    pub fn publishes(&self, target: SourceTarget, revision: u64) -> bool {
        self.frame.publications.iter().any(|publication| publication.id == target && publication.revision.identity() == revision)
    }
    fn remaining(&self) -> (u64, u64, usize) {
        self.pending.iter().map(|input|tile_output_bytes(input.tile()))
            .fold((0,0,0),|(bytes,largest,count),size|(bytes.saturating_add(size),largest.max(size),count+1))
    }
    pub(crate) fn window_open(&self) -> bool {
        self.frame.capture.as_ref().is_some_and(|capture|self.pending.front().is_none_or(|input| {
            capture.readback.is_some()
                && capture.comparisons.as_ref().is_none_or(|c|capture.outputs.len()<c.len())
                && tile_output_bytes(input.tile())<=capture.allocation.bytes()
        }))
    }
    fn window_ready(&self, worker: Option<&CaptureWorker>) -> bool {
        let Some(capture) = self.frame.capture.as_ref() else { return true; };
        if (!self.window_open() || self.complete()) && !capture.outputs.is_empty() {
            return worker.is_none_or(|w| w.can_accept(capture.storage_bytes()));
        }
        if self.window_open() || capture.readback.is_some() || capture.comparisons.is_some() {
            return true;
        }
        let (bytes, largest, _) = self.remaining();
        let cmp = crate::native_tiles::comparison::RESULT_BYTES * u64::from(self.compared);
        let min_window = capture_readback(largest, largest, 0).saturating_add(largest).saturating_add(cmp);
        let part_total = native_part_bytes(self.pending.iter().map(|input| tile_output_bytes(input.tile())), bytes, largest, self.compared)
            .map_or(min_window, |(total, ..)| total);
        let needed = self.part_cap.min(part_total).max(min_window);
        capture.allocation.bytes().saturating_add(self.returned.lock().unwrap().bytes()) >= needed
    }
    fn pass_count(&self, native: &NativeEdit) -> usize {
        self.pending.len().div_ceil(MAX_BATCH_TILES) * (1 + usize::from(native.promoter.is_some()))
    }
}
impl Drop for NativeFrame {
    fn drop(&mut self) {
        for publication in &self.publications {
            if publication.revision.try_data().is_none() {
                let _ = publication
                    .revision
                    .publish(Err("Native raster frame was abandoned".into()));
            }
        }
    }
}

impl WgpuRasterizer {
    /// Admitted display, decoded-source and in-flight upload ceilings in bytes.
    pub fn display_memory_limits(&self) -> [u64; 3] {
        [self.memory.display_grant(), self.scene_tiers.display.limit(), self.source_tiles.borrow().upload_limit()]
    }
    pub(crate) fn image_pixel_budget(&self, resident: u64) -> u64 {
        #[cfg(test)]
        if let Some(bytes) = self.native_edit.as_ref().and_then(|native| native.image_pixel_bytes) { return bytes; }
        self.memory.display_grant().saturating_sub(resident)
    }
    pub(crate) fn preparation_memory_limits(&self) -> [u64; 2] {
        [self.memory.display_grant(), crate::memory::retained_limit(self.memory.raster_grant(), self.raster_buffers.memory_bytes()[1])]
    }

    /// A private candidate shares immutable source samples with the current
    /// canvas and its workers, so preview/adoption cannot double that cache.
    pub fn color_candidate_staged(
        &self,
        color: DocumentColor,
    ) -> Result<Self, GpuRasterError> {
        let mut device = self.factory.pipeline_device(color);
        device.source_samples = self.device.source_samples.clone();
        let mut candidate = Self::native_staged_on_factory(self.factory.clone(), device, color)?;
        candidate.set_runtime_clock(self.runtime.clone());
        if let Some(wake) = self.preparation_wake.clone() { candidate.set_preparation_wake(wake); }
        Ok(*candidate)
    }

    /// Portable native integer SDR backing with Float32 working pixels.
    pub fn from_wgpu_native_staged(
        adapter: wgpu::Adapter,
        device: wgpu::Device,
        queue: wgpu::Queue,
        color: DocumentColor,
    ) -> Result<Self, GpuRasterError> {
        Self::native_staged_on_device(adapter, device.into(), queue, color).map(|renderer| *renderer)
    }

    pub(crate) fn native_staged_on_device(
        adapter: wgpu::Adapter,
        device: PipelineDevice,
        queue: wgpu::Queue,
        color: DocumentColor,
    ) -> Result<Box<Self>, GpuRasterError> {
        Self::native_staged_on_factory(RendererFactory::with_device(adapter, &device, queue), device, color)
    }
    pub(crate) fn native_staged_on_factory(factory: RendererFactory, device: PipelineDevice, color: DocumentColor) -> Result<Box<Self>, GpuRasterError> {
        let device = device.with_working_space(color.space).with_depth(color.depth);
        let mut r = Self::from_factory_inner(factory, device, Initialization::Interactive)?;
        r.startup.as_mut().unwrap().host_catalog_pending = !cfg!(target_arch = "wasm32");
        r.initialize_native(color)?;
        #[cfg(target_arch = "wasm32")]
        if let Some(setup) = r.factory.renderer_setup() { setup(&mut r); }
        Ok(r)
    }

    /// Native document renderer for headless workflow qualification.
    /// Dab RGB values are linear coordinates in `color.space`.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new_native_headless(color: DocumentColor) -> Result<Self, GpuRasterError> {
        Self::native_headless_without(color, wgpu::Features::empty())
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn native_headless_without(color: DocumentColor, omitted: wgpu::Features) -> Result<Self, GpuRasterError> {
        Self::native_headless(color, omitted, RendererFactory::headless).map(|renderer| *renderer)
    }
    /// Native document renderer whose device is registered in `budget` with `facts`.
    #[cfg(all(any(test, feature = "test-support"), not(target_arch = "wasm32")))]
    pub fn new_native_headless_in(color: DocumentColor, facts: layer_core::DeviceMemoryFacts, budget: layer_core::MemoryBudget) -> Result<Box<Self>, GpuRasterError> {
        Self::native_headless(color, wgpu::Features::empty(), |adapter, device, queue| RendererFactory::in_budget(adapter, device, queue, budget, Some(facts)))
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn native_headless(color: DocumentColor, omitted: wgpu::Features, factory: impl FnOnce(wgpu::Adapter, &PipelineDevice, wgpu::Queue) -> RendererFactory) -> Result<Box<Self>, GpuRasterError> {
        let (adapter, device, queue) = pollster::block_on(Self::headless_hardware(omitted))?;
        let factory = factory(adapter, &device.into(), queue);
        let device = factory.pipeline_device(color);
        let mut r = Self::from_factory_inner(factory, device, Initialization::Headless)?;
        r.initialize_native(color)?;
        Ok(r)
    }

    #[cfg(all(any(test, feature = "test-support"), not(target_arch = "wasm32")))]
    pub fn fixture_hold_retiring_display(&self, bytes: u64) -> impl FnOnce() + use<> {
        let charge = crate::present_transition::Charge::new(bytes, &self.device.transient_display, self.device.transient_memory.clone());
        let retirement = self.device.transient_display.heap().retire();
        move || drop((charge, retirement))
    }

    pub(crate) fn native_capture_on_factory(factory: RendererFactory, device: PipelineDevice, color: DocumentColor) -> Result<Self, GpuRasterError> {
        let device = device.with_working_space(color.space).with_depth(color.depth);
        let mut r = Self::from_factory_inner(factory, device, Initialization::Snapshot)?;
        r.initialize_native(color)?;
        Ok(*r)
    }

    pub(crate) fn native_preparation(&self)->Result<Self,GpuRasterError> {
        let mut renderer=Self::from_factory_inner(self.factory.clone(),self.device.clone(),Initialization::Snapshot)?;
        renderer.initialize_native_from(self.document_color(),self.native_edit.as_ref())?;
        renderer.snapshot_worker=false;
        renderer.source_tiles=std::cell::RefCell::new(crate::scene::sources::DecodedTiles::within(&renderer.scene_tiers.display,self.document_color().space));
        renderer.memory.invalidate_limits();
        renderer.refresh_memory_limits();
        renderer.compilation=self.compilation.clone();
        if let Some(wake)=&self.preparation_wake {renderer.set_preparation_wake(wake.clone());}
        #[cfg(target_arch="wasm32")]
        {
            renderer.browser_image_decoder=self.browser_image_decoder.clone();
            renderer.browser_raster_decoder=self.browser_raster_decoder.clone();
            renderer.browser_nearest_coordinate_decoder=self.browser_nearest_coordinate_decoder.clone();
        }
        Ok(*renderer)
    }

    pub(crate) fn initialize_native(&mut self, color: DocumentColor) -> Result<(), GpuRasterError> {
        self.initialize_native_from(color,None)
    }
    fn initialize_native_from(&mut self,color:DocumentColor,source:Option<&NativeEdit>)->Result<(),GpuRasterError> {
        self.restore_preflight=None;self.bake_preflight=None;self.source_receipt=None;self.source_results.clear();self.moving_decode=None;
        self.document_color = color;
        self.device = self.device.clone().with_depth(color.depth);
        self.ui_rendition = color.depth.is_float().then_some(Default::default());
        self.scene = None;
        self.source_tiles = std::cell::RefCell::new(crate::scene::sources::DecodedTiles::within(&self.scene_tiers.display,color.space));
        let transfer=if let Some(source)=source {source.transfer.clone()}else {self.prepare_native_transfer(color.space)?};
        self.native_edit = Some(NativeEdit::new(self,transfer));
        self.memory.invalidate_limits();
        self.refresh_memory_limits();
        Ok(())
    }

    pub(crate) fn encode_native_rasters(
        &mut self,
        scene: SceneView<'_>,
        private_publication: Option<(SourceTarget, &RasterRevision)>,
        encoder: &mut submission::CommandEncoder,
    ) -> Result<Option<NativeFrame>, GpuRasterError> {
        if let Some(admission) = self.restore_preflight.as_ref().and_then(|restore| restore.native.as_ref())
            && (!admission.whole()
                || admission.capacity > 0
                    && !self.frame_pace.inline_fits(crate::frame_pace::FinishKind::NativeCapture, admission.capacity))
        {
            return Err(GpuRasterError::NotReady);
        }
        let submission=encoder.submission();
        let Some(mut job) = self.prepare_native_rasters(scene, private_publication, Some(&submission))? else { return Ok(None); };
        let inline_guard = self.frame_pace.reserve_inline(crate::frame_pace::FinishKind::NativeCapture, job.pending.len());
        let timed = if crate::performance_trace::enabled() {
            let passes = job.pass_count(self.native_edit.as_ref().unwrap());
            let timed = encoder.can_fit_passes(passes + NativeJob::TIMING_PASSES)
                && self.telemetry.phase_begin(14, &self.device, &self.queue, encoder);
            if !timed {
                crate::performance_trace::counter(c"Capy GPU native capture omitted", self.metrics.submissions);
            }
            timed
        } else { false };
        if timed { encoder.reserve_passes(2); }
        let encoding = timed && self.telemetry.phase_begin(15, &self.device, &self.queue, encoder);
        if encoding { encoder.reserve_passes(2); }
        else if timed { crate::performance_trace::counter(c"Capy GPU native encoding omitted", self.metrics.submissions); }
        let result = (|| -> Result<(), GpuRasterError> {
            while self.step_native_rasters(&mut job, encoder, MAX_BATCH_TILES)?.is_some() {}
            Ok(())
        })();
        if encoding { self.telemetry.phase_end(15, encoder); }
        if timed { self.telemetry.phase_end(14, encoder); }
        result?;
        if let Some(guard) = inline_guard {
            crate::frame_pace::FramePace::attach_finish(guard, encoder, self.device.latest_completion(&self.queue), web_time::Instant::now());
        }
        Ok(Some(job.frame))
    }

    fn native_capture_keys(&self,target:SourceTarget,planned:impl IntoIterator<Item=TileKey>)->BTreeSet<TileKey> {
        let Some(current)=self.raster.as_ref().and_then(|runtime|runtime.targets.get(&target)) else {return BTreeSet::new();};
        native_capture_candidates(&current.contents,planned,|key|key.plane.descriptor(self.document_color()))
    }

    pub(crate) fn native_output_keys(&self,targets:&BTreeMap<SourceTarget,SceneView<'_>>,planned:impl IntoIterator<Item=(SourceTarget,TileKey)>)
        ->BTreeSet<(SourceTarget,TileKey)> {
        let mut keys:BTreeSet<_>=planned.into_iter().filter(|(target,_)|targets.contains_key(target)).collect();
        for &target in targets.keys() {keys.extend(self.native_capture_keys(target,std::iter::empty()).into_iter().map(|key|(target,key)));}
        keys
    }

    pub(crate) fn native_key_bytes(&self,key:TileKey)->u64 {
        key.plane.descriptor(self.document_color()).byte_len([PAGE_SIZE;2]).unwrap() as u64
    }

    pub(crate) fn native_output_bytes(&self,keys:&BTreeSet<(SourceTarget,TileKey)>)->Result<(u64,u64),GpuRasterError> {
        let mut bytes=0u64;let mut largest=0;
        for &(_,key) in keys {
            let size=self.native_key_bytes(key);
            bytes=bytes.checked_add(size).ok_or(GpuRasterError::SizeOverflow)?;largest=largest.max(size);
        }
        Ok((bytes,largest))
    }

    fn native_commit_keys(
        &self,
        scene: SceneView<'_>,
        outputs: &[(SourceTarget, RasterOutput)],
        private_publication: Option<(SourceTarget, &RasterRevision)>,
    ) -> Result<NativeCommitKeys, GpuRasterError> {
        let mut pending = source_access::pending_roots(scene);
        if let Some((target, pub_rev)) = private_publication
            && pub_rev.try_data().is_none()
            && scene.raster(target).is_some()
        {
            pending.entry(target).or_insert(scene);
        }
        if let Some(target) = self.stamp.merging_target() {
            pending.remove(&target);
        }
        let keys = self.native_output_keys(&pending, outputs.iter().filter_map(|(target, output)| Some((*target, output.native_key()?))));
        let (bytes, largest) = self.native_output_bytes(&keys)?;
        Ok(NativeCommitKeys { keys, bytes, largest })
    }

    fn capture_minimum(capacity:usize,largest:u64)->Result<u64,GpuRasterError> {
        if capacity==0 {return Ok(0);}
        let status=crate::native_tiles::comparison::CanonicalComparisons::bytes(1)?;
        Ok(capture_readback(largest,largest,0).saturating_add(status).saturating_add(largest))
    }

    pub(crate) fn closing_capture(
        &self,
        scene: SceneView<'_>,
        outputs: &[(SourceTarget, RasterOutput)],
        private_publication: Option<(SourceTarget, &RasterRevision)>,
    ) -> u64 {
        self.native_commit_keys(scene, outputs, private_publication)
            .and_then(|commit| Self::capture_minimum(commit.keys.len(), commit.largest))
            .unwrap_or(0)
    }

    pub(crate) fn prepare_native_admission(
        &mut self,
        scene: SceneView<'_>,
        outputs: &[(SourceTarget, RasterOutput)],
        private_publication: Option<(SourceTarget, &RasterRevision)>,
    ) -> Result<NativeAdmission, GpuRasterError> {
        let NativeCommitKeys { keys, bytes, largest } = self.native_commit_keys(scene, outputs, private_publication)?;
        let capacity=keys.len();
        let (part1_total,part1_bytes,part1_tiles)=native_part_bytes(keys.iter().map(|&(_,key)|self.native_key_bytes(key)),bytes,largest,true)?;
        let has_private = private_publication.is_some_and(|(t, r)| r.try_data().is_none() && scene.raster(t).is_some());
        if has_private || !source_access::pending_roots(scene).is_empty() {
            let runtime=self.raster.get_or_insert_with(Default::default);
            runtime.ensure_worker()?;
            if runtime.worker.as_ref().is_some_and(|worker|!worker.can_accept(part1_bytes)) {return Err(GpuRasterError::NotReady);}
        }
        let part2_total=if part1_tiles<capacity {
            native_part_bytes(keys.iter().skip(part1_tiles).map(|&(_,key)|self.native_key_bytes(key)),bytes.saturating_sub(part1_bytes),largest,true)?.0
        }else {0};
        let window=part1_total.checked_add(part2_total).ok_or(GpuRasterError::SizeOverflow)?;
        let allowance=self.restore_allowance();
        let admitted=self.admit_capture_window(Self::capture_minimum(capacity,largest)?,window,self.projected_restore_bytes(),allowance);
        self.note_restore_admission(&admitted);
        let mut allocation=admitted.map_err(crate::frame_demand::Waiting::error)?;
        let admitted_bytes=allocation.bytes();
        let max_part=part1_total.max(part2_total);
        let part_cap=if capacity==0 {0}
            else if bytes<=CAPTURE_PART_BYTES && part1_total<=admitted_bytes {admitted_bytes}
            else if admitted_bytes>=window {max_part}
            else if admitted_bytes>=4*CAPTURE_CHUNK {max_part.min(admitted_bytes/2)}
            else {admitted_bytes.min(max_part)};
        let part1_budget=part_cap.min(part1_total);
        let readback=if capacity==0 {0}else {window_readback(part1_bytes,part1_tiles,largest,part1_budget,true)};
        let comparisons=if capacity==0 {None}else {
            let budget=part1_budget.saturating_sub(readback);
            let slots=window_comparison_slots(keys.iter().map(|&(_,key)|self.native_key_bytes(key)),largest,budget).min(part1_tiles);
            Some(crate::native_tiles::comparison::CanonicalComparisons::reserved(self,slots,&mut allocation)?)
        };
        Ok(NativeAdmission {allocation,comparisons,capacity,bytes,readback,part_cap})
    }

    pub(crate) fn prepare_native_rasters(
        &mut self,
        scene: SceneView<'_>,
        private_publication: Option<(SourceTarget, &RasterRevision)>,
        submission: Option<&submission::Submission>,
    ) -> Result<Option<NativeJob>, GpuRasterError> {
        self.prepare_native_rasters_with_admission(scene, private_publication, submission, None)
    }

    pub(crate) fn prepare_native_rasters_with_admission(
        &mut self,
        scene: SceneView<'_>,
        private_publication: Option<(SourceTarget, &RasterRevision)>,
        submission: Option<&submission::Submission>,
        mut admission: Option<&mut Option<NativeAdmission>>,
    ) -> Result<Option<NativeJob>, GpuRasterError> {
        let mut pending = source_access::pending_roots(scene);
        let private_target = private_publication
            .filter(|(t, r)| r.try_data().is_none() && scene.raster(*t).is_some());
        if let Some((target, _)) = private_target {
            pending.entry(target).or_insert(scene);
        }
        pending.retain(|target, _| !self.stamp.owns_capture(*target, submission));
        if self.native_edit.is_none() || pending.is_empty() {
            if let Some(slot) = admission.as_mut() { **slot = None; }
            if let Some(restore)=&mut self.restore_preflight {restore.native=None;}
            return Ok(None);
        }
        let mut frame = NativeFrame {
            capture: None,
            publications: Vec::new(),
            canonical_pages: Vec::new(),
        };
        self.native_worker_error()?;
        let runtime = self.raster.get_or_insert_with(Default::default);
        runtime.ensure_worker()?;
        let runtime = self.raster.as_ref().unwrap();
        let mut inputs = std::collections::VecDeque::new();
        let mut color_pins = Vec::new();
        #[cfg_attr(not(target_arch = "wasm32"), expect(clippy::mutable_key_type, reason = "Texture equality and hashing use immutable GPU handle identities"))]
        let mut validated = std::collections::HashSet::new();
        for (&id, &scene) in &pending {
            let scene_rev = scene.raster(id).unwrap();
            let private = private_target.filter(|(t, _)| *t == id).map(|(_, r)| r);
            let (revision, is_private) = match private {
                Some(pub_rev) => (pub_rev, true),
                None => (scene_rev, false),
            };
            if revision.try_data().is_some() {
                continue;
            }
            let Some(current) = runtime.targets.get(&id) else {
                continue;
            };
            let matches = if is_private {
                current.revision == *scene_rev
                    || (!current.revision.failed()
                        && self.stamp.matches_pending_predecessor(id, scene_rev, &current.revision))
            } else {
                current.revision == *revision
            };
            if !matches {
                frame.publications.clear();
                return Err(GpuRasterError::Invariant("prepared prepare native rasters state is inconsistent"));
            }
            let planned=self.restore_preflight.as_ref().map_or(&[][..],|restore|restore.outputs());
            let mut needed=self.native_capture_keys(id,planned.iter().filter_map(|(target,output)|(*target==id).then(||output.native_key()).flatten()));
            let (physical,watercolor)=self.raster_inputs(id,submission,|key|needed.contains(&key))?;
            let wet=|key:&TileKey|watercolor.is_some() || key.plane!=RasterPlane::WatercolorWetness;
            needed.retain(wet);
            if physical.len()!=needed.len() {frame.publications.clear();return Err(GpuRasterError::Invariant("prepared prepare native rasters state is inconsistent"));}
            let mut data = RasterData {
                tiles: current.contents.data().tiles.clone(),
                watercolor,
            };
            if watercolor.is_none() && data.has_plane(RasterPlane::WatercolorWetness) {data.tiles.retain(|key,_|wet(key));}
            let mut pinned = BTreeSet::new();
            for (key,pixels) in physical {
                let intent=current.contents.intent(key);
                let read=pixels.read(intent.version(),submission).ok_or(GpuRasterError::Invariant("accepted input is not readable"))?;
                validate_working_texture(crate::resident::TextureStorage::texture(read.value()),&mut validated)?;
                let (tile,name)=RasterTile::pending_from_live(key.plane.descriptor(self.document_color()),intent.version().clone());
                if key.plane == RasterPlane::Color { pinned.insert(key.coordinate); }
                inputs.push_back(NativeInput::Live {target:id,key,tile:tile.clone(),canonical:Some(name),intent});
                frame.canonical_pages.push((id,key.coordinate));
                data.tiles.insert(key,tile);
            }
            if !pinned.is_empty() { color_pins.push((id, Arc::new(pinned))); }
            frame.publications.push(Publication {
                id,
                revision: revision.clone(),
                data,
                predecessor: is_private.then(|| current.revision.clone()),
            });
        }
        drop(validated);
        if frame.publications.is_empty() {
            return Ok(None);
        }
        let held = admission.and_then(Option::take);
        let mut job = self.native_capture_job(frame, inputs, held)?;
        if !color_pins.is_empty() {
            let targets = &mut self.raster.as_mut().unwrap().targets;
            for (id, coords) in color_pins {
                if let Some(current) = targets.get_mut(&id) { current.contents.pin_capture(Arc::downgrade(&coords)); }
                job._live_pins.push(coords);
            }
            self.memory.forget_evictable_paint();
        }
        Ok(Some(job))
    }

    fn native_capture_job(&mut self, mut frame: NativeFrame, pending: std::collections::VecDeque<NativeInput>,
        held_admission: Option<NativeAdmission>) -> Result<NativeJob, GpuRasterError> {
        let output_bytes: u64 = pending.iter().map(|input| tile_output_bytes(input.tile())).sum();
        let live=!frame.publications.is_empty();
        if !live && output_bytes > layer_core::raster::MAX_PUBLICATION_BYTES {
            return Err(GpuRasterError::Effect(
                "Raster frame exceeds the 1 GiB native output budget".into(),
            ));
        }
        let (mut allocation,comparisons,readback,part_cap)=if live {
            let admission=held_admission.or_else(|| self.restore_preflight.as_mut().and_then(|restore|restore.native.take()));
            let Some(admission)=admission else {frame.publications.clear();return Err(GpuRasterError::Invariant("prepared native capture job state is inconsistent"));};
            if pending.len()>admission.capacity || output_bytes>admission.bytes {frame.publications.clear();return Err(GpuRasterError::Invariant("prepared native capture job state is inconsistent"));}
            (admission.allocation,admission.comparisons,admission.readback,admission.part_cap)
        }else {
            let readback=if output_bytes==0 {0}else {output_bytes.min(CAPTURE_CHUNK).next_power_of_two()};
            let total=output_bytes.saturating_add(readback);
            let allocation=self.admit_private_working(total).map_err(crate::frame_demand::Waiting::error)?;
            (allocation,None,readback,total)
        };
        for publication in &frame.publications {
            let pending_bytes = publication.data.tiles.values()
                .filter(|tile| tile.try_backing().is_none())
                .map(|tile| layer_core::raster::TileBlob::max_compressed_len(tile.descriptor()).unwrap() as u64)
                .sum::<u64>();
            publication.revision.reserve_pending_bytes(pending_bytes);
        }
        let returned=Arc::new(std::sync::Mutex::new(allocation.split(0).unwrap()));
        let compared=comparisons.is_some();
        let window_cap=comparisons.as_ref().map_or(pending.len(),|c|c.len());
        frame.capture = Some(NativeCapture {
            outputs: Vec::with_capacity(window_cap.min(pending.len())),
            pool: self.raster_buffers.clone(),
            device: self.device.for_resource(),
            queue: self.queue.clone(),
            readback:None,
            comparisons,
            allocation,
            returning:None,
            owner:self.memory.raster_owner(),
            pace:self.frame_pace.ledger(),
        });
        let capture=frame.capture.as_mut().unwrap();
        let paid=capture.allocation.split(readback).ok_or(GpuRasterError::Invariant("native readback exceeds its working reservation"))?;
        capture.prepare_readback(readback);drop(paid);
        self.native_edit.as_mut().unwrap().reserve_scratch(&self.device, &pending);
        Ok(NativeJob {frame,pending:PendingInputs(pending),compared,part_cap,returned,_live_pins:Vec::new(),started:false})
    }

    pub(crate) fn encode_private_tiles(&mut self, inputs: Vec<(wgpu::Texture, RasterTile)>, encoder: &mut submission::CommandEncoder)
        -> Result<NativeCapture, GpuRasterError> {
        #[cfg(test)]
        crate::scene::sources::assert_reading("private tile capture");
        validate_working_inputs(&inputs)?;
        let frame = NativeFrame { capture: None, publications: Vec::new(), canonical_pages: Vec::new() };
        let pending = inputs
            .into_iter()
            .map(|(texture, tile)| NativeInput::Private {
                texture,
                tile,
                canonical: None,
                changes: None,
            })
            .collect();
        let mut job = self.native_capture_job(frame, pending, None)?;
        while self.step_native_rasters(&mut job, encoder, MAX_BATCH_TILES)?.is_some() {}
        Ok(job.frame.capture.take().unwrap())
    }

    pub(crate) fn submit_private_tiles(&self,capture:NativeCapture)->Result<(),GpuRasterError> {
        self.raster.as_ref().unwrap().worker.as_ref().unwrap().submit_batch(capture)
    }

    fn native_worker_error(&self) -> Result<(), GpuRasterError> {
        if let Some(error) = self.raster.as_ref().and_then(|runtime| runtime.worker.as_ref()).and_then(|w| w.error.lock().unwrap().clone()) {
            return Err(GpuRasterError::Effect(error.to_string()));
        }
        Ok(())
    }

    pub(crate) fn native_window_ready(&self, job: &NativeJob) -> bool {
        let worker = self.raster.as_ref().and_then(|runtime| runtime.worker.as_ref());
        worker.is_some_and(|w| w.error.lock().unwrap().is_some()) || job.window_ready(worker)
    }

    fn open_native_window(
        &mut self,
        capture: &mut NativeCapture,
        returned: &std::sync::Mutex<crate::residency::Reservation>,
        (bytes, largest, compared, part_cap): (u64, u64, bool, u64),
        sizes: impl Iterator<Item = u64> + Clone,
    ) -> Result<bool, GpuRasterError> {
        {
            let mut b = returned.lock().unwrap();
            let back = b.bytes();
            capture.allocation.merge(b.split(back).unwrap());
        }
        let cmp = crate::native_tiles::comparison::RESULT_BYTES * u64::from(compared);
        let min_window = capture_readback(largest, largest, 0).saturating_add(largest).saturating_add(cmp);
        let (part_total, part_bytes, part_tiles) = native_part_bytes(sizes.clone(), bytes, largest, compared)?;
        if capture.allocation.bytes() < part_cap.min(part_total).max(min_window) {
            return Ok(false);
        }
        let budget = capture.allocation.bytes().min(part_cap).min(part_total);
        let readback = window_readback(part_bytes, part_tiles, largest, budget, compared);
        drop(
            capture
                .allocation
                .split(readback)
                .ok_or(GpuRasterError::Invariant("native readback exceeds its working reservation"))?
        );
        capture.prepare_readback(readback);
        if compared {
            let slots = window_comparison_slots(sizes, largest, budget.saturating_sub(readback)).min(part_tiles);
            capture.comparisons = Some(
                crate::native_tiles::comparison::CanonicalComparisons::reserved(self, slots, &mut capture.allocation)?
            );
        }
        Ok(true)
    }
    pub(crate) fn flush_native_window(&mut self, job: &mut NativeJob) -> Result<bool, GpuRasterError> {
        self.native_worker_error()?;
        let worker=self.raster.as_ref().and_then(|runtime|runtime.worker.as_ref()).ok_or(GpuRasterError::Invariant("a native capture has a backing worker"))?;
        let flushable=!job.window_open() || job.complete();
        let capture=job.frame.capture.as_mut().ok_or(GpuRasterError::Invariant("a native job holds its capture"))?;
        if !flushable || capture.outputs.is_empty() || !worker.can_accept(capture.storage_bytes()) {return Ok(false);}
        worker.submit_batch(capture.take_window(Arc::downgrade(&job.returned)))?;
        Ok(true)
    }
    pub(crate) fn admit_native_window(&mut self, job: &mut NativeJob) -> Result<(), GpuRasterError> {
        self.flush_native_window(job)?;
        if job.complete() {return if job.outputs_empty() {Ok(())} else {Err(GpuRasterError::NotReady)};}
        if job.window_open() {return Ok(());}
        if !job.outputs_empty() {return Err(GpuRasterError::NotReady);}
        let (bytes,largest,_)=job.remaining();
        let (compared,part_cap)=(job.compared,job.part_cap);
        let capture=job.frame.capture.as_mut().ok_or(GpuRasterError::Invariant("a native job holds its capture"))?;
        capture.recycle_window(&job.returned);
        let sizes: Vec<u64> = job.pending.iter().map(|input| tile_output_bytes(input.tile())).collect();
        if !self.open_native_window(capture, &job.returned, (bytes, largest, compared, part_cap), sizes.iter().copied())? {
            return Err(GpuRasterError::NotReady);
        }
        Ok(())
    }
    pub(crate) fn stamp_tile_bytes(&self, is_mask: bool) -> u64 {
        self.native_key_bytes(TileKey {
            plane: if is_mask { RasterPlane::Mask } else { RasterPlane::Color },
            coordinate: [0; 2]
        })
    }
    pub(crate) fn stamp_capture_minimum(&self, is_mask: bool) -> Result<u64, GpuRasterError> {
        if self.native_edit.is_none() {
            Ok(0)
        } else {
            Self::capture_minimum(1, self.stamp_tile_bytes(is_mask))
        }
    }
    pub(crate) fn stamp_capture_part_bytes(&self, count: usize, is_mask: bool) -> u64 {
        if count == 0 || self.native_edit.is_none() {
            0
        } else {
            stamp_part_bytes(count, self.stamp_tile_bytes(is_mask))
        }
    }
    pub(crate) fn stamp_full_capture_bytes(&self, pages: usize, is_mask: bool) -> u64 {
        if pages == 0 || self.native_edit.is_none() {
            return 0;
        }
        stamp_capture_plan(pages, pages, self.stamp_tile_bytes(is_mask), u64::MAX)
            .map_or(0, |(bytes, _)| bytes)
    }
    pub(crate) fn stamp_window_plan(
        &self,
        total: u64,
        pages: usize,
        dest_bytes: u64,
        is_mask: bool
    ) -> Result<StampWindowPlan, GpuRasterError> {
        if pages == 0 || self.native_edit.is_none() {
            return Ok(StampWindowPlan { max_destinations: pages, capture_bytes: 0, part_tiles: pages.max(1) });
        }
        let tile = self.stamp_tile_bytes(is_mask);
        let max_k = pages.min((total / dest_bytes.max(1)) as usize);
        (1..=max_k)
            .rev()
            .find_map(|k| {
                let rem = total.checked_sub((k as u64).saturating_mul(dest_bytes))?;
                let (capture_bytes, part_tiles) = stamp_capture_plan(k, pages, tile, rem)?;
                debug_assert!(stamp_part_bytes(pages.min(part_tiles), tile) <= capture_bytes);
                Some(StampWindowPlan { max_destinations: k, capture_bytes, part_tiles })
            })
            .ok_or(GpuRasterError::StrokeMemory)
    }
    pub(crate) fn open_stamp_capture(
        &mut self,
        mut allocation: crate::residency::Reservation,
        slots: usize,
        pages: usize,
        part_tiles: usize,
        is_mask: bool,
    ) -> Result<(NativeCapture, Arc<std::sync::Mutex<crate::residency::Reservation>>), GpuRasterError> {
        self.raster.get_or_insert_with(Default::default).ensure_worker()?;
        let returned = Arc::new(std::sync::Mutex::new(allocation.split(0).unwrap()));
        let mut capture = NativeCapture {
            outputs: Vec::with_capacity(part_tiles.min(pages)),
            pool: self.raster_buffers.clone(),
            device: self.device.for_resource(),
            queue: self.queue.clone(),
            readback: None,
            comparisons: None,
            allocation,
            returning: None,
            owner: self.memory.raster_owner(),
            pace: self.frame_pace.ledger(),
        };
        let _ = self.reopen_stamp_capture(&mut capture, &returned, pages, part_tiles, is_mask)?;
        self.reserve_stamp_scratch(is_mask, slots);
        Ok((capture, returned))
    }
    pub(crate) fn reserve_stamp_scratch(&mut self, is_mask: bool, slots: usize) {
        self.native_edit.as_mut().unwrap().reserve_scratch_for(&self.device, is_mask, slots.min(MAX_BATCH_TILES));
    }
    pub(crate) fn reopen_stamp_capture(
        &mut self,
        capture: &mut NativeCapture,
        returned: &std::sync::Mutex<crate::residency::Reservation>,
        remaining: usize,
        part_tiles: usize,
        is_mask: bool,
    ) -> Result<bool, GpuRasterError> {
        {
            let mut b = returned.lock().unwrap();
            let back = b.bytes();
            capture.allocation.merge(b.split(back).unwrap());
        }
        let tile = self.stamp_tile_bytes(is_mask);
        if capture.window_capacity(tile) > 0 {
            return Ok(true);
        }
        if !capture.outputs.is_empty() {
            return Ok(false);
        }
        capture.recycle_window(returned);
        let count = remaining.min(part_tiles.max(1));
        if capture.allocation.bytes() < stamp_part_bytes(count, tile) {
            return Ok(false);
        }
        self.open_native_window(
            capture,
            returned,
            ((count as u64).saturating_mul(tile), tile, true, stamp_part_bytes(count, tile)),
            std::iter::repeat_n(tile, count),
        )
    }
    pub(crate) fn encode_stamp_native_batch(
        &mut self,
        capture: &mut NativeCapture,
        items: Vec<(wgpu::Texture, RasterTile, Option<layer_core::raster::CanonicalWriter>)>,
        encoder: &mut submission::CommandEncoder
    ) -> Result<(), GpuRasterError> {
        let mut pending: std::collections::VecDeque<_> = items
            .into_iter()
            .map(|(texture, tile, canonical)| NativeInput::Private {
                texture,
                tile,
                canonical,
                changes: None
            })
            .collect();
        while !pending.is_empty() {
            self.encode_native_batch(capture, &mut pending, encoder, MAX_BATCH_TILES)?;
        }
        Ok(())
    }
    pub(crate) fn step_native_rasters(
        &mut self,
        job: &mut NativeJob,
        encoder: &mut submission::CommandEncoder,
        max_tiles: usize,
    ) -> Result<Option<usize>, GpuRasterError> {
        if !job.started {
            job.started = true;
        } else if job.pending.is_empty() {
            return Ok(None);
        }
        self.encode_native_batch(job.frame.capture.as_mut().unwrap(), &mut job.pending, encoder, max_tiles).map(Some)
    }

    fn encode_native_batch(
        &mut self,
        capture: &mut NativeCapture,
        pending: &mut std::collections::VecDeque<NativeInput>,
        encoder: &mut submission::CommandEncoder,
        max_tiles: usize,
    ) -> Result<usize, GpuRasterError> {
        let native = self.native_edit.as_ref().unwrap();
        let mut views = crate::native_tiles::PublicationViews::default();
        let max_by_cmp = capture.comparisons.as_ref().map_or(usize::MAX, |c| c.len().saturating_sub(capture.outputs.len()));
        let mut room = capture.allocation.bytes();
        let count = pending.iter().take(MAX_BATCH_TILES.min(max_tiles).min(max_by_cmp))
            .take_while(|input| room.checked_sub(tile_output_bytes(input.tile())).inspect(|left| room = *left).is_some()).count();
        if count == 0 && !pending.is_empty() {
            return Err(GpuRasterError::Invariant(
                "native outputs exceed their working reservation",
            ));
        }
        let paid = capture.allocation.split(pending.iter().take(count).map(|input|tile_output_bytes(input.tile())).sum())
            .ok_or(GpuRasterError::Invariant("native outputs exceed their working reservation"))?;
        let submission=encoder.submission();
        let mutate=!self.snapshot_worker || native.promoter.is_none();
        let mut live_residents=Vec::with_capacity(count);
        for input in pending.iter().take(count) {
            live_residents.push(match input {
                NativeInput::Live {target,key,intent,..}=>{
                    self.validate_raster_intent(*target,intent)?;
                    Some(self.raster_input(*target,*key,intent.version(),Some(&submission))?)
                }
                NativeInput::Private {..}=>None,
            });
        }
        let access=live_residents.iter_mut().zip(pending.iter().take(count)).map(|(pixels,input)| {
            match (pixels,input) {
                (Some(pixels),NativeInput::Live {intent,..})=> {
                    if mutate {pixels.write(intent,&submission).map(NativeAccess::Write).ok_or(GpuRasterError::Invariant("accepted destination is not writable"))}
                    else {pixels.read(intent.version(),Some(&submission)).map(NativeAccess::Read).ok_or(GpuRasterError::Invariant("accepted input is not readable"))}
                }
                (None,NativeInput::Private {texture,..})=>Ok(NativeAccess::Private(texture)),
                _=>unreachable!(),
            }
        }).collect::<Result<Vec<_>,GpuRasterError>>()?;
        if count != 0 {
            let first = capture.outputs.len();
            capture.outputs.extend(pending.iter().take(count).map(|input| {
                let tile=input.tile();
                let resource=self.raster_buffers.take_native(&self.device,tile.descriptor());
                let charge=self.raster_buffers.charge(resource.bytes());
                NativeOutput::new(resource,tile.clone(),charge)
            }));
            let writes = capture.outputs[first..].iter_mut().map(|output| output.initialize(&submission)
                .ok_or(GpuRasterError::Invariant("prepared step native rasters state is inconsistent"))).collect::<Result<Vec<_>, _>>()?;
            let mut color = Vec::new();
            let mut scalar = Vec::new();
            let mut color_changes=Vec::new();
            let mut promotions = Vec::new();
            for (index,(input, output)) in pending.iter().take(count).zip(&writes).enumerate() {
                let tile=input.tile();
                let texture=access[index].texture();
                let canonical = if tile.descriptor().channels != 1 {
                    let canonical = native.colors.get(color.len()).unwrap_or(texture);
                    let pool::Resource::Texture(encoded) = output.value() else { unreachable!() };
                    color_changes.push(match input {
                        NativeInput::Live {target,key,..}=>self.changed_cells.as_ref().and_then(|c|c.buffer(*target,key.coordinate)),
                        NativeInput::Private {changes,..}=>changes.as_ref(),
                    });
                    color.push(NativeTileRequest {
                        working: texture,
                        encoded,
                        canonical,
                        transfer: &native.transfer,
                        depth: self.document_color().depth,
                        alpha: tile.descriptor().alpha,
                        region: [0, 0, 256, 256],
                    });
                    canonical
                } else {
                    let canonical = native.scalars.get(scalar.len()).unwrap_or(texture);
                    let pool::Resource::Buffer(encoded) = output.value() else {
                        unreachable!()
                    };
                    scalar.push(NativeScalarRequest {
                        working: texture,
                        encoded,
                        canonical,
                        depth: self.document_color().depth.coverage(),
                        region: [0, 0, 256, 256],
                    });
                    canonical
                };
                promotions.push(NativePromotion {
                    canonical,
                    working: texture,
                    region: [0, 0, 256, 256],
                });
            }
            let color_comparisons=capture.comparisons.as_ref().filter(|_|!color.is_empty()).map(|c|c.window(first,color.len()));
            let scalar_comparisons=capture.comparisons.as_ref().filter(|_|!scalar.is_empty()).map(|c|c.window(first+color.len(),scalar.len()));
            let color_count=color.len();
            let color=if color_comparisons.is_none() && color_changes.iter().all(Option::is_none) {
                native.color.prepare(&self.device,&color,&mut views)?
            }else {native.color.prepare_compared(&self.device,&color,&mut views,&color_changes,color_comparisons.as_ref())?};
            let scalar=if scalar_comparisons.is_none() {native.scalar.prepare(&self.device,&scalar,&mut views)?}
                else {native.scalar.prepare_compared(&self.device,&scalar,&mut views,scalar_comparisons.as_ref())?};
            let promotions = native
                .promoter
                .as_ref()
                .filter(|_| !self.snapshot_worker)
                .map(|promoter| {
                    promoter.prepare(&self.device, &promotions, &mut views)
                })
                .transpose()?;
            let output_encodings = writes
                .into_iter()
                .zip(pending.iter().take(count))
                .map(|(write, input)| write.encoded(input.tile().capture_name()))
                .collect::<Vec<_>>();
            let working_encodings = access
                .into_iter()
                .zip(pending.iter().take(count))
                .map(|(pixels, input)| pixels.encoded(input.tile().content_version()))
                .collect::<Vec<_>>();
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                native.color.encode(&mut pass, &color);
                native.scalar.encode(&mut pass, &scalar);
            }
            let encoded_submission=encoder.submission();
            for encoding in output_encodings {encoding.publish(&encoded_submission);}
            if let (Some(promoter), Some(promotions)) = (&native.promoter, promotions) {
                encoder.reserve_passes(promotions.pass_count());
                promoter.encode(encoder, &promotions);
            }
            let mut color_index=0;let mut scalar_index=0;
            for (index,input) in pending.iter_mut().take(count).enumerate() {
                let slot=if input.tile().descriptor().channels==1 {let n=color_count+scalar_index;scalar_index+=1;n}else {let n=color_index;color_index+=1;n};
                let writer=match input {NativeInput::Live {canonical,..}|NativeInput::Private {canonical,..}=>canonical.take()};
                if let (Some(comparisons),Some(writer))=(&capture.comparisons,writer) {
                    capture.outputs[first+index].comparison=Some(comparisons.result(first+slot,writer));
                }
            }

            let working_submission=encoder.submission();
            for (input,encoding) in pending.iter().take(count).zip(working_encodings) {
                if let (NativeInput::Live {target,..},Some(encoding))=(input,encoding) {
                    self.record_raster_write(*target,encoding.publish(&working_submission))?;
                }
            }
            pending.drain(..count);
        }
        drop(paid);
        Ok(count)
    }

    pub(crate) fn finish_native_rasters(
        &mut self,
        mut frame: NativeFrame,
        commit: bool,
    ) -> Result<(), GpuRasterError> {
        let runtime = self.raster.as_mut().unwrap();
        let worker = runtime.worker.as_ref().unwrap();
        let refused = if let Some(failed) = worker.error.lock().unwrap().clone() {
            if let Some(capture) = frame.capture.take() { capture.fail(&failed); }
            Some(GpuRasterError::Effect(failed.to_string()))
        } else {
            frame.capture.take().filter(|capture| !capture.outputs.is_empty())
                .and_then(|capture| worker.submit_batch(capture).err())
        };
        while let Some(publication) = frame.publications.pop() {
            if let Some(error) = &refused {
                let _ = publication.revision.publish(Err(error.to_string()));
                continue;
            }
            let data = if commit {
                match publication.revision.publish(Ok(publication.data)) {
                    Err(_) if publication.revision.failed() => continue,
                    published => published.map_err(GpuRasterError::Effect)?,
                }
                publication.revision.wait_data().map_err(GpuRasterError::Effect)?
            } else {
                Arc::new(publication.data)
            };
            let current = runtime.targets.get_mut(&publication.id).unwrap();
            let prev_versions = publication.predecessor.as_ref().map(|_| current.contents.versions());
            let prev_data = publication.predecessor.as_ref().map(|_| current.contents.data().clone());
            current.revision = publication.revision.clone();
            current.contents.published(data);
            self.native_edit
                .as_mut()
                .unwrap()
                .backing
                .insert(publication.id, current.contents.data().clone());
            if let Some(predecessor) = publication.predecessor {
                self.stamp.note_private_publication(
                    publication.id,
                    predecessor,
                    publication.revision,
                    prev_versions.unwrap(),
                    prev_data.unwrap(),
                );
            }
        }
        Ok(())
    }
}

#[cfg_attr(not(target_arch = "wasm32"), expect(clippy::mutable_key_type, reason = "Texture equality and hashing use immutable GPU handle identities"))]
fn validate_working_texture(texture: &wgpu::Texture, identities: &mut std::collections::HashSet<wgpu::Texture>) -> Result<(), GpuRasterError> {
    if !identities.insert(texture.clone())
        || texture.size() != (wgpu::Extent3d { width: 256, height: 256, depth_or_array_layers: 1 })
        || texture.mip_level_count() != 1
        || texture.sample_count() != 1
        || texture.dimension() != wgpu::TextureDimension::D2
        || !matches!(texture.format(), wgpu::TextureFormat::Rgba32Float | wgpu::TextureFormat::R32Float)
        || !texture.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING)
    {
        return Err(GpuRasterError::Color("Invalid native working ownership or layout".into()));
    }
    Ok(())
}

#[cfg_attr(not(target_arch = "wasm32"), expect(clippy::mutable_key_type, reason = "Texture equality and hashing use immutable GPU handle identities"))]
fn validate_working_inputs(inputs: &[(wgpu::Texture, RasterTile)]) -> Result<(), GpuRasterError> {
    let mut identities = std::collections::HashSet::new();
    for (texture, _) in inputs {
        validate_working_texture(texture, &mut identities)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
