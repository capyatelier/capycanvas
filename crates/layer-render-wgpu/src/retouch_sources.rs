//! What retouching strokes copy from, kept apart from the pages they paint.
//! Before a stroke first writes a target page, the page is copied GPU to GPU
//! as the stroke found it. A cache holds the composite of the reference layers
//! below the target. While the pen is down nothing here uploads or waits: a
//! page that isn't ready is a miss, and the stroke replays once contact ends.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[path = "heal.rs"]
mod heal;

/// Stroke-start pages kept ready while a retouching tool is selected.
const POOL_PAGES: usize = 16;
/// Cached reference pages, 1 MiB each.
pub(super) const REFERENCE_PAGES: usize = 96;
/// Reference pages captured per quiet frame before a stroke needs them.
const PREFETCH_PAGES: usize = 2;
/// Pages prefetched on each side of a focus point.
const PREFETCH_RING: i64 = 2;
/// A gather's first pixel, padded to 16 bytes, then its mapping.
const PARAMETER_BYTES: u64 = 80;

struct PageStorage { texture:wgpu::Texture, view:wgpu::TextureView, _charge:residency::Charge }
impl resident::Storage for PageStorage {fn storage_bytes(&self)->u64 {texture_bytes(&self.texture)}}
impl resident::TextureStorage for PageStorage {
    fn texture(&self)->&wgpu::Texture {&self.texture}
    fn view(&self)->&wgpu::TextureView {&self.view}
}
pub(super) struct Page {
    pixels:resident::Resident<PageStorage>,
}
impl Page {
    fn admit(r:&WgpuRasterizer,class:residency::Class)->Result<residency::Reservation,residency::Blocked> {
        r.admit_raster(&r.raster_tiers.retouch,class,u64::from(PAGE_SIZE).pow(2)*u64::from(r.device.working_format().block_copy_size(None).unwrap()))
    }
    fn new(r:&WgpuRasterizer,held:residency::Reservation,label:&'static str)->Self {
        let (texture,view)=create_color_target(&r.device,[PAGE_SIZE;2],label);
        let _charge=held.charge();
        Self {pixels:resident::Resident::unwritten(PageStorage {texture,view,_charge})}
    }
    fn read(&self,expected:&layer_core::raster::ContentVersion,consumer:Option<&submission::Submission>)->Result<resident::Read<'_,PageStorage>,GpuRasterError> {
        self.pixels.read(expected,consumer)
            .ok_or(GpuRasterError::NotReady)
    }
    fn destination(&mut self,capture:layer_core::raster::ContentVersion,complete:bool,receipt:&submission::Submission)
        ->Result<(wgpu::Texture,wgpu::TextureView,resident::Encoding),GpuRasterError> {
        let write=self.pixels.overwrite(receipt).ok_or(GpuRasterError::Invariant("accepted destination is not writable"))?.completed(complete);
        let texture=write.value().texture.clone();let view=write.value().view.clone();
        let encoding=write.encoded(capture);
        Ok((texture,view,encoding))
    }
}

pub(super) struct Pipelines {
    layout: crate::bindings::Layout,
    gather: Deferred<wgpu::RenderPipeline>,
    copy: Deferred<wgpu::RenderPipeline>,
    heal: Arc<heal::Pipelines>,
}
impl Pipelines {
    fn new(device: &PipelineDevice) -> Self {
        let mut entries: Vec<_> =
            (0..8).map(|binding| bindings::texture(binding, wgpu::ShaderStages::FRAGMENT, false)).collect();
        entries.push(bindings::buffer(
            8,
            wgpu::ShaderStages::FRAGMENT,
            wgpu::BufferBindingType::Uniform,
            false,
            NonZeroU64::new(PARAMETER_BYTES),
        ));
        let layout = bindings::layout(device, "retouch sources", &entries);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("retouch sources"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = Deferred::wgsl(
            device,
            "retouch sources",
            compose_wgsl(&[&working_color::shader(device), include_str!("retouch_sample.wgsl"), include_str!("retouch_sources.wgsl")]),
        );
        let pipeline = |entry: &'static str| {
            let (device, layout, shader) = (device.for_recipe(), pipeline_layout.clone(), shader.clone());
            Deferred::pipeline(move |mode| {
                fullscreen_pipeline_recipe(mode, &device, &layout, &shader, entry, None, device.working_format(), "retouch sources")
            })
        };
        Self { layout, gather: pipeline("gather_main"), copy: pipeline("copy_main"), heal: Arc::new(heal::Pipelines::new(device)) }
    }

    pub fn required(&self,execution:BrushExecution) -> (Vec<Deferred<wgpu::RenderPipeline>>, Vec<Deferred<wgpu::ComputePipeline>>) {
        (vec![self.gather.clone(),self.copy.clone()],self.heal.required(execution))
    }
}

/// Work the sources did, cumulative. A capture that could block uploads
/// source pixels or waits for the GPU; it never runs during a contact.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Counts {
    pub copies: u64,
    pub captures: u64,
    pub blocking: u64,
    pub misses: u64,
    pub heals: u64,
}

/// The latest retouching stroke's target pages as the stroke found them. None
/// marks a page that was empty when the stroke first painted it.
struct StrokePages {
    frame:Arc<artwork::Frame>,
    input:scene::Input,
    versions:raster::contents::Versions,
    id: StrokeId,
    target: SourceTarget,
    retouch: layer_core::Retouch,
    pages: BTreeMap<[u32; 2], Option<(usize,layer_core::raster::ContentVersion)>>,
    /// Bounds of the dabs the stroke laid down on each page, in the target's
    /// pixels.
    damage: BTreeMap<[u32; 2], PixelRect>,
}

/// The reference frame a cache was captured from: the member layers' raster,
/// placement and appearance. The target is not a member, so painting it keeps
/// the cache.
struct ReferenceKey {
    input:scene::Input,
    versions:crate::IdMap<SourceTarget,raster::contents::Versions>,
    members: Arc<BTreeSet<OccurrenceHandle>>,
    extent: [u32; 2],
    blend_space: layer_core::BlendSpace,
    scene: Arc<SceneSnapshot>,
    scope: SceneScope,
}
impl ReferenceKey {
    fn new(r:&WgpuRasterizer,frame:&artwork::Frame,members:&Arc<BTreeSet<OccurrenceHandle>>,extent:[u32;2])->Result<Self,GpuRasterError> {
        let reference=reference_frame(frame,members);let packet=reference.packet(extent);
        let mut versions=crate::IdMap::default();
        for target in source_access::placed_targets(packet.scene) {match r.raster_versions(packet.scene,target) {
            Ok(value)=>{versions.insert(target,value);},Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_))=>{},Err(error)=>return Err(error),
        }}
        let input=scene::Input::from_declared(packet,versions.clone())?;
        Ok(Self {input,versions,members:members.clone(),extent,blend_space:frame.blend_space,scene:frame.scene.clone(),
            scope:SceneScope::Members(members.iter().copied().collect::<Vec<_>>().into())})
    }
    fn current(&self,r:&WgpuRasterizer,scene:SceneView<'_>)->Result<bool,GpuRasterError> {
        for (target,expected) in &self.versions {
            let actual=r.raster_versions(scene,*target)?;
            if [RasterPlane::Color,RasterPlane::Mask,RasterPlane::WatercolorWetness].into_iter()
                .any(|plane|expected.root(plane).matches(&actual.root(plane))!=Some(true)) {return Ok(false);}
        }
        Ok(true)
    }
    fn matches(&self, frame: &artwork::Frame, members: &BTreeSet<OccurrenceHandle>, extent: [u32; 2]) -> bool {
        let previous=self.scene.view().with_scope(&self.scope);let current=frame.scene.view().with_scope(&self.scope);
        let composition=|scene:SceneView<'_>|scene.order().iter().filter(|&&h|scene.includes(h))
            .map(|&h|[Some(h),scene.evaluation_parent(h),scene.clipping_base(h),scene.effect_owner(h)]).collect::<Vec<_>>();
        *self.members == *members && self.extent == extent && self.blend_space == frame.blend_space
            && (Arc::ptr_eq(&self.scene.index,&frame.scene.index) || composition(previous)==composition(current))
            && self.members.iter().all(|&h| previous.same_occurrence(current,h,true)
                && previous.effect_handle(h).is_none_or(|e| previous.artwork().effects.id(e) == current.artwork().effects.id(e))
                && previous.visible(h)==current.visible(h) && previous.occurrence_offset(h)==current.occurrence_offset(h)
                && previous.source_target(h).is_none_or(|target|previous.target_offset(target)==current.target_offset(target)))
    }
}

struct Slot {
    page: Page,
    coordinate: Option<[u32; 2]>,
    used: u64,
    bound: bool,
}

/// Composites of the reference layers below the target, by document page,
/// least recently used first out.
#[derive(Default)]
struct ReferenceCache {
    key: Option<ReferenceKey>,
    frame: Option<Arc<artwork::Frame>>,
    pages: BTreeMap<[u32; 2], (usize,layer_core::raster::ContentVersion)>,
    slots: Vec<Slot>,
    clock: u64,
    analysis_job: Option<crate::effect_analysis::Job>,
    analyses: Option<Result<crate::effect_analysis::Candidate, String>>,
    wait: crate::frame_demand::UnitWait,
    lease: Option<crate::watercolor::Lease>,
}
impl ReferenceCache {
    fn validate(&mut self,r:&WgpuRasterizer,frame:&artwork::Frame,members:&Arc<BTreeSet<OccurrenceHandle>>,extent:[u32;2])->Result<(),GpuRasterError> {
        if self.key.as_ref().is_some_and(|key| key.matches(frame, members, extent)) {
            let mut current = reference_frame(frame, members);
            if let Some(previous) = &self.frame {
                let prev = previous.scene.view();
                let phases: Vec<_> = members.iter().filter_map(|&h| {
                    let effect = prev.effect_handle(h)?;
                    previous.scene.context.phases.iter().find(|(id, _)| *id == effect).copied()
                }).collect();
                current.time = previous.time;
                Arc::make_mut(&mut current.scene).context = layer_core::authored::EvaluationContext {
                    elapsed: previous.scene.context.elapsed,
                    phases: phases.into(),
                };
            }
            self.frame = Some(Arc::new(current));
            return Ok(());
        }
        self.rebuild(r,frame,members,extent)
    }
    fn rebuild(&mut self,r:&WgpuRasterizer,frame:&artwork::Frame,members:&Arc<BTreeSet<OccurrenceHandle>>,extent:[u32;2])->Result<(),GpuRasterError> {
        let key=ReferenceKey::new(r,frame,members,extent)?;
        self.analysis_job = None; self.analyses = None; self.lease = None;
        self.key = Some(key);
        self.frame = Some(Arc::new(reference_frame(frame, members)));
        self.pages.clear();
        for slot in &mut self.slots {
            slot.coordinate = None;
        }
        Ok(())
    }
    fn leased(&self)->bool {self.lease.as_ref().is_some_and(|lease|!lease.cancelled())}
    fn read(&mut self,r:&WgpuRasterizer,frame:&artwork::Frame,members:&Arc<BTreeSet<OccurrenceHandle>>,extent:[u32;2])->Result<(),GpuRasterError> {
        if self.leased() {return Ok(());}
        if !self.key.as_ref().is_some_and(|key|key.current(r,frame.scene.view()).unwrap_or(false)) {self.rebuild(r,frame,members,extent)?;}
        let reference=self.frame.as_ref().ok_or(GpuRasterError::Invariant("a read reference cache has no frame"))?;
        self.lease=Some(r.wet.lease(source_access::placed_targets(reference.packet(extent).scene)));
        Ok(())
    }
    fn analysis_ready(&mut self, r: &WgpuRasterizer) -> Result<bool, GpuRasterError> {
        let Some(frame) = &self.frame else { return Ok(true); };
        if !frame.scene.view().order().iter().any(|&h| frame.scene.view().with_scope(&frame.scope).visible(h)
            && frame.scene.view().effect(h).is_some_and(|effect| effect.program.analysis().is_some())) { return Ok(true); }
        if let Some(result) = &self.analyses { return result.as_ref().map(|_| true).map_err(|e| GpuRasterError::Effect(e.clone())); }
        if let Some(job) = &mut self.analysis_job {
            if let Some(result) = job.take() { self.analyses = Some(result); self.analysis_job = None; return self.analysis_ready(r); }
        } else {
            let input = crate::effect_analysis::BakeInput {scene: frame.scene.clone(), scope: frame.scope.clone(), offset: layer_core::Point::default(), extent: self.key.as_ref().unwrap().extent,
                color: r.document_color, blend: frame.blend_space, time: frame.time};
            match crate::effect_analysis::Job::frame(r.snapshot_gpu(), input) {
                Ok(job) => self.analysis_job = Some(job),
                Err(error) => { self.analyses = Some(Err(error.clone())); return Err(GpuRasterError::Effect(error)); }
            }
        }
        Ok(false)
    }
    fn get(&mut self, coordinate: [u32; 2]) -> Option<usize> {
        let index=self.pages.get(&coordinate)?.0;
        self.clock += 1;
        self.slots[index].used = self.clock;
        Some(index)
    }
    fn claim(&mut self, r: &WgpuRasterizer, coordinate: [u32; 2]) -> Result<Option<usize>, GpuRasterError> {
        self.clock += 1;
        let free = self.slots.iter().position(|s| s.coordinate.is_none() && !s.bound);
        let oldest = (0..self.slots.len()).filter(|&i| !self.slots[i].bound).min_by_key(|i| self.slots[*i].used);
        let index = match free {
            Some(index) => index,
            None if self.slots.len() < REFERENCE_PAGES => match (self.wait.eligible(r).map(|_| Page::admit(r, residency::Class::Visible)), oldest) {
                (Some(Ok(held)), _) => {
                    self.wait = Default::default();
                    let page = Page::new(r, held, "retouch reference page");
                    self.slots.push(Slot { page, coordinate: None, used: 0, bound: false });
                    self.slots.len() - 1
                }
                (_, Some(index)) => index,
                (Some(Err(need)), None) => { self.wait = crate::frame_demand::UnitWait::parked(need, crate::frame_demand::Allowance::Fresh); return Ok(None); }
                (None, None) => return Ok(None),
            },
            None => oldest.ok_or(GpuRasterError::Invariant("every reference page awaits its draw"))?,
        };
        if let Some(evicted) = self.slots[index].coordinate.replace(coordinate) {
            self.pages.remove(&evicted);
        }
        self.slots[index].used = self.clock;
        self.pages.insert(coordinate,(index,layer_core::raster::ContentName::fresh().into()));
        Ok(Some(index))
    }
    fn room(&self, mapping: &Mapping) -> bool {
        let waiting = self.slots.iter().filter(|slot| slot.bound).count();
        let added = block_pages(mapping.blocks[1]).into_iter().flatten()
            .filter(|coordinate| !self.pages.get(coordinate).is_some_and(|(slot, _)| self.slots[*slot].bound)).count();
        mapping.references.is_none() || waiting + added <= REFERENCE_PAGES
    }
    fn drawn(&mut self) {
        for slot in &mut self.slots { slot.bound = false; }
    }
    fn release(&mut self, index: usize) {
        if let Some(coordinate) = self.slots[index].coordinate.take() {
            self.pages.remove(&coordinate);
        }
    }
}

/// The document frame with only `members` visible: references render without
/// the target or anything above it, over the paper only when it is a member.
fn reference_frame(frame: &artwork::Frame, members: &BTreeSet<OccurrenceHandle>) -> artwork::Frame {
    let mut reference = frame.clone(); reference.previews.clear();
    reference.scope = SceneScope::Members(members.iter().copied().collect::<Vec<_>>().into());
    reference
}

fn lone_layer(frame: &artwork::Frame) -> Option<SourceTarget> {
    let scene = frame.scene.view().with_scope(&frame.scope);
    let mut visible = scene.order().iter().copied().filter(|&h| scene.visible(h));
    let handle = visible.next()?; let o = scene.occurrence(handle)?; let target = scene.source_target(handle)?;
    let pigment = scene.raster(target).and_then(|root| root.try_data()).is_some_and(|data| data.is_ok_and(|data| data.watercolor.is_none()));
    (visible.next().is_none() && matches!(target, SourceTarget::Paint(_)) && o.opacity == 1. && o.mask.is_none() && pigment
        && scene.parent(handle).is_none() && !o.attachment.is_clip() && o.blend == layer_core::LayerBlend::Normal && scene.target_offset(target) == [0; 2]
        && crate::color_tone(scene, target) == 0).then_some(target)
}

/// Pages within `PREFETCH_RING` of each point, nearest rings first.
fn rings(points: &[layer_core::Point], extent: [u32; 2]) -> Vec<[u32; 2]> {
    let pages = extent.map(|n| i64::from(n.div_ceil(PAGE_SIZE)));
    let mut ordered = Vec::new();
    for radius in 0..=PREFETCH_RING {
        for point in points {
            let center = [point.x, point.y].map(|v| (v / PAGE_SIZE as f32).floor() as i64);
            for y in center[1] - radius..=center[1] + radius {
                for x in center[0] - radius..=center[0] + radius {
                    let ring = (x - center[0]).abs().max((y - center[1]).abs()) == radius;
                    let coordinate = [x as u32, y as u32];
                    if ring && (0..pages[0]).contains(&x) && (0..pages[1]).contains(&y) && !ordered.contains(&coordinate) {
                        ordered.push(coordinate);
                    }
                }
            }
        }
    }
    ordered.truncate(REFERENCE_PAGES / 2);
    ordered
}

/// A region of the target to sample, in the target's pixels, and the source
/// point each destination pixel reads: `scale * destination + offset`. A
/// stroke's own gather names it, with its target and source; otherwise the
/// latest retouching stroke or the prepared tool is sampled.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Gather {
    pub region: PixelRect,
    pub scale: [f32; 2],
    pub offset: [f32; 2],
    pub stroke: Option<(StrokeId, SourceTarget, layer_core::Retouch)>,
}

/// What `retouch_sample.wgsl` reads for a gather: sixteen words that map its
/// destination pixels to the source, and the 2x2 blocks of target and
/// reference pages they address.
pub(super) struct Mapping {
    pub words: [u32; 16],
    mode: Mode,
    target: SourceTarget,
    stroke: Option<StrokeId>,
    references: Option<Arc<BTreeSet<OccurrenceHandle>>>,
    blocks: [[i64; 2]; 2],
}

#[derive(Clone, Copy)]
#[repr(u32)]
enum Mode {
    None = 0,
    Target = 1,
    References = 2,
    Tint = 3,
}

impl Mapping {
    /// A source that reads no pages: nothing, or Spot Healing's live tint.
    pub fn fixed(tint: bool) -> Self {
        let mode = if tint { Mode::Tint } else { Mode::None };
        let mut words = [0; 16];
        words[13] = mode as u32;
        Self { words, mode, target: SourceTarget::default(), stroke: None, references: None, blocks: [[0; 2]; 2] }
    }
}

pub(super) struct RetouchSources {
    pipelines: Arc<Pipelines>,
    parameters: wgpu::Buffer,
    prepared: Option<layer_render::RetouchPreparation>,
    stroke: Option<StrokePages>,
    /// The retouching stroke whose contact continues past the latest frame.
    live: Option<StrokeId>,
    pool: Vec<Page>,
    free: Vec<usize>,
    cache: ReferenceCache,
    capture: artwork::Capture,
    missed: Option<StrokeId>,
    reported: Option<StrokeId>,
    /// A finished stroke that read reference pages still being evaluated, such
    /// as image layers whose canonical pixels are pending. It replays once
    /// they are cached instead of keeping the holes it drew.
    waiting: Option<(StrokeId, std::collections::BTreeSet<[u32; 2]>)>,
    view: Option<layer_render::ViewState>,
    pending: bool,
    heal: heal::Buffers,
    pub counts: Counts,
}

impl RetouchSources {
    fn new(r: &mut WgpuRasterizer) -> Self {
        Self {
            pipelines: r.retouch_pipelines(),
            parameters: r.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("retouch source mapping"),
                size: PARAMETER_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            prepared: None,
            stroke: None,
            live: None,
            pool: Vec::new(),
            free: Vec::new(),
            cache: ReferenceCache::default(),
            capture: artwork::Capture::default(),
            missed: None,
            reported: None,
            waiting: None,
            view: None,
            pending: false,
            heal: heal::Buffers::default(),
            counts: Counts::default(),
        }
    }

    /// The pipelines retouching strokes draw with, from pen-down to pen-up.
    pub fn pipelines(&self) -> (Vec<Deferred<wgpu::RenderPipeline>>, Vec<Deferred<wgpu::ComputePipeline>>) {
        self.pipelines.required(self.prepared.as_ref().map_or(BrushExecution::Clone,|p|p.execution))
    }

    pub fn compiled(&self) -> bool {
        let (render, compute) = self.pipelines();
        render.iter().all(Deferred::ready) && compute.iter().all(Deferred::ready)
    }

    pub fn prepared(&self) -> bool {
        self.prepared.is_some()
    }

    pub fn pending(&self) -> bool {
        self.pending || self.missed.is_some()
    }

    fn reading(&self) -> bool {
        self.live.is_some() || self.waiting.is_some() || self.pending() || self.heal_pending()
    }

    pub fn refused_room(&self, r: &WgpuRasterizer) -> Option<crate::frame_demand::Outstanding> {
        self.cache.wait.refusing().then(|| self.cache.wait.demand(r)).flatten()
    }

    pub fn uncharged_bytes(&self) -> u64 {
        self.capture.storage_bytes() + self.heal.storage_bytes() + PARAMETER_BYTES
    }

    fn pool_page(&mut self, r: &WgpuRasterizer) -> Option<usize> {
        self.free.pop().or_else(|| {
            let held = Page::admit(r, residency::Class::Authored).ok()?;
            self.pool.push(Page::new(r, held, "retouch stroke-start page"));
            Some(self.pool.len() - 1)
        })
    }

    fn release_stroke(&mut self) {
        if let Some(stroke) = self.stroke.take() {
            self.free.extend(stroke.pages.into_values().flatten().map(|(slot,_)|slot));
        }
    }

    /// Track which retouching stroke is in contact: one whose batches arrived
    /// without its end. A rebuild without it ends it, as a cancel does; any
    /// other frame without batches changes nothing.
    fn note_batches(&mut self, batches: &[DabBatch], reset: bool) {
        let Some(batch) = batches
            .iter()
            .find(|b| b.style.retouch.is_some() && !matches!(b.kind, DabBatchKind::RasterOperation(_)))
        else {
            if reset {
                self.live = None;
            }
            return;
        };
        let ended = batches.iter().any(|b| b.stroke_id == batch.stroke_id && b.stroke_end);
        self.live = (!ended).then_some(batch.stroke_id);
    }

    fn miss(&mut self) {
        self.counts.misses += 1;
        if let Some(stroke) = self.live
            && self.reported != Some(stroke)
        {
            self.missed = Some(stroke);
        }
    }

    pub fn take_miss(&mut self) -> Option<StrokeId> {
        let stroke = self.missed.take()?;
        self.reported = Some(stroke);
        Some(stroke)
    }

    pub(super) fn retire_stroke(&mut self) -> Vec<Page> {
        if self.live.is_none() && !self.heal_pending() {
            self.release_stroke();
            if self.pool.len() > POOL_PAGES && self.free.len() == self.pool.len() {
                self.free = (0..POOL_PAGES).collect();
                return self.pool.drain(POOL_PAGES..).collect();
            }
        }
        Vec::new()
    }

    /// Keep target page `coordinate` as the stroke found it, before this
    /// frame's persistent batches write it.
    fn keep_page(
        &mut self,
        r: &WgpuRasterizer,
        layer: SourceTarget,
        coordinate: [u32; 2],
        encoder: &mut crate::submission::CommandEncoder,
    ) {
        if self.stroke.as_ref().is_none_or(|s| s.pages.contains_key(&coordinate)) {
            return;
        }
        let page = r
            .paint_layers
            .iter()
            .find(|l| l.id == layer)
            .and_then(|l| l.pages.at(coordinate));
        let original = r.native_color_tile(layer, coordinate).is_ok_and(|tile| tile.is_some())
            || r.tiled_sources.get(&layer).is_some_and(|base| source_access::paint_base_contains(base, coordinate));
        let copy=if page.is_some_and(|page|!page.primary_needs_clear || original) {
            let expected=self.stroke.as_ref().unwrap().versions.tile(layer_core::raster::RasterPlane::Color,coordinate);
            let Some(input)=r.read_layer_color(layer,coordinate,&expected,Some(&encoder.submission())) else {self.miss();return;};
            let Some(slot)=self.pool_page(r) else {self.miss();return;};
            let Ok((texture,_,encoding))=self.pool[slot].destination(input.version().clone(),input.complete(),&encoder.submission()) else {self.miss();return;};
            let source=&input.value().texture;
            encoder.copy_texture_to_texture(source.as_image_copy(),texture.as_image_copy(),source.size());
            encoding.publish(&encoder.submission());self.counts.copies+=1;Some((slot,input.version().clone()))
        }else {None};
        self.stroke.as_mut().unwrap().pages.insert(coordinate, copy);
    }

    /// Capture reference page `coordinate` into the cache. Without `wait`, a
    /// capture that would upload or wait is skipped.
    fn capture_reference(
        &mut self,
        r: &mut WgpuRasterizer,
        coordinate: [u32; 2],
        wait: bool,
        encoder: &mut crate::submission::CommandEncoder,
    ) -> Result<Option<usize>, GpuRasterError> {
        let frame = self.cache.frame.clone().ok_or(GpuRasterError::InvalidExtent)?;
        let extent = r.document_extent;
        let region = page_rect(coordinate).intersect(PixelRect::full(extent));
        if region.is_empty() {
            return Ok(None);
        }
        let (render, compute) = self.pipelines();
        if !(r.compilation.require(&render, startup::BRUSH) & r.compilation.require(&compute, startup::BRUSH)) {
            self.pending = true;
            return Ok(None);
        }
        if let Some(layer) = lone_layer(&frame) {
            return match self.copy_lone_layer(r, layer, coordinate, wait, encoder) {
                Err(error) if error.is_preparation_pending()=>{self.pending=true;Ok(None)},
                result => result,
            };
        }
        if !self.cache.analysis_ready(r)? { return Ok(None); }
        let key=self.cache.key.as_ref().ok_or(GpuRasterError::Invariant("prepared capture reference state is inconsistent"))?;
        if !key.current(r,frame.scene.view())? {return Err(GpuRasterError::NotReady);}
        let packet = frame.packet(extent);
        let blocking = self.capture.would_block(r, packet, region);
        if blocking && !wait {
            return Ok(None);
        }
        let Some(slot) = self.cache.claim(r, coordinate)? else { return Ok(None); };
        let (texture,_,encoding)=self.cache.slots[slot].page.destination(self.cache.pages[&coordinate].1.clone(),true,&encoder.submission())?;
        let previous = self.cache.analyses.as_ref().and_then(|result| result.as_ref().ok())
            .map(|candidate| std::mem::replace(&mut r.effect_analyses, candidate.entries.clone()));
        let result = self.capture.region_into(r, packet, region, &texture, encoder);
        if let Some(previous) = previous { r.effect_analyses = previous; }
        let mut complete = true;
        match result {
            Ok(captured) => captured.take(&mut complete),
            Err(error) => {
                self.cache.release(slot);
                return if error.is_preparation_pending() {self.pending=true;Ok(None)}else {Err(error)};
            }
        }
        if !complete {self.cache.release(slot);return Ok(None);}
        encoding.publish(&encoder.submission());
        self.counts.captures += 1;
        self.counts.blocking += u64::from(blocking);
        Ok(Some(slot))
    }

    fn copy_lone_layer(
        &mut self,
        r: &mut WgpuRasterizer,
        layer: SourceTarget,
        coordinate: [u32; 2],
        wait: bool,
        encoder: &mut crate::submission::CommandEncoder,
    ) -> Result<Option<usize>, GpuRasterError> {
        let frame=self.cache.frame.clone().ok_or(GpuRasterError::Invariant("prepared copy lone layer state is inconsistent"))?;
        let expected=self.cache.key.as_ref().and_then(|key|key.versions.get(&layer)).ok_or(GpuRasterError::Invariant("prepared copy lone layer state is inconsistent"))?.tile(layer_core::raster::RasterPlane::Color,coordinate);
        if !r.current_raster_version(layer,layer_core::raster::RasterPlane::Color,coordinate)
            .is_ok_and(|current|current.matches(&expected)==Some(true)) {
            let packet=frame.packet(r.document_extent);let region=page_rect(coordinate).intersect(PixelRect::full(r.document_extent));
            if !wait && self.capture.would_block(r,packet,region) {return Ok(None);}
            let Some(slot)=self.cache.claim(r,coordinate)? else {return Ok(None);};
            let (texture,_,encoding)=self.cache.slots[slot].page.destination(self.cache.pages[&coordinate].1.clone(),true,&encoder.submission())?;
            let mut complete=true;
            match self.capture.region_into(r,packet,region,&texture,encoder) {
                Ok(captured)=>captured.take(&mut complete),
                Err(error)=>{self.cache.release(slot);return Err(error);},
            }
            if !complete {self.cache.release(slot);return Ok(None);}
            encoding.publish(&encoder.submission());self.counts.captures+=1;return Ok(Some(slot));
        }
        let versions=&self.cache.key.as_ref().unwrap().versions[&layer];
        let view=match r.raw_page(layer,coordinate,Some(versions),encoder) {
            Err(error) if error.is_preparation_pending() && !wait=>return Ok(None),
            result=>result?,
        };
        let mut complete=true;
        let view=view.map(|view|view.take(&mut complete));
        let Some(slot) = self.cache.claim(r, coordinate)? else { return Ok(None); };
        let (_,destination,encoding)=self.cache.slots[slot].page.destination(self.cache.pages[&coordinate].1.clone(),complete,&encoder.submission())?;
        match view {
            Some(view) => {
                let mut sources = [&r.empty_view; 8];
                sources[0] = &view;
                self.draw(r, &self.pipelines.copy, &destination, [PAGE_SIZE; 2], sources, encoder)
            }
            None => drop(encoder.color_pass("retouch transparent reference", &destination, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT))),
        }
        encoding.publish(&encoder.submission());
        self.counts.captures += 1;
        Ok(Some(slot))
    }

    #[allow(clippy::too_many_arguments)]
    fn draw(
        &self,
        r: &WgpuRasterizer,
        pipeline: &wgpu::RenderPipeline,
        destination: &wgpu::TextureView,
        size: [u32; 2],
        sources: [&wgpu::TextureView; 8],
        encoder: &mut crate::submission::CommandEncoder,
    ) {
        let binding = bindings::group(
            &r.device,
            "retouch sources",
            &self.pipelines.layout,
            sources
                .into_iter()
                .map(wgpu::BindingResource::TextureView)
                .chain([self.parameters.as_entire_binding()]),
        );
        let mut pass = encoder.color_pass("retouch sources", destination, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT));
        pass.set_scissor_rect(0, 0, size[0], size[1]);
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &binding, &[]);
        pass.draw(0..3, 0..1);
    }

    /// The target page as `stroke` found it: its stroke-start copy, or the
    /// live page when the stroke hasn't written it.
    fn target_page(
        &mut self,
        r: &mut WgpuRasterizer,
        target: SourceTarget,
        stroke: Option<StrokeId>,
        coordinate: [u32; 2],
        encoder: &mut crate::submission::CommandEncoder,
    ) -> Result<Option<source_access::Sampled<wgpu::TextureView>>, GpuRasterError> {
        if let Some(pages) = self.stroke.as_ref().filter(|s| s.target == target && stroke.is_none_or(|id| id == s.id))
            && let Some(copy) = pages.pages.get(&coordinate)
        {
            return copy.as_ref().map(|(slot,expected)|self.pool[*slot].read(expected,Some(&encoder.submission())).map(|read|source_access::Sampled::read(&read))).transpose();
        }
        let expected=self.stroke.as_ref().filter(|pages|pages.target==target && stroke.is_none_or(|id|id==pages.id)).map(|pages|&pages.versions);
        match r.raw_page(target,coordinate,expected,encoder) {
            Err(error) if error.is_preparation_pending() && self.live.is_some()=>{self.miss();Ok(None)},
            result=>result,
        }
    }

    fn reference_page(
        &mut self,
        r: &mut WgpuRasterizer,
        coordinate: [u32; 2],
        stroke: Option<StrokeId>,
        encoder: &mut crate::submission::CommandEncoder,
    ) -> Result<Option<source_access::Sampled<wgpu::TextureView>>, GpuRasterError> {
        if page_rect(coordinate).intersect(PixelRect::full(r.document_extent)).is_empty() {
            return Ok(None);
        }
        let slot = match self.cache.get(coordinate) {
            Some(slot) => slot,
            None => {
                if let Some((layer,versions))=self.lone_reference(r,coordinate)? {
                    return match r.raw_page(layer,coordinate,Some(versions),encoder) {
                        Err(error) if error.is_preparation_pending() && self.live.is_some()=>{self.miss();Ok(None)},
                        result=>result,
                    };
                }
                let Some(slot) = self.capture_reference(r, coordinate, self.live.is_none(), encoder)? else {
                    self.miss();
                    if self.live.is_none() && let Some(stroke) = stroke {
                        if self.waiting.as_ref().is_none_or(|(waiting, _)| *waiting != stroke) { self.waiting = Some((stroke, Default::default())); }
                        self.waiting.as_mut().unwrap().1.insert(coordinate);
                    }
                    return Ok(None);
                };
                slot
            }
        };
        let view = source_access::Sampled::read(&self.cache.slots[slot].page.read(&self.cache.pages[&coordinate].1,Some(&encoder.submission()))?);
        self.cache.slots[slot].bound = true;
        Ok(Some(view))
    }

    fn lone_reference(&self,r:&WgpuRasterizer,coordinate:[u32;2])->Result<Option<(SourceTarget,&raster::contents::Versions)>,GpuRasterError> {
        let Some(layer)=self.cache.frame.as_deref().and_then(lone_layer) else {return Ok(None);};
        let versions=&self.cache.key.as_ref().ok_or(GpuRasterError::Invariant("prepared reference page state is inconsistent"))?.versions[&layer];
        let expected=versions.tile(RasterPlane::Color,coordinate);
        Ok(r.current_raster_version(layer,RasterPlane::Color,coordinate).is_ok_and(|current|current.matches(&expected)==Some(true)).then_some((layer,versions)))
    }

    /// Map `gather`'s destination pixels to the target as the latest
    /// retouching stroke found it, over the reference composite below it.
    pub fn mapping(&self, r: &WgpuRasterizer, gather: &Gather) -> Result<Mapping, GpuRasterError> {
        let (target, retouch, stroke) = match (&gather.stroke, &self.stroke, &self.prepared) {
            (Some((stroke, target, retouch)), ..) => (*target, retouch, Some(*stroke)),
            (None, Some(stroke), _) => (stroke.target, &stroke.retouch, None),
            (None, None, Some(prepared)) => (prepared.target, &prepared.retouch, None),
            (None, None, None) => return Err(GpuRasterError::MissingPaintLayer(SourceTarget::default())),
        };
        let frame = if retouch.source == layer_core::RetouchSource::References && !retouch.references.is_empty() {
            self.cache.frame.as_ref()
        } else { self.stroke.as_ref().filter(|s|s.target==target && stroke.is_none_or(|id|id==s.id)).map(|s|&s.frame).or(r.artwork_frame.as_ref()) }.ok_or(GpuRasterError::InvalidExtent)?;
        let layer_core::Point { x: tx, y: ty } = layer_core::offsets::point(frame.scene.view().target_offset(target));
        let region = gather.region;
        if region.is_empty() || region.width().max(region.height()) > PAGE_SIZE {
            return Err(GpuRasterError::InvalidTransform("Retouch sources need a bounded region"));
        }
        let references = (retouch.source == layer_core::RetouchSource::References && !retouch.references.is_empty())
            .then(|| retouch.references.clone());
        let blocks=[[0.;2],[tx,ty]].map(|shift|sample_block(region,gather.scale,gather.offset,shift));
        let whole = |values: [f32; 2]| values.iter().all(|v| v.fract() == 0.);
        let exact = gather.scale.iter().all(|s| s.abs() == 1.)
            && whole(gather.offset)
            && (references.is_none() || whole([gather.offset[0] + tx, gather.offset[1] + ty]));
        let opacity = frame.scene.view().source_owner(target).and_then(|h| frame.scene.view().occurrence(h)).map_or(1., |o| o.opacity);
        let page = i64::from(PAGE_SIZE);
        let mode = if references.is_some() { Mode::References } else { Mode::Target };
        let mut words = [0u32; 16];
        for (word, value) in words.iter_mut().zip([gather.scale[0], gather.scale[1], gather.offset[0], gather.offset[1], tx, ty]) {
            *word = value.to_bits();
        }
        for (word, value) in words[6..12].iter_mut().zip([
            i64::from(r.document_extent[0]),
            i64::from(r.document_extent[1]),
            blocks[0][0] * page,
            blocks[0][1] * page,
            blocks[1][0] * page,
            blocks[1][1] * page,
        ]) {
            *word = (value as i32) as u32;
        }
        words[12] = opacity.to_bits();
        words[13] = mode as u32;
        words[14] = u32::from(exact);
        words[15] = u32::from(frame.blend_space == layer_core::BlendSpace::Perceptual);
        Ok(Mapping { words, mode, target, stroke, references, blocks })
    }

    /// The target and reference pages `mapping` reads, 2x2 each, and whether
    /// every page it needed was ready.
    pub fn pages(
        &mut self,
        r: &mut WgpuRasterizer,
        mapping: &Mapping,
        encoder: &mut crate::submission::CommandEncoder,
    ) -> Result<([Option<wgpu::TextureView>; 8], bool), GpuRasterError> {
        let mut views: [Option<wgpu::TextureView>; 8] = Default::default();
        if !matches!(mapping.mode, Mode::Target | Mode::References) {
            return Ok((views, true));
        }
        let misses = self.counts.misses;
        let mut complete = true;
        let [targets, references] = mapping.blocks.map(block_pages);
        for i in 0..4 {
            if let Some(coordinate) = targets[i] {
                views[i] = self.target_page(r, mapping.target, mapping.stroke, coordinate, encoder)?.map(|view| view.take(&mut complete));
            }
            if mapping.references.is_some()
                && let Some(coordinate) = references[i]
            {
                views[4 + i] = self.reference_page(r, coordinate, mapping.stroke, encoder)?.map(|view| view.take(&mut complete));
            }
        }
        Ok((views, complete && self.counts.misses == misses))
    }

    /// Draw the source of `gather` into `destination`. Returns whether every
    /// page it needed was ready.
    fn encode_gather(
        &mut self,
        r: &mut WgpuRasterizer,
        destination: &wgpu::TextureView,
        gather: Gather,
        encoder: &mut crate::submission::CommandEncoder,
    ) -> Result<bool, GpuRasterError> {
        let mapping = self.mapping(r, &gather)?;
        let (views, complete) = self.pages(r, &mapping, encoder)?;
        let region = gather.region;
        let origin = [region.min_x() as f32, region.min_y() as f32].map(f32::to_bits);
        let bytes: Vec<u8> =
            origin.into_iter().chain([0, 0]).chain(mapping.words).flat_map(u32::to_le_bytes).collect();
        r.uploads.write(encoder, &self.parameters, &bytes)?;
        let views = views.map(|view| view.unwrap_or_else(|| r.empty_view.clone()));
        self.draw(r, &self.pipelines.gather, destination, [region.width(), region.height()], views.each_ref(), encoder);
        Ok(complete)
    }

    fn prefetch(
        &mut self,
        r: &mut WgpuRasterizer,
        frame: &artwork::Frame,
        quiet: bool,
        encoder: &mut crate::submission::CommandEncoder,
    ) -> Result<(),GpuRasterError> {
        self.pending = false;
        let Some((members, points)) = self.prepared.as_ref().filter(|p| {
            p.retouch.source == layer_core::RetouchSource::References && !p.retouch.references.is_empty()
        }).map(|p| (p.retouch.references.clone(), p.points.clone())) else {
            return Ok(());
        };
        if self.live.is_some() {
            return Ok(());
        }
        self.cache.validate(r,frame,&members,r.document_extent)?;
        let ring = rings(&points, r.document_extent);
        if self.waiting.is_some() || ring.iter().any(|c| !self.cache.pages.contains_key(c)) {
            self.cache.read(r,frame,&members,r.document_extent)?;
        }
        if !self.cache.analysis_ready(r)? { self.pending = true; return Ok(()); }
        if self.cache.wait.eligible(r).is_none() { return Ok(()); }
        if let Some((stroke, pages)) = self.waiting.take() {
            let mut missing = std::collections::BTreeSet::new();
            for coordinate in pages {
                if self.cache.pages.contains_key(&coordinate)
                    || (missing.is_empty() && self.capture_reference(r, coordinate, true, encoder)?.is_some()) { continue; }
                missing.insert(coordinate);
            }
            if !missing.is_empty() {
                self.waiting = Some((stroke, missing));
                self.pending = !self.cache.wait.refusing();
                return Ok(());
            }
            self.missed = Some(stroke);
            self.reported = None;
        }
        let wanted: Vec<_> = ring
            .into_iter()
            .filter(|c| !self.cache.pages.contains_key(c))
            .collect();
        for &coordinate in wanted.iter().take(if quiet { PREFETCH_PAGES } else { 0 }) {
            if self.capture_reference(r, coordinate, true, encoder)?.is_none() { break; }
        }
        self.pending = !self.cache.wait.refusing() && wanted
            .iter()
            .any(|c| !self.cache.pages.contains_key(c));
        if !self.pending {
            self.capture = artwork::Capture::default();
        }
        Ok(())
    }
}

fn sample_block(region:PixelRect,scale:[f32;2],offset:[f32;2],shift:[f32;2])->[i64;2] {
    let ends=[[region.min_x(),region.max_x()],[region.min_y(),region.max_y()]];
    std::array::from_fn(|axis| {
        let [lo,hi]=ends[axis].map(|v|v as f32);
        let texels=[lo+0.5,hi-0.5].map(|p|scale[axis]*p+offset[axis]+shift[axis]-0.5);
        (texels[0].min(texels[1]).floor() as i64).div_euclid(i64::from(PAGE_SIZE))
    })
}

/// The 2x2 pages of the block whose first page is `block`, where they exist.
fn block_pages(block: [i64; 2]) -> [Option<[u32; 2]>; 4] {
    [[0, 0], [1, 0], [0, 1], [1, 1]].map(|[dx, dy]| {
        let [x, y] = [block[0] + dx, block[1] + dy];
        (x >= 0 && y >= 0 && x < i64::from(u32::MAX / PAGE_SIZE) && y < i64::from(u32::MAX / PAGE_SIZE))
            .then_some([x as u32, y as u32])
    })
}

impl WgpuRasterizer {
    pub(crate) fn retouch_analyses_ready(&mut self, packet: FramePacket<'_>) -> bool {
        let Some(batch) = packet.dab_batches.iter().find(|batch| batch.style.retouch.as_ref().is_some_and(|retouch|
            retouch.source == layer_core::RetouchSource::References && !retouch.references.is_empty())) else { return true; };
        let references = &batch.style.retouch.as_ref().unwrap().references;
        let mut sources = self.retouch_sources();
        let same_stroke = sources.stroke.as_ref().is_some_and(|stroke| stroke.id == batch.stroke_id);
        if !same_stroke || !sources.cache.leased() {
            let frame = artwork::Frame::new(packet);
            if sources.cache.frame.as_ref().is_some_and(|old| {
                old.scene.view().order().iter().any(|&h| {
                    references.contains(&h)
                        && old.scene.view().effect(h).is_some()
                        && frame.scene.view().effect(h).is_some()
                        && effects::effective_phase(old.scene.view(), h, old.time).to_bits()
                            != effects::effective_phase(frame.scene.view(), h, frame.time).to_bits()
                })
            }) {
                sources.cache.key = None;
            }
            let extent = packet.document_extent;
            if sources.cache.validate(self,&frame,references,extent).and_then(|()| sources.cache.read(self,&frame,references,extent)).is_err() {
                self.retouch=Some(sources);return false;
            }
        }
        let ready = sources.cache.analysis_ready(self).unwrap_or(true);
        self.retouch = Some(sources);
        ready
    }
    pub(crate) fn retouch_references_ready(&mut self, packet: FramePacket<'_>) -> bool {
        let finished=|batch:&&DabBatch|batch.style.execution.retouches() && packet.dab_batches.iter().any(|b|b.stroke_id==batch.stroke_id && b.stroke_end)
            && batch.style.retouch.as_ref().is_some_and(|retouch|retouch.source==layer_core::RetouchSource::References && !retouch.references.is_empty());
        if !packet.dab_batches.iter().any(|batch|finished(&batch)) {return true;}
        let Ok(plans)=brush_tiles::plan_packet(packet,|target|packet.scene.target_extent(target)) else {return true;};
        let mut coordinates=BTreeSet::new();
        for (batch,tiles) in packet.dab_batches.iter().zip(&plans).filter(|(batch,_)|finished(batch)) {
            for tile in tiles {
                if let Ok(mapping)=self.retouch_mapping(batch,tile.coordinate,tile.local) && mapping.references.is_some() {
                    coordinates.extend(block_pages(mapping.blocks[1]).into_iter().flatten());
                }
            }
        }
        if coordinates.is_empty() {return true;}
        let Some(sources)=self.retouch.take() else {return true;};
        let result=self.record_restore_uploads(|r,encoder| {
            r.drain_image_decodes(encoder)?;
            let mut ready=true;
            for coordinate in coordinates.into_iter().filter(|coordinate|!sources.cache.pages.contains_key(coordinate)) {
                let Some((layer,versions))=sources.lone_reference(r,coordinate)? else {continue;};
                match r.accept_raw_neighborhood(layer,coordinate,[Some([0,0])],None,Some(versions),encoder) {
                    Ok(_)=>{},Err(error) if error.is_preparation_pending()=>ready=false,Err(error)=>return Err(error),
                }
            }
            Ok(ready)
        });
        self.retouch=Some(sources);
        result.unwrap_or_else(|error|!error.is_preparation_pending())
    }
    pub(crate) fn retouch_sources(&mut self) -> Box<RetouchSources> {
        self.retouch.take().unwrap_or_else(|| Box::new(RetouchSources::new(self)))
    }

    pub(super) fn retouch_pipelines(&mut self) -> Arc<Pipelines> {
        self.recipes.retouch.get_or_init(|| Arc::new(Pipelines::new(&self.device))).clone()
    }

    pub(crate) fn release_unused_retouch(&mut self) {
        if self.retouch.as_ref().is_some_and(|r| r.prepared.is_none() && !r.heal_pending()) { self.retouch = None; }
    }

    /// Select or release retouching: prepare the stroke-start pool and warm
    /// the source pipelines before pen-down, or free every retouch page.
    pub(super) fn prepare_retouch_sources(&mut self, prepared: Option<&layer_render::RetouchPreparation>) {
        let Some(prepared) = prepared else {
            if let Some(sources) = &mut self.retouch && sources.heal_pending() { sources.prepared = None; }
            else { self.retouch = None; }
            return;
        };
        let mut retouch = self.retouch_sources();
        retouch.pending = prepared.retouch.source == layer_core::RetouchSource::References
            && !prepared.retouch.references.is_empty();
        retouch.prepared = Some(prepared.clone());
        while retouch.pool.len() < POOL_PAGES && let Ok(held) = Page::admit(self, residency::Class::Visible) {
            retouch.pool.push(Page::new(self, held, "retouch stroke-start page"));
            retouch.free.push(retouch.pool.len() - 1);
        }
        let (render, compute) = retouch.pipelines();
        if let Some(startup) = &mut self.startup { startup.require_brush(&render, &compute); }
        else { self.compilation.require(&render,startup::BRUSH);self.compilation.require(&compute,startup::BRUSH); }
        self.retouch = Some(retouch);
    }

    pub(super) fn note_retouch_batches(&mut self, batches: &[DabBatch], reset: bool) {
        if let Some(retouch) = &mut self.retouch {
            retouch.note_batches(batches, reset);
        } else if batches.iter().any(|b| b.style.retouch.is_some()) {
            let mut retouch = self.retouch_sources();
            retouch.note_batches(batches, reset);
            self.retouch = Some(retouch);
        }
    }

    /// Copy each target page a persistent retouching batch is about to write
    /// for the first time in its stroke. A stroke's first batch starts over,
    /// so a replay copies the restored pages again.
    pub(super) fn keep_stroke_start_pages(
        &mut self,
        packet:FramePacket<'_>,
        tiles:&[Vec<BrushTile>],
        encoder:&mut crate::submission::CommandEncoder,
    )->Result<(),GpuRasterError> {
        let batches=packet.dab_batches;
        let mut retouching = batches
            .iter()
            .zip(tiles)
            .filter(|(b, _)| b.kind == DabBatchKind::Persistent && b.style.retouch.is_some())
            .peekable();
        let Some(first)=retouching.peek().map(|(batch,_)|*batch).or_else(||batches.iter().find(|batch|batch.style.retouch.is_some())) else {return Ok(());};
        let mut retouch = self.retouch_sources();
        if first.kind==DabBatchKind::Persistent && first.stroke_start
            || retouch.stroke.as_ref().is_none_or(|s| s.id != first.stroke_id || s.target != first.target)
        {
            let capture=(|| {
                let mut frame=artwork::Frame::new(FramePacket {dabs:&[],dab_batches:&[],..packet});
                let owner=packet.scene.source_owner(first.target).ok_or(GpuRasterError::MissingPaintLayer(first.target))?;
                frame.scope=SceneScope::Members(vec![owner].into());
                let input=scene::Input::capture(self,frame.packet(packet.document_extent))?;
                let versions=self.raster_versions(packet.scene,first.target)?;
                Ok::<_,GpuRasterError>((Arc::new(frame),input,versions))
            })();
            let (frame,input,versions)=match capture {Ok(capture)=>capture,Err(error)=>{self.retouch=Some(retouch);return Err(error);}};
            retouch.release_stroke();
            retouch.stroke = Some(StrokePages {
                frame,input,versions,
                id: first.stroke_id,
                target: first.target,
                retouch: first.style.retouch.clone().unwrap(),
                pages: BTreeMap::new(),
                damage: BTreeMap::new(),
            });
        }
        for (batch, tiles) in retouching {
            if batch.style.is_stamp() {
                let start = batch.first_dab as usize;
                let end = start.saturating_add(batch.dab_count as usize).min(packet.dabs.len());
                let extent = packet.scene.target_extent(batch.target);
                let batch_rect = crate::batch_pixel_rect(batch, extent);
                for coordinate in layer_render::stamp_touched_pages(&batch.style, &packet.dabs[start..end], extent, 0) {
                    retouch.keep_page(self, batch.target, coordinate, encoder);
                    let dabs = batch_rect.intersect(page_rect(coordinate));
                    let damage = retouch.stroke.as_mut().unwrap().damage.entry(coordinate).or_default();
                    *damage = damage.union(dabs);
                }
                continue;
            }
            for tile in tiles {
                retouch.keep_page(self, batch.target, tile.coordinate, encoder);
                let [x, y] = tile.coordinate.map(|v| v * PAGE_SIZE);
                let local = tile.local;
                let dabs = PixelRect::new(x + local.min_x(), y + local.min_y(), x + local.max_x(), y + local.max_y());
                let damage = retouch.stroke.as_mut().unwrap().damage.entry(tile.coordinate).or_default();
                *damage = damage.union(dabs);
            }
        }
        self.retouch = Some(retouch);
        Ok(())
    }

    pub(crate) fn retouch_preview_input(&self,target:SourceTarget,stroke:StrokeId)->Result<Option<scene::Input>,GpuRasterError> {
        let Some(sources)=&self.retouch else {return Ok(None);};
        let Some(contact)=sources.stroke.as_ref().filter(|contact|contact.target==target && contact.id==stroke) else {return Ok(None);};
        let mut input=contact.input.clone();
        if contact.retouch.source==layer_core::RetouchSource::References && !contact.retouch.references.is_empty() {
            let reference=sources.cache.key.as_ref().filter(|key|*key.members==*contact.retouch.references).ok_or(GpuRasterError::NotReady)?;
            input=scene::Input {source:reference.input.source.clone(),version:layer_core::raster::ContentVersion::derive(0x7265746f756368,
                &[input.version,reference.input.version.clone()])};
        }
        Ok(Some(input))
    }

    pub(super) fn required_retouch_sources(&self,packet:FramePacket<'_>,plans:&[Vec<BrushTile>],required:&mut BTreeMap<SourceTarget,BTreeSet<[u32;2]>>) {
        for (batch,tiles) in packet.dab_batches.iter().zip(plans) {
            let Some(retouch)=batch.style.retouch.as_ref().filter(|_|batch.style.execution.retouches()) else {continue;};
            let scale=retouch.flip.map(|flip|if flip {-1.}else {1.});
            for tile in tiles {
                let [x,y]=tile.coordinate.map(|v|v*PAGE_SIZE);let local=tile.local;
                let region=PixelRect::new(x+local.min_x(),y+local.min_y(),x+local.max_x(),y+local.max_y());
                required.entry(batch.target).or_default().extend(block_pages(sample_block(region,scale,retouch.offset,[0.;2])).into_iter().flatten());
            }
        }
    }

    pub(super) fn prefetch_retouch(
        &mut self,
        frame: &artwork::Frame,
        moving: bool,
        encoder: &mut crate::submission::CommandEncoder,
    ) -> Result<(),GpuRasterError> {
        let Some(mut retouch) = self.retouch.take() else {
            return Ok(());
        };
        let quiet = !moving && retouch.view == Some(frame.view);
        retouch.view = Some(frame.view);
        let result = retouch.prefetch(self, frame, quiet, encoder);
        if result.is_err() || !retouch.reading() { retouch.cache.lease = None; }
        self.retouch = Some(retouch);
        result
    }

    /// Map what the retouching batch copies onto the `local` part of page
    /// `coordinate`. Spot Healing lays a translucent tint until pen-up finds
    /// its source; a batch without a source copies nothing.
    pub(super) fn retouch_mapping(
        &mut self,
        batch: &DabBatch,
        coordinate: [u32; 2],
        local: PixelRect,
    ) -> Result<Mapping, GpuRasterError> {
        let [x, y] = coordinate.map(|v| v * PAGE_SIZE);
        let region = PixelRect::new(x + local.min_x(), y + local.min_y(), x + local.max_x(), y + local.max_y());
        match &batch.style.retouch {
            _ if batch.style.execution == BrushExecution::SpotHeal => Ok(Mapping::fixed(true)),
            Some(retouch) if !region.is_empty() => {
                let gather = Gather {
                    region,
                    scale: retouch.flip.map(|f| if f { -1. } else { 1. }),
                    offset: retouch.offset,
                    stroke: Some((batch.stroke_id, batch.target, retouch.clone())),
                };
                let retouch = self.retouch_sources();
                let mapping = retouch.mapping(self, &gather);
                self.retouch = Some(retouch);
                mapping
            }
            _ => Ok(Mapping::fixed(false)),
        }
    }

    pub(super) fn retouch_room(&self, mapping: &Mapping) -> bool {
        self.retouch.as_ref().is_none_or(|retouch| retouch.cache.room(mapping))
    }

    pub(super) fn retouch_drawn(&mut self) {
        if let Some(retouch) = &mut self.retouch { retouch.cache.drawn(); }
    }

    /// The pages `mapping` reads, empty where there are none.
    pub(super) fn retouch_pages(
        &mut self,
        mapping: &Mapping,
        encoder: &mut crate::submission::CommandEncoder,
    ) -> Result<([wgpu::TextureView; 8], bool), GpuRasterError> {
        let mut retouch = self.retouch_sources();
        let pages = retouch.pages(self, mapping, encoder);
        self.retouch = Some(retouch);
        let (pages, complete) = pages?;
        Ok((pages.map(|view| view.unwrap_or_else(|| self.empty_view.clone())), complete))
    }

    /// Draw what the latest retouching stroke samples into `destination`, a
    /// 256px working-format target on this device: for each pixel `p` of the
    /// `size` region at `origin` in the stroke's layer, the source at
    /// `scale * p + offset`. The target is read as the stroke found it, over
    /// the references below it. Returns whether every page was ready; during
    /// a contact a page that is not stays transparent.
    #[cfg(test)]
    pub(crate) fn draw_retouch_source(
        &mut self,
        destination: &wgpu::TextureView,
        origin: [u32; 2],
        size: [u32; 2],
        scale: [f32; 2],
        offset: [f32; 2],
    ) -> Result<bool, GpuRasterError> {
        let region = PixelRect::new(origin[0], origin[1], origin[0].saturating_add(size[0]), origin[1].saturating_add(size[1]));
        let mut encoder = crate::submission::CommandEncoder::new(
            &self.device,
            &wgpu::CommandEncoderDescriptor { label: Some("retouch source") },
        );
        let mut retouch = self.retouch_sources();
        let complete = if retouch.compiled() { retouch.encode_gather(self, destination, Gather { region, scale, offset, stroke: None }, &mut encoder) } else { Err(GpuRasterError::NotReady) };
        retouch.cache.drawn();
        self.retouch = Some(retouch);
        let complete = complete?;
        self.uploads.finish(&encoder);
        self.last_submission = encoder.submit(&self.queue);
        Ok(complete)
    }
}

#[cfg(test)]
#[path = "retouch_sources_tests.rs"]
mod tests;
