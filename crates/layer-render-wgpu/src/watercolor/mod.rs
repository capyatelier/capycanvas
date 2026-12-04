use crate::{deferred::Deferred, paper::Grain, submission::{CommandEncoder, Submission}, GpuRasterError, PipelineDevice, Uploads};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use wgpu::util::DeviceExt;

mod frame;
mod timeline;
mod wet;
#[cfg(test)]
mod frame_tests;
#[cfg(test)]
mod tests;

pub(crate) use frame::Legacy;
pub(crate) use timeline::{Tick, Timeline};
pub(crate) use wet::{simulated, simulates, Lease, Op, Plan, Timing, Wet};

pub(crate) const SLOT_CELLS: u32 = 64;
pub(crate) const CELL_PIXELS: u32 = 4;
pub(crate) const TILE_PIXELS: u32 = SLOT_CELLS * CELL_PIXELS;
const ATLAS_SLOTS: u32 = 32;
const PITCH: u32 = SLOT_CELLS + 2;
const RING: u32 = 4 * SLOT_CELLS + 4;
const PAPER_WIDTH: u32 = ATLAS_SLOTS * SLOT_CELLS * CELL_PIXELS;
const ACTIVITY_BYTES: u64 = 16;
const SLOT_BYTES: usize = 48;
const MISSING: u32 = u32::MAX;
pub(crate) const SAMPLES: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum Rate { Thirty, FortyFive, Sixty, Ninety, OneTwenty }
const RATES: [Rate; 5] = [Rate::Thirty, Rate::FortyFive, Rate::Sixty, Rate::Ninety, Rate::OneTwenty];
impl Rate {
    pub(crate) fn per_second(self) -> u32 {
        match self { Rate::Thirty => 30, Rate::FortyFive => 45, Rate::Sixty => 60, Rate::Ninety => 90, Rate::OneTwenty => 120 }
    }
    pub(crate) fn blocking(self) -> f32 {
        match self { Rate::Thirty => 0.55, Rate::FortyFive => 0.70, Rate::Sixty => 0.75, Rate::Ninety => 0.84, Rate::OneTwenty => 0.88 }
    }
    pub(crate) fn of(hertz: u32) -> Self { RATES.into_iter().find(|rate| rate.per_second() == hertz).unwrap_or(Rate::Sixty) }
    fn by(self, offset: isize) -> Self { RATES[(self as isize + offset).clamp(0, RATES.len() as isize - 1) as usize] }
    pub(crate) fn lower(self) -> Self { self.by(-1) }
    pub(crate) fn higher(self) -> Self { self.by(1) }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Look {
    pub spread: f32,
    pub drying: f32,
    pub deposit: f32,
    pub wet_edge: f32,
    pub rim_seconds: f32,
    pub rewet_lift: f32,
    pub pin: f32,
    pub wick: f32,
}
impl Default for Look {
    fn default() -> Self {
        Self { spread: 1., drying: 1., deposit: 1., wet_edge: 4., rim_seconds: 1. / 120., rewet_lift: 6., pin: 0.05, wick: 0.02 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Dab {
    pub center: [f32; 2],
    pub radii: [f32; 2],
    pub rotation: [f32; 2],
    pub hardness: f32,
    pub water: f32,
    pub absorbance: [f32; 3],
    pub pickup: f32,
    pub flow: f32,
}
impl Dab {
    fn words(&self) -> [f32; 16] {
        let [x, y] = self.center;
        let [rx, ry] = self.radii;
        let [cos, sin] = self.rotation;
        let [r, g, b] = self.absorbance;
        [x, y, rx, ry, cos, sin, self.hardness, self.water, r, g, b, self.pickup, self.flow, 0., 0., 0.]
    }
    pub(crate) fn reach(&self) -> f32 { self.radii[0].max(self.radii[1]) * 1.07 + 4. }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Finish {
    pub mode: f32,
    pub threshold: f32,
    pub alpha_locked: bool,
    pub luma: [f32; 3],
}
impl Default for Finish {
    fn default() -> Self { Self { mode: 0., threshold: 0.5, alpha_locked: false, luma: [0.2126, 0.7152, 0.0722] } }
}

#[derive(Default)]
struct Params { dt: f32, blocking: f32, evaporation: f32, deposit: f32, wet_edge: f32, rim_decay: f32, lift: f32, pin: f32, wick: f32, spread: f32, finish: Finish }
impl Params {
    fn bytes(&self, extent: [u32; 2], grain: Grain) -> [u8; 128] {
        let Finish { mode, threshold, alpha_locked, luma: [r, g, b] } = self.finish;
        let words = [self.dt, self.blocking, self.evaporation, self.deposit, self.wet_edge, self.rim_decay, self.lift, self.pin, self.wick]
            .map(f32::to_bits).into_iter()
            .chain([0, extent[0], extent[1], self.spread.to_bits(), 0, 0, 0])
            .chain(grain.tile.iter().chain(&grain.axes).map(|v| v.to_bits()))
            .chain([mode, threshold, f32::from(u8::from(alpha_locked)), 0., r, g, b, 0.].map(f32::to_bits));
        let mut bytes = [0; 128];
        for (chunk, word) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(words) { chunk.copy_from_slice(&word.to_le_bytes()); }
        bytes
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Entry { FillPaper, Links, Step, Grow, Inject, Bake, BorderValues, HaloValues, BorderWords, HaloWords, Spare }
const ENTRIES: [(&str, &[Binding], bool); 11] = [
    ("fill_paper", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::PaperOut, Binding::PaperSource, Binding::PaperSampler], false),
    ("links", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::Paper, Binding::LinkOut], true),
    ("step", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::State, Binding::Pops, Binding::Deposit, Binding::Words,
        Binding::Link, Binding::StateOut, Binding::PopsOut, Binding::DepositOut, Binding::Activity, Binding::GatherSampler], false),
    ("grow", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::State, Binding::Words, Binding::Link, Binding::Paper, Binding::WordsOut,
        Binding::Activity], true),
    ("inject", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::State, Binding::Pops, Binding::Words, Binding::Paper,
        Binding::StateOut, Binding::PopsOut, Binding::WordsOut, Binding::Dabs], true),
    ("bake", &[Binding::Slots, Binding::Params, Binding::State, Binding::Deposit, Binding::Words, Binding::Link, Binding::Paper, Binding::GatherSampler], false),
    ("border_values", &[Binding::Slots, Binding::Dispatch, Binding::State, Binding::StateOut], false),
    ("halo_values", &[Binding::Dispatch, Binding::State, Binding::StateOut], false),
    ("border_words", &[Binding::Slots, Binding::Dispatch, Binding::Words, Binding::WordsOut], false),
    ("halo_words", &[Binding::Dispatch, Binding::Words, Binding::WordsOut], false),
    ("spare", &[Binding::Dispatch, Binding::State, Binding::Pops, Binding::Words, Binding::StateOut, Binding::PopsOut, Binding::WordsOut], false),
];
const PAGE: [Binding; 3] = [Binding::Base, Binding::PaintOut, Binding::Baked];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Binding {
    Slots, Dispatch, Params, State, Pops, Deposit, Words, Link, Paper, StateOut, PopsOut, DepositOut, WordsOut, LinkOut, PaperOut,
    Activity, Dabs, Base, PaintOut, PaperSource, PaperSampler, GatherSampler, Baked,
}
impl Binding {
    fn entry(self) -> wgpu::BindGroupLayoutEntry {
        use crate::bindings::{buffer, sampler, storage_texture, texture, texture_of};
        let stage = wgpu::ShaderStages::COMPUTE;
        let n = self as u32;
        let write = |format| storage_texture(n, stage, format, wgpu::StorageTextureAccess::WriteOnly);
        match self {
            Binding::Slots | Binding::Dispatch | Binding::Dabs => buffer(n, stage, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
            Binding::Params | Binding::Baked => buffer(n, stage, wgpu::BufferBindingType::Uniform, false, None),
            Binding::Activity => buffer(n, stage, wgpu::BufferBindingType::Storage { read_only: false }, false, None),
            Binding::State | Binding::Pops | Binding::Deposit | Binding::Paper | Binding::Base => texture(n, stage, false),
            Binding::Words | Binding::Link => texture_of(n, stage, wgpu::TextureSampleType::Uint, wgpu::TextureViewDimension::D2),
            Binding::PaperSource => texture(n, stage, true),
            Binding::PaperSampler => sampler(n, stage, wgpu::SamplerBindingType::Filtering),
            Binding::GatherSampler => sampler(n, stage, wgpu::SamplerBindingType::NonFiltering),
            Binding::StateOut | Binding::PopsOut | Binding::DepositOut => write(wgpu::TextureFormat::Rgba32Float),
            Binding::WordsOut | Binding::LinkOut => write(wgpu::TextureFormat::R32Uint),
            Binding::PaperOut => write(wgpu::TextureFormat::Rgba8Unorm),
            Binding::PaintOut => write(wgpu::TextureFormat::Rgba32Float),
        }
    }
}

pub(crate) struct Pipelines {
    layouts: Vec<wgpu::BindGroupLayout>,
    pipelines: Vec<Deferred<wgpu::ComputePipeline>>,
    sampler: wgpu::Sampler,
    gather: wgpu::Sampler,
    selection: wgpu::BindGroupLayout,
    page: wgpu::BindGroupLayout,
    unselected: wgpu::Buffer,
    step: [u32; 2],
}
impl Pipelines {
    fn new(device: &PipelineDevice, step: [u32; 2]) -> Self { Self::with_sim(device, step, include_str!("sim.wgsl")) }
    fn with_sim(device: &PipelineDevice, step: [u32; 2], sim: &str) -> Self {
        let stride = format!("const PITCH: i32 = {PITCH};");
        let source = crate::compose_wgsl(&[&stride, include_str!("../paper_sample.wgsl"), include_str!("../selection_clip.wgsl"),
            include_str!("../native_tiles/color_mode.wgsl"), sim]);
        let module = Deferred::wgsl(device, "Watercolor simulation", source);
        let selection = crate::bindings::layout(device, "Watercolor selection",
            &[crate::bindings::buffer(1, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None)]);
        let page = crate::bindings::layout(device, "Watercolor page", &PAGE.map(Binding::entry));
        let (layouts, pipelines) = ENTRIES.iter().enumerate().map(|(index, &(name, bindings, selected))| {
            let layout = crate::bindings::layout(device, name, &bindings.iter().map(|b| b.entry()).collect::<Vec<_>>());
            let second = if selected { Some(&selection) } else { (index == Entry::Bake as usize).then_some(&page) };
            let groups = [Some(&layout), second];
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(name),
                bind_group_layouts: &groups[..1 + usize::from(second.is_some())], immediate_size: 0 });
            let constants = if index == Entry::Step as usize { vec![("STEP_X", f64::from(step[0])), ("STEP_Y", f64::from(step[1]))] } else { Vec::new() };
            (layout, Deferred::specialized(device, name, &pipeline_layout, &module, name, constants))
        }).unzip();
        let unselected = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("Watercolor without selection"),
            contents: &[0; 48], usage: wgpu::BufferUsages::STORAGE });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Watercolor paper"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let gather = device.create_sampler(&wgpu::SamplerDescriptor { label: Some("Watercolor gather"), ..Default::default() });
        Self { layouts, pipelines, sampler, gather, selection, page, unselected, step }
    }
    pub(crate) fn kernels(&self) -> &[Deferred<wgpu::ComputePipeline>] { &self.pipelines }
}

fn step_group(invocations: u32) -> [u32; 2] { if invocations <= 512 { [8, 8] } else { [16, 16] } }

pub(crate) fn pipelines(r: &crate::WgpuRasterizer) -> &Arc<Pipelines> {
    r.device.watercolor_pipelines.get_or_init(|| Arc::new(Pipelines::new(&r.device, step_group(r.adapter().limits().max_compute_invocations_per_workgroup))))
}

#[derive(Clone)]
struct Plane { texture: wgpu::Texture, view: wgpu::TextureView }
impl Plane {
    fn new(device: &PipelineDevice, label: &str, size: [u32; 2], format: wgpu::TextureFormat) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        Self { texture, view }
    }
    fn resource(&self) -> wgpu::BindingResource<'_> { wgpu::BindingResource::TextureView(&self.view) }
}

#[derive(Clone)]
struct Fields { state: Plane, pops: Plane, deposit: Plane, words: Plane }
impl Fields {
    fn new(device: &PipelineDevice, cells: [u32; 2]) -> Self {
        Self {
            state: Plane::new(device, "Watercolor state", cells, wgpu::TextureFormat::Rgba32Float),
            pops: Plane::new(device, "Watercolor populations", cells, wgpu::TextureFormat::Rgba32Float),
            deposit: Plane::new(device, "Watercolor deposit", cells, wgpu::TextureFormat::Rgba32Float),
            words: Plane::new(device, "Watercolor extent", cells, wgpu::TextureFormat::R32Uint),
        }
    }
    fn planes(&self) -> [&Plane; 4] { [&self.state, &self.pops, &self.deposit, &self.words] }
}

#[derive(Clone)]
struct Atlas { rows: u32, fields: [Fields; 2], link: Plane, paper: Plane, borders: [Plane; 2] }
impl Atlas {
    fn new(device: &PipelineDevice, rows: u32) -> Self {
        let cells = [ATLAS_SLOTS * PITCH, rows * PITCH];
        let borders = [RING, rows * ATLAS_SLOTS];
        Self {
            rows,
            fields: [Fields::new(device, cells), Fields::new(device, cells)],
            link: Plane::new(device, "Watercolor links", cells, wgpu::TextureFormat::R32Uint),
            paper: Plane::new(device, "Watercolor paper", [PAPER_WIDTH, rows * SLOT_CELLS], wgpu::TextureFormat::Rgba8Unorm),
            borders: [Plane::new(device, "Watercolor border values", borders, wgpu::TextureFormat::Rgba32Float),
                Plane::new(device, "Watercolor border words", borders, wgpu::TextureFormat::R32Uint)],
        }
    }
    fn capacity(&self) -> u32 { self.rows * ATLAS_SLOTS }
    fn planes(&self) -> impl Iterator<Item = &Plane> { self.fields.iter().flat_map(Fields::planes).chain([&self.link, &self.paper]).chain(&self.borders) }
}

pub(crate) fn slot_origin(index: u32) -> [u32; 2] { [index % ATLAS_SLOTS * PITCH + 1, index / ATLAS_SLOTS * PITCH + 1] }

const AXIS: [[i32; 2]; 4] = [[1, 0], [0, 1], [-1, 0], [0, -1]];
const DIAGONAL: [[i32; 2]; 4] = [[1, 1], [-1, 1], [-1, -1], [1, -1]];

#[derive(Clone)]
struct Page { generation: u32, base: Option<wgpu::TextureView>, out: wgpu::TextureView, group: wgpu::BindGroup }

#[derive(Clone)]
pub(crate) struct Phase { parity: usize, word_parity: usize, topology_changed: bool, fresh: BTreeSet<u32>, sampled: usize, dryness: Dryness }

#[derive(Clone, Default)]
struct Dryness { steps: u64, relaid: u64, taken: Option<u64>, inked: Vec<u64>, still: Vec<bool>, mirrored: Vec<bool> }

impl Dryness {
    fn resize(&mut self, capacity: usize) { self.inked.resize(capacity, 0); self.still.resize(capacity, false); self.mirrored.resize(capacity, false); }
    fn proved(&self) -> bool { self.taken.is_some_and(|taken| self.relaid < taken && self.steps - taken < u64::from(SLOT_CELLS)) }
    fn still(&self, slot: u32) -> bool { slot == MISSING || self.still[slot as usize] }
}

#[derive(Clone)]
struct Growing { buffer: wgpu::Buffer, receipt: Option<Submission>, slots: Vec<u32>, count: usize }

impl Growing {
    fn new(device: &PipelineDevice, capacity: u32) -> Self {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some("Watercolor growth"), size: u64::from(capacity) * 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        Self { buffer, receipt: None, slots: vec![0; capacity as usize], count: 0 }
    }
    fn listed(&self) -> &[u32] { &self.slots[..self.count] }
}

#[derive(Clone)]
pub(crate) struct WetLayer {
    device: PipelineDevice,
    pipelines: Arc<Pipelines>,
    paper: wgpu::TextureView,
    grain: Grain,
    extent: [u32; 2],
    max_rows: u32,
    atlas: Atlas,
    tiles: BTreeMap<[u32; 2], u32>,
    occupants: Vec<Option<[u32; 2]>>,
    generations: Vec<u32>,
    parity: usize,
    word_parity: usize,
    slots: wgpu::Buffer,
    activity: wgpu::Buffer,
    readbacks: Vec<wgpu::Buffer>,
    sampled: usize,
    zeros: wgpu::Buffer,
    topology_changed: bool,
    fresh: BTreeSet<u32>,
    selection: wgpu::BindGroup,
    resident: wgpu::Buffer,
    around: Vec<[u32; 8]>,
    growing: Growing,
    dryness: Dryness,
    stepping: Option<(Rate, Look)>,
    step_params: wgpu::Buffer,
    finished: Option<(Finish, wgpu::Buffer)>,
    groups: BTreeMap<(Entry, usize, usize), wgpu::BindGroup>,
    pages: BTreeMap<u32, Page>,
}

impl WetLayer {
    pub(crate) fn new(device: &PipelineDevice, pipelines: Arc<Pipelines>, paper: wgpu::TextureView, grain: Grain, extent: [u32; 2]) -> Result<Self, GpuRasterError> {
        let limit = device.limits().max_texture_dimension_2d;
        if limit < PAPER_WIDTH { return Err(GpuRasterError::Invariant("the device cannot hold a watercolor atlas")); }
        let atlas = Atlas::new(device, 1);
        let capacity = atlas.capacity();
        let mut dryness = Dryness::default();
        dryness.resize(capacity as usize);
        Ok(Self {
            selection: Self::selection_group(device, &pipelines, &pipelines.unselected),
            pipelines,
            paper,
            grain,
            extent,
            max_rows: limit / PITCH,
            slots: Self::slot_buffer(device, capacity),
            activity: Self::activity_buffer(device, capacity),
            readbacks: Self::readback_ring(device, capacity),
            sampled: 0,
            zeros: device.create_buffer(&wgpu::BufferDescriptor { label: Some("Watercolor clear"), size: u64::from(SLOT_CELLS * SLOT_CELLS * 16),
                usage: wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false }),
            atlas,
            tiles: Default::default(),
            occupants: vec![None; capacity as usize],
            generations: vec![0; capacity as usize],
            parity: 0,
            word_parity: 0,
            topology_changed: false,
            fresh: Default::default(),
            resident: device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("Watercolor dispatch"), contents: &[0; 4], usage: wgpu::BufferUsages::STORAGE }),
            around: Vec::new(),
            growing: Growing::new(device, capacity),
            dryness,
            stepping: None,
            step_params: device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("Watercolor step parameters"),
                contents: &Params::default().bytes(extent, grain), usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST }),
            finished: None,
            groups: BTreeMap::new(),
            pages: BTreeMap::new(),
            device: device.clone(),
        })
    }
    fn selection_group(device: &PipelineDevice, pipelines: &Pipelines, buffer: &wgpu::Buffer) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("Watercolor selection"), layout: &pipelines.selection,
            entries: &[wgpu::BindGroupEntry { binding: 1, resource: buffer.as_entire_binding() }] })
    }
    pub(crate) fn select(&mut self, selection: Option<&wgpu::Buffer>) {
        self.selection = Self::selection_group(&self.device, &self.pipelines, selection.unwrap_or(&self.pipelines.unselected));
        self.topology_changed = true;
        self.fresh.extend(self.tiles.values());
    }
    pub(crate) fn extent(&self) -> [u32; 2] { self.extent }
    pub(crate) fn phase(&self) -> Phase {
        Phase {
            parity: self.parity, word_parity: self.word_parity, topology_changed: self.topology_changed, fresh: self.fresh.clone(), sampled: self.sampled,
            dryness: self.dryness.clone(),
        }
    }
    pub(crate) fn set_phase(&mut self, phase: Phase) {
        Phase { parity: self.parity, word_parity: self.word_parity, topology_changed: self.topology_changed, fresh: self.fresh, sampled: self.sampled, dryness: self.dryness } = phase;
    }
    pub(crate) fn steps(&self) -> u64 { self.dryness.steps }
    pub(crate) fn observe(&mut self, taken: u64) {
        self.dryness.taken = Some(taken);
        self.dryness.still.fill(false);
    }
    pub(crate) fn quiet(&mut self, slot: u32) {
        let dryness = &mut self.dryness;
        dryness.still[slot as usize] = dryness.taken.is_some_and(|taken| dryness.inked[slot as usize] < taken);
    }
    fn grow_list(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads) -> Result<u32, GpuRasterError> {
        let proved = self.dryness.proved();
        let Self { tiles, around, dryness, growing, .. } = self;
        growing.count = 0;
        for &slot in tiles.values() {
            let dry = proved && dryness.still(slot) && around[slot as usize].iter().all(|&other| dryness.still(other));
            let mirrored = std::mem::replace(&mut dryness.mirrored[slot as usize], dry);
            if !(dry && mirrored) {
                growing.slots[growing.count] = slot;
                growing.count += 1;
            }
        }
        if growing.count == 0 { return Ok(0); }
        let receipt = encoder.submission();
        let first = !growing.receipt.as_ref().is_some_and(|held| held.same(&receipt));
        growing.receipt = Some(receipt);
        let commands = if first { encoder.prologue() } else { &mut **encoder };
        uploads.write_mapped(commands, &growing.buffer, 0, 4 * growing.count as u64, |mapped| crate::vector::fill_words(mapped, 0, growing.listed().iter().copied()))?;
        Ok(growing.count as u32)
    }
    const ROW_BYTES: u64 = (ATLAS_SLOTS * PITCH * PITCH) as u64 * 108 + (PAPER_WIDTH * SLOT_CELLS * 4) as u64 + (ATLAS_SLOTS * RING) as u64 * 20
        + ATLAS_SLOTS as u64 * (ACTIVITY_BYTES * (1 + SAMPLES as u64) + SLOT_BYTES as u64);
    pub(crate) fn atlas_bytes(tiles: usize) -> u64 { u64::from(tiles.div_ceil(ATLAS_SLOTS as usize).max(1).next_power_of_two() as u32) * Self::ROW_BYTES }
    pub(crate) fn bytes(&self) -> u64 {
        self.atlas.planes().map(|plane| crate::texture_bytes(&plane.texture)).sum::<u64>() + self.activity.size() * (1 + SAMPLES as u64) + self.slots.size()
    }
    pub(crate) fn growth_bytes(&self, tiles: usize) -> u64 {
        let free = self.occupants.iter().filter(|occupant| occupant.is_none()).count();
        if tiles <= free { return 0; }
        let mut rows = self.atlas.rows;
        while ((rows * ATLAS_SLOTS) as usize) < self.tiles.len() + tiles { rows *= 2; }
        self.bytes() / u64::from(self.atlas.rows) * u64::from(rows.min(self.max_rows))
    }
    fn slot_buffer(device: &PipelineDevice, capacity: u32) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor { label: Some("Watercolor slots"), size: u64::from(capacity) * SLOT_BYTES as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })
    }
    fn activity_buffer(device: &PipelineDevice, capacity: u32) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor { label: Some("Watercolor activity"), size: u64::from(capacity) * ACTIVITY_BYTES,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })
    }
    pub(crate) fn slot(&self, tile: [u32; 2]) -> Option<u32> { self.tiles.get(&tile).copied() }
    fn readback_ring(device: &PipelineDevice, capacity: u32) -> Vec<wgpu::Buffer> {
        (0..SAMPLES).map(|_| device.create_buffer(&wgpu::BufferDescriptor { label: Some("Watercolor activity readback"), size: u64::from(capacity) * ACTIVITY_BYTES,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })).collect()
    }
    pub(crate) fn sample(&mut self, encoder: &mut CommandEncoder) -> (wgpu::Buffer, u64) {
        let span = u64::from(self.tiles.values().max().map_or(1, |&slot| slot + 1)) * ACTIVITY_BYTES;
        let readback = self.readbacks[self.sampled % SAMPLES].clone();
        self.sampled += 1;
        encoder.copy_buffer_to_buffer(&self.activity, 0, &readback, 0, span);
        encoder.clear_buffer(&self.activity, 0, Some(span));
        (readback, span)
    }
    #[cfg(test)]
    pub(crate) fn activity(&self) -> &wgpu::Buffer { &self.activity }
    pub(crate) fn tiles(&self) -> impl Iterator<Item = [u32; 2]> + '_ { self.tiles.keys().copied() }
    pub(crate) fn residents(&self) -> Vec<(u32, [u32; 2], u32)> {
        self.tiles.iter().map(|(&tile, &slot)| (slot, tile, self.generations[slot as usize])).collect()
    }
    pub(crate) fn resident(&self, slot: u32) -> Option<([u32; 2], u32)> {
        Some(((*self.occupants.get(slot as usize)?)?, self.generations[slot as usize]))
    }

    pub(crate) fn allocate(&mut self, encoder: &mut CommandEncoder, tile: [u32; 2]) -> Option<u32> {
        if let Some(&slot) = self.tiles.get(&tile) { return Some(slot); }
        if !self.occupants.iter().any(Option::is_none) { self.grow_atlas(encoder)?; }
        let slot = self.occupants.iter().position(Option::is_none)? as u32;
        self.occupants[slot as usize] = Some(tile);
        self.generations[slot as usize] += 1;
        self.tiles.insert(tile, slot);
        for plane in self.atlas.fields.iter().flat_map(Fields::planes).chain([&self.atlas.link]) {
            clear_slot(encoder, &self.zeros, &plane.texture, slot);
        }
        encoder.clear_buffer(&self.activity, u64::from(slot) * ACTIVITY_BYTES, Some(ACTIVITY_BYTES));
        self.fresh.insert(slot);
        self.topology_changed = true;
        Some(slot)
    }
    #[cfg(test)]
    pub(crate) fn release(&mut self, tile: [u32; 2]) {
        if let Some(slot) = self.tiles.remove(&tile) {
            self.occupants[slot as usize] = None;
            self.pages.remove(&slot);
            self.fresh.remove(&slot);
            self.topology_changed = true;
        }
    }
    fn grow_atlas(&mut self, encoder: &mut CommandEncoder) -> Option<()> {
        let rows = (self.atlas.rows * 2).min(self.max_rows);
        if rows == self.atlas.rows { return None; }
        let atlas = Atlas::new(&self.device, rows);
        for (from, to) in self.atlas.planes().zip(atlas.planes()) {
            encoder.copy_texture_to_texture(from.texture.as_image_copy(), to.texture.as_image_copy(), from.texture.size());
        }
        let capacity = atlas.capacity();
        let activity = Self::activity_buffer(&self.device, capacity);
        encoder.copy_buffer_to_buffer(&self.activity, 0, &activity, 0, self.activity.size());
        self.atlas = atlas;
        self.activity = activity;
        self.readbacks = Self::readback_ring(&self.device, capacity);
        self.slots = Self::slot_buffer(&self.device, capacity);
        self.occupants.resize(capacity as usize, None);
        self.generations.resize(capacity as usize, 0);
        self.dryness.resize(capacity as usize);
        self.growing = Growing::new(&self.device, capacity);
        self.groups.clear();
        self.topology_changed = true;
        Some(())
    }
    fn neighbour(&self, tile: [u32; 2], offset: [i32; 2]) -> u32 {
        let x = i64::from(tile[0]) + i64::from(offset[0]);
        let y = i64::from(tile[1]) + i64::from(offset[1]);
        if x < 0 || y < 0 { return MISSING; }
        self.tiles.get(&[x as u32, y as u32]).copied().unwrap_or(MISSING)
    }
    pub(crate) fn prepare(&mut self, encoder: &mut CommandEncoder) {
        if !self.topology_changed { return; }
        let mut bytes = vec![0u8; self.atlas.capacity() as usize * SLOT_BYTES];
        let mut around = vec![[MISSING; 8]; self.atlas.capacity() as usize];
        for (&tile, &slot) in &self.tiles {
            let present = (-1..=1).flat_map(|y| (-1..=1).map(move |x| [x, y])).enumerate()
                .filter(|&(_, offset)| self.neighbour(tile, offset) != MISSING).fold(0, |mask, (bit, _)| mask | 1 << bit);
            around[slot as usize] = std::array::from_fn(|i| self.neighbour(tile, [AXIS, DIAGONAL].as_flattened()[i]));
            let words = [tile[0], tile[1], present, 0].into_iter().chain(around[slot as usize]);
            let start = slot as usize * SLOT_BYTES;
            for (chunk, word) in bytes[start..start + SLOT_BYTES].as_chunks_mut::<4>().0.iter_mut().zip(words) { chunk.copy_from_slice(&word.to_le_bytes()); }
        }
        let staging = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("Watercolor slot upload"), contents: &bytes, usage: wgpu::BufferUsages::COPY_SRC });
        encoder.copy_buffer_to_buffer(&staging, 0, &self.slots, 0, bytes.len() as u64);
        self.topology_changed = false;
        self.around = around;
        self.dryness.relaid = self.dryness.steps;
        self.dryness.mirrored.fill(false);
        let fresh: Vec<u32> = std::mem::take(&mut self.fresh).into_iter().collect();
        let relinked: BTreeSet<u32> = fresh.iter().flat_map(|&slot| {
            let tile = self.occupants[slot as usize].unwrap();
            AXIS.iter().map(move |&offset| (tile, offset))
        }).map(|(tile, offset)| self.neighbour(tile, offset)).filter(|&slot| slot != MISSING).chain(fresh.iter().copied()).collect();
        let params = self.params(Params::default());
        let fresh_list = self.list(&fresh);
        self.dispatch(encoder, Entry::FillPaper, &[
            self.slots.as_entire_binding(), fresh_list.as_entire_binding(), params.as_entire_binding(), self.atlas.paper.resource(),
            wgpu::BindingResource::TextureView(&self.paper), wgpu::BindingResource::Sampler(&self.pipelines.sampler),
        ], [TILE_PIXELS / 16, SLOT_CELLS / 16, fresh.len() as u32]);
        let relinked: Vec<u32> = relinked.into_iter().collect();
        let relinked_list = self.list(&relinked);
        self.dispatch(encoder, Entry::Links, &[
            self.slots.as_entire_binding(), relinked_list.as_entire_binding(), params.as_entire_binding(), self.atlas.paper.resource(), self.atlas.link.resource(),
        ], [SLOT_CELLS / 16, SLOT_CELLS / 16, relinked.len() as u32]);
        let resident: Vec<u32> = self.tiles.values().copied().collect();
        let resident_list = self.list(&resident);
        let current = &self.atlas.fields[self.parity];
        for haloed in [&current.state, &current.pops, &current.deposit, &self.atlas.fields[self.word_parity].words, &self.atlas.link] {
            let (border, gather, fill) = match haloed.texture.format() {
                wgpu::TextureFormat::R32Uint => (&self.atlas.borders[1], Entry::BorderWords, Entry::HaloWords),
                _ => (&self.atlas.borders[0], Entry::BorderValues, Entry::HaloValues),
            };
            let groups = [RING.div_ceil(64), 1, resident.len() as u32];
            self.dispatch(encoder, gather, &[self.slots.as_entire_binding(), resident_list.as_entire_binding(), haloed.resource(), border.resource()], groups);
            self.dispatch(encoder, fill, &[resident_list.as_entire_binding(), border.resource(), haloed.resource()], groups);
        }
        self.resident = resident_list;
        self.groups.retain(|&(entry, ..), _| entry == Entry::Bake);
    }
    fn list(&self, slots: &[u32]) -> wgpu::Buffer {
        let bytes: Vec<u8> = slots.iter().flat_map(|s| s.to_le_bytes()).collect();
        let contents = if bytes.is_empty() { &[0; 4][..] } else { &bytes };
        self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("Watercolor dispatch"), contents, usage: wgpu::BufferUsages::STORAGE })
    }
    fn params(&self, params: Params) -> wgpu::Buffer {
        self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("Watercolor parameters"),
            contents: &params.bytes(self.extent, self.grain), usage: wgpu::BufferUsages::UNIFORM })
    }

    fn bind(&self, layout: &wgpu::BindGroupLayout, name: &str, bindings: &[Binding], resources: &[wgpu::BindingResource<'_>]) -> wgpu::BindGroup {
        assert_eq!(bindings.len(), resources.len(), "{name}");
        let entries: Vec<wgpu::BindGroupEntry> = bindings.iter().zip(resources)
            .map(|(&binding, resource)| wgpu::BindGroupEntry { binding: binding as u32, resource: resource.clone() }).collect();
        self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some(name), layout, entries: &entries })
    }
    fn cached(&mut self, entry: Entry, resources: impl FnOnce(&Self) -> wgpu::BindGroup) -> wgpu::BindGroup {
        let key = (entry, self.parity, self.word_parity);
        if !self.groups.contains_key(&key) { self.groups.insert(key, resources(self)); }
        self.groups[&key].clone()
    }
    fn bound(&self, entry: Entry, resources: &[wgpu::BindingResource<'_>]) -> wgpu::BindGroup {
        let (name, bindings, _) = ENTRIES[entry as usize];
        self.bind(&self.pipelines.layouts[entry as usize], name, bindings, resources)
    }
    fn run(&self, encoder: &mut CommandEncoder, entry: Entry, groups: &[&wgpu::BindGroup], workgroups: [u32; 3]) {
        let pass = encoder.compute_pass();
        pass.set_pipeline(self.pipelines.pipelines[entry as usize].compile());
        for (index, group) in groups.iter().enumerate() { pass.set_bind_group(index as u32, *group, &[]); }
        pass.dispatch_workgroups(workgroups[0], workgroups[1], workgroups[2]);
    }

    fn dispatch(&self, encoder: &mut CommandEncoder, entry: Entry, resources: &[wgpu::BindingResource<'_>], groups: [u32; 3]) {
        if groups[2] == 0 { return; }
        let group = self.bound(entry, resources);
        self.run(encoder, entry, &[&group, &self.selection][..1 + usize::from(ENTRIES[entry as usize].2)], groups);
    }

    pub(crate) fn inject(&mut self, encoder: &mut CommandEncoder, dabs: &[Dab]) {
        self.prepare(encoder);
        let touched = self.touched(dabs);
        if touched.is_empty() { return; }
        for &slot in &touched {
            self.dryness.inked[slot as usize] = self.dryness.steps;
            self.dryness.still[slot as usize] = false;
            self.dryness.mirrored[slot as usize] = false;
        }
        let words: Vec<u8> = dabs.iter().flat_map(Dab::words).flat_map(f32::to_le_bytes).collect();
        let buffer = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("Watercolor dabs"), contents: &words, usage: wgpu::BufferUsages::STORAGE });
        let list = self.list(&touched);
        let params = self.params(Params::default());
        let (current, spare) = (&self.atlas.fields[self.parity], &self.atlas.fields[1 - self.parity]);
        let (words, spare_words) = (&self.atlas.fields[self.word_parity].words, &self.atlas.fields[1 - self.word_parity].words);
        self.dispatch(encoder, Entry::Spare, &[
            list.as_entire_binding(), current.state.resource(), current.pops.resource(), words.resource(), spare.state.resource(), spare.pops.resource(),
            spare_words.resource(),
        ], [SLOT_CELLS / 16, SLOT_CELLS / 16, touched.len() as u32]);
        self.dispatch(encoder, Entry::Inject, &[
            self.slots.as_entire_binding(), list.as_entire_binding(), params.as_entire_binding(), spare.state.resource(), spare.pops.resource(),
            spare_words.resource(), self.atlas.paper.resource(), current.state.resource(), current.pops.resource(),
            words.resource(), buffer.as_entire_binding(),
        ], [SLOT_CELLS / 16, SLOT_CELLS / 16, touched.len() as u32]);
    }
    fn touched(&self, dabs: &[Dab]) -> Vec<u32> {
        let tile = |v: f32| (v / TILE_PIXELS as f32).floor().max(0.) as u32;
        let mut touched = BTreeSet::new();
        for dab in dabs.iter().filter(|dab| dab.flow > 0.) {
            let reach = dab.reach();
            for y in tile(dab.center[1] - reach)..=tile(dab.center[1] + reach) {
                for x in tile(dab.center[0] - reach)..=tile(dab.center[0] + reach) {
                    touched.extend(self.slot([x, y]));
                }
            }
        }
        touched.into_iter().collect()
    }

    pub(crate) fn step(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads, tick: Tick, look: Look) -> Result<(), GpuRasterError> {
        self.prepare(encoder);
        if self.tiles.is_empty() { return Ok(()); }
        if self.stepping != Some((tick.rate, look)) {
            let dt = 1. / tick.rate.per_second() as f32;
            let params = Params {
                dt,
                blocking: tick.rate.blocking(),
                spread: look.spread,
                evaporation: look.drying,
                deposit: look.deposit,
                wet_edge: look.wet_edge,
                rim_decay: 1. - (-dt / look.rim_seconds.max(1. / 120.)).exp(),
                lift: look.rewet_lift,
                pin: look.pin,
                wick: look.wick,
                finish: Finish::default(),
            };
            let staging = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("Watercolor step parameter upload"),
                contents: &params.bytes(self.extent, self.grain), usage: wgpu::BufferUsages::COPY_SRC });
            encoder.copy_buffer_to_buffer(&staging, 0, &self.step_params, 0, staging.size());
            self.stepping = Some((tick.rate, look));
        }
        let groups = [SLOT_CELLS / self.pipelines.step[0], SLOT_CELLS / self.pipelines.step[1], self.tiles.len() as u32];
        let (input, output) = (self.parity, 1 - self.parity);
        let growing = if tick.grow { self.grow_list(encoder, uploads)? } else { 0 };
        if growing != 0 {
            let group = self.cached(Entry::Grow, |layer| {
                let fields = &layer.atlas.fields;
                layer.bound(Entry::Grow, &[
                    layer.slots.as_entire_binding(), layer.growing.buffer.as_entire_binding(), layer.step_params.as_entire_binding(),
                    fields[input].state.resource(), fields[layer.word_parity].words.resource(), layer.atlas.link.resource(), layer.atlas.paper.resource(),
                    fields[1 - layer.word_parity].words.resource(), layer.activity.as_entire_binding(),
                ])
            });
            self.run(encoder, Entry::Grow, &[&group, &self.selection], [SLOT_CELLS / 16, SLOT_CELLS / 16, growing]);
        }
        let group = self.cached(Entry::Step, |layer| {
            let fields = &layer.atlas.fields;
            layer.bound(Entry::Step, &[
                layer.slots.as_entire_binding(), layer.resident.as_entire_binding(), layer.step_params.as_entire_binding(),
                fields[input].state.resource(), fields[input].pops.resource(), fields[input].deposit.resource(), fields[layer.word_parity].words.resource(),
                layer.atlas.link.resource(), fields[output].state.resource(), fields[output].pops.resource(), fields[output].deposit.resource(),
                layer.activity.as_entire_binding(), wgpu::BindingResource::Sampler(&layer.pipelines.gather),
            ])
        });
        self.run(encoder, Entry::Step, &[&group], groups);
        self.parity = output;
        if tick.grow { self.word_parity = 1 - self.word_parity; }
        self.dryness.steps += 1;
        Ok(())
    }

    pub(crate) fn bake(&mut self, encoder: &mut CommandEncoder, tile: [u32; 2], base: Option<&wgpu::TextureView>, out: &wgpu::TextureView, finish: Finish) {
        self.prepare(encoder);
        let Some(slot) = self.slot(tile) else { return };
        if self.finished.as_ref().is_none_or(|(finished, _)| *finished != finish) {
            self.finished = Some((finish, self.params(Params { finish, ..Default::default() })));
            self.groups.retain(|&(entry, ..), _| entry != Entry::Bake);
        }
        let fields = self.cached(Entry::Bake, |layer| {
            let fields = &layer.atlas.fields[layer.parity];
            layer.bound(Entry::Bake, &[
                layer.slots.as_entire_binding(), layer.finished.as_ref().unwrap().1.as_entire_binding(), fields.state.resource(), fields.deposit.resource(),
                layer.atlas.fields[layer.word_parity].words.resource(), layer.atlas.link.resource(), layer.atlas.paper.resource(),
                wgpu::BindingResource::Sampler(&layer.pipelines.gather),
            ])
        });
        let generation = self.generations[slot as usize];
        if self.pages.get(&slot).is_none_or(|page| page.generation != generation || page.base.as_ref() != base || page.out != *out) {
            let index = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("Watercolor baked slot"),
                contents: &[slot, u32::from(base.is_some()), 0, 0].map(u32::to_le_bytes).concat(), usage: wgpu::BufferUsages::UNIFORM });
            let group = self.bind(&self.pipelines.page, "Watercolor page", &PAGE, &[
                wgpu::BindingResource::TextureView(base.unwrap_or(&self.paper)), wgpu::BindingResource::TextureView(out), index.as_entire_binding(),
            ]);
            self.pages.insert(slot, Page { generation, base: base.cloned(), out: out.clone(), group });
        }
        self.run(encoder, Entry::Bake, &[&fields, &self.pages[&slot].group], [TILE_PIXELS / 16, TILE_PIXELS / 16, 1]);
    }

    #[cfg(test)]
    fn slot_regions(&self, slot: u32) -> Vec<(wgpu::TexelCopyTextureInfo<'_>, wgpu::Extent3d)> {
        let [x, y] = [slot % ATLAS_SLOTS * TILE_PIXELS, slot / ATLAS_SLOTS * SLOT_CELLS];
        let paper = wgpu::TexelCopyTextureInfo { origin: wgpu::Origin3d { x, y, z: 0 }, ..self.atlas.paper.texture.as_image_copy() };
        self.atlas.fields.iter().flat_map(Fields::planes).chain([&self.atlas.link]).map(|plane| (slot_copy(&plane.texture, slot), SLOT_EXTENT))
            .chain([(paper, wgpu::Extent3d { width: TILE_PIXELS, ..SLOT_EXTENT })]).collect()
    }

    #[cfg(test)]
    fn fields(&self) -> [&wgpu::Texture; 4] {
        let current = &self.atlas.fields[self.parity];
        [&current.state.texture, &current.pops.texture, &current.deposit.texture, &self.atlas.fields[self.word_parity].words.texture]
    }
}

fn slot_copy(texture: &wgpu::Texture, slot: u32) -> wgpu::TexelCopyTextureInfo<'_> {
    let [x, y] = slot_origin(slot);
    wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d { x, y, z: 0 }, aspect: wgpu::TextureAspect::All }
}
const SLOT_EXTENT: wgpu::Extent3d = wgpu::Extent3d { width: SLOT_CELLS, height: SLOT_CELLS, depth_or_array_layers: 1 };

fn clear_slot(encoder: &mut CommandEncoder, zeros: &wgpu::Buffer, texture: &wgpu::Texture, slot: u32) {
    let row = SLOT_CELLS * texture.format().block_copy_size(None).unwrap();
    encoder.copy_buffer_to_texture(
        wgpu::TexelCopyBufferInfo { buffer: zeros, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(SLOT_CELLS) } },
        slot_copy(texture, slot), SLOT_EXTENT);
}
