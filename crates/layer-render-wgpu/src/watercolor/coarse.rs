use super::{CellPitch, DispatchList, Plane, CELL_PIXELS, SLOT_CELLS, TILE_PIXELS};
use crate::{
    deferred::Deferred,
    submission::{CommandEncoder, Submission},
    GpuRasterError, PipelineDevice, Uploads,
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const COARSE_F: u32 = 5;
pub(crate) const COARSE_TILE: u32 = 16;
pub(crate) const COARSE_SLOTS: u32 = 16;
pub(crate) const STATE_FLAGS_OFFSET: u64 = 0;
pub(crate) const STATE_FLAGS_BYTES: u64 = 16;
const CARRY_STATS_BYTES: u64 = 16;
const CARRY_SCALES_BYTES: u64 = 16;
const CPARAMS_BYTES: u64 = 64;
const MAX_FORCES: usize = 256;
const FORCE_STRIDE: u64 = 32;
const FORCES_BYTES: u64 = MAX_FORCES as u64 * FORCE_STRIDE;
const COARSE_SLOT_BYTES: u64 = 16;
pub(crate) const FINE_WORK_ROW_BYTES: u64 = (super::ATLAS_SLOTS * 36) as u64;
const SAMPLES_PER_TICK: f32 = 4.0;
const FORCE_BETA: f32 = 0.7;
const FORCE_DRAG: f32 = 0.5;
const JACOBI_PAIRS: usize = 6;

pub(crate) const COARSE_ROW_BYTES: u64 =
    (COARSE_SLOTS * COARSE_TILE * COARSE_TILE) as u64 * (16 + 16 * 2 + 4 * 2)
        + COARSE_SLOTS as u64 * COARSE_SLOT_BYTES;
const COARSE_FIXED_BASE_BYTES: u64 = CARRY_STATS_BYTES + CARRY_SCALES_BYTES + CPARAMS_BYTES + FORCES_BYTES;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CoarseForce {
    pub center: [f32; 2],
    pub radius: f32,
    pub segment: [f32; 2],
    pub drag: f32,
    pub goal: [f32; 2],
}

impl CoarseForce {
    pub(crate) fn from_velocity(center: [f32; 2], radius: f32, velocity: [f32; 2], dt_samples: f32) -> Self {
        let goal = velocity.map(|v| FORCE_BETA * SAMPLES_PER_TICK * v);
        let drag = 1.0 - (1.0 - FORCE_DRAG).powf(dt_samples.clamp(0.01, 4.0));
        Self { center, radius: radius.max(0.25), segment: [0.; 2], drag, goal }
    }

    fn words(&self) -> [u32; 8] {
        [self.center[0], self.center[1], self.radius, self.drag, self.goal[0], self.goal[1], self.segment[0], self.segment[1]].map(f32::to_bits)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CoarseEntry {
    ZeroStats,
    Restrict,
    BlurForce,
    ApplyForces,
    AdvectFriction,
    Vort,
    Confine,
    Visc,
    Div,
    Jacobi,
    Project,
    TeaGrad,
    CarryPrep,
    CarryMfB1,
    CarryDisp,
    CarryFwdFast,
    CarryFwdHw,
    CarryMcFast,
    CarryMcHw,
    CarrySumTiles,
    CarryScales,
    CarryApplyFull,
    CarryReduceAct,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CBinding {
    CParams,
    CoarseSlots,
    CoarseGrid,
    FineGrid,
    FineSlots,
    Dispatch,
    Forces,
    StatsRw,
    StatsRo,
    TileSumsRw,
    TileSumsRo,
    StateIn,
    PopsIn,
    DepIn,
    LinkIn,
    FluxAIn,
    FluxBIn,
    MetaIn,
    UIn,
    UAuxIn,
    QIn,
    QAuxIn,
    MetaOut,
    UOut,
    QOut,
    QAuxOut,
    StateOut,
    PopsOut,
    DepOut,
    FluxAOut,
    FluxBOut,
    F16StateIn,
    F16AIn,
    F16BIn,
    F16StateOut,
    F16AOut,
    F16BOut,
    ActR32In,
    ActR32Out,
    TileFlags,
    LinearSampler,
}

impl CBinding {
    fn entry(self) -> wgpu::BindGroupLayoutEntry {
        use crate::bindings::{buffer, sampler, storage_texture, texture, texture_of};
        let stage = wgpu::ShaderStages::COMPUTE;
        let n = self as u32;
        let write = |format| storage_texture(n, stage, format, wgpu::StorageTextureAccess::WriteOnly);
        match self {
            Self::CParams | Self::Dispatch => buffer(n, stage, wgpu::BufferBindingType::Uniform, false, None),
            Self::CoarseSlots
            | Self::CoarseGrid
            | Self::FineGrid
            | Self::FineSlots
            | Self::Forces
            | Self::StatsRo
            | Self::TileSumsRo => buffer(n, stage, wgpu::BufferBindingType::Storage { read_only: true }, false, None),
            Self::StatsRw | Self::TileSumsRw | Self::TileFlags => {
                buffer(n, stage, wgpu::BufferBindingType::Storage { read_only: false }, false, None)
            }
            Self::StateIn
            | Self::PopsIn
            | Self::DepIn
            | Self::MetaIn
            | Self::UIn
            | Self::UAuxIn
            | Self::QIn
            | Self::QAuxIn => texture(n, stage, false),
            Self::F16StateIn | Self::F16AIn | Self::F16BIn => texture(n, stage, true),
            Self::LinkIn | Self::FluxAIn | Self::FluxBIn | Self::ActR32In => {
                texture_of(n, stage, wgpu::TextureSampleType::Uint, wgpu::TextureViewDimension::D2)
            }
            Self::MetaOut | Self::UOut | Self::StateOut | Self::PopsOut | Self::DepOut => write(wgpu::TextureFormat::Rgba32Float),
            Self::QOut | Self::QAuxOut => write(wgpu::TextureFormat::R32Float),
            Self::FluxAOut | Self::FluxBOut => write(wgpu::TextureFormat::Rgba32Uint),
            Self::F16StateOut | Self::F16AOut | Self::F16BOut => write(wgpu::TextureFormat::Rgba16Float),
            Self::ActR32Out => write(wgpu::TextureFormat::R32Uint),
            Self::LinearSampler => sampler(n, stage, wgpu::SamplerBindingType::Filtering),
        }
    }
}

const COARSE_ENTRIES: [(&str, &[CBinding]); CoarseEntry::CarryReduceAct as usize + 1] = [
    ("coarse_zero_stats", &[CBinding::CParams, CBinding::StatsRw, CBinding::TileFlags]),
    (
        "coarse_restrict",
        &[CBinding::CParams, CBinding::CoarseSlots, CBinding::FineGrid, CBinding::StateIn, CBinding::LinkIn, CBinding::QOut, CBinding::QAuxOut],
    ),
    (
        "coarse_blur_force",
        &[
            CBinding::CParams,
            CBinding::CoarseSlots,
            CBinding::CoarseGrid,
            CBinding::Forces,
            CBinding::StatsRw,
            CBinding::UIn,
            CBinding::QIn,
            CBinding::QAuxIn,
            CBinding::MetaOut,
            CBinding::UOut,
        ],
    ),
    (
        "coarse_apply_forces",
        &[CBinding::CParams, CBinding::CoarseSlots, CBinding::Forces, CBinding::StatsRw, CBinding::UIn, CBinding::UOut],
    ),
    (
        "coarse_advect_friction",
        &[CBinding::CParams, CBinding::CoarseSlots, CBinding::CoarseGrid, CBinding::StatsRo, CBinding::MetaIn, CBinding::UIn, CBinding::UOut],
    ),
    (
        "coarse_vort",
        &[CBinding::CParams, CBinding::CoarseSlots, CBinding::CoarseGrid, CBinding::StatsRo, CBinding::UIn, CBinding::QOut],
    ),
    (
        "coarse_confine",
        &[
            CBinding::CParams,
            CBinding::CoarseSlots,
            CBinding::CoarseGrid,
            CBinding::StatsRo,
            CBinding::MetaIn,
            CBinding::UIn,
            CBinding::QIn,
            CBinding::UOut,
        ],
    ),
    (
        "coarse_visc",
        &[
            CBinding::CParams,
            CBinding::CoarseSlots,
            CBinding::CoarseGrid,
            CBinding::StatsRo,
            CBinding::MetaIn,
            CBinding::UIn,
            CBinding::UOut,
            CBinding::QOut,
        ],
    ),
    (
        "coarse_div",
        &[CBinding::CParams, CBinding::CoarseSlots, CBinding::CoarseGrid, CBinding::StatsRo, CBinding::MetaIn, CBinding::UIn, CBinding::UOut],
    ),
    (
        "coarse_jacobi",
        &[
            CBinding::CParams,
            CBinding::CoarseSlots,
            CBinding::CoarseGrid,
            CBinding::StatsRo,
            CBinding::UAuxIn,
            CBinding::QIn,
            CBinding::QOut,
        ],
    ),
    (
        "coarse_project",
        &[
            CBinding::CParams,
            CBinding::CoarseSlots,
            CBinding::CoarseGrid,
            CBinding::FineGrid,
            CBinding::StatsRw,
            CBinding::MetaIn,
            CBinding::UIn,
            CBinding::QIn,
            CBinding::UOut,
            CBinding::QAuxOut,
        ],
    ),
    (
        "coarse_tea_grad",
        &[CBinding::CParams, CBinding::CoarseSlots, CBinding::CoarseGrid, CBinding::StatsRo, CBinding::QIn, CBinding::UOut],
    ),
    (
        "carry_prep",
        &[
            CBinding::CParams,
            CBinding::FineSlots,
            CBinding::Dispatch,
            CBinding::StatsRo,
            CBinding::StateIn,
            CBinding::LinkIn,
            CBinding::F16StateOut,
            CBinding::F16AOut,
        ],
    ),
    (
        "carry_mf_b1",
        &[
            CBinding::CParams,
            CBinding::FineGrid,
            CBinding::FineSlots,
            CBinding::Dispatch,
            CBinding::StatsRo,
            CBinding::F16AIn,
            CBinding::F16BOut,
            CBinding::LinearSampler,
        ],
    ),
    (
        "carry_disp",
        &[
            CBinding::CParams,
            CBinding::CoarseGrid,
            CBinding::FineGrid,
            CBinding::FineSlots,
            CBinding::Dispatch,
            CBinding::StatsRo,
            CBinding::StateIn,
            CBinding::LinkIn,
            CBinding::UIn,
            CBinding::UAuxIn,
            CBinding::F16BIn,
            CBinding::F16AOut,
            CBinding::LinearSampler,
        ],
    ),
    (
        "carry_fwd_fast",
        &[
            CBinding::CParams,
            CBinding::FineSlots,
            CBinding::Dispatch,
            CBinding::StatsRo,
            CBinding::FluxBOut,
            CBinding::F16StateIn,
            CBinding::F16AIn,
            CBinding::F16BOut,
            CBinding::LinearSampler,
        ],
    ),
    (
        "carry_fwd_hw",
        &[
            CBinding::CParams,
            CBinding::FineGrid,
            CBinding::FineSlots,
            CBinding::Dispatch,
            CBinding::StatsRo,
            CBinding::LinkIn,
            CBinding::FluxBOut,
            CBinding::F16StateIn,
            CBinding::F16AIn,
            CBinding::F16BOut,
            CBinding::LinearSampler,
        ],
    ),
    (
        "carry_mc_fast",
        &[
            CBinding::CParams,
            CBinding::FineSlots,
            CBinding::Dispatch,
            CBinding::StatsRo,
            CBinding::StateIn,
            CBinding::FluxBIn,
            CBinding::FluxAOut,
            CBinding::F16StateIn,
            CBinding::F16BIn,
            CBinding::LinearSampler,
        ],
    ),
    (
        "carry_mc_hw",
        &[
            CBinding::CParams,
            CBinding::FineGrid,
            CBinding::FineSlots,
            CBinding::Dispatch,
            CBinding::StatsRo,
            CBinding::LinkIn,
            CBinding::StateIn,
            CBinding::FluxBIn,
            CBinding::FluxAOut,
            CBinding::F16StateIn,
            CBinding::F16BIn,
            CBinding::LinearSampler,
        ],
    ),
    (
        "carry_sum_tiles",
        &[
            CBinding::CParams,
            CBinding::Dispatch,
            CBinding::StatsRo,
            CBinding::TileSumsRw,
            CBinding::StateIn,
            CBinding::FluxAIn,
        ],
    ),
    (
        "carry_scales",
        &[CBinding::CParams, CBinding::StatsRo, CBinding::TileSumsRw, CBinding::TileSumsRo],
    ),
    (
        "carry_apply_full",
        &[
            CBinding::CParams,
            CBinding::FineSlots,
            CBinding::Dispatch,
            CBinding::StatsRo,
            CBinding::TileSumsRo,
            CBinding::StateIn,
            CBinding::PopsIn,
            CBinding::DepIn,
            CBinding::LinkIn,
            CBinding::FluxAIn,
            CBinding::StateOut,
            CBinding::PopsOut,
            CBinding::DepOut,
            CBinding::ActR32Out,
            CBinding::TileFlags,
        ],
    ),
    (
        "carry_reduce_act",
        &[
            CBinding::CParams,
            CBinding::FineSlots,
            CBinding::Dispatch,
            CBinding::StatsRw,
            CBinding::ActR32In,
            CBinding::TileFlags,
        ],
    ),
];

pub(crate) struct CoarsePipelines {
    layouts: Vec<wgpu::BindGroupLayout>,
    pipelines: Vec<Deferred<wgpu::ComputePipeline>>,
}

impl CoarsePipelines {
    pub(crate) fn new(device: &PipelineDevice, pitch: CellPitch) -> Self {
        let source = format!("{}\n{}", pitch.shader_header(), include_str!("coarse.wgsl"));
        let module = Deferred::wgsl(device, "Watercolor coarse simulation", source);
        let (layouts, pipelines) = COARSE_ENTRIES
            .iter()
            .map(|&(name, bindings)| {
                let layout = crate::bindings::layout(device, name, &bindings.iter().map(|b| b.entry()).collect::<Vec<_>>());
                let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some(name),
                    bind_group_layouts: &[Some(&layout)],
                    immediate_size: 0,
                });
                (layout, Deferred::specialized(device, name, &pipeline_layout, &module, name, Vec::new()))
            })
            .unzip();
        Self { layouts, pipelines }
    }

    pub(crate) fn kernels(&self) -> &[Deferred<wgpu::ComputePipeline>] {
        &self.pipelines
    }
}

#[derive(Clone)]
struct CoarseAtlas {
    rows: u32,
    meta: Plane,
    u: [Plane; 2],
    q: [Plane; 2],
}

impl CoarseAtlas {
    fn new(device: &PipelineDevice, rows: u32) -> Self {
        let size = [COARSE_SLOTS * COARSE_TILE, rows * COARSE_TILE];
        Self {
            rows,
            meta: Plane::new(device, "Watercolor coarse meta", size, wgpu::TextureFormat::Rgba32Float),
            u: [
                Plane::new(device, "Watercolor coarse velocity A", size, wgpu::TextureFormat::Rgba32Float),
                Plane::new(device, "Watercolor coarse velocity B", size, wgpu::TextureFormat::Rgba32Float),
            ],
            q: [
                Plane::new(device, "Watercolor coarse scalar A", size, wgpu::TextureFormat::R32Float),
                Plane::new(device, "Watercolor coarse scalar B", size, wgpu::TextureFormat::R32Float),
            ],
        }
    }

    fn capacity(&self) -> u32 {
        self.rows * COARSE_SLOTS
    }

    fn planes(&self) -> [&Plane; 5] {
        [&self.meta, &self.u[0], &self.u[1], &self.q[0], &self.q[1]]
    }
}

pub(crate) fn doc_cells(extent: [u32; 2], pitch: CellPitch) -> [u32; 2] {
    let px = pitch.cell_pixels();
    [extent[0].div_ceil(px), extent[1].div_ceil(px)]
}

pub(crate) fn doc_coarse(extent: [u32; 2]) -> [u32; 2] {
    [(extent[0].div_ceil(CELL_PIXELS) / COARSE_F).max(1), (extent[1].div_ceil(CELL_PIXELS) / COARSE_F).max(1)]
}

pub(crate) fn grid_dims(extent: [u32; 2]) -> ([u32; 2], [u32; 2]) {
    let dc = doc_coarse(extent);
    (
        [extent[0].div_ceil(TILE_PIXELS).max(1), extent[1].div_ceil(TILE_PIXELS).max(1)],
        [dc[0].div_ceil(COARSE_TILE).max(1), dc[1].div_ceil(COARSE_TILE).max(1)],
    )
}

pub(crate) fn grid_bytes(extent: [u32; 2]) -> u64 {
    let (fd, cd) = grid_dims(extent);
    (u64::from(fd[0]) * u64::from(fd[1]) + u64::from(cd[0]) * u64::from(cd[1])) * 4
}

fn coarse_tiles_range(extent: [u32; 2], fine_tile: [u32; 2]) -> ([u32; 2], [u32; 2]) {
    let dc = doc_coarse(extent);
    let lo = [
        ((fine_tile[0] * SLOT_CELLS) / COARSE_F).saturating_sub(2) / COARSE_TILE,
        ((fine_tile[1] * SLOT_CELLS) / COARSE_F).saturating_sub(2) / COARSE_TILE,
    ];
    let hi = [
        (((fine_tile[0] + 1) * SLOT_CELLS).div_ceil(COARSE_F) + 2).min(dc[0].saturating_sub(1)) / COARSE_TILE,
        (((fine_tile[1] + 1) * SLOT_CELLS).div_ceil(COARSE_F) + 2).min(dc[1].saturating_sub(1)) / COARSE_TILE,
    ];
    (lo, hi)
}

#[derive(Clone)]
pub(crate) struct CoarsePhase {
    u_parity: usize,
    moving: bool,
    pending_forces: Vec<CoarseForce>,
    dirty: bool,
}

#[derive(Clone)]
pub(crate) struct CoarseState {
    pitch: CellPitch,
    atlas: CoarseAtlas,
    max_rows: u32,
    tiles: BTreeMap<[u32; 2], u32>,
    occupants: Vec<Option<[u32; 2]>>,
    u_parity: usize,
    moving: bool,
    pending_forces: Vec<CoarseForce>,
    dirty: bool,
    slots_dirty: bool,
    coarse_grid_updates: Vec<(u32, u32)>,
    fine_grid_updates: Vec<(u32, u32)>,
    slots_buf: wgpu::Buffer,
    coarse_grid: wgpu::Buffer,
    coarse_grid_dim: [u32; 2],
    fine_grid: wgpu::Buffer,
    fine_grid_dim: [u32; 2],
    carry_stats: wgpu::Buffer,
    carry_scales: wgpu::Buffer,
    tile_sums: wgpu::Buffer,
    cparams: wgpu::Buffer,
    cparams_receipt: Option<Submission>,
    last_cparams: Option<[u32; 16]>,
    forces: wgpu::Buffer,
    forces_receipt: Option<Submission>,
    groups: BTreeMap<(CoarseEntry, usize, usize, usize), wgpu::BindGroup>,
}

impl CoarseState {
    pub(crate) fn new(device: &PipelineDevice, extent: [u32; 2], max_texture_dim: u32, fine_capacity: u32, initial_rows: u32, pitch: CellPitch) -> Self {
        let max_rows = (max_texture_dim / COARSE_TILE).max(1);
        let rows = initial_rows.max(1).next_power_of_two().min(max_rows);
        let atlas = CoarseAtlas::new(device, rows);
        let cap = atlas.capacity();
        let (fine_grid_dim, coarse_grid_dim) = grid_dims(extent);
        Self {
            pitch,
            max_rows,
            tiles: BTreeMap::new(),
            occupants: vec![None; cap as usize],
            u_parity: 0,
            moving: false,
            pending_forces: Vec::new(),
            dirty: false,
            slots_dirty: false,
            coarse_grid_updates: Vec::new(),
            fine_grid_updates: Vec::new(),
            slots_buf: Self::slots_buffer(device, cap),
            coarse_grid: Self::grid_buffer(device, "Watercolor coarse grid", coarse_grid_dim[0] * coarse_grid_dim[1]),
            coarse_grid_dim,
            fine_grid: Self::grid_buffer(device, "Watercolor fine grid", fine_grid_dim[0] * fine_grid_dim[1]),
            fine_grid_dim,
            carry_stats: Self::new_stats(device, fine_capacity),
            carry_scales: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Watercolor carry scales"),
                size: CARRY_SCALES_BYTES,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            tile_sums: Self::tile_sums_buffer(device, fine_capacity),
            cparams: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Watercolor coarse params"),
                size: CPARAMS_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            cparams_receipt: None,
            last_cparams: None,
            forces: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Watercolor coarse forces"),
                size: FORCES_BYTES,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            forces_receipt: None,
            groups: BTreeMap::new(),
            atlas,
        }
    }

    fn slots_buffer(device: &PipelineDevice, cap: u32) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Watercolor coarse slots"),
            size: u64::from(cap) * COARSE_SLOT_BYTES,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn grid_buffer(device: &PipelineDevice, label: &str, entries: u32) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: u64::from(entries.max(1)) * 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn new_stats(device: &PipelineDevice, capacity: u32) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Watercolor carry activity"), size: CARRY_STATS_BYTES + u64::from(capacity) * 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
        })
    }

    fn tile_sums_buffer(device: &PipelineDevice, fine_capacity: u32) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Watercolor carry tile sums"),
            size: u64::from(fine_capacity.max(1)) * 32,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    pub(crate) fn grow_fine_buffers(&mut self, device: &PipelineDevice, encoder: &mut CommandEncoder, fine_capacity: u32) {
        let need = u64::from(fine_capacity.max(1)) * 32;
        if need > self.tile_sums.size() {
            self.tile_sums = Self::tile_sums_buffer(device, fine_capacity);
            let stats = Self::new_stats(device, fine_capacity);
            encoder.copy_buffer_to_buffer(&self.carry_stats, 0, &stats, 0, CARRY_STATS_BYTES);
            self.carry_stats = stats;
            self.groups.clear();
        }
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.fixed_and_coarse_bytes() + self.tile_sums.size() + self.carry_stats.size() - CARRY_STATS_BYTES
    }

    pub(crate) fn fixed_and_coarse_bytes(&self) -> u64 {
        self.atlas.planes().iter().map(|p| crate::texture_bytes(&p.texture)).sum::<u64>()
            + self.slots_buf.size()
            + self.coarse_grid.size()
            + self.fine_grid.size()
            + CARRY_STATS_BYTES
            + self.carry_scales.size()
            + self.cparams.size()
            + self.forces.size()
    }

    pub(crate) fn cold_rows(extent: [u32; 2], fine_tiles: &[[u32; 2]]) -> u32 {
        let mut needed = BTreeSet::new();
        for &ft in fine_tiles {
            let (lo, hi) = coarse_tiles_range(extent, ft);
            for cy in lo[1]..=hi[1] {
                for cx in lo[0]..=hi[0] {
                    needed.insert([cx, cy]);
                }
            }
        }
        needed.len().div_ceil(COARSE_SLOTS as usize).max(1).next_power_of_two() as u32
    }

    pub(crate) fn cold_peak_bytes(extent: [u32; 2], fine_tiles: &[[u32; 2]]) -> u64 {
        let rows = Self::cold_rows(extent, fine_tiles);
        u64::from(rows) * COARSE_ROW_BYTES + COARSE_FIXED_BASE_BYTES + grid_bytes(extent)
    }

    pub(crate) fn phase(&self) -> CoarsePhase {
        CoarsePhase {
            u_parity: self.u_parity,
            moving: self.moving,
            pending_forces: self.pending_forces.clone(),
            dirty: self.dirty,
        }
    }

    pub(crate) fn set_phase(&mut self, phase: CoarsePhase) {
        self.u_parity = phase.u_parity;
        self.moving = phase.moving;
        self.pending_forces = phase.pending_forces;
        self.dirty = phase.dirty;
        self.last_cparams = None;
    }

    pub(crate) fn growth_bytes(&self, extent: [u32; 2], new_fine_tiles: &[[u32; 2]]) -> u64 {
        let mut added = BTreeSet::new();
        for &ft in new_fine_tiles {
            let (lo, hi) = coarse_tiles_range(extent, ft);
            for cy in lo[1]..=hi[1] {
                for cx in lo[0]..=hi[0] {
                    if !self.tiles.contains_key(&[cx, cy]) {
                        added.insert([cx, cy]);
                    }
                }
            }
        }
        let want = self.tiles.len() + added.len();
        if want <= self.occupants.len() {
            return 0;
        }
        let mut rows = self.atlas.rows;
        while ((rows * COARSE_SLOTS) as usize) < want {
            rows *= 2;
        }
        let next = rows.min(self.max_rows);
        if next <= self.atlas.rows {
            return 0;
        }
        u64::from(next) * COARSE_ROW_BYTES
    }

    pub(crate) fn push_forces(&mut self, forces: &[CoarseForce]) {
        if forces.is_empty() || (!self.moving && forces.iter().all(|force| force.goal == [0.; 2])) {
            return;
        }
        self.pending_forces.extend_from_slice(forces);
        self.moving = true;
    }

    pub(crate) fn hold_contacts(&mut self, contacts: impl Iterator<Item = CoarseForce>) {
        if self.moving && self.pending_forces.is_empty() {
            self.pending_forces.extend(contacts);
        }
    }

    pub(crate) fn has_work(&self) -> bool {
        self.moving || !self.pending_forces.is_empty()
    }

    pub(crate) fn set_moving(&mut self, moving: bool) {
        if self.pending_forces.is_empty() {
            self.moving = moving;
        }
    }

    pub(crate) fn clear_velocity(&mut self, encoder: &mut CommandEncoder, zeros: &wgpu::Buffer) {
        for &slot in self.tiles.values() {
            clear_coarse_slot(encoder, zeros, &self.atlas.u[0].texture, slot);
            clear_coarse_slot(encoder, zeros, &self.atlas.u[1].texture, slot);
        }
        encoder.clear_buffer(&self.carry_stats, 0, None);
        self.pending_forces.clear();
        self.moving = false;
    }

    pub(crate) fn clear_pending(&mut self) {
        self.pending_forces.clear();
        self.moving = false;
    }

    pub(crate) fn stats_buffer(&self) -> &wgpu::Buffer {
        &self.carry_stats
    }

    pub(crate) fn tile_sums(&self) -> &wgpu::Buffer {
        &self.tile_sums
    }

    pub(crate) fn mark_dirty(&mut self) {
        self.dirty = true;
        self.groups.clear();
    }

    pub(super) fn tile_count(&self) -> usize { self.tiles.len() }
    pub(super) fn slot_order(&self) -> Vec<[u32; 2]> { self.occupants.iter().flatten().copied().collect() }

    pub(crate) fn u_texture(&self) -> &wgpu::Texture {
        &self.atlas.u[self.u_parity].texture
    }

    #[cfg(test)]
    pub(crate) fn u_aux_texture(&self) -> &wgpu::Texture {
        &self.atlas.u[1 - self.u_parity].texture
    }

    #[cfg(test)]
    pub(crate) fn meta_texture(&self) -> &wgpu::Texture {
        &self.atlas.meta.texture
    }

    #[cfg(test)]
    pub(crate) fn q_texture(&self) -> &wgpu::Texture {
        &self.atlas.q[0].texture
    }

    pub(crate) fn tile_slot(&self, ctile: [u32; 2]) -> Option<u32> {
        self.tiles.get(&ctile).copied()
    }

    #[cfg(test)]
    pub(crate) fn is_moving(&self) -> bool {
        self.moving
    }

    #[cfg(test)]
    pub(crate) fn atlas_rows(&self) -> u32 {
        self.atlas.rows
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_prepared_carry(
        &mut self,
        device: &PipelineDevice,
        pipelines: &CoarsePipelines,
        encoder: &mut CommandEncoder,
        uploads: &mut Uploads,
        extent: [u32; 2],
        selected: bool,
        fine_slots: &wgpu::Buffer,
        resident: &DispatchList,
        fine_parity: usize,
        fields: &[super::Fields; 2],
        link: &Plane,
        carry_f16: &[Plane; 3],
        flux_a: &Plane,
        flux_b: &Plane,
        act_r32: &Plane,
        linear_sampler: &wgpu::Sampler,
        activity: &wgpu::Buffer,
        reach_dirty: &wgpu::Buffer,
        moving: bool,
        run_sync: bool,
    ) -> Result<(), GpuRasterError> {
        let df = doc_cells(extent, self.pitch);
        let dc = doc_coarse(extent);
        let groups = self.pitch.slot_cells() / 8;
        let tile_count: u32 = resident.counts.iter().copied().sum();
        let mut cparam_words = [
            df[0], df[1], dc[0], dc[1],
            self.fine_grid_dim[0], self.fine_grid_dim[1],
            self.coarse_grid_dim[0], self.coarse_grid_dim[1],
            0, u32::from(selected), fine_parity as u32, tile_count,
            0, 0, 0, 0,
        ];
        uploads.write_mapped(encoder, &self.cparams, 0, CPARAMS_BYTES, |mapped| {
            crate::vector::fill_words(mapped, 0, cparam_words.into_iter());
        })?;
        self.last_cparams = Some(cparam_words);
        self.cparams_receipt = Some(encoder.submission());
        let init_stats = [u32::from(moving), u32::from(moving), 0u32, 0u32];
        uploads.write_mapped(encoder, &self.carry_stats, 0, self.carry_stats.size(), |mapped| {
            crate::vector::fill_words(mapped, 0, init_stats.into_iter().chain(std::iter::repeat_n(3, (mapped.len() - 16) / 4)));
        })?;
        let spare_p = 1 - fine_parity;
        let cur = &fields[fine_parity];
        let spare = &fields[spare_p];
        let samp = wgpu::BindingResource::Sampler(linear_sampler);
        let run = |encoder: &mut CommandEncoder, entry: CoarseEntry, group: &wgpu::BindGroup, wg: [u32; 3]| {
            let pass = encoder.watercolor_pass(wg, false, 1);
            pass.set_pipeline(pipelines.pipelines[entry as usize].compile());
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups(wg[0], wg[1], wg[2]);
        };
        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = bind(device, pipelines, CoarseEntry::CarryPrep, &[
                self.cparams.as_entire_binding(), fine_slots.as_entire_binding(), resident.buffers[chunk].as_entire_binding(),
                self.carry_stats.as_entire_binding(), cur.state.resource(), link.resource(),
                carry_f16[0].resource(), carry_f16[2].resource(),
            ]);
            run(encoder, CoarseEntry::CarryPrep, &g, [groups, groups, count]);
        }
        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = bind(device, pipelines, CoarseEntry::CarryFwdFast, &[
                self.cparams.as_entire_binding(), fine_slots.as_entire_binding(), resident.buffers[chunk].as_entire_binding(),
                self.carry_stats.as_entire_binding(), flux_b.resource(),
                carry_f16[0].resource(), carry_f16[1].resource(), carry_f16[2].resource(), samp.clone(),
            ]);
            run(encoder, CoarseEntry::CarryFwdFast, &g, [groups, groups, count]);
        }
        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = bind(device, pipelines, CoarseEntry::CarryFwdHw, &[
                self.cparams.as_entire_binding(), self.fine_grid.as_entire_binding(), fine_slots.as_entire_binding(),
                resident.buffers[chunk].as_entire_binding(), self.carry_stats.as_entire_binding(), link.resource(),
                flux_b.resource(), carry_f16[0].resource(), carry_f16[1].resource(), carry_f16[2].resource(), samp.clone(),
            ]);
            run(encoder, CoarseEntry::CarryFwdHw, &g, [groups, groups, count]);
        }
        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = bind(device, pipelines, CoarseEntry::CarryMcFast, &[
                self.cparams.as_entire_binding(), fine_slots.as_entire_binding(), resident.buffers[chunk].as_entire_binding(),
                self.carry_stats.as_entire_binding(), cur.state.resource(), flux_b.resource(), flux_a.resource(),
                carry_f16[0].resource(), carry_f16[2].resource(), samp.clone(),
            ]);
            run(encoder, CoarseEntry::CarryMcFast, &g, [groups, groups, count]);
        }
        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = bind(device, pipelines, CoarseEntry::CarryMcHw, &[
                self.cparams.as_entire_binding(), self.fine_grid.as_entire_binding(), fine_slots.as_entire_binding(),
                resident.buffers[chunk].as_entire_binding(), self.carry_stats.as_entire_binding(), link.resource(),
                cur.state.resource(), flux_b.resource(), flux_a.resource(), carry_f16[0].resource(), carry_f16[2].resource(), samp.clone(),
            ]);
            run(encoder, CoarseEntry::CarryMcHw, &g, [groups, groups, count]);
        }
        let mut chunk_base = 0u32;
        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            if chunk_base != cparam_words[12] {
                cparam_words[12] = chunk_base;
                uploads.write_mapped(encoder, &self.cparams, 0, CPARAMS_BYTES, |mapped| {
                    crate::vector::fill_words(mapped, 0, cparam_words.into_iter());
                })?;
                self.last_cparams = Some(cparam_words);
            }
            let g = bind(device, pipelines, CoarseEntry::CarrySumTiles, &[
                self.cparams.as_entire_binding(), resident.buffers[chunk].as_entire_binding(),
                self.carry_stats.as_entire_binding(), self.tile_sums.as_entire_binding(),
                cur.state.resource(), flux_a.resource(),
            ]);
            run(encoder, CoarseEntry::CarrySumTiles, &g, [1, 1, count]);
            chunk_base += count;
        }
        let scales_g = bind(device, pipelines, CoarseEntry::CarryScales, &[
            self.cparams.as_entire_binding(), self.carry_stats.as_entire_binding(),
            self.carry_scales.as_entire_binding(), self.tile_sums.as_entire_binding(),
        ]);
        run(encoder, CoarseEntry::CarryScales, &scales_g, [1, 1, 1]);
        let plane_bytes = reach_dirty.size() / super::TILE_FLAGS_PLANES;
        encoder.clear_buffer(reach_dirty, 4 * plane_bytes, Some(4 * plane_bytes));
        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = bind(device, pipelines, CoarseEntry::CarryApplyFull, &[
                self.cparams.as_entire_binding(), fine_slots.as_entire_binding(), resident.buffers[chunk].as_entire_binding(),
                self.carry_stats.as_entire_binding(), self.carry_scales.as_entire_binding(),
                cur.state.resource(), cur.pops.resource(), cur.deposit.resource(), link.resource(), flux_a.resource(),
                spare.state.resource(), spare.pops.resource(), spare.deposit.resource(), act_r32.resource(),
                reach_dirty.as_entire_binding(),
            ]);
            run(encoder, CoarseEntry::CarryApplyFull, &g, [groups, groups, count]);
        }
        if run_sync {
            encoder.clear_buffer(reach_dirty, (2 + (1 - fine_parity as u64)) * plane_bytes, Some(plane_bytes));
            for chunk in 0..resident.counts.len() {
                let count = resident.counts[chunk];
                let g = bind(device, pipelines, CoarseEntry::CarryReduceAct, &[
                    self.cparams.as_entire_binding(), fine_slots.as_entire_binding(), resident.buffers[chunk].as_entire_binding(),
                    activity.as_entire_binding(), act_r32.resource(), reach_dirty.as_entire_binding(),
                ]);
                run(encoder, CoarseEntry::CarryReduceAct, &g, [1, 1, count]);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_carry_from_coarse_u(
        &mut self,
        device: &PipelineDevice,
        pipelines: &CoarsePipelines,
        encoder: &mut CommandEncoder,
        uploads: &mut Uploads,
        extent: [u32; 2],
        selected: bool,
        fine_slots: &wgpu::Buffer,
        resident: &DispatchList,
        fine_parity: usize,
        fields: &[super::Fields; 2],
        link: &Plane,
        carry_f16: &[Plane; 3],
        flux_a: &Plane,
        flux_b: &Plane,
        act_r32: &Plane,
        linear_sampler: &wgpu::Sampler,
        activity: &wgpu::Buffer,
        reach_dirty: &wgpu::Buffer,
    ) -> Result<(), GpuRasterError> {
        let df = doc_cells(extent, self.pitch);
        let dc = doc_coarse(extent);
        let groups = self.pitch.slot_cells() / 8;
        let tile_count: u32 = resident.counts.iter().copied().sum();
        let cparam_words = [
            df[0], df[1], dc[0], dc[1],
            self.fine_grid_dim[0], self.fine_grid_dim[1],
            self.coarse_grid_dim[0], self.coarse_grid_dim[1],
            0, u32::from(selected), fine_parity as u32, tile_count,
            0, 0, 0, 0,
        ];
        uploads.write_mapped(encoder, &self.cparams, 0, CPARAMS_BYTES, |mapped| {
            crate::vector::fill_words(mapped, 0, cparam_words.into_iter());
        })?;
        self.last_cparams = Some(cparam_words);
        let init_stats = [1u32, 1u32, 0u32, 0u32];
        uploads.write_mapped(encoder, &self.carry_stats, 0, self.carry_stats.size(), |mapped| {
            crate::vector::fill_words(mapped, 0, init_stats.into_iter().chain(std::iter::repeat_n(3, (mapped.len() - 16) / 4)));
        })?;
        let cur = &fields[fine_parity];
        let up = self.u_parity;
        let up_alt = 1 - up;
        let samp = wgpu::BindingResource::Sampler(linear_sampler);
        let run = |encoder: &mut CommandEncoder, entry: CoarseEntry, group: &wgpu::BindGroup, wg: [u32; 3]| {
            let visits = if entry == CoarseEntry::CarryScales { tile_count.div_ceil(64) } else { 1 };
            let pass = encoder.watercolor_pass(wg, false, visits);
            pass.set_pipeline(pipelines.pipelines[entry as usize].compile());
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups(wg[0], wg[1], wg[2]);
        };
        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = bind(device, pipelines, CoarseEntry::CarryPrep, &[
                self.cparams.as_entire_binding(), fine_slots.as_entire_binding(), resident.buffers[chunk].as_entire_binding(),
                self.carry_stats.as_entire_binding(), cur.state.resource(), link.resource(),
                carry_f16[0].resource(), carry_f16[1].resource(),
            ]);
            run(encoder, CoarseEntry::CarryPrep, &g, [groups, groups, count]);
        }
        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = bind(device, pipelines, CoarseEntry::CarryMfB1, &[
                self.cparams.as_entire_binding(), self.fine_grid.as_entire_binding(), fine_slots.as_entire_binding(),
                resident.buffers[chunk].as_entire_binding(), self.carry_stats.as_entire_binding(),
                carry_f16[1].resource(), carry_f16[2].resource(), samp.clone(),
            ]);
            run(encoder, CoarseEntry::CarryMfB1, &g, [groups, groups, count]);
        }
        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = bind(device, pipelines, CoarseEntry::CarryDisp, &[
                self.cparams.as_entire_binding(), self.coarse_grid.as_entire_binding(), self.fine_grid.as_entire_binding(),
                fine_slots.as_entire_binding(), resident.buffers[chunk].as_entire_binding(), self.carry_stats.as_entire_binding(),
                cur.state.resource(), link.resource(), self.atlas.u[up].resource(), self.atlas.u[up_alt].resource(),
                carry_f16[2].resource(), carry_f16[1].resource(), samp.clone(),
            ]);
            run(encoder, CoarseEntry::CarryDisp, &g, [groups, groups, count]);
        }
        let spare = &fields[1 - fine_parity];
        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = bind(device, pipelines, CoarseEntry::CarryFwdFast, &[
                self.cparams.as_entire_binding(), fine_slots.as_entire_binding(), resident.buffers[chunk].as_entire_binding(),
                self.carry_stats.as_entire_binding(), flux_b.resource(),
                carry_f16[0].resource(), carry_f16[1].resource(), carry_f16[2].resource(), samp.clone(),
            ]);
            run(encoder, CoarseEntry::CarryFwdFast, &g, [groups, groups, count]);
            let g = bind(device, pipelines, CoarseEntry::CarryFwdHw, &[
                self.cparams.as_entire_binding(), self.fine_grid.as_entire_binding(), fine_slots.as_entire_binding(),
                resident.buffers[chunk].as_entire_binding(), self.carry_stats.as_entire_binding(), link.resource(),
                flux_b.resource(), carry_f16[0].resource(), carry_f16[1].resource(), carry_f16[2].resource(), samp.clone(),
            ]);
            run(encoder, CoarseEntry::CarryFwdHw, &g, [groups, groups, count]);
        }
        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = bind(device, pipelines, CoarseEntry::CarryMcFast, &[
                self.cparams.as_entire_binding(), fine_slots.as_entire_binding(), resident.buffers[chunk].as_entire_binding(),
                self.carry_stats.as_entire_binding(), cur.state.resource(), flux_b.resource(), flux_a.resource(),
                carry_f16[0].resource(), carry_f16[2].resource(), samp.clone(),
            ]);
            run(encoder, CoarseEntry::CarryMcFast, &g, [groups, groups, count]);
            let g = bind(device, pipelines, CoarseEntry::CarryMcHw, &[
                self.cparams.as_entire_binding(), self.fine_grid.as_entire_binding(), fine_slots.as_entire_binding(),
                resident.buffers[chunk].as_entire_binding(), self.carry_stats.as_entire_binding(), link.resource(),
                cur.state.resource(), flux_b.resource(), flux_a.resource(), carry_f16[0].resource(), carry_f16[2].resource(), samp.clone(),
            ]);
            run(encoder, CoarseEntry::CarryMcHw, &g, [groups, groups, count]);
        }
        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = bind(device, pipelines, CoarseEntry::CarrySumTiles, &[
                self.cparams.as_entire_binding(), resident.buffers[chunk].as_entire_binding(),
                self.carry_stats.as_entire_binding(), self.tile_sums.as_entire_binding(),
                cur.state.resource(), flux_a.resource(),
            ]);
            run(encoder, CoarseEntry::CarrySumTiles, &g, [1, 1, count]);
        }
        let scales_g = bind(device, pipelines, CoarseEntry::CarryScales, &[
            self.cparams.as_entire_binding(), self.carry_stats.as_entire_binding(),
            self.carry_scales.as_entire_binding(), self.tile_sums.as_entire_binding(),
        ]);
        run(encoder, CoarseEntry::CarryScales, &scales_g, [1, 1, 1]);
        let plane_bytes = reach_dirty.size() / super::TILE_FLAGS_PLANES;
        encoder.clear_buffer(reach_dirty, 4 * plane_bytes, Some(4 * plane_bytes));
        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = bind(device, pipelines, CoarseEntry::CarryApplyFull, &[
                self.cparams.as_entire_binding(), fine_slots.as_entire_binding(), resident.buffers[chunk].as_entire_binding(),
                self.carry_stats.as_entire_binding(), self.carry_scales.as_entire_binding(),
                cur.state.resource(), cur.pops.resource(), cur.deposit.resource(), link.resource(), flux_a.resource(),
                spare.state.resource(), spare.pops.resource(), spare.deposit.resource(), act_r32.resource(),
                reach_dirty.as_entire_binding(),
            ]);
            run(encoder, CoarseEntry::CarryApplyFull, &g, [groups, groups, count]);
        }
        encoder.clear_buffer(reach_dirty, (2 + (1 - fine_parity as u64)) * plane_bytes, Some(plane_bytes));
        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = bind(device, pipelines, CoarseEntry::CarryReduceAct, &[
                self.cparams.as_entire_binding(), fine_slots.as_entire_binding(), resident.buffers[chunk].as_entire_binding(),
                activity.as_entire_binding(), act_r32.resource(), reach_dirty.as_entire_binding(),
            ]);
            run(encoder, CoarseEntry::CarryReduceAct, &g, [1, 1, count]);
        }
        Ok(())
    }

    pub(crate) fn note_fine_tile(&mut self, fine_tile: [u32; 2], slot: u32) {
        if fine_tile[0] < self.fine_grid_dim[0] && fine_tile[1] < self.fine_grid_dim[1] {
            let idx = fine_tile[1] * self.fine_grid_dim[0] + fine_tile[0];
            let encoded = if slot == super::MISSING { 0 } else { slot + 1 };
            self.fine_grid_updates.push((idx, encoded));
            self.dirty = true;
        }
    }

    pub(crate) fn reserve_capacity_for_fine_tiles(
        &mut self,
        device: &PipelineDevice,
        encoder: &mut CommandEncoder,
        extent: [u32; 2],
        fine_tiles: &[[u32; 2]],
    ) -> Option<()> {
        let mut added = BTreeSet::new();
        for &fine_tile in fine_tiles {
            let (lo, hi) = coarse_tiles_range(extent, fine_tile);
            for cy in lo[1]..=hi[1] {
                for cx in lo[0]..=hi[0] {
                    if !self.tiles.contains_key(&[cx, cy]) {
                        added.insert([cx, cy]);
                    }
                }
            }
        }
        let want = self.tiles.len() + added.len();
        if want > self.occupants.len() {
            let mut rows = self.atlas.rows;
            while ((rows * COARSE_SLOTS) as usize) < want {
                rows *= 2;
            }
            let target = rows.min(self.max_rows);
            if ((target * COARSE_SLOTS) as usize) < want {
                return None;
            }
            self.grow_atlas_to(device, encoder, target)?;
        }
        Some(())
    }

    pub(crate) fn ensure_for_fine_tiles(
        &mut self,
        device: &PipelineDevice,
        encoder: &mut CommandEncoder,
        zeros: &wgpu::Buffer,
        extent: [u32; 2],
        fine_tiles: &[[u32; 2]],
    ) -> Option<()> {
        let mut added = BTreeSet::new();
        for &fine_tile in fine_tiles {
            let (lo, hi) = coarse_tiles_range(extent, fine_tile);
            for cy in lo[1]..=hi[1] {
                for cx in lo[0]..=hi[0] {
                    if !self.tiles.contains_key(&[cx, cy]) {
                        added.insert([cx, cy]);
                    }
                }
            }
        }
        let want = self.tiles.len() + added.len();
        if want > self.occupants.len() {
            let mut rows = self.atlas.rows;
            while ((rows * COARSE_SLOTS) as usize) < want {
                rows *= 2;
            }
            let target = rows.min(self.max_rows);
            if ((target * COARSE_SLOTS) as usize) < want {
                return None;
            }
            self.grow_atlas_to(device, encoder, target)?;
        }
        for ctile in added {
            self.allocate_coarse_tile(device, encoder, zeros, ctile)?;
        }
        Some(())
    }

    pub(super) fn allocate_coarse_tile(
        &mut self,
        device: &PipelineDevice,
        encoder: &mut CommandEncoder,
        zeros: &wgpu::Buffer,
        ctile: [u32; 2],
    ) -> Option<u32> {
        if let Some(&slot) = self.tiles.get(&ctile) {
            return Some(slot);
        }
        if !self.occupants.iter().any(Option::is_none) {
            let next = (self.atlas.rows * 2).min(self.max_rows);
            self.grow_atlas_to(device, encoder, next)?;
        }
        let slot = self.occupants.iter().position(Option::is_none)? as u32;
        self.occupants[slot as usize] = Some(ctile);
        self.tiles.insert(ctile, slot);
        for plane in self.atlas.planes() {
            clear_coarse_slot(encoder, zeros, &plane.texture, slot);
        }
        if ctile[0] < self.coarse_grid_dim[0] && ctile[1] < self.coarse_grid_dim[1] {
            let idx = ctile[1] * self.coarse_grid_dim[0] + ctile[0];
            self.coarse_grid_updates.push((idx, slot + 1));
        }
        self.slots_dirty = true;
        self.dirty = true;
        Some(slot)
    }

    fn grow_atlas_to(&mut self, device: &PipelineDevice, encoder: &mut CommandEncoder, rows: u32) -> Option<()> {
        let rows = rows.min(self.max_rows);
        if rows <= self.atlas.rows {
            return None;
        }
        let next = CoarseAtlas::new(device, rows);
        for (from, to) in self.atlas.planes().into_iter().zip(next.planes()) {
            encoder.copy_texture_to_texture(from.texture.as_image_copy(), to.texture.as_image_copy(), from.texture.size());
        }
        let cap = next.capacity();
        self.atlas = next;
        self.slots_buf = Self::slots_buffer(device, cap);
        self.occupants.resize(cap as usize, None);
        self.groups.clear();
        self.slots_dirty = true;
        self.dirty = true;
        Some(())
    }

    pub(crate) fn sync_topology(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads) -> Result<(), GpuRasterError> {
        if !self.dirty {
            return Ok(());
        }
        if self.slots_dirty && !self.tiles.is_empty() {
            let mut cslots = Vec::with_capacity(self.tiles.len() * COARSE_SLOT_BYTES as usize);
            for (&ctile, &slot) in &self.tiles {
                for w in [ctile[0], ctile[1], slot, 0] {
                    cslots.extend_from_slice(&w.to_le_bytes());
                }
            }
            uploads.write(encoder, &self.slots_buf, &cslots)?;
        }
        for &(idx, slot) in &self.coarse_grid_updates {
            uploads.write_at(encoder, &self.coarse_grid, u64::from(idx) * 4, &slot.to_le_bytes())?;
        }
        for &(idx, slot) in &self.fine_grid_updates {
            uploads.write_at(encoder, &self.fine_grid, u64::from(idx) * 4, &slot.to_le_bytes())?;
        }
        self.slots_dirty = false;
        self.coarse_grid_updates.clear();
        self.fine_grid_updates.clear();
        self.dirty = false;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn step(
        &mut self,
        device: &PipelineDevice,
        pipelines: &CoarsePipelines,
        encoder: &mut CommandEncoder,
        uploads: &mut Uploads,
        extent: [u32; 2],
        selected: bool,
        fine_slots: &wgpu::Buffer,
        resident: &DispatchList,
        fine_parity: usize,
        fields: &[super::Fields; 2],
        link: &Plane,
        carry_f16: &[Plane; 3],
        flux_a: &Plane,
        flux_b: &Plane,
        act_r32: &Plane,
        linear_sampler: &wgpu::Sampler,
        activity: &wgpu::Buffer,
        reach_dirty: &wgpu::Buffer,
    ) -> Result<bool, GpuRasterError> {
        if !self.has_work() || self.tiles.is_empty() {
            return Ok(false);
        }
        let forces = std::mem::take(&mut self.pending_forces);
        let first_count = forces.len().min(MAX_FORCES) as u32;
        let receipt = encoder.submission();
        if first_count > 0 {
            let first = !self.forces_receipt.as_ref().is_some_and(|held| held.same(&receipt));
            self.forces_receipt = Some(receipt.clone());
            let commands = if first { encoder.prologue() } else { &mut **encoder };
            let bytes = u64::from(first_count) * FORCE_STRIDE;
            uploads.write_mapped(commands, &self.forces, 0, bytes, |mapped| {
                crate::vector::fill_words(mapped, 0, forces.iter().take(first_count as usize).flat_map(CoarseForce::words));
            })?;
        }
        let df = doc_cells(extent, self.pitch);
        let dc = doc_coarse(extent);
        let groups = self.pitch.slot_cells() / 8;
        let tile_count: u32 = resident.counts.iter().copied().sum();
        let mut cparam_words = [
            df[0],
            df[1],
            dc[0],
            dc[1],
            self.fine_grid_dim[0],
            self.fine_grid_dim[1],
            self.coarse_grid_dim[0],
            self.coarse_grid_dim[1],
            first_count,
            u32::from(selected),
            fine_parity as u32,
            tile_count,
            0,
            0,
            0,
            0,
        ];
        let first_cp = !self.cparams_receipt.as_ref().is_some_and(|held| held.same(&receipt));
        self.cparams_receipt = Some(receipt);
        if self.last_cparams != Some(cparam_words) {
            let cp_commands = if first_cp { encoder.prologue() } else { &mut **encoder };
            uploads.write_mapped(cp_commands, &self.cparams, 0, CPARAMS_BYTES, |mapped| {
                crate::vector::fill_words(mapped, 0, cparam_words.into_iter());
            })?;
            self.last_cparams = Some(cparam_words);
        }

        let coarse_count = self.tiles.len() as u32;
        let start_up = self.u_parity;
        let start_alt = 1 - start_up;
        let spare_p = 1 - fine_parity;
        let cur = &fields[fine_parity];
        let spare = &fields[spare_p];
        let samp = wgpu::BindingResource::Sampler(linear_sampler);

        let run = |encoder: &mut CommandEncoder, entry: CoarseEntry, group: &wgpu::BindGroup, wg: [u32; 3]| {
            let visits = if entry == CoarseEntry::CarryScales { tile_count.div_ceil(64) } else { 1 };
            let pass = encoder.watercolor_pass(wg, false, visits);
            pass.set_pipeline(pipelines.pipelines[entry as usize].compile());
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups(wg[0], wg[1], wg[2]);
        };

        let run_forces = |encoder: &mut CommandEncoder, uploads: &mut Uploads, params: &wgpu::Buffer,
                          entry: CoarseEntry, group: &wgpu::BindGroup, count: u32| -> Result<(), GpuRasterError> {
            let [group_limit, visit_limit] = encoder.wash_limit();
            let width = ((visit_limit / count.max(1)).min(group_limit) / 4).max(1);
            for base in (0..coarse_count).step_by(width as usize) {
                if base != 0 { uploads.write_at(encoder, params, 12 * 4, &base.to_le_bytes())?; }
                let z = (coarse_count - base).min(width);
                let pass = encoder.watercolor_pass([2, 2, z], false, count);
                pass.set_pipeline(pipelines.pipelines[entry as usize].compile());
                pass.set_bind_group(0, group, &[]);
                pass.dispatch_workgroups(2, 2, z);
            }
            if coarse_count > width { uploads.write_at(encoder, params, 12 * 4, &0u32.to_le_bytes())?; }
            Ok(())
        };

        let zero_g = self.cached(CoarseEntry::ZeroStats, 0, 0, 0, |s| {
            bind(device, pipelines, CoarseEntry::ZeroStats, &[
                s.cparams.as_entire_binding(),
                s.carry_stats.as_entire_binding(),
                reach_dirty.as_entire_binding(),
            ])
        });
        run(encoder, CoarseEntry::ZeroStats, &zero_g, [1, 1, 1]);

        let restrict_g = self.cached(CoarseEntry::Restrict, fine_parity, 0, 0, |s| {
            bind(
                device,
                pipelines,
                CoarseEntry::Restrict,
                &[
                    s.cparams.as_entire_binding(),
                    s.slots_buf.as_entire_binding(),
                    s.fine_grid.as_entire_binding(),
                    cur.state.resource(),
                    link.resource(),
                    s.atlas.q[0].resource(),
                    s.atlas.q[1].resource(),
                ],
            )
        });
        run(encoder, CoarseEntry::Restrict, &restrict_g, [2, 2, coarse_count]);

        let blur_g = self.cached(CoarseEntry::BlurForce, start_up, 0, 0, |s| {
            bind(
                device,
                pipelines,
                CoarseEntry::BlurForce,
                &[
                    s.cparams.as_entire_binding(),
                    s.slots_buf.as_entire_binding(),
                    s.coarse_grid.as_entire_binding(),
                    s.forces.as_entire_binding(),
                    s.carry_stats.as_entire_binding(),
                    s.atlas.u[start_up].resource(),
                    s.atlas.q[0].resource(),
                    s.atlas.q[1].resource(),
                    s.atlas.meta.resource(),
                    s.atlas.u[start_alt].resource(),
                ],
            )
        });
        run_forces(encoder, uploads, &self.cparams, CoarseEntry::BlurForce, &blur_g, first_count)?;

        let mut u_cur = start_alt;
        if forces.len() > MAX_FORCES {
            for chunk in forces[MAX_FORCES..].chunks(MAX_FORCES) {
                let count = chunk.len() as u32;
                let bytes = u64::from(count) * FORCE_STRIDE;
                uploads.write_mapped(encoder, &self.forces, 0, bytes, |mapped| {
                    crate::vector::fill_words(mapped, 0, chunk.iter().flat_map(CoarseForce::words));
                })?;
                cparam_words[8] = count;
                if self.last_cparams != Some(cparam_words) {
                    uploads.write_mapped(encoder, &self.cparams, 0, CPARAMS_BYTES, |mapped| {
                        crate::vector::fill_words(mapped, 0, cparam_words.into_iter());
                    })?;
                    self.last_cparams = Some(cparam_words);
                }
                let u_next = 1 - u_cur;
                let apply_g = self.cached(CoarseEntry::ApplyForces, u_cur, 0, 0, |s| {
                    bind(
                        device,
                        pipelines,
                        CoarseEntry::ApplyForces,
                        &[
                            s.cparams.as_entire_binding(),
                            s.slots_buf.as_entire_binding(),
                            s.forces.as_entire_binding(),
                            s.carry_stats.as_entire_binding(),
                            s.atlas.u[u_cur].resource(),
                            s.atlas.u[u_next].resource(),
                        ],
                    )
                });
                run_forces(encoder, uploads, &self.cparams, CoarseEntry::ApplyForces, &apply_g, count)?;
                u_cur = u_next;
            }
        }

        let up_alt = u_cur;
        let up = 1 - up_alt;

        let adv_g = self.cached(CoarseEntry::AdvectFriction, up, 0, 0, |s| {
            bind(
                device,
                pipelines,
                CoarseEntry::AdvectFriction,
                &[
                    s.cparams.as_entire_binding(),
                    s.slots_buf.as_entire_binding(),
                    s.coarse_grid.as_entire_binding(),
                    s.carry_stats.as_entire_binding(),
                    s.atlas.meta.resource(),
                    s.atlas.u[up_alt].resource(),
                    s.atlas.u[up].resource(),
                ],
            )
        });
        run(encoder, CoarseEntry::AdvectFriction, &adv_g, [2, 2, coarse_count]);

        let vort_g = self.cached(CoarseEntry::Vort, up, 0, 0, |s| {
            bind(
                device,
                pipelines,
                CoarseEntry::Vort,
                &[
                    s.cparams.as_entire_binding(),
                    s.slots_buf.as_entire_binding(),
                    s.coarse_grid.as_entire_binding(),
                    s.carry_stats.as_entire_binding(),
                    s.atlas.u[up].resource(),
                    s.atlas.q[0].resource(),
                ],
            )
        });
        run(encoder, CoarseEntry::Vort, &vort_g, [2, 2, coarse_count]);

        let conf_g = self.cached(CoarseEntry::Confine, up, 0, 0, |s| {
            bind(
                device,
                pipelines,
                CoarseEntry::Confine,
                &[
                    s.cparams.as_entire_binding(),
                    s.slots_buf.as_entire_binding(),
                    s.coarse_grid.as_entire_binding(),
                    s.carry_stats.as_entire_binding(),
                    s.atlas.meta.resource(),
                    s.atlas.u[up].resource(),
                    s.atlas.q[0].resource(),
                    s.atlas.u[up_alt].resource(),
                ],
            )
        });
        run(encoder, CoarseEntry::Confine, &conf_g, [2, 2, coarse_count]);

        let visc_g = self.cached(CoarseEntry::Visc, up, 0, 0, |s| {
            bind(
                device,
                pipelines,
                CoarseEntry::Visc,
                &[
                    s.cparams.as_entire_binding(),
                    s.slots_buf.as_entire_binding(),
                    s.coarse_grid.as_entire_binding(),
                    s.carry_stats.as_entire_binding(),
                    s.atlas.meta.resource(),
                    s.atlas.u[up_alt].resource(),
                    s.atlas.u[up].resource(),
                    s.atlas.q[0].resource(),
                ],
            )
        });
        run(encoder, CoarseEntry::Visc, &visc_g, [2, 2, coarse_count]);

        let div_g = self.cached(CoarseEntry::Div, up, 0, 0, |s| {
            bind(
                device,
                pipelines,
                CoarseEntry::Div,
                &[
                    s.cparams.as_entire_binding(),
                    s.slots_buf.as_entire_binding(),
                    s.coarse_grid.as_entire_binding(),
                    s.carry_stats.as_entire_binding(),
                    s.atlas.meta.resource(),
                    s.atlas.u[up].resource(),
                    s.atlas.u[up_alt].resource(),
                ],
            )
        });
        run(encoder, CoarseEntry::Div, &div_g, [2, 2, coarse_count]);

        let jac0 = self.cached(CoarseEntry::Jacobi, up, 0, 0, |s| {
            bind(
                device,
                pipelines,
                CoarseEntry::Jacobi,
                &[
                    s.cparams.as_entire_binding(),
                    s.slots_buf.as_entire_binding(),
                    s.coarse_grid.as_entire_binding(),
                    s.carry_stats.as_entire_binding(),
                    s.atlas.u[up_alt].resource(),
                    s.atlas.q[0].resource(),
                    s.atlas.q[1].resource(),
                ],
            )
        });
        let jac1 = self.cached(CoarseEntry::Jacobi, up, 1, 0, |s| {
            bind(
                device,
                pipelines,
                CoarseEntry::Jacobi,
                &[
                    s.cparams.as_entire_binding(),
                    s.slots_buf.as_entire_binding(),
                    s.coarse_grid.as_entire_binding(),
                    s.carry_stats.as_entire_binding(),
                    s.atlas.u[up_alt].resource(),
                    s.atlas.q[1].resource(),
                    s.atlas.q[0].resource(),
                ],
            )
        });
        for iter in 0..JACOBI_PAIRS {
            run(encoder, CoarseEntry::Jacobi, if iter % 2 == 0 { &jac0 } else { &jac1 }, [2, 2, coarse_count]);
        }

        let proj_g = self.cached(CoarseEntry::Project, up, 0, 0, |s| {
            bind(
                device,
                pipelines,
                CoarseEntry::Project,
                &[
                    s.cparams.as_entire_binding(),
                    s.slots_buf.as_entire_binding(),
                    s.coarse_grid.as_entire_binding(),
                    s.fine_grid.as_entire_binding(),
                    s.carry_stats.as_entire_binding(),
                    s.atlas.meta.resource(),
                    s.atlas.u[up].resource(),
                    s.atlas.q[0].resource(),
                    s.atlas.u[up_alt].resource(),
                    s.atlas.q[1].resource(),
                ],
            )
        });
        run(encoder, CoarseEntry::Project, &proj_g, [2, 2, coarse_count]);

        let tea_g = self.cached(CoarseEntry::TeaGrad, up, 0, 0, |s| {
            bind(
                device,
                pipelines,
                CoarseEntry::TeaGrad,
                &[
                    s.cparams.as_entire_binding(),
                    s.slots_buf.as_entire_binding(),
                    s.coarse_grid.as_entire_binding(),
                    s.carry_stats.as_entire_binding(),
                    s.atlas.q[1].resource(),
                    s.atlas.u[up].resource(),
                ],
            )
        });
        run(encoder, CoarseEntry::TeaGrad, &tea_g, [2, 2, coarse_count]);

        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = self.cached(CoarseEntry::CarryPrep, fine_parity, 0, chunk, |s| {
                bind(
                    device,
                    pipelines,
                    CoarseEntry::CarryPrep,
                    &[
                        s.cparams.as_entire_binding(),
                        fine_slots.as_entire_binding(),
                        resident.buffers[chunk].as_entire_binding(),
                        s.carry_stats.as_entire_binding(),
                        cur.state.resource(),
                        link.resource(),
                        carry_f16[0].resource(),
                        carry_f16[1].resource(),
                    ],
                )
            });
            run(encoder, CoarseEntry::CarryPrep, &g, [groups, groups, count]);
        }

        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = self.cached(CoarseEntry::CarryMfB1, 0, 0, chunk, |s| {
                bind(
                    device,
                    pipelines,
                    CoarseEntry::CarryMfB1,
                    &[
                        s.cparams.as_entire_binding(),
                        s.fine_grid.as_entire_binding(),
                        fine_slots.as_entire_binding(),
                        resident.buffers[chunk].as_entire_binding(),
                        s.carry_stats.as_entire_binding(),
                        carry_f16[1].resource(),
                        carry_f16[2].resource(),
                        samp.clone(),
                    ],
                )
            });
            run(encoder, CoarseEntry::CarryMfB1, &g, [groups, groups, count]);
        }

        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = self.cached(CoarseEntry::CarryDisp, fine_parity, up, chunk, |s| {
                bind(
                    device,
                    pipelines,
                    CoarseEntry::CarryDisp,
                    &[
                        s.cparams.as_entire_binding(),
                        s.coarse_grid.as_entire_binding(),
                        s.fine_grid.as_entire_binding(),
                        fine_slots.as_entire_binding(),
                        resident.buffers[chunk].as_entire_binding(),
                        s.carry_stats.as_entire_binding(),
                        cur.state.resource(),
                        link.resource(),
                        s.atlas.u[up_alt].resource(),
                        s.atlas.u[up].resource(),
                        carry_f16[2].resource(),
                        carry_f16[1].resource(),
                        samp.clone(),
                    ],
                )
            });
            run(encoder, CoarseEntry::CarryDisp, &g, [groups, groups, count]);
        }

        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = self.cached(CoarseEntry::CarryFwdFast, 0, 0, chunk, |s| {
                bind(
                    device,
                    pipelines,
                    CoarseEntry::CarryFwdFast,
                    &[
                        s.cparams.as_entire_binding(),
                        fine_slots.as_entire_binding(),
                        resident.buffers[chunk].as_entire_binding(),
                        s.carry_stats.as_entire_binding(),
                        flux_b.resource(),
                        carry_f16[0].resource(),
                        carry_f16[1].resource(),
                        carry_f16[2].resource(),
                        samp.clone(),
                    ],
                )
            });
            run(encoder, CoarseEntry::CarryFwdFast, &g, [groups, groups, count]);
        }

        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = self.cached(CoarseEntry::CarryFwdHw, 0, 0, chunk, |s| {
                bind(
                    device,
                    pipelines,
                    CoarseEntry::CarryFwdHw,
                    &[
                        s.cparams.as_entire_binding(),
                        s.fine_grid.as_entire_binding(),
                        fine_slots.as_entire_binding(),
                        resident.buffers[chunk].as_entire_binding(),
                        s.carry_stats.as_entire_binding(),
                        link.resource(),
                        flux_b.resource(),
                        carry_f16[0].resource(),
                        carry_f16[1].resource(),
                        carry_f16[2].resource(),
                        samp.clone(),
                    ],
                )
            });
            run(encoder, CoarseEntry::CarryFwdHw, &g, [groups, groups, count]);
        }

        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = self.cached(CoarseEntry::CarryMcFast, fine_parity, 0, chunk, |s| {
                bind(
                    device,
                    pipelines,
                    CoarseEntry::CarryMcFast,
                    &[
                        s.cparams.as_entire_binding(),
                        fine_slots.as_entire_binding(),
                        resident.buffers[chunk].as_entire_binding(),
                        s.carry_stats.as_entire_binding(),
                        cur.state.resource(),
                        flux_b.resource(),
                        flux_a.resource(),
                        carry_f16[0].resource(),
                        carry_f16[2].resource(),
                        samp.clone(),
                    ],
                )
            });
            run(encoder, CoarseEntry::CarryMcFast, &g, [groups, groups, count]);
        }

        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = self.cached(CoarseEntry::CarryMcHw, fine_parity, 0, chunk, |s| {
                bind(
                    device,
                    pipelines,
                    CoarseEntry::CarryMcHw,
                    &[
                        s.cparams.as_entire_binding(),
                        s.fine_grid.as_entire_binding(),
                        fine_slots.as_entire_binding(),
                        resident.buffers[chunk].as_entire_binding(),
                        s.carry_stats.as_entire_binding(),
                        link.resource(),
                        cur.state.resource(),
                        flux_b.resource(),
                        flux_a.resource(),
                        carry_f16[0].resource(),
                        carry_f16[2].resource(),
                        samp.clone(),
                    ],
                )
            });
            run(encoder, CoarseEntry::CarryMcHw, &g, [groups, groups, count]);
        }

        let mut chunk_base = 0u32;
        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            if chunk_base != cparam_words[12] {
                cparam_words[12] = chunk_base;
                uploads.write_mapped(encoder, &self.cparams, 0, CPARAMS_BYTES, |mapped| {
                    crate::vector::fill_words(mapped, 0, cparam_words.into_iter());
                })?;
                self.last_cparams = Some(cparam_words);
            }
            let g = self.cached(CoarseEntry::CarrySumTiles, fine_parity, 0, chunk, |s| {
                bind(
                    device,
                    pipelines,
                    CoarseEntry::CarrySumTiles,
                    &[
                        s.cparams.as_entire_binding(),
                        resident.buffers[chunk].as_entire_binding(),
                        s.carry_stats.as_entire_binding(),
                        s.tile_sums.as_entire_binding(),
                        cur.state.resource(),
                        flux_a.resource(),
                    ],
                )
            });
            run(encoder, CoarseEntry::CarrySumTiles, &g, [1, 1, count]);
            chunk_base += count;
        }

        let scales_g = self.cached(CoarseEntry::CarryScales, 0, 0, 0, |s| {
            bind(
                device,
                pipelines,
                CoarseEntry::CarryScales,
                &[
                    s.cparams.as_entire_binding(),
                    s.carry_stats.as_entire_binding(),
                    s.carry_scales.as_entire_binding(),
                    s.tile_sums.as_entire_binding(),
                ],
            )
        });
        run(encoder, CoarseEntry::CarryScales, &scales_g, [1, 1, 1]);

        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = self.cached(CoarseEntry::CarryApplyFull, fine_parity, 0, chunk, |s| {
                bind(
                    device,
                    pipelines,
                    CoarseEntry::CarryApplyFull,
                    &[
                        s.cparams.as_entire_binding(),
                        fine_slots.as_entire_binding(),
                        resident.buffers[chunk].as_entire_binding(),
                        s.carry_stats.as_entire_binding(),
                        s.carry_scales.as_entire_binding(),
                        cur.state.resource(),
                        cur.pops.resource(),
                        cur.deposit.resource(),
                        link.resource(),
                        flux_a.resource(),
                        spare.state.resource(),
                        spare.pops.resource(),
                        spare.deposit.resource(),
                        act_r32.resource(),
                        reach_dirty.as_entire_binding(),
                    ],
                )
            });
            run(encoder, CoarseEntry::CarryApplyFull, &g, [groups, groups, count]);
        }

        for chunk in 0..resident.counts.len() {
            let count = resident.counts[chunk];
            let g = self.cached(CoarseEntry::CarryReduceAct, 0, 0, chunk, |s| {
                bind(
                    device,
                    pipelines,
                    CoarseEntry::CarryReduceAct,
                    &[
                        s.cparams.as_entire_binding(),
                        fine_slots.as_entire_binding(),
                        resident.buffers[chunk].as_entire_binding(),
                        activity.as_entire_binding(),
                        act_r32.resource(),
                        reach_dirty.as_entire_binding(),
                    ],
                )
            });
            run(encoder, CoarseEntry::CarryReduceAct, &g, [1, 1, count]);
        }

        self.u_parity = up_alt;
        Ok(true)
    }

    fn cached(
        &mut self,
        entry: CoarseEntry,
        a: usize,
        b: usize,
        chunk: usize,
        build: impl FnOnce(&Self) -> wgpu::BindGroup,
    ) -> wgpu::BindGroup {
        let key = (entry, a, b, chunk);
        if !self.groups.contains_key(&key) {
            let group = build(self);
            self.groups.insert(key, group);
        }
        self.groups[&key].clone()
    }
}

fn bind(
    device: &PipelineDevice,
    pipelines: &CoarsePipelines,
    entry: CoarseEntry,
    resources: &[wgpu::BindingResource<'_>],
) -> wgpu::BindGroup {
    let (name, bindings) = COARSE_ENTRIES[entry as usize];
    assert_eq!(bindings.len(), resources.len(), "{name}");
    let entries: Vec<wgpu::BindGroupEntry> = bindings
        .iter()
        .zip(resources)
        .map(|(&binding, resource)| wgpu::BindGroupEntry { binding: binding as u32, resource: resource.clone() })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(name),
        layout: &pipelines.layouts[entry as usize],
        entries: &entries,
    })
}

fn clear_coarse_slot(encoder: &mut CommandEncoder, zeros: &wgpu::Buffer, texture: &wgpu::Texture, slot: u32) {
    let [x, y] = [slot % COARSE_SLOTS * COARSE_TILE, slot / COARSE_SLOTS * COARSE_TILE];
    let row = COARSE_TILE * texture.format().block_copy_size(None).unwrap();
    let stride = row.div_ceil(256) * 256;
    encoder.copy_buffer_to_texture(
        wgpu::TexelCopyBufferInfo {
            buffer: zeros,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: Some(COARSE_TILE) },
        },
        wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d { x, y, z: 0 }, aspect: wgpu::TextureAspect::All },
        wgpu::Extent3d { width: COARSE_TILE, height: COARSE_TILE, depth_or_array_layers: 1 },
    );
}
