//! Single-flight region queries. Keep the GPU result for rendering and capture
//! one packed history copy asynchronously, with no CPU flood/raster algorithm.
//! Refinements run across frames, one bounded chunk per poll.
use super::*;
use flood::{Flood, Region};
use layer_render::{RegionRequest, RegionResult, RegionTask, RegionOutput};
use selection_refine::{Downsample, Job, ModifyPlan, SelectionRefiner, Stage};
use std::sync::{Arc, Mutex, Weak};
#[path = "region_cache.rs"]
mod cache;
#[path = "region_areas.rs"]
mod areas;
#[path = "region_strips.rs"]
mod strips;
#[path = "refine_edge/mod.rs"]
mod refine_edge;

pub(crate) fn same_region_source(
    r: &WgpuRasterizer,
    old: &layer_render::RegionSource,
    new: &layer_render::RegionSource,
) -> bool {
    cache::same_source(r, old, new)
}

const CLASSIFIED_TILES:usize=4;
const MAX_PIECES:u32=256;
const GROW_WITHIN:std::time::Duration=std::time::Duration::from_millis(8);
const SHRINK_PAST:std::time::Duration=std::time::Duration::from_millis(16);
const RAISE_LIMIT_WITHIN:std::time::Duration=std::time::Duration::from_millis(4);
const LEAST_LIMIT_NANOSECONDS:f64=16e6;
const GRANT_TAP_NANOSECONDS:f64=0.5;
struct Pace {in_flight:u32,completed:Option<web_time::Instant>,pieces:u32,limit:f64}
impl Default for Pace {fn default()->Self {Self {in_flight:0,completed:None,pieces:1,limit:LEAST_LIMIT_NANOSECONDS}}}
impl Pace {
    fn complete(&mut self,submitted:web_time::Instant,completed:web_time::Instant,planned:f64) {
        let busy=completed.saturating_duration_since(self.completed.map_or(submitted,|previous|previous.max(submitted)));
        self.completed=Some(completed);
        if busy<=RAISE_LIMIT_WITHIN {self.limit=self.limit.max(2.*planned);}
        if busy<=GROW_WITHIN {self.pieces=(self.pieces*2).min(MAX_PIECES);}
        else if busy>SHRINK_PAST {self.pieces=(self.pieces/2).max(1);self.limit=(self.limit/2.).max(LEAST_LIMIT_NANOSECONDS);}
    }
}
struct InFlight {pace:Arc<Mutex<Pace>>,submitted:web_time::Instant,planned:f64}
impl InFlight {fn new(pace:&Arc<Mutex<Pace>>,planned:f64)->Self {pace.lock().unwrap().in_flight+=1;Self {pace:pace.clone(),submitted:web_time::Instant::now(),planned}}}
impl Drop for InFlight {fn drop(&mut self) {let mut pace=self.pace.lock().unwrap();pace.in_flight-=1;pace.complete(self.submitted,web_time::Instant::now(),self.planned);}}
enum Scope {Check(frame_demand::Delivery<[u32;1]>),Probe(frame_demand::Delivery<flood::ScopeProbe>,flood::Chunks),Known(flood::ScopeProbe),Full}
pub(super) struct RegionRequests {
    pub(super) flood: Flood,
    pub(super) raw: region_sources::RawRegions,
    cache: Option<cache::Cache>,
    sampling: region_sources::Sampling,
    cache_request: Option<RegionRequest>,
    stop_mask: Option<wgpu::Buffer>,
    scope:Option<(u64,Scope)>,
    preparation:Option<Preparation>,
    refiner: Option<selection_refine::SelectionRefiner>,
    readback: Option<wgpu::Buffer>,
    fill_seed:Option<(SourceTarget,layer_core::Point,Option<wgpu::Buffer>)>,
    pending: Option<Region>,
    waiting: Option<(RegionRequest,frame_demand::UnitWait)>,
    compiling: Option<compile::Needs>,
    awaiting: Option<frame_demand::Producer>,
    latest: Option<crate::submission::Submission>,
    footprint: u64,
    pace: Arc<Mutex<Pace>>,
    pieces: u32,
    planned: f64,
    submitted: u64,
    areas: Option<areas::AreasJob>,
    strip: Option<strips::StripJob>,
    strip_pipelines: Option<Arc<crate::analysis_compute::Pipelines>>,
    refine: Option<refine_edge::RefineJob>,
    refine_pipelines: Option<Arc<refine_edge::Pipelines>>,
    running: Option<Running>,
    /// Rasterizes a warp mesh for selections resampled through it.
    positions: Option<paint_transform::mesh::Positions>,
    rx: Option<frame_demand::Delivery<(RegionResult,u32)>>,
    modify_source: Option<ModifySource>,
    charge: crate::residency::Charge,
    lease: Option<crate::watercolor::Lease>,
}
struct Preparation {request:RegionRequest,enclosed:bool,recipes:Arc<compile::Needs>,wait:frame_demand::UnitWait}
/// The selection Select › Modify refines, prepared at document resolution,
/// and the levels of its preview pyramid built so far, each halving the last
/// over `region`.
struct ModifySource {
    selection: Weak<layer_core::Selection>,
    extent: [u32; 2],
    document: wgpu::Buffer,
    region: [u32; 4],
    levels: Vec<wgpu::Buffer>,
}
enum Then {Refine(Job),Finish(Region,[u32;2],bool)}
struct Running {
    flood: flood::Chunks,
    then: Then,
    request_id: u64,
    probe: Option<layer_render::TonalProbe>,
    placement: layer_core::Affine,
    /// Pyramid levels this job builds, for later previews.
    levels: Vec<wgpu::Buffer>,
    underfill: Option<(wgpu::Buffer,u64)>,
    next: Option<wgpu::Buffer>,
}
impl RegionRequests {
    fn refinement(request:&RegionRequest)->layer_render::RegionRefinement {
        layer_render::RegionRefinement {close_gaps:request.refinement.close_gaps || request.fill.is_some(),..request.refinement}
    }
    pub fn storage_bytes(&self) -> u64 {
        self.flood.storage_bytes()
            + self.raw.storage_bytes()
            + self.areas.as_ref().map_or(0,areas::AreasJob::storage_bytes)
            + self.strip.as_ref().map_or(0, strips::StripJob::storage_bytes)
            + self.refine.as_ref().map_or(0, refine_edge::RefineJob::storage_bytes)
            + self.cache.as_ref().map_or(0,|cache|cache.seeds.size())
            + self.cache.as_ref().and_then(|cache|cache.mask.as_ref()).filter(|mask|self.raw.mask().as_ref()!=Some(mask)).map_or(0,wgpu::Buffer::size)
            + self.stop_mask.as_ref().map_or(0,wgpu::Buffer::size)
            + self.readback.as_ref().map_or(0,wgpu::Buffer::size)
            + self.fill_seed.as_ref().and_then(|(_,_,buffer)|buffer.as_ref()).map_or(0,wgpu::Buffer::size)
            + self.pending.as_ref().map_or(0, Region::storage_bytes)
            + self.running.as_ref().map_or(0, |r| match &r.then {Then::Refine(job)=>job.storage_bytes(),Then::Finish(..)=>0})
            + self.modify_source.as_ref().map_or(0, |s| s.document.size() + s.levels.iter().map(wgpu::Buffer::size).sum::<u64>())
    }
    pub(super) fn new(r: &WgpuRasterizer) -> Box<Self> {
        let device=&r.device;
        Box::new(Self {
            flood: Flood::new(device),
            raw: region_sources::RawRegions::new(device),
            cache:None,sampling:region_sources::Sampling::Pixels,cache_request:None,stop_mask:None,scope:None,preparation:None,
            refiner: None,
            pace: Default::default(),
            pieces: 1,
            planned: 0.,
            submitted: 0,
            readback: None,fill_seed:None,
            pending: None,
            waiting: None,
            compiling: None,
            awaiting: None,
            latest: None,
            footprint: 0,
            areas: None,
            strip: None,
            strip_pipelines: None,
            refine: None,
            refine_pipelines: None,
            running: None,
            positions: None,
            rx: None,
            modify_source: None,
            charge: r.raster_tiers.paint.charge(0),
            lease: None,
        })
    }
    /// Drop the request in progress; a readback already in flight is ignored.
    pub(super) fn end_waiting_with(&mut self,loss:&GpuRasterError) {
        if let Some((_,wait))=&mut self.waiting {*wait=frame_demand::UnitWait::End(Some(loss.clone()));}
    }
    pub(super) fn cancel(&mut self) {
        self.raw.cancel();
        self.scope=None;
        self.cache_request=None;self.stop_mask=None;self.fill_seed=None;
        self.waiting = None;
        self.compiling = None;
        self.awaiting = None;
        self.areas = None;
        self.strip = None;
        self.refine = None;
        self.running = None;
        self.lease = None;
        if self.pending.take().is_some() {
            self.rx = None;
            self.readback=None;
        }
    }
    fn active(&self) -> bool {
        self.pending.is_some() || self.waiting.is_some() || self.running.is_some() || self.areas.is_some() || self.strip.is_some() || self.refine.is_some()
    }
    fn refiner(&mut self, r: &WgpuRasterizer) -> &mut selection_refine::SelectionRefiner {
        self.refiner.get_or_insert_with(|| selection_refine::SelectionRefiner::new(&r.device, &r.queue))
    }
    fn positions(&mut self, r: &WgpuRasterizer) -> &mut paint_transform::mesh::Positions {
        self.positions.get_or_insert_with(|| {
            r.transforms.as_deref().map_or_else(
                || paint_transform::mesh::Positions::new(&r.device),
                paint_transform::mesh::Positions::sharing,
            )
        })
    }
    /// A pixel selection's coverage resampled through `map` into `extent`,
    /// through a warp mesh a window of positions at a time.
    fn resample_mapped(
        &mut self,
        r: &mut WgpuRasterizer,
        encoder: &mut crate::submission::CommandEncoder,
        extent: [u32; 2],
        selection: &layer_core::Selection,
        map: &layer_core::LayerPlacement,
    ) -> Result<wgpu::Buffer, GpuRasterError> {
        use paint_transform::mesh::{MeshGeometry, WINDOW_PAGES};
        let source = r.selection_clip.mapped_source(&r.device, selection, map)?;
        let [w, h] = extent;
        let bytes = 32 + u64::from(w.div_ceil(4)) * u64::from(h) * 4 + 32;
        let limits = r.device.limits();
        let mesh = map.mesh.as_ref();
        if extent.contains(&0)
            || bytes > limits.max_storage_buffer_binding_size
            || (mesh.is_none() && h > limits.max_compute_workgroups_per_dimension)
        {
            return Err(GpuRasterError::SizeOverflow);
        }
        let output = r.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mapped selection coverage"),
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut header = [0u8; 32];
        for (dst, value) in header.as_chunks_mut::<4>().0.iter_mut().zip([0, 0, w, h, 0, 2, 0, 0]) {
            dst.copy_from_slice(&value.to_ne_bytes());
        }
        r.uploads.write(encoder, &output, &header)?;
        let Some(mesh) = mesh else {
            r.selection_clip.resample_window(&r.device, encoder, &source, &output, PixelRect::full(extent), None);
            return Ok(output);
        };
        let geometry = std::sync::Arc::new(MeshGeometry::new(mesh, map.outer, None));
        let side = WINDOW_PAGES * PAGE_SIZE;
        let positions = self.positions(r);
        positions.upload(r, encoder, &geometry)?;
        let view = positions.view(&r.device, [side; 2]);
        let drawn = pixel_rect(map.forward_bounds(mesh.bounds()), extent);
        for y in (drawn.min_y() / side..drawn.max_y().div_ceil(side)).map(|n| n * side) {
            for x in (drawn.min_x() / side..drawn.max_x().div_ceil(side)).map(|n| n * side) {
                positions.draw(r, encoder, [x / PAGE_SIZE, y / PAGE_SIZE])?;
                let rect = PixelRect::new(x, y, (x + side).min(w), (y + side).min(h));
                r.selection_clip.resample_window(&r.device, encoder, &source, &output, rect, Some((&view, w)));
            }
        }
        Ok(output)
    }
    pub(super) fn paper(r:&WgpuRasterizer,request:&RegionRequest)->Result<(wgpu::TextureView,paper::Grain,u32),GpuRasterError> {
        request.paper.as_ref().map(|binding| {
            let tile=paper::PaperTile::new(&binding.surface)?;
            let view=paper::PaperTile::id_for(binding).and_then(|id|r.papers.view(&id)).ok_or(GpuRasterError::NotReady)?;
            Ok((view.clone(),tile.grain(&layer_core::paper::PaperBinding {target_offset:[0;2],..binding.clone()}),tile.grain_radius()))
        }).unwrap_or_else(||Ok((r.empty_paper_view.clone(),paper::Grain::FLAT,1)))
    }
    fn awaited_paper(&mut self,r:&WgpuRasterizer,request:&RegionRequest)->Result<(wgpu::TextureView,paper::Grain,u32),GpuRasterError> {
        Self::paper(r,request).inspect_err(|error|if matches!(error,GpuRasterError::NotReady) {self.awaiting=Some(frame_demand::Producer::decode(r));})
    }
    fn await_lines(&mut self)->GpuRasterError {
        self.awaiting=self.flood.lines_submission().map(frame_demand::Producer::Gpu);
        GpuRasterError::NotReady
    }
    #[allow(clippy::too_many_arguments)]
    fn build_cache(&mut self,r:&mut WgpuRasterizer,request:&RegionRequest,enclosed:bool,encoder:&mut crate::submission::CommandEncoder,grant:Option<&mut crate::scene::WorkBudget>,areas:bool,admission:region_sources::Admission)->Result<(),GpuRasterError> {
        let demand=grant.is_none();
        let source=cache::source(r,request);
        let base=RegionRequest {source:source.clone(),limit:None,reference_count:None,..request.clone()};
        if self.flood.lines_discarded() || self.cache.as_ref().is_none_or(|cache|!cache.matches(r,request,&source,enclosed) || matches!(cache.sampling,region_sources::Sampling::Areas(_))!=areas) {
            self.raw.cancel();self.flood.cancel_lines();self.stop_mask=None;
            if areas {self.sampling=region_sources::Sampling::Areas(layer_core::FillAreas::TransparentOrWhite);} else if self.sampling!=region_sources::Sampling::Retained {self.sampling=if enclosed {region_sources::Sampling::Enclosed}else{region_sources::Sampling::Transparent};}
            self.cache=Some(cache::Cache::new(r,request,source.clone(),enclosed));
            self.cache.as_mut().unwrap().sampling=self.sampling;
        }
        if !self.cache.as_ref().unwrap().ready {
            if !self.flood.lines_ready(demand)? {return Err(self.await_lines());}
            if !self.cache.as_ref().unwrap().classified {
                let cache=self.cache.as_ref().unwrap();
                if !cache.dirty.is_empty() {self.sampling=cache.sampling;}
                if !self.raw.processing_with(self.sampling,|old|old.sources().len()==base.source.sources().len()
                    && old.sources().iter().zip(base.source.sources()).all(|(old,new)|cache::same_source(r,old,new))) {
                    let pages=(!cache.dirty.is_empty()).then(||cache.dirty.values().flatten().copied().collect::<std::collections::BTreeSet<_>>().into_iter().collect());
                    let [width,height]=r.document_extent;
                    let bytes=u64::from(width.div_ceil(32))*u64::from(height)*4;
                    let mut working=self.raw.mask().filter(|mask|mask.size()==bytes);
                    if !cache.dirty.is_empty() {
                        let saved=cache.mask.as_ref().unwrap();
                        if let Some(working)=&working {encoder.copy_buffer_to_buffer(saved,0,working,0,saved.size());}
                        else{working=Some(Self::copy(&r.device,encoder,saved,"region working eligibility"));}
                    }
                    self.raw.classification(working,pages);
                    if self.sampling==region_sources::Sampling::Retained && !cache.dirty.is_empty() {encoder.copy_buffer_to_buffer(&cache.seeds,0,self.raw.seeds(),0,cache.seeds.size());}
                }
                self.raw.tile_limit(Some(CLASSIFIED_TILES*if demand {self.pieces as usize}else{1}));
                let classified=self.raw.encode_sampling(r,&base,encoder,self.sampling,admission);
                self.raw.tile_limit(None);
                if matches!(classified,Err(GpuRasterError::NotReady)) && !encoder.has_work() {self.awaiting=Some(self.raw.awaiting().unwrap_or_else(||frame_demand::Producer::decode(r)));}
                classified?;
                let cache=self.cache.as_mut().unwrap();cache.classified=true;cache.source=source;cache.sampling=self.sampling;
                if cache.dirty.is_empty() {cache.seeded=Some(request.request_id);}
                let classified=self.raw.mask().unwrap();
                if let Some(saved)=&cache.mask {encoder.copy_buffer_to_buffer(&classified,0,saved,0,saved.size());}
                else{cache.mask=Some(Self::copy(&r.device,encoder,&classified,"cached reference classification"));}
            }
            if !self.flood.prepare_cache(&r.compilation,if demand {startup::BRUSH}else{startup::OTHER}) {
                self.compiling=Some(Self::recipes(self.flood.cache_pipelines()));
                return Err(GpuRasterError::NotReady);
            }
            let classified=self.raw.mask().ok_or(GpuRasterError::InvalidExtent)?;
            let (paper,grain,radius)=self.awaited_paper(r,request)?;
            let budget=grant.as_ref().map_or(flood::CHUNK_NANOSECONDS*f64::from(self.pieces),|work|flood::CHUNK_NANOSECONDS.min(work.remaining() as f64*GRANT_TAP_NANOSECONDS));
            if budget<=0. {return Err(GpuRasterError::NotReady);}
            let dirty=self.cache.as_ref().unwrap().dirty.values().flatten().copied().collect::<std::collections::BTreeSet<_>>();
            let sampling=self.cache.as_ref().unwrap().sampling;
            let prepared=!demand && sampling!=region_sources::Sampling::Retained;
            let (ready,spent)=self.flood.build_lines(&flood::Input {device:&r.device,mask:&classified,paper:&paper},encoder,r.document_extent,(grain,radius,request.paper.is_some()),(budget,demand),&dirty,(prepared,sampling==region_sources::Sampling::Transparent))?;
            if let Some(work)=grant {work.spend((spent/GRANT_TAP_NANOSECONDS) as u64);}
            if !ready {return Err(self.await_lines());}
            let cache=self.cache.as_mut().unwrap();
            if !areas {encoder.copy_buffer_to_buffer(self.raw.seeds(),0,&cache.seeds,0,cache.seeds.size());}
            cache.lastwrite=Some(encoder.submission());
            if std::mem::take(&mut cache.reclassify) {
                cache.classified=false;self.raw.cancel();self.flood.cancel_lines();
                return Err(GpuRasterError::NotReady);
            }
            cache.ready=true;cache.dirty.clear();
        }
        Ok(())
    }
    fn sample_fill_seed(&mut self,r:&mut WgpuRasterizer,encoder:&mut crate::submission::CommandEncoder,(class,allowance):region_sources::Admission)->Result<(),GpuRasterError> {
        let Some((target,position,buffer))=&mut self.fill_seed else {return Ok(());};
        let rect=scene::fill_edges::seed_rect(*position,r.target_extent(*target));
        let tile=if rect.is_empty() {None}else{r.raw_layer_tile(*target,[rect.min_x()/PAGE_SIZE,rect.min_y()/PAGE_SIZE],class,allowance,encoder)?.map(source_access::Sampled::uncertified)};
        let buffer=buffer.get_or_insert_with(||r.device.create_buffer(&wgpu::BufferDescriptor {label:Some("fill seed texel"),size:16,
            usage:wgpu::BufferUsages::COPY_SRC|wgpu::BufferUsages::COPY_DST,mapped_at_creation:false}));
        if let Some(tile)=tile {
            encoder.copy_texture_to_buffer(tile.texture.copy_at([rect.min_x()%PAGE_SIZE,rect.min_y()%PAGE_SIZE]),
                wgpu::TexelCopyBufferInfo {buffer,layout:wgpu::TexelCopyBufferLayout {offset:0,bytes_per_row:None,rows_per_image:None}},
                wgpu::Extent3d {width:1,height:1,depth_or_array_layers:1});
        }else {encoder.clear_buffer(buffer,0,None);}
        Ok(())
    }
    fn classify_target(&mut self,r:&mut WgpuRasterizer,request:&RegionRequest,encoder:&mut crate::submission::CommandEncoder,admission:region_sources::Admission)->Result<(),GpuRasterError> {
        let stop=self.raw.encode_sampling(r,request,encoder,request.fill_areas.map_or(region_sources::Sampling::Target,region_sources::Sampling::Areas),admission)?;
        self.stop_mask=Some(Self::copy(&r.device,encoder,&stop,"Stop target eligibility"));
        Ok(())
    }
    fn sample_colour_mode(&mut self,r:&mut WgpuRasterizer,request:&RegionRequest,encoder:&mut crate::submission::CommandEncoder,admission:region_sources::Admission)->Result<(),GpuRasterError> {
        self.raw.encode_sampling(r,request,encoder,region_sources::Sampling::TargetSeed,admission)?;
        let mask=self.raw.mask().ok_or(GpuRasterError::InvalidExtent)?;
        let (paper,_,_)=Self::paper(r,request)?;
        self.flood.colour_mode(&flood::Input {device:&r.device,mask:&mask,paper:&paper},encoder,request.colour_mode,Some(self.raw.seed()));
        Ok(())
    }
    fn classify_lines(&mut self,r:&mut WgpuRasterizer,request:&RegionRequest,encoder:&mut crate::submission::CommandEncoder,admission:region_sources::Admission)->Result<wgpu::Buffer,GpuRasterError> {
        let target=if let layer_render::RegionColourMode::Target(target)=request.colour_mode {
            let source=match request.source.sources().first() {
                Some(layer_render::RegionSource::Scene {snapshot,..})=>layer_render::RegionSource::Scene {snapshot:snapshot.clone(),scope:SceneScope::Raw(target)},
                _=>layer_render::RegionSource::Source(target),
            };
            Some(RegionRequest {source,reference_count:None,limit:None,..request.clone()})
        }else{None};
        let target_sampled=target.as_ref().is_some_and(|target|self.raw.processing(&target.source,region_sources::Sampling::TargetSeed));
        if target_sampled {self.sample_colour_mode(r,target.as_ref().unwrap(),encoder,admission)?;}

        if let Some(count)=request.reference_count && count<request.source.sources().len()
            && self.raw.processing(&request.source.sources()[count],request.fill_areas.map_or(region_sources::Sampling::Target,region_sources::Sampling::Areas)) {
            let target=RegionRequest {source:request.source.sources()[count].clone(),reference_count:None,limit:None,..request.clone()};
            self.classify_target(r,&target,encoder,admission)?;
        }
        self.build_cache(r,request,request.enclosure.is_some(),encoder,None,false,admission)?;
        if !self.flood.prepare(&r.compilation,Self::refinement(request),request.enclosure.is_some(),request.contiguous,startup::BRUSH) {
            self.compiling=Some(Self::recipes(self.flood.request_pipelines(Self::refinement(request),request.enclosure.is_some(),request.contiguous,false)));
            return Err(GpuRasterError::NotReady);
        }
        let source=cache::source(r,request);
        let base=RegionRequest {source,limit:None,reference_count:None,..request.clone()};
        if self.scope.as_ref().is_some_and(|(id,scope)|*id==request.request_id && !matches!(scope,Scope::Check(_))) {
            let classified=self.raw.mask().ok_or(GpuRasterError::InvalidExtent)?;
            self.scope_lines(r,request,encoder,&classified)?;
            return Ok(classified);
        }
        let seeded=self.cache.as_ref().is_some_and(|cache|cache.sampling==region_sources::Sampling::Retained);
        if !seeded && !self.flood.lines_full() && self.scope.as_ref().is_none_or(|(id,_)|*id!=request.request_id) {
            let mask=self.raw.mask().ok_or(GpuRasterError::InvalidExtent)?;
            let (paper,grain,_)=Self::paper(r,request)?;
            self.flood.tap_distance(&flood::Input {device:&r.device,mask:&mask,paper:&paper},encoder,request.position,grain);
        }
        let classified={
            self.raw.encode_sampling(r,&base,encoder,region_sources::Sampling::Seeds,admission)?;
            let mask=self.raw.mask().ok_or(GpuRasterError::InvalidExtent)?;
            let (paper,_,_)=Self::paper(r,request)?;
            self.flood.check_seeds(&flood::Input {device:&r.device,mask:&mask,paper:&paper},encoder,&self.cache.as_ref().unwrap().seeds,self.raw.seeds(),request.position,request.tolerance,seeded);
            mask
        };
        if let Some(count)=request.reference_count && count<request.source.sources().len() && self.stop_mask.is_none() {
            let target=RegionRequest {source:request.source.sources()[count].clone(),reference_count:None,limit:None,..request.clone()};
            self.classify_target(r,&target,encoder,admission)?;
        }
        if let Some(target)=&target {
            if !target_sampled {self.sample_colour_mode(r,target,encoder,admission)?;}
        }else{
            let (paper,_,_)=Self::paper(r,request)?;
            self.flood.colour_mode(&flood::Input {device:&r.device,mask:&classified,paper:&paper},encoder,request.colour_mode,None);
        }
        if request.enclosure.is_none() && !self.flood.lines_open()
            && self.cache.as_ref().is_some_and(|cache|cache.sampling==region_sources::Sampling::Transparent) {
            self.reclassify();
            return Err(GpuRasterError::NotReady);
        }
        if !self.flood.lines_full() {self.scope_lines(r,request,encoder,&classified)?;}
        Ok(classified)
    }
    fn scope_lines(&mut self,r:&mut WgpuRasterizer,request:&RegionRequest,encoder:&mut crate::submission::CommandEncoder,classified:&wgpu::Buffer)->Result<(),GpuRasterError> {
        let (paper,grain,radius)=Self::paper(r,request)?;
        let input=flood::Input {device:&r.device,mask:classified,paper:&paper};
        let id=request.request_id;
        let whole=!request.contiguous || request.enclosure.is_some() || request.trail.is_some();
        let mut scope=self.scope.take().filter(|(scope,_)|*scope==id).map(|(_,scope)|scope);
        if scope.is_none() && !whole && self.cache.as_ref().is_some_and(|cache|cache.sampling==region_sources::Sampling::Retained && cache.seeded!=Some(id)) {
            self.scope=Some((id,Scope::Check(frame_demand::Delivery::from_receiver(self.flood.read_stale(&r.device,encoder),r.device.loss()))));
            return Err(GpuRasterError::NotReady);
        }
        if let Some(Scope::Check(rx))=&scope {
            match rx.take() {
                Some(stale)=>{
                    if stale?[0]&1!=0 {self.reclassify();return Err(GpuRasterError::NotReady);}
                    scope=None;
                },
                None=>{self.scope=Some((id,scope.unwrap()));return Err(GpuRasterError::NotReady);},
            }
        }
        let probe=match scope {
            _ if whole=>None,
            Some(Scope::Full)=>None,
            Some(Scope::Check(_))=>unreachable!(),
            None=>{
                let mut chunks=flood::Chunks::default();
                let stop=self.stop_mask.as_ref().map(|stop|(stop,request.fill_areas.is_none()));
                let probe=frame_demand::Delivery::from_receiver(self.flood.probe_scope(&r.device,&mut chunks,r.document_extent,request.position,request.tolerance,classified,&paper,stop)?,r.device.loss());
                chunks.next(encoder,self.pieces);
                self.scope=Some((id,Scope::Probe(probe,chunks)));
                return Err(GpuRasterError::NotReady);
            },
            Some(Scope::Probe(rx,mut chunks)) if !chunks.is_empty()=>{
                chunks.next(encoder,self.pieces);
                self.scope=Some((id,Scope::Probe(rx,chunks)));
                return Err(GpuRasterError::NotReady);
            },
            Some(Scope::Probe(rx,chunks))=>match rx.take() {
                Some(probe)=>Some(probe?),
                None=>{self.scope=Some((id,Scope::Probe(rx,chunks)));return Err(GpuRasterError::NotReady);},
            },
            Some(Scope::Known(probe))=>Some(probe),
        };
        let Some(probe)=probe else {
            self.scope=Some((id,Scope::Full));
            return if self.scoped_lines(&input,encoder,(grain,radius),None)? {Ok(())}else{Err(self.await_lines())};
        };
        if probe.stale&1!=0 {self.reclassify();return Err(GpuRasterError::NotReady);}
        let blocks=self.flood.scope_blocks(request.position,probe.flagged.iter().copied());
        let built=self.scoped_lines(&input,encoder,(grain,radius),Some(blocks));
        if built.as_ref().is_ok_and(|built|*built) {self.flood.check_snap(&input,encoder,request.position,&probe,self.stop_mask.as_ref(),request.fill.as_ref());}
        self.scope=Some((id,Scope::Known(probe)));
        if built? {Ok(())}else{Err(self.await_lines())}
    }
    fn scoped_lines(&mut self,input:&flood::Input<'_>,encoder:&mut crate::submission::CommandEncoder,paper:(paper::Grain,u32),blocks:Option<std::collections::BTreeSet<[u32;2]>>)->Result<bool,GpuRasterError> {
        Ok(self.flood.build_scope(input,encoder,paper,flood::CHUNK_NANOSECONDS*f64::from(self.pieces),blocks)?.0)
    }
    fn submit(&mut self,r:&mut WgpuRasterizer,mut encoder:crate::submission::CommandEncoder) {
        if !encoder.has_work() {return;}
        r.uploads.finish(&encoder);
        self.latest=Some(encoder.submission());
        self.submitted+=1;encoder.hold(InFlight::new(&self.pace,std::mem::take(&mut self.planned)));
        encoder.submit(&r.queue);
    }
    fn recipes<'a>(recipes:impl IntoIterator<Item=&'a Deferred<wgpu::ComputePipeline>>)->compile::Needs {
        compile::Needs {compute:recipes.into_iter().cloned().collect(),..Default::default()}
    }
    fn stopped(&mut self,error:&GpuRasterError,allowance:frame_demand::Allowance)->frame_demand::UnitWait {
        use frame_demand::{Allowance,Producer,UnitWait};
        let advanced=self.raw.committed()!=self.footprint;
        let awaiting=self.awaiting.take();
        match (error,self.compiling.take()) {
            (GpuRasterError::Waiting(waiting),_) if !advanced=>UnitWait::refused(waiting.need().clone(),allowance),
            (GpuRasterError::Waiting(_),_)=>{
                self.footprint=self.raw.committed();
                self.latest.clone().map_or(UnitWait::Ready(Allowance::Fresh),|prefix|UnitWait::Input(Producer::Gpu(prefix),Allowance::Fresh))
            },
            (_,needs)=>{
                let allowance=if advanced {Allowance::Fresh}else {allowance};
                needs.map(|needs|Producer::RequestCompile(Arc::new(needs))).or(awaiting).map_or(UnitWait::Ready(allowance),|producer|UnitWait::Input(producer,allowance))
            },
        }
    }
    fn active_demand(&self, r: &WgpuRasterizer) -> Option<frame_demand::Outstanding> {
        use frame_demand::{Input, Outstanding, UnitWait};
        let gpu_wait = |ready: &dyn Fn() -> bool| -> Outstanding {
            if ready() { return Outstanding::Runnable; }
            if let Some(wake) = &r.preparation_wake { r.device.on_next_completion(wake); }
            if ready() { Outstanding::Runnable } else { Outstanding::Blocked(Input::Gpu) }
        };
        if let Some(job) = &self.areas {
            return job.demand(r);
        }
        if let Some(job) = &self.strip {
            return job.demand(r);
        }
        if let Some(job) = &self.refine {
            return job.demand(r, self, &gpu_wait);
        }
        if let Some((_, wait)) = &self.waiting {
            if !self.slot_free() && let Outstanding::Blocked(input) = gpu_wait(&|| self.slot_free()) {
                return Some(Outstanding::Blocked(input));
            }
            if matches!(wait, UnitWait::Ready(_)) {
                return Some(match &self.scope {
                    Some((_, Scope::Check(rx))) => gpu_wait(&|| rx.arrived()),
                    Some((_, Scope::Probe(rx, chunks))) if chunks.is_empty() => gpu_wait(&|| rx.arrived()),
                    _ => Outstanding::Runnable,
                });
            }
            return wait.demand(r);
        }
        if self.running.is_some() {
            return Some(gpu_wait(&|| self.slot_free()));
        }
        if self.pending.is_some() {
            return Some(gpu_wait(&|| self.rx.as_ref().is_some_and(frame_demand::Delivery::arrived)));
        }
        None
    }
    fn slot_free(&self)->bool {self.pace.lock().unwrap().in_flight<selection_refine::CHUNKS_IN_FLIGHT}
    pub fn changed(&mut self,packet:FramePacket<'_>,restored:&[(SourceTarget,PixelRect)]) {
        let Some(cache)=&self.cache else {return;};
        if packet.reset_layers {self.cache=None;self.raw.cancel();self.flood.cancel_lines();return;}
        let damage:Vec<_>=restored.iter().copied().chain(packet.dab_batches.iter().filter(|batch|batch.kind!=DabBatchKind::Preview)
            .map(|batch|(batch.target,batch_pixel_rect(batch,packet.scene.target_extent(batch.target)))))
            .filter(|(target,rect)|cache.reads(*target) && !rect.is_empty())
            .map(|(target,rect)|(target,rect,packet.scene.target_offset(target))).collect();
        if !damage.is_empty() {self.mark_dirty(packet.document_extent,&damage);}
    }
    pub fn page_written(&mut self,target:SourceTarget,coordinate:[u32;2],extent:[u32;2]) {
        let Some(cache)=&self.cache else {return;};
        match cache.target_offset(target) {
            None=>{}
            Some(cache::TargetOffset::Unknown)=>{self.cache=None;self.raw.cancel();self.flood.cancel_lines();self.scope=None;}
            Some(cache::TargetOffset::Known(offset))=>self.mark_dirty(extent,&[(target,page_rect(coordinate),offset)]),
        }
    }
    fn mark_dirty(&mut self,extent:[u32;2],damage:&[(SourceTarget,PixelRect,[i64;2])]) {
        let Some(cache)=&mut self.cache else {return;};
        self.scope=None;
        if (!cache.ready && !cache.classified && cache.lastwrite.is_none())
            || cache.lastwrite.as_ref().is_some_and(|owner|owner.discarded()) || self.flood.lines_discarded()
            || !cache.local() {
            self.cache=None;self.raw.cancel();self.flood.cancel_lines();return;
        }
        for &(target,rect,offset) in damage {
            let rect=DocRect::from(rect).translated(offset).in_frame(extent);
            cache.dirty.entry(target).or_default().extend(page_coordinates(rect));
        }
        if !cache.ready && cache.classified && self.flood.lines_building() {cache.reclassify=true;return;}
        cache.ready=false;cache.classified=false;
        self.raw.cancel();self.flood.cancel_lines();self.stop_mask=None;
    }
    pub fn background_pending(&self)->bool {self.preparation.as_ref().is_some_and(|preparation|!preparation.recipes.ready() || self.cache.as_ref().is_none_or(|cache|!cache.ready || !cache.submitted()))}
    fn prewarm_idle(&self,r:&WgpuRasterizer)->bool {
        !self.active() && r.transform_preview.is_none() && r.compilation.is_idle() && r.compilation.check().is_ok()
            && flood::fits(r.document_extent,&r.device.limits())
    }
    fn prewarm_outstanding(&self,r:&WgpuRasterizer)->Option<frame_demand::Outstanding> {
        self.preparation.as_ref().filter(|_|self.background_pending() && self.prewarm_idle(r)).and_then(|preparation|preparation.wait.demand(r))
    }
    fn prewarm(&mut self,r:&mut WgpuRasterizer,encoder:&mut crate::submission::CommandEncoder,work:&mut crate::scene::WorkBudget)->Result<(),GpuRasterError> {
        if !self.prewarm_idle(r) {return Ok(());}
        use frame_demand::{Allowance,Producer,UnitWait};
        let Some((preparation,allowance))=self.preparation.as_ref().and_then(|preparation|Some((preparation,preparation.wait.eligible(r)?))) else {return Ok(());};
        let (request,enclosed,recipes)=(cache::current(r,&preparation.request),preparation.enclosed,preparation.recipes.clone());
        if self.cache.as_ref().is_some_and(|cache|cache.pending()) || (!self.flood.lines_ready(false)? && !self.flood.lines_discarded()) {return Ok(());}
        if let Some(binding)=&request.paper {
            r.prepare_paper_binding(binding,startup::OTHER)?;
            if paper::PaperTile::id_for(binding).is_some_and(|id|r.papers.view(&id).is_none()) {return Ok(());}
        }
        self.compiling=None;
        self.flood.prepare_cache(&r.compilation,startup::OTHER);
        let committed=self.raw.committed();
        let result=if self.raw.prepare(&r.compilation,startup::OTHER) {
            if self.cache.as_ref().is_none_or(|cache|!cache.matches(r,&request,&cache::source(r,&request),enclosed)) {self.sampling=region_sources::Sampling::Transparent;}
            self.build_cache(r,&request,enclosed,encoder,Some(work),false,(crate::residency::Class::Prefetch,allowance))
        } else {self.compiling=Some(Self::recipes(self.raw.pipelines()));Err(GpuRasterError::NotReady)};
        let allowance=if self.raw.committed()==committed {allowance}else {Allowance::Fresh};
        self.preparation.as_mut().unwrap().wait=match (self.compiling.take(),&result) {
            (_,Err(GpuRasterError::Waiting(waiting)))=>UnitWait::parked(waiting.need().clone(),allowance),
            (Some(needs),_)=>UnitWait::Input(Producer::Compile(Arc::new(needs)),allowance),
            (None,Ok(())) if !recipes.require(&r.compilation,startup::OTHER)=>UnitWait::Input(Producer::Compile(recipes),allowance),
            _=>UnitWait::Ready(allowance),
        };
        match result {Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_)|GpuRasterError::NotPublished)=>Ok(()),result=>result}
    }
    fn start(
        &mut self,
        r: &mut WgpuRasterizer,
        request: RegionRequest,
        allowance: frame_demand::Allowance,
    ) -> Result<bool, GpuRasterError> {
        if self.active() {
            return Ok(false);
        }
        self.compiling=None;self.awaiting=None;
        if let layer_render::RegionSource::Modify(modify) = &request.source {
            let modify = modify.clone();
            return self.start_modify(r, request, &modify, allowance);
        }
        let extent = match request.source.raw_source() { layer_render::RegionSource::TransformedSelection {target,..} => r.target_extent(*target), _ => r.document_extent };
        let mapped = matches!(
            request.source,
            layer_render::RegionSource::TransformedSelection { .. }
        );
        let tone = if let layer_render::RegionSource::Tonal(t) = &request.source {
            Some(t.as_ref())
        } else {
            None
        };
        if !request.source.valid_parameters(request.reference_count, request.tolerance)
            || tone.is_some_and(|t| !t.valid(extent))
            || extent.contains(&0)
            || request.position[0] >= extent[0]
            || request.position[1] >= extent[1]
            || !request.refinement.is_valid()
            || request.fill.as_ref().is_some_and(|fill| request.enclosure.is_some() || request.selection.is_some()
                || fill.reach.is_some_and(|reach|!layer_render::RegionGapMasks::STOPS.contains(&reach)))
            || request.selection.as_ref().is_some_and(|s| !s.is_valid())
            || (matches!(
                request.source,
                layer_render::RegionSource::Selection(_)
                    | layer_render::RegionSource::Coverage(_)
                    | layer_render::RegionSource::ObjectCoverage(_)
                    | layer_render::RegionSource::Tonal(_)
            ) && request.selection.is_none())
            || request.enclosure.as_ref().is_some_and(|area| area.validate().is_err()
                || !request.contiguous || request.limit.is_some()
                || !matches!(request.source, layer_render::RegionSource::Composite | layer_render::RegionSource::Source(_) | layer_render::RegionSource::Scene { .. } | layer_render::RegionSource::Intersection(_)))
            || (mapped && (request.selection.is_some() || request.limit.is_some()))
        {
            return Err(GpuRasterError::InvalidExtent);
        }
        let lines=!mapped && tone.is_none() && !matches!(request.source,layer_render::RegionSource::Selection(_)|layer_render::RegionSource::Coverage(_)|layer_render::RegionSource::ObjectCoverage(_));
        if lines && !flood::fits(extent,&r.device.limits()) { return Err(GpuRasterError::SizeOverflow); }
        if lines && (self.cache.as_ref().is_some_and(|cache|cache.pending()) || !self.flood.lines_ready(true)? && !self.flood.lines_discarded()) {
            self.awaiting=self.cache.as_ref().filter(|cache|cache.pending()).and_then(|cache|cache.lastwrite.clone()).or_else(||self.flood.lines_submission()).map(frame_demand::Producer::Gpu);
            self.waiting=Some((request,self.stopped(&GpuRasterError::NotReady,allowance)));return Ok(true);
        }
        if mapped || request.selection.is_some() {
            self.refiner(r);
        }
        if let Some(binding)=&request.paper {
            r.prepare_paper_binding(binding,startup::BRUSH)?;
            if paper::PaperTile::id_for(binding).is_some_and(|id|r.papers.view(&id).is_none()) {self.waiting=Some((request,self.stopped(&GpuRasterError::NotReady,allowance)));return Ok(true);}
        }
        {
            r.compilation.check()?;
            let mut needs = compile::Needs::default();
            if let layer_render::RegionSource::TransformedSelection { map, .. } = &request.source {
                if map.mesh.is_some() {
                    needs.render.push(self.positions(r).pipelines.pipeline.clone());
                }
                needs.compute.extend([r.selection_clip.resample.clone(), self.refiner.as_ref().unwrap().bounds_pipeline().clone()]);
            } else if tone.is_some() {
                needs.compute.extend(self.raw.tonal_pipelines().into_iter().cloned());
            } else if !matches!(request.source, layer_render::RegionSource::Selection(_)) {
                needs.compute.extend(self.raw.pipelines().cloned());
                if !matches!(request.source, layer_render::RegionSource::Coverage(_) | layer_render::RegionSource::ObjectCoverage(_)) {
                    if !lines || self.cache.as_ref().is_some_and(|cache|cache.ready) {
                        needs.compute.extend(self.flood.request_pipelines(Self::refinement(&request),request.enclosure.is_some(),request.contiguous,false).cloned());
                    } else {self.flood.prepare(&r.compilation,Self::refinement(&request),request.enclosure.is_some(),request.contiguous,startup::BRUSH);}
                }
            }
            if let Some(options) = &request.selection {
                needs.compute.extend(self.refiner.as_ref().unwrap().stage_pipelines([&Stage::refinement(options)], false).cloned());
            }
            if request.limit.is_some() || request.enclosure.is_some() || request.selection.is_some() {
                needs.compute.extend(r.selection_clip.pipelines().into_iter().cloned());
            }
            if !needs.require(&r.compilation, startup::BRUSH) {
                self.compiling = Some(needs);
                self.waiting = Some((request, self.stopped(&GpuRasterError::NotReady, allowance)));
                return Ok(true);
            }
        }
        let admission = (crate::residency::Class::Visible, allowance);
        let mut encoder = crate::submission::CommandEncoder::new(
            &r.device,
            &wgpu::CommandEncoderDescriptor {
                label: Some("connected region request"),
            },
        );
        if let Some(selection) = &request.limit {
            r.selection_clip
                .prepare(&r.device, &mut encoder, extent, selection)?;
        }
        let mut flood = flood::Chunks::default();
        let input = if let layer_render::RegionSource::TransformedSelection {
            selection, map, ..
        } = &request.source
        {
            flood::Region { gaps: None, next: None,
                coverage: self.resample_mapped(r, &mut encoder, extent, selection, map)?,
                bounds_offset: 0,
                underfill: None,
            }
        } else if let layer_render::RegionSource::Selection(selection) = &request.source {
            r.selection_clip
                .prepare(&r.device, &mut encoder, extent, selection)?;
            let buffer = r.selection_clip.buffer.as_ref().unwrap();
            // The next prepare may reuse the clip allocation for the old mask.
            let copy = r.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("incoming selection"),
                size: buffer.size(),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            encoder.copy_buffer_to_buffer(buffer, 0, &copy, 0, buffer.size());
            flood::Region { gaps: None, next: None,
                coverage: copy,
                bounds_offset: 0,
                underfill: None,
            }
        } else {
            if !lines && self.cache.as_ref().is_some_and(|cache|!cache.ready) {
                self.cache=None;self.raw.cancel();self.flood.cancel_lines();
            }
            r.drain_image_decodes(&mut encoder)?;
            if lines {self.cache_request=Some(request.clone());}
            let classified = match self.sample_fill_seed(r,&mut encoder,admission).and_then(|()|if lines {self.classify_lines(r,&request,&mut encoder,admission)} else {self.raw.encode(r,&request,&mut encoder,admission)}) {
                Err(error@(GpuRasterError::NotReady|GpuRasterError::Waiting(_)|GpuRasterError::NotPublished)) => {
                    self.submit(r,encoder);
                    self.waiting = Some((request,self.stopped(&error,allowance)));
                    return Ok(true);
                },
                result => match result {
                    Ok(classified) => classified,
                    Err(error) => { self.raw.cancel(); return Err(error); },
                },
            };
            if !lines {
                flood::Region { gaps: None, next: None,
                    coverage: classified,
                    bounds_offset: 0,
                    underfill: None,
                }
            } else {
                if let Some(enclosure) = &request.enclosure {
                    r.selection_clip.prepare(&r.device, &mut encoder, extent, enclosure)?;
                }
                let (paper,_,_)=Self::paper(r,&request)?;
                let selection=request.enclosure.as_ref().or(request.limit.as_ref()).and(r.selection_clip.buffer.as_ref()).map(|clip|Self::copy(&r.device,&mut encoder,clip,"flooded selection"));
                self.flood.encode_input(
                    &r.device,
                    &mut flood,
                    extent,
                    request.position,
                    request.tolerance,
                    selection.as_ref(),
                    request.refinement,
                    &classified,
                    request.contiguous,
                    request.enclosure.is_some(),
                    &paper, self.stop_mask.as_ref().map(|stop|(stop,request.fill_areas.is_none())),request.fill.as_ref(),request.trail.as_ref(),
                    match &self.scope {Some((id,Scope::Known(probe))) if *id==request.request_id=>Some(&probe.flagged),_=>None},
                )?
            }
        };
        let direct_tonal = tone.is_some()
            && extent == r.document_extent
            && request.selection.as_ref().is_some_and(|s| {
                s.mode == layer_core::SelectionMode::New
                    && s.antialias
                    && s.feather == 0.
                    && s.resize == 0
                    && s.source_to_document == layer_core::Affine::IDENTITY
            });
        let (region, extent, byte_coverage) = if mapped {
            (
                self.refiner.as_ref().unwrap().bounds_only(
                    &r.device,
                    &mut encoder,
                    extent,
                    input.coverage,
                ),
                extent,
                true,
            )
        } else if direct_tonal {
            self.raw.release_mask();
            (
                self.refiner.as_ref().unwrap().bounds_only(
                    &r.device,
                    &mut encoder,
                    extent,
                    input.coverage,
                ),
                extent,
                true,
            )
        } else if let Some(options) = &request.selection {
            let extent = r.document_extent;
            let external = match &options.previous {
                Some(previous) => {
                    r.selection_clip.prepare(&r.device, &mut encoder, extent, previous)?;
                    Some(Self::copy(&r.device, &mut encoder, r.selection_clip.buffer.as_ref().unwrap(), "previous selection"))
                }
                None => None,
            };
            let [w, h] = extent;
            let (underfill, next) = (input.underfill, input.next);
            let job = self.refiner.as_ref().unwrap().job(
                &r.device,
                &mut encoder,
                extent,
                [0, 0, w, h],
                vec![Stage::refinement(options)],
                input.coverage,
                external,
                Vec::new(),
            )?;
            let probe = tone.and_then(|t| t.probe);
            let running = Running { flood, then: Then::Refine(job), request_id: request.request_id, probe, placement: layer_core::Affine::IDENTITY, levels: Vec::new(), underfill, next };
            self.advance(r, encoder, running)?;
            return Ok(true);
        } else {
            (input, extent, false)
        };
        let probe = tone.and_then(|t| t.probe);
        let running = Running { flood, then: Then::Finish(region, extent, byte_coverage), request_id: request.request_id, probe, placement: layer_core::Affine::IDENTITY, levels: Vec::new(), underfill: None, next: None };
        self.advance(r, encoder, running)?;
        Ok(true)
    }
    fn reclassify(&mut self) {
        if let Some(cache)=&mut self.cache {cache.ready=false;cache.classified=false;}
        self.scope=None;self.stop_mask=None;self.raw.cancel();self.sampling=region_sources::Sampling::Retained;
    }
    fn copy(device: &wgpu::Device, encoder: &mut crate::submission::CommandEncoder, buffer: &wgpu::Buffer, label: &'static str) -> wgpu::Buffer {
        let copy = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: buffer.size(),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        encoder.copy_buffer_to_buffer(buffer, 0, &copy, 0, buffer.size());
        copy
    }
    fn start_modify(
        &mut self,
        r: &mut WgpuRasterizer,
        request: RegionRequest,
        modify: &Arc<layer_render::SelectionModify>,
        allowance: frame_demand::Allowance,
    ) -> Result<bool, GpuRasterError> {
        let extent = r.document_extent;
        if !modify.is_valid() || extent.contains(&0) {
            return Err(GpuRasterError::InvalidExtent);
        }
        let selection = &modify.selection;
        if self
            .modify_source
            .as_ref()
            .is_some_and(|s| s.extent != extent || s.selection.upgrade().is_none_or(|s| !Arc::ptr_eq(&s, selection)))
        {
            self.modify_source = None;
        }
        let built = self.modify_source.as_ref().map_or(0, |s| s.levels.len() as u32);
        let preview = self.refiner(r).preview();
        let plan = ModifyPlan::new(modify, extent, preview, built);
        {
            r.compilation.check()?;
            let mut needs = Self::recipes(self.refiner.as_ref().unwrap().stage_pipelines(&plan.stages, plan.level > built));
            needs.compute.extend(r.selection_clip.pipelines().into_iter().cloned());
            if !needs.require(&r.compilation, startup::BRUSH) {
                self.compiling = Some(needs);
                self.waiting = Some((request, self.stopped(&GpuRasterError::NotReady, allowance)));
                return Ok(true);
            }
        }
        let mut encoder = crate::submission::CommandEncoder::new(
            &r.device,
            &wgpu::CommandEncoderDescriptor {
                label: Some("modify selection"),
            },
        );
        if self.modify_source.is_none() {
            r.selection_clip.prepare(&r.device, &mut encoder, extent, selection)?;
            self.modify_source = Some(ModifySource {
                selection: Arc::downgrade(selection),
                extent,
                document: Self::copy(&r.device, &mut encoder, r.selection_clip.buffer.as_ref().unwrap(), "selection to modify"),
                region: selection_refine::pyramid_region(modify, extent),
                levels: Vec::new(),
            });
        }
        let source = self.modify_source.as_ref().unwrap();
        let [x0, y0, x1, y1] = source.region;
        let mut downsamples: Vec<Downsample> = Vec::new();
        for level in built + 1..=plan.level {
            let scale = 1 << level;
            let origin = [x0 / scale, y0 / scale];
            let cells = [x1.div_ceil(scale) - origin[0], y1.div_ceil(scale) - origin[1]];
            let (input, bounds, from) = match level {
                1 => (source.document.clone(), extent, [x0, y0]),
                _ => (
                    downsamples.last().map_or_else(|| source.levels[level as usize - 2].clone(), |d| d.output.clone()),
                    extent.map(|v| v.div_ceil(scale / 2)),
                    origin.map(|v| v * 2),
                ),
            };
            downsamples.push(Downsample {
                input,
                bounds,
                origin: from,
                output: SelectionRefiner::coverage_buffer(&r.device, &mut encoder, origin, cells, false, "selection pyramid level"),
                extent: cells,
                row: 0,
            });
        }
        let levels: Vec<_> = downsamples.iter().map(|d| d.output.clone()).collect();
        let input = match plan.level {
            0 => source.document.clone(),
            level => levels.last().cloned().unwrap_or_else(|| source.levels[level as usize - 1].clone()),
        };
        let job = self.refiner.as_ref().unwrap().job(
            &r.device,
            &mut encoder,
            plan.grid,
            plan.active,
            plan.stages.clone(),
            input,
            None,
            downsamples,
        )?;
        let running = Running {
            flood: flood::Chunks::default(),
            then: Then::Refine(job),
            request_id: request.request_id,
            probe: None,
            placement: plan.placement(),
            levels,
            underfill: None,
            next: None,
        };
        self.advance(r, encoder, running)?;
        Ok(true)
    }
    /// Encode and submit the next chunk of `running`, or its readback once
    /// the job is complete.
    fn advance(
        &mut self,
        r: &mut WgpuRasterizer,
        mut encoder: crate::submission::CommandEncoder,
        mut running: Running,
    ) -> Result<(), GpuRasterError> {
        if !running.flood.is_empty() {
            running.flood.next(&mut encoder, self.pieces);
            self.submit(r, encoder);
            self.running = Some(running);
            return Ok(());
        }
        let mut job = match running.then {
            Then::Refine(job) => job,
            Then::Finish(region, extent, byte_coverage) => {
                self.finish(r, encoder, region, extent, byte_coverage, running.request_id, running.probe, running.placement);
                return Ok(());
            }
        };
        let refiner = self.refiner.as_mut().unwrap();
        let timing = refiner.begin_timing(&mut encoder);
        let region = match refiner.advance(&r.device, &mut encoder, &mut job) {
            Ok(region) => region,
            Err(error) => {
                refiner.timed(&r.queue, timing);
                return Err(error);
            }
        };
        refiner.end_timing(&mut encoder, timing, job.taps());
        let Some(mut region) = region else {
            running.then = Then::Refine(job);
            self.submit(r, encoder);
            self.refiner.as_mut().unwrap().timed(&r.queue, timing);
            self.running = Some(running);
            return Ok(());
        };
        if let Some(source) = &mut self.modify_source {
            source.levels.extend(running.levels);
        }
        let extent = job.extent();
        region.underfill = running.underfill;
        region.next = running.next;
        self.finish(r, encoder, region, extent, true, running.request_id, running.probe, running.placement);
        self.refiner.as_mut().unwrap().timed(&r.queue, timing);
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    fn finish(
        &mut self,
        r: &mut WgpuRasterizer,
        mut encoder: crate::submission::CommandEncoder,
        region: Region,
        extent: [u32; 2],
        byte_coverage: bool,
        request_id: u64,
        probe: Option<layer_render::TonalProbe>,
        placement: layer_core::Affine,
    ) {
        self.stop_mask=None;
        let band_bytes=u64::from(extent[0].div_ceil(8))*u64::from(extent[1])*4;
        let seal_metadata=region.gaps.as_ref().and_then(|gaps|gaps.seal_metadata.as_ref());
        let gaps=region.gaps.is_some();
        self.readback=None;
        let stale=self.cache_request.is_some();
        if stale {self.flood.copy_stale(&mut encoder,&region.coverage,region.bounds_offset+20);}
        let mask_size=region.bounds_offset+32;
        let band_size=if region.underfill.is_some() {band_bytes+32}else{0};
        let extra_size=if probe.is_some() {self.raw.tonal_statistics.size()}else{0};
        let metadata_bytes=seal_metadata.map_or(0,wgpu::Buffer::size);
        let seed_offset=self.fill_seed.as_ref().and_then(|(_,_,buffer)|buffer.as_ref()).map(|_|mask_size+band_size+metadata_bytes+extra_size);
        let size=mask_size+band_size+metadata_bytes+extra_size+if seed_offset.is_some(){16}else{0};
        let readback=r.device.create_buffer(&wgpu::BufferDescriptor {label:Some("region history snapshot"),size,
            usage:wgpu::BufferUsages::MAP_READ|wgpu::BufferUsages::COPY_DST,mapped_at_creation:false});
        encoder.copy_buffer_to_buffer(&region.coverage,0,&readback,0,mask_size);
        if let Some(next)=&region.next {encoder.copy_buffer_to_buffer(next,0,&readback,region.bounds_offset+24,4);}
        if let Some((buffer,offset))=&region.underfill {encoder.copy_buffer_to_buffer(buffer,offset-32,&readback,mask_size,band_size);}
        if let Some(metadata)=seal_metadata {encoder.copy_buffer_to_buffer(metadata,0,&readback,mask_size+band_size,metadata_bytes);}
        if extra_size>0 {encoder.copy_buffer_to_buffer(&self.raw.tonal_statistics,0,&readback,mask_size+band_size+metadata_bytes,extra_size);}
        if let (Some(offset),Some((_,_,Some(seed))))=(seed_offset,&self.fill_seed) {encoder.copy_buffer_to_buffer(seed,0,&readback,offset,16);}
        let capture=selection_readback::Capture {buffer:readback.clone(),size,seed_offset,next:region.next.is_some(),coverage_size:region.bounds_offset,
            underfill_offset:(band_size>0).then_some(mask_size+32),seal_records:(metadata_bytes/20) as usize};
        self.readback=Some(readback);
        if gaps {encoder.clear_buffer(&region.coverage,24,Some(8));}
        r.uploads.finish(&encoder);
        r.metrics.command_passes += encoder.pass_count();
        encoder.submit(&r.queue);
        self.pending = Some(region);
        let (tx, rx) = frame_demand::Delivery::channel(r.device.loss());
        self.rx = Some(rx);
        selection_readback::capture_selection(
            &r.device,r.factory.memory_budget().clone(),
            capture,extent,byte_coverage,request_id,gaps,tx,
            move |mut result, source_stale, extra| {
                result.tonal_sample = probe.and_then(|p| tonal::sample(extra, p));
                result.placement = placement;
                (result,if stale {source_stale} else {0})
            },
        );
    }
}
impl WgpuRasterizer {
    pub(super) fn prepare_region_cache(&mut self,preparation:Option<&layer_render::RegionPreparation>) {
        let invalid=preparation.is_some_and(|p|!p.is_valid());
        let preparation=preparation.filter(|_|!invalid);
        let recipes=preparation.map(|p| {
            let mut recipes=compile::Needs::default();
            recipes.regions(self,p.refinement,p.enclosed,true,true);
            if p.enclosed {recipes.compute.extend(self.selection_clip.pipelines().into_iter().cloned());}
            recipes.require(&self.compilation,startup::OTHER);
            Arc::new(recipes)
        });
        let Some(mut regions)=self.regions.take() else {return;};
        if regions.areas.is_some() || regions.strip.is_some() || regions.refine.is_some() {self.keep_regions(regions);return;}
        if invalid && regions.pending.is_none() && regions.waiting.is_none() && regions.running.is_none() {
            regions.raw.cancel();regions.flood.cancel_lines();
            if regions.cache.as_ref().is_some_and(|cache|!cache.ready) {regions.cache=None;}
        }
        regions.preparation=preparation.zip(recipes).map(|(p,recipes)|Preparation {request:RegionRequest { trail: None, fill_areas: None, colour_mode: Default::default(), fill: None,
            source:p.source.clone(),reference_count:p.reference_count,paper:p.paper.clone(),tolerance:p.tolerance,
            enclosure:None,
            position:[0;2],request_id:0,refinement:p.refinement,contiguous:true,limit:None,selection:None,
        },enclosed:p.enclosed,recipes,wait:Default::default()});
        if let Some(preparation)=&regions.preparation {
            let request=cache::current(self,&preparation.request);let source=cache::source(self,&request);
            if regions.cache.as_ref().is_some_and(|cache|!cache.matches(self,&request,&source,preparation.enclosed)) {
                regions.cache.as_mut().unwrap().ready=false;
            }
        }
        self.keep_regions(regions);
    }
    pub(super) fn prefetch_regions(&mut self,frame:&Arc<artwork::Frame>,encoder:&mut crate::submission::CommandEncoder,work:&mut crate::scene::WorkBudget)->Result<(),GpuRasterError> {
        let Some(mut regions)=self.regions.take() else {return Ok(());};
        let old=self.artwork_frame.replace(frame.clone());
        let result=regions.prewarm(self,encoder,work);
        self.artwork_frame=old;self.keep_regions(regions);result
    }
    pub fn region_step_runnable(&self) -> bool {
        self.regions.as_ref().and_then(|regions| regions.active_demand(self)) == Some(frame_demand::Outstanding::Runnable)
    }
    pub(super) fn regions_outstanding(&self) -> Option<frame_demand::Outstanding> {
        if let Some(regions) = self.regions.as_ref() {
            if let Some(state) = regions.active_demand(self) {
                return (state != frame_demand::Outstanding::Runnable).then_some(state);
            }
            if let Some(state) = regions.prewarm_outstanding(self) {
                return Some(state);
            }
        }
        if let Some(state) = self.object_prefetch_outstanding() {
            return (state != frame_demand::Outstanding::Runnable).then_some(state);
        }
        None
    }
    pub(super) fn region_results_awaited(&self) -> bool {
        self.regions.as_ref().is_some_and(|r| r.pending.is_some() || r.running.is_some()
            || r.areas.as_ref().is_some_and(areas::AreasJob::awaits_result)
            || r.strip.as_ref().is_some_and(strips::StripJob::awaits_result)
            || r.refine.as_ref().is_some_and(|job| job.awaits_result() || r.pace.lock().unwrap().in_flight > 0)
            || r.waiting.as_ref().is_some_and(|(_,wait)|matches!(wait,frame_demand::UnitWait::Ready(_))))
    }
    pub fn region_cache_prepared(&self) -> bool {
        self.regions.as_ref().is_some_and(|regions| regions.preparation.is_some() && !regions.background_pending())
    }
    pub fn region_pending(&self) -> bool {
        self.regions
            .as_ref()
            .is_some_and(|regions| regions.active())
    }
    pub(super) fn cancel_region(&mut self) {
        if let Some(mut regions) = self.regions.take() {
            regions.cancel();
            self.keep_regions(regions);
        }
    }
    fn keep_regions(&mut self, mut regions: Box<RegionRequests>) {
        let bytes = regions.storage_bytes();
        regions.charge.resize(bytes);
        self.regions = Some(regions);
    }
    pub(super) fn start_region(&mut self, task: RegionTask) -> Result<bool, GpuRasterError> {
        let mut regions = self
            .regions
            .take()
            .unwrap_or_else(|| RegionRequests::new(self));
        if matches!(task, RegionTask::RefineEdge(_)) { regions.refine = None; }
        if regions.active() {self.keep_regions(regions);return Ok(false);}
        regions.sampling=region_sources::Sampling::Transparent;
        regions.cache_request=None;regions.scope=None;
        if let RegionTask::Fill {request,..}=&task {
            let refinement=RegionRequests::refinement(request);
            let prepare_ends=refinement.close_gaps && request.fill.as_ref().is_none_or(|fill|fill.reach!=Some(0));
            self.regions=Some(regions);
            let mut required=compile::Needs::default();
            required.regions(self,refinement,request.enclosure.is_some(),request.contiguous,prepare_ends);
            required.fill(self,self.artwork_frame.as_ref().map(|frame|frame.scene.view()));
            required.require(&self.compilation,startup::DOCUMENT);
            regions=self.regions.take().unwrap();
        }
        regions.fill_seed=None;regions.footprint=regions.raw.committed();
        let (source_ref, fill) = match &task {
            RegionTask::Fill { request, target, .. } => (&request.source, Some(*target)),
            RegionTask::Mask(request) | RegionTask::FlatAreas(request) => (&request.source, None),
            RegionTask::EdgeStrip(request) => (&request.source, None),
            RegionTask::RefineEdge(request) => (&request.source, None),
        };
        regions.lease=Some(self.wet.lease(cache::read_targets(self.artwork_frame.as_ref().map(|frame|frame.scene.view()), source_ref).into_iter().chain(fill)));
        let result = match task {
            RegionTask::Fill {request,target,position}=>{
                regions.fill_seed=Some((target,position,None));
                regions.start(self,request,frame_demand::Allowance::Fresh)
            },
            RegionTask::Mask(request)=>regions.start(self,request,frame_demand::Allowance::Fresh),
            RegionTask::FlatAreas(request)=>{regions.areas=Some(areas::AreasJob::new(request));Ok(true)},
            RegionTask::EdgeStrip(request) => strips::StripJob::new(self, request).map(|job| { regions.strip = Some(job); true }),
            RegionTask::RefineEdge(request) => {
                if self.document_extent.contains(&0) || self.factory.adapter().get_info().backend == wgpu::Backend::Gl {
                    Err(GpuRasterError::ExtentUnsupported)
                } else {
                    regions.refine = Some(refine_edge::RefineJob::new(*request));
                    Ok(true)
                }
            }
        };
        if result.is_err() { regions.cancel(); }
        self.keep_regions(regions);
        result
    }
    pub(super) fn poll_region(&mut self) -> Option<Result<RegionOutput, GpuRasterError>> {
        if self.regions.as_ref()?.areas.is_some() {
            let mut regions=self.regions.take().unwrap();
            let mut job=regions.areas.take().unwrap();
            let result=job.advance(self,&mut regions);
            if matches!(result,Ok(None)) {regions.areas=Some(job);} else {regions.lease=None;}
            if result.is_err() {regions.cancel();}
            self.keep_regions(regions);
            return result.transpose();
        }
        if self.regions.as_ref()?.strip.is_some() {
            let mut regions = self.regions.take().unwrap();
            let mut job = regions.strip.take().unwrap();
            let result = job.advance(self, &mut regions);
            if matches!(result, Ok(None)) { regions.strip = Some(job); } else { regions.lease = None; }
            if result.is_err() { regions.cancel(); }
            self.keep_regions(regions);
            return result.transpose();
        }
        let regions=self.regions.as_mut()?;regions.pieces=regions.pace.lock().unwrap().pieces;
        if regions.refine.is_some() {
            let mut regions = self.regions.take().unwrap();
            let mut job = regions.refine.take().unwrap();
            let result = job.advance(self, &mut regions);
            if result.is_ok() && !job.finished() { regions.refine = Some(job); } else { regions.lease = None; }
            if result.is_err() { regions.cancel(); }
            self.keep_regions(regions);
            return result.transpose();
        }
        if let Some(failure)=regions.waiting.as_ref().and_then(|(_,wait)|wait.ended()) {
            regions.cancel();
            return Some(Err(failure));
        }
        for _ in 0..selection_refine::CHUNKS_IN_FLIGHT {
            let Some(allowance)=self.regions.as_ref()?.waiting.as_ref().and_then(|(_,wait)|wait.eligible(self)) else {break;};
            if !self.regions.as_ref()?.slot_free() {break;}
            let mut requests = self.regions.take().unwrap();
            let (request,_) = requests.waiting.take().unwrap();
            let submitted = requests.submitted;
            let result = requests.start(self, request, allowance);
            if result.is_err() { requests.cancel(); }
            let progressed = requests.submitted != submitted;
            self.keep_regions(requests);
            if let Err(error) = result {
                return Some(Err(error));
            }
            if !progressed {break;}
        }
        if let Some(refiner) = self.regions.as_mut()?.refiner.as_mut() {
            refiner.poll_timing();
        }
        for _ in 0..selection_refine::CHUNKS_IN_FLIGHT {
            if self.regions.as_ref()?.running.is_none() || !self.regions.as_ref()?.slot_free() {break;}
            let mut requests = self.regions.take().unwrap();
            let running = requests.running.take().unwrap();
            let encoder = crate::submission::CommandEncoder::new(
                &self.device,
                &wgpu::CommandEncoderDescriptor { label: Some("refine selection") },
            );
            let result = requests.advance(self, encoder, running);
            if result.is_err() { requests.lease = None; }
            self.keep_regions(requests);
            if let Err(error) = result {
                return Some(Err(error));
            }
        }
        let requests = self.regions.as_mut()?;
        if requests.running.is_some() {
            return None;
        }
        requests.pending.as_ref()?;
        let incoming=requests.rx.as_ref()?.take()?;
        let region=requests.pending.take().unwrap();
        requests.rx=None;
        requests.readback=None;
        let result=match incoming {
            Ok((_,stale)) if stale!=0=>{
                let request=requests.cache_request.take().unwrap();
                if stale&1!=0 {requests.reclassify();}else{requests.scope=Some((request.request_id,Scope::Full));}
                let mut requests=self.regions.take().unwrap();
                let rebuilt=requests.start(self,request,frame_demand::Allowance::Fresh);
                if rebuilt.is_err(){requests.cancel();}
                self.keep_regions(requests);
                return rebuilt.err().map(Err);
            },
            Ok((result,_))=>{requests.cache_request=None;requests.scope=None;Ok(result)},
            Err(error)=>{if let Some(cache)=&mut requests.cache {cache.ready=false;}requests.cache_request=None;requests.scope=None;Err(error)},
        };
        requests.lease=None;
        if let Ok(result)=&result {self.selection_clip.remember_pixels(&result.pixels,region.coverage.clone());}
        Some(result.map(RegionOutput::Mask))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    impl WgpuRasterizer {
        /// Limit refinement chunks and previews to `taps`, or with None restore
        /// this GPU's budgets.
        pub(crate) fn set_refine_chunk(&mut self, taps: Option<f64>) {
            let mut regions = self.regions.take().unwrap_or_else(|| RegionRequests::new(self));
            regions.refiner(self).budget = taps;
            self.keep_regions(regions);
        }
        /// The pixel taps a refinement chunk takes on this GPU, once timed.
        pub(crate) fn refine_chunk(&self) -> Option<(f64, bool)> {
            self.regions.as_ref()?.refiner.as_ref().map(|r| (r.chunk(), r.times_chunks()))
        }
    }
    fn single_pieces(r:&mut WgpuRasterizer) {if let Some(regions)=&mut r.regions {regions.pieces=1;regions.pace.lock().unwrap().pieces=1;}}
    pub(crate) fn built_line_blocks(r:&WgpuRasterizer)->Option<usize> {r.regions.as_ref().map_or(Some(0),|regions|regions.flood.built_blocks())}
    pub(crate) fn cache_ready(r:&WgpuRasterizer)->bool {r.regions.as_ref().unwrap().cache.as_ref().unwrap().ready}
    pub(crate) fn request_encoded(r:&WgpuRasterizer)->bool {r.regions.as_ref().is_some_and(|r|r.waiting.is_none()&&r.pending.is_some()&&r.readback.is_some()&&r.rx.is_some())}
    pub(crate) fn cached_pages(r:&WgpuRasterizer)->(wgpu::Buffer,Option<wgpu::Buffer>,std::collections::BTreeSet<[u32;2]>) {
        let cache=r.regions.as_ref().unwrap().cache.as_ref().unwrap();
        (cache.seeds.clone(),cache.mask.clone(),cache.dirty.values().flatten().copied().collect())
    }
    use crate::{layer_tests::placement, test_support};
    use layer_render::{CanvasRenderer, RegionPreparation, RegionRefinement, RegionSource, SelectionRefinement, TonalRequest};

    fn reference_document() -> (layer_core::Document, RegionSource) {
        let extent = [64, 64];
        let mut document = layer_core::Document::new(layer_core::authored::PortableId::random(),extent[0],extent[1],
            layer_core::DocumentNames {paint:"Reference".into(),paper:"Paper".into()});
        placement::set_source(&mut document, layer_core::color::source::rgba8_source(extent, |x, y| {
            let ink = (12..52).contains(&x) && (12..52).contains(&y)
                && (x == 12 || x == 51 || y == 12 || y == 51);
            [0, 0, 0, if ink { 255 } else { 0 }]
        }));
        let source = RegionSource::Scene { snapshot: document.snapshot(), scope: SceneScope::Raw(placement::target(&document)) };
        (document, source)
    }

    #[test]
    fn moving_the_group_around_an_image_changes_what_the_image_reads_as() {
        let (mut document, _) = reference_document();
        let image = layer_core::authored::ImageObject::new(layer_core::color::source::rgba8_source([16, 16], |_, _| [200, 60, 40, 255]).into());
        let (photo, edit) = document.create_object_layer_edit("Photo", image, None, 0).unwrap();
        document.apply(edit).unwrap();
        document.apply(document.group_layers_edit(&[photo], layer_core::LayerBlend::Normal, "Group").unwrap()).unwrap();
        let group = document.scene().parent(photo).unwrap();
        let read = |document: &layer_core::Document| RegionSource::Scene { snapshot: document.snapshot(), scope: SceneScope::RawObjects(photo) };
        let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let before = read(&document);
        assert!(same_region_source(&r, &before, &read(&document)));
        document.apply(document.move_layers_edit(&[(group, [24, 0])]).unwrap()).unwrap();
        assert!(!same_region_source(&r, &before, &read(&document)));
    }

    fn prepared_reference() -> (WgpuRasterizer, RegionSource) {
        let extent = [64, 64];
        let (document, source) = reference_document();
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        test_support::submit_ready(&mut r, test_support::packet(document.scene(), extent)).unwrap();
        r.set_refine_chunk(Some(1_048_576.));
        r.prepare_regions(Some(&RegionPreparation { source: source.clone(), reference_count: None, paper: None, tolerance: 0., refinement:Default::default(),enclosed: false }));
        test_support::submit_settled(&mut r, test_support::packet(document.scene(), extent));
        r.wait_idle().unwrap();
        (r, source)
    }

    fn reference_query(source: RegionSource) -> RegionRequest {
        RegionRequest { trail: None, fill_areas: None, colour_mode: Default::default(), fill: None, source, reference_count: None, paper: None, enclosure: None,
            contiguous: true, selection: None, request_id: 91, position: [32, 32], tolerance: 0.,
            refinement: RegionRefinement { close_gaps: false, edges: layer_render::RegionEdges::Exact, smooth_edges: false }, limit: None }
    }

    #[test]
    fn a_shader_that_fails_for_good_ends_each_waiting_request_with_an_error() {
        let extent = [64, 64];
        let document = placement::paint_document(extent, "Failing shader");
        let area = Arc::new(layer_core::Selection::polygon([[8., 8.], [48., 8.], [48., 48.]].map(|[x, y]| layer_core::Point { x, y }).to_vec()).unwrap());
        let source = RegionSource::Source(placement::target(&document));
        let query = || reference_query(source.clone());
        let strip = layer_render::EdgeStrip { rows: Arc::from([[32., 32., 0., 1.]]), spacing: 1., side: 2 };
        let raw = |r: &WgpuRasterizer| r.regions.as_ref().unwrap().raw.pipelines().next().unwrap().clone();
        let clip = |r: &WgpuRasterizer| r.selection_clip.pipelines()[0].clone();
        let gather = |r: &WgpuRasterizer| r.regions.as_ref().unwrap().strip_pipelines.as_ref().unwrap().pipelines[1].clone();
        type Shader<'a> = &'a dyn Fn(&WgpuRasterizer) -> crate::deferred::Deferred<wgpu::ComputePipeline>;
        let cases: [(&str, RegionTask, Shader); 5] = [
            ("wand", query().into(), &raw),
            ("wand in a selection", RegionRequest { limit: Some(area.clone()), ..query() }.into(), &clip),
            ("flat areas", RegionTask::FlatAreas(RegionRequest { contiguous: false, fill_areas: Some(layer_core::FillAreas::TransparentOrWhite), ..query() }), &raw),
            ("lasso edge", RegionTask::EdgeStrip(layer_render::EdgeStripRequest { request_id: 1, source: source.clone(), strip: strip.clone() }), &gather),
            ("refine edge", RegionTask::RefineEdge(Box::new(layer_render::RefineEdgeRequest { request_id: 1, source: source.clone(), opening: area.clone(), open: area.clone(), colors: false })), &clip),
        ];
        for (name, task, shader) in cases {
            let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
            test_support::submit_ready(&mut r, test_support::packet(document.scene(), extent)).unwrap();
            let held = r.compilation.batch();
            assert!(r.request_region(task).unwrap());
            assert!(r.take_region().is_none(), "{name}");
            assert!(!r.region_step_runnable(), "{name}: waits for its shaders");
            shader(&r).fail("refused by the driver");
            assert!(r.region_step_runnable(), "{name}: the failure asks for a step");
            let failure = r.take_region().unwrap_or_else(|| panic!("{name}: still waiting")).err();
            assert_eq!(failure, Some(GpuRasterError::Effect("refused by the driver".into())), "{name}");
            assert!(!r.region_pending() && r.take_region().is_none(), "{name}: nothing is left waiting");
            drop(held);
        }
    }

    #[test]
    fn a_tap_on_another_colour_of_an_opaque_image_classifies_again_before_flooding_the_earlier_colour() {
        let extent=[256,128];
        let mut document=layer_core::Document::new(layer_core::authored::PortableId::random(),extent[0],extent[1],
            layer_core::DocumentNames {paint:"Photo".into(),paper:"Paper".into()});
        placement::set_source(&mut document,layer_core::color::source::rgba8_source(extent,|x,y| {
            if (x+y)%37==0 {[20,20,20,255]}else if x<128 {[200,40,40,255]}else{[40,40,200,255]}
        }));
        let source=RegionSource::Scene {snapshot:document.snapshot(),scope:SceneScope::Raw(placement::target(&document))};
        let renderer=|| {
            let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
            test_support::submit_ready(&mut r,test_support::packet(document.scene(),extent)).unwrap();
            r.set_refine_chunk(Some(1_048_576.));
            r.prepare_regions(Some(&RegionPreparation {source:source.clone(),reference_count:None,paper:None,tolerance:0.,refinement:Default::default(),enclosed:false}));
            test_support::submit_settled(&mut r,test_support::packet(document.scene(),extent));
            r
        };
        let query=|request_id,position|RegionRequest {request_id,position,
            refinement:RegionRefinement {close_gaps:true,edges:layer_render::RegionEdges::Exact,smooth_edges:false},..reference_query(source.clone())};
        let mut r=renderer();
        test_support::receive_request(&mut r,query(1,[64,64]));
        assert!(r.request_region(query(2,[192,64]).into()).unwrap());
        let mut reclassified=false;
        let result=test_support::prepare_raster(&mut r,|r| {
            let regions=r.regions.as_ref().unwrap();
            reclassified|=regions.cache.as_ref().is_some_and(|cache|!cache.classified || cache.seeded==Some(2));
            assert!(reclassified || regions.pending.is_none() && !matches!(regions.scope,Some((_,Scope::Probe(..)|Scope::Known(_)))),
                "a tap on another colour flooded the earlier tap's classification before classifying its own");
            r.take_region().unwrap_or(Err(GpuRasterError::NotReady))
        }).unwrap();
        let RegionOutput::Mask(result)=result else {panic!("expected region mask")};
        let expected=test_support::receive_request(&mut renderer(),query(2,[192,64]));
        assert!(reclassified);
        assert_eq!((result.pixels.bounds(),result.pixels.words()),(expected.pixels.bounds(),expected.pixels.words()));
    }

    #[test]
    fn a_fill_on_a_thin_line_after_wand_taps_matches_a_fresh_classification_of_its_colour() {
        let extent=[256,128];
        let mut document=layer_core::Document::new(layer_core::authored::PortableId::random(),extent[0],extent[1],
            layer_core::DocumentNames {paint:"Photo".into(),paper:"Paper".into()});
        placement::set_source(&mut document,layer_core::color::source::rgba8_source(extent,|x,_| {
            if x==100 {[40,40,200,255]}else if x<160 {[200,40,40,255]}else{[40,160,40,255]}
        }));
        let source=RegionSource::Scene {snapshot:document.snapshot(),scope:SceneScope::Raw(placement::target(&document))};
        let renderer=|| {
            let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
            test_support::submit_ready(&mut r,test_support::packet(document.scene(),extent)).unwrap();
            r.set_refine_chunk(Some(1_048_576.));
            r.prepare_regions(Some(&RegionPreparation {source:source.clone(),reference_count:None,paper:None,tolerance:0.,refinement:Default::default(),enclosed:false}));
            test_support::submit_settled(&mut r,test_support::packet(document.scene(),extent));
            r
        };
        let refinement=RegionRefinement {close_gaps:true,edges:layer_render::RegionEdges::LineMiddle,smooth_edges:false};
        let query=|request_id,position,fill:bool|RegionRequest {request_id,position,refinement,fill:fill.then(Default::default),..reference_query(source.clone())};
        let mut r=renderer();
        for (id,position) in [[32,32],[200,64],[64,100]].into_iter().enumerate() {test_support::receive_request(&mut r,query(id as u64,position,false));}
        let result=test_support::receive_request(&mut r,query(3,[100,64],true));
        let expected=test_support::receive_request(&mut renderer(),query(3,[100,64],true));
        assert_ne!(expected.pixels.bounds(),[0;4]);
        let gaps=|result:&layer_render::RegionResult|result.gaps.as_ref().map(|gaps|(gaps.active,gaps.line_bounded,gaps.seals.len()));
        assert_eq!(result.pixels.bounds(),expected.pixels.bounds(),"a Fill on the thin line flooded the last wand tap's colour instead of its own");
        assert!(result.pixels.words()==expected.pixels.words() && gaps(&result)==gaps(&expected)
            && result.underfill.as_ref().map(|band|band.words())==expected.underfill.as_ref().map(|band|band.words()));
    }

    #[test]
    fn a_tap_floods_in_chunks_of_the_chunk_time_with_the_same_result() {
        let extent=[2048,1024];
        let mut document=layer_core::Document::new(layer_core::authored::PortableId::random(),extent[0],extent[1],
            layer_core::DocumentNames {paint:"Lines".into(),paper:"Paper".into()});
        placement::set_source(&mut document,layer_core::color::source::rgba8_source(extent,|x,y| {
            let ink=x%128<2 && (y%128).abs_diff(64)>2 || y%128<2 && (x%128).abs_diff(64)>2;
            [0,0,0,if ink {255}else{0}]
        }));
        let source=RegionSource::Scene {snapshot:document.snapshot(),scope:SceneScope::Raw(placement::target(&document))};
        let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        test_support::submit_ready(&mut r,test_support::packet(document.scene(),extent)).unwrap();
        r.set_refine_chunk(Some(1e12));
        r.prepare_regions(Some(&RegionPreparation {source:source.clone(),reference_count:None,paper:None,tolerance:0.,refinement:Default::default(),enclosed:false}));
        test_support::submit_settled(&mut r,test_support::packet(document.scene(),extent));
        let refinement=RegionRefinement {close_gaps:true,edges:layer_render::RegionEdges::LineMiddle,smooth_edges:false};
        let query=|request_id|RegionRequest {request_id,position:[200,200],refinement,..reference_query(source.clone())};
        let expected=test_support::receive_request(&mut r,query(1));
        single_pieces(&mut r);
        assert!(r.request_region(query(2).into()).unwrap());
        let mut planned=None;
        let result=loop {
            single_pieces(&mut r);
            let output=r.take_region();
            if planned.is_none() && let Some(running)=r.regions.as_ref().and_then(|regions|regions.running.as_ref()) {planned=Some(running.flood.planned());}
            if let Some(result)=output {break test_support::mask_result(result.unwrap());}
            std::thread::yield_now();
        };
        let planned=planned.unwrap();
        assert!(planned.len()>=2,"a 2 MP flood took {} submissions",planned.len());
        assert!(planned.iter().all(|&spent|spent<=flood::CHUNK_NANOSECONDS),"a flood submission planned {planned:?} ns");
        assert_eq!(result.pixels.bounds(),expected.pixels.bounds());
        assert!(result.pixels.words()==expected.pixels.words() && result.underfill.as_ref().map(|band|band.words())==expected.underfill.as_ref().map(|band|band.words()));
    }

    #[test]
    fn region_pieces_grow_while_submissions_finish_within_8_ms_and_drop_to_one_while_each_takes_20_ms() {
        let held=Arc::new(Mutex::new(Pace::default()));
        let in_flight:Vec<_>=(0..2).map(|_|InFlight::new(&held,0.)).collect();
        {let held=held.lock().unwrap();assert_eq!((held.in_flight,held.pieces),(2,1));}
        drop(in_flight);
        assert_eq!(held.lock().unwrap().in_flight,0);
        let start=web_time::Instant::now();
        let at=|milliseconds|start+std::time::Duration::from_millis(milliseconds);
        let mut pace=Pace::default();
        let instant:Vec<_>=(0..10).map(|submitted|{pace.complete(at(submitted),at(submitted),0.);pace.pieces}).collect();
        assert_eq!(instant,[2,4,8,16,32,64,128,256,256,256]);
        pace.complete(at(10),at(20),0.);pace.complete(at(10),at(30),0.);
        assert_eq!(pace.pieces,MAX_PIECES,"two 10 ms submissions in flight together count 10 ms each");
        let slow:Vec<_>=(1..=10).map(|completion|{pace.complete(at(30),at(30+20*completion),0.);pace.pieces}).collect();
        assert_eq!(slow,[128,64,32,16,8,4,2,1,1,1]);
    }

    #[test]
    fn a_tap_cancelled_with_a_flood_chunk_in_flight_leaves_no_work_or_lease_behind() {
        let extent=[2048,1024];
        let mut document=layer_core::Document::new(layer_core::authored::PortableId::random(),extent[0],extent[1],
            layer_core::DocumentNames {paint:"Photo".into(),paper:"Paper".into()});
        placement::set_source(&mut document,layer_core::color::source::rgba8_source(extent,|x,y| {
            let line=x%128<2 && (y%128).abs_diff(64)>2 || y%128<2 && (x%128).abs_diff(64)>2;
            if line {[20,20,20,255]}else{[(x/8) as u8,(y/8) as u8,160,255]}
        }));
        let source=RegionSource::Scene {snapshot:document.snapshot(),scope:SceneScope::Raw(placement::target(&document))};
        let renderer=|| {
            let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
            test_support::submit_ready(&mut r,test_support::packet(document.scene(),extent)).unwrap();
            r.set_refine_chunk(Some(1e12));
            r.prepare_regions(Some(&RegionPreparation {source:source.clone(),reference_count:None,paper:None,tolerance:0.,refinement:Default::default(),enclosed:false}));
            test_support::submit_settled(&mut r,test_support::packet(document.scene(),extent));
            r
        };
        let refinement=RegionRefinement {close_gaps:true,edges:layer_render::RegionEdges::LineMiddle,smooth_edges:false};
        let query=|request_id,position|RegionRequest {request_id,position,refinement,tolerance:0.1,..reference_query(source.clone())};
        let mut r=renderer();
        single_pieces(&mut r);
        assert!(r.request_region(query(1,[200,200]).into()).unwrap());
        let deadline=std::time::Instant::now()+READBACK_TIMEOUT;
        while !r.regions.as_ref().is_some_and(|regions|regions.running.as_ref().is_some_and(|running|!running.flood.is_empty()) && regions.pace.lock().unwrap().in_flight>0) {
            single_pieces(&mut r);
            assert!(r.take_region().is_none(),"the tap finished before its flood had a chunk in flight");
            assert!(std::time::Instant::now()<deadline,"no flood chunks went in flight");
        }
        r.cancel_region();
        test_support::complete(&r);
        assert!(!r.region_pending() && r.take_region().is_none());
        assert_eq!(r.source_tiles.borrow().leased_bytes(),0);
        let result=test_support::receive_request(&mut r,query(2,[1000,700]));
        let expected=test_support::receive_request(&mut renderer(),query(2,[1000,700]));
        assert_eq!((result.pixels.bounds(),result.pixels.words()),(expected.pixels.bounds(),expected.pixels.words()));
        assert_eq!(r.source_tiles.borrow().leased_bytes(),0);
    }

    #[test]
    fn cold_reference_classification_prepares_source_decodes_by_batch() {
        use layer_core::raster::{RasterData,RasterPlane,RasterRevision,RasterTile,TileBlob,TileKey};
        let extent=[PAGE_SIZE*8,PAGE_SIZE*4];let pages=32usize;let mut counts=Vec::new();
        for native in [false,true] {
            let image=layer_core::color::source::rgba8_source(extent,|x,y|[(x/PAGE_SIZE+1)as u8,(y/PAGE_SIZE+1)as u8,37,255]);
            assert_eq!(image.tiles.len(),pages);
            let mut artwork=layer_core::Artwork::new(extent).unwrap();
            let (owner,target)=test_support::add_paint(&mut artwork,"Cold reference",extent);
            let SourceTarget::Paint(handle)=target else {unreachable!()};
            if native {
                let (_,second)=test_support::add_paint(&mut artwork,"Fill target",extent);
                for (index,target) in [target,second].into_iter().enumerate() {
                    let SourceTarget::Paint(handle)=target else {unreachable!()};
                    let descriptor=layer_core::color::DocumentColor::default().paint_descriptor();
                    let tiles=image.tiles.keys().map(|&coordinate| {
                        let bytes=[coordinate[0]as u8+1,coordinate[1]as u8+1,137+index as u8,255].repeat((PAGE_SIZE*PAGE_SIZE)as usize);
                        (TileKey {plane:RasterPlane::Color,coordinate},RasterTile::backed(TileBlob::encode(descriptor,&bytes).unwrap()))
                    }).collect();
                    artwork.paint.get_mut(handle).unwrap().raster=RasterRevision::backed(RasterData {tiles,..Default::default()});
                }
                assert!(artwork.paint.iter().all(|(_,_,paint)|paint.base.is_none()));
            }else {artwork.paint.get_mut(handle).unwrap().base=Some(layer_core::authored::PaintBase::new(image.clone().into()));}
            let document=layer_core::Document::from_artwork(artwork).unwrap();
            let mut r=crate::memory::memory_tests::renderer_for_restore(&document);
            r.ensure_document_metadata(extent,document.scene()).unwrap();
            r.artwork_frame=Some(Arc::new(crate::artwork::Frame::new(test_support::packet(document.scene(),extent))));
            if native {for target in document.scene().targets() {
                let data=document.scene().raster(target).unwrap().try_data().unwrap().unwrap();
                r.publish_cold_raster(target,&data).unwrap();
            }}
            assert!(r.paint_layers.iter().all(|layer|layer.pages.is_empty()));
            if native {
                assert_eq!(document.scene().targets().count(),2);
                for target in document.scene().targets() {for &coordinate in image.tiles.keys() {
                    let blob=r.native_color_tile(target,coordinate).unwrap().expect("cold native colour tile");
                    let space=r.document_color().space;
                    assert!(r.source_tiles.borrow().prepared_raster_any_view(&blob,space,space).is_none());
                }}
            }else {assert!(image.tiles.keys().all(|&coordinate|r.source_tiles.borrow().prepared_view(&image,coordinate).is_none()));}
            assert!(r.moving_decode.is_none());
            let before=r.device.source_samples.stats();
            let source=RegionSource::reference(document.snapshot(),owner).unwrap();
            let request=reference_query(source);r.set_refine_chunk(Some(1.));
            let mut regions=r.regions.take().unwrap();
            pollster::block_on(crate::compile::Needs::capture_scene(&r,document.scene(),false).prepare(&r.compilation)).unwrap();
            pollster::block_on(r.compilation.prepare_all(regions.raw.pipelines())).unwrap();
            pollster::block_on(r.compilation.prepare_all([&r.scene_pipelines.source.pipeline])).unwrap();
            let mut calls=0;let mut defers=0;
            for call in 1..=pages+4 {
                test_support::settle_decodes(&mut r);
                let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
                r.drain_image_decodes(&mut encoder).unwrap();
                let result=regions.build_cache(&mut r,&request,false,&mut encoder,None,false,(crate::residency::Class::Visible,frame_demand::Allowance::Fresh));
                assert!(matches!(result,Ok(())|Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_))),"{result:?}");
                r.uploads.finish(&encoder);encoder.submit(&r.queue);test_support::complete(&r);
                if regions.cache.as_ref().unwrap().classified {calls=call;break;}
                defers+=1;
            }
            let decode_misses=r.device.source_samples.stats().misses-before.misses;
            assert!(calls>0,"classification did not finish: native={native}, pages={pages}, defers={defers}, decode_misses={decode_misses}");
            assert!(!regions.cache.as_ref().unwrap().ready);
            assert!(decode_misses>=pages as u64,"native={native}, cold pages={pages}, decode_misses={decode_misses}");
            r.regions=Some(regions);counts.push((native,calls,defers,decode_misses));
        }
        assert!(counts.iter().all(|(_,calls,_,_)|*calls<=2*pages.div_ceil(CLASSIFIED_TILES)),"native, classification calls, defers, decode misses: {counts:?}");
    }

    #[test]
    fn reference_dirty_pages_keep_the_cache_with_unchanged_paper() {
        let (mut r,source)=prepared_reference();
        let RegionSource::Scene {snapshot,scope:SceneScope::Raw(target)}=source else {unreachable!()};
        assert!(snapshot.view().order().iter().any(|&id|layer_core::paper::is_paper_layer(snapshot.view(),id)));
        let mask=r.regions.as_ref().unwrap().cache.as_ref().unwrap().mask.clone();
        let mut next=snapshot.clone();
        let next_mut=std::sync::Arc::make_mut(&mut next);
        let SourceTarget::Paint(paint)=target else {unreachable!()};
        next_mut.artwork.paint.get_mut(paint).unwrap().raster=layer_core::raster::RasterRevision::pending();
        next_mut.revision+=1;
        r.prepare_regions(Some(&layer_render::RegionPreparation {
            source:RegionSource::Scene {snapshot:next.clone(),scope:SceneScope::Raw(target)},
            reference_count:None,paper:None,tolerance:0.,refinement:Default::default(),enclosed:false,
        }));
        let regions=r.regions.as_mut().unwrap();
        regions.changed(test_support::packet(next.view(),[64;2]),&[(target,PixelRect::new(16,16,32,32))]);
        let cache=regions.cache.as_ref().expect("unchanged Paper must not discard reference analysis");
        assert_eq!(cache.mask,mask);assert!(!cache.ready);
        assert_eq!(cache.dirty[&target],std::collections::BTreeSet::from([[0;2]]));
    }

    #[test]
    fn fill_operation_and_clear_layer_preserve_retained_region_cache() {
        let extent=[512,256];
        let mut document=layer_core::Document::new(layer_core::authored::PortableId::random(),extent[0],extent[1],
            layer_core::DocumentNames {paint:"Photo".into(),paper:"Paper".into()});
        placement::set_source(&mut document,layer_core::color::source::rgba8_source(extent,|x,_| {
            if x<256 {[200,40,40,255]}else{[40,40,200,255]}
        }));
        let photo=placement::target(&document);
        let paint=layer_core::RecordChange::insert(&document.artwork.paint,layer_core::authored::PaintSource {
            domain:extent,raster:Default::default(),base:None,operations:Arc::default(),
        });
        let top_handle=paint.handle;
        let top=SourceTarget::Paint(top_handle);
        let occurrence=layer_core::RecordChange::insert(&document.artwork.occurrences,
            layer_core::authored::Occurrence::new(layer_core::authored::OccurrenceContent::Paint(top_handle),"Fill"));
        let root=document.composition().result;
        let mut stack=document.artwork.stacks.get(root).unwrap().clone();
        stack.entries.insert(0,occurrence.handle);
        document.apply(layer_core::Edit::Batch(vec![
            layer_core::Edit::Paint(paint),
            layer_core::Edit::Occurrence(occurrence),
            layer_core::Edit::Stack(layer_core::RecordChange::replace(&document.artwork.stacks,root,Some(stack)).unwrap()),
        ])).unwrap();
        let r=WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        let mut engine=layer_engine::CanvasEngine::new(r,document,layer_engine::input_queue(8).1,
            test_support::view(extent),layer_engine::ViewTransform::IDENTITY).unwrap();
        test_support::flush_engine(&mut engine);
        let prepare=|engine:&mut layer_engine::CanvasEngine<WgpuRasterizer>| {
            let source=RegionSource::Scene {snapshot:engine.document().snapshot(),scope:SceneScope::All};
            engine.backend_mut().prepare_regions(Some(&RegionPreparation {
                source:source.clone(),reference_count:None,paper:None,tolerance:0.1,refinement:Default::default(),enclosed:false,
            }));
            source
        };
        let source=prepare(&mut engine);
        test_support::receive_request(engine.backend_mut(),RegionRequest {
            request_id:1,position:[128,128],tolerance:0.1,source,..reference_query(RegionSource::Composite)
        });
        let mask_before={
            let cache=engine.backend().regions.as_ref().unwrap().cache.as_ref().unwrap();
            assert!(cache.ready);
            assert!(cache.sampling==region_sources::Sampling::Retained);
            cache.mask.clone()
        };
        let mut coverage=layer_core::CoverageSnapshot::reveal_all(engine.document().artwork.coverage.next_handle(),extent,[0;2]);
        coverage.source.default_coverage=0.;
        coverage.selection=Some(layer_core::Selection::polygon(vec![
            layer_core::Point {x:64.,y:64.},layer_core::Point {x:192.,y:64.},
            layer_core::Point {x:192.,y:192.},layer_core::Point {x:64.,y:192.},
        ]).unwrap());
        let operation=layer_core::RasterOperation {
            placement:layer_core::Affine::IDENTITY,coverage,
            kind:layer_core::RasterOperationKind::Fill {color:[1.,1.,1.,1.],texture:Default::default(),alpha_locked:false,edges:None,underfill:None},
        };
        engine.append_raster_operation(top,operation).unwrap();
        assert!(!engine.document().target_operations(top).unwrap().is_empty());
        prepare(&mut engine);
        test_support::flush_engine(&mut engine);
        test_support::complete(engine.backend());
        engine.render_frame().unwrap();
        {
            let cache=engine.backend().regions.as_ref().unwrap().cache.as_ref().expect("fill commit must keep retained cache");
            assert!(cache.sampling==region_sources::Sampling::Retained,"fill commit reset retained cache to non-retained sampling");
            assert_eq!(cache.mask,mask_before,"fill commit discarded cached classification mask");
        }
        let mut cleared=engine.document().artwork.paint.get(top_handle).unwrap().clone();
        cleared.raster=Default::default();cleared.operations=Arc::default();cleared.base=None;
        engine.apply_edit(layer_core::Edit::Paint(layer_core::RecordChange::replace(&engine.document().artwork.paint,top_handle,Some(cleared)).unwrap())).unwrap();
        prepare(&mut engine);
        test_support::flush_engine(&mut engine);
        test_support::complete(engine.backend());
        engine.render_frame().unwrap();
        {
            let cache=engine.backend().regions.as_ref().unwrap().cache.as_ref().expect("clear layer must keep retained cache");
            assert!(cache.sampling==region_sources::Sampling::Retained,"clear layer reset retained cache to non-retained sampling");
            assert_eq!(cache.mask,mask_before,"clear layer discarded cached classification mask");
        }
        test_support::wait_until("retained region cache must settle",|| {
            engine.render_frame().unwrap();
            test_support::complete(engine.backend());
            if engine.backend().regions.as_ref().unwrap().cache.as_ref().is_some_and(|c|c.ready) {Ok(())} else {Err(())}
        });
        {
            let cache=engine.backend().regions.as_ref().unwrap().cache.as_ref().unwrap();
            assert!(cache.sampling==region_sources::Sampling::Retained);
            assert_eq!(cache.mask,mask_before);
        }
        let SourceTarget::Paint(photo_handle)=photo else {unreachable!()};
        let mut cleared_photo=engine.document().artwork.paint.get(photo_handle).unwrap().clone();
        cleared_photo.raster=Default::default();cleared_photo.operations=Arc::default();cleared_photo.base=None;
        engine.apply_edit(layer_core::Edit::Paint(layer_core::RecordChange::replace(&engine.document().artwork.paint,photo_handle,Some(cleared_photo)).unwrap())).unwrap();
        prepare(&mut engine);
        test_support::flush_engine(&mut engine);
        test_support::complete(engine.backend());
        engine.render_frame().unwrap();
        let cache=engine.backend().regions.as_ref().unwrap().cache.as_ref().unwrap();
        assert!(cache.sampling==region_sources::Sampling::Transparent,"clearing a paint base must invalidate the retained cache");
    }

    #[test]
    fn damage_only_defers_reclassify_while_lines_are_building() {
        let (mut r,source)=prepared_reference();
        let RegionSource::Scene {snapshot,scope:SceneScope::Raw(target)}=source else {unreachable!()};
        let mut next=snapshot.clone();
        let next_mut=std::sync::Arc::make_mut(&mut next);
        let SourceTarget::Paint(paint)=target else {unreachable!()};
        next_mut.artwork.paint.get_mut(paint).unwrap().raster=layer_core::raster::RasterRevision::pending();
        next_mut.revision+=1;
        r.prepare_regions(Some(&RegionPreparation {
            source:RegionSource::Scene {snapshot:next.clone(),scope:SceneScope::Raw(target)},
            reference_count:None,paper:None,tolerance:0.,refinement:Default::default(),enclosed:false,
        }));
        {
            let regions=r.regions.as_mut().unwrap();
            regions.changed(test_support::packet(next.view(),[64;2]),&[(target,PixelRect::new(16,16,32,32))]);
            let cache=regions.cache.as_ref().unwrap();
            assert!(!cache.reclassify,"damage without an active line build must not defer reclassification");
            assert!(!cache.classified,"damage without an active line build must clear classified immediately");
        }
        let (mut r,source)=prepared_reference();
        let RegionSource::Scene {snapshot,scope:SceneScope::Raw(target)}=source else {unreachable!()};
        let _held=hold_reference(&mut r);
        let regions=r.regions.as_mut().unwrap();
        regions.changed(test_support::packet(snapshot.view(),[64;2]),&[(target,PixelRect::new(16,16,32,32))]);
        let cache=regions.cache.as_ref().unwrap();
        assert!(cache.reclassify,"damage during an active line build must defer reclassification");
        assert!(cache.classified,"damage during an active line build must keep classified until the build yields");
    }

    #[test]
    fn scoped_snap_fallback_to_full_lines_completes_without_retrying_forever() {
        let extent=[384,256];
        let mut document=layer_core::Document::new(layer_core::authored::PortableId::random(),extent[0],extent[1],
            layer_core::DocumentNames {paint:"Photo".into(),paper:"Paper".into()});
        placement::set_source(&mut document,layer_core::color::source::rgba8_source(extent,|x,y| {
            let barrier=y==129;
            let bump=y==128 && (124..=132).contains(&x);
            let cap=(123..=126).contains(&y) && (124..=132).contains(&x);
            let ends=y==127 && ((90..=122).contains(&x) || (134..=166).contains(&x));
            if barrier || bump || cap || ends {[20,20,20,255]}else{[200,40,40,255]}
        }));
        let source=RegionSource::Scene {snapshot:document.snapshot(),scope:SceneScope::Raw(placement::target(&document))};
        let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        test_support::submit_ready(&mut r,test_support::packet(document.scene(),extent)).unwrap();
        r.set_refine_chunk(Some(1_048_576.));
        r.prepare_regions(Some(&RegionPreparation {source:source.clone(),reference_count:None,paper:None,tolerance:0.1,refinement:Default::default(),enclosed:false}));
        test_support::submit_settled(&mut r,test_support::packet(document.scene(),extent));
        let refinement=RegionRefinement {close_gaps:true,edges:layer_render::RegionEdges::LineMiddle,smooth_edges:false};
        let query=|request_id,position|RegionRequest {request_id,position,tolerance:0.1,refinement,..reference_query(source.clone())};
        test_support::receive_request(&mut r,query(1,[40,40]));
        assert!(!r.regions.as_ref().unwrap().flood.lines_full());
        assert!(r.request_region(query(2,[128,127]).into()).unwrap());
        let mut saw_full=false;
        let mut result=None;
        for _ in 0..400 {
            if let Some(done)=r.take_region() {result=Some(done.unwrap());break;}
            saw_full|=r.regions.as_ref().is_some_and(|regions|matches!(regions.scope,Some((2,Scope::Full))));
            test_support::complete(&r);
        }
        assert!(saw_full,"the test setup must trigger Scope::Full fallback from scope_snap");
        let RegionOutput::Mask(mask)=result.expect("Scope::Full retry after scope_snap must complete instead of spinning") else {panic!("expected region mask")};
        assert!(mask.pixels.bounds()[3]>130,"snapped flood must reach the bottom half");
    }

    #[test]
    fn background_cache_prepares_query_recipes_before_becoming_idle() {
        let (mut r,source)=prepared_reference();
        let RegionSource::Scene {snapshot,..}=&source else {unreachable!()};
        r.regions=None;
        r.startup=Some(startup::Startup::new(r.compilation.clone()).unwrap());
        r.shader_idle(true,true);
        r.prepare_regions(Some(&RegionPreparation {source:source.clone(),reference_count:None,paper:None,tolerance:0.,refinement:Default::default(),enclosed:false}));
        test_support::submit_settled(&mut r,test_support::packet(snapshot.view(),[64;2]));
        assert!(r.regions.as_ref().unwrap().cache.as_ref().unwrap().ready);
        assert!(r.regions.as_ref().unwrap().flood.prepare(&r.startup.as_ref().unwrap().compiler,Default::default(),false,true,startup::OTHER));
        assert_eq!(r.startup.as_ref().unwrap().compiler.pending(),0);
        let result=test_support::receive_request(&mut r,reference_query(source));
        check_reference(&result);
    }

    fn hold_reference(r: &mut WgpuRasterizer) -> crate::submission::CommandEncoder {
        r.set_refine_chunk(Some(64.));
        let mut regions = r.regions.take().unwrap();
        assert!(regions.cache.as_ref().unwrap().ready);
        regions.cache.as_mut().unwrap().ready = false;
        regions.flood.cancel_lines();
        let mut held = crate::submission::CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: Some("held region chunk") });
        regions.prewarm(r, &mut held, &mut test_support::work(false)).unwrap();
        assert!(held.has_work());
        assert!(regions.background_pending());
        r.regions = Some(regions);
        held
    }

    fn check_reference(result: &RegionResult) {
        assert_eq!((result.request_id, result.placement, result.pixels.extent(), result.pixels.bounds()),
            (91, layer_core::Affine::IDENTITY, [64, 64], [13, 13, 51, 51]));
        assert_eq!(result.pixels.pixels_per_word(), 8);
        for y in 0..64 { for x in 0..64 {
            let actual = (result.pixels.words()[(y * 8 + x / 8) as usize] >> (x % 8 * 4)) & 15;
            assert_eq!(actual, if (13..51).contains(&x) && (13..51).contains(&y) { 4 } else { 0 }, "{x},{y}");
        }}
    }

    #[test]
    fn held_cache_publication_waits_for_its_owner_and_rebuilds_after_discard() {
        let (mut r,source)=prepared_reference();r.set_refine_chunk(Some(1e12));
        {let regions=r.regions.as_mut().unwrap();regions.cache.as_mut().unwrap().ready=false;regions.flood.cancel_lines();}
        let mut held=crate::submission::CommandEncoder::new(&r.device,&Default::default());
        test_support::query_ready(&mut r,&mut held,|r,encoder| {
            let mut regions=r.regions.take().unwrap();
            let result=regions.prewarm(r,encoder,&mut test_support::work(false));
            let ready=regions.cache.as_ref().unwrap().ready;r.regions=Some(regions);result?;
            if ready {Ok(())}else{Err(GpuRasterError::NotReady)}
        });
        assert!(r.regions.as_ref().unwrap().cache.as_ref().unwrap().pending());
        let unrelated=crate::submission::CommandEncoder::new(&r.device,&Default::default());
        unrelated.submit(&r.queue);
        assert!(r.regions.as_ref().unwrap().cache.as_ref().unwrap().pending());
        assert!(r.request_region(reference_query(source).into()).unwrap());
        assert!(r.regions.as_ref().unwrap().waiting.is_some());assert!(r.take_region().is_none());
        drop(held);
        let result=test_support::prepare_raster(&mut r,|r|r.take_region().unwrap_or(Err(GpuRasterError::NotReady))).unwrap();
        let RegionOutput::Mask(result)=result else {panic!("expected region mask")};
        check_reference(&result);
    }
    #[test]
    fn a_tap_waiting_for_its_line_recipes_submits_nothing_and_asks_for_no_frame_until_they_compile() {
        let (document,source)=reference_document();
        let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        test_support::submit_settled(&mut r,test_support::packet(document.scene(),[64;2]));
        r.set_refine_chunk(Some(1_048_576.));
        r.set_preparation_wake(Arc::new(||{}));
        pollster::block_on(r.compilation.prepare_all(r.regions.as_ref().unwrap().raw.pipelines())).unwrap();
        let held=r.compilation.batch();
        assert!(r.request_region(reference_query(source).into()).unwrap());
        let deadline=std::time::Instant::now()+READBACK_TIMEOUT;
        while !r.regions.as_ref().unwrap().cache.as_ref().is_some_and(|cache|cache.classified) {
            assert!(r.take_region().is_none());test_support::complete(&r);
            assert!(std::time::Instant::now()<deadline,"the tap must classify its reference while its line recipes wait");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        test_support::complete(&r);
        let before=test_support::PassCounts::snapshot();
        for _ in 0..8 {assert!(r.take_region().is_none());test_support::complete(&r);}
        assert_eq!(test_support::PassCounts::snapshot().delta(before).submissions,0,"a tap whose line recipes are still compiling submitted work");
        assert!(r.frame_demand()!=layer_render::FrameDemand::Work,"a tap waiting on its line recipes asked for frames: {:?}",r.outstanding_terms());
        drop(held);
        let result=test_support::prepare_raster(&mut r,|r|r.take_region().unwrap_or(Err(GpuRasterError::NotReady))).unwrap();
        check_reference(&test_support::mask_result(result));
    }
    #[test]
    fn a_tap_refused_room_for_its_source_searches_once_and_ends_with_one_memory_refusal() {
        let (mut document,_)=reference_document();
        placement::occurrence_mut(&mut document).visible=false;
        let source=RegionSource::Source(placement::target(&document));
        let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        test_support::submit_settled(&mut r,test_support::packet(document.scene(),[64;2]));
        r.set_refine_chunk(Some(1_048_576.));
        r.set_preparation_wake(Arc::new(||{}));
        let regions=r.regions.as_ref().unwrap();
        let recipes:Vec<_>=regions.raw.pipelines().chain(regions.flood.request_pipelines(Default::default(),false,true,true))
            .chain(regions.flood.cache_pipelines()).cloned().collect();
        pollster::block_on(r.compilation.prepare_all(recipes.iter())).unwrap();
        r.scene_tiers.display.set_limit(0,0);
        let before=test_support::PassCounts::snapshot();
        assert!(r.request_region(reference_query(source).into()).unwrap());
        let deadline=std::time::Instant::now()+READBACK_TIMEOUT;
        let mut results=Vec::new();
        while results.is_empty() && std::time::Instant::now()<deadline {
            results.extend(r.take_region());test_support::complete(&r);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        for _ in 0..8 {results.extend(r.take_region());test_support::complete(&r);}
        let scans=test_support::PassCounts::snapshot().delta(before).room_scans;
        assert_eq!(scans,1,"a tap refused room for its source searched for room {scans} times");
        assert!(matches!(results.as_slice(),[Err(error)] if <WgpuRasterizer as CanvasRenderer>::is_memory_refusal(error)),
            "a tap that still has no room after its one search ends once with a memory refusal: {results:?}");
        assert!(!r.region_pending() && r.frame_demand()!=layer_render::FrameDemand::Work,"an ended tap leaves nothing to do: {:?}",r.outstanding_terms());
    }
    #[test]
    fn a_selected_wand_requests_its_tap_recipes_and_its_prewarm_sleeps_while_they_compile() {
        let (document,source)=reference_document();
        let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        test_support::submit_settled(&mut r,test_support::packet(document.scene(),[64;2]));
        let held=r.compilation.batch();
        let preparation=RegionPreparation {source:source.clone(),reference_count:None,paper:None,tolerance:0.,refinement:Default::default(),enclosed:false};
        r.prepare_regions(Some(&preparation));
        let regions=r.regions.as_ref().unwrap();
        assert!(regions.raw.pipelines().chain(regions.flood.request_pipelines(preparation.refinement,false,true,true))
            .all(|recipe|crate::compile::tests::requested(&r.compilation,recipe,startup::OTHER)),"selecting the Wand must request the recipes its tap needs");
        r.set_preparation_wake(Arc::new(||{}));
        let frame=r.artwork_frame.clone().unwrap();
        let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
        r.prefetch_regions(&frame,&mut encoder,&mut test_support::work(false)).unwrap();
        assert!(!encoder.has_work());
        assert!(r.frame_demand()!=layer_render::FrameDemand::Work,"a prewarm waiting on its recipes asked for frames: {:?}",r.outstanding_terms());
        drop((encoder,held));
        test_support::submit_settled(&mut r,test_support::packet(document.scene(),[64;2]));
        assert!(!r.regions.as_ref().unwrap().background_pending());
        check_reference(&test_support::receive_request(&mut r,reference_query(source)));
    }
    #[test]
    fn busy_region_chunks_keep_their_encoder_until_submission() {
        let (mut r, source) = prepared_reference();
        let held = hold_reference(&mut r);
        let mut regions = r.regions.take().unwrap();
        let mut idle = crate::submission::CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: Some("busy region poll") });
        regions.prewarm(&mut r, &mut idle, &mut test_support::work(false)).unwrap();
        assert!(!idle.has_work());
        r.regions = Some(regions);
        let unrelated=crate::submission::CommandEncoder::new(&r.device,&Default::default());
        unrelated.submit(&r.queue);
        assert!(!r.regions.as_mut().unwrap().flood.lines_ready(true).unwrap());
        assert!(r.request_region(reference_query(source).into()).unwrap());
        assert!(r.region_pending());
        assert!(r.regions.as_ref().unwrap().waiting.is_some());
        assert!(r.take_region().is_none());
        assert!(r.region_pending());
        held.submit(&r.queue);
        r.set_refine_chunk(Some(1_048_576.));
        let result = test_support::prepare_raster(&mut r, |r| r.take_region().unwrap_or(Err(GpuRasterError::NotReady))).unwrap();
        let RegionOutput::Mask(result)=result else {panic!("expected region mask")};
        check_reference(&result);
        assert!(!r.region_pending());
        r.prepare_regions(None);
    }
    #[test]
    fn a_tap_behind_a_line_cache_still_building_sleeps_on_that_build_until_it_lands() {
        let (mut r,source)=prepared_reference();
        let held=hold_reference(&mut r);
        assert!(r.request_region(reference_query(source).into()).unwrap());
        for _ in 0..4 {assert!(r.take_region().is_none());}
        let regions=r.regions.as_ref().unwrap();
        assert!(matches!(&regions.waiting,Some((_,frame_demand::UnitWait::Input(frame_demand::Producer::Gpu(build),_)))
            if regions.flood.lines_submission().is_some_and(|lines|lines.same(build))),"a tap behind its building line cache retries instead of waiting on that build");
        assert_eq!(r.regions_outstanding(),Some(frame_demand::Outstanding::Blocked(frame_demand::Input::Gpu)));
        assert!(!r.region_results_awaited(),"a tap asleep on its line build is counted as a result the next completion delivers");
        held.submit(&r.queue);
        r.set_refine_chunk(Some(1_048_576.));
        check_reference(&test_support::mask_result(test_support::prepare_raster(&mut r,|r|r.take_region().unwrap_or(Err(GpuRasterError::NotReady))).unwrap()));
        assert!(!r.region_pending());
    }

    #[test]
    fn tonal_interruption_keeps_partial_reference_input() {
        for partial in [false, true] {
            let (mut r, source) = prepared_reference();
            if partial {
                hold_reference(&mut r).submit(&r.queue);
                r.wait_idle().unwrap();
            }
            r.set_refine_chunk(Some(1_048_576.));
            let mut tonal = reference_query(RegionSource::Tonal(Box::new(TonalRequest { source: source.clone(), bands: vec![], invert: false, probe: None })));
            tonal.contiguous = false;
            tonal.refinement = Default::default();
            tonal.selection = Some(SelectionRefinement { resize: 0, mode: layer_core::SelectionMode::New, antialias: true,
                feather: 0., previous: None, source_to_document: layer_core::Affine::IDENTITY, keep_canvas_edges: false });
            test_support::receive_request(&mut r, tonal);
            check_reference(&test_support::receive_request(&mut r, reference_query(source)));
            r.prepare_regions(None);
        }
    }

    fn drive_region_by_worker_wake(r: &mut WgpuRasterizer, view: layer_render::ViewState, task: RegionTask) -> RegionOutput {
        let (signal, woken) = std::sync::mpsc::channel();
        r.set_preparation_wake(Arc::new(move || { let _ = signal.send(()); }));
        assert!(r.request_region(task).unwrap());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            r.poll_pending(view).unwrap();
            if let Some(output) = r.take_region() { return output.unwrap(); }
            if r.region_step_runnable() { continue; }
            assert_ne!(r.regions_outstanding(), Some(frame_demand::Outstanding::Runnable));
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            assert!(woken.recv_timeout(remaining).is_ok(), "region stalled without a wake");
        }
    }

    #[test]
    fn wand_region_completes_from_region_step_runnable_and_completion_wakes() {
        let (mut r, source) = prepared_reference();
        let view = test_support::view([64; 2]);
        r.set_refine_chunk(Some(1_048_576.));
        let RegionOutput::Mask(result) = drive_region_by_worker_wake(&mut r, view, reference_query(source).into()) else { panic!("expected mask") };
        check_reference(&result);
    }

    #[test]
    fn fill_region_completes_from_region_step_runnable_and_completion_wakes() {
        let extent = [128, 128];
        let mut document = layer_core::Document::new(
            layer_core::authored::PortableId::random(),
            extent[0],
            extent[1],
            layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
        );
        let target = placement::target(&document);
        placement::set_source(&mut document, layer_core::color::source::rgba8_source(extent, |x, _| {
            if x < 64 { [200, 40, 40, 255] } else { [40, 40, 200, 255] }
        }));
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let packet = test_support::packet(document.scene(), extent);
        let view = packet.view;
        test_support::submit_ready(&mut r, packet).unwrap();
        let request = RegionRequest {
            request_id: 41,
            position: [32, 64],
            fill: Some(layer_render::RegionFillQuery::default()),
            ..reference_query(RegionSource::Source(target))
        };
        let RegionOutput::Mask(result) = drive_region_by_worker_wake(
            &mut r,
            view,
            RegionTask::Fill { request, target, position: layer_core::Point { x: 32., y: 64. } },
        ) else { panic!("expected fill mask") };
        assert_eq!(result.request_id, 41);
        assert_ne!(result.pixels.bounds(), [0; 4]);
    }

    #[test]
    fn scoped_line_waits_sleep_on_their_gpu_submission() {
        let extent=[256,128];
        let mut document=layer_core::Document::new(layer_core::authored::PortableId::random(),extent[0],extent[1],
            layer_core::DocumentNames {paint:"Photo".into(),paper:"Paper".into()});
        placement::set_source(&mut document,layer_core::color::source::rgba8_source(extent,|x,y| {
            if (x+y)%37==0 {[20,20,20,255]}else if x<128 {[200,40,40,255]}else{[40,40,200,255]}
        }));
        let source=RegionSource::Scene {snapshot:document.snapshot(),scope:SceneScope::Raw(placement::target(&document))};
        let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        test_support::submit_ready(&mut r,test_support::packet(document.scene(),extent)).unwrap();
        r.set_refine_chunk(Some(1_048_576.));
        r.prepare_regions(Some(&RegionPreparation {source:source.clone(),reference_count:None,paper:None,tolerance:0.,refinement:Default::default(),enclosed:false}));
        test_support::submit_settled(&mut r,test_support::packet(document.scene(),extent));
        r.set_preparation_wake(Arc::new(||{}));
        let query=|request_id,position,contiguous|RegionRequest {request_id,position,contiguous,
            refinement:RegionRefinement {close_gaps:true,edges:layer_render::RegionEdges::Exact,smooth_edges:false},..reference_query(source.clone())};

        let (mut saw_known,mut saw_full)=(false,false);
        for req in [query(1,[64,64],true),query(2,[192,64],false)] {
            assert!(r.request_region(req.into()).unwrap());
            let mut check_wait=|r:&WgpuRasterizer| {
                let regions=r.regions.as_ref().unwrap();
                let Some((_,wait))=&regions.waiting else {return;};
                if !regions.flood.lines_building() {return;}
                match regions.scope.as_ref().map(|(_,scope)|scope) {
                    Some(Scope::Known(_))=>{
                        saw_known=true;
                        assert!(matches!(wait,frame_demand::UnitWait::Input(frame_demand::Producer::Gpu(build),_)
                            if regions.flood.lines_submission().is_some_and(|lines|lines.same(build))),"Scope::Known wait was {wait:?}");
                    },
                    Some(Scope::Full)=>{
                        saw_full=true;
                        assert!(matches!(wait,frame_demand::UnitWait::Input(frame_demand::Producer::Gpu(build),_)
                            if regions.flood.lines_submission().is_some_and(|lines|lines.same(build))),"Scope::Full wait was {wait:?}");
                    },
                    _=>(),
                }
            };
            check_wait(&r);
            let _=test_support::prepare_raster(&mut r,|r| {
                check_wait(r);
                r.take_region().unwrap_or(Err(GpuRasterError::NotReady))
            }).unwrap();
        }
        assert!(saw_known && saw_full,"missing scope observations: known={saw_known} full={saw_full}");

        let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        test_support::submit_ready(&mut r,test_support::packet(document.scene(),extent)).unwrap();
        r.set_refine_chunk(Some(1_048_576.));
        r.prepare_regions(Some(&RegionPreparation {source:source.clone(),reference_count:None,paper:None,tolerance:0.,refinement:Default::default(),enclosed:false}));
        test_support::submit_settled(&mut r,test_support::packet(document.scene(),extent));
        r.set_preparation_wake(Arc::new(||{}));
        let tap=query(3,[64,64],true);
        assert!(r.request_region(tap.clone().into()).unwrap());
        let deadline=std::time::Instant::now()+READBACK_TIMEOUT;
        while std::time::Instant::now()<deadline && !matches!(r.regions.as_ref().unwrap().scope,Some((_,Scope::Probe(..)))) {
            test_support::complete(&r);
            let mut regions=r.regions.take().unwrap();
            let (request,_)=regions.waiting.take().unwrap();
            regions.start(&mut r,request,frame_demand::Allowance::Fresh).unwrap();
            r.regions=Some(regions);
        }
        assert!(matches!(r.regions.as_ref().unwrap().scope,Some((_,Scope::Probe(..)))));
        let deadline=std::time::Instant::now()+READBACK_TIMEOUT;
        while std::time::Instant::now()<deadline {
            test_support::complete(&r);
            let mut regions=r.regions.take().unwrap();
            let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
            let classified=regions.raw.mask().unwrap();
            regions.awaiting=None;
            let outcome=regions.scope_lines(&mut r,&tap,&mut encoder,&classified);
            if matches!(regions.scope,Some((_,Scope::Known(_)))) {
                assert!(matches!(outcome,Err(GpuRasterError::NotReady)));
                assert!(encoder.has_work());
                let wait=regions.stopped(&GpuRasterError::NotReady,frame_demand::Allowance::Fresh);
                regions.waiting=Some((tap.clone(),wait));
                r.regions=Some(regions);
                assert_eq!(r.regions_outstanding(),Some(frame_demand::Outstanding::Blocked(frame_demand::Input::Gpu)));
                assert!(!r.region_results_awaited());
                assert_ne!(r.frame_demand(),layer_render::FrameDemand::Work);
                let before=test_support::PassCounts::snapshot();
                for _ in 0..4 {assert!(r.take_region().is_none());}
                assert_eq!(test_support::PassCounts::snapshot().delta(before).submissions,0);
                encoder.submit(&r.queue);
                break;
            }
            r.regions=Some(regions);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(matches!(r.regions.as_ref().unwrap().scope,Some((_,Scope::Known(_)))));
        let RegionOutput::Mask(result)=test_support::prepare_raster(&mut r,|r|r.take_region().unwrap_or(Err(GpuRasterError::NotReady))).unwrap() else {panic!("expected region mask")};
        assert_eq!(result.request_id,3);
        assert!(!r.region_pending());
    }

    #[test]
    fn clock_owner_8c_tonal_visible_fill_and_prepared_group_follow_shown_phase() {
        use layer_core::authored::{EffectApplication, Occurrence, OccurrenceContent, PaintBase, PortableId, RecordChange};
        use layer_core::{Document, EffectInstance, LayerBlend, Point, Selection};
        let extent = [64, 64];
        let build = |grouped: bool| {
            let mut doc = Document::new(PortableId::random(), extent[0], extent[1], layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
            for paper in doc.scene().constant_backdrop().to_vec() {
                doc.artwork.occurrences.get_mut(paper).unwrap().visible = false;
            }
            let paint_occ = doc.working.occurrence.unwrap();
            let OccurrenceContent::Paint(paint_h) = doc.scene().occurrence(paint_occ).unwrap().content else { unreachable!() };
            let source = layer_core::color::source::rgba8_source(extent, |x, y| {
                if ((x / 8) + (y / 8)).is_multiple_of(2) { [255, 255, 255, 255] } else { [0, 0, 0, 255] }
            });
            doc.artwork.paint.get_mut(paint_h).unwrap().base = Some(PaintBase::new(source.into()));
            let warp_prog = crate::tests::fixture("domain_warp").program();
            let mut warp_inst = EffectInstance::new(warp_prog);
            warp_inst.set("animate", layer_core::EffectValue::Toggle(true)).unwrap();
            warp_inst.set("time", layer_core::EffectValue::Number(0.)).unwrap();
            warp_inst.set("speed", layer_core::EffectValue::Number(1.)).unwrap();
            let eff = RecordChange::insert(&doc.artwork.effects, EffectApplication::new(warp_inst.program, warp_inst.values, extent));
            let warp_h = eff.handle;
            let occ = RecordChange::insert(&doc.artwork.occurrences, Occurrence::new(OccurrenceContent::Effect(warp_h), "Warp"));
            let warp_occ = occ.handle;
            let root_stack = doc.artwork.compositions.get(doc.artwork.root).unwrap().result;
            let mut entries = doc.artwork.stacks.get(root_stack).unwrap().clone();
            entries.entries.insert(0, warp_occ);
            doc.apply(layer_core::Edit::Batch(vec![
                layer_core::Edit::Effect(eff),
                layer_core::Edit::Occurrence(occ),
                layer_core::Edit::Stack(RecordChange::replace(&doc.artwork.stacks, root_stack, Some(entries)).unwrap()),
            ])).unwrap();
            let group_occ = if grouped {
                let edit = doc.group_layers_edit(&[warp_occ, paint_occ], LayerBlend::Normal, "Group").unwrap();
                doc.apply(edit).unwrap();
                Some(doc.scene().parent(paint_occ).unwrap())
            } else {
                None
            };
            let doc = Document::from_artwork(doc.artwork).unwrap();
            let renderer = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
            let (_input, consumer) = layer_engine::input_queue(8);
            let engine = layer_engine::CanvasEngine::new(renderer, doc, consumer, test_support::view(extent), layer_engine::ViewTransform::IDENTITY).unwrap();
            (engine, paint_h, warp_h, group_occ)
        };
        let set_speed = |engine: &mut layer_engine::CanvasEngine<WgpuRasterizer>, warp_h, speed: f32| {
            let mut app = engine.document().artwork.effects.get(warp_h).unwrap().clone();
            let mut inst = EffectInstance { program: app.program.clone(), values: app.values.clone() };
            inst.set("speed", layer_core::EffectValue::Number(speed)).unwrap();
            app.values = inst.values;
            let edit = layer_core::Edit::Effect(RecordChange::replace(&engine.document().artwork.effects, warp_h, Some(app)).unwrap());
            engine.apply_edit(edit).unwrap();
        };

        let render_ready = |engine: &mut layer_engine::CanvasEngine<WgpuRasterizer>, ts: u64| {
            let before = engine.metrics().frames;
            let deadline = std::time::Instant::now() + READBACK_TIMEOUT;
            while engine.metrics().frames == before {
                engine.render_frame_at(ts).unwrap();
                assert!(std::time::Instant::now() < deadline, "frame at {ts} did not submit");
                if engine.metrics().frames == before {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
            engine.backend_mut().wait_idle().unwrap();
        };

        let (mut engine, paint_h, warp_h, _) = build(false);
        render_ready(&mut engine, 1_000_000_000);
        let px_0 = engine.backend_mut().readback_srgb_rgba8().unwrap();
        render_ready(&mut engine, 3_500_000_000);
        set_speed(&mut engine, warp_h, 0.);
        render_ready(&mut engine, 3_500_000_000);
        render_ready(&mut engine, 6_000_000_000);
        let px_2_5 = engine.backend_mut().readback_srgb_rgba8().unwrap();
        assert_eq!(engine.evaluation_context(&engine.document().artwork).phases.as_slice(), &[(warp_h, 2.5)]);

        let find_pixel = |a: &[u8], b: &[u8], want_a_white: bool| -> [u32; 2] {
            (0..extent[1]).flat_map(|y| (0..extent[0]).map(move |x| [x, y]))
                .find(|&[x, y]| {
                    let o = (y * extent[0] + x) as usize * 4;
                    if want_a_white { a[o] >= 220 && b[o] <= 35 } else { a[o] <= 35 && b[o] >= 220 }
                })
                .expect("expected pixel differing between phases")
        };
        let p_white_2_5 = find_pixel(&px_2_5, &px_0, true);
        let p_black_2_5 = find_pixel(&px_2_5, &px_0, false);

        let doc = engine.document().clone();
        let highlights = layer_core::tonal::TonalBand { name: "Highlights".into(), lower: Some(-0.5), upper: None, falloff: [0., 0.] };
        let tonal_req = RegionRequest {
            request_id: 1,
            contiguous: false,
            refinement: Default::default(),
            selection: Some(SelectionRefinement {
                resize: 0,
                mode: layer_core::SelectionMode::New,
                antialias: false,
                feather: 0.,
                previous: None,
                source_to_document: layer_core::Affine::IDENTITY,
                keep_canvas_edges: false,
            }),
            ..reference_query(RegionSource::Tonal(Box::new(TonalRequest {
                source: RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All },
                bands: vec![highlights],
                invert: false,
                probe: None,
            })))
        };
        let tonal_res = test_support::receive_request(engine.backend_mut(), tonal_req);
        let tonal_sel = Selection::pixels(tonal_res.pixels);
        assert!(tonal_sel.coverage_at(Point { x: p_white_2_5[0] as f32 + 0.5, y: p_white_2_5[1] as f32 + 0.5 }) > 0.5,
            "tonal highlights must select pixel white at live phase 2.5");
        assert!(tonal_sel.coverage_at(Point { x: p_black_2_5[0] as f32 + 0.5, y: p_black_2_5[1] as f32 + 0.5 }) < 0.5,
            "tonal highlights must not select pixel black at live phase 2.5");

        let fill_req = RegionRequest {
            request_id: 2,
            position: p_white_2_5,
            tolerance: 0.1,
            contiguous: true,
            fill: Some(Default::default()),
            refinement: RegionRefinement { close_gaps: false, edges: layer_render::RegionEdges::Exact, smooth_edges: false },
            ..reference_query(RegionSource::visible_without_paper(doc.snapshot()))
        };
        let RegionOutput::Mask(fill_res) = drive_region_by_worker_wake(
            engine.backend_mut(),
            test_support::view(extent),
            RegionTask::Fill {
                request: fill_req,
                target: SourceTarget::Paint(paint_h),
                position: Point { x: p_white_2_5[0] as f32 + 0.5, y: p_white_2_5[1] as f32 + 0.5 },
            },
        ) else { panic!("expected fill mask") };
        let fill_sel = Selection::pixels(fill_res.pixels);
        let composite_req = RegionRequest {
            request_id: 3,
            position: p_white_2_5,
            tolerance: 0.1,
            contiguous: true,
            fill: Some(Default::default()),
            refinement: RegionRefinement { close_gaps: false, edges: layer_render::RegionEdges::Exact, smooth_edges: false },
            ..reference_query(RegionSource::Composite)
        };
        let RegionOutput::Mask(composite_res) = drive_region_by_worker_wake(
            engine.backend_mut(),
            test_support::view(extent),
            RegionTask::Fill {
                request: composite_req,
                target: SourceTarget::Paint(paint_h),
                position: Point { x: p_white_2_5[0] as f32 + 0.5, y: p_white_2_5[1] as f32 + 0.5 },
            },
        ) else { panic!("expected composite fill mask") };
        let composite_sel = Selection::pixels(composite_res.pixels);
        assert!(fill_sel.coverage_at(Point { x: p_white_2_5[0] as f32 + 0.5, y: p_white_2_5[1] as f32 + 0.5 }) > 0.5);
        assert!(fill_sel.coverage_at(Point { x: p_black_2_5[0] as f32 + 0.5, y: p_black_2_5[1] as f32 + 0.5 }) < 0.5);
        assert_eq!(fill_sel.coverage_bounds(), composite_sel.coverage_bounds(), "visible fill must match shown composite at live phase 2.5");
        assert!(
            (0..extent[1]).all(|y| (0..extent[0]).all(|x| {
                let p = Point { x: x as f32 + 0.5, y: y as f32 + 0.5 };
                (fill_sel.coverage_at(p) > 0.5) == (composite_sel.coverage_at(p) > 0.5)
            })),
            "visible fill mask must match shown composite at live phase 2.5"
        );

        let (mut g_engine, _, g_warp_h, group_occ) = build(true);
        let group_occ = group_occ.unwrap();
        render_ready(&mut g_engine, 1_000_000_000);
        let g_px_0 = g_engine.backend_mut().readback_srgb_rgba8().unwrap();
        render_ready(&mut g_engine, 2_000_000_000);
        set_speed(&mut g_engine, g_warp_h, 0.);
        render_ready(&mut g_engine, 2_000_000_000);
        let g_px_1 = g_engine.backend_mut().readback_srgb_rgba8().unwrap();
        let members_set = g_engine.document().layer_subtrees(&[group_occ]);
        let members: Arc<[layer_core::OccurrenceHandle]> = g_engine.document().scene().order().iter().copied().filter(|h| members_set.contains(h)).collect::<Vec<_>>().into();
        assert_eq!(members.len(), 3);
        let prep_source = RegionSource::Scene { snapshot: g_engine.document().snapshot(), scope: SceneScope::Members(members.clone()) };
        g_engine.backend_mut().prepare_regions(Some(&RegionPreparation {
            source: prep_source,
            reference_count: None,
            paper: None,
            tolerance: 0.1,
            refinement: Default::default(),
            enclosed: false,
        }));
        let prep_deadline = std::time::Instant::now() + READBACK_TIMEOUT;
        while !g_engine.backend().region_cache_prepared() {
            render_ready(&mut g_engine, 2_000_000_000);
            test_support::complete(g_engine.backend());
            if !g_engine.backend().region_cache_prepared() {
                assert!(std::time::Instant::now() < prep_deadline, "group source cache must finish preparing at phase 1.0");
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }

        set_speed(&mut g_engine, g_warp_h, 1.);
        render_ready(&mut g_engine, 2_000_000_000);
        render_ready(&mut g_engine, 3_500_000_000);
        set_speed(&mut g_engine, g_warp_h, 0.);
        render_ready(&mut g_engine, 3_500_000_000);
        render_ready(&mut g_engine, 6_000_000_000);
        let g_px_2_5 = g_engine.backend_mut().readback_srgb_rgba8().unwrap();
        assert_eq!(g_engine.evaluation_context(&g_engine.document().artwork).phases.as_slice(), &[(g_warp_h, 2.5)]);
        assert_ne!(g_px_2_5, g_px_1, "phase 2.5 must differ from phase 1.0");
        let g_white_2_5 = find_pixel(&g_px_2_5, &g_px_0, true);
        let g_black_2_5 = find_pixel(&g_px_2_5, &g_px_0, false);
        let g_changed_from_1 = find_pixel(&g_px_2_5, &g_px_1, true);
        let g_not_at_1 = find_pixel(&g_px_2_5, &g_px_1, false);

        let group_req = RegionRequest {
            request_id: 4,
            position: g_white_2_5,
            tolerance: 0.1,
            contiguous: true,
            refinement: RegionRefinement { close_gaps: false, edges: layer_render::RegionEdges::Exact, smooth_edges: false },
            ..reference_query(RegionSource::Scene { snapshot: g_engine.document().snapshot(), scope: SceneScope::Members(members.clone()) })
        };
        let group_res = test_support::receive_request(g_engine.backend_mut(), group_req);
        let group_sel = Selection::pixels(group_res.pixels);
        let g_comp_req = RegionRequest {
            request_id: 5,
            position: g_white_2_5,
            tolerance: 0.1,
            contiguous: true,
            refinement: RegionRefinement { close_gaps: false, edges: layer_render::RegionEdges::Exact, smooth_edges: false },
            ..reference_query(RegionSource::Composite)
        };
        let g_comp_res = test_support::receive_request(g_engine.backend_mut(), g_comp_req);
        let g_comp_sel = Selection::pixels(g_comp_res.pixels);
        assert!(group_sel.coverage_at(Point { x: g_white_2_5[0] as f32 + 0.5, y: g_white_2_5[1] as f32 + 0.5 }) > 0.5);
        assert!(group_sel.coverage_at(Point { x: g_black_2_5[0] as f32 + 0.5, y: g_black_2_5[1] as f32 + 0.5 }) < 0.5);
        assert!(
            (0..extent[1]).all(|y| (0..extent[0]).all(|x| {
                let p = Point { x: x as f32 + 0.5, y: y as f32 + 0.5 };
                (group_sel.coverage_at(p) > 0.5) == (g_comp_sel.coverage_at(p) > 0.5)
            })),
            "prepared group source must follow later live phase 2.5"
        );
        let group_req_vs_1 = RegionRequest {
            request_id: 6,
            position: g_changed_from_1,
            tolerance: 0.1,
            contiguous: true,
            refinement: RegionRefinement { close_gaps: false, edges: layer_render::RegionEdges::Exact, smooth_edges: false },
            ..reference_query(RegionSource::Scene { snapshot: g_engine.document().snapshot(), scope: SceneScope::Members(members) })
        };
        let group_res_vs_1 = test_support::receive_request(g_engine.backend_mut(), group_req_vs_1);
        let group_sel_vs_1 = Selection::pixels(group_res_vs_1.pixels);
        assert!(group_sel_vs_1.coverage_at(Point { x: g_changed_from_1[0] as f32 + 0.5, y: g_changed_from_1[1] as f32 + 0.5 }) > 0.5);
        assert!(group_sel_vs_1.coverage_at(Point { x: g_not_at_1[0] as f32 + 0.5, y: g_not_at_1[1] as f32 + 0.5 }) < 0.5);
    }
}
