//! GPU connected regions with immutable packed coverage. Readback is a single
//! asynchronous history snapshot per request, never part of live brush work.
use super::*;
use layer_render::RegionRefinement;
use wgpu::util::DeviceExt;

#[path = "flood_lines.rs"]
mod lines;
pub(crate) use lines::CHUNK_NANOSECONDS;
pub(super) use lines::{Input,ScopeProbe,UNDERFILL_HALF_PIXELS};
const WINDOW: u32 = 2048;
const UNLABELED: u32 = 4;
const FLOOD_WINDOW: u32 = 512;
const PARAMETER_BYTES: u64 = 96;

pub(super) struct Flood {
    layout: crate::bindings::Layout,
    pipelines: std::collections::HashMap<&'static str, Deferred<wgpu::ComputePipeline>>,
    labels: Option<wgpu::Buffer>,
    capacity: u64,
    empty: wgpu::Buffer,
    unused_output: wgpu::Buffer,
    lines: lines::Lines,
    trail:Option<([u32;2],wgpu::Buffer)>,
    unlabeled: wgpu::Buffer,
}
const STAGES: [&str; 14] = ["initialize", "merge", "mark_exterior", "export_border", "seam_merge", "propagate_flags", "resolve_seed", "component_mask", "finish_attempt", "restore_components", "pack", "area_tokens", "mark_touched", "marked_mask"];
fn stages(enclosed: bool, contiguous: bool) -> impl Iterator<Item = &'static str> {
    STAGES.into_iter().filter(move |entry| match *entry {
        "area_tokens" | "mark_touched" | "marked_mask" => false,
        "resolve_seed" | "finish_attempt" => contiguous && !enclosed,
        "restore_components"=>enclosed,
        _=>true,
    })
}
pub(super) struct Region {
    pub coverage: wgpu::Buffer,
    pub bounds_offset: u64,
    pub underfill: Option<(wgpu::Buffer, u64)>,
    pub gaps: Option<GapRegions>,
    pub next: Option<wgpu::Buffer>,
}
const WORD_PASS_NANOSECONDS: f64 = 2.;
pub(super) trait Encode:FnOnce(&mut crate::submission::CommandEncoder)+wgpu::WasmNotSend+'static {}
impl<T:FnOnce(&mut crate::submission::CommandEncoder)+wgpu::WasmNotSend+'static> Encode for T {}
pub(super) trait Record {
    fn record(&mut self,encode:impl Encode);
    fn copy(&mut self,source:&wgpu::Buffer,from:u64,destination:&wgpu::Buffer,to:u64,size:u64) {
        let (source,destination)=(source.clone(),destination.clone());
        self.record(move|encoder|encoder.copy_buffer_to_buffer(&source,from,&destination,to,size));
    }
    fn clear(&mut self,buffer:&wgpu::Buffer,offset:u64,size:Option<u64>) {
        let buffer=buffer.clone();
        self.record(move|encoder|encoder.clear_buffer(&buffer,offset,size));
    }
}
impl Record for crate::submission::CommandEncoder {
    fn record(&mut self,encode:impl Encode) {encode(self);}
}
#[derive(Default)]
pub(super) struct Piece(Vec<Box<dyn Encode>>);
impl Record for Piece {
    fn record(&mut self,encode:impl Encode) {self.0.push(Box::new(encode));}
}
#[derive(Default)]
pub(super) struct Chunks {
    queued: std::collections::VecDeque<(Piece, f64)>,
}
impl Chunks {
    pub fn op(&mut self, encode: impl FnOnce(&mut Piece) -> f64) {
        let mut op=Piece::default();
        let cost=encode(&mut op);
        if self.queued.back().is_none_or(|(_,spent)|*spent>0. && spent+cost>lines::CHUNK_NANOSECONDS) {
            self.queued.push_back(Default::default());
        }
        let (piece,spent)=self.queued.back_mut().unwrap();
        piece.0.append(&mut op.0);*spent+=cost;
    }
    pub fn next(&mut self, encoder: &mut crate::submission::CommandEncoder, pieces: u32) {
        for encode in self.queued.drain(..(pieces as usize).min(self.queued.len())).flat_map(|(piece,_)|piece.0) {encode(encoder);}
    }
    pub fn next_within(&mut self, encoder: &mut crate::submission::CommandEncoder, pieces: u32, limit: f64) -> f64 {
        let (mut taken,mut planned)=(1,self.queued.front().map_or(0.,|(_,spent)|*spent));
        while taken<pieces && let Some((_,spent))=self.queued.get(taken as usize) && planned+spent<=limit {planned+=spent;taken+=1;}
        self.next(encoder,taken);
        planned
    }
    pub fn is_empty(&self) -> bool {self.queued.is_empty()}
    #[cfg(test)]
    pub fn planned(&self) -> Vec<f64> {self.queued.iter().map(|(_,spent)|*spent).collect()}
}
pub(super) struct GapRegions {
    pub seal_metadata: Option<wgpu::Buffer>,
}
impl Region {
    pub fn storage_bytes(&self) -> u64 {
        self.coverage.size() + self.underfill.as_ref().filter(|(buffer,_)|buffer!=&self.coverage).map_or(0,|(buffer,_)|buffer.size())
            + self.gaps.as_ref().map_or(0,|gaps|gaps.seal_metadata.as_ref().map_or(0,wgpu::Buffer::size))
    }
}
pub(super) struct Areas {
    pub extent:[u32;2],
    pub windows:Vec<(u32,[u32;4])>,
    labels:Labels,
}
enum MarkedPhase {
    Label(usize),
    Join,
    Replay(usize),
}
pub(crate) struct MarkedAreas {
    areas: Areas,
    phase: MarkedPhase,
}
/// Word offsets of the label storage: window parents or a bit plane, border
/// slots, exterior flags, window marks and the seed.
#[derive(Clone, Copy)]
struct Labels { side: u32, grid: [u32; 2], slots: u64, flags: u64, marks: u64, seed: u64, words: u64 }
impl Labels {
    fn new(extent: [u32; 2], limits: &wgpu::Limits) -> Option<Self> {
        let limit = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size);
        let side = (5..=WINDOW.ilog2()).rev().map(|n| 1u32 << n).find(|side| *side>2*lines::WINDOW_HALO && u64::from(*side).pow(2) * 32 <= limit)? - 2*lines::WINDOW_HALO;
        Self::sized(extent, limits, side)
    }
    fn sized(extent: [u32; 2], limits: &wgpu::Limits, side: u32) -> Option<Self> {
        let [w, h] = extent;
        let limit = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size);
        let grid = extent.map(|v| v.div_ceil(side));
        let plane = u64::from(w.div_ceil(32)) * u64::from(h);
        let slots = plane.max(u64::from(side).pow(2));
        let flags = slots + 5 * u64::from(grid[0]) * u64::from(grid[1]) * 4 * u64::from(side);
        let marks = flags + 2 * (flags - slots).div_ceil(32);
        let seed = marks + 2 * u64::from(side).pow(2) / 32;
        let labels = Self { side, grid, slots, flags, marks, seed, words: seed + 41 };
        let packed = u64::from(w.div_ceil(8)) * u64::from(h);
        let coverage = (96 + packed.max(6 * plane) * 4 + packed * 4).next_multiple_of(16);
        (w <= limits.max_texture_dimension_2d && h <= limits.max_texture_dimension_2d
            && labels.words * 4 <= limit && labels.words < u64::from(u32::MAX) && coverage <= limit
            && (u64::from(w.div_ceil(8)) * u64::from(h)).div_ceil(64) <= u64::from(limits.max_compute_workgroups_per_dimension).pow(2))
            .then_some(labels)
    }
    fn windows(&self, extent: [u32; 2]) -> impl Iterator<Item = (u32, [u32; 4])> + '_ {
        (0..self.grid[1]).flat_map(move |row| (0..self.grid[0]).map(move |column| {
            let origin = [column * self.side, row * self.side];
            (row * self.grid[0] + column, [origin[0], origin[1], self.side.min(extent[0] - origin[0]), self.side.min(extent[1] - origin[1])])
        }))
    }
}
fn perimeter([w, h]: [u32; 2]) -> u64 {
    u64::from(if h == 1 { w } else if w == 1 { h } else { 2 * w + 2 * (h - 2) })
}
/// Whether a connected region of `extent` fits the device's buffers.
pub(super) fn fits(extent: [u32; 2], limits: &wgpu::Limits) -> bool {
    !extent.contains(&0) && Labels::new(extent, limits).is_some()
        && lines::fits(extent,limits)
}
pub(crate) fn labels_bytes(extent: [u32; 2], limits: &wgpu::Limits) -> Option<u64> {
    Labels::new(extent, limits).map(|labels| labels.words * 4)
}
impl Flood {
    pub fn storage_bytes(&self) -> u64 {
        self.capacity + self.empty.size() + self.unused_output.size() + self.lines.storage_bytes()+self.trail.as_ref().map_or(0,|(_,buffer)|buffer.size())
    }
    pub fn new(device: &PipelineDevice) -> Self {
        let shader = Deferred::wgsl(device, "connected region", compose_wgsl(&[
            include_str!("flood.wgsl"),
            include_str!("region_refine.wgsl"),
            &include_str!("selection_clip.wgsl")
                .replace("@group(1) @binding(1)", "@group(0) @binding(4)"),
        ]));
        let entries: Vec<_> = (1..6).map(|binding| crate::bindings::buffer(
            binding,
            wgpu::ShaderStages::COMPUTE,
            if binding == 1 { wgpu::BufferBindingType::Uniform } else { wgpu::BufferBindingType::Storage { read_only: binding == 4 } },
            binding == 1,
            if binding == 1 { wgpu::BufferSize::new(PARAMETER_BYTES) } else { None },
        )).collect();
        let layout = crate::bindings::layout(device, "connected region", &entries);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("connected region"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipelines = STAGES
            .into_iter()
            .map(|entry| (entry, Deferred::compute(device, entry, &pipeline_layout, &shader, entry)))
            .collect();
        Self {
            lines:lines::Lines::new(device),
            layout,
            pipelines,
            labels: None,
            capacity: 0,
            trail:None,
            unlabeled: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("unlabeled window border"),
                contents: &[0xff; 16 * WINDOW as usize],
                usage: wgpu::BufferUsages::COPY_SRC,
            }),
            empty: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("unlimited region"),
                size: 48,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            }),
            unused_output: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("marked area unused output"),
                size: 48,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            }),
        }
    }
    #[cfg(test)]
    pub fn pipelines(&self) -> impl Iterator<Item = &Deferred<wgpu::ComputePipeline>> {
        STAGES.into_iter().map(|entry| &self.pipelines[entry])
    }
    #[cfg(test)]
    pub fn compaction_pending(&self)->Option<bool> {self.lines.compaction_pending()}
    pub fn prepare(&self, compiler: &compile::Scope, refinement: RegionRefinement, enclosed: bool, contiguous: bool, priority:startup::Class) -> bool {
        compiler.require(self.request_pipelines(refinement,enclosed,contiguous,priority==startup::OTHER),priority)
    }
    pub fn request_pipelines(&self,refinement:RegionRefinement,enclosed:bool,contiguous:bool,prepare_ends:bool)->impl Iterator<Item=&Deferred<wgpu::ComputePipeline>> {
        self.lines.pipelines(refinement,prepare_ends).chain(stages(enclosed,contiguous).map(|entry|&self.pipelines[entry]))
    }
    pub fn prepare_cache(&self,compiler:&compile::Scope,priority:startup::Class)->bool {self.lines.prepare_cache(compiler,priority)}
    pub fn cache_pipelines(&self)->impl Iterator<Item=&Deferred<wgpu::ComputePipeline>> {self.lines.cache_pipelines()}
    #[allow(clippy::too_many_arguments)]
    pub fn build_lines(&mut self,input:&Input<'_>,encoder:&mut crate::submission::CommandEncoder,extent:[u32;2],paper:(paper::Grain,u32,bool),(budget,demand):(f64,bool),dirty:&std::collections::BTreeSet<[u32;2]>,lines:(bool,bool))->Result<(bool,f64),GpuRasterError> {
        let device=input.device;
        let labels=Labels::new(extent,&device.limits()).ok_or(GpuRasterError::SizeOverflow)?;
        let windows:Vec<_>=labels.windows(extent).collect();
        if !self.lines.building() {self.lines.allocate(device,extent,labels.side,&windows)?;}
        self.lines.build(input,encoder,paper,budget,demand,dirty,lines)
    }
    pub fn build_scope(&mut self,input:&Input<'_>,encoder:&mut crate::submission::CommandEncoder,paper:(paper::Grain,u32),budget:f64,blocks:Option<std::collections::BTreeSet<[u32;2]>>)->Result<(bool,f64),GpuRasterError> {
        self.lines.build_scope(input,encoder,paper,budget,blocks)
    }
    pub fn lines_full(&self)->bool {self.lines.full()}
    pub fn lines_building(&self)->bool {self.lines.building()}
    #[cfg(test)]
    pub fn built_blocks(&self)->Option<usize> {self.lines.built_blocks()}
    pub fn lines_open(&self)->bool {self.lines.open()}
    pub fn tap_distance(&self,input:&Input<'_>,encoder:&mut crate::submission::CommandEncoder,tap:[u32;2],grain:paper::Grain) {self.lines.tap_distance(input,encoder,tap,grain);}
    pub fn read_stale(&self,device:&PipelineDevice,encoder:&mut crate::submission::CommandEncoder)->mpsc::Receiver<Result<[u32;1],GpuRasterError>> {self.lines.read_stale(device,encoder)}
    pub fn scope_blocks(&self,seed:[u32;2],flagged:impl Iterator<Item=[u32;2]>)->std::collections::BTreeSet<[u32;2]> {self.lines.scope_blocks(seed,flagged)}
    pub fn check_snap(&self,input:&Input<'_>,encoder:&mut crate::submission::CommandEncoder,tap:[u32;2],probe:&ScopeProbe,stop:Option<&wgpu::Buffer>,fill:Option<&layer_render::RegionFillQuery>) {
        self.lines.exclude(input,encoder,fill.map_or(&[],|fill|fill.excluded_seals.as_ref()));
        self.lines.check_snap(input,encoder,tap,probe,stop);
    }
    #[allow(clippy::too_many_arguments)]
    pub fn probe_scope(&mut self,device:&PipelineDevice,chunks:&mut Chunks,extent:[u32;2],seed:[u32;2],tolerance:f32,classified:&wgpu::Buffer,paper:&wgpu::TextureView,stop:Option<(&wgpu::Buffer,bool)>)->Result<mpsc::Receiver<Result<ScopeProbe,GpuRasterError>>,GpuRasterError> {
        let open=RegionRefinement {close_gaps:false,edges:layer_render::RegionEdges::Exact,smooth_edges:false};
        self.encode_input(device,chunks,extent,seed,tolerance,None,open,classified,true,false,paper,stop,None,None,None)?;
        let mut probe=None;
        chunks.op(|encoder|{probe=Some(self.lines.probe_scope(&Input {device,mask:classified,paper},encoder,seed));0.});
        Ok(probe.unwrap())
    }
    pub fn area_pipelines(&self)->impl Iterator<Item=&Deferred<wgpu::ComputePipeline>> {
        self.lines.area_pipelines().chain(["initialize","merge","mark_exterior","export_border","seam_merge","propagate_flags","area_tokens"].map(|entry|&self.pipelines[entry]))
    }
    pub fn marked_area_pipelines(&self) -> impl Iterator<Item = &Deferred<wgpu::ComputePipeline>> {
        ["initialize", "merge", "mark_touched", "export_border", "seam_merge", "propagate_flags", "marked_mask"]
            .map(|entry| &self.pipelines[entry])
            .into_iter()
    }
    pub fn prepare_areas(&self,compiler:&compile::Scope,priority:startup::Class)->bool {
        self.lines.prepare_cache(compiler,priority) & compiler.require(self.area_pipelines(),priority)
    }
    pub fn area_tokens(&self)->&wgpu::Buffer {self.lines.token_buffer()}
    pub fn area_window(core:[u32;4],extent:[u32;2])->[u32;4] {lines::analysis_window(core,extent)}
    pub fn assign_area_tokens(&self,input:&Input<'_>,encoder:&mut crate::submission::CommandEncoder,core:[u32;4],window:[u32;4]) {
        self.lines.hold_barriers(input,encoder);self.lines.assign_tokens(input,encoder,core,window);
    }
    pub fn colour_area_tokens(&self,device:&PipelineDevice,encoder:&mut crate::submission::CommandEncoder,core:[u32;4],window:[u32;4],page:[u32;2],output:&wgpu::TextureView) {
        self.lines.colour_tokens(device,encoder,core,window,page,output);
    }
    fn prepare_area_labels(&mut self, device: &PipelineDevice, encoder: &mut crate::submission::CommandEncoder, extent: [u32; 2]) -> Result<Areas, GpuRasterError> {
        let labels = Labels::new(extent, &device.limits()).ok_or(GpuRasterError::SizeOverflow)?;
        if labels.words * 4 > self.capacity {
            self.labels = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("flood reusable labels"),
                size: labels.words * 4,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }));
            self.capacity = labels.words * 4;
        }
        encoder.clear_buffer(self.labels.as_ref().unwrap(), labels.flags * 4, Some((labels.words - labels.flags) * 4));
        Ok(Areas { extent, windows: labels.windows(extent).collect(), labels })
    }
    pub fn begin_areas(&mut self,input:&Input<'_>,encoder:&mut crate::submission::CommandEncoder,extent:[u32;2],reach:Option<u32>)->Result<Areas,GpuRasterError> {
        self.lines.begin_areas(input.device);
        let areas=self.prepare_area_labels(input.device,encoder,extent)?;
        self.lines.barriers(input,encoder,reach.is_some(),reach.unwrap_or(16),[0;4],self.labels.as_ref().unwrap());
        Ok(areas)
    }
    pub fn label_area_core(&self,input:&Input<'_>,encoder:&mut crate::submission::CommandEncoder,areas:&Areas,at:usize) {
        let labels=areas.labels;
        encoder.clear_buffer(self.labels.as_ref().unwrap(),labels.marks*4,Some((labels.seed-labels.marks)*4));
        self.area_stages(input,encoder,areas,at,[0;4],&self.unused_output,&["initialize","merge","mark_exterior","export_border"]);
    }
    pub fn join_areas(&self,input:&Input<'_>,encoder:&mut crate::submission::CommandEncoder,areas:&Areas) {
        self.area_stages(input,encoder,areas,0,[0;4],&self.unused_output,&["seam_merge","propagate_flags"]);
    }
    pub fn replay_area_core(&self,input:&Input<'_>,encoder:&mut crate::submission::CommandEncoder,areas:&Areas,at:usize,output:[u32;4],tokens:&wgpu::Buffer) {
        let labels=areas.labels;
        encoder.clear_buffer(self.labels.as_ref().unwrap(),labels.marks*4,Some((labels.seed-labels.marks)*4));
        self.area_stages(input,encoder,areas,at,output,tokens,&["initialize","merge","mark_exterior","area_tokens"]);
    }
    pub fn step_marked_areas(
        &mut self,
        device: &PipelineDevice,
        encoder: &mut crate::submission::CommandEncoder,
        extent: [u32; 2],
        mask: &wgpu::Buffer,
        state: &mut Option<MarkedAreas>,
    ) -> Result<bool, GpuRasterError> {
        if state.is_none() {
            *state = Some(MarkedAreas {
                areas: self.prepare_area_labels(device, encoder, extent)?,
                phase: MarkedPhase::Label(0),
            });
        }
        let job = state.as_mut().unwrap();
        let labels = job.areas.labels;
        let single = job.areas.windows.len() == 1;
        match job.phase {
            MarkedPhase::Label(at) => {
                encoder.clear_buffer(self.labels.as_ref().unwrap(), labels.marks * 4, Some((labels.seed - labels.marks) * 4));
                if single {
                    self.area_stages_with((device, mask), encoder, &job.areas, 0, ([0; 4], &self.unused_output), &["initialize", "merge", "mark_touched", "marked_mask"]);
                    return Ok(true);
                }
                self.area_stages_with((device, mask), encoder, &job.areas, at, ([0; 4], &self.unused_output), &["initialize", "merge", "mark_touched", "export_border"]);
                job.phase = if at + 1 < job.areas.windows.len() { MarkedPhase::Label(at + 1) } else { MarkedPhase::Join };
                Ok(false)
            }
            MarkedPhase::Join => {
                self.area_stages_with((device, mask), encoder, &job.areas, 0, ([0; 4], &self.unused_output), &["seam_merge", "propagate_flags"]);
                job.phase = MarkedPhase::Replay(0);
                Ok(false)
            }
            MarkedPhase::Replay(at) => {
                encoder.clear_buffer(self.labels.as_ref().unwrap(), labels.marks * 4, Some((labels.seed - labels.marks) * 4));
                self.area_stages_with((device, mask), encoder, &job.areas, at, ([0; 4], &self.unused_output), &["initialize", "merge", "mark_touched", "marked_mask"]);
                if at + 1 < job.areas.windows.len() {
                    job.phase = MarkedPhase::Replay(at + 1);
                    Ok(false)
                } else {
                    Ok(true)
                }
            }
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn area_stages(&self,input:&Input<'_>,encoder:&mut crate::submission::CommandEncoder,areas:&Areas,at:usize,output:[u32;4],tokens:&wgpu::Buffer,entries:&[&str]) {
        self.area_stages_with((input.device,input.mask),encoder,areas,at,(output,tokens),entries);
    }
    fn area_stages_with(&self,(device,mask):(&PipelineDevice,&wgpu::Buffer),encoder:&mut crate::submission::CommandEncoder,areas:&Areas,at:usize,(output,tokens):([u32;4],&wgpu::Buffer),entries:&[&str]) {
        let labels=areas.labels;let (index,window)=areas.windows[at];
        let values=[areas.extent[0],areas.extent[1],output[0],output[1],output[2],output[3],1f32.to_bits(),0,
            0,0,0,0,window[0],window[1],window[2],window[3],index,labels.grid[0],labels.grid[1],labels.side,
            labels.slots as u32,labels.flags as u32,labels.marks as u32,labels.seed as u32];
        let bytes:Vec<_>=values.into_iter().flat_map(u32::to_ne_bytes).collect();
        let uniform=device.create_buffer_init(&wgpu::util::BufferInitDescriptor {label:Some("area window"),contents:&bytes,usage:wgpu::BufferUsages::UNIFORM});
        let group=device.create_bind_group(&wgpu::BindGroupDescriptor {label:Some("area window"),layout:&self.layout,entries:&[
            wgpu::BindGroupEntry {binding:1,resource:uniform.as_entire_binding()},
            wgpu::BindGroupEntry {binding:2,resource:self.labels.as_ref().unwrap().as_entire_binding()},
            wgpu::BindGroupEntry {binding:3,resource:tokens.as_entire_binding()},
            wgpu::BindGroupEntry {binding:4,resource:self.empty.as_entire_binding()},
            wgpu::BindGroupEntry {binding:5,resource:mask.as_entire_binding()},
        ]});
        let mut pass=encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {label:Some("area window"),timestamp_writes:None});
        pass.set_bind_group(0,&group,&[0]);
        let [_,_,w,h]=window;
        for entry in entries {
            pass.set_pipeline(&self.pipelines[*entry]);
            let count=match *entry {
                "export_border"=>perimeter([w,h]),
                "seam_merge"=>u64::from(labels.grid[0]-1)*u64::from(areas.extent[1])+u64::from(labels.grid[1]-1)*u64::from(areas.extent[0]),
                "propagate_flags"=>labels.flags-labels.slots,
                _=>u64::from(w.div_ceil(32))*u64::from(h),
            };
            if count!=0 {dispatch_linear(&mut pass,count,device.limits().max_compute_workgroups_per_dimension);}
        }
    }
    pub fn lines_ready(&mut self,demand:bool)->Result<bool,GpuRasterError> {self.lines.ready(demand)}
    pub fn lines_submission(&self)->Option<crate::submission::Submission> {self.lines.submission()}
    pub fn lines_discarded(&self)->bool {self.lines.discarded()}
    pub fn cancel_lines(&mut self) {self.lines.cancel();}
    #[allow(clippy::too_many_arguments)]
    pub fn check_seeds(&self,input:&Input<'_>,encoder:&mut crate::submission::CommandEncoder,old:&wgpu::Buffer,new:&wgpu::Buffer,position:[u32;2],tolerance:f32,seeded:bool) {
        self.lines.check_seeds(input,encoder,old,new,position,tolerance,seeded);
    }
    pub fn colour_mode(&self,input:&Input<'_>,encoder:&mut crate::submission::CommandEncoder,mode:layer_render::RegionColourMode,seed:Option<&wgpu::Buffer>) {
        self.lines.colour_mode(input,encoder,mode,seed);
    }
    pub fn copy_stale(&self,encoder:&mut crate::submission::CommandEncoder,output:&wgpu::Buffer,offset:u64) {self.lines.copy_stale(encoder,output,offset);}
    #[allow(clippy::too_many_arguments)]
    pub fn encode_input(
        &mut self,
        device: &PipelineDevice,
        chunks: &mut Chunks,
        extent: [u32; 2],
        seed: [u32; 2],
        tolerance: f32,
        selection: Option<&wgpu::Buffer>,
        refinement: RegionRefinement,
        classified: &wgpu::Buffer,
        contiguous: bool,
        enclosed: bool,
        paper: &wgpu::TextureView,
        stop: Option<(&wgpu::Buffer, bool)>,
        fill: Option<&layer_render::RegionFillQuery>,
        trail: Option<&layer_render::RegionTrail>,
        reach: Option<&[[u32;2]]>,
    ) -> Result<Region, GpuRasterError> {
        let requested_close=refinement.close_gaps;
        let close=fill.is_none_or(|fill|fill.reach!=Some(0));
        let multiple=fill.is_some() && close && contiguous && self.lines.has_seals();
        let refinement=RegionRefinement {close_gaps:close && (refinement.close_gaps || multiple) && self.lines.has_seals(),..refinement};
        let [w, h] = extent;
        if w == 0
            || h == 0
            || seed[0] >= w
            || seed[1] >= h
            || !tolerance.is_finite()
            || !(0.0..=1.0).contains(&tolerance)
            || !refinement.is_valid()
        {
            return Err(GpuRasterError::InvalidExtent);
        }
        let limit = device.limits();
        let area=reach.map(|blocks|blocks.iter().map(|&[x,y]|PixelRect::new(x.saturating_sub(1)*lines::SCOPE_BLOCK,y.saturating_sub(1)*lines::SCOPE_BLOCK,(x+2)*lines::SCOPE_BLOCK,(y+2)*lines::SCOPE_BLOCK))
            .fold(PixelRect::EMPTY,PixelRect::union).intersect(PixelRect::full(extent)));
        let labels = Labels::sized(extent, &limit, FLOOD_WINDOW).or_else(||Labels::new(extent, &limit)).ok_or(GpuRasterError::SizeOverflow)?;
        let mask_bytes = u64::from(w.div_ceil(32)) * u64::from(h) * 4;
        if let Some(trail)=trail {
            if !trail.continued || self.trail.as_ref().is_none_or(|(size,_)|*size!=extent) {
                let buffer=device.create_buffer(&wgpu::BufferDescriptor {label:Some("fill crossed regions"),size:32+mask_bytes,
                    usage:wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_DST|wgpu::BufferUsages::COPY_SRC,mapped_at_creation:false});
                chunks.op(|encoder|{encoder.clear(&buffer,0,None);0.});self.trail=Some((extent,buffer));
            }
        }else{self.trail=None;}
        if classified.size() < mask_bytes {
            return Err(GpuRasterError::SizeOverflow);
        }
        if labels.words * 4 > self.capacity {
            self.labels = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("flood reusable labels"),
                size: labels.words * 4,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }));
            self.capacity = labels.words * 4;
        }
        let words = u64::from(w.div_ceil(8)) * u64::from(h);
        let attempts:u32=if multiple {5}else if refinement.close_gaps && contiguous {3}else{1};
        let active=fill.and_then(|fill|fill.reach).map_or(u32::from(requested_close),|reach|reach/16);
        let choose=!multiple || requested_close && fill.is_some_and(|fill|fill.reach.is_none());
        let labeled=if enclosed || !multiple {0..attempts} else if choose {1..4} else {active..active+1};
        let scratch_words = words.max(mask_bytes/4*u64::from((attempts+1).max(4)));
        let band = matches!(refinement.edges,layer_render::RegionEdges::LineMiddle);
        let bounds_offset=32+scratch_words*4;
        let coverage=device.create_buffer(&wgpu::BufferDescriptor {label:Some("connected coverage"),
            size:(bounds_offset+32+if band {32+words*4}else{0}).next_multiple_of(16),
            usage:wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_SRC|wgpu::BufferUsages::COPY_DST,mapped_at_creation:false});
        let mut region=Region {underfill:band.then(||(coverage.clone(),bounds_offset+64)),coverage,bounds_offset,gaps:None,next:self.trail.as_ref().map(|(_,buffer)|buffer.clone())};
        let summary: Vec<u8> = [0,0,w,h,0,1,0,0,w,h,0,0,0,active].into_iter().flat_map(u32::to_ne_bytes).collect();
        let summary = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("flood summary"),contents:&summary,usage:wgpu::BufferUsages::COPY_SRC,
        });
        chunks.op(|encoder| {
            encoder.copy(&summary,0,&region.coverage,0,32);
            encoder.copy(&summary,32,&region.coverage,region.bounds_offset,20);
            if band {encoder.copy(&summary,32,&region.coverage,region.bounds_offset+32,20);}
            0.
        });
        let stride = PARAMETER_BYTES.next_multiple_of(u64::from(limit.min_uniform_buffer_offset_alignment));
        let windows: Vec<_> = labels.windows(extent).collect();
        let included=area.map(|area|windows.iter().map(|(_,[x,y,w,h])|!area.intersect(PixelRect::new(*x,*y,x+w,y+h)).is_empty()).collect::<Vec<_>>());
        let modes:u32=if multiple {4}else{3};
        let mut data = vec![0u8;(stride*windows.len() as u64*u64::from(attempts)*u64::from(modes+1)) as usize];
        let offsets = [labels.slots, labels.flags, labels.marks, labels.seed].map(|v| v as u32);
        for (parameter,((index, window), entry)) in windows.iter().cycle().zip(data.chunks_mut(stride as usize)).enumerate() {
            let mode=match (parameter/windows.len()/attempts as usize) as u32 {bank if bank==modes=>UNLABELED,bank=>bank};
            let attempt=(parameter/windows.len()) as u32%attempts;
            let params = [
                w,h,seed[0],seed[1],
                tolerance.to_bits(),if band {(scratch_words+16) as u32}else{0},
                if mode==3 {scratch_words as u32}else{(attempts as f32).to_bits()},
                (f32::from(refinement.smooth_edges)*(1.+f32::from(fill.is_some()))).to_bits(),
                mode,u32::from(!contiguous),u32::from(enclosed),attempt,
                window[0],window[1],window[2],window[3],
                *index,labels.grid[0],labels.grid[1],labels.side,
                offsets[0],offsets[1],offsets[2],offsets[3],
            ];
            for (word, value) in entry.as_chunks_mut::<4>().0.iter_mut().zip(params) {word.copy_from_slice(&value.to_ne_bytes());}
        }
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("flood request"),
            contents: &data,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let store = self.labels.as_ref().unwrap();
        let make_group=|selection:&wgpu::Buffer,coverage:&wgpu::Buffer|device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("flood request"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &uniform, offset: 0, size: wgpu::BufferSize::new(PARAMETER_BYTES) }) },
                wgpu::BindGroupEntry { binding: 2, resource: store.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: coverage.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: selection.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: classified.as_entire_binding() },
            ],
        });
        let group=make_group(selection.unwrap_or(&self.empty),&region.coverage);
        let pack_group=enclosed.then(||make_group(&self.empty,&region.coverage));
        let enabled: Vec<_> = stages(enclosed, contiguous).collect();
        let dimension = limit.max_compute_workgroups_per_dimension;
        let pipelines = &self.pipelines;
        let clear=modes as usize;
        let run = |encoder: &mut Piece, mode:usize, attempt:usize, at: usize, entries: &[&'static str]| -> f64 {
            let [_, _, ww, wh] = windows[at].1;
            let mut dispatched = 0.;
            let mut dispatches = Vec::new();
            for entry in entries.iter().filter(|entry| enabled.contains(entry)) {
                let binding=if *entry=="pack" {pack_group.as_ref().unwrap_or(&group)}else{&group};
                let invocations = match *entry {
                    "resolve_seed" | "finish_attempt" => 1,
                    "initialize" | "merge" | "mark_exterior" | "component_mask" => u64::from(ww.div_ceil(32)) * u64::from(wh),
                    "export_border" => perimeter([ww, wh]),
                    "seam_merge" => u64::from(labels.grid[0] - 1) * u64::from(h) + u64::from(labels.grid[1] - 1) * u64::from(w),
                    "propagate_flags" => labels.flags - labels.slots,
                    "pack" => u64::from(ww.div_ceil(8)) * u64::from(wh),
                    _ => mask_bytes / 4,
                };
                dispatches.push((binding.clone(),(stride*((mode*attempts as usize+attempt)*windows.len()+at) as u64) as u32,(*pipelines[entry]).clone(),invocations));
                dispatched += invocations as f64 * WORD_PASS_NANOSECONDS * match *entry {"merge" => 448., "pack" => 24., "resolve_seed" | "finish_attempt" => 0., _ => 1.};
            }
            encoder.record(move|encoder| {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("connected region"),
                    timestamp_writes: None,
                });
                for (binding,offset,pipeline,invocations) in &dispatches {
                    pass.set_bind_group(0,binding,&[*offset]);
                    pass.set_pipeline(pipeline);
                    if *invocations > 0 { dispatch_linear(&mut pass, *invocations, dimension); }
                }
            });
            dispatched
        };
        let input=Input {device,mask:classified,paper};
        let lines=&self.lines;
        chunks.op(|encoder| {
            let excluded=lines.exclude(&input,encoder,fill.map_or(&[],|fill|fill.excluded_seals.as_ref()));
            encoder.clear(store,labels.seed*4,Some(41*4));
            if multiple {encoder.copy(&summary,52,store,(labels.seed+40)*4,4);}
            encoder.clear(store,labels.flags*4,Some((labels.marks-labels.flags)*4));
            excluded
        });
        let seal_metadata=if multiple {lines.seal_metadata(device)}else{None};
        for attempt in labeled.clone() {
            chunks.op(|encoder|lines.barriers(&input,encoder,refinement.close_gaps && (!multiple || attempt>0),16*(attempt+u32::from(!multiple)),[0,0,(labels.seed+8*u64::from(attempt)) as u32,u32::from(enclosed)],store));
            if let Some((stop,_))=stop {chunks.op(|encoder|lines.intersect(&input,encoder,stop));}
            chunks.op(|encoder|lines.snap_seed(&input,encoder,store,(labels.seed+8*u64::from(attempt)) as u32,seed)
                +if attempts>1 {lines.barrier_plane(&input,encoder,&region.coverage,store,attempt,0)}else{0.});
        }
        let last=windows.len()-1;
        let mode=if attempts>1 {1}else{0};
        let inside=|at:usize|included.as_ref().is_none_or(|included|included[at]);
        for at in 0..=last {
            for attempt in labeled.clone() {
                if !inside(at) {
                    let side=u64::from(labels.side);
                    let slot=labels.slots+(u64::from(attempt)*u64::from(labels.grid[0]*labels.grid[1])+at as u64)*4*side;
                    chunks.op(|encoder|{encoder.copy(&self.unlabeled,0,store,slot*4,16*side);0.});
                    continue;
                }
                chunks.op(|encoder| {
                    encoder.clear(store,labels.marks*4,Some((labels.seed-labels.marks)*4));
                    run(encoder,mode,attempt as usize,at,&["initialize","merge","mark_exterior","export_border"])
                });
            }
        }
        chunks.op(|encoder| {
            let mut dispatched=0.;
            for attempt in labeled.clone() {dispatched+=run(encoder,mode,attempt as usize,0,&["seam_merge"]);}
            dispatched+=run(encoder,0,0,0,&["propagate_flags"]);
            for attempt in labeled.rev() {
                dispatched+=run(encoder,mode,attempt as usize,0,&["resolve_seed"]);
                if choose {
                    dispatched+=run(encoder,mode,attempt as usize,0,&["finish_attempt"]);
                }
            }
            if attempts>1 && !enclosed && !multiple {dispatched+=lines.barrier_plane(&input,encoder,&region.coverage,store,(labels.seed+8*u64::from(attempts)) as u32,1);}
            if multiple {
                encoder.clear(&region.coverage,32+u64::from(attempts)*mask_bytes,Some(mask_bytes));
                dispatched+=lines.barrier_plane(&input,encoder,&region.coverage,store,(labels.seed+40) as u32,1);
            }
            dispatched
        });
        let reuse=attempts==1 && included.is_none();
        for attempt in 0..if enclosed {attempts as usize}else{1} {
            if attempts>1 && enclosed && attempt+1==attempts as usize {chunks.op(|encoder|{encoder.clear(&region.coverage,32,Some(mask_bytes));0.});}
            if reuse {chunks.op(|encoder|run(encoder,0,attempt,last,&["component_mask"]));}
            for at in (0..if reuse {last}else{windows.len()}).rev() {
                if !inside(at) {chunks.op(|encoder|run(encoder,clear,0,at,&["component_mask"]));continue;}
                chunks.op(|encoder| {
                    encoder.clear(store,labels.marks*4,Some((labels.seed-labels.marks)*4));
                    run(encoder,if attempts>1 {2}else{0},attempt,at,&["initialize","merge","mark_exterior","component_mask"])
                });
            }
        }
        chunks.op(|encoder|lines.thin(&input,encoder,&region.coverage,if attempts>1 && !enclosed {attempts}else{0}));
        if let Some(request)=trail && let Some((_,trail))=&self.trail {chunks.op(|encoder|lines.cross_trail(&input,encoder,trail,request.joined));}
        if fill.is_some() && contiguous {chunks.op(|encoder|lines.boundary(&input,encoder,&region.coverage));}
        if let Some(metadata)=&seal_metadata {chunks.op(|encoder|lines.capture_seals(&input,encoder,metadata,store,(labels.seed+40) as u32));}
        if enclosed {chunks.op(|encoder|run(encoder,if attempts>1 {2}else{0},0,0,&["restore_components"]));}
        if band {
            chunks.op(|encoder|lines.barrier_plane(&input,encoder,&region.coverage,store,0,2));
            for window in lines.band_strips(area) {
                for step in lines.assign_steps(fill.is_some(),window) {chunks.op(|encoder|lines.run(&input,encoder,vec![step]));}
            }
        }
        if let layer_render::RegionEdges::GrowShrink(value)=refinement.edges && value!=0 {
            for step in lines.grow_steps(value) {chunks.op(|encoder|lines.run(&input,encoder,vec![step]));}
        }
        if let Some((stop,clip))=stop && (clip || !band) {chunks.op(|encoder|lines.intersect(&input,encoder,stop));}
        let packed:Vec<_>=(0..windows.len()).filter(|&at|inside(at)).collect();
        if packed.len()<windows.len() {chunks.op(|encoder|{encoder.clear(&region.coverage,32,Some(words*4));0.});}
        for at in packed {chunks.op(|encoder|run(encoder,if multiple {3}else{0},0,at,&["pack"]));}
        chunks.op(|encoder| {
            let mut dispatched=0.;
            if band && fill.is_some() {lines.copy_colour(encoder,&region.coverage,region.bounds_offset+28);}
            if fill.is_some() {
                if multiple {encoder.copy(store,(labels.seed+40)*4,&region.coverage,24,4);}
                else{encoder.copy(&summary,52,&region.coverage,24,4);}
            }
            if let Some(request)=trail && let Some((_,trail))=&self.trail {
                dispatched+=lines.next_trail(&input,encoder,trail,&request.segments,selection);
            }
            dispatched
        });
        if fill.is_some() {region.gaps=Some(GapRegions {seal_metadata});}
        Ok(region)
    }
}

fn dispatch_linear(pass: &mut wgpu::ComputePass<'_>, invocations: u64, limit: u32) {
    let groups = invocations.div_ceil(64) as u32;
    pass.dispatch_workgroups(groups.min(limit), groups.div_ceil(limit).max(1), 1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_arch="wasm32"))]
    #[test]
    fn each_piece_records_its_commands_and_completions_in_order_into_the_encoder_that_submits_it() {
        let r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let target=r.device.create_buffer(&wgpu::BufferDescriptor {label:None,size:16,usage:wgpu::BufferUsages::COPY_DST,mapped_at_creation:false});
        let completed=Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut chunks=Chunks::default();
        let before=crate::test_support::PassCounts::snapshot();
        for op in 0..4 {
            let completed=completed.clone();
            chunks.op(|encoder|{encoder.clear(&target,0,None);encoder.record(move|encoder|encoder.on_submitted_work_done(move||completed.lock().unwrap().push(op)));lines::CHUNK_NANOSECONDS/2.});
        }
        assert_eq!((chunks.planned(),crate::test_support::PassCounts::snapshot().delta(before).command_encoders),(vec![lines::CHUNK_NANOSECONDS;2],0));
        for piece in 0..2 {
            let before=crate::test_support::PassCounts::snapshot();
            let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
            chunks.next(&mut encoder,1);
            assert_eq!(*completed.lock().unwrap(),(0..2*piece).collect::<Vec<_>>());
            pollster::block_on(encoder.submit_and_wait(&r.device,&r.queue)).unwrap();
            assert_eq!(crate::test_support::PassCounts::snapshot().delta(before).command_encoders,1);
        }
        assert_eq!(*completed.lock().unwrap(),[0,1,2,3]);
    }
}
