use crate::{deferred::Deferred, paper::Grain, submission::{CommandEncoder, Submission}, GpuRasterError, PipelineDevice, Uploads};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use wgpu::util::DeviceExt;

mod coarse;
mod frame;
mod timeline;
mod wet;
#[cfg(test)]
mod frame_tests;
#[cfg(test)]
mod tests;

pub(crate) use coarse::{CoarseForce, MAX_DV_PER_SAMPLE};
pub(crate) use frame::Legacy;
pub(crate) use timeline::{Tick, Timeline};
pub(crate) use wet::{simulated, simulates, Lease, Op, Plan, Timing, Wet};

pub(crate) const SLOT_CELLS: u32 = 64;
pub(crate) const CELL_PIXELS: u32 = 4;
pub(crate) const TILE_PIXELS: u32 = SLOT_CELLS * CELL_PIXELS;
const ATLAS_SLOTS: u32 = 32;
const PITCH: u32 = SLOT_CELLS + 2;
const DISPATCH_SLOTS: usize = 4096;
const DISPATCH_BYTES: usize = DISPATCH_SLOTS * 4;
const BRUSH_SLOTS: u32 = 8;
const BRUSH_RECORD_BYTES: u64 = BRUSH_SLOTS as u64 * 128;
const BRUSH_DELTA_BYTES: u64 = BRUSH_SLOTS as u64 * 32;
pub(crate) const BAKE_BATCH: usize = 12;
const REACH_COLS: u32 = 4;
const REACH_ROWS: u32 = SLOT_CELLS + 10;
const REACH_H_BYTES: u64 = (PITCH * REACH_ROWS * BAKE_BATCH as u32 * 8) as u64;
const BAKE_PREP_W: u32 = PITCH * REACH_COLS;
const BAKE_PREP_H: u32 = PITCH * (BAKE_BATCH as u32 / REACH_COLS);
const BAKE_PREP_BYTES: u64 = 2 * (BAKE_PREP_W * BAKE_PREP_H * 8) as u64;
const REACH_CHUNKS: usize = 32;
const REACH_STRIDE: u64 = 256;
const BAKE_META_SIZE: u64 = 208;
const REACH_SLOTS_BYTES: u64 = REACH_CHUNKS as u64 * REACH_STRIDE;
const FINE_FIXED_BYTES: u64 = BRUSH_RECORD_BYTES + BRUSH_DELTA_BYTES + REACH_H_BYTES + BAKE_PREP_BYTES + REACH_SLOTS_BYTES
    + SAMPLES as u64 * coarse::STATE_FLAGS_BYTES;
const RING: u32 = 4 * SLOT_CELLS + 4;
const PAPER_WIDTH: u32 = ATLAS_SLOTS * SLOT_CELLS * CELL_PIXELS;
const ACTIVITY_BYTES: u64 = 20;
const TILE_FLAGS_BYTES: u64 = 16;
const SLOT_BYTES: usize = 48;
const MISSING: u32 = u32::MAX;
pub(crate) const SAMPLES: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Look {
    pub drying: f32,
    pub rewet_lift: f32,
    pub pin: f32,
}
impl Default for Look {
    fn default() -> Self {
        Self { drying: 1., rewet_lift: 1., pin: 0.7 }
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
struct Params {
    evaporation: f32,
    relift: f32,
    pin: f32,
    finish: Finish,
}
impl Params {
    fn bytes(&self, extent: [u32; 2], grain: Grain) -> [u8; 96] {
        let Finish { mode, threshold, alpha_locked, luma: [r, g, b] } = self.finish;
        let words = [self.evaporation, self.relift, self.pin]
            .map(f32::to_bits).into_iter()
            .chain([0, extent[0], extent[1], 0, 0])
            .chain(grain.tile.iter().chain(&grain.axes).map(|v| v.to_bits()))
            .chain([mode, threshold, f32::from(u8::from(alpha_locked)), 0., r, g, b, 0.].map(f32::to_bits));
        let mut bytes = [0; 96];
        for (chunk, word) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(words) { chunk.copy_from_slice(&word.to_le_bytes()); }
        bytes
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Entry {
    FillPaper, Links, TopoUpdate, ClearTopoDirty, FluxLbm, Settle, ReduceActivity, Grow, Spare, Inject,
    ReachH, ReachV, ClearReachDirty, BakePrep, BakeSample, BorderValues, HaloValues, BorderWords, HaloWords, BorderLinks, HaloLinks,
}
const ENTRIES: [(&str, &[Binding], bool); 21] = [
    ("fill_paper", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::PaperOut, Binding::PaperSource, Binding::PaperSampler], false),
    ("links", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::Paper, Binding::LinkOut], true),
    ("topo_update", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::State, Binding::Words, Binding::Link, Binding::LinkOut, Binding::TileFlagsRo], false),
    ("clear_topo_dirty", &[Binding::Dispatch, Binding::TileFlags], false),
    ("flux_lbm", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::State, Binding::Pops, Binding::Link, Binding::PopsOut,
        Binding::TileFlagsRo, Binding::FluxAOut, Binding::FluxBOut, Binding::StepParity], false),
    ("settle", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::State, Binding::Deposit, Binding::Link, Binding::StateOut, Binding::DepositOut,
        Binding::TileFlagsRo, Binding::FluxA, Binding::FluxB, Binding::ActR32Out, Binding::StepParity], false),
    ("reduce_activity", &[Binding::Slots, Binding::Dispatch, Binding::Activity, Binding::TileFlags, Binding::ActR32, Binding::StepParity], false),
    ("grow", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::State, Binding::Words, Binding::Link, Binding::Paper, Binding::WordsOut,
        Binding::Activity, Binding::GatherSampler, Binding::TileFlags], true),
    ("spare", &[Binding::Slots, Binding::Dispatch, Binding::State, Binding::Pops, Binding::Words, Binding::StateOut, Binding::PopsOut, Binding::WordsOut,
        Binding::Dabs], false),
    ("inject", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::State, Binding::Pops, Binding::Deposit, Binding::Words, Binding::Link,
        Binding::Paper, Binding::StateOut, Binding::PopsOut, Binding::WordsOut, Binding::Dabs, Binding::TileFlags, Binding::StepParity], true),
    ("reach_h", &[Binding::Slots, Binding::Params, Binding::State, Binding::Deposit, Binding::Link, Binding::ReachHOut, Binding::BakeBatch,
        Binding::TileFlagsRo], false),
    ("reach_v", &[Binding::Params, Binding::ReachH, Binding::ReachOut, Binding::BakeBatch, Binding::TileFlagsRo], false),
    ("clear_reach_dirty", &[Binding::BakeBatch, Binding::TileFlags], false),
    ("bake_prep", &[Binding::Params, Binding::State, Binding::Deposit, Binding::Link, Binding::PaperSource, Binding::PaperSampler,
        Binding::BakeBatch, Binding::PrepAOut, Binding::PrepBOut], false),
    ("bake_sample", &[Binding::Params, Binding::Words, Binding::Paper, Binding::Reach, Binding::PrepA, Binding::PrepB, Binding::LinearClamp,
        Binding::BatchIndex], false),
    ("border_values", &[Binding::Slots, Binding::Dispatch, Binding::State, Binding::StateOut], false),
    ("halo_values", &[Binding::Dispatch, Binding::State, Binding::StateOut], false),
    ("border_words", &[Binding::Slots, Binding::Dispatch, Binding::Words, Binding::WordsOut], false),
    ("halo_words", &[Binding::Dispatch, Binding::Words, Binding::WordsOut], false),
    ("border_links", &[Binding::Slots, Binding::Dispatch, Binding::Link, Binding::LinkOut], false),
    ("halo_links", &[Binding::Dispatch, Binding::Link, Binding::LinkOut], false),
];
const PAGE: [Binding; 3] = [Binding::Base, Binding::PaintOut, Binding::Baked];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Binding {
    Slots, Dispatch, Params, State, Pops, Deposit, Words, Link, Paper, StateOut, PopsOut, DepositOut, WordsOut, LinkOut, PaperOut,
    Activity, Dabs, Base, PaintOut, PaperSource, PaperSampler, GatherSampler, Baked, ReachH, Reach, ReachHOut, ReachOut, BakeBatch,
    TileFlags, TileFlagsRo, FluxA, FluxB, FluxAOut, FluxBOut, ActR32, ActR32Out, PrepA, PrepB, PrepAOut, PrepBOut,
    LinearClamp, StepParity, BatchIndex,
}
impl Binding {
    fn entry(self) -> wgpu::BindGroupLayoutEntry {
        use crate::bindings::{buffer, sampler, storage_texture, texture, texture_of};
        let stage = wgpu::ShaderStages::COMPUTE;
        let n = self as u32;
        let write = |format| storage_texture(n, stage, format, wgpu::StorageTextureAccess::WriteOnly);
        match self {
            Binding::Slots | Binding::Dabs | Binding::TileFlagsRo => buffer(n, stage, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
            Binding::Dispatch | Binding::Params | Binding::Baked | Binding::StepParity => buffer(n, stage, wgpu::BufferBindingType::Uniform, false, None),
            Binding::BakeBatch => buffer(n, stage, wgpu::BufferBindingType::Uniform, true, wgpu::BufferSize::new(BAKE_META_SIZE)),
            Binding::BatchIndex => buffer(n, stage, wgpu::BufferBindingType::Uniform, true, wgpu::BufferSize::new(16)),
            Binding::Activity | Binding::TileFlags => buffer(n, stage, wgpu::BufferBindingType::Storage { read_only: false }, false, None),
            Binding::State | Binding::Pops | Binding::Deposit | Binding::Paper | Binding::Base | Binding::Reach => texture(n, stage, false),
            Binding::Words | Binding::Link | Binding::ReachH | Binding::FluxA | Binding::FluxB | Binding::ActR32 => {
                texture_of(n, stage, wgpu::TextureSampleType::Uint, wgpu::TextureViewDimension::D2)
            }
            Binding::PaperSource | Binding::PrepA | Binding::PrepB => texture(n, stage, true),
            Binding::PaperSampler | Binding::LinearClamp => sampler(n, stage, wgpu::SamplerBindingType::Filtering),
            Binding::GatherSampler => sampler(n, stage, wgpu::SamplerBindingType::NonFiltering),
            Binding::StateOut | Binding::PopsOut | Binding::DepositOut | Binding::PaintOut => write(wgpu::TextureFormat::Rgba32Float),
            Binding::WordsOut | Binding::ActR32Out => write(wgpu::TextureFormat::R32Uint),
            Binding::LinkOut | Binding::ReachHOut => write(wgpu::TextureFormat::Rg32Uint),
            Binding::FluxAOut | Binding::FluxBOut => write(wgpu::TextureFormat::Rgba32Uint),
            Binding::PrepAOut | Binding::PrepBOut => write(wgpu::TextureFormat::Rgba16Float),
            Binding::ReachOut => write(wgpu::TextureFormat::R32Float),
            Binding::PaperOut => write(wgpu::TextureFormat::Rgba8Unorm),
        }
    }
}

pub(crate) struct Pipelines {
    layouts: Vec<wgpu::BindGroupLayout>,
    pipelines: Vec<Deferred<wgpu::ComputePipeline>>,
    coarse: coarse::CoarsePipelines,
    all_kernels: Vec<Deferred<wgpu::ComputePipeline>>,
    sampler: wgpu::Sampler,
    linear_clamp: wgpu::Sampler,
    gather: wgpu::Sampler,
    selection: wgpu::BindGroupLayout,
    page: wgpu::BindGroupLayout,
    unselected: wgpu::Buffer,
    parity: [wgpu::Buffer; 2],
    batch_indices: wgpu::Buffer,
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
        let (layouts, pipelines): (Vec<_>, Vec<_>) = ENTRIES.iter().enumerate().map(|(index, &(name, bindings, selected))| {
            let layout = crate::bindings::layout(device, name, &bindings.iter().map(|b| b.entry()).collect::<Vec<_>>());
            let second = if selected { Some(&selection) } else { (index == Entry::BakeSample as usize).then_some(&page) };
            let groups = [Some(&layout), second];
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(name),
                bind_group_layouts: &groups[..1 + usize::from(second.is_some())], immediate_size: 0 });
            let constants = if matches!(index, i if i == Entry::FluxLbm as usize || i == Entry::Settle as usize) {
                vec![("STEP_X", f64::from(step[0])), ("STEP_Y", f64::from(step[1]))]
            } else {
                Vec::new()
            };
            (layout, Deferred::specialized(device, name, &pipeline_layout, &module, name, constants))
        }).unzip();
        let coarse = coarse::CoarsePipelines::new(device);
        let all_kernels = pipelines.iter().chain(coarse.kernels()).cloned().collect();
        let unselected = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("Watercolor without selection"),
            contents: &[0; 48], usage: wgpu::BufferUsages::STORAGE });
        let parity = [0u32, 1u32].map(|p| device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Watercolor parity"),
            contents: &[p, 0, 0, 0].map(u32::to_le_bytes).concat(),
            usage: wgpu::BufferUsages::UNIFORM,
        }));
        let mut batch_bytes = vec![0u8; BAKE_BATCH * REACH_STRIDE as usize];
        for i in 0..BAKE_BATCH {
            batch_bytes[i * REACH_STRIDE as usize..i * REACH_STRIDE as usize + 4].copy_from_slice(&(i as u32).to_le_bytes());
        }
        let batch_indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Watercolor bake batch indices"),
            contents: &batch_bytes,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Watercolor paper"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let linear_clamp = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Watercolor linear clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let gather = device.create_sampler(&wgpu::SamplerDescriptor { label: Some("Watercolor gather"), ..Default::default() });
        Self { layouts, pipelines, coarse, all_kernels, sampler, linear_clamp, gather, selection, page, unselected, parity, batch_indices, step }
    }
    pub(crate) fn kernels(&self) -> &[Deferred<wgpu::ComputePipeline>] { &self.all_kernels }
}

fn step_group(_invocations: u32) -> [u32; 2] { [8, 8] }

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
struct Atlas {
    rows: u32,
    fields: [Fields; 2],
    link_base: Plane,
    link: Plane,
    flux_a: Plane,
    flux_b: Plane,
    carry_f16: [Plane; 3],
    act_r32: Plane,
    paper: Plane,
    reach: Plane,
    borders: [Plane; 3],
}
pub(crate) fn carry_f16_layout(capacity: u32) -> (u32, u32, u32) {
    let cols = if capacity <= 45 { 15 } else if capacity <= 540 { 30 } else { 60 };
    let w = (cols * PITCH).next_power_of_two();
    let h = (capacity.div_ceil(cols) * PITCH).next_power_of_two();
    (cols, w, h)
}

pub(crate) fn carry_slot_origin(index: u32, capacity: u32) -> [u32; 2] {
    let (cols, _, _) = carry_f16_layout(capacity);
    [index % cols * PITCH + 1, index / cols * PITCH + 1]
}

impl Atlas {
    fn new(device: &PipelineDevice, rows: u32) -> Self {
        let cells = [ATLAS_SLOTS * PITCH, rows * PITCH];
        let (_, cw, ch) = carry_f16_layout(rows * ATLAS_SLOTS);
        let carry_cells = [cw, ch];
        let unpadded = [ATLAS_SLOTS * SLOT_CELLS, rows * SLOT_CELLS];
        let borders = [RING, rows * ATLAS_SLOTS];
        Self {
            rows,
            fields: [Fields::new(device, cells), Fields::new(device, cells)],
            link_base: Plane::new(device, "Watercolor link base", cells, wgpu::TextureFormat::Rg32Uint),
            link: Plane::new(device, "Watercolor links", cells, wgpu::TextureFormat::Rg32Uint),
            flux_a: Plane::new(device, "Watercolor flux A", cells, wgpu::TextureFormat::Rgba32Uint),
            flux_b: Plane::new(device, "Watercolor flux B", cells, wgpu::TextureFormat::Rgba32Uint),
            carry_f16: [
                Plane::new(device, "Watercolor carry state f16", carry_cells, wgpu::TextureFormat::Rgba16Float),
                Plane::new(device, "Watercolor carry scratch A", carry_cells, wgpu::TextureFormat::Rgba16Float),
                Plane::new(device, "Watercolor carry scratch B", carry_cells, wgpu::TextureFormat::Rgba16Float),
            ],
            act_r32: Plane::new(device, "Watercolor activity r32", unpadded, wgpu::TextureFormat::R32Uint),
            paper: Plane::new(device, "Watercolor paper", [PAPER_WIDTH, rows * SLOT_CELLS], wgpu::TextureFormat::Rgba8Unorm),
            reach: Plane::new(device, "Watercolor reach", cells, wgpu::TextureFormat::R32Float),
            borders: [
                Plane::new(device, "Watercolor border values", borders, wgpu::TextureFormat::Rgba32Float),
                Plane::new(device, "Watercolor border words", borders, wgpu::TextureFormat::R32Uint),
                Plane::new(device, "Watercolor border links", borders, wgpu::TextureFormat::Rg32Uint),
            ],
        }
    }
    fn capacity(&self) -> u32 { self.rows * ATLAS_SLOTS }
    fn persistent_planes(&self) -> impl Iterator<Item = &Plane> {
        self.fields.iter().flat_map(Fields::planes)
            .chain([&self.link_base, &self.link, &self.flux_a, &self.flux_b, &self.act_r32, &self.paper, &self.reach])
            .chain(&self.borders)
    }
    fn planes(&self) -> impl Iterator<Item = &Plane> {
        self.persistent_planes().chain(&self.carry_f16)
    }
}

pub(crate) fn slot_origin(index: u32) -> [u32; 2] { [index % ATLAS_SLOTS * PITCH + 1, index / ATLAS_SLOTS * PITCH + 1] }

const AXIS: [[i32; 2]; 4] = [[1, 0], [0, 1], [-1, 0], [0, -1]];
const DIAGONAL: [[i32; 2]; 4] = [[1, 1], [-1, 1], [-1, -1], [1, -1]];

#[derive(Clone)]
struct Page { generation: u32, base: Option<wgpu::TextureView>, out: wgpu::TextureView, group: wgpu::BindGroup }

#[derive(Clone)]
pub(crate) struct Phase {
    parity: usize,
    word_parity: usize,
    topology_changed: bool,
    reach_needs_water: bool,
    reach_reset: bool,
    fresh: BTreeSet<u32>,
    sampled: usize,
    dryness: Dryness,
    coarse: coarse::CoarsePhase,
}

#[derive(Clone, Default)]
struct Dryness {
    steps: u64,
    relaid: u64,
    taken: Option<u64>,
    inked: Vec<u64>,
    still: Vec<bool>,
    mirrored: Vec<bool>,
}

impl Dryness {
    fn resize(&mut self, capacity: usize) {
        self.inked.resize(capacity, 0);
        self.still.resize(capacity, false);
        self.mirrored.resize(capacity, false);
    }
    fn proved(&self) -> bool { self.taken.is_some_and(|taken| self.relaid < taken && self.steps - taken < u64::from(SLOT_CELLS)) }
    fn still(&self, slot: u32) -> bool { slot == MISSING || self.still[slot as usize] }
}

#[derive(Clone)]
struct DispatchList { buffers: Vec<wgpu::Buffer>, counts: Vec<u32> }

impl DispatchList {
    fn chunks_for(capacity: usize) -> usize { capacity.div_ceil(DISPATCH_SLOTS).max(1) }
    fn bytes_for(capacity: usize) -> u64 { Self::chunks_for(capacity) as u64 * DISPATCH_BYTES as u64 }
    fn new(device: &PipelineDevice, label: &str, capacity: usize) -> Self {
        let mut list = Self { buffers: Vec::new(), counts: Vec::new() };
        list.reserve(device, label, capacity);
        list
    }
    fn reserve(&mut self, device: &PipelineDevice, label: &str, capacity: usize) {
        let need = Self::chunks_for(capacity);
        while self.buffers.len() < need {
            self.buffers.push(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label), size: DISPATCH_BYTES as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
            }));
        }
    }
    fn bytes(&self) -> u64 { self.buffers.iter().map(wgpu::Buffer::size).sum() }
    fn write(&mut self, commands: &mut wgpu::CommandEncoder, uploads: &mut Uploads, slots: &[u32]) -> Result<(), GpuRasterError> {
        self.counts.clear();
        assert!(slots.len() <= self.buffers.len() * DISPATCH_SLOTS);
        for (chunk, buffer) in slots.chunks(DISPATCH_SLOTS).zip(&self.buffers) {
            uploads.write_mapped(commands, buffer, 0, 4 * chunk.len() as u64, |mapped| crate::vector::fill_words(mapped, 0, chunk.iter().copied()))?;
            self.counts.push(chunk.len() as u32);
        }
        Ok(())
    }
    fn chunks(&self) -> impl Iterator<Item = (&wgpu::Buffer, u32)> + '_ {
        self.buffers.iter().zip(self.counts.iter().copied())
    }
}

#[derive(Clone)]
struct Growing { list: DispatchList, receipt: Option<Submission>, slots: Vec<u32>, count: usize }

impl Growing {
    fn new(device: &PipelineDevice, capacity: u32) -> Self {
        Self { list: DispatchList::new(device, "Watercolor growth", capacity as usize), receipt: None, slots: vec![0; capacity as usize], count: 0 }
    }
    fn resize(&mut self, device: &PipelineDevice, capacity: u32) {
        self.list.reserve(device, "Watercolor growth", capacity as usize);
        self.slots.resize(capacity as usize, 0);
    }
    #[cfg(test)]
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
    brush_record: wgpu::Buffer,
    brush_delta: wgpu::Buffer,
    reach_h: Plane,
    prep: [Plane; 2],
    prep_slots: [u32; BAKE_BATCH],
    reach_slots: wgpu::Buffer,
    tile_flags: wgpu::Buffer,
    reach_ones: wgpu::Buffer,
    reach_receipt: Option<Submission>,
    reach_cursor: usize,
    reach_needs_water: bool,
    reach_reset: bool,
    slot_present: Vec<u32>,
    readbacks: Vec<wgpu::Buffer>,
    sampled: usize,
    zeros: wgpu::Buffer,
    topology_changed: bool,
    fresh: BTreeSet<u32>,
    selection: wgpu::BindGroup,
    selected: bool,
    coarse: coarse::CoarseState,
    resident: DispatchList,
    around: Vec<[u32; 8]>,
    growing: Growing,
    inject_list: DispatchList,
    inject_receipt: Option<Submission>,
    dryness: Dryness,
    stepping: Option<Look>,
    step_params: wgpu::Buffer,
    step_params_receipt: Option<Submission>,
    finished: Option<(Finish, wgpu::Buffer)>,
    groups: BTreeMap<(Entry, usize, usize, usize), wgpu::BindGroup>,
    pages: BTreeMap<u32, Page>,
}

impl WetLayer {
    #[cfg(test)]
    pub(crate) fn new(device: &PipelineDevice, pipelines: Arc<Pipelines>, paper: wgpu::TextureView, grain: Grain, extent: [u32; 2]) -> Result<Self, GpuRasterError> {
        Self::new_for_tiles(device, pipelines, paper, grain, extent, &[])
    }
    pub(crate) fn new_for_tiles(device: &PipelineDevice, pipelines: Arc<Pipelines>, paper: wgpu::TextureView, grain: Grain, extent: [u32; 2], tiles: &[[u32; 2]]) -> Result<Self, GpuRasterError> {
        let limit = device.limits().max_texture_dimension_2d;
        if limit < PAPER_WIDTH { return Err(GpuRasterError::Invariant("the device cannot hold a watercolor atlas")); }
        let max_rows = limit / PITCH;
        let rows = (tiles.len().div_ceil(ATLAS_SLOTS as usize).max(1).next_power_of_two() as u32).min(max_rows);
        let coarse_rows = coarse::CoarseState::cold_rows(extent, tiles);
        let atlas = Atlas::new(device, rows);
        let capacity = atlas.capacity();
        let mut dryness = Dryness::default();
        dryness.resize(capacity as usize);
        Ok(Self {
            selection: Self::selection_group(device, &pipelines, &pipelines.unselected),
            selected: false,
            coarse: coarse::CoarseState::new(device, extent, limit, capacity, coarse_rows),
            pipelines,
            paper,
            grain,
            extent,
            max_rows,
            slots: Self::slot_buffer(device, capacity),
            activity: Self::activity_buffer(device, capacity),
            brush_record: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Watercolor brush record"), size: BRUSH_RECORD_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
            }),
            brush_delta: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Watercolor brush delta"), size: BRUSH_DELTA_BYTES,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
            }),
            reach_h: Plane::new(device, "Watercolor reach horizontal", [PITCH * REACH_COLS, REACH_ROWS * (BAKE_BATCH as u32 / REACH_COLS)], wgpu::TextureFormat::Rg32Uint),
            prep: [
                Plane::new(device, "Watercolor bake prep A", [BAKE_PREP_W, BAKE_PREP_H], wgpu::TextureFormat::Rgba16Float),
                Plane::new(device, "Watercolor bake prep B", [BAKE_PREP_W, BAKE_PREP_H], wgpu::TextureFormat::Rgba16Float),
            ],
            prep_slots: [MISSING; BAKE_BATCH],
            reach_slots: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Watercolor bake batch"), size: REACH_SLOTS_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
            }),
            tile_flags: Self::tile_flags_buffer(device, capacity),
            reach_ones: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Watercolor flag ones"),
                contents: &[1u32; ATLAS_SLOTS as usize].map(u32::to_le_bytes).concat(),
                usage: wgpu::BufferUsages::COPY_SRC,
            }),
            reach_receipt: None,
            reach_cursor: 0,
            reach_needs_water: true,
            reach_reset: false,
            slot_present: vec![0; capacity as usize],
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
            resident: DispatchList::new(device, "Watercolor resident", capacity as usize),
            around: Vec::new(),
            growing: Growing::new(device, capacity),
            inject_list: DispatchList::new(device, "Watercolor inject", capacity as usize),
            inject_receipt: None,
            dryness,
            stepping: None,
            step_params: device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("Watercolor step parameters"),
                contents: &Params::default().bytes(extent, grain), usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST }),
            step_params_receipt: None,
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
        self.selected = selection.is_some();
        self.topology_changed = true;
        self.reach_reset = true;
        self.coarse.mark_dirty();
        self.fresh.extend(self.tiles.values());
    }
    pub(crate) fn push_coarse_forces(&mut self, forces: &[CoarseForce]) { self.coarse.push_forces(forces); }
    pub(crate) fn set_coarse_moving(&mut self, moving: bool) { self.coarse.set_moving(moving); }
    pub(crate) fn clear_coarse_velocity(&mut self, encoder: &mut CommandEncoder) { self.coarse.clear_velocity(encoder, &self.zeros); }
    pub(crate) fn clear_pending_coarse(&mut self) { self.coarse.clear_pending(); }
    pub(crate) fn tile_count(&self) -> u32 { self.tiles.len() as u32 }
    pub(crate) fn extent(&self) -> [u32; 2] { self.extent }
    pub(crate) fn phase(&self) -> Phase {
        Phase {
            parity: self.parity, word_parity: self.word_parity, topology_changed: self.topology_changed, reach_needs_water: self.reach_needs_water,
            reach_reset: self.reach_reset, fresh: self.fresh.clone(), sampled: self.sampled, dryness: self.dryness.clone(), coarse: self.coarse.phase(),
        }
    }
    pub(crate) fn set_phase(&mut self, phase: Phase) {
        let coarse_phase;
        Phase { parity: self.parity, word_parity: self.word_parity, topology_changed: self.topology_changed, reach_needs_water: self.reach_needs_water,
            reach_reset: self.reach_reset, fresh: self.fresh, sampled: self.sampled, dryness: self.dryness, coarse: coarse_phase } = phase;
        self.coarse.set_phase(coarse_phase);
        self.stepping = None;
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
        if growing.count == 0 {
            growing.list.counts.clear();
            return Ok(0);
        }
        let receipt = encoder.submission();
        let first = !growing.receipt.as_ref().is_some_and(|held| held.same(&receipt));
        growing.receipt = Some(receipt);
        let commands = if first { encoder.prologue() } else { &mut **encoder };
        growing.list.write(commands, uploads, &growing.slots[..growing.count])?;
        Ok(growing.count as u32)
    }
    const ROW_BYTES: u64 = (ATLAS_SLOTS * PITCH * PITCH) as u64 * 156
        + (ATLAS_SLOTS * SLOT_CELLS * SLOT_CELLS * 4) as u64
        + (PAPER_WIDTH * SLOT_CELLS * 4) as u64 + (ATLAS_SLOTS * RING) as u64 * 28
        + ATLAS_SLOTS as u64 * (ACTIVITY_BYTES * (1 + SAMPLES as u64) + SLOT_BYTES as u64 + TILE_FLAGS_BYTES)
        + coarse::TILE_SUMS_ROW_BYTES;
    fn carry_f16_bytes(rows: u32) -> u64 {
        let (_, w, h) = carry_f16_layout(rows * ATLAS_SLOTS);
        u64::from(w) * u64::from(h) * 8 * 3
    }
    fn dispatch_bytes(rows: u32) -> u64 { DispatchList::bytes_for((rows * ATLAS_SLOTS) as usize) * 3 }
    pub(crate) fn atlas_bytes(extent: [u32; 2], tiles: &[[u32; 2]]) -> u64 {
        let rows = tiles.len().div_ceil(ATLAS_SLOTS as usize).max(1).next_power_of_two() as u32;
        u64::from(rows) * Self::ROW_BYTES + Self::carry_f16_bytes(rows) + Self::dispatch_bytes(rows) + FINE_FIXED_BYTES
            + coarse::CoarseState::cold_peak_bytes(extent, tiles)
    }
    pub(crate) fn bytes(&self) -> u64 {
        self.atlas.planes().map(|plane| crate::texture_bytes(&plane.texture)).sum::<u64>()
            + self.activity.size() + self.readbacks.iter().map(wgpu::Buffer::size).sum::<u64>()
            + self.slots.size() + self.tile_flags.size()
            + self.resident.bytes() + self.growing.list.bytes() + self.inject_list.bytes()
            + self.brush_record.size() + self.brush_delta.size() + crate::texture_bytes(&self.reach_h.texture)
            + self.prep.iter().map(|plane| crate::texture_bytes(&plane.texture)).sum::<u64>()
            + self.reach_slots.size()
            + self.coarse.bytes()
    }
    pub(crate) fn growth_bytes(&self, new_tiles: &[[u32; 2]]) -> u64 {
        let coarse_growth = self.coarse.growth_bytes(self.extent, new_tiles);
        let adding = new_tiles.iter().filter(|tile| !self.tiles.contains_key(*tile)).count();
        let free = self.occupants.iter().filter(|occupant| occupant.is_none()).count();
        if adding <= free { return coarse_growth; }
        let mut rows = self.atlas.rows;
        while ((rows * ATLAS_SLOTS) as usize) < self.tiles.len() + adding { rows *= 2; }
        let next = rows.min(self.max_rows);
        if next <= self.atlas.rows { return coarse_growth; }
        let dispatch = self.resident.bytes() + self.growing.list.bytes() + self.inject_list.bytes();
        let row_bytes = (self.bytes() - Self::carry_f16_bytes(self.atlas.rows) - self.coarse.non_tile_sums_bytes() - FINE_FIXED_BYTES - dispatch) / u64::from(self.atlas.rows);
        row_bytes * u64::from(next) + Self::carry_f16_bytes(next) + Self::dispatch_bytes(next).saturating_sub(dispatch) + coarse_growth
    }
    fn slot_buffer(device: &PipelineDevice, capacity: u32) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor { label: Some("Watercolor slots"), size: u64::from(capacity) * SLOT_BYTES as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })
    }
    fn activity_buffer(device: &PipelineDevice, capacity: u32) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor { label: Some("Watercolor activity"), size: u64::from(capacity) * ACTIVITY_BYTES,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })
    }
    fn tile_flags_buffer(device: &PipelineDevice, capacity: u32) -> wgpu::Buffer {
        let bytes: Vec<u8> = std::iter::repeat_n(1u32.to_le_bytes(), capacity as usize * 4).flatten().collect();
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Watercolor tile flags"), contents: &bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
        })
    }
    pub(crate) fn slot(&self, tile: [u32; 2]) -> Option<u32> { self.tiles.get(&tile).copied() }
    fn readback_ring(device: &PipelineDevice, capacity: u32) -> Vec<wgpu::Buffer> {
        (0..SAMPLES).map(|_| device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Watercolor activity readback"),
            size: u64::from(capacity) * ACTIVITY_BYTES + coarse::STATE_FLAGS_BYTES,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })).collect()
    }
    pub(crate) fn sample(&mut self, encoder: &mut CommandEncoder) -> (wgpu::Buffer, u64) {
        let span = u64::from(self.tiles.values().max().map_or(1, |&slot| slot + 1)) * ACTIVITY_BYTES;
        let readback = self.readbacks[self.sampled % SAMPLES].clone();
        self.sampled += 1;
        encoder.copy_buffer_to_buffer(&self.activity, 0, &readback, 0, span);
        encoder.copy_buffer_to_buffer(
            self.coarse.stats_buffer(),
            coarse::STATE_FLAGS_OFFSET,
            &readback,
            span,
            coarse::STATE_FLAGS_BYTES,
        );
        encoder.clear_buffer(&self.activity, 0, Some(span));
        (readback, span + coarse::STATE_FLAGS_BYTES)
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

    #[cfg(test)]
    pub(crate) fn allocate(&mut self, encoder: &mut CommandEncoder, tile: [u32; 2]) -> Option<u32> {
        self.allocate_batch(encoder, &[tile])?;
        self.tiles.get(&tile).copied()
    }
    pub(crate) fn reserve_capacity(&mut self, encoder: &mut CommandEncoder, tiles: &[[u32; 2]]) -> Option<()> {
        let mut missing = Vec::new();
        for &tile in tiles {
            if !self.tiles.contains_key(&tile) && !missing.contains(&tile) {
                missing.push(tile);
            }
        }
        if missing.is_empty() { return Some(()); }
        let want = self.tiles.len() + missing.len();
        if want > self.occupants.len() {
            let mut rows = self.atlas.rows;
            while ((rows * ATLAS_SLOTS) as usize) < want { rows *= 2; }
            let target = rows.min(self.max_rows);
            if ((target * ATLAS_SLOTS) as usize) < want { return None; }
            self.grow_atlas_to(encoder, target)?;
        }
        self.coarse.reserve_capacity_for_fine_tiles(&self.device, encoder, self.extent, &missing)
    }
    pub(crate) fn allocate_batch(&mut self, encoder: &mut CommandEncoder, tiles: &[[u32; 2]]) -> Option<bool> {
        let mut missing = Vec::new();
        for &tile in tiles {
            if !self.tiles.contains_key(&tile) && !missing.contains(&tile) {
                missing.push(tile);
            }
        }
        if missing.is_empty() { return Some(false); }
        let want = self.tiles.len() + missing.len();
        if want > self.occupants.len() {
            let mut rows = self.atlas.rows;
            while ((rows * ATLAS_SLOTS) as usize) < want { rows *= 2; }
            let target = rows.min(self.max_rows);
            if ((target * ATLAS_SLOTS) as usize) < want { return None; }
            self.grow_atlas_to(encoder, target)?;
        }
        self.coarse.ensure_for_fine_tiles(&self.device, encoder, &self.zeros, self.extent, &missing)?;
        for tile in missing {
            let slot = self.occupants.iter().position(Option::is_none)? as u32;
            self.occupants[slot as usize] = Some(tile);
            self.generations[slot as usize] += 1;
            self.tiles.insert(tile, slot);
            for plane in self.atlas.fields.iter().flat_map(Fields::planes).chain([&self.atlas.link_base, &self.atlas.link]) {
                clear_slot(encoder, &self.zeros, &plane.texture, slot);
            }
            encoder.clear_buffer(&self.activity, u64::from(slot) * ACTIVITY_BYTES, Some(ACTIVITY_BYTES));
            let cap_bytes = u64::from(self.atlas.capacity()) * 4;
            for plane in 0..4u64 {
                encoder.copy_buffer_to_buffer(&self.reach_ones, 0, &self.tile_flags, plane * cap_bytes + u64::from(slot) * 4, 4);
            }
            self.fresh.insert(slot);
            self.coarse.note_fine_tile(tile, slot);
        }
        self.topology_changed = true;
        Some(true)
    }
    #[cfg(test)]
    pub(crate) fn release(&mut self, tile: [u32; 2]) {
        if let Some(slot) = self.tiles.remove(&tile) {
            self.occupants[slot as usize] = None;
            self.pages.remove(&slot);
            self.fresh.remove(&slot);
            for offset in AXIS {
                let nb = self.neighbour(tile, offset);
                if nb != MISSING { self.fresh.insert(nb); }
            }
            self.topology_changed = true;
            self.reach_reset = true;
            self.coarse.note_fine_tile(tile, MISSING);
        }
    }
    fn grow_atlas_to(&mut self, encoder: &mut CommandEncoder, rows: u32) -> Option<()> {
        let rows = rows.min(self.max_rows);
        if rows <= self.atlas.rows { return None; }
        let old_cap = self.atlas.capacity();
        let atlas = Atlas::new(&self.device, rows);
        for (from, to) in self.atlas.persistent_planes().zip(atlas.persistent_planes()) {
            encoder.copy_texture_to_texture(from.texture.as_image_copy(), to.texture.as_image_copy(), from.texture.size());
        }
        let capacity = atlas.capacity();
        let activity = Self::activity_buffer(&self.device, capacity);
        encoder.copy_buffer_to_buffer(&self.activity, 0, &activity, 0, self.activity.size());
        let tile_flags = Self::tile_flags_buffer(&self.device, capacity);
        for plane in 0..4u64 {
            encoder.copy_buffer_to_buffer(&self.tile_flags, plane * u64::from(old_cap) * 4, &tile_flags, plane * u64::from(capacity) * 4, u64::from(old_cap) * 4);
        }
        self.atlas = atlas;
        self.activity = activity;
        self.tile_flags = tile_flags;
        self.readbacks = Self::readback_ring(&self.device, capacity);
        self.slots = Self::slot_buffer(&self.device, capacity);
        self.occupants.resize(capacity as usize, None);
        self.generations.resize(capacity as usize, 0);
        self.slot_present.resize(capacity as usize, 0);
        self.prep_slots.fill(MISSING);
        self.dryness.resize(capacity as usize);
        self.resident.reserve(&self.device, "Watercolor resident", capacity as usize);
        self.growing.resize(&self.device, capacity);
        self.inject_list.reserve(&self.device, "Watercolor inject", capacity as usize);
        self.groups.clear();
        self.coarse.ensure_tile_sums(&self.device, capacity);
        self.coarse.mark_dirty();
        self.topology_changed = true;
        Some(())
    }
    fn neighbour(&self, tile: [u32; 2], offset: [i32; 2]) -> u32 {
        let x = i64::from(tile[0]) + i64::from(offset[0]);
        let y = i64::from(tile[1]) + i64::from(offset[1]);
        if x < 0 || y < 0 { return MISSING; }
        self.tiles.get(&[x as u32, y as u32]).copied().unwrap_or(MISSING)
    }
    pub(crate) fn prepare(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads) -> Result<(), GpuRasterError> {
        if !self.topology_changed { return Ok(()); }
        let cap = self.atlas.capacity() as usize;
        let mut bytes = vec![0u8; cap * SLOT_BYTES];
        let mut around = vec![[MISSING; 8]; cap];
        self.slot_present.fill(0);
        for (&tile, &slot) in &self.tiles {
            let present = (-1..=1).flat_map(|y| (-1..=1).map(move |x| [x, y])).enumerate()
                .filter(|&(_, offset)| self.neighbour(tile, offset) != MISSING).fold(0, |mask, (bit, _)| mask | 1 << bit);
            self.slot_present[slot as usize] = present;
            around[slot as usize] = std::array::from_fn(|i| self.neighbour(tile, [AXIS, DIAGONAL].as_flattened()[i]));
            let carry_origin = carry_slot_origin(slot, self.atlas.capacity());
            let carry_packed = carry_origin[0] | (carry_origin[1] << 16);
            let words = [tile[0], tile[1], present, carry_packed].into_iter().chain(around[slot as usize]);
            let start = slot as usize * SLOT_BYTES;
            for (chunk, word) in bytes[start..start + SLOT_BYTES].as_chunks_mut::<4>().0.iter_mut().zip(words) { chunk.copy_from_slice(&word.to_le_bytes()); }
        }
        uploads.write(encoder, &self.slots, &bytes)?;
        self.coarse.sync_topology(encoder, uploads)?;
        self.topology_changed = false;
        self.reach_needs_water = true;
        let row_bytes = u64::from(ATLAS_SLOTS) * 4;
        let plane_bytes = u64::from(self.atlas.capacity()) * 4;
        if self.reach_reset {
            for row in 0..self.atlas.rows {
                encoder.copy_buffer_to_buffer(&self.reach_ones, 0, &self.tile_flags, u64::from(row) * row_bytes, row_bytes);
            }
            self.reach_reset = false;
        }
        for plane in 1..4u64 {
            for row in 0..self.atlas.rows {
                encoder.copy_buffer_to_buffer(&self.reach_ones, 0, &self.tile_flags, plane * plane_bytes + u64::from(row) * row_bytes, row_bytes);
            }
        }
        self.around = around;
        self.dryness.relaid = self.dryness.steps;
        self.dryness.mirrored.fill(false);
        let fresh: Vec<u32> = std::mem::take(&mut self.fresh).into_iter().collect();
        let relinked: BTreeSet<u32> = fresh.iter().flat_map(|&slot| {
            let tile = self.occupants[slot as usize].unwrap();
            AXIS.iter().map(move |&offset| (tile, offset))
        }).map(|(tile, offset)| self.neighbour(tile, offset)).filter(|&slot| slot != MISSING).chain(fresh.iter().copied()).collect();
        let params = self.params(Params::default());
        if !fresh.is_empty() {
            self.growing.receipt = Some(encoder.submission());
            self.growing.list.write(encoder, uploads, &fresh)?;
            for (fresh_list, count) in self.growing.list.chunks() {
                self.dispatch(encoder, Entry::FillPaper, &[
                    self.slots.as_entire_binding(), fresh_list.as_entire_binding(), params.as_entire_binding(), self.atlas.paper.resource(),
                    wgpu::BindingResource::TextureView(&self.paper), wgpu::BindingResource::Sampler(&self.pipelines.sampler),
                ], [TILE_PIXELS / 16, SLOT_CELLS / 16, count]);
            }
        }
        let relinked: Vec<u32> = relinked.into_iter().collect();
        if !relinked.is_empty() {
            self.growing.receipt = Some(encoder.submission());
            self.growing.list.write(encoder, uploads, &relinked)?;
            for (relinked_list, count) in self.growing.list.chunks() {
                self.dispatch(encoder, Entry::Links, &[
                    self.slots.as_entire_binding(), relinked_list.as_entire_binding(), params.as_entire_binding(), self.atlas.paper.resource(),
                    self.atlas.link_base.resource(),
                ], [SLOT_CELLS / 16, SLOT_CELLS / 16, count]);
            }
        }
        let resident: Vec<u32> = self.tiles.values().copied().collect();
        self.resident.write(encoder, uploads, &resident)?;
        let current = &self.atlas.fields[self.parity];
        for haloed in [&current.state, &current.pops, &current.deposit, &self.atlas.fields[self.word_parity].words, &self.atlas.link_base] {
            let (border, gather, fill) = match haloed.texture.format() {
                wgpu::TextureFormat::R32Uint => (&self.atlas.borders[1], Entry::BorderWords, Entry::HaloWords),
                wgpu::TextureFormat::Rg32Uint => (&self.atlas.borders[2], Entry::BorderLinks, Entry::HaloLinks),
                _ => (&self.atlas.borders[0], Entry::BorderValues, Entry::HaloValues),
            };
            for (resident_list, count) in self.resident.chunks() {
                let groups = [RING.div_ceil(64), 1, count];
                self.dispatch(encoder, gather, &[self.slots.as_entire_binding(), resident_list.as_entire_binding(), haloed.resource(), border.resource()], groups);
                self.dispatch(encoder, fill, &[resident_list.as_entire_binding(), border.resource(), haloed.resource()], groups);
            }
        }
        for (resident_list, count) in self.resident.chunks() {
            self.dispatch(encoder, Entry::TopoUpdate, &[
                self.slots.as_entire_binding(), resident_list.as_entire_binding(), params.as_entire_binding(),
                current.state.resource(), self.atlas.fields[self.word_parity].words.resource(),
                self.atlas.link_base.resource(), self.atlas.link.resource(), self.tile_flags.as_entire_binding(),
            ], [SLOT_CELLS / 8, SLOT_CELLS / 8, count]);
            self.dispatch(encoder, Entry::ClearTopoDirty, &[
                resident_list.as_entire_binding(), self.tile_flags.as_entire_binding(),
            ], [count, 1, 1]);
        }
        self.groups.retain(|&(entry, ..), _| matches!(entry, Entry::BakeSample | Entry::BakePrep | Entry::ReachH | Entry::ReachV | Entry::ClearReachDirty));
        Ok(())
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
    fn cached(&mut self, entry: Entry, chunk: usize, resources: impl FnOnce(&Self) -> wgpu::BindGroup) -> wgpu::BindGroup {
        let key = (entry, self.parity, self.word_parity, chunk);
        if !self.groups.contains_key(&key) { self.groups.insert(key, resources(self)); }
        self.groups[&key].clone()
    }
    fn bound(&self, entry: Entry, resources: &[wgpu::BindingResource<'_>]) -> wgpu::BindGroup {
        let (name, bindings, _) = ENTRIES[entry as usize];
        self.bind(&self.pipelines.layouts[entry as usize], name, bindings, resources)
    }
    fn run_offset(&self, encoder: &mut CommandEncoder, entry: Entry, groups: &[&wgpu::BindGroup], offsets: &[u32], workgroups: [u32; 3]) {
        let pass = encoder.compute_pass();
        pass.set_pipeline(self.pipelines.pipelines[entry as usize].compile());
        for (index, group) in groups.iter().enumerate() { pass.set_bind_group(index as u32, *group, if index == 0 { offsets } else { &[] }); }
        pass.dispatch_workgroups(workgroups[0], workgroups[1], workgroups[2]);
    }
    fn run(&self, encoder: &mut CommandEncoder, entry: Entry, groups: &[&wgpu::BindGroup], workgroups: [u32; 3]) {
        self.run_offset(encoder, entry, groups, &[], workgroups);
    }

    fn dispatch(&self, encoder: &mut CommandEncoder, entry: Entry, resources: &[wgpu::BindingResource<'_>], groups: [u32; 3]) {
        if groups[2] == 0 { return; }
        let group = self.bound(entry, resources);
        self.run(encoder, entry, &[&group, &self.selection][..1 + usize::from(ENTRIES[entry as usize].2)], groups);
    }

    pub(crate) fn inject(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads, dabs: &[Dab]) -> Result<(), GpuRasterError> {
        self.prepare(encoder, uploads)?;
        let touched = self.touched(dabs);
        if touched.is_empty() { return Ok(()); }
        for &slot in &touched {
            self.dryness.inked[slot as usize] = self.dryness.steps;
            self.dryness.still[slot as usize] = false;
            self.dryness.mirrored[slot as usize] = false;
        }
        let words: Vec<u8> = dabs.iter().flat_map(Dab::words).flat_map(f32::to_le_bytes).collect();
        let buffer = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("Watercolor dabs"), contents: &words, usage: wgpu::BufferUsages::STORAGE });
        let params = self.params(Params::default());
        let receipt = encoder.submission();
        let first = !self.inject_receipt.as_ref().is_some_and(|held| held.same(&receipt));
        self.inject_receipt = Some(receipt);
        let commands = if first { encoder.prologue() } else { &mut **encoder };
        self.inject_list.write(commands, uploads, &touched)?;
        let (current, spare) = (&self.atlas.fields[self.parity], &self.atlas.fields[1 - self.parity]);
        let (words, spare_words) = (&self.atlas.fields[self.word_parity].words, &self.atlas.fields[1 - self.word_parity].words);
        for chunk in 0..self.inject_list.counts.len() {
            let list = &self.inject_list.buffers[chunk];
            let count = self.inject_list.counts[chunk];
            self.dispatch(encoder, Entry::Spare, &[
                self.slots.as_entire_binding(), list.as_entire_binding(), current.state.resource(), current.pops.resource(), words.resource(),
                spare.state.resource(), spare.pops.resource(), spare_words.resource(), buffer.as_entire_binding(),
            ], [SLOT_CELLS / 16, SLOT_CELLS / 16, count]);
        }
        for chunk in 0..self.inject_list.counts.len() {
            let list = &self.inject_list.buffers[chunk];
            let count = self.inject_list.counts[chunk];
            self.dispatch(encoder, Entry::Inject, &[
                self.slots.as_entire_binding(), list.as_entire_binding(), params.as_entire_binding(), spare.state.resource(), spare.pops.resource(),
                current.deposit.resource(), spare_words.resource(), self.atlas.link.resource(), self.atlas.paper.resource(),
                current.state.resource(), current.pops.resource(), words.resource(), buffer.as_entire_binding(),
                self.tile_flags.as_entire_binding(), self.pipelines.parity[self.parity].as_entire_binding(),
            ], [SLOT_CELLS / 16, SLOT_CELLS / 16, count]);
        }
        self.reach_needs_water = true;
        Ok(())
    }
    fn touched(&self, dabs: &[Dab]) -> Vec<u32> {
        let tile = |v: f32| (v / TILE_PIXELS as f32).floor().max(0.) as u32;
        let mut touched = BTreeSet::new();
        for dab in dabs.iter().filter(|dab| dab.flow > 0.) {
            let reach = dab.reach();
            for y in tile(dab.center[1] - reach)..=tile(dab.center[1] + reach) {
                for x in tile(dab.center[0] - reach)..=tile(dab.center[0] + reach) {
                    if wet::tile_hits_circle([x, y], dab.center, reach, 0.) {
                        touched.extend(self.slot([x, y]));
                    }
                }
            }
        }
        touched.into_iter().collect()
    }

    pub(crate) fn step_coarse(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads) -> Result<(), GpuRasterError> {
        self.prepare(encoder, uploads)?;
        if self.tiles.is_empty() { return Ok(()); }
        if self.coarse.step(
            &self.device, &self.pipelines.coarse, encoder, uploads, self.extent, self.selected,
            &self.slots, &self.resident, self.parity, &self.atlas.fields, &self.atlas.link,
            &self.atlas.carry_f16, &self.atlas.flux_a, &self.atlas.flux_b, &self.atlas.act_r32,
            &self.pipelines.linear_clamp, &self.activity, &self.tile_flags,
        )? {
            self.parity = 1 - self.parity;
        }
        Ok(())
    }

    pub(crate) fn step_lattice(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads, tick: Tick, look: Look) -> Result<(), GpuRasterError> {
        self.prepare(encoder, uploads)?;
        if self.tiles.is_empty() { return Ok(()); }
        let receipt = encoder.submission();
        let first = !self.step_params_receipt.as_ref().is_some_and(|held| held.same(&receipt));
        self.step_params_receipt = Some(receipt);
        if self.stepping != Some(look) {
            let params = Params {
                evaporation: look.drying,
                relift: look.rewet_lift * 0.00798,
                pin: look.pin,
                finish: Finish::default(),
            };
            let staging = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("Watercolor step parameter upload"),
                contents: &params.bytes(self.extent, self.grain), usage: wgpu::BufferUsages::COPY_SRC });
            let commands = if first { encoder.prologue() } else { &mut **encoder };
            commands.copy_buffer_to_buffer(&staging, 0, &self.step_params, 0, staging.size());
            self.stepping = Some(look);
        }
        let (input, output) = (self.parity, 1 - self.parity);
        for chunk in 0..self.resident.counts.len() {
            let count = self.resident.counts[chunk];
            let topo_g = self.cached(Entry::TopoUpdate, chunk, |layer| {
                let fields = &layer.atlas.fields;
                layer.bound(Entry::TopoUpdate, &[
                    layer.slots.as_entire_binding(), layer.resident.buffers[chunk].as_entire_binding(), layer.step_params.as_entire_binding(),
                    fields[input].state.resource(), fields[layer.word_parity].words.resource(),
                    layer.atlas.link_base.resource(), layer.atlas.link.resource(), layer.tile_flags.as_entire_binding(),
                ])
            });
            self.run(encoder, Entry::TopoUpdate, &[&topo_g], [SLOT_CELLS / 8, SLOT_CELLS / 8, count]);
            let clear_g = self.cached(Entry::ClearTopoDirty, chunk, |layer| {
                layer.bound(Entry::ClearTopoDirty, &[
                    layer.resident.buffers[chunk].as_entire_binding(), layer.tile_flags.as_entire_binding(),
                ])
            });
            self.run(encoder, Entry::ClearTopoDirty, &[&clear_g], [count, 1, 1]);
        }
        let growing = if tick.grow { self.grow_list(encoder, uploads)? } else { 0 };
        if growing != 0 {
            for chunk in 0..self.growing.list.counts.len() {
                let count = self.growing.list.counts[chunk];
                let group = self.cached(Entry::Grow, chunk, |layer| {
                    let fields = &layer.atlas.fields;
                    layer.bound(Entry::Grow, &[
                        layer.slots.as_entire_binding(), layer.growing.list.buffers[chunk].as_entire_binding(), layer.step_params.as_entire_binding(),
                        fields[input].state.resource(), fields[layer.word_parity].words.resource(), layer.atlas.link.resource(), layer.atlas.paper.resource(),
                        fields[1 - layer.word_parity].words.resource(), layer.activity.as_entire_binding(),
                        wgpu::BindingResource::Sampler(&layer.pipelines.gather), layer.tile_flags.as_entire_binding(),
                    ])
                });
                self.run(encoder, Entry::Grow, &[&group, &self.selection], [SLOT_CELLS / 16, SLOT_CELLS / 16, count]);
            }
        }
        let step_groups = [SLOT_CELLS / self.pipelines.step[0], SLOT_CELLS / self.pipelines.step[1]];
        for chunk in 0..self.resident.counts.len() {
            let count = self.resident.counts[chunk];
            let flux_g = self.cached(Entry::FluxLbm, chunk, |layer| {
                let fields = &layer.atlas.fields;
                layer.bound(Entry::FluxLbm, &[
                    layer.slots.as_entire_binding(), layer.resident.buffers[chunk].as_entire_binding(), layer.step_params.as_entire_binding(),
                    fields[input].state.resource(), fields[input].pops.resource(), layer.atlas.link.resource(), fields[output].pops.resource(),
                    layer.tile_flags.as_entire_binding(), layer.atlas.flux_a.resource(), layer.atlas.flux_b.resource(),
                    layer.pipelines.parity[input].as_entire_binding(),
                ])
            });
            self.run(encoder, Entry::FluxLbm, &[&flux_g], [step_groups[0], step_groups[1], count]);
        }
        for chunk in 0..self.resident.counts.len() {
            let count = self.resident.counts[chunk];
            let settle_g = self.cached(Entry::Settle, chunk, |layer| {
                let fields = &layer.atlas.fields;
                layer.bound(Entry::Settle, &[
                    layer.slots.as_entire_binding(), layer.resident.buffers[chunk].as_entire_binding(), layer.step_params.as_entire_binding(),
                    fields[input].state.resource(), fields[input].deposit.resource(), layer.atlas.link.resource(),
                    fields[output].state.resource(), fields[output].deposit.resource(), layer.tile_flags.as_entire_binding(),
                    layer.atlas.flux_a.resource(), layer.atlas.flux_b.resource(), layer.atlas.act_r32.resource(),
                    layer.pipelines.parity[input].as_entire_binding(),
                ])
            });
            self.run(encoder, Entry::Settle, &[&settle_g], [step_groups[0], step_groups[1], count]);
        }
        for chunk in 0..self.resident.counts.len() {
            let count = self.resident.counts[chunk];
            let red_g = self.cached(Entry::ReduceActivity, chunk, |layer| {
                layer.bound(Entry::ReduceActivity, &[
                    layer.slots.as_entire_binding(), layer.resident.buffers[chunk].as_entire_binding(), layer.activity.as_entire_binding(),
                    layer.tile_flags.as_entire_binding(), layer.atlas.act_r32.resource(), layer.pipelines.parity[input].as_entire_binding(),
                ])
            });
            self.run(encoder, Entry::ReduceActivity, &[&red_g], [1, 1, count]);
        }
        if tick.grow { self.word_parity = 1 - self.word_parity; }
        self.parity = output;
        self.reach_needs_water = false;
        self.dryness.steps += 1;
        Ok(())
    }

    pub(crate) fn step(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads, tick: Tick, look: Look) -> Result<(), GpuRasterError> {
        self.step_coarse(encoder, uploads)?;
        self.step_lattice(encoder, uploads, tick, look)
    }

    pub(crate) fn prepare_reach(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads, tiles: &[[u32; 2]]) -> Result<(), GpuRasterError> {
        self.prepare(encoder, uploads)?;
        let mut seen = BTreeSet::new();
        let slots: Vec<(u32, [u32; 2])> = tiles.iter().filter_map(|&tile| Some((self.slot(tile)?, tile))).filter(|&(slot, _)| seen.insert(slot)).collect();
        if slots.is_empty() { return Ok(()); }
        let receipt = encoder.submission();
        if !self.reach_receipt.as_ref().is_some_and(|held| held.same(&receipt)) {
            self.reach_receipt = Some(receipt);
            self.reach_cursor = 0;
        }
        let reach_h = self.cached(Entry::ReachH, 0, |layer| {
            let fields = &layer.atlas.fields[layer.parity];
            let list = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &layer.reach_slots, offset: 0, size: wgpu::BufferSize::new(BAKE_META_SIZE),
            });
            layer.bound(Entry::ReachH, &[
                layer.slots.as_entire_binding(), layer.step_params.as_entire_binding(), fields.state.resource(), fields.deposit.resource(),
                layer.atlas.link.resource(), layer.reach_h.resource(), list, layer.tile_flags.as_entire_binding(),
            ])
        });
        let reach_v = self.cached(Entry::ReachV, 0, |layer| {
            let list = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &layer.reach_slots, offset: 0, size: wgpu::BufferSize::new(BAKE_META_SIZE),
            });
            layer.bound(Entry::ReachV, &[
                layer.step_params.as_entire_binding(), layer.reach_h.resource(), layer.atlas.reach.resource(),
                list, layer.tile_flags.as_entire_binding(),
            ])
        });
        let clear_reach = self.cached(Entry::ClearReachDirty, 0, |layer| {
            let list = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &layer.reach_slots, offset: 0, size: wgpu::BufferSize::new(BAKE_META_SIZE),
            });
            layer.bound(Entry::ClearReachDirty, &[list, layer.tile_flags.as_entire_binding()])
        });
        let bake_prep = self.cached(Entry::BakePrep, 0, |layer| {
            let fields = &layer.atlas.fields[layer.parity];
            let list = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &layer.reach_slots, offset: 0, size: wgpu::BufferSize::new(BAKE_META_SIZE),
            });
            layer.bound(Entry::BakePrep, &[
                layer.step_params.as_entire_binding(), fields.state.resource(), fields.deposit.resource(), layer.atlas.link.resource(),
                wgpu::BindingResource::TextureView(&layer.paper), wgpu::BindingResource::Sampler(&layer.pipelines.sampler),
                list, layer.prep[0].resource(), layer.prep[1].resource(),
            ])
        });
        for chunk in slots.chunks(BAKE_BATCH) {
            let wrapped = self.reach_cursor >= REACH_CHUNKS;
            let slot_idx = if wrapped { self.reach_cursor % REACH_CHUNKS } else { self.reach_cursor };
            self.reach_cursor += 1;
            let offset = slot_idx as u64 * REACH_STRIDE;
            let commands = if wrapped { &mut **encoder } else { encoder.prologue() };
            let count = chunk.len() as u32;
            let mut packed = [0u32; 52];
            self.prep_slots.fill(MISSING);
            for (i, &(slot, tile)) in chunk.iter().enumerate() {
                self.prep_slots[i] = slot;
                packed[i * 4] = slot;
                packed[i * 4 + 1] = tile[0];
                packed[i * 4 + 2] = tile[1];
                packed[i * 4 + 3] = self.slot_present[slot as usize];
            }
            packed[48] = count;
            packed[49] = u32::from(self.reach_needs_water);
            uploads.write_mapped(commands, &self.reach_slots, offset, BAKE_META_SIZE, |mapped| crate::vector::fill_words(mapped, 0, packed.into_iter()))?;
            let dyn_offset = [offset as u32];
            self.run_offset(encoder, Entry::ReachH, &[&reach_h], &dyn_offset, [PITCH.div_ceil(8), REACH_ROWS.div_ceil(8), count]);
            self.run_offset(encoder, Entry::ReachV, &[&reach_v], &dyn_offset, [PITCH.div_ceil(8), PITCH.div_ceil(8), count]);
            self.run_offset(encoder, Entry::ClearReachDirty, &[&clear_reach], &dyn_offset, [1, 1, 1]);
            self.run_offset(encoder, Entry::BakePrep, &[&bake_prep], &dyn_offset, [PITCH.div_ceil(8), PITCH.div_ceil(8), count]);
        }
        Ok(())
    }

    pub(crate) fn bake_prepared(&mut self, encoder: &mut CommandEncoder, tile: [u32; 2], base: Option<&wgpu::TextureView>, out: &wgpu::TextureView, finish: Finish) -> Result<(), GpuRasterError> {
        let Some(slot) = self.slot(tile) else { return Ok(()) };
        let batch_idx = self.prep_slots.iter().position(|&s| s == slot).ok_or(GpuRasterError::Invariant("a baked tile was not prepared in the current batch"))?;
        if self.finished.as_ref().is_none_or(|(finished, _)| *finished != finish) {
            self.finished = Some((finish, self.params(Params { finish, ..Default::default() })));
            self.groups.retain(|&(entry, ..), _| entry != Entry::BakeSample);
        }
        let fields = self.cached(Entry::BakeSample, 0, |layer| {
            let idx_res = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &layer.pipelines.batch_indices, offset: 0, size: wgpu::BufferSize::new(16),
            });
            layer.bound(Entry::BakeSample, &[
                layer.finished.as_ref().unwrap().1.as_entire_binding(), layer.atlas.fields[layer.word_parity].words.resource(),
                layer.atlas.paper.resource(), layer.atlas.reach.resource(), layer.prep[0].resource(), layer.prep[1].resource(),
                wgpu::BindingResource::Sampler(&layer.pipelines.linear_clamp), idx_res,
            ])
        });
        let generation = self.generations[slot as usize];
        if self.pages.get(&slot).is_none_or(|page| page.generation != generation || page.base.as_ref() != base || page.out != *out) {
            let index = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("Watercolor baked slot"),
                contents: &[slot, u32::from(base.is_some()), tile[0], tile[1]].map(u32::to_le_bytes).concat(), usage: wgpu::BufferUsages::UNIFORM });
            let group = self.bind(&self.pipelines.page, "Watercolor page", &PAGE, &[
                wgpu::BindingResource::TextureView(base.unwrap_or(&self.paper)), wgpu::BindingResource::TextureView(out), index.as_entire_binding(),
            ]);
            self.pages.insert(slot, Page { generation, base: base.cloned(), out: out.clone(), group });
        }
        let dyn_offset = [batch_idx as u32 * REACH_STRIDE as u32];
        self.run_offset(encoder, Entry::BakeSample, &[&fields, &self.pages[&slot].group], &dyn_offset, [TILE_PIXELS / 16, TILE_PIXELS / 16, 1]);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn bake(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads, tile: [u32; 2], base: Option<&wgpu::TextureView>, out: &wgpu::TextureView, finish: Finish) -> Result<(), GpuRasterError> {
        self.prepare_reach(encoder, uploads, &[tile])?;
        self.bake_prepared(encoder, tile, base, out, finish)
    }

    #[cfg(test)]
    fn slot_regions(&self, slot: u32) -> Vec<(wgpu::TexelCopyTextureInfo<'_>, wgpu::Extent3d)> {
        let [x, y] = [slot % ATLAS_SLOTS * TILE_PIXELS, slot / ATLAS_SLOTS * SLOT_CELLS];
        let paper = wgpu::TexelCopyTextureInfo { origin: wgpu::Origin3d { x, y, z: 0 }, ..self.atlas.paper.texture.as_image_copy() };
        self.atlas.fields.iter().flat_map(Fields::planes).chain([&self.atlas.link]).map(|plane| (slot_copy(&plane.texture, slot), SLOT_EXTENT))
            .chain([(paper, wgpu::Extent3d { width: TILE_PIXELS, ..SLOT_EXTENT })])
            .collect()
    }

    #[cfg(test)]
    fn fields(&self) -> [&wgpu::Texture; 4] {
        let current = &self.atlas.fields[self.parity];
        [&current.state.texture, &current.pops.texture, &current.deposit.texture, &self.atlas.fields[self.word_parity].words.texture]
    }

    #[cfg(test)]
    fn flux_textures(&self) -> [&wgpu::Texture; 2] {
        [&self.atlas.flux_a.texture, &self.atlas.flux_b.texture]
    }

    #[cfg(test)]
    fn split_resident_for_test(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads, chunks: &[&[u32]]) -> Result<(), GpuRasterError> {
        self.prepare(encoder, uploads)?;
        while self.resident.buffers.len() < chunks.len() {
            self.resident.buffers.push(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Watercolor resident"),
                size: DISPATCH_BYTES as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        self.resident.counts.clear();
        for (chunk, buffer) in chunks.iter().zip(&self.resident.buffers) {
            uploads.write_mapped(encoder, buffer, 0, 4 * chunk.len() as u64, |mapped| {
                crate::vector::fill_words(mapped, 0, chunk.iter().copied())
            })?;
            self.resident.counts.push(chunk.len() as u32);
        }
        self.groups.clear();
        self.coarse.mark_dirty();
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn coarse_is_moving(&self) -> bool {
        self.coarse.is_moving()
    }

    #[cfg(test)]
    pub(crate) fn coarse_atlas_rows(&self) -> u32 {
        self.coarse.atlas_rows()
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
