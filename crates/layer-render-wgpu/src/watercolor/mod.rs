use crate::{deferred::Deferred, paper::Grain, submission::{CommandEncoder, Submission}, GpuRasterError, PipelineDevice, Uploads};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

mod coarse;
mod frame;
mod history;
mod timeline;
mod wet;
#[cfg(test)]
mod frame_tests;
#[cfg(test)]
mod tests;

pub(crate) use coarse::CoarseForce;
pub(crate) use frame::{Legacy, WashBudget, WashFlights, WashWork};
pub(crate) use timeline::{Tick, Timeline};
pub(crate) use wet::{simulated, simulates, Lease, Op, Plan, Timing, Wet};

pub(crate) const SLOT_CELLS: u32 = 64;
pub(crate) const CELL_PIXELS: u32 = 4;
pub(crate) const TILE_PIXELS: u32 = SLOT_CELLS * CELL_PIXELS;
const ATLAS_SLOTS: u32 = 32;
const DISPATCH_SLOTS: usize = 4096;
const INJECT_GROUPS_PER_TILE: usize = (SLOT_CELLS / 8 * (SLOT_CELLS / 8)) as usize;
const CONTACT_TILES: usize = DISPATCH_SLOTS / INJECT_GROUPS_PER_TILE;
const CONTACT_LIST_STRIDE: u64 = DISPATCH_BYTES as u64 + 256;
const CONTACT_LISTS: u64 = 4;
const CONTACT_BYTES: u64 = CONTACT_LISTS * CONTACT_LIST_STRIDE;
const LIST_CONTACT: u64 = 0;
const LIST_BODY: u64 = 1;
const LIST_DEMAND: u64 = 2;
const LIST_FIELDS: u64 = 3;
const DISP_SHEAR_LIST: u64 = 0;
const DISP_RIDGE_LIST: u64 = 1;
const DISP_SHEAR_SCALES_OFFSET: u64 = DISP_SHEAR_LIST * CONTACT_LIST_STRIDE + DISPATCH_BYTES as u64 + 16;
const DISP_SHEAR_SUM_OFFSET: u64 = DISP_SHEAR_LIST * CONTACT_LIST_STRIDE + DISPATCH_BYTES as u64 + 32;
const DISP_LISTS_BYTES: u64 = 2 * CONTACT_LIST_STRIDE;
const DISPATCH_BYTES: usize = DISPATCH_SLOTS * 4;
const REL_MAX_BYTES: u64 = 4 * layer_render::MAX_WATERCOLOR_INTERVAL_DABS as u64;
const DAB_PACKET_FIXED_BYTES: u64 = 16 + 112 * layer_render::MAX_WATERCOLOR_INTERVAL_DABS as u64;
const DAB_PACKET_TILE_BYTES: u64 = 4;
const CONTACT_META_STRIDE: u64 = 256;
const CONTACT_META_SLOTS: usize = 512;
const CONTACT_META_BYTES: u64 = CONTACT_META_SLOTS as u64 * CONTACT_META_STRIDE;
const RIBBON_MAX_CELLS: usize = 1536;
const RIBBON_MAX_GEOM: usize = 4096;
const RIBBON_MAX_SPANS: usize = 48;
const RIBBON_MAX_TILES: usize = 16;
const RIBBON_MIN_SPANS: usize = 2;
const RIBBON_CELLS_BYTES: u64 = 153_824;
const RIBBON_GEOM_BYTES: u64 = (RIBBON_MAX_GEOM + RIBBON_MAX_SPANS) as u64 * 48;
const RIBBON_TMP_BYTES: u64 = RIBBON_MAX_CELLS as u64 * 64;
const RIBBON_META_SIZE: u64 = 8_576;
const RIBBON_META_STRIDE: u64 = 8_704;
const RIBBON_META_SLOTS: usize = 32;
const RIBBON_META_BYTES: u64 = RIBBON_META_SLOTS as u64 * RIBBON_META_STRIDE;
const RIBBON_FIXED_BYTES: u64 = RIBBON_CELLS_BYTES + RIBBON_GEOM_BYTES + RIBBON_TMP_BYTES + RIBBON_META_BYTES;
const BRUSH_SLOTS: u32 = 8;
pub(crate) const BRUSH_RECORD_STRIDE: u64 = 288;
const BRUSH_DELTA_STRIDE: u64 = 13 * 10 * 4;
const BRUSH_RECORD_BYTES: u64 = BRUSH_SLOTS as u64 * BRUSH_RECORD_STRIDE;
const BRUSH_DELTA_BYTES: u64 = BRUSH_SLOTS as u64 * BRUSH_DELTA_STRIDE;
const BEAD_RESULT_BYTES: u64 = 32;
pub(crate) const BAKE_BATCH: usize = 12;
const REACH_COLS: u32 = 4;
const REACH_CHUNKS: usize = 32;
const REACH_STRIDE: u64 = 256;
const BAKE_META_SIZE: u64 = REACH_STRIDE;
const REACH_SLOTS_BYTES: u64 = REACH_CHUNKS as u64 * REACH_STRIDE;
const ACTIVITY_BYTES: u64 = 20;
pub(super) const TILE_FLAGS_PLANES: u64 = 8;
const TILE_FLAGS_BYTES: u64 = TILE_FLAGS_PLANES * 4;
const DISP_MASK_BYTES: u64 = 24;
const SLOT_BYTES: usize = 48;
const MISSING: u32 = u32::MAX;
pub(crate) const SAMPLES: usize = 4;
const DEFAULT_EVAPORATION: f32 = 1.0;
const DEFAULT_RELIFT: f32 = 0.00798;
const DEFAULT_PIN: f32 = 0.7;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CellPitch { #[default] Fine, Coarse }
impl CellPitch {
    pub(crate) const fn index(self) -> usize { match self { Self::Fine => 0, Self::Coarse => 1 } }
    pub(crate) const fn cell_pixels(self) -> u32 { match self { Self::Fine => CELL_PIXELS, Self::Coarse => 8 } }
    pub(crate) const fn scale(self) -> u32 { self.cell_pixels() / CELL_PIXELS }
    pub(crate) const fn scale_f32(self) -> f32 { self.scale() as f32 }
    pub(crate) const fn slot_cells(self) -> u32 { TILE_PIXELS / self.cell_pixels() }
    pub(crate) const fn bake_margin(self) -> f32 { (5 * self.cell_pixels()) as f32 }
    pub(crate) const fn pitch(self) -> u32 { self.slot_cells() + 2 }
    pub(crate) const fn ring(self) -> u32 { 4 * self.slot_cells() + 4 }
    pub(crate) const fn reach_rows(self) -> u32 { self.slot_cells() + 10 }
    pub(crate) const fn paper_width(self) -> u32 { ATLAS_SLOTS * self.slot_cells() * CELL_PIXELS }
    pub(crate) const fn slot_extent(self) -> wgpu::Extent3d { wgpu::Extent3d { width: self.slot_cells(), height: self.slot_cells(), depth_or_array_layers: 1 } }
    const fn reach_h_bytes(self) -> u64 { (self.pitch() * self.reach_rows() * BAKE_BATCH as u32 * 8) as u64 }
    const fn subcell_pitch(self) -> u32 { self.slot_cells() * 4 + 2 }
    const fn bake_prep_size(self) -> [u32; 2] { [self.pitch() * REACH_COLS, self.pitch() * (BAKE_BATCH as u32 / REACH_COLS)] }
    const fn bake_subcell_size(self) -> [u32; 2] { [self.subcell_pitch() * REACH_COLS, self.subcell_pitch() * (BAKE_BATCH as u32 / REACH_COLS)] }
    const fn bake_prep_bytes(self) -> u64 {
        let [w, h] = self.bake_prep_size();
        match self {
            Self::Fine => 2 * (w * h * 8) as u64,
            Self::Coarse => {
                let [sw, sh] = self.bake_subcell_size();
                3 * (w * h * 8) as u64 + (sw * sh * 4) as u64
            }
        }
    }
    const fn fine_fixed_bytes(self) -> u64 {
        BRUSH_RECORD_BYTES + BRUSH_DELTA_BYTES + BEAD_RESULT_BYTES + DISP_LISTS_BYTES
            + REL_MAX_BYTES + DAB_PACKET_FIXED_BYTES + CONTACT_META_BYTES + RIBBON_FIXED_BYTES
            + self.reach_h_bytes() + self.bake_prep_bytes() + REACH_SLOTS_BYTES + SAMPLES as u64 * coarse::STATE_FLAGS_BYTES
    }
    pub(crate) fn shader_header(self) -> String {
        format!("const CELL_PX: u32 = {};\nconst SLOT: i32 = {};\nconst PITCH: i32 = {};\nconst SUB_PITCH: i32 = {};\nconst SCALE: f32 = {}.0;",
            self.cell_pixels(), self.slot_cells(), self.pitch(), self.subcell_pitch(), self.scale())
    }
}

pub(crate) fn pitch_for_adapter(info: &wgpu::AdapterInfo) -> CellPitch {
    if !matches!(info.device_type, wgpu::DeviceType::IntegratedGpu | wgpu::DeviceType::Other) { return CellPitch::Fine; }
    let name = info.name.to_ascii_lowercase();
    const LOW_TIER: &[&str] = &["mali-g52", "mali-g51", "mali-g31", "mali-t", "adreno (tm) 5", "adreno 5", "adreno (tm) 61", "adreno 61", "powervr rogue ge", "powervr ge"];
    if LOW_TIER.iter().any(|t| name.contains(t)) { CellPitch::Coarse } else { CellPitch::Fine }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CarryVariant { #[default] Standard, Compact }

pub(crate) fn carry_variant_for_adapter(info: &wgpu::AdapterInfo) -> CarryVariant {
    if info.backend != wgpu::Backend::Metal { return CarryVariant::Standard; }
    let name = info.name.to_ascii_lowercase();
    if name.contains("apple a10x") || name.contains("apple a10 ") || name.ends_with("apple a10") {
        CarryVariant::Compact
    } else {
        CarryVariant::Standard
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct StepLook {
    pub rewet_lift: f32,
    pub pin: f32,
}
#[cfg(test)]
impl Default for StepLook {
    fn default() -> Self {
        Self { rewet_lift: 1., pin: DEFAULT_PIN }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Dab {
    pub centre: [f32; 2],
    pub axis: [f32; 2],
    pub move_dir: [f32; 2],
    pub rb: f32,
    pub lp: f32,
    pub elong_s: f32,
    pub pressure: f32,
    pub speed: f32,
    pub travel: f32,
    pub turn_bias: f32,
    pub sweep: [f32; 2],
    pub release_exposure: f32,
    pub p_prev: f32,
    pub exchange_rate: f32,
    pub exposure: f32,
    pub chisel: [f32; 2],
    pub reach_cells: f32,
    pub contact_reach_cells: f32,
    pub native_contact: bool,
    pub absorbance: [f32; 3],
    pub pitch: CellPitch,
}
impl Dab {
    pub(crate) fn absorb(&mut self, next: Dab) {
        let release = self.release_exposure.abs() + next.release_exposure.abs();
        *self = Dab {
            sweep: [self.sweep[0] + next.sweep[0], self.sweep[1] + next.sweep[1]],
            exposure: self.exposure + next.exposure,
            release_exposure: release.copysign(next.release_exposure),
            reach_cells: self.reach_cells.max(next.reach_cells),
            contact_reach_cells: self.contact_reach_cells.max(next.contact_reach_cells),
            native_contact: self.native_contact || next.native_contact,
            ..next
        };
    }

    fn uses_cell_midpoint(&self) -> bool {
        self.rb >= 3.0 && self.sweep.iter().all(|d| d.abs() <= 0.25 * self.rb)
    }

    fn words(&self) -> [f32; 28] {
        [
            self.centre[0], self.centre[1], self.contact_reach_cells, self.reach_cells,
            self.axis[0], self.axis[1], self.move_dir[0], self.move_dir[1],
            self.rb, self.lp, self.elong_s, self.pressure,
            self.speed, self.travel, self.turn_bias, self.sweep[0],
            self.release_exposure, self.p_prev, self.exchange_rate, self.exposure,
            self.chisel[0], self.chisel[1], self.reach_cells + self.sweep[0].hypot(self.sweep[1]), 0.0,
            self.absorbance[0], self.absorbance[1], self.absorbance[2], self.sweep[1],
        ]
    }
    pub(crate) fn centre_px(&self) -> [f32; 2] {
        let px = self.pitch.cell_pixels() as f32;
        [(self.centre[0] + 0.5) * px, (self.centre[1] + 0.5) * px]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BrushRecordInit {
    pub wp: [f32; 4],
    pub tip_cap: [f32; 4],
    pub phys: [f32; 4],
    pub char_p: [f32; 4],
    pub dyn_p: [f32; 4],
    pub aux_p: [f32; 4],
    pub tr_c03: [f32; 4],
    pub tr_g03: [f32; 4],
    pub tr_p03: [f32; 4],
    pub tr_45_a: [f32; 4],
    pub tr_45_b: [f32; 4],
    pub stock: [f32; 4],
    pub tip_stock: [f32; 4],
}
impl BrushRecordInit {
    fn bytes(&self) -> [u8; BRUSH_RECORD_STRIDE as usize] {
        let rows = [
            self.wp, self.tip_cap, self.phys, self.char_p, self.dyn_p, self.aux_p,
            self.tr_c03, self.tr_g03, self.tr_p03, self.tr_45_a, self.tr_45_b,
            self.stock, self.tip_stock, [1.0, 1.0, 1.0, 0.0],
            self.wp, self.stock,
        ];
        let mut out = [0u8; BRUSH_RECORD_STRIDE as usize];
        for (chunk, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(rows.into_iter().flatten()) {
            chunk.copy_from_slice(&word.to_le_bytes());
        }
        out
    }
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

struct Params {
    evaporation: f32,
    relift: f32,
    pin: f32,
    finish: Finish,
}
impl Default for Params {
    fn default() -> Self {
        Self { evaporation: DEFAULT_EVAPORATION, relift: DEFAULT_RELIFT, pin: DEFAULT_PIN, finish: Finish::default() }
    }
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
    FillPaper, Links, TopoUpdate, ClearTopoDirty, FluxLbm, Settle, ReduceActivity, Grow,
    SampleStartWet, SelectDabGroups, DabFields, CompactDispChunk, DabRelMax, DabPatchRelMax, DabBellyDemand, DabBellyBudget, Inject,
    DabTipBudget, DabTip, DabSync, DabCommitBrush, SettleBrush,
    DabRidge, PublishContact, PublishRidge, ShearFwd, ShearMc, ShearSumTiles, ShearScales, ShearApply,
    BeadSamples, BeadSolve, BeadWeights, BeadBisect, BeadApply, BeadDebit,
    ReachH, ReachV, ClearReachDirty, BakePrep, BakePrepCoarse, BakeSubcells, BakeSample, BakeSamplePacked,
    BorderValues, HaloValues, BorderWords, HaloWords, BorderLinks, HaloLinks, BorderScalar, HaloScalar, ClearHold,
    RibbonGather, RibbonPrecomputeContact, RibbonCausalPlain, RibbonCausalWithShear, RibbonScatterFields, RibbonScatterAux,
}
const ENTRIES: [(&str, &[Binding], bool); Entry::RibbonScatterAux as usize + 1] = [
    ("fill_paper", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::PaperOut, Binding::PaperSource, Binding::PaperSampler], false),
    ("links", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::Paper, Binding::LinkOut, Binding::PaperSource, Binding::PaperSampler], true),
    ("topo_update", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::State, Binding::Words, Binding::Link, Binding::LinkOut, Binding::TileFlagsRo], false),
    ("clear_topo_dirty", &[Binding::Dispatch, Binding::TileFlags], false),
    ("flux_lbm", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::State, Binding::Pops, Binding::Link, Binding::PopsOut,
        Binding::TileFlagsRo, Binding::FluxAOut, Binding::FluxBOut, Binding::StepParity, Binding::Hold], false),
    ("settle", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::State, Binding::Deposit, Binding::Link, Binding::StateOut, Binding::DepositOut,
        Binding::TileFlagsRo, Binding::FluxA, Binding::FluxB, Binding::ActR32Out, Binding::StepParity], false),
    ("reduce_activity", &[Binding::Slots, Binding::Dispatch, Binding::Activity, Binding::TileFlags, Binding::ActR32, Binding::StepParity], false),
    ("grow", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::State, Binding::Words, Binding::Link, Binding::Paper, Binding::WordsOut,
        Binding::Activity, Binding::GatherSampler, Binding::TileFlags], true),
    ("sample_start_wet", &[Binding::State, Binding::Link, Binding::BrushRecordsRw, Binding::DabMeta], false),
    ("select_dab_groups", &[Binding::Slots, Binding::Dispatch, Binding::BrushRecords, Binding::SelectMeta,
        Binding::ContactGroups, Binding::TileFlagsRo, Binding::DispStateRw], false),
    ("dab_fields", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::State, Binding::Deposit, Binding::Link,
        Binding::FluxAOut, Binding::ActR32Out, Binding::BrushRecords, Binding::SelectMeta,
        Binding::DispStateRw], true),
    ("compact_disp_chunk", &[Binding::Dispatch, Binding::DabMeta, Binding::DispStateRw], false),
    ("dab_rel_max", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::State, Binding::Link,
        Binding::PopsOut, Binding::WordsOut, Binding::Dabs, Binding::BrushRecords, Binding::DabMeta, Binding::RelMaxRw], true),
    ("dab_patch_rel_max", &[Binding::DabsRw, Binding::RelMaxRw, Binding::DabMeta], false),
    ("dab_belly_demand", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::State, Binding::Pops, Binding::Link,
        Binding::Dabs, Binding::BrushRecords, Binding::BrushDelta, Binding::DabMeta], true),
    ("dab_belly_budget", &[Binding::BrushRecordsRw, Binding::BrushDelta, Binding::DabMeta], false),
    ("inject", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::State, Binding::Pops, Binding::Deposit,
        Binding::Words, Binding::Link, Binding::StateOut, Binding::DepositOut, Binding::Dabs, Binding::FluxBOut, Binding::DryCov, Binding::Hold,
        Binding::BrushRecords, Binding::BrushDelta, Binding::DabMeta], true),
    ("dab_tip_budget", &[Binding::BrushRecordsRw, Binding::BrushDelta, Binding::DabMeta], false),
    ("dab_tip", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::State, Binding::Pops, Binding::Deposit, Binding::Words, Binding::Link,
        Binding::StateOut, Binding::PopsOut, Binding::DepositOut, Binding::WordsOut, Binding::Dabs, Binding::FluxB, Binding::BrushRecords,
        Binding::BrushDelta, Binding::DabMeta], true),
    ("dab_sync", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::State, Binding::Pops, Binding::Deposit, Binding::Words, Binding::Link,
        Binding::PopsOut, Binding::WordsOut, Binding::TileFlags, Binding::FluxB, Binding::StepParity, Binding::DryCovOut, Binding::HoldOut,
        Binding::DepSpareIn], true),
    ("dab_commit_brush", &[Binding::BrushRecordsRw, Binding::BrushDelta, Binding::DabMeta], false),
    ("settle_brush", &[Binding::BrushRecordsRw, Binding::DabMeta], false),
    ("dab_ridge", &[Binding::Slots, Binding::Dispatch, Binding::State, Binding::Pops, Binding::Deposit, Binding::Link, Binding::ActR32,
        Binding::FluxBOut, Binding::PopsOut, Binding::DepositOut, Binding::TileFlags, Binding::Dabs, Binding::DabMeta, Binding::DispMaskRo], false),
    ("publish_contact", &[Binding::Slots, Binding::Dispatch, Binding::FluxB, Binding::Pops, Binding::Deposit,
        Binding::StateOut, Binding::PopsOut, Binding::DepositOut], false),
    ("publish_ridge", &[Binding::Slots, Binding::Dispatch, Binding::FluxB, Binding::Pops, Binding::Deposit,
        Binding::StateOut, Binding::PopsOut, Binding::DepositOut], false),
    ("shear_fwd", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::State, Binding::Link, Binding::StateOut, Binding::FluxA, Binding::DispMaskRo], false),
    ("shear_mc", &[Binding::Slots, Binding::Dispatch, Binding::Params, Binding::State, Binding::Pops, Binding::Link, Binding::FluxA, Binding::FluxBOut, Binding::DispMaskRo], false),
    ("shear_sum_tiles", &[Binding::Dispatch, Binding::State, Binding::StateOut, Binding::FluxB, Binding::DabMeta, Binding::ShearSumsRw, Binding::DispMaskRo], false),
    ("shear_scales", &[Binding::DabMeta, Binding::ShearSumsRw], false),
    ("shear_apply", &[Binding::Slots, Binding::Dispatch, Binding::State, Binding::StateOut, Binding::FluxB, Binding::ShearSumsRo], false),
    ("bead_samples", &[Binding::State, Binding::Link, Binding::FluxAOut, Binding::FluxBOut, Binding::BrushRecords, Binding::BeadParams], false),
    ("bead_solve", &[Binding::FluxB, Binding::BrushRecords, Binding::BeadParams, Binding::BeadResultRw], false),
    ("bead_weights", &[Binding::FluxA, Binding::FluxBOut, Binding::BeadParams, Binding::BeadResultRo], false),
    ("bead_bisect", &[Binding::FluxB, Binding::BeadParams, Binding::BeadResultRw], false),
    ("bead_apply", &[Binding::Slots, Binding::Dispatch, Binding::State, Binding::Pops, Binding::Deposit, Binding::Link, Binding::FluxBOut, Binding::PopsOut,
        Binding::DepositOut, Binding::TileFlags, Binding::StepParity, Binding::BrushRecords, Binding::BrushDelta, Binding::BeadParams,
        Binding::BeadResultRo], false),
    ("bead_debit", &[Binding::BrushRecordsRw, Binding::BrushDelta, Binding::DabMeta], false),
    ("reach_h", &[Binding::Slots, Binding::Params, Binding::State, Binding::Deposit, Binding::Link, Binding::ReachHOut, Binding::BakeBatch,
        Binding::TileFlagsRo], false),
    ("reach_v", &[Binding::Params, Binding::ReachH, Binding::ReachOut, Binding::BakeBatch, Binding::TileFlagsRo], false),
    ("clear_reach_dirty", &[Binding::BakeBatch, Binding::TileFlags], false),
    ("bake_prep", &[Binding::Params, Binding::State, Binding::Deposit, Binding::Link, Binding::Reach, Binding::DryCov,
        Binding::PaperSource, Binding::PaperSampler, Binding::BakeBatch, Binding::PrepAOut, Binding::PrepBOut], false),
    ("bake_prep_coarse", &[Binding::Params, Binding::State, Binding::Deposit, Binding::Link, Binding::Reach, Binding::DryCov,
        Binding::PaperSource, Binding::PaperSampler, Binding::BakeBatch, Binding::PrepAOut, Binding::PrepBOut, Binding::PrepROut], false),
    ("bake_subcells", &[Binding::Params, Binding::Words, Binding::DryCov, Binding::BakeBatch, Binding::PrepSubOut], false),
    ("bake_sample", &[Binding::Params, Binding::Words, Binding::Paper, Binding::Reach, Binding::PrepA, Binding::PrepB, Binding::LinearClamp,
        Binding::BatchIndex, Binding::DryCov, Binding::BakeBatch, Binding::PaperSource, Binding::PaperSampler], false),
    ("bake_sample_packed", &[Binding::Params, Binding::PrepA, Binding::PrepB, Binding::PrepR, Binding::PrepSub, Binding::LinearClamp,
        Binding::BatchIndex, Binding::BakeBatch, Binding::PaperSource, Binding::PaperSampler], false),
    ("border_values", &[Binding::Slots, Binding::Dispatch, Binding::State, Binding::StateOut], false),
    ("halo_values", &[Binding::Dispatch, Binding::State, Binding::StateOut], false),
    ("border_words", &[Binding::Slots, Binding::Dispatch, Binding::Words, Binding::WordsOut], false),
    ("halo_words", &[Binding::Dispatch, Binding::Words, Binding::WordsOut], false),
    ("border_links", &[Binding::Slots, Binding::Dispatch, Binding::Link, Binding::LinkOut], false),
    ("halo_links", &[Binding::Dispatch, Binding::Link, Binding::LinkOut], false),
    ("border_scalar", &[Binding::Slots, Binding::Dispatch, Binding::Hold, Binding::HoldOut], false),
    ("halo_scalar", &[Binding::Dispatch, Binding::Hold, Binding::HoldOut], false),
    ("clear_hold", &[Binding::Dispatch, Binding::HoldOut], false),
    ("ribbon_gather", &[Binding::Params, Binding::State, Binding::Pops, Binding::Deposit, Binding::Words, Binding::Link,
        Binding::TileFlagsRo, Binding::DryCov, Binding::Hold, Binding::BrushRecords, Binding::RibbonCellsRw, Binding::RibbonMeta], true),
    ("ribbon_precompute_contact", &[Binding::Params, Binding::BrushRecords, Binding::RibbonCellsRo, Binding::RibbonGeomRw, Binding::RibbonMeta], true),
    ("ribbon_causal_plain", &[Binding::BrushRecordsRw, Binding::RibbonCellsRw, Binding::RibbonGeomRo, Binding::RibbonTmpRw, Binding::RibbonMeta], false),
    ("ribbon_causal_with_shear", &[Binding::Params, Binding::BrushRecordsRw, Binding::RibbonCellsRw, Binding::RibbonGeomRo, Binding::RibbonTmpRw, Binding::RibbonMeta], false),
    ("ribbon_scatter_fields", &[Binding::Slots, Binding::StateOut, Binding::PopsOut, Binding::DepositOut, Binding::WordsOut, Binding::RibbonCellsRo, Binding::RibbonMeta], false),
    ("ribbon_scatter_aux", &[Binding::Slots, Binding::TileFlags, Binding::StepParity, Binding::DryCovOut, Binding::HoldOut, Binding::RibbonCellsRo, Binding::RibbonMeta], false),
];
const PAGE: [Binding; 3] = [Binding::Base, Binding::PaintOut, Binding::Baked];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Binding {
    Slots, Dispatch, Params, State, Pops, Deposit, Words, Link, Paper, StateOut, PopsOut, DepositOut, WordsOut, LinkOut, PaperOut,
    Activity, Dabs, Base, PaintOut, PaperSource, PaperSampler, GatherSampler, Baked, ReachH, Reach, ReachHOut, ReachOut, BakeBatch,
    TileFlags, TileFlagsRo, FluxA, FluxB, FluxAOut, FluxBOut, ActR32, ActR32Out, PrepA, PrepB, PrepAOut, PrepBOut,
    LinearClamp, StepParity, BatchIndex,
    DryCov, Hold, DryCovOut, HoldOut, BrushRecords, BrushRecordsRw, BrushDelta, DabMeta, BeadParams, BeadResultRo, BeadResultRw,
    ShearSumsRo, ShearSumsRw, DepSpareIn, DabsRw, RelMaxRw, ContactGroups, PrepR, PrepSub, PrepROut, PrepSubOut,
    DispStateRw, DispMaskRo, SelectMeta,
    RibbonCellsRw, RibbonCellsRo, RibbonGeomRw, RibbonGeomRo, RibbonTmpRw, RibbonMeta,
}
impl Binding {
    fn entry(self) -> wgpu::BindGroupLayoutEntry {
        use crate::bindings::{buffer, sampler, storage_texture, texture, texture_of};
        let stage = wgpu::ShaderStages::COMPUTE;
        let n = self as u32;
        let write = |format| storage_texture(n, stage, format, wgpu::StorageTextureAccess::WriteOnly);
        match self {
            Binding::Slots | Binding::Dabs | Binding::TileFlagsRo | Binding::BeadResultRo | Binding::ShearSumsRo | Binding::DispMaskRo
            | Binding::RibbonCellsRo | Binding::RibbonGeomRo => {
                buffer(n, stage, wgpu::BufferBindingType::Storage { read_only: true }, false, None)
            }
            Binding::Dispatch | Binding::Params | Binding::Baked | Binding::StepParity | Binding::BrushRecords | Binding::BeadParams => {
                buffer(n, stage, wgpu::BufferBindingType::Uniform, false, None)
            }
            Binding::DabMeta => buffer(n, stage, wgpu::BufferBindingType::Uniform, true, wgpu::BufferSize::new(16)),
            Binding::SelectMeta => buffer(n, stage, wgpu::BufferBindingType::Uniform, true, wgpu::BufferSize::new(128)),
            Binding::RibbonMeta => buffer(n, stage, wgpu::BufferBindingType::Uniform, true, wgpu::BufferSize::new(RIBBON_META_SIZE)),
            Binding::BakeBatch => buffer(n, stage, wgpu::BufferBindingType::Uniform, true, wgpu::BufferSize::new(BAKE_META_SIZE)),
            Binding::BatchIndex => buffer(n, stage, wgpu::BufferBindingType::Uniform, true, wgpu::BufferSize::new(16)),
            Binding::Activity | Binding::TileFlags | Binding::BrushRecordsRw | Binding::BrushDelta | Binding::BeadResultRw | Binding::ShearSumsRw
            | Binding::DabsRw | Binding::RelMaxRw | Binding::ContactGroups | Binding::DispStateRw
            | Binding::RibbonCellsRw | Binding::RibbonGeomRw | Binding::RibbonTmpRw => {
                buffer(n, stage, wgpu::BufferBindingType::Storage { read_only: false }, false, None)
            }
            Binding::State | Binding::Pops | Binding::Deposit | Binding::Paper | Binding::Base | Binding::Reach | Binding::Hold | Binding::DepSpareIn => {
                texture(n, stage, false)
            }
            Binding::Words | Binding::Link | Binding::DryCov | Binding::ReachH | Binding::FluxA | Binding::FluxB | Binding::ActR32 => {
                texture_of(n, stage, wgpu::TextureSampleType::Uint, wgpu::TextureViewDimension::D2)
            }
            Binding::PaperSource | Binding::PrepA | Binding::PrepB | Binding::PrepR | Binding::PrepSub => texture(n, stage, true),
            Binding::PaperSampler | Binding::LinearClamp => sampler(n, stage, wgpu::SamplerBindingType::Filtering),
            Binding::GatherSampler => sampler(n, stage, wgpu::SamplerBindingType::NonFiltering),
            Binding::StateOut | Binding::PopsOut | Binding::DepositOut | Binding::PaintOut => write(wgpu::TextureFormat::Rgba32Float),
            Binding::WordsOut | Binding::ActR32Out => write(wgpu::TextureFormat::R32Uint),
            Binding::LinkOut | Binding::DryCovOut | Binding::ReachHOut => write(wgpu::TextureFormat::Rg32Uint),
            Binding::FluxAOut | Binding::FluxBOut => write(wgpu::TextureFormat::Rgba32Uint),
            Binding::PrepAOut | Binding::PrepBOut | Binding::PrepROut => write(wgpu::TextureFormat::Rgba16Float),
            Binding::ReachOut | Binding::HoldOut => write(wgpu::TextureFormat::R32Float),
            Binding::PaperOut | Binding::PrepSubOut => write(wgpu::TextureFormat::Rgba8Unorm),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KernelRef {
    Sim(Entry),
    Coarse(coarse::CoarseEntry),
}

const REQUIRED_ORDER: &[KernelRef] = {
    use coarse::CoarseEntry as C;
    use Entry as S;
    &[
        KernelRef::Coarse(C::CarryMcHw),
        KernelRef::Sim(S::Inject),
        KernelRef::Coarse(C::CarryFwdHw),
        KernelRef::Sim(S::Settle),
        KernelRef::Sim(S::ShearMc),
        KernelRef::Coarse(C::CarryDisp),
        KernelRef::Sim(S::Links),
        KernelRef::Sim(S::DabTip),
        KernelRef::Sim(S::DabRelMax),
        KernelRef::Sim(S::DabRidge),
        KernelRef::Sim(S::ShearFwd),
        KernelRef::Sim(S::DabFields),
        KernelRef::Sim(S::DabBellyDemand),
        KernelRef::Sim(S::FluxLbm),
        KernelRef::Sim(S::ReachH),
        KernelRef::Sim(S::DabSync),
        KernelRef::Sim(S::SelectDabGroups),
        KernelRef::Sim(S::Grow),
        KernelRef::Sim(S::ReduceActivity),
        KernelRef::Coarse(C::CarrySumTiles),
        KernelRef::Sim(S::BeadApply),
        KernelRef::Sim(S::TopoUpdate),
        KernelRef::Coarse(C::BlurForce),
        KernelRef::Sim(S::ShearSumTiles),
        KernelRef::Coarse(C::Jacobi),
        KernelRef::Sim(S::BakeSample),
        KernelRef::Coarse(C::CarryApplyFull),
        KernelRef::Coarse(C::CarryReduceAct),
        KernelRef::Sim(S::DabBellyBudget),
        KernelRef::Sim(S::DabCommitBrush),
        KernelRef::Sim(S::BakePrepCoarse),
        KernelRef::Coarse(C::CarryFwdFast),
        KernelRef::Sim(S::DabTipBudget),
        KernelRef::Sim(S::BakeSamplePacked),
        KernelRef::Sim(S::BakePrep),
        KernelRef::Coarse(C::CarryMfB1),
        KernelRef::Sim(S::SettleBrush),
        KernelRef::Sim(S::BakeSubcells),
        KernelRef::Coarse(C::CarryMcFast),
        KernelRef::Sim(S::BeadSamples),
        KernelRef::Sim(S::BeadDebit),
        KernelRef::Sim(S::BeadSolve),
        KernelRef::Sim(S::ShearScales),
        KernelRef::Sim(S::CompactDispChunk),
        KernelRef::Sim(S::ReachV),
        KernelRef::Coarse(C::Restrict),
        KernelRef::Sim(S::BeadBisect),
        KernelRef::Sim(S::BeadWeights),
        KernelRef::Sim(S::PublishContact),
        KernelRef::Coarse(C::Project),
        KernelRef::Sim(S::ShearApply),
        KernelRef::Coarse(C::ApplyForces),
        KernelRef::Sim(S::PublishRidge),
        KernelRef::Coarse(C::CarryScales),
        KernelRef::Sim(S::FillPaper),
        KernelRef::Coarse(C::Confine),
        KernelRef::Coarse(C::AdvectFriction),
        KernelRef::Sim(S::BorderValues),
        KernelRef::Sim(S::BorderWords),
        KernelRef::Coarse(C::Div),
        KernelRef::Coarse(C::CarryPrep),
        KernelRef::Coarse(C::Visc),
        KernelRef::Coarse(C::TeaGrad),
        KernelRef::Sim(S::BorderLinks),
        KernelRef::Sim(S::BorderScalar),
        KernelRef::Coarse(C::Vort),
        KernelRef::Sim(S::HaloValues),
        KernelRef::Sim(S::HaloLinks),
        KernelRef::Sim(S::SampleStartWet),
        KernelRef::Sim(S::HaloWords),
        KernelRef::Sim(S::ClearHold),
        KernelRef::Sim(S::DabPatchRelMax),
        KernelRef::Sim(S::ClearTopoDirty),
        KernelRef::Sim(S::ClearReachDirty),
        KernelRef::Sim(S::HaloScalar),
        KernelRef::Coarse(C::ZeroStats),
    ]
};

const RIBBON_ENTRIES: [Entry; 6] = [
    Entry::RibbonCausalWithShear,
    Entry::RibbonCausalPlain,
    Entry::RibbonPrecomputeContact,
    Entry::RibbonGather,
    Entry::RibbonScatterAux,
    Entry::RibbonScatterFields,
];

const COARSE_ONLY_ENTRIES: [Entry; 3] = [
    Entry::BakePrepCoarse,
    Entry::BakeSubcells,
    Entry::BakeSamplePacked,
];

pub(crate) struct Pipelines {
    pitch: CellPitch,
    layouts: Vec<crate::bindings::Layout>,
    pipelines: Vec<Deferred<wgpu::ComputePipeline>>,
    coarse: coarse::CoarsePipelines,
    required_kernels: Vec<Deferred<wgpu::ComputePipeline>>,
    deferred_kernels: Vec<Deferred<wgpu::ComputePipeline>>,
    #[cfg(test)]
    all_kernels: Vec<Deferred<wgpu::ComputePipeline>>,
    sampler: wgpu::Sampler,
    linear_clamp: wgpu::Sampler,
    gather: wgpu::Sampler,
    selection: crate::bindings::Layout,
    page: crate::bindings::Layout,
    unselected: wgpu::Buffer,
    parity: [wgpu::Buffer; 2],
    batch_indices: wgpu::Buffer,
}
impl Pipelines {
    pub(crate) fn for_pitch(device: &PipelineDevice, queue: &wgpu::Queue, pitch: CellPitch) -> Self {
        Self::with_sources(device, queue, include_str!("sim.wgsl"), include_str!("coarse.wgsl"), pitch, device.watercolor_carry())
    }
    #[cfg(test)]
    fn with_sim(device: &PipelineDevice, queue: &wgpu::Queue, sim: &str, pitch: CellPitch) -> Self {
        Self::with_sources(device, queue, sim, include_str!("coarse.wgsl"), pitch, device.watercolor_carry())
    }
    #[cfg(test)]
    fn with_carry(device: &PipelineDevice, queue: &wgpu::Queue, pitch: CellPitch, carry: CarryVariant) -> Self {
        Self::with_sources(device, queue, include_str!("sim.wgsl"), include_str!("coarse.wgsl"), pitch, carry)
    }
    #[cfg(test)]
    fn with_coarse(device: &PipelineDevice, queue: &wgpu::Queue, coarse: &str, pitch: CellPitch) -> Self {
        Self::with_sources(device, queue, include_str!("sim.wgsl"), coarse, pitch, CarryVariant::Standard)
    }
    fn with_sources(device: &PipelineDevice, queue: &wgpu::Queue, sim: &str, coarse_src: &str, pitch: CellPitch, carry: CarryVariant) -> Self {
        let header = pitch.shader_header();
        let source = crate::compose_wgsl(&[&header, include_str!("../paper_sample.wgsl"), include_str!("../selection_clip.wgsl"),
            include_str!("../native_tiles/color_mode.wgsl"), sim, include_str!("ribbon.wgsl")]);
        let module = Deferred::wgsl(device, "Watercolor simulation", source);
        let selection_entry = crate::bindings::buffer(1, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Storage { read_only: true }, false, None);
        let selection = crate::bindings::layout(device, "Watercolor selection", &[selection_entry]);
        let mut page_entries = PAGE.map(Binding::entry).to_vec();
        page_entries.push(selection_entry);
        let page = crate::bindings::layout(device, "Watercolor page", &page_entries);
        let (layouts, pipelines): (Vec<_>, Vec<_>) = ENTRIES.iter().enumerate().map(|(index, &(name, bindings, selected))| {
            let layout = crate::bindings::layout(device, name, &bindings.iter().map(|b| b.entry()).collect::<Vec<_>>());
            let second = if selected { Some(&*selection) } else { (index == Entry::BakeSample as usize || index == Entry::BakeSamplePacked as usize).then_some(&*page) };
            let groups = [Some(&*layout), second];
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(name),
                bind_group_layouts: &groups[..1 + usize::from(second.is_some())], immediate_size: 0 });
            (layout, Deferred::specialized(device, name, &pipeline_layout, &module, name, Vec::new()))
        }).unzip();
        let coarse = coarse::CoarsePipelines::with_source(device, pitch, coarse_src, carry);
        let required_kernels: Vec<_> = REQUIRED_ORDER.iter().filter(|&&k| {
            pitch != CellPitch::Fine || !matches!(k, KernelRef::Sim(e) if COARSE_ONLY_ENTRIES.contains(&e))
        }).map(|&k| match k {
            KernelRef::Sim(entry) => pipelines[entry as usize].clone(),
            KernelRef::Coarse(entry) => coarse.pipeline(entry).clone(),
        }).collect();
        let deferred_kernels: Vec<_> = RIBBON_ENTRIES.iter()
            .map(|&entry| pipelines[entry as usize].clone())
            .collect();
        #[cfg(test)]
        let all_kernels = required_kernels.iter().chain(&deferred_kernels).cloned().collect();
        let unselected = device.create_buffer(&wgpu::BufferDescriptor { label: Some("Watercolor without selection"),
            size: 48, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false });
        let parity = [0u32, 1u32].map(|_| device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Watercolor parity"), size: 16, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
        }));
        queue.write_buffer(&parity[1], 0, &1u32.to_le_bytes());
        let mut batch_bytes = vec![0u8; BAKE_BATCH * REACH_STRIDE as usize];
        for i in 0..BAKE_BATCH {
            batch_bytes[i * REACH_STRIDE as usize..i * REACH_STRIDE as usize + 4].copy_from_slice(&(i as u32).to_le_bytes());
        }
        let batch_indices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Watercolor bake batch indices"), size: batch_bytes.len() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
        });
        queue.write_buffer(&batch_indices, 0, &batch_bytes);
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
        Self {
            pitch, layouts, pipelines, coarse, required_kernels, deferred_kernels,
            #[cfg(test)] all_kernels,
            sampler, linear_clamp, gather, selection, page, unselected, parity, batch_indices,
        }
    }
    pub(crate) fn pitch(&self) -> CellPitch { self.pitch }
    pub(crate) fn required_kernels(&self) -> &[Deferred<wgpu::ComputePipeline>] { &self.required_kernels }
    pub(crate) fn deferred_kernels(&self) -> &[Deferred<wgpu::ComputePipeline>] { &self.deferred_kernels }
    pub(crate) fn ribbon_ready(&self) -> bool {
        RIBBON_ENTRIES.iter().all(|&entry| self.pipelines[entry as usize].ready())
    }
    #[cfg(test)]
    pub(crate) fn kernels(&self) -> &[Deferred<wgpu::ComputePipeline>] { &self.all_kernels }
}

pub(crate) fn pipelines_for<'a>(device: &'a PipelineDevice, queue: &wgpu::Queue, pitch: CellPitch) -> &'a Arc<Pipelines> {
    device.watercolor_pipelines[pitch.index()].get_or_init(|| Arc::new(Pipelines::for_pitch(device, queue, pitch)))
}

pub(crate) fn pipelines(r: &crate::WgpuRasterizer) -> &Arc<Pipelines> {
    pipelines_for(&r.device, &r.queue, r.wet.pitch())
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
    dry_cov: Plane,
    hold: Plane,
    link_base: Plane,
    link: Plane,
    flux_a: Plane,
    flux_b: Plane,
    carry_f16: [Plane; 3],
    act_r32: Plane,
    paper: Plane,
    reach: Plane,
    borders: [Plane; 4],
}
pub(crate) fn carry_f16_layout(capacity: u32, pitch: CellPitch) -> (u32, u32, u32) {
    let p = pitch.pitch();
    let cols = if capacity <= 45 { 15 } else if capacity <= 540 { 30 } else { 60 };
    let w = (cols * p).next_power_of_two();
    let h = (capacity.div_ceil(cols) * p).next_power_of_two();
    (cols, w, h)
}

pub(crate) fn carry_slot_origin(index: u32, capacity: u32, pitch: CellPitch) -> [u32; 2] {
    let p = pitch.pitch();
    let (cols, _, _) = carry_f16_layout(capacity, pitch);
    [index % cols * p + 1, index / cols * p + 1]
}

impl Atlas {
    fn new(device: &PipelineDevice, rows: u32, pitch: CellPitch) -> Self {
        let p = pitch.pitch();
        let s = pitch.slot_cells();
        let cells = [ATLAS_SLOTS * p, rows * p];
        let (_, cw, ch) = carry_f16_layout(rows * ATLAS_SLOTS, pitch);
        let carry_cells = [cw, ch];
        let unpadded = [ATLAS_SLOTS * s, rows * s];
        let borders = [pitch.ring(), rows * ATLAS_SLOTS];
        Self {
            rows,
            fields: [Fields::new(device, cells), Fields::new(device, cells)],
            dry_cov: Plane::new(device, "Watercolor contact coverage", cells, wgpu::TextureFormat::Rg32Uint),
            hold: Plane::new(device, "Watercolor hold", cells, wgpu::TextureFormat::R32Float),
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
            paper: Plane::new(device, "Watercolor paper", [pitch.paper_width(), rows * s], wgpu::TextureFormat::Rgba8Unorm),
            reach: Plane::new(device, "Watercolor reach", cells, wgpu::TextureFormat::R32Float),
            borders: [
                Plane::new(device, "Watercolor border values", borders, wgpu::TextureFormat::Rgba32Float),
                Plane::new(device, "Watercolor border words", borders, wgpu::TextureFormat::R32Uint),
                Plane::new(device, "Watercolor border links", borders, wgpu::TextureFormat::Rg32Uint),
                Plane::new(device, "Watercolor border scalar", borders, wgpu::TextureFormat::R32Float),
            ],
        }
    }
    fn capacity(&self) -> u32 { self.rows * ATLAS_SLOTS }
    fn persistent_planes(&self) -> impl Iterator<Item = &Plane> {
        self.fields.iter().flat_map(Fields::planes)
            .chain([&self.dry_cov, &self.hold, &self.link_base, &self.link, &self.flux_a, &self.flux_b, &self.act_r32, &self.paper, &self.reach])
            .chain(&self.borders)
    }
    fn planes(&self) -> impl Iterator<Item = &Plane> {
        self.persistent_planes().chain(&self.carry_f16)
    }
}

pub(crate) fn slot_origin(index: u32, pitch: CellPitch) -> [u32; 2] {
    let p = pitch.pitch();
    [index % ATLAS_SLOTS * p + 1, index / ATLAS_SLOTS * p + 1]
}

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
    hold_dirty: bool,
    brush_dirty_mask: u8,
    sampled: usize,
    dryness: Dryness,
    step_params_dirty: bool,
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
    fn proved(&self, pitch: CellPitch) -> bool { self.taken.is_some_and(|taken| self.relaid < taken && self.steps - taken < u64::from(pitch.slot_cells())) }
    fn still(&self, slot: u32) -> bool { slot == MISSING || self.still[slot as usize] }
}

#[derive(Clone)]
struct DispatchList { buffers: Vec<wgpu::Buffer>, counts: Vec<u32> }

impl DispatchList {
    fn chunks_for(capacity: usize, width: usize) -> usize { capacity.div_ceil(width).max(1) }
    fn bytes_for(capacity: usize, width: usize) -> u64 { Self::chunks_for(capacity, width) as u64 * DISPATCH_BYTES as u64 }
    fn new(device: &PipelineDevice, label: &str, capacity: usize, width: usize) -> Self {
        let mut list = Self { buffers: Vec::new(), counts: Vec::new() };
        list.reserve(device, label, capacity, width);
        list
    }
    fn reserve(&mut self, device: &PipelineDevice, label: &str, capacity: usize, width: usize) {
        let need = Self::chunks_for(capacity, width);
        while self.buffers.len() < need {
            self.buffers.push(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label), size: DISPATCH_BYTES as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
            }));
        }
    }
    fn bytes(&self) -> u64 { self.buffers.iter().map(wgpu::Buffer::size).sum() }
    fn write(&mut self, commands: &mut wgpu::CommandEncoder, uploads: &mut Uploads, slots: &[u32]) -> Result<(), GpuRasterError> {
        self.write_chunks(commands, uploads, slots, DISPATCH_SLOTS)
    }
    fn write_chunks(&mut self, commands: &mut wgpu::CommandEncoder, uploads: &mut Uploads, slots: &[u32], width: usize) -> Result<(), GpuRasterError> {
        self.counts.clear();
        assert!(slots.len() <= self.buffers.len() * width);
        for (chunk, buffer) in slots.chunks(width).zip(&self.buffers) {
            uploads.write_mapped(commands, buffer, 0, 4 * chunk.len() as u64, |mapped| crate::vector::fill_words(mapped, 0, chunk.iter().copied()))?;
            self.counts.push(chunk.len() as u32);
        }
        Ok(())
    }
    fn chunks(&self) -> impl Iterator<Item = (&wgpu::Buffer, u32)> + '_ {
        self.buffers.iter().zip(self.counts.iter().copied())
    }
}

struct RibbonSpanSpec {
    body: Option<[i32; 4]>,
    rw: Option<[i32; 4]>,
    support_tiles: Vec<[u32; 2]>,
    ridge: bool,
    shear: bool,
    eligible: bool,
}

#[derive(Clone)]
struct Growing { list: DispatchList, receipt: Option<Submission>, slots: Vec<u32>, count: usize }

impl Growing {
    fn new(device: &PipelineDevice, capacity: u32) -> Self {
        Self { list: DispatchList::new(device, "Watercolor growth", capacity as usize, DISPATCH_SLOTS), receipt: None, slots: vec![0; capacity as usize], count: 0 }
    }
    fn resize(&mut self, device: &PipelineDevice, capacity: u32) {
        self.list.reserve(device, "Watercolor growth", capacity as usize, DISPATCH_SLOTS);
        self.slots.resize(capacity as usize, 0);
    }
    #[cfg(test)]
    fn listed(&self) -> &[u32] { &self.slots[..self.count] }
}

struct OrderedSlice<'a> {
    slot: u32,
    dabs: &'a [Dab],
    dab_flags: &'a [(bool, bool)],
    margin_cells: f32,
    any_shear: bool,
    touched: Option<Vec<u32>>,
}

#[derive(Clone, Copy, Debug)]
struct IndirectChunkBounds {
    contact: u32,
    suction: u32,
    ridge: u32,
}

#[derive(Clone, Debug)]
struct IndirectBounds {
    chunks: Vec<IndirectChunkBounds>,
    total_contact: u32,
    total_ridge: u32,
}

struct DabContact<'a> {
    run_ridge: bool,
    run_shear: bool,
    meta_offset: u32,
    mid_offset: Option<u32>,
    last_offset: Option<u32>,
    bounds: Option<&'a IndirectBounds>,
}

struct BakeRequest<'a> {
    tile: [u32; 2],
    base: Option<&'a wgpu::TextureView>,
    out: &'a wgpu::TextureView,
    finish: Finish,
    bounds: crate::PixelRect,
    packed: bool,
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
    bead_result: wgpu::Buffer,
    reach_h: Plane,
    prep: [Plane; 2],
    prep_coarse: Option<[Plane; 2]>,
    prep_slots: [u32; BAKE_BATCH],
    prep_bounds: [crate::PixelRect; BAKE_BATCH],
    prep_packed: bool,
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
    hold_dirty: bool,
    brush_dirty_mask: u8,
    selection: wgpu::BindGroup,
    selection_buf: wgpu::Buffer,
    selected: bool,
    coarse: coarse::CoarseState,
    resident: DispatchList,
    around: Vec<[u32; 8]>,
    growing: Growing,
    inject_list: DispatchList,
    contact_groups: Vec<wgpu::Buffer>,
    disp_state: wgpu::Buffer,
    dab_packet_buf: wgpu::Buffer,
    dab_packet_receipt: Option<Submission>,
    rel_max_buf: wgpu::Buffer,
    contact_meta: wgpu::Buffer,
    contact_meta_receipt: Option<Submission>,
    contact_meta_cursor: usize,
    contact_meta_wrapped: bool,
    ribbon_cells: wgpu::Buffer,
    ribbon_geom: wgpu::Buffer,
    ribbon_tmp: wgpu::Buffer,
    ribbon_meta: wgpu::Buffer,
    ribbon_meta_receipt: Option<Submission>,
    ribbon_meta_cursor: usize,
    ribbon_meta_wrapped: bool,
    brush_shear_k: [f32; BRUSH_SLOTS as usize],
    brush_ridge_k: [f32; BRUSH_SLOTS as usize],
    inject_receipt: Option<Submission>,
    dryness: Dryness,
    evaporation: f32,
    step_params_dirty: bool,
    step_params: wgpu::Buffer,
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
        let pitch = pipelines.pitch();
        let limit = device.limits().max_texture_dimension_2d;
        if limit < pitch.paper_width() { return Err(GpuRasterError::Invariant("the device cannot hold a watercolor atlas")); }
        let max_rows = limit / pitch.pitch();
        let rows = (tiles.len().div_ceil(ATLAS_SLOTS as usize).max(1).next_power_of_two() as u32).min(max_rows);
        let coarse_rows = coarse::CoarseState::cold_rows(extent, tiles);
        let atlas = Atlas::new(device, rows, pitch);
        let capacity = atlas.capacity();
        let mut dryness = Dryness::default();
        dryness.resize(capacity as usize);
        let prep_size = pitch.bake_prep_size();
        let side = pitch.slot_cells();
        let clear_row = (side * 16).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let zeros_size = u64::from(clear_row * side).max(u64::from(coarse::COARSE_TILE * coarse::COARSE_TILE * 16));
        Ok(Self {
            selection: Self::selection_group(device, &pipelines, &pipelines.unselected),
            selection_buf: pipelines.unselected.clone(),
            selected: false,
            coarse: coarse::CoarseState::new(device, extent, limit, capacity, coarse_rows, pitch),
            pipelines,
            paper,
            grain,
            extent,
            max_rows,
            slots: Self::slot_buffer(device, capacity),
            activity: Self::activity_buffer(device, capacity),
            brush_record: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Watercolor brush record"), size: BRUSH_RECORD_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false,
            }),
            brush_delta: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Watercolor brush delta"), size: BRUSH_DELTA_BYTES,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false,
            }),
            bead_result: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Watercolor bead result"), size: BEAD_RESULT_BYTES,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
            }),
            reach_h: Plane::new(device, "Watercolor reach horizontal", [pitch.pitch() * REACH_COLS, pitch.reach_rows() * (BAKE_BATCH as u32 / REACH_COLS)], wgpu::TextureFormat::Rg32Uint),
            prep: [
                Plane::new(device, "Watercolor bake prep A", prep_size, wgpu::TextureFormat::Rgba16Float),
                Plane::new(device, "Watercolor bake prep B", prep_size, wgpu::TextureFormat::Rgba16Float),
            ],
            prep_coarse: (pitch == CellPitch::Coarse).then(|| [
                Plane::new(device, "Watercolor bake prep reach", prep_size, wgpu::TextureFormat::Rgba16Float),
                Plane::new(device, "Watercolor bake prep subcells", pitch.bake_subcell_size(), wgpu::TextureFormat::Rgba8Unorm),
            ]),
            prep_slots: [MISSING; BAKE_BATCH],
            prep_bounds: [crate::PixelRect::EMPTY; BAKE_BATCH],
            prep_packed: false,
            reach_slots: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Watercolor bake batch"), size: REACH_SLOTS_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
            }),
            tile_flags: Self::tile_flags_buffer(device, capacity),
            reach_ones: crate::initialized_buffer(device, &wgpu::util::BufferInitDescriptor {
                label: Some("Watercolor flag ones"),
                contents: &[1u32; ATLAS_SLOTS as usize].into_iter().chain([u32::MAX; ATLAS_SLOTS as usize])
                    .flat_map(u32::to_le_bytes).collect::<Vec<_>>(),
                usage: wgpu::BufferUsages::COPY_SRC,
            })?,
            reach_receipt: None,
            reach_cursor: 0,
            reach_needs_water: true,
            reach_reset: false,
            slot_present: vec![0; capacity as usize],
            readbacks: Self::readback_ring(device, capacity),
            sampled: 0,
            zeros: device.create_buffer(&wgpu::BufferDescriptor { label: Some("Watercolor clear"), size: zeros_size,
                usage: wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false }),
            atlas,
            tiles: Default::default(),
            occupants: vec![None; capacity as usize],
            generations: vec![0; capacity as usize],
            parity: 0,
            word_parity: 0,
            topology_changed: false,
            fresh: Default::default(),
            hold_dirty: false,
            brush_dirty_mask: 0,
            resident: DispatchList::new(device, "Watercolor resident", capacity as usize, DISPATCH_SLOTS),
            around: Vec::new(),
            growing: Growing::new(device, capacity),
            inject_list: DispatchList::new(device, "Watercolor inject", capacity as usize, CONTACT_TILES),
            contact_groups: Self::new_contact_groups(device, 0, capacity),
            disp_state: Self::disp_state_buffer(device, capacity),
            dab_packet_buf: Self::dab_packet_buffer(device, capacity),
            dab_packet_receipt: None,
            rel_max_buf: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Watercolor dab rel max"), size: REL_MAX_BYTES,
                usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false,
            }),
            contact_meta: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Watercolor contact meta"), size: CONTACT_META_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
            }),
            contact_meta_receipt: None,
            contact_meta_cursor: 0,
            contact_meta_wrapped: false,
            ribbon_cells: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Watercolor ribbon cells"), size: RIBBON_CELLS_BYTES,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false,
            }),
            ribbon_geom: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Watercolor ribbon geom"), size: RIBBON_GEOM_BYTES,
                usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false,
            }),
            ribbon_tmp: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Watercolor ribbon tmp"), size: RIBBON_TMP_BYTES,
                usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false,
            }),
            ribbon_meta: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Watercolor ribbon meta"), size: RIBBON_META_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
            }),
            ribbon_meta_receipt: None,
            ribbon_meta_cursor: 0,
            ribbon_meta_wrapped: false,
            brush_shear_k: [0.0; BRUSH_SLOTS as usize],
            brush_ridge_k: [0.0; BRUSH_SLOTS as usize],
            inject_receipt: None,
            dryness,
            evaporation: DEFAULT_EVAPORATION,
            step_params_dirty: false,
            step_params: crate::initialized_buffer(device, &wgpu::util::BufferInitDescriptor { label: Some("Watercolor step parameters"),
                contents: &Params::default().bytes(extent, grain), usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST })?,
            finished: None,
            groups: BTreeMap::new(),
            pages: BTreeMap::new(),
            device: device.clone(),
        })
    }
    pub(crate) fn pitch(&self) -> CellPitch { self.pipelines.pitch() }
    fn selection_group(device: &PipelineDevice, pipelines: &Pipelines, buffer: &wgpu::Buffer) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("Watercolor selection"), layout: &pipelines.selection,
            entries: &[wgpu::BindGroupEntry { binding: 1, resource: buffer.as_entire_binding() }] })
    }
    pub(crate) fn select(&mut self, selection: Option<&wgpu::Buffer>) {
        let buffer = selection.unwrap_or(&self.pipelines.unselected);
        self.selection = Self::selection_group(&self.device, &self.pipelines, buffer);
        self.selection_buf = buffer.clone();
        self.selected = selection.is_some();
        self.pages.clear();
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
    #[cfg(test)]
    pub(crate) fn evaporation(&self) -> f32 { self.evaporation }
    #[cfg(test)]
    pub(crate) fn step_params_dirty(&self) -> bool { self.step_params_dirty }
    pub(crate) fn set_evaporation(&mut self, evaporation: f32) {
        let evaporation = if evaporation.is_finite() { evaporation.max(0.0) } else { DEFAULT_EVAPORATION };
        if self.evaporation.to_bits() != evaporation.to_bits() {
            self.evaporation = evaporation;
            self.step_params_dirty = true;
        }
    }
    pub(crate) fn phase(&self) -> Phase {
        Phase {
            parity: self.parity, word_parity: self.word_parity, topology_changed: self.topology_changed, reach_needs_water: self.reach_needs_water,
            reach_reset: self.reach_reset, fresh: self.fresh.clone(), hold_dirty: self.hold_dirty, brush_dirty_mask: self.brush_dirty_mask,
            sampled: self.sampled, dryness: self.dryness.clone(), step_params_dirty: self.step_params_dirty, coarse: self.coarse.phase(),
        }
    }
    pub(crate) fn set_phase(&mut self, phase: Phase) {
        let coarse_phase;
        Phase { parity: self.parity, word_parity: self.word_parity, topology_changed: self.topology_changed, reach_needs_water: self.reach_needs_water,
            reach_reset: self.reach_reset, fresh: self.fresh, hold_dirty: self.hold_dirty, brush_dirty_mask: self.brush_dirty_mask,
            sampled: self.sampled, dryness: self.dryness, step_params_dirty: self.step_params_dirty, coarse: coarse_phase } = phase;
        self.coarse.set_phase(coarse_phase);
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
        let proved = self.dryness.proved(self.pitch());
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
    fn row_bytes(pitch: CellPitch) -> u64 {
        let p = pitch.pitch();
        let s = pitch.slot_cells();
        u64::from(ATLAS_SLOTS * p * p) * 168
            + u64::from(ATLAS_SLOTS * s * s * 4)
            + u64::from(pitch.paper_width() * s * 4)
            + u64::from(ATLAS_SLOTS * pitch.ring()) * 32
            + ATLAS_SLOTS as u64 * (ACTIVITY_BYTES * (1 + SAMPLES as u64) + SLOT_BYTES as u64 + TILE_FLAGS_BYTES + DISP_MASK_BYTES + DAB_PACKET_TILE_BYTES)
            + coarse::FINE_WORK_ROW_BYTES
    }
    fn carry_f16_bytes(rows: u32, pitch: CellPitch) -> u64 {
        let (_, w, h) = carry_f16_layout(rows * ATLAS_SLOTS, pitch);
        u64::from(w) * u64::from(h) * 8 * 3
    }
    fn new_contact_groups(device: &PipelineDevice, allocated: usize, capacity: u32) -> Vec<wgpu::Buffer> {
        (allocated..(capacity as usize).div_ceil(CONTACT_TILES)).map(|_| device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Watercolor contact groups"), size: CONTACT_BYTES,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::INDIRECT
                | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
        })).collect()
    }
    fn dispatch_bytes(rows: u32) -> u64 {
        let capacity = (rows * ATLAS_SLOTS) as usize;
        DispatchList::bytes_for(capacity, DISPATCH_SLOTS) * 2 + DispatchList::bytes_for(capacity, CONTACT_TILES)
            + capacity.div_ceil(CONTACT_TILES) as u64 * CONTACT_BYTES
    }
    pub(crate) fn atlas_bytes(extent: [u32; 2], tiles: &[[u32; 2]], pitch: CellPitch) -> u64 {
        let rows = tiles.len().div_ceil(ATLAS_SLOTS as usize).max(1).next_power_of_two() as u32;
        u64::from(rows) * Self::row_bytes(pitch) + Self::carry_f16_bytes(rows, pitch) + Self::dispatch_bytes(rows)
            + pitch.fine_fixed_bytes() + coarse::CoarseState::cold_peak_bytes(extent, tiles)
    }
    pub(crate) fn bytes(&self) -> u64 {
        self.atlas.planes().map(|plane| crate::texture_bytes(&plane.texture)).sum::<u64>()
            + self.activity.size() + self.readbacks.iter().map(wgpu::Buffer::size).sum::<u64>()
            + self.slots.size() + self.tile_flags.size() + self.disp_state.size()
            + self.dab_packet_buf.size() + self.rel_max_buf.size() + self.contact_meta.size()
            + self.ribbon_cells.size() + self.ribbon_geom.size() + self.ribbon_tmp.size() + self.ribbon_meta.size()
            + self.resident.bytes() + self.growing.list.bytes() + self.inject_list.bytes() + self.contact_groups.len() as u64 * CONTACT_BYTES
            + self.brush_record.size() + self.brush_delta.size() + self.bead_result.size()
            + crate::texture_bytes(&self.reach_h.texture)
            + self.prep.iter().chain(self.prep_coarse.iter().flatten()).map(|plane| crate::texture_bytes(&plane.texture)).sum::<u64>()
            + self.reach_slots.size()
            + self.coarse.bytes()
    }
    pub(crate) fn growth_bytes(&self, new_tiles: &[[u32; 2]]) -> u64 {
        let pitch = self.pitch();
        let coarse_growth = self.coarse.growth_bytes(self.extent, new_tiles);
        let adding = new_tiles.iter().filter(|tile| !self.tiles.contains_key(*tile)).count();
        let free = self.occupants.iter().filter(|occupant| occupant.is_none()).count();
        if adding <= free { return coarse_growth; }
        let mut rows = self.atlas.rows;
        while ((rows * ATLAS_SLOTS) as usize) < self.tiles.len() + adding { rows *= 2; }
        let next = rows.min(self.max_rows);
        if next <= self.atlas.rows { return coarse_growth; }
        let dispatch = self.resident.bytes() + self.growing.list.bytes() + self.inject_list.bytes() + self.contact_groups.len() as u64 * CONTACT_BYTES;
        let row_bytes = (self.bytes() - Self::carry_f16_bytes(self.atlas.rows, pitch) - self.coarse.fixed_and_coarse_bytes() - pitch.fine_fixed_bytes() - dispatch) / u64::from(self.atlas.rows);
        row_bytes * u64::from(next) + Self::carry_f16_bytes(next, pitch) + Self::dispatch_bytes(next).saturating_sub(dispatch)
            + DAB_PACKET_FIXED_BYTES + coarse::STATE_FLAGS_BYTES + coarse_growth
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
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Watercolor tile flags"), size: u64::from(capacity) * TILE_FLAGS_BYTES, mapped_at_creation: false,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
        })
    }
    fn disp_state_buffer(device: &PipelineDevice, capacity: u32) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Watercolor displacement state"), size: DISP_LISTS_BYTES + u64::from(capacity) * DISP_MASK_BYTES, mapped_at_creation: false,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::INDIRECT
                | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
        })
    }
    fn dab_packet_buffer(device: &PipelineDevice, capacity: u32) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Watercolor dabs and contact groups"),
            size: DAB_PACKET_FIXED_BYTES + u64::from(capacity) * DAB_PACKET_TILE_BYTES,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }
    pub(super) fn mark_water_masks_high(&self, encoder: &mut CommandEncoder) {
        let row_bytes = u64::from(ATLAS_SLOTS) * 4;
        let plane_bytes = u64::from(self.atlas.capacity()) * 4;
        for plane in 4..TILE_FLAGS_PLANES {
            for row in 0..self.atlas.rows {
                encoder.copy_buffer_to_buffer(&self.reach_ones, row_bytes, &self.tile_flags, plane * plane_bytes + u64::from(row) * row_bytes, row_bytes);
            }
        }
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
            for plane in self.atlas.fields.iter().flat_map(Fields::planes).chain([&self.atlas.dry_cov, &self.atlas.hold, &self.atlas.link_base, &self.atlas.link]) {
                clear_slot(encoder, &self.zeros, &plane.texture, slot, self.pitch());
            }
            encoder.clear_buffer(&self.activity, u64::from(slot) * ACTIVITY_BYTES, Some(ACTIVITY_BYTES));
            let cap_bytes = u64::from(self.atlas.capacity()) * 4;
            for plane in 0..4u64 {
                encoder.copy_buffer_to_buffer(&self.reach_ones, 0, &self.tile_flags, plane * cap_bytes + u64::from(slot) * 4, 4);
            }
            for plane in 4..TILE_FLAGS_PLANES {
                encoder.copy_buffer_to_buffer(&self.zeros, 0, &self.tile_flags, plane * cap_bytes + u64::from(slot) * 4, 4);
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
        let atlas = Atlas::new(&self.device, rows, self.pitch());
        for (from, to) in self.atlas.persistent_planes().zip(atlas.persistent_planes()) {
            encoder.copy_texture_to_texture(from.texture.as_image_copy(), to.texture.as_image_copy(), from.texture.size());
        }
        let capacity = atlas.capacity();
        let activity = Self::activity_buffer(&self.device, capacity);
        encoder.copy_buffer_to_buffer(&self.activity, 0, &activity, 0, self.activity.size());
        let tile_flags = Self::tile_flags_buffer(&self.device, capacity);
        for plane in 0..TILE_FLAGS_PLANES {
            encoder.copy_buffer_to_buffer(&self.tile_flags, plane * u64::from(old_cap) * 4, &tile_flags, plane * u64::from(capacity) * 4, u64::from(old_cap) * 4);
        }
        self.atlas = atlas;
        self.activity = activity;
        self.tile_flags = tile_flags;
        self.disp_state = Self::disp_state_buffer(&self.device, capacity);
        self.dab_packet_buf = Self::dab_packet_buffer(&self.device, capacity);
        self.dab_packet_receipt = None;
        self.readbacks = Self::readback_ring(&self.device, capacity);
        self.slots = Self::slot_buffer(&self.device, capacity);
        self.occupants.resize(capacity as usize, None);
        self.generations.resize(capacity as usize, 0);
        self.slot_present.resize(capacity as usize, 0);
        self.prep_slots.fill(MISSING);
        self.prep_bounds.fill(crate::PixelRect::EMPTY);
        self.prep_packed = false;
        self.dryness.resize(capacity as usize);
        self.resident.reserve(&self.device, "Watercolor resident", capacity as usize, DISPATCH_SLOTS);
        self.growing.resize(&self.device, capacity);
        self.inject_list.reserve(&self.device, "Watercolor inject", capacity as usize, CONTACT_TILES);
        self.contact_groups.extend(Self::new_contact_groups(&self.device, self.contact_groups.len(), capacity));
        self.groups.clear();
        self.coarse.grow_fine_buffers(&self.device, encoder, capacity);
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
            let carry_origin = carry_slot_origin(slot, self.atlas.capacity(), self.pitch());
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
        let params = self.params(Params::default())?;
        let pitch = self.pitch();
        let side = pitch.slot_cells();
        if !fresh.is_empty() {
            self.growing.receipt = Some(encoder.submission());
            self.growing.list.write(encoder, uploads, &fresh)?;
            for (fresh_list, count) in self.growing.list.chunks() {
                self.dispatch(encoder, Entry::FillPaper, &[
                    self.slots.as_entire_binding(), fresh_list.as_entire_binding(), params.as_entire_binding(), self.atlas.paper.resource(),
                    wgpu::BindingResource::TextureView(&self.paper), wgpu::BindingResource::Sampler(&self.pipelines.sampler),
                ], [(side * CELL_PIXELS) / 16, side / 16, count]);
            }
        }
        let relinked: Vec<u32> = relinked.into_iter().collect();
        if !relinked.is_empty() {
            self.growing.receipt = Some(encoder.submission());
            self.growing.list.write(encoder, uploads, &relinked)?;
            for (relinked_list, count) in self.growing.list.chunks() {
                self.dispatch(encoder, Entry::Links, &[
                    self.slots.as_entire_binding(), relinked_list.as_entire_binding(), params.as_entire_binding(), self.atlas.paper.resource(),
                    self.atlas.link_base.resource(), wgpu::BindingResource::TextureView(&self.paper), wgpu::BindingResource::Sampler(&self.pipelines.sampler),
                ], [side / 16, side / 16, count]);
            }
        }
        let resident: Vec<u32> = self.tiles.values().copied().collect();
        self.resident.write(encoder, uploads, &resident)?;
        let current = &self.atlas.fields[self.parity];
        for haloed in [&current.state, &current.pops, &current.deposit, &self.atlas.fields[self.word_parity].words, &self.atlas.link_base, &self.atlas.dry_cov, &self.atlas.hold] {
            let (border, gather, fill) = match haloed.texture.format() {
                wgpu::TextureFormat::R32Uint => (&self.atlas.borders[1], Entry::BorderWords, Entry::HaloWords),
                wgpu::TextureFormat::Rg32Uint => (&self.atlas.borders[2], Entry::BorderLinks, Entry::HaloLinks),
                wgpu::TextureFormat::R32Float => (&self.atlas.borders[3], Entry::BorderScalar, Entry::HaloScalar),
                _ => (&self.atlas.borders[0], Entry::BorderValues, Entry::HaloValues),
            };
            for (resident_list, count) in self.resident.chunks() {
                let groups = [pitch.ring().div_ceil(64), 1, count];
                self.dispatch(encoder, gather, &[self.slots.as_entire_binding(), resident_list.as_entire_binding(), haloed.resource(), border.resource()], groups);
                self.dispatch(encoder, fill, &[resident_list.as_entire_binding(), border.resource(), haloed.resource()], groups);
            }
        }
        for (resident_list, count) in self.resident.chunks() {
            self.dispatch(encoder, Entry::TopoUpdate, &[
                self.slots.as_entire_binding(), resident_list.as_entire_binding(), params.as_entire_binding(),
                current.state.resource(), self.atlas.fields[self.word_parity].words.resource(),
                self.atlas.link_base.resource(), self.atlas.link.resource(), self.tile_flags.as_entire_binding(),
            ], [side / 8, side / 8, count]);
            self.dispatch(encoder, Entry::ClearTopoDirty, &[
                resident_list.as_entire_binding(), self.tile_flags.as_entire_binding(),
            ], [count, 1, 1]);
        }
        self.groups.retain(|&(entry, ..), _| matches!(entry, Entry::BakeSample | Entry::BakeSamplePacked | Entry::BakePrep | Entry::BakePrepCoarse | Entry::BakeSubcells | Entry::ReachH | Entry::ReachV | Entry::ClearReachDirty));
        Ok(())
    }
    fn params(&self, params: Params) -> Result<wgpu::Buffer, GpuRasterError> {
        crate::initialized_buffer(&self.device, &wgpu::util::BufferInitDescriptor { label: Some("Watercolor parameters"),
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
        self.run_grid(encoder, entry, groups, offsets, workgroups, None);
    }
    fn run_grid(&self, encoder: &mut CommandEncoder, entry: Entry, groups: &[&wgpu::BindGroup], offsets: &[u32], workgroups: [u32; 3], indirect: Option<(&wgpu::Buffer, u64)>) {
        let contacts = matches!(entry, Entry::DabFields | Entry::DabRelMax
            | Entry::DabBellyDemand | Entry::Inject | Entry::DabTip
            | Entry::RibbonCausalPlain | Entry::RibbonCausalWithShear);
        let visits = if entry == Entry::SelectDabGroups { CONTACT_TILES as u32 } else if contacts { encoder.wash_dabs } else if entry == Entry::ShearScales {
            self.tiles.len().div_ceil(64) as u32
        } else { 1 };
        let pass = encoder.watercolor_pass(workgroups, matches!(entry, Entry::BakeSample | Entry::BakeSamplePacked), visits);
        pass.set_pipeline(self.pipelines.pipelines[entry as usize].compile());
        for (index, group) in groups.iter().enumerate() { pass.set_bind_group(index as u32, *group, if index == 0 { offsets } else { &[] }); }
        if let Some((buffer, offset)) = indirect { pass.dispatch_workgroups_indirect(buffer, offset); }
        else { pass.dispatch_workgroups(workgroups[0], workgroups[1], workgroups[2]); }
    }
    fn run_entry(&self, encoder: &mut CommandEncoder, entry: Entry, group: &wgpu::BindGroup, offsets: &[u32], workgroups: [u32; 3], indirect: Option<(&wgpu::Buffer, u64)>) {
        self.run_grid(encoder, entry, &[group, &self.selection][..1 + usize::from(ENTRIES[entry as usize].2)], offsets, workgroups, indirect);
    }
    fn run(&self, encoder: &mut CommandEncoder, entry: Entry, groups: &[&wgpu::BindGroup], workgroups: [u32; 3]) {
        self.run_offset(encoder, entry, groups, &[], workgroups);
    }

    fn dispatch(&self, encoder: &mut CommandEncoder, entry: Entry, resources: &[wgpu::BindingResource<'_>], groups: [u32; 3]) {
        if groups[2] == 0 { return; }
        let group = self.bound(entry, resources);
        let dynamic = ENTRIES[entry as usize].1.iter().any(|b| matches!(b, Binding::DabMeta | Binding::SelectMeta));
        let offsets: &[u32] = if dynamic { &[0] } else { &[] };
        self.run_entry(encoder, entry, &group, offsets, groups, None);
    }

    fn contact_keys(list: &wgpu::Buffer, list_index: u64) -> wgpu::BindingResource<'_> {
        wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: list,
            offset: list_index * CONTACT_LIST_STRIDE,
            size: wgpu::BufferSize::new(DISPATCH_BYTES as u64),
        })
    }

    fn contact_meta_binding(&self, size: u64) -> wgpu::BindingResource<'_> {
        wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: &self.contact_meta,
            offset: 0,
            size: wgpu::BufferSize::new(size),
        })
    }

    fn ribbon_meta_binding(&self) -> wgpu::BindingResource<'_> {
        wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: &self.ribbon_meta,
            offset: 0,
            size: wgpu::BufferSize::new(RIBBON_META_SIZE),
        })
    }

    fn reserve_ribbon_meta(&mut self, encoder: &mut CommandEncoder) -> (u64, bool) {
        let receipt = encoder.submission();
        if !self.ribbon_meta_receipt.as_ref().is_some_and(|held| held.same(&receipt)) {
            self.ribbon_meta_receipt = Some(receipt);
            self.ribbon_meta_cursor = 0;
            self.ribbon_meta_wrapped = false;
        }
        if self.ribbon_meta_cursor >= RIBBON_META_SLOTS {
            self.ribbon_meta_cursor = 0;
            self.ribbon_meta_wrapped = true;
        }
        let offset = self.ribbon_meta_cursor as u64 * RIBBON_META_STRIDE;
        self.ribbon_meta_cursor += 1;
        (offset, !self.ribbon_meta_wrapped)
    }

    fn disp_mask_ro(&self) -> wgpu::BindingResource<'_> {
        wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: &self.disp_state,
            offset: DISP_LISTS_BYTES,
            size: None,
        })
    }

    fn span_wide_disp(&self, total_tiles: u32) -> bool {
        let blocks_per_tile = (self.pitch().slot_cells() / 8) * (self.pitch().slot_cells() / 8);
        total_tiles.saturating_mul(blocks_per_tile) <= DISPATCH_SLOTS as u32
    }

    fn dab_can_shear(dab: &Dab, shear_k: f32, pitch: CellPitch) -> bool {
        if shear_k <= 0.0 || dab.speed <= 1e-3 || dab.exposure == 0.0 { return false; }
        let move_len = dab.move_dir[0].hypot(dab.move_dir[1]);
        (0.35 / pitch.scale_f32()) * shear_k * (4.0 * dab.speed).min(3.0) * dab.exposure.abs() * move_len > 0.0199
    }

    fn reserve_contact_meta(&mut self, encoder: &mut CommandEncoder, slots: usize) -> (u64, bool) {
        debug_assert!(slots <= CONTACT_META_SLOTS);
        let receipt = encoder.submission();
        if !self.contact_meta_receipt.as_ref().is_some_and(|held| held.same(&receipt)) {
            self.contact_meta_receipt = Some(receipt);
            self.contact_meta_cursor = 0;
            self.contact_meta_wrapped = false;
        }
        if self.contact_meta_cursor + slots > CONTACT_META_SLOTS {
            self.contact_meta_cursor = 0;
            self.contact_meta_wrapped = true;
        }
        let offset = self.contact_meta_cursor as u64 * CONTACT_META_STRIDE;
        self.contact_meta_cursor += slots;
        (offset, !self.contact_meta_wrapped)
    }

    fn meta_words_bytes(words: [u32; 4]) -> [u8; 16] {
        let mut out = [0u8; 16];
        for (chunk, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *chunk = word.to_le_bytes();
        }
        out
    }

    fn select_meta_bytes(words: [u32; 4], dab: &Dab) -> [u8; 128] {
        let mut out = [0u8; 128];
        out[..16].copy_from_slice(&Self::meta_words_bytes(words));
        for (chunk, word) in out[16..128].as_chunks_mut::<4>().0.iter_mut().zip(dab.words()) {
            *chunk = word.to_le_bytes();
        }
        out
    }

    fn write_meta_slot(mapped: &mut wgpu::BufferViewMut, slot: usize, words: [u32; 4]) {
        let at = slot * CONTACT_META_STRIDE as usize;
        mapped.slice(at..at + 16).copy_from_slice(&Self::meta_words_bytes(words));
    }

    fn write_select_slot(mapped: &mut wgpu::BufferViewMut, slot: usize, words: [u32; 4], dab: &Dab) {
        let at = slot * CONTACT_META_STRIDE as usize;
        mapped.slice(at..at + 128).copy_from_slice(&Self::select_meta_bytes(words, dab));
    }

    fn write_contact_meta_words(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads, words: [u32; 4]) -> Result<u32, GpuRasterError> {
        let (offset, prologue) = self.reserve_contact_meta(encoder, 1);
        let commands = if prologue { encoder.prologue() } else { &mut **encoder };
        uploads.write_mapped(commands, &self.contact_meta, offset, 16, |mapped| mapped.copy_from_slice(&Self::meta_words_bytes(words)))?;
        Ok(offset as u32)
    }

    fn compact_disp_chunk(&mut self, encoder: &mut CommandEncoder, chunk: usize, meta_offset: u32) {
        let group = self.cached(Entry::CompactDispChunk, chunk, |l| l.bound(Entry::CompactDispChunk, &[
            l.inject_list.buffers[chunk].as_entire_binding(), l.contact_meta_binding(16), l.disp_state.as_entire_binding(),
        ]));
        self.run_entry(encoder, Entry::CompactDispChunk, &group, &[meta_offset], [1, 1, 1], None);
    }

    fn dab_meta(&self, words: [u32; 4]) -> Result<wgpu::Buffer, GpuRasterError> {
        crate::initialized_buffer(&self.device, &wgpu::util::BufferInitDescriptor {
            label: Some("Watercolor dab meta"),
            contents: &Self::meta_words_bytes(words),
            usage: wgpu::BufferUsages::UNIFORM,
        })
    }

    #[cfg(test)]
    fn select_meta(&self, words: [u32; 4], dab: &Dab) -> Result<wgpu::Buffer, GpuRasterError> {
        crate::initialized_buffer(&self.device, &wgpu::util::BufferInitDescriptor {
            label: Some("Watercolor select meta"),
            contents: &Self::select_meta_bytes(words, dab),
            usage: wgpu::BufferUsages::UNIFORM,
        })
    }

    fn write_dab_packet(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads, dabs: &[Dab], slots: &[u32]) -> Result<(), GpuRasterError> {
        let start = 7 * dabs.len() as u64;
        let slot_words = slots.iter().max().map_or(0, |&slot| u64::from(slot) + 1);
        let bounds = start + slot_words.div_ceil(4);
        let required = 16 * (1 + bounds);
        let limit = self.device.limits().max_storage_buffer_binding_size;
        if required > limit { return Err(GpuRasterError::UploadLimit { required, limit }); }
        let receipt = encoder.submission();
        let first = !self.dab_packet_receipt.as_ref().is_some_and(|held| held.same(&receipt));
        self.dab_packet_receipt = Some(receipt);
        let commands = if first { encoder.prologue() } else { &mut **encoder };
        uploads.write_mapped(commands, &self.dab_packet_buf, 0, required, |mapped| {
            let map_len = (required - 16 * (1 + start)) as usize;
            let mut tile_map = vec![0u32; map_len / 4];
            for (i, &slot) in slots.iter().enumerate() {
                tile_map[slot as usize] = i as u32 + 1;
            }
            let header = [dabs.len() as u32, start as u32, bounds as u32, 0];
            let words = header.into_iter()
                .chain(dabs.iter().flat_map(|dab| dab.words().into_iter().map(f32::to_bits)))
                .chain(tile_map);
            crate::vector::fill_words(mapped, 0, words);
        })
    }

    fn write_inject_list(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads, slots: &[u32]) -> Result<(), GpuRasterError> {
        let receipt = encoder.submission();
        let first = !self.inject_receipt.as_ref().is_some_and(|held| held.same(&receipt));
        self.inject_receipt = Some(receipt);
        const { assert!(CONTACT_TILES * INJECT_GROUPS_PER_TILE * layer_render::MAX_WATERCOLOR_INTERVAL_DABS <= CommandEncoder::WASH_VISITS as usize); }
        let commands = if first { encoder.prologue() } else { &mut **encoder };
        self.inject_list.write_chunks(commands, uploads, slots, CONTACT_TILES)
    }

    pub(crate) fn open_brush(
        &mut self,
        encoder: &mut CommandEncoder,
        uploads: &mut Uploads,
        slot: u32,
        init: &BrushRecordInit,
        tip_cell: [f32; 2],
    ) -> Result<(), GpuRasterError> {
        self.prepare(encoder, uploads)?;
        self.brush_ridge_k[slot as usize] = init.dyn_p[0];
        self.brush_shear_k[slot as usize] = init.dyn_p[1];
        let offset = u64::from(slot) * BRUSH_RECORD_STRIDE;
        uploads.write_at(encoder, &self.brush_record, offset, &init.bytes())?;
        encoder.clear_buffer(&self.brush_delta, u64::from(slot) * BRUSH_DELTA_STRIDE, Some(BRUSH_DELTA_STRIDE));
        self.brush_dirty_mask &= !(1u8 << slot);
        let pitch = self.pitch();
        let side = pitch.slot_cells();
        let doc_w = self.extent[0].div_ceil(pitch.cell_pixels()).max(1);
        let doc_h = self.extent[1].div_ceil(pitch.cell_pixels()).max(1);
        let gx = (tip_cell[0].round() as i64).clamp(0, i64::from(doc_w - 1)) as u32;
        let gy = (tip_cell[1].round() as i64).clamp(0, i64::from(doc_h - 1)) as u32;
        let tile_slot = self.slot([gx / side, gy / side]).unwrap_or(MISSING);
        let meta_offset = self.write_contact_meta_words(encoder, uploads, [tile_slot, gx % side, gy % side, slot])?;
        let group = self.cached(Entry::SampleStartWet, 0, |l| {
            let current = &l.atlas.fields[l.parity];
            l.bound(Entry::SampleStartWet, &[
                current.state.resource(), l.atlas.link.resource(), l.brush_record.as_entire_binding(), l.contact_meta_binding(16),
            ])
        });
        self.run_entry(encoder, Entry::SampleStartWet, &group, &[meta_offset], [1, 1, 1], None);
        Ok(())
    }

    pub(crate) fn inject_stroke(
        &mut self,
        encoder: &mut CommandEncoder,
        uploads: &mut Uploads,
        slot: u32,
        dabs: &[Dab],
        run_ridge: bool,
        run_shear: bool,
    ) -> Result<(), GpuRasterError> {
        if dabs.len() > layer_render::MAX_WATERCOLOR_INTERVAL_DABS {
            for interval in dabs.chunks(layer_render::MAX_WATERCOLOR_INTERVAL_DABS) {
                self.inject_stroke(encoder, uploads, slot, interval, run_ridge, run_shear)?;
            }
            return Ok(());
        }
        encoder.wash_dabs = dabs.len() as u32;
        self.prepare(encoder, uploads)?;
        let pitch = self.pitch();
        let ridge_k = self.brush_ridge_k[slot as usize];
        let shear_k = self.brush_shear_k[slot as usize];
        let mut dab_flags = Vec::with_capacity(dabs.len());
        let mut any_ridge = false;
        let mut any_shear = false;
        for dab in dabs {
            let ridge = run_ridge && ridge_k > 0.0 && dab.speed > 1e-3;
            let shear = run_shear && Self::dab_can_shear(dab, shear_k, pitch);
            any_ridge |= ridge;
            any_shear |= shear;
            dab_flags.push((ridge, shear));
        }
        let margin_cells = if any_shear { 18.0 / pitch.scale_f32() } else if any_ridge { 2.0 } else { 0.0 };
        let touched = self.touched(dabs, margin_cells);
        if touched.is_empty() { return Ok(()); }
        for &tile_slot in &touched {
            self.dryness.inked[tile_slot as usize] = self.dryness.steps;
            self.dryness.still[tile_slot as usize] = false;
            self.dryness.mirrored[tile_slot as usize] = false;
        }
        self.hold_dirty = true;
        if dabs.len() < RIBBON_MIN_SPANS || !self.pipelines.ribbon_ready() {
            self.inject_ordered_slice(encoder, uploads, OrderedSlice {
                slot,
                dabs,
                dab_flags: &dab_flags,
                margin_cells,
                any_shear,
                touched: Some(touched),
            })?;
        } else {
            let side = pitch.slot_cells() as i32;
            let specs = self.build_ribbon_specs(dabs, &dab_flags, shear_k, margin_cells, pitch);
            let mut pos = 0usize;
            while pos < dabs.len() {
                let (end, bbox) = Self::pack_ribbon_packet(&specs[pos..], side);
                if end >= RIBBON_MIN_SPANS && let Some(bbox) = bbox {
                    self.run_ribbon_packet(encoder, uploads, slot, &dabs[pos..pos + end], &specs[pos..pos + end], bbox)?;
                    pos += end;
                    continue;
                }
                let mut fb_end = pos + 1;
                while fb_end < dabs.len() {
                    let (next_len, next_bbox) = Self::pack_ribbon_packet(&specs[fb_end..], side);
                    if next_len >= RIBBON_MIN_SPANS && next_bbox.is_some() { break; }
                    fb_end += 1;
                }
                let slice_touched = if pos == 0 && fb_end == dabs.len() { Some(touched.clone()) } else { None };
                let slice_shear = dab_flags[pos..fb_end].iter().any(|&(_, s)| s);
                self.inject_ordered_slice(encoder, uploads, OrderedSlice {
                    slot,
                    dabs: &dabs[pos..fb_end],
                    dab_flags: &dab_flags[pos..fb_end],
                    margin_cells,
                    any_shear: slice_shear,
                    touched: slice_touched,
                })?;
                pos = fb_end;
            }
        }
        self.brush_dirty_mask |= 1u8 << slot;
        self.reach_needs_water = true;
        Ok(())
    }

    fn build_ribbon_specs(
        &self,
        dabs: &[Dab],
        dab_flags: &[(bool, bool)],
        shear_k: f32,
        margin_cells: f32,
        pitch: CellPitch,
    ) -> Vec<RibbonSpanSpec> {
        let doc_max_x = self.extent[0].div_ceil(pitch.cell_pixels()).max(1) as i32 - 1;
        let doc_max_y = self.extent[1].div_ceil(pitch.cell_pixels()).max(1) as i32 - 1;
        let tile_grid_extent = wet::tile_grid(self.extent);
        let scale = pitch.scale_f32();
        let mut specs = Vec::with_capacity(dabs.len());
        for (dab, &(ridge, shear)) in dabs.iter().zip(dab_flags) {
            if dab.exchange_rate <= 0.0 {
                specs.push(RibbonSpanSpec { body: None, rw: None, support_tiles: Vec::new(), ridge: false, shear: false, eligible: true });
                continue;
            }
            let max_d_shear = if shear {
                let raw = (0.35 / scale) * shear_k * (4.0 * dab.speed).min(3.0)
                    * dab.exposure.abs() * dab.move_dir[0].hypot(dab.move_dir[1]);
                raw.min(16.0 / scale)
            } else {
                0.0
            };
            let p0 = dab.centre;
            let p1 = [p0[0] - dab.sweep[0], p0[1] - dab.sweep[1]];
            let seg_x0 = p0[0].min(p1[0]);
            let seg_x1 = p0[0].max(p1[0]);
            let seg_y0 = p0[1].min(p1[1]);
            let seg_y1 = p0[1].max(p1[1]);
            let bx0 = ((seg_x0 - dab.contact_reach_cells).floor() as i32).max(0);
            let by0 = ((seg_y0 - dab.contact_reach_cells).floor() as i32).max(0);
            let bx1 = ((seg_x1 + dab.contact_reach_cells).ceil() as i32).min(doc_max_x);
            let by1 = ((seg_y1 + dab.contact_reach_cells).ceil() as i32).min(doc_max_y);
            let body = (bx0 <= bx1 && by0 <= by1).then_some([bx0, by0, bx1, by1]);
            let pad = if shear { max_d_shear.ceil() + 2.0 } else if ridge { 2.0 } else { 0.0 };
            let rx0 = ((seg_x0 - dab.contact_reach_cells - pad).floor() as i32)
                .min((p0[0] - dab.reach_cells).floor() as i32).max(0);
            let ry0 = ((seg_y0 - dab.contact_reach_cells - pad).floor() as i32)
                .min((p0[1] - dab.reach_cells).floor() as i32).max(0);
            let rx1 = ((seg_x1 + dab.contact_reach_cells + pad).ceil() as i32)
                .max((p0[0] + dab.reach_cells).ceil() as i32).min(doc_max_x);
            let ry1 = ((seg_y1 + dab.contact_reach_cells + pad).ceil() as i32)
                .max((p0[1] + dab.reach_cells).ceil() as i32).min(doc_max_y);
            let rw = (rx0 <= rx1 && ry0 <= ry1).then_some([rx0, ry0, rx1, ry1]);
            let support_tiles: Vec<[u32; 2]> = if shear {
                wet::dab_support_tiles(std::slice::from_ref(dab), margin_cells, 0.0, true, tile_grid_extent)
                    .into_iter().filter(|t| self.slot(*t).is_some()).collect()
            } else {
                Vec::new()
            };
            let eligible = max_d_shear <= 2.0 && support_tiles.len() <= 4;
            specs.push(RibbonSpanSpec { body, rw, support_tiles, ridge, shear, eligible });
        }
        specs
    }

    fn union_rect(a: Option<[i32; 4]>, b: Option<[i32; 4]>) -> Option<[i32; 4]> {
        match (a, b) {
            (Some(a), Some(b)) => Some([a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]),
            (Some(x), None) | (None, Some(x)) => Some(x),
            (None, None) => None,
        }
    }

    fn pack_ribbon_packet(specs: &[RibbonSpanSpec], side: i32) -> (usize, Option<[i32; 4]>) {
        let mut bbox: Option<[i32; 4]> = None;
        let mut geom_cells = 0usize;
        let mut count = 0usize;
        let limit = specs.len().min(RIBBON_MAX_SPANS);
        for spec in &specs[..limit] {
            if !spec.eligible { break; }
            let body_area = spec.body.map_or(0, |[x0, y0, x1, y1]| ((x1 - x0 + 1) * (y1 - y0 + 1)) as usize);
            if geom_cells + body_area > RIBBON_MAX_GEOM { break; }
            let cand_bbox = Self::union_rect(bbox, spec.rw);
            if let Some([x0, y0, x1, y1]) = cand_bbox {
                let cells = ((x1 - x0 + 1) * (y1 - y0 + 1)) as usize;
                let blocks = (((x1 >> 3) - (x0 >> 3) + 1) * ((y1 >> 3) - (y0 >> 3) + 1)) as usize;
                let tiles = (((x1 / side) - (x0 / side) + 1) * ((y1 / side) - (y0 / side) + 1)) as usize;
                if cells > RIBBON_MAX_CELLS || blocks > 64 || tiles > RIBBON_MAX_TILES { break; }
            }
            bbox = cand_bbox;
            geom_cells += body_area;
            count += 1;
        }
        (count, bbox)
    }

    fn ribbon_causal_visits(specs: &[RibbonSpanSpec], packet_blocks: u32) -> (u32, u32) {
        let plain_walks = |s: &RibbonSpanSpec| 5 + u32::from(s.ridge || s.shear) + 2 * u32::from(s.ridge);
        let plain_visits = (specs.iter().map(plain_walks).sum::<u32>() * packet_blocks).max(1);
        let tail_visits = specs.iter().position(|s| s.shear).map_or(0, |first| {
            specs[first..].iter().map(|s| {
                let mut visits = plain_walks(s) * packet_blocks;
                if s.shear {
                    visits += 3 * packet_blocks + packet_blocks.max(s.support_tiles.len() as u32) + 1;
                }
                visits
            }).sum::<u32>().max(1)
        });
        (plain_visits, tail_visits)
    }

    fn run_ribbon_packet(
        &mut self,
        encoder: &mut CommandEncoder,
        uploads: &mut Uploads,
        slot: u32,
        dabs: &[Dab],
        specs: &[RibbonSpanSpec],
        bbox: [i32; 4],
    ) -> Result<(), GpuRasterError> {
        let side = self.pitch().slot_cells() as i32;
        let [bx0, by0, bx1, by1] = bbox;
        let bw = bx1 - bx0 + 1;
        let bh = by1 - by0 + 1;
        let blk_x0 = bx0 >> 3;
        let blk_y0 = by0 >> 3;
        let blk_w = (bx1 >> 3) - blk_x0 + 1;
        let blk_h = (by1 >> 3) - blk_y0 + 1;
        let tx0 = bx0 / side;
        let ty0 = by0 / side;
        let tx1 = bx1 / side;
        let ty1 = by1 / side;
        let tw = tx1 - tx0 + 1;
        let th = ty1 - ty0 + 1;
        let mut tile_slots = [MISSING; RIBBON_MAX_TILES];
        for ty in 0..th {
            for tx in 0..tw {
                tile_slots[(ty * tw + tx) as usize] = self.slot([(tx0 + tx) as u32, (ty0 + ty) as u32]).unwrap_or(MISSING);
            }
        }
        let span_count = dabs.len();
        let mut max_body_w = 1u32;
        let mut max_body_h = 1u32;
        let mut any_shear = false;
        let mut geom_offset = 0u32;
        let mut span_words = [0u32; RIBBON_MAX_SPANS * 16];
        let mut dab_words = [0u32; RIBBON_MAX_SPANS * 28];
        for (k, (dab, spec)) in dabs.iter().zip(specs).enumerate() {
            any_shear |= spec.shear;
            let ridge_cap = 0.15 * (dab.exposure / 4.0).clamp(0.0, 1.0);
            let n_tiles = spec.support_tiles.len() as u32;
            let flags = u32::from(spec.shear)
                | (u32::from(spec.ridge) << 1)
                | (u32::from(dab.uses_cell_midpoint()) << 2)
                | (n_tiles << 8);
            let body_box = if let Some([sx0, sy0, sx1, sy1]) = spec.body {
                let w = sx1 - sx0 + 1;
                let h = sy1 - sy0 + 1;
                let off = geom_offset;
                geom_offset += (w * h) as u32;
                max_body_w = max_body_w.max(w as u32);
                max_body_h = max_body_h.max(h as u32);
                (off, [sx0 - bx0, sy0 - by0, w, h])
            } else {
                (geom_offset, [0, 0, 0, 0])
            };
            let block_box = if let Some([rx0, ry0, rx1, ry1]) = spec.rw {
                [(rx0 >> 3) - blk_x0, (ry0 >> 3) - blk_y0, (rx1 >> 3) - blk_x0, (ry1 >> 3) - blk_y0]
            } else {
                [0, 0, -1, -1]
            };
            let mut stiles = [0xffu32; 4];
            for (ti, &[tx, ty]) in spec.support_tiles.iter().enumerate() {
                let (itx, ity) = (tx as i32, ty as i32);
                if itx >= tx0 && itx <= tx1 && ity >= ty0 && ity <= ty1 {
                    stiles[ti] = ((ity - ty0) * tw + (itx - tx0)) as u32;
                }
            }
            let base = k * 16;
            span_words[base..base + 4].copy_from_slice(&[body_box.0, ridge_cap.to_bits(), flags, k as u32]);
            span_words[base + 4..base + 8].copy_from_slice(&body_box.1.map(|v| v as u32));
            span_words[base + 8..base + 12].copy_from_slice(&block_box.map(|v| v as u32));
            span_words[base + 12..base + 16].copy_from_slice(&stiles);
            let dbase = k * 28;
            for (dst, word) in dab_words[dbase..dbase + 28].iter_mut().zip(dab.words()) {
                *dst = word.to_bits();
            }
        }
        let (meta_off, prologue) = self.reserve_ribbon_meta(encoder);
        let commands = if prologue { encoder.prologue() } else { &mut **encoder };
        uploads.write_mapped(commands, &self.ribbon_meta, meta_off, RIBBON_META_SIZE, |mapped| {
            let header = [
                slot, span_count as u32, 0, 0,
                bx0 as u32, by0 as u32, bw as u32, bh as u32,
                blk_x0 as u32, blk_y0 as u32, blk_w as u32, blk_h as u32,
                tx0 as u32, ty0 as u32, tw as u32, th as u32,
            ];
            let words = header.into_iter()
                .chain(tile_slots)
                .chain(span_words)
                .chain(dab_words);
            crate::vector::fill_words(mapped, 0, words);
        })?;
        let off = meta_off as u32;
        let bbox_grid = [(bw as u32).div_ceil(8), (bh as u32).div_ceil(8), 1];
        let pre_grid = [max_body_w.div_ceil(8), max_body_h.div_ceil(8), span_count as u32];
        let gather_g = self.cached(Entry::RibbonGather, 0, |l| {
            let current = &l.atlas.fields[l.parity];
            let words_cur = &l.atlas.fields[l.word_parity].words;
            l.bound(Entry::RibbonGather, &[
                l.step_params.as_entire_binding(), current.state.resource(), current.pops.resource(), current.deposit.resource(),
                words_cur.resource(), l.atlas.link.resource(), l.tile_flags.as_entire_binding(), l.atlas.dry_cov.resource(),
                l.atlas.hold.resource(), l.brush_record.as_entire_binding(), l.ribbon_cells.as_entire_binding(), l.ribbon_meta_binding(),
            ])
        });
        self.run_entry(encoder, Entry::RibbonGather, &gather_g, &[off], bbox_grid, None);
        let pre_g = self.cached(Entry::RibbonPrecomputeContact, 0, |l| l.bound(Entry::RibbonPrecomputeContact, &[
            l.step_params.as_entire_binding(), l.brush_record.as_entire_binding(), l.ribbon_cells.as_entire_binding(),
            l.ribbon_geom.as_entire_binding(), l.ribbon_meta_binding(),
        ]));
        self.run_entry(encoder, Entry::RibbonPrecomputeContact, &pre_g, &[off], pre_grid, None);
        let (plain_visits, tail_visits) = Self::ribbon_causal_visits(specs, (blk_w * blk_h) as u32);
        encoder.wash_dabs = plain_visits;
        let plain_g = self.cached(Entry::RibbonCausalPlain, 0, |l| l.bound(Entry::RibbonCausalPlain, &[
            l.brush_record.as_entire_binding(), l.ribbon_cells.as_entire_binding(), l.ribbon_geom.as_entire_binding(),
            l.ribbon_tmp.as_entire_binding(), l.ribbon_meta_binding(),
        ]));
        self.run_entry(encoder, Entry::RibbonCausalPlain, &plain_g, &[off], [1, 1, 1], None);
        if any_shear {
            encoder.wash_dabs = tail_visits;
            let shear_g = self.cached(Entry::RibbonCausalWithShear, 0, |l| l.bound(Entry::RibbonCausalWithShear, &[
                l.step_params.as_entire_binding(), l.brush_record.as_entire_binding(), l.ribbon_cells.as_entire_binding(),
                l.ribbon_geom.as_entire_binding(), l.ribbon_tmp.as_entire_binding(), l.ribbon_meta_binding(),
            ]));
            self.run_entry(encoder, Entry::RibbonCausalWithShear, &shear_g, &[off], [1, 1, 1], None);
        }
        encoder.wash_dabs = 1;
        let scatter_f = self.cached(Entry::RibbonScatterFields, 0, |l| {
            let current = &l.atlas.fields[l.parity];
            let words_cur = &l.atlas.fields[l.word_parity].words;
            l.bound(Entry::RibbonScatterFields, &[
                l.slots.as_entire_binding(), current.state.resource(), current.pops.resource(), current.deposit.resource(),
                words_cur.resource(), l.ribbon_cells.as_entire_binding(), l.ribbon_meta_binding(),
            ])
        });
        self.run_entry(encoder, Entry::RibbonScatterFields, &scatter_f, &[off], bbox_grid, None);
        let scatter_a = self.cached(Entry::RibbonScatterAux, 0, |l| l.bound(Entry::RibbonScatterAux, &[
            l.slots.as_entire_binding(), l.tile_flags.as_entire_binding(), l.pipelines.parity[l.parity].as_entire_binding(),
            l.atlas.dry_cov.resource(), l.atlas.hold.resource(), l.ribbon_cells.as_entire_binding(), l.ribbon_meta_binding(),
        ]));
        self.run_entry(encoder, Entry::RibbonScatterAux, &scatter_a, &[off], bbox_grid, None);
        Ok(())
    }

    fn indirect_bounds(&self, dab: &Dab, support: &[u32], run_ridge: bool) -> Option<IndirectBounds> {
        const EPS_DIST: f64 = 0.05;
        const EPS_BOX: f64 = 0.05;
        const MAX_COORD: f32 = 32_768.0;
        let in_range = |v: f32| v.is_finite() && v.abs() <= MAX_COORD;
        if !(in_range(dab.centre[0])
            && in_range(dab.centre[1])
            && in_range(dab.sweep[0])
            && in_range(dab.sweep[1])
            && in_range(dab.contact_reach_cells)
            && in_range(dab.reach_cells)
            && dab.exchange_rate.is_finite())
        {
            return None;
        }
        let side = self.pitch().slot_cells();
        let blocks = side / 8;
        let blocks_per_tile = blocks * blocks;
        let max_chunks = support.chunks(CONTACT_TILES).len();
        if max_chunks != self.inject_list.counts.len() {
            return None;
        }
        if dab.exchange_rate <= 0.0 {
            return Some(IndirectBounds {
                chunks: vec![IndirectChunkBounds { contact: 1, suction: 1, ridge: 1 }; max_chunks],
                total_contact: 1,
                total_ridge: 1,
            });
        }
        let p0 = [f64::from(dab.centre[0]), f64::from(dab.centre[1])];
        let sweep = [f64::from(dab.sweep[0]), f64::from(dab.sweep[1])];
        let p1 = [p0[0] - sweep[0], p0[1] - sweep[1]];
        let sw_len2 = sweep[0] * sweep[0] + sweep[1] * sweep[1];
        let r_c = f64::from(dab.contact_reach_cells.max(0.0)) + 5.0 + EPS_DIST;
        let r_c2 = r_c * r_c;
        let has_suction = dab.reach_cells > dab.contact_reach_cells;
        let r_s = f64::from(dab.reach_cells.max(0.0)) + 5.0 + EPS_DIST;
        let r_s2 = r_s * r_s;
        if !(r_c2.is_finite() && r_s2.is_finite()) {
            return None;
        }
        let hit_contact = |cx: f64, cy: f64| {
            let dx = cx - p0[0];
            let dy = cy - p0[1];
            let t = if sw_len2 > 1e-20 {
                (-(dx * sweep[0] + dy * sweep[1]) / sw_len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let rx = dx + t * sweep[0];
            let ry = dy + t * sweep[1];
            rx * rx + ry * ry <= r_c2
        };
        let hit_suction = |cx: f64, cy: f64| {
            if !has_suction {
                return false;
            }
            let dx = cx - p0[0];
            let dy = cy - p0[1];
            dx * dx + dy * dy <= r_s2
        };
        let r_box = if run_ridge { r_c + 8.0 } else { r_c };
        let lo_ridge = [p0[0].min(p1[0]) - r_box, p0[1].min(p1[1]) - r_box];
        let hi_ridge = [p0[0].max(p1[0]) + r_box, p0[1].max(p1[1]) + r_box];
        let lo_all = if has_suction {
            [lo_ridge[0].min(p0[0] - r_s), lo_ridge[1].min(p0[1] - r_s)]
        } else {
            lo_ridge
        };
        let hi_all = if has_suction {
            [hi_ridge[0].max(p0[0] + r_s), hi_ridge[1].max(p0[1] + r_s)]
        } else {
            hi_ridge
        };
        let side_f = f64::from(side);
        let block_range = |lo: f64, hi: f64, base: f64| -> Option<(u32, u32)> {
            let b_lo = ((lo - base - EPS_BOX) * 0.125).ceil().clamp(0.0, f64::from(blocks)) as i32;
            let b_hi = ((hi - base + EPS_BOX) * 0.125).floor().clamp(-1.0, f64::from(blocks) - 1.0) as i32;
            (b_lo <= b_hi).then_some((b_lo as u32, b_hi as u32))
        };
        let count_tile = |tile: [u32; 2], lo: [f64; 2], hi: [f64; 2], with_suction: bool, with_ridge: bool| -> (u32, u32, u32) {
            let base_x = f64::from(tile[0]) * side_f + 3.5;
            let base_y = f64::from(tile[1]) * side_f + 3.5;
            let (Some((bx0, bx1)), Some((by0, by1))) = (block_range(lo[0], hi[0], base_x), block_range(lo[1], hi[1], base_y)) else {
                return (0, 0, 0);
            };
            let (mut contact, mut suction, mut ridge) = (0u32, 0u32, 0u32);
            for by in by0..=by1 {
                let cy = base_y + f64::from(by) * 8.0;
                for bx in bx0..=bx1 {
                    let cx = base_x + f64::from(bx) * 8.0;
                    if hit_contact(cx, cy) {
                        contact += 1;
                        suction += 1;
                        ridge += 1;
                    } else {
                        if with_suction && hit_suction(cx, cy) {
                            suction += 1;
                        }
                        if with_ridge
                            && (hit_contact(cx - 8.0, cy)
                                || hit_contact(cx + 8.0, cy)
                                || hit_contact(cx, cy - 8.0)
                                || hit_contact(cx, cy + 8.0))
                        {
                            ridge += 1;
                        }
                    }
                }
            }
            (contact, suction, ridge)
        };
        let mut chunks = Vec::with_capacity(max_chunks);
        let mut sum_contact = 0u32;
        for (chunk_slots, &chunk_count) in support.chunks(CONTACT_TILES).zip(&self.inject_list.counts) {
            if chunk_slots.len() as u32 != chunk_count {
                return None;
            }
            let max_blocks = blocks_per_tile.saturating_mul(chunk_count).max(1);
            let (mut contact, mut suction, mut ridge) = (0u32, 0u32, 0u32);
            for &slot in chunk_slots {
                let tile = (*self.occupants.get(slot as usize)?)?;
                let (c, s, r) = count_tile(tile, lo_all, hi_all, has_suction, run_ridge);
                contact += c;
                suction += s;
                ridge += r;
            }
            sum_contact = sum_contact.saturating_add(contact);
            chunks.push(IndirectChunkBounds {
                contact: contact.clamp(1, max_blocks),
                suction: suction.clamp(1, max_blocks),
                ridge: ridge.clamp(1, max_blocks),
            });
        }
        let total_touched: u32 = self.inject_list.counts.iter().sum();
        let max_total_contact = blocks_per_tile.saturating_mul(total_touched).min(DISPATCH_SLOTS as u32).max(1);
        let mut resident_ridge = 0u32;
        if run_ridge && self.span_wide_disp(total_touched) && hi_ridge[0] >= 0.0 && hi_ridge[1] >= 0.0 {
            let tx0 = (lo_ridge[0] / side_f).floor().max(0.0);
            let ty0 = (lo_ridge[1] / side_f).floor().max(0.0);
            let tx1 = (hi_ridge[0] / side_f).floor().max(0.0);
            let ty1 = (hi_ridge[1] / side_f).floor().max(0.0);
            let span_x = tx1 - tx0 + 1.0;
            let span_y = ty1 - ty0 + 1.0;
            let max_u32 = f64::from(u32::MAX - 1);
            if tx1 <= max_u32 && ty1 <= max_u32 && span_x.is_finite() && span_y.is_finite() && span_x * span_y <= self.tiles.len() as f64 {
                for ty in ty0 as u32..=ty1 as u32 {
                    for tx in tx0 as u32..=tx1 as u32 {
                        if self.tiles.contains_key(&[tx, ty]) {
                            resident_ridge = resident_ridge.saturating_add(count_tile([tx, ty], lo_ridge, hi_ridge, false, true).2);
                        }
                    }
                }
            } else {
                for &tile in self.tiles.keys() {
                    resident_ridge = resident_ridge.saturating_add(count_tile(tile, lo_ridge, hi_ridge, false, true).2);
                }
            }
        }
        Some(IndirectBounds {
            chunks,
            total_contact: sum_contact.clamp(1, max_total_contact),
            total_ridge: resident_ridge.clamp(1, DISPATCH_SLOTS as u32),
        })
    }

    fn inject_ordered_slice(
        &mut self,
        encoder: &mut CommandEncoder,
        uploads: &mut Uploads,
        slice: OrderedSlice<'_>,
    ) -> Result<(), GpuRasterError> {
        let OrderedSlice { slot, dabs, dab_flags, margin_cells, any_shear, touched } = slice;
        let touched = touched.unwrap_or_else(|| self.touched(dabs, margin_cells));
        if touched.is_empty() { return Ok(()); }
        self.write_dab_packet(encoder, uploads, dabs, &touched)?;
        self.write_inject_list(encoder, uploads, &touched)?;
        let mut support = touched;
        encoder.wash_dabs = 1;
        if support.len() <= CONTACT_TILES {
            let per_dab_support = any_shear && dabs.len() > 1;
            let supports: Vec<Vec<u32>> = if per_dab_support {
                dabs.iter().map(|dab| self.touched(std::slice::from_ref(dab), margin_cells)).collect()
            } else {
                Vec::new()
            };
            let mut batch_start = 0usize;
            while batch_start < dabs.len() {
                let mut batch_slots = 0usize;
                let mut batch_end = batch_start;
                while batch_end < dabs.len() {
                    let count = if per_dab_support { supports[batch_end].len() } else { support.len() };
                    let need = 1 + usize::from(dab_flags[batch_end].1 && count > 0);
                    if batch_slots + need > CONTACT_META_SLOTS { break; }
                    batch_slots += need;
                    batch_end += 1;
                }
                let (base_offset, prologue) = self.reserve_contact_meta(encoder, batch_slots);
                let commands = if prologue { encoder.prologue() } else { &mut **encoder };
                let mut meta_offsets = Vec::with_capacity(batch_end - batch_start);
                uploads.write_mapped(commands, &self.contact_meta, base_offset, batch_slots as u64 * CONTACT_META_STRIDE, |mapped| {
                    let mut cursor = 0usize;
                    for i in batch_start..batch_end {
                        let dab = &dabs[i];
                        let (dab_ridge, dab_shear) = dab_flags[i];
                        let count = (if per_dab_support { supports[i].len() } else { support.len() }) as u32;
                        let ridge_cap = 0.15 * (dab.exposure / 4.0).clamp(0.0, 1.0);
                        let flags = u32::from(dab_shear) | (u32::from(dab_ridge) << 1);
                        let clear_disp = u32::from(flags != 0) << 2;
                        let append_disp = u32::from(flags != 0 && self.span_wide_disp(count)) << 3;
                        let midpoint = u32::from(dab.uses_cell_midpoint()) << 31;
                        let m_off = (base_offset + cursor as u64 * CONTACT_META_STRIDE) as u32;
                        Self::write_select_slot(mapped, cursor, [slot, ridge_cap.to_bits(), flags | clear_disp | append_disp | (count << 4) | midpoint, i as u32], dab);
                        cursor += 1;
                        let s_off = if dab_shear && count > 0 {
                            let off = (base_offset + cursor as u64 * CONTACT_META_STRIDE) as u32;
                            Self::write_meta_slot(mapped, cursor, [0, count, 0, 0]);
                            cursor += 1;
                            Some(off)
                        } else {
                            None
                        };
                        meta_offsets.push((m_off, s_off));
                    }
                })?;
                for (local_i, i) in (batch_start..batch_end).enumerate() {
                    if per_dab_support && supports[i] != support {
                        self.write_inject_list(encoder, uploads, &supports[i])?;
                        support.clone_from(&supports[i]);
                    }
                    let (dab_ridge, dab_shear) = dab_flags[i];
                    let (meta_offset, shear_offset) = meta_offsets[local_i];
                    let bounds = self.indirect_bounds(&dabs[i], &support, dab_ridge);
                    self.run_dab_contact(encoder, DabContact {
                        run_ridge: dab_ridge,
                        run_shear: dab_shear,
                        meta_offset,
                        mid_offset: None,
                        last_offset: None,
                        bounds: bounds.as_ref(),
                    });
                    if dab_ridge { self.displace_ridge_with(encoder, meta_offset, None, bounds.as_ref())?; }
                    if let Some(s_off) = shear_offset { self.displace_hair_single(encoder, support.len() as u32, s_off, bounds.as_ref()); }
                }
                batch_start = batch_end;
            }
        } else {
            for (i, dab) in dabs.iter().enumerate() {
                if any_shear && dabs.len() > 1 {
                    let next = self.touched(std::slice::from_ref(dab), margin_cells);
                    if next != support {
                        self.write_inject_list(encoder, uploads, &next)?;
                        support = next;
                    }
                }
                let (dab_ridge, dab_shear) = dab_flags[i];
                let ridge_cap = 0.15 * (dab.exposure / 4.0).clamp(0.0, 1.0);
                let flags = u32::from(dab_shear) | (u32::from(dab_ridge) << 1);
                let clear_disp = u32::from(flags != 0) << 2;
                let span_wide = self.span_wide_disp(support.len() as u32);
                let append_disp = u32::from(flags != 0 && span_wide) << 3;
                let chunks = self.inject_list.counts.len();
                let first_count = self.inject_list.counts.first().copied().unwrap_or(0);
                let last_count = self.inject_list.counts.last().copied().unwrap_or(0);
                let need_mid = chunks > 2;
                let need_last = chunks > 1;
                let need_ridge_compact = dab_ridge && !span_wide && chunks > 0;
                let slots = 1 + usize::from(need_mid) + usize::from(need_last)
                    + if need_ridge_compact { 1 + usize::from(chunks > 1) } else { 0 };
                let (base_offset, prologue) = self.reserve_contact_meta(encoder, slots);
                let commands = if prologue { encoder.prologue() } else { &mut **encoder };
                let mut mid_off = None;
                let mut last_off = None;
                let mut ridge_compact = None;
                let midpoint = u32::from(dab.uses_cell_midpoint()) << 31;
                uploads.write_mapped(commands, &self.contact_meta, base_offset, slots as u64 * CONTACT_META_STRIDE, |mapped| {
                    let mut cursor = 0usize;
                    Self::write_select_slot(mapped, cursor,
                        [slot, ridge_cap.to_bits(), flags | clear_disp | append_disp | (first_count << 4) | midpoint, i as u32], dab);
                    cursor += 1;
                    if need_mid {
                        mid_off = Some((base_offset + cursor as u64 * CONTACT_META_STRIDE) as u32);
                        Self::write_select_slot(mapped, cursor,
                            [slot, ridge_cap.to_bits(), flags | append_disp | ((CONTACT_TILES as u32) << 4) | midpoint, i as u32], dab);
                        cursor += 1;
                    }
                    if need_last {
                        last_off = Some((base_offset + cursor as u64 * CONTACT_META_STRIDE) as u32);
                        Self::write_select_slot(mapped, cursor,
                            [slot, ridge_cap.to_bits(), flags | append_disp | (last_count << 4) | midpoint, i as u32], dab);
                        cursor += 1;
                    }
                    if need_ridge_compact {
                        let first_c = (base_offset + cursor as u64 * CONTACT_META_STRIDE) as u32;
                        let full_count = if chunks > 1 { CONTACT_TILES as u32 } else { last_count };
                        Self::write_meta_slot(mapped, cursor, [full_count, 1, 0, 0]);
                        cursor += 1;
                        let last_c = if chunks > 1 {
                            let off = (base_offset + cursor as u64 * CONTACT_META_STRIDE) as u32;
                            Self::write_meta_slot(mapped, cursor, [last_count, 1, 0, 0]);
                            off
                        } else {
                            first_c
                        };
                        ridge_compact = Some((first_c, last_c));
                    }
                })?;
                let meta_offset = base_offset as u32;
                let bounds = self.indirect_bounds(dab, &support, dab_ridge);
                self.run_dab_contact(encoder, DabContact {
                    run_ridge: dab_ridge,
                    run_shear: dab_shear,
                    meta_offset,
                    mid_offset: mid_off,
                    last_offset: last_off,
                    bounds: bounds.as_ref(),
                });
                if dab_ridge { self.displace_ridge_with(encoder, meta_offset, ridge_compact, bounds.as_ref())?; }
                if dab_shear && !support.is_empty() { self.displace_hair(encoder, uploads, support.len() as u32, bounds.as_ref())?; }
            }
        }
        Ok(())
    }

    fn run_dab_contact(&mut self, encoder: &mut CommandEncoder, contact: DabContact<'_>) {
        let DabContact { run_ridge, run_shear, meta_offset, mid_offset, last_offset, bounds } = contact;
        let side = self.pitch().slot_cells();
        let chunks = self.inject_list.counts.len();
        let contact_grid = |chunk: usize, count: u32| {
            bounds.and_then(|b| b.chunks.get(chunk)).map_or([side / 8, side / 8, count], |c| [1, 1, c.contact])
        };
        let suction_grid = |chunk: usize, count: u32| {
            bounds.and_then(|b| b.chunks.get(chunk)).map_or([side / 8, side / 8, count], |c| [1, 1, c.suction])
        };
        for chunk in 0..chunks {
            if self.inject_list.counts[chunk] == 0 { continue; }
            let chunk_meta = if chunk == 0 {
                meta_offset
            } else if chunk + 1 == chunks {
                last_offset.unwrap_or(meta_offset)
            } else {
                mid_offset.unwrap_or(meta_offset)
            };
            let group = self.cached(Entry::SelectDabGroups, chunk, |l| l.bound(Entry::SelectDabGroups, &[
                l.slots.as_entire_binding(), l.inject_list.buffers[chunk].as_entire_binding(),
                l.brush_record.as_entire_binding(), l.contact_meta_binding(128), l.contact_groups[chunk].as_entire_binding(),
                l.tile_flags.as_entire_binding(), l.disp_state.as_entire_binding(),
            ]));
            self.run_entry(encoder, Entry::SelectDabGroups, &group, &[chunk_meta], [1, 1, 1], None);
        }
        if run_shear || run_ridge {
            let offset = LIST_FIELDS * CONTACT_LIST_STRIDE + DISPATCH_BYTES as u64;
            for chunk in 0..chunks {
                let count = self.inject_list.counts[chunk];
                if count == 0 { continue; }
                let group = self.cached(Entry::DabFields, chunk, |l| {
                    let current = &l.atlas.fields[l.parity];
                    l.bound(Entry::DabFields, &[
                        l.slots.as_entire_binding(), Self::contact_keys(&l.contact_groups[chunk], LIST_FIELDS), l.step_params.as_entire_binding(),
                        current.state.resource(), current.deposit.resource(), l.atlas.link.resource(),
                        l.atlas.flux_a.resource(), l.atlas.act_r32.resource(), l.brush_record.as_entire_binding(), l.contact_meta_binding(128),
                        l.disp_state.as_entire_binding(),
                    ])
                });
                self.run_entry(encoder, Entry::DabFields, &group, &[meta_offset], contact_grid(chunk, count), Some((&self.contact_groups[chunk], offset)));
            }
        }
        let body_off = LIST_BODY * CONTACT_LIST_STRIDE + DISPATCH_BYTES as u64;
        for chunk in 0..chunks {
            let count = self.inject_list.counts[chunk];
            if count == 0 { continue; }
            let group = self.cached(Entry::DabRelMax, chunk, |l| {
                let (current, spare) = (&l.atlas.fields[l.parity], &l.atlas.fields[1 - l.parity]);
                let words_spare = &l.atlas.fields[1 - l.word_parity].words;
                l.bound(Entry::DabRelMax, &[
                    l.slots.as_entire_binding(), Self::contact_keys(&l.contact_groups[chunk], LIST_BODY), l.step_params.as_entire_binding(),
                    current.state.resource(), l.atlas.link.resource(), spare.pops.resource(), words_spare.resource(),
                    l.dab_packet_buf.as_entire_binding(), l.brush_record.as_entire_binding(), l.contact_meta_binding(16),
                    l.rel_max_buf.as_entire_binding(),
                ])
            });
            self.run_entry(encoder, Entry::DabRelMax, &group, &[meta_offset], contact_grid(chunk, count), Some((&self.contact_groups[chunk], body_off)));
        }
        let patch_g = self.cached(Entry::DabPatchRelMax, 0, |l| l.bound(Entry::DabPatchRelMax, &[
            l.dab_packet_buf.as_entire_binding(), l.rel_max_buf.as_entire_binding(), l.contact_meta_binding(16),
        ]));
        self.run_entry(encoder, Entry::DabPatchRelMax, &patch_g, &[meta_offset], [1, 1, 1], None);
        let demand_off = LIST_DEMAND * CONTACT_LIST_STRIDE + DISPATCH_BYTES as u64;
        for chunk in 0..chunks {
            let count = self.inject_list.counts[chunk];
            if count == 0 { continue; }
            let group = self.cached(Entry::DabBellyDemand, chunk, |l| {
                let (current, spare) = (&l.atlas.fields[l.parity], &l.atlas.fields[1 - l.parity]);
                l.bound(Entry::DabBellyDemand, &[
                    l.slots.as_entire_binding(), Self::contact_keys(&l.contact_groups[chunk], LIST_DEMAND), l.step_params.as_entire_binding(),
                    current.state.resource(), spare.pops.resource(), l.atlas.link.resource(), l.dab_packet_buf.as_entire_binding(),
                    l.brush_record.as_entire_binding(), l.brush_delta.as_entire_binding(), l.contact_meta_binding(16),
                ])
            });
            self.run_entry(encoder, Entry::DabBellyDemand, &group, &[meta_offset], suction_grid(chunk, count), Some((&self.contact_groups[chunk], demand_off)));
        }
        let belly_budget_g = self.cached(Entry::DabBellyBudget, 0, |l| l.bound(Entry::DabBellyBudget, &[
            l.brush_record.as_entire_binding(), l.brush_delta.as_entire_binding(), l.contact_meta_binding(16),
        ]));
        self.run_entry(encoder, Entry::DabBellyBudget, &belly_budget_g, &[meta_offset], [1, 1, 1], None);
        let contact_off = LIST_CONTACT * CONTACT_LIST_STRIDE + DISPATCH_BYTES as u64;
        for chunk in 0..chunks {
            let count = self.inject_list.counts[chunk];
            if count == 0 { continue; }
            let group = self.cached(Entry::Inject, chunk, |l| {
                let (current, spare) = (&l.atlas.fields[l.parity], &l.atlas.fields[1 - l.parity]);
                let words_spare = &l.atlas.fields[1 - l.word_parity].words;
                l.bound(Entry::Inject, &[
                    l.slots.as_entire_binding(), Self::contact_keys(&l.contact_groups[chunk], LIST_CONTACT), l.step_params.as_entire_binding(),
                    current.state.resource(), spare.pops.resource(), current.deposit.resource(), words_spare.resource(), l.atlas.link.resource(),
                    spare.state.resource(), spare.deposit.resource(), l.dab_packet_buf.as_entire_binding(),
                    l.atlas.flux_b.resource(), l.atlas.dry_cov.resource(), l.atlas.hold.resource(),
                    l.brush_record.as_entire_binding(), l.brush_delta.as_entire_binding(), l.contact_meta_binding(16),
                ])
            });
            self.run_entry(encoder, Entry::Inject, &group, &[meta_offset], suction_grid(chunk, count), Some((&self.contact_groups[chunk], contact_off)));
        }
        for chunk in 0..chunks {
            let count = self.inject_list.counts[chunk];
            if count == 0 { continue; }
            let group = self.cached(Entry::DabSync, chunk, |l| {
                let (current, spare) = (&l.atlas.fields[l.parity], &l.atlas.fields[1 - l.parity]);
                let (words_cur, words_spare) = (&l.atlas.fields[l.word_parity].words, &l.atlas.fields[1 - l.word_parity].words);
                l.bound(Entry::DabSync, &[
                    l.slots.as_entire_binding(), Self::contact_keys(&l.contact_groups[chunk], LIST_CONTACT), l.step_params.as_entire_binding(),
                    spare.state.resource(), current.pops.resource(), spare.deposit.resource(), words_cur.resource(),
                    l.atlas.link.resource(), spare.pops.resource(), words_spare.resource(), l.tile_flags.as_entire_binding(),
                    l.atlas.flux_b.resource(), l.pipelines.parity[l.parity].as_entire_binding(),
                    l.atlas.dry_cov.resource(), l.atlas.hold.resource(), current.deposit.resource(),
                ])
            });
            self.run_entry(encoder, Entry::DabSync, &group, &[], suction_grid(chunk, count), Some((&self.contact_groups[chunk], contact_off)));
        }
        let tip_budget_g = self.cached(Entry::DabTipBudget, 0, |l| l.bound(Entry::DabTipBudget, &[
            l.brush_record.as_entire_binding(), l.brush_delta.as_entire_binding(), l.contact_meta_binding(16),
        ]));
        self.run_entry(encoder, Entry::DabTipBudget, &tip_budget_g, &[meta_offset], [1, 1, 1], None);
        for chunk in 0..chunks {
            let count = self.inject_list.counts[chunk];
            if count == 0 { continue; }
            let group = self.cached(Entry::DabTip, chunk, |l| {
                let (current, spare) = (&l.atlas.fields[l.parity], &l.atlas.fields[1 - l.parity]);
                let (words_cur, words_spare) = (&l.atlas.fields[l.word_parity].words, &l.atlas.fields[1 - l.word_parity].words);
                l.bound(Entry::DabTip, &[
                    l.slots.as_entire_binding(), Self::contact_keys(&l.contact_groups[chunk], LIST_CONTACT), l.step_params.as_entire_binding(),
                    spare.state.resource(), spare.pops.resource(), spare.deposit.resource(), words_spare.resource(), l.atlas.link.resource(),
                    current.state.resource(), current.pops.resource(), current.deposit.resource(), words_cur.resource(),
                    l.dab_packet_buf.as_entire_binding(), l.atlas.flux_b.resource(), l.brush_record.as_entire_binding(),
                    l.brush_delta.as_entire_binding(), l.contact_meta_binding(16),
                ])
            });
            self.run_entry(encoder, Entry::DabTip, &group, &[meta_offset], suction_grid(chunk, count), Some((&self.contact_groups[chunk], contact_off)));
        }
        let commit_g = self.cached(Entry::DabCommitBrush, 0, |l| l.bound(Entry::DabCommitBrush, &[
            l.brush_record.as_entire_binding(), l.brush_delta.as_entire_binding(), l.contact_meta_binding(16),
        ]));
        self.run_entry(encoder, Entry::DabCommitBrush, &commit_g, &[meta_offset], [1, 1, 1], None);
    }

    fn shear_fwd_group(&mut self) -> wgpu::BindGroup {
        self.cached(Entry::ShearFwd, 0, |l| {
            let (current, spare) = (&l.atlas.fields[l.parity], &l.atlas.fields[1 - l.parity]);
            l.bound(Entry::ShearFwd, &[
                l.slots.as_entire_binding(), Self::contact_keys(&l.disp_state, DISP_SHEAR_LIST), l.step_params.as_entire_binding(),
                current.state.resource(), l.atlas.link.resource(), spare.state.resource(), l.atlas.flux_a.resource(),
                l.disp_mask_ro(),
            ])
        })
    }

    fn shear_mc_group(&mut self) -> wgpu::BindGroup {
        self.cached(Entry::ShearMc, 0, |l| {
            let (current, spare) = (&l.atlas.fields[l.parity], &l.atlas.fields[1 - l.parity]);
            l.bound(Entry::ShearMc, &[
                l.slots.as_entire_binding(), Self::contact_keys(&l.disp_state, DISP_SHEAR_LIST), l.step_params.as_entire_binding(),
                current.state.resource(), spare.state.resource(), l.atlas.link.resource(),
                l.atlas.flux_a.resource(), l.atlas.flux_b.resource(), l.disp_mask_ro(),
            ])
        })
    }

    fn shear_sum_group(&mut self, chunk: usize) -> wgpu::BindGroup {
        self.cached(Entry::ShearSumTiles, chunk, |l| {
            let (current, spare) = (&l.atlas.fields[l.parity], &l.atlas.fields[1 - l.parity]);
            l.bound(Entry::ShearSumTiles, &[
                l.inject_list.buffers[chunk].as_entire_binding(), current.state.resource(), spare.state.resource(), l.atlas.flux_b.resource(),
                l.contact_meta_binding(16), l.coarse.tile_sums().as_entire_binding(), l.disp_mask_ro(),
            ])
        })
    }

    fn shear_scales_group(&mut self) -> wgpu::BindGroup {
        self.cached(Entry::ShearScales, 0, |l| l.bound(Entry::ShearScales, &[
            l.contact_meta_binding(16), l.coarse.tile_sums().as_entire_binding(),
        ]))
    }

    fn shear_apply_group(&mut self) -> wgpu::BindGroup {
        self.cached(Entry::ShearApply, 0, |l| {
            let (current, spare) = (&l.atlas.fields[l.parity], &l.atlas.fields[1 - l.parity]);
            l.bound(Entry::ShearApply, &[
                l.slots.as_entire_binding(), Self::contact_keys(&l.disp_state, DISP_SHEAR_LIST), spare.state.resource(),
                current.state.resource(), l.atlas.flux_b.resource(), l.coarse.tile_sums().as_entire_binding(),
            ])
        })
    }

    fn displace_hair_single(&mut self, encoder: &mut CommandEncoder, total_touched: u32, meta_offset: u32, bounds: Option<&IndirectBounds>) {
        let side = self.pitch().slot_cells();
        let shear_off = DISP_SHEAR_LIST * CONTACT_LIST_STRIDE + DISPATCH_BYTES as u64;
        let shear_grid = bounds.map_or([side / 8, side / 8, total_touched], |b| [1, 1, b.total_contact]);
        let fwd_g = self.shear_fwd_group();
        self.run_entry(encoder, Entry::ShearFwd, &fwd_g, &[], shear_grid, Some((&self.disp_state, shear_off)));
        let mc_g = self.shear_mc_group();
        self.run_entry(encoder, Entry::ShearMc, &mc_g, &[], shear_grid, Some((&self.disp_state, shear_off)));
        let sum_g = self.shear_sum_group(0);
        self.run_entry(encoder, Entry::ShearSumTiles, &sum_g, &[meta_offset], [1, 1, total_touched], Some((&self.disp_state, DISP_SHEAR_SUM_OFFSET)));
        let scale_g = self.shear_scales_group();
        self.run_entry(encoder, Entry::ShearScales, &scale_g, &[meta_offset], [1, 1, 1], Some((&self.disp_state, DISP_SHEAR_SCALES_OFFSET)));
        let apply_g = self.shear_apply_group();
        self.run_entry(encoder, Entry::ShearApply, &apply_g, &[], shear_grid, Some((&self.disp_state, shear_off)));
    }

    fn displace_hair(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads, total_touched: u32, bounds: Option<&IndirectBounds>) -> Result<(), GpuRasterError> {
        let side = self.pitch().slot_cells();
        let shear_off = DISP_SHEAR_LIST * CONTACT_LIST_STRIDE + DISPATCH_BYTES as u64;
        let chunks = self.inject_list.counts.len();
        let span_wide = self.span_wide_disp(total_touched);
        let need_compact = !span_wide && chunks > 0;
        let compact_slots = if need_compact { 1 + usize::from(chunks > 1) } else { 0 };
        let sum_slots = if chunks == 1 { 1 } else { chunks + 1 };
        let total_slots = compact_slots + sum_slots;
        let (base_offset, prologue) = self.reserve_contact_meta(encoder, total_slots);
        let commands = if prologue { encoder.prologue() } else { &mut **encoder };
        let last_count = self.inject_list.counts.last().copied().unwrap_or(0);
        let mut compact_offs = (0u32, 0u32);
        let mut sum_base = base_offset as u32;
        let mut scale_off = base_offset as u32;
        uploads.write_mapped(commands, &self.contact_meta, base_offset, total_slots as u64 * CONTACT_META_STRIDE, |mapped| {
            let mut cursor = 0usize;
            if need_compact {
                let first_c = (base_offset + cursor as u64 * CONTACT_META_STRIDE) as u32;
                let full_count = if chunks > 1 { CONTACT_TILES as u32 } else { last_count };
                Self::write_meta_slot(mapped, cursor, [full_count, 0, 0, 0]);
                cursor += 1;
                let last_c = if chunks > 1 {
                    let off = (base_offset + cursor as u64 * CONTACT_META_STRIDE) as u32;
                    Self::write_meta_slot(mapped, cursor, [last_count, 0, 0, 0]);
                    cursor += 1;
                    off
                } else {
                    first_c
                };
                compact_offs = (first_c, last_c);
            }
            sum_base = (base_offset + cursor as u64 * CONTACT_META_STRIDE) as u32;
            if chunks == 1 {
                Self::write_meta_slot(mapped, cursor, [0, total_touched, 0, 0]);
                scale_off = sum_base;
            } else {
                let mut tile_offset = 0u32;
                for &count in &self.inject_list.counts {
                    Self::write_meta_slot(mapped, cursor, [tile_offset, total_touched, 0, 0]);
                    cursor += 1;
                    tile_offset += count;
                }
                scale_off = (base_offset + cursor as u64 * CONTACT_META_STRIDE) as u32;
                Self::write_meta_slot(mapped, cursor, [0, total_touched, 0, 0]);
            }
        })?;
        let fwd_g = self.shear_fwd_group();
        let mc_g = self.shear_mc_group();
        let shear_total = bounds.map_or([side / 8, side / 8, total_touched], |b| [1, 1, b.total_contact]);
        let shear_chunk = |chunk: usize, count: u32| {
            bounds.and_then(|b| b.chunks.get(chunk)).map_or([side / 8, side / 8, count], |c| [1, 1, c.contact])
        };
        if span_wide {
            self.run_entry(encoder, Entry::ShearFwd, &fwd_g, &[], shear_total, Some((&self.disp_state, shear_off)));
            self.run_entry(encoder, Entry::ShearMc, &mc_g, &[], shear_total, Some((&self.disp_state, shear_off)));
        } else {
            for chunk in 0..chunks {
                let count = self.inject_list.counts[chunk];
                if count == 0 { continue; }
                let c_off = if chunk + 1 == chunks { compact_offs.1 } else { compact_offs.0 };
                self.compact_disp_chunk(encoder, chunk, c_off);
                self.run_entry(encoder, Entry::ShearFwd, &fwd_g, &[], shear_chunk(chunk, count), Some((&self.disp_state, shear_off)));
            }
            for chunk in 0..chunks {
                let count = self.inject_list.counts[chunk];
                if count == 0 { continue; }
                let c_off = if chunk + 1 == chunks { compact_offs.1 } else { compact_offs.0 };
                self.compact_disp_chunk(encoder, chunk, c_off);
                self.run_entry(encoder, Entry::ShearMc, &mc_g, &[], shear_chunk(chunk, count), Some((&self.disp_state, shear_off)));
            }
        }
        if chunks == 1 {
            let sum_g = self.shear_sum_group(0);
            self.run_entry(encoder, Entry::ShearSumTiles, &sum_g, &[sum_base], [1, 1, total_touched], Some((&self.disp_state, DISP_SHEAR_SUM_OFFSET)));
        } else {
            for chunk in 0..chunks {
                let count = self.inject_list.counts[chunk];
                if count == 0 { continue; }
                let sum_g = self.shear_sum_group(chunk);
                let off = sum_base + chunk as u32 * CONTACT_META_STRIDE as u32;
                self.run_entry(encoder, Entry::ShearSumTiles, &sum_g, &[off], [1, 1, count], None);
            }
        }
        let scale_g = self.shear_scales_group();
        self.run_entry(encoder, Entry::ShearScales, &scale_g, &[scale_off], [1, 1, 1], Some((&self.disp_state, DISP_SHEAR_SCALES_OFFSET)));
        let apply_g = self.shear_apply_group();
        if span_wide {
            self.run_entry(encoder, Entry::ShearApply, &apply_g, &[], shear_total, Some((&self.disp_state, shear_off)));
        } else {
            for chunk in 0..chunks {
                let count = self.inject_list.counts[chunk];
                if count == 0 { continue; }
                let c_off = if chunk + 1 == chunks { compact_offs.1 } else { compact_offs.0 };
                self.compact_disp_chunk(encoder, chunk, c_off);
                self.run_entry(encoder, Entry::ShearApply, &apply_g, &[], shear_chunk(chunk, count), Some((&self.disp_state, shear_off)));
            }
        }
        Ok(())
    }

    fn displace_ridge_with(&mut self, encoder: &mut CommandEncoder, meta_offset: u32, compact_offs: Option<(u32, u32)>, bounds: Option<&IndirectBounds>) -> Result<(), GpuRasterError> {
        let total_touched: u32 = self.inject_list.counts.iter().sum();
        let side = self.pitch().slot_cells();
        let ridge_off = DISP_RIDGE_LIST * CONTACT_LIST_STRIDE + DISPATCH_BYTES as u64;
        let ridge_g = self.cached(Entry::DabRidge, 0, |l| {
            let (current, spare) = (&l.atlas.fields[l.parity], &l.atlas.fields[1 - l.parity]);
            l.bound(Entry::DabRidge, &[
                l.slots.as_entire_binding(), Self::contact_keys(&l.disp_state, DISP_RIDGE_LIST), current.state.resource(), current.pops.resource(),
                current.deposit.resource(), l.atlas.link.resource(), l.atlas.act_r32.resource(),
                l.atlas.flux_b.resource(), spare.pops.resource(), spare.deposit.resource(), l.tile_flags.as_entire_binding(),
                l.dab_packet_buf.as_entire_binding(), l.contact_meta_binding(16), l.disp_mask_ro(),
            ])
        });
        let publish_g = self.cached(Entry::PublishRidge, 0, |l| {
            let (current, spare) = (&l.atlas.fields[l.parity], &l.atlas.fields[1 - l.parity]);
            l.bound(Entry::PublishRidge, &[
                l.slots.as_entire_binding(), Self::contact_keys(&l.disp_state, DISP_RIDGE_LIST), l.atlas.flux_b.resource(),
                spare.pops.resource(), spare.deposit.resource(), current.state.resource(), current.pops.resource(), current.deposit.resource(),
            ])
        });
        if self.span_wide_disp(total_touched) {
            if total_touched == 0 { return Ok(()); }
            let ridge_total = bounds.map_or([side / 8, side / 8, total_touched], |b| [1, 1, b.total_ridge]);
            self.run_entry(encoder, Entry::DabRidge, &ridge_g, &[meta_offset], ridge_total, Some((&self.disp_state, ridge_off)));
            self.run_entry(encoder, Entry::PublishRidge, &publish_g, &[], ridge_total, Some((&self.disp_state, ridge_off)));
        } else {
            let (first_c, last_c) = compact_offs.unwrap();
            let chunks = self.inject_list.counts.len();
            let ridge_chunk = |chunk: usize, count: u32| {
                bounds.and_then(|b| b.chunks.get(chunk)).map_or([side / 8, side / 8, count], |c| [1, 1, c.ridge])
            };
            for chunk in 0..chunks {
                let count = self.inject_list.counts[chunk];
                if count == 0 { continue; }
                let c_off = if chunk + 1 == chunks { last_c } else { first_c };
                self.compact_disp_chunk(encoder, chunk, c_off);
                self.run_entry(encoder, Entry::DabRidge, &ridge_g, &[meta_offset], ridge_chunk(chunk, count), Some((&self.disp_state, ridge_off)));
            }
            for chunk in 0..chunks {
                let count = self.inject_list.counts[chunk];
                if count == 0 { continue; }
                let c_off = if chunk + 1 == chunks { last_c } else { first_c };
                self.compact_disp_chunk(encoder, chunk, c_off);
                self.run_entry(encoder, Entry::PublishRidge, &publish_g, &[], ridge_chunk(chunk, count), Some((&self.disp_state, ridge_off)));
            }
        }
        Ok(())
    }

    fn publish_contact(&self, encoder: &mut CommandEncoder) {
        let side = self.pitch().slot_cells();
        let (current, spare) = (&self.atlas.fields[self.parity], &self.atlas.fields[1 - self.parity]);
        for (list, count) in self.inject_list.chunks() {
            self.dispatch(encoder, Entry::PublishContact, &[
                self.slots.as_entire_binding(), list.as_entire_binding(), self.atlas.flux_b.resource(), spare.pops.resource(), spare.deposit.resource(),
                current.state.resource(), current.pops.resource(), current.deposit.resource(),
            ], [side / 8, side / 8, count]);
        }
    }

    pub(crate) fn refresh_brush_opening(&mut self, encoder: &mut CommandEncoder, mask: u8) -> Result<(), GpuRasterError> {
        self.update_brushes(encoder, mask, false)
    }

    pub(crate) fn settle_brushes(&mut self, encoder: &mut CommandEncoder, mask: u8) -> Result<(), GpuRasterError> {
        self.update_brushes(encoder, mask, true)
    }

    fn update_brushes(&mut self, encoder: &mut CommandEncoder, mask: u8, feed: bool) -> Result<(), GpuRasterError> {
        let active = self.brush_dirty_mask & mask;
        if active == 0 { return Ok(()); }
        let key = (Entry::SettleBrush, 0, usize::from(!feed), usize::from(active));
        let group = if let Some(group) = self.groups.get(&key) { group.clone() } else {
            let meta = self.dab_meta([u32::from(active), u32::from(!feed), 0, 0])?;
            let created = self.bound(Entry::SettleBrush, &[
                self.brush_record.as_entire_binding(), meta.as_entire_binding(),
            ]);
            self.groups.insert(key, created.clone());
            created
        };
        self.run_offset(encoder, Entry::SettleBrush, &[&group], &[0], [1, 1, 1]);
        if feed { self.brush_dirty_mask &= !active; }
        Ok(())
    }

    pub(crate) fn apply_bead(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads, bead: &wet::LastPatch, dwell_factor: f32, brush_slot: u32) -> Result<(), GpuRasterError> {
        self.prepare(encoder, uploads)?;
        self.settle_brushes(encoder, 1u8 << brush_slot)?;
        if dwell_factor <= 0.0 || bead.reach <= 0.0 { return Ok(()); }
        let pitch = self.pitch();
        let side = pitch.slot_cells();
        let doc_w = self.extent[0].div_ceil(pitch.cell_pixels()).max(1) as i32;
        let doc_h = self.extent[1].div_ceil(pitch.cell_pixels()).max(1) as i32;
        let mut x0 = (bead.centre[0] - bead.reach).floor().max(0.0) as i32;
        let mut y0 = (bead.centre[1] - bead.reach).floor().max(0.0) as i32;
        let mut x1 = (bead.centre[0] + bead.reach).ceil().min((doc_w - 1) as f32) as i32;
        let mut y1 = (bead.centre[1] + bead.reach).ceil().min((doc_h - 1) as f32) as i32;
        if x1 < x0 || y1 < y0 { return Ok(()); }
        let tx0 = (x0 / side as i32).max(0) as u32;
        let ty0 = (y0 / side as i32).max(0) as u32;
        let tx1 = (x1 / side as i32).max(0) as u32;
        let ty1 = (y1 / side as i32).max(0) as u32;
        let mut entries: Vec<([u32; 2], u32)> = Vec::new();
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                if let Some(slot) = self.slot([tx, ty]) {
                    entries.push(([tx, ty], slot));
                }
            }
        }
        if entries.is_empty() { return Ok(()); }
        if entries.len() > 16 {
            entries.sort_by(|a, b| {
                let da = ((a.0[0] as f32 + 0.5) * side as f32 - bead.centre[0]).hypot((a.0[1] as f32 + 0.5) * side as f32 - bead.centre[1]);
                let db = ((b.0[0] as f32 + 0.5) * side as f32 - bead.centre[0]).hypot((b.0[1] as f32 + 0.5) * side as f32 - bead.centre[1]);
                da.total_cmp(&db)
            });
            entries.truncate(16);
            let min_tx = entries.iter().map(|e| e.0[0]).min().unwrap() as i32 * side as i32;
            let min_ty = entries.iter().map(|e| e.0[1]).min().unwrap() as i32 * side as i32;
            let max_tx = (entries.iter().map(|e| e.0[0]).max().unwrap() as i32 + 1) * side as i32 - 1;
            let max_ty = (entries.iter().map(|e| e.0[1]).max().unwrap() as i32 + 1) * side as i32 - 1;
            x0 = x0.max(min_tx);
            y0 = y0.max(min_ty);
            x1 = x1.min(max_tx);
            y1 = y1.min(max_ty);
        }
        let tile_slots: Vec<u32> = entries.iter().map(|&(_, slot)| slot).collect();
        for &slot in &tile_slots {
            self.dryness.inked[slot as usize] = self.dryness.steps;
            self.dryness.still[slot as usize] = false;
            self.dryness.mirrored[slot as usize] = false;
        }
        let mut offsets = [0u32; 16];
        let mut groups = [0u32; 2];
        for (i, &(tile, _)) in entries.iter().enumerate() {
            for axis in 0..2 {
                let origin = (tile[axis] * side) as i32;
                let lo = ([x0, y0][axis] - origin).clamp(0, side as i32);
                let hi = ([x1, y1][axis] - origin + 1).clamp(0, side as i32);
                groups[axis] = groups[axis].max(((hi - lo).max(0) as u32).div_ceil(8));
                offsets[i] |= (lo as u32) << (axis * 8);
            }
        }
        if groups.contains(&0) { return Ok(()); }
        let mut bead_bytes = Vec::with_capacity(368);
        for v in [
            bead.centre[0], bead.centre[1], bead.reach, brush_slot as f32,
            bead.bend[0], bead.bend[1], bead.speed, bead.pressure,
            dwell_factor, bead.absorbance[0], bead.absorbance[1], bead.absorbance[2],
            bead.axis[0], bead.axis[1], bead.width, bead.length,
            bead.elong, groups[0] as f32, groups[1] as f32, 0.,
        ] {
            bead_bytes.extend_from_slice(&v.to_le_bytes());
        }
        for v in [x0, y0, x1, y1] { bead_bytes.extend_from_slice(&v.to_le_bytes()); }
        for v in [doc_w as u32, doc_h as u32, u32::from(self.selected), entries.len() as u32] {
            bead_bytes.extend_from_slice(&v.to_le_bytes());
        }
        for (i, offset) in offsets.into_iter().enumerate() {
            let entry = entries.get(i).map_or([0, 0, MISSING, 0], |&(t, s)| [t[0], t[1], s, offset]);
            for v in entry { bead_bytes.extend_from_slice(&v.to_le_bytes()); }
        }
        let bead_buf = crate::initialized_buffer(&self.device, &wgpu::util::BufferInitDescriptor {
            label: Some("Watercolor bead params"), contents: &bead_bytes, usage: wgpu::BufferUsages::UNIFORM,
        })?;
        let meta_offset = self.write_contact_meta_words(encoder, uploads, [brush_slot, 0, 0, 0])?;
        self.write_inject_list(encoder, uploads, &tile_slots)?;
        let (current, spare) = (&self.atlas.fields[self.parity], &self.atlas.fields[1 - self.parity]);
        let list = &self.inject_list.buffers[0];
        let count = self.inject_list.counts[0];
        let group_grid = [groups[0], groups[1], count];
        self.dispatch(encoder, Entry::BeadSamples, &[
            current.state.resource(), self.atlas.link.resource(), self.atlas.flux_a.resource(), self.atlas.flux_b.resource(),
            self.brush_record.as_entire_binding(), bead_buf.as_entire_binding(),
        ], group_grid);
        self.dispatch(encoder, Entry::BeadSolve, &[
            self.atlas.flux_b.resource(), self.brush_record.as_entire_binding(), bead_buf.as_entire_binding(), self.bead_result.as_entire_binding(),
        ], [1, 1, 1]);
        if bead.bend != [0.; 2] {
            let weights = self.bound(Entry::BeadWeights, &[
                self.atlas.flux_a.resource(), self.atlas.flux_b.resource(), bead_buf.as_entire_binding(), self.bead_result.as_entire_binding(),
            ]);
            let bisect = self.bound(Entry::BeadBisect, &[
                self.atlas.flux_b.resource(), bead_buf.as_entire_binding(), self.bead_result.as_entire_binding(),
            ]);
            for _ in 0..24 {
                self.run(encoder, Entry::BeadWeights, &[&weights], group_grid);
                self.run(encoder, Entry::BeadBisect, &[&bisect], [1, 1, 1]);
            }
        }
        self.dispatch(encoder, Entry::BeadApply, &[
            self.slots.as_entire_binding(), list.as_entire_binding(),
            current.state.resource(), current.pops.resource(), current.deposit.resource(), self.atlas.link.resource(),
            self.atlas.flux_b.resource(), spare.pops.resource(), spare.deposit.resource(),
            self.tile_flags.as_entire_binding(), self.pipelines.parity[self.parity].as_entire_binding(),
            self.brush_record.as_entire_binding(), self.brush_delta.as_entire_binding(),
            bead_buf.as_entire_binding(), self.bead_result.as_entire_binding(),
        ], [side / 8, side / 8, count]);
        self.publish_contact(encoder);
        let debit_g = self.cached(Entry::BeadDebit, 0, |l| l.bound(Entry::BeadDebit, &[
            l.brush_record.as_entire_binding(), l.brush_delta.as_entire_binding(), l.contact_meta_binding(16),
        ]));
        self.run_entry(encoder, Entry::BeadDebit, &debit_g, &[meta_offset], [1, 1, 1], None);
        self.reach_needs_water = true;
        Ok(())
    }

    fn touched(&self, dabs: &[Dab], margin_cells: f32) -> Vec<u32> {
        wet::dab_support_tiles(dabs, margin_cells, 0.0, true, wet::tile_grid(self.extent))
            .into_iter().filter_map(|tile| self.slot(tile)).collect()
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

    pub(crate) fn step_lattice(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads, tick: Tick) -> Result<(), GpuRasterError> {
        self.prepare(encoder, uploads)?;
        self.settle_brushes(encoder, u8::MAX)?;
        if self.tiles.is_empty() { return Ok(()); }
        if self.step_params_dirty {
            let params = Params { evaporation: self.evaporation, ..Params::default() };
            uploads.write(encoder, &self.step_params, &params.bytes(self.extent, self.grain))?;
            self.step_params_dirty = false;
        }
        let pitch = self.pitch();
        let side = pitch.slot_cells();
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
            self.run(encoder, Entry::TopoUpdate, &[&topo_g], [side / 8, side / 8, count]);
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
                self.run(encoder, Entry::Grow, &[&group, &self.selection], [side / 16, side / 16, count]);
            }
        }
        for chunk in 0..self.resident.counts.len() {
            let count = self.resident.counts[chunk];
            let flux_g = self.cached(Entry::FluxLbm, chunk, |layer| {
                let fields = &layer.atlas.fields;
                layer.bound(Entry::FluxLbm, &[
                    layer.slots.as_entire_binding(), layer.resident.buffers[chunk].as_entire_binding(), layer.step_params.as_entire_binding(),
                    fields[input].state.resource(), fields[input].pops.resource(), layer.atlas.link.resource(), fields[output].pops.resource(),
                    layer.tile_flags.as_entire_binding(), layer.atlas.flux_a.resource(), layer.atlas.flux_b.resource(),
                    layer.pipelines.parity[input].as_entire_binding(), layer.atlas.hold.resource(),
                ])
            });
            self.run(encoder, Entry::FluxLbm, &[&flux_g], [side / 8, side / 8, count]);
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
            self.run(encoder, Entry::Settle, &[&settle_g], [side / 8, side / 8, count]);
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
        if self.hold_dirty {
            self.hold_dirty = false;
            let p_groups = pitch.pitch().div_ceil(8);
            for chunk in 0..self.resident.counts.len() {
                let count = self.resident.counts[chunk];
                let key = (Entry::ClearHold, 0, 0, chunk);
                let clear_g = self.groups.get(&key).cloned().unwrap_or_else(|| {
                    let created = self.bound(Entry::ClearHold, &[self.resident.buffers[chunk].as_entire_binding(), self.atlas.hold.resource()]);
                    self.groups.insert(key, created.clone());
                    created
                });
                self.run(encoder, Entry::ClearHold, &[&clear_g], [p_groups, p_groups, count]);
            }
        }
        if tick.grow { self.word_parity = 1 - self.word_parity; }
        self.parity = output;
        self.reach_needs_water = false;
        self.dryness.steps += 1;
        Ok(())
    }

    pub(crate) fn step(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads, tick: Tick) -> Result<(), GpuRasterError> {
        self.step_coarse(encoder, uploads)?;
        self.step_lattice(encoder, uploads, tick)
    }

    #[cfg(test)]
    pub(crate) fn step_lattice_with_look(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads, tick: Tick, look: StepLook) -> Result<(), GpuRasterError> {
        if look == StepLook::default() {
            return self.step_lattice(encoder, uploads, tick);
        }
        let params = Params { evaporation: self.evaporation, relift: look.rewet_lift * DEFAULT_RELIFT, pin: look.pin, finish: Finish::default() };
        uploads.write(encoder, &self.step_params, &params.bytes(self.extent, self.grain))?;
        self.step_params_dirty = false;
        let result = self.step_lattice(encoder, uploads, tick);
        self.step_params_dirty = true;
        result
    }

    #[cfg(test)]
    pub(crate) fn step_with_look(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads, tick: Tick, look: StepLook) -> Result<(), GpuRasterError> {
        self.step_coarse(encoder, uploads)?;
        self.step_lattice_with_look(encoder, uploads, tick, look)
    }

    #[cfg(test)]
    pub(crate) fn prepare_reach(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads, tiles: &[[u32; 2]]) -> Result<(), GpuRasterError> {
        self.prepare_bake(encoder, uploads, tiles, Finish::default(), |_| crate::PixelRect::full([TILE_PIXELS; 2]))
    }

    pub(crate) fn prepare_bake(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads, tiles: &[[u32; 2]], finish: Finish, region: impl Fn([u32; 2]) -> crate::PixelRect) -> Result<(), GpuRasterError> {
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
        let packed_prep = self.pitch() == CellPitch::Coarse && finish.mode != 2.0;
        let bake_prep = if packed_prep {
            self.cached(Entry::BakePrepCoarse, 0, |layer| {
                let fields = &layer.atlas.fields[layer.parity];
                let list = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &layer.reach_slots, offset: 0, size: wgpu::BufferSize::new(BAKE_META_SIZE),
                });
                let prep_r = &layer.prep_coarse.as_ref().unwrap()[0];
                layer.bound(Entry::BakePrepCoarse, &[
                    layer.step_params.as_entire_binding(), fields.state.resource(), fields.deposit.resource(), layer.atlas.link.resource(),
                    layer.atlas.reach.resource(), layer.atlas.dry_cov.resource(),
                    wgpu::BindingResource::TextureView(&layer.paper), wgpu::BindingResource::Sampler(&layer.pipelines.sampler),
                    list, layer.prep[0].resource(), layer.prep[1].resource(), prep_r.resource(),
                ])
            })
        } else {
            self.cached(Entry::BakePrep, 0, |layer| {
                let fields = &layer.atlas.fields[layer.parity];
                let list = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &layer.reach_slots, offset: 0, size: wgpu::BufferSize::new(BAKE_META_SIZE),
                });
                layer.bound(Entry::BakePrep, &[
                    layer.step_params.as_entire_binding(), fields.state.resource(), fields.deposit.resource(), layer.atlas.link.resource(),
                    layer.atlas.reach.resource(), layer.atlas.dry_cov.resource(),
                    wgpu::BindingResource::TextureView(&layer.paper), wgpu::BindingResource::Sampler(&layer.pipelines.sampler),
                    list, layer.prep[0].resource(), layer.prep[1].resource(),
                ])
            })
        };
        let bake_subcells = packed_prep.then(|| self.cached(Entry::BakeSubcells, 0, |layer| {
            let list = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &layer.reach_slots, offset: 0, size: wgpu::BufferSize::new(BAKE_META_SIZE),
            });
            let prep_sub = &layer.prep_coarse.as_ref().unwrap()[1];
            layer.bound(Entry::BakeSubcells, &[
                layer.step_params.as_entire_binding(), layer.atlas.fields[layer.word_parity].words.resource(),
                layer.atlas.dry_cov.resource(), list, prep_sub.resource(),
            ])
        }));
        for chunk in slots.chunks(BAKE_BATCH) {
            let wrapped = self.reach_cursor >= REACH_CHUNKS;
            let slot_idx = if wrapped { self.reach_cursor % REACH_CHUNKS } else { self.reach_cursor };
            self.reach_cursor += 1;
            let offset = slot_idx as u64 * REACH_STRIDE;
            let commands = if wrapped { &mut **encoder } else { encoder.prologue() };
            let count = chunk.len() as u32;
            let mut packed = [0u32; (BAKE_META_SIZE / 4) as usize];
            self.prep_slots.fill(MISSING);
            self.prep_bounds.fill(crate::PixelRect::EMPTY);
            self.prep_packed = packed_prep;
            for (i, &(slot, tile)) in chunk.iter().enumerate() {
                self.prep_slots[i] = slot;
                packed[i * 4] = slot;
                packed[i * 4 + 1] = tile[0];
                packed[i * 4 + 2] = tile[1];
                let bounds = region(tile);
                self.prep_bounds[i] = bounds;
                packed[i * 4 + 3] = self.slot_present[slot as usize];
                packed[52 + i] = (bounds.min_x() / 16) | ((bounds.min_y() / 16) << 8)
                    | ((bounds.max_x() / 16) << 16) | ((bounds.max_y() / 16) << 24);
            }
            packed[48] = count;
            packed[49] = u32::from(self.reach_needs_water);
            uploads.write_mapped(commands, &self.reach_slots, offset, BAKE_META_SIZE, |mapped| crate::vector::fill_words(mapped, 0, packed.into_iter()))?;
            let pitch = self.pitch();
            let p_groups = pitch.pitch().div_ceil(8);
            let dyn_offset = [offset as u32];
            self.run_offset(encoder, Entry::ReachH, &[&reach_h], &dyn_offset, [p_groups, pitch.reach_rows().div_ceil(8), count]);
            self.run_offset(encoder, Entry::ReachV, &[&reach_v], &dyn_offset, [p_groups, p_groups, count]);
            self.run_offset(encoder, Entry::ClearReachDirty, &[&clear_reach], &dyn_offset, [1, 1, 1]);
            self.run_offset(encoder, if packed_prep { Entry::BakePrepCoarse } else { Entry::BakePrep }, &[&bake_prep], &dyn_offset, [p_groups, p_groups, count]);
            if let Some(subcells) = &bake_subcells {
                self.run_offset(encoder, Entry::BakeSubcells, &[subcells], &dyn_offset, [p_groups, p_groups, count]);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn bake_prepared(&mut self, encoder: &mut CommandEncoder, tile: [u32; 2], base: Option<&wgpu::TextureView>, out: &wgpu::TextureView, finish: Finish) -> Result<(), GpuRasterError> {
        self.bake_region(encoder, tile, base, out, finish, crate::PixelRect::full([TILE_PIXELS; 2]))
    }

    pub(crate) fn bake_region(&mut self, encoder: &mut CommandEncoder, tile: [u32; 2], base: Option<&wgpu::TextureView>, out: &wgpu::TextureView, finish: Finish, bounds: crate::PixelRect) -> Result<(), GpuRasterError> {
        let packed = self.pitch() == CellPitch::Coarse && finish.mode != 2.0;
        self.bake_region_with(encoder, BakeRequest { tile, base, out, finish, bounds, packed })
    }

    #[cfg(test)]
    pub(crate) fn bake_region_direct(&mut self, encoder: &mut CommandEncoder, tile: [u32; 2], base: Option<&wgpu::TextureView>, out: &wgpu::TextureView, finish: Finish, bounds: crate::PixelRect) -> Result<(), GpuRasterError> {
        self.bake_region_with(encoder, BakeRequest { tile, base, out, finish, bounds, packed: false })
    }

    fn bake_region_with(&mut self, encoder: &mut CommandEncoder, req: BakeRequest<'_>) -> Result<(), GpuRasterError> {
        let BakeRequest { tile, base, out, finish, bounds, packed } = req;
        if bounds.is_empty() { return Ok(()); }
        let Some(slot) = self.slot(tile) else { return Ok(()) };
        let batch_idx = self.prep_slots.iter().position(|&s| s == slot).ok_or(GpuRasterError::Invariant("a baked tile was not prepared in the current batch"))?;
        if self.prep_bounds[batch_idx] != bounds {
            return Err(GpuRasterError::Invariant("a baked tile bounds mismatch its prepared rectangle"));
        }
        if packed && !self.prep_packed {
            return Err(GpuRasterError::Invariant("a packed bake was not prepared in packed mode"));
        }
        if self.finished.as_ref().is_none_or(|(finished, _)| *finished != finish) {
            self.finished = Some((finish, self.params(Params { finish, ..Default::default() })?));
            self.groups.retain(|&(entry, ..), _| !matches!(entry, Entry::BakeSample | Entry::BakeSamplePacked));
        }
        let (entry, fields) = if packed {
            let group = self.cached(Entry::BakeSamplePacked, 0, |layer| {
                let idx_res = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &layer.pipelines.batch_indices, offset: 0, size: wgpu::BufferSize::new(16),
                });
                let [prep_r, prep_sub] = layer.prep_coarse.as_ref().unwrap();
                layer.bound(Entry::BakeSamplePacked, &[
                    layer.finished.as_ref().unwrap().1.as_entire_binding(),
                    layer.prep[0].resource(), layer.prep[1].resource(), prep_r.resource(), prep_sub.resource(),
                    wgpu::BindingResource::Sampler(&layer.pipelines.linear_clamp), idx_res,
                    wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &layer.reach_slots, offset: 0, size: wgpu::BufferSize::new(BAKE_META_SIZE) }),
                    wgpu::BindingResource::TextureView(&layer.paper), wgpu::BindingResource::Sampler(&layer.pipelines.sampler),
                ])
            });
            (Entry::BakeSamplePacked, group)
        } else {
            let group = self.cached(Entry::BakeSample, 0, |layer| {
                let idx_res = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &layer.pipelines.batch_indices, offset: 0, size: wgpu::BufferSize::new(16),
                });
                layer.bound(Entry::BakeSample, &[
                    layer.finished.as_ref().unwrap().1.as_entire_binding(), layer.atlas.fields[layer.word_parity].words.resource(),
                    layer.atlas.paper.resource(), layer.atlas.reach.resource(), layer.prep[0].resource(), layer.prep[1].resource(),
                    wgpu::BindingResource::Sampler(&layer.pipelines.linear_clamp), idx_res, layer.atlas.dry_cov.resource(),
                    wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &layer.reach_slots, offset: 0, size: wgpu::BufferSize::new(BAKE_META_SIZE) }),
                    wgpu::BindingResource::TextureView(&layer.paper), wgpu::BindingResource::Sampler(&layer.pipelines.sampler),
                ])
            });
            (Entry::BakeSample, group)
        };
        let generation = self.generations[slot as usize];
        if self.pages.get(&slot).is_none_or(|page| page.generation != generation || page.base.as_ref() != base || page.out != *out) {
            let index = crate::initialized_buffer(&self.device, &wgpu::util::BufferInitDescriptor { label: Some("Watercolor baked slot"),
                contents: &[slot, u32::from(base.is_some()), tile[0], tile[1]].map(u32::to_le_bytes).concat(), usage: wgpu::BufferUsages::UNIFORM })?;
            let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Watercolor page"),
                layout: &self.pipelines.page,
                entries: &[
                    wgpu::BindGroupEntry { binding: Binding::Base as u32, resource: wgpu::BindingResource::TextureView(base.unwrap_or(&self.paper)) },
                    wgpu::BindGroupEntry { binding: Binding::PaintOut as u32, resource: wgpu::BindingResource::TextureView(out) },
                    wgpu::BindGroupEntry { binding: Binding::Baked as u32, resource: index.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: self.selection_buf.as_entire_binding() },
                ],
            });
            self.pages.insert(slot, Page { generation, base: base.cloned(), out: out.clone(), group });
        }
        let batch = (self.reach_cursor - 1) % REACH_CHUNKS;
        let dyn_offset = [batch as u32 * REACH_STRIDE as u32, batch_idx as u32 * REACH_STRIDE as u32];
        self.run_offset(encoder, entry, &[&fields, &self.pages[&slot].group], &dyn_offset, [bounds.width() / 16, bounds.height() / 16, 1]);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn bake(&mut self, encoder: &mut CommandEncoder, uploads: &mut Uploads, tile: [u32; 2], base: Option<&wgpu::TextureView>, out: &wgpu::TextureView, finish: Finish) -> Result<(), GpuRasterError> {
        self.prepare_bake(encoder, uploads, &[tile], finish, |_| crate::PixelRect::full([TILE_PIXELS; 2]))?;
        self.bake_prepared(encoder, tile, base, out, finish)
    }

    #[cfg(test)]
    fn slot_regions(&self, slot: u32) -> Vec<(wgpu::TexelCopyTextureInfo<'_>, wgpu::Extent3d)> {
        let pitch = self.pitch();
        let side = pitch.slot_cells();
        let paper_w = side * CELL_PIXELS;
        let extent = pitch.slot_extent();
        let [x, y] = [slot % ATLAS_SLOTS * paper_w, slot / ATLAS_SLOTS * side];
        let paper = wgpu::TexelCopyTextureInfo { origin: wgpu::Origin3d { x, y, z: 0 }, ..self.atlas.paper.texture.as_image_copy() };
        self.atlas.fields.iter().flat_map(Fields::planes).chain([&self.atlas.link])
            .map(|plane| (slot_copy(&plane.texture, slot, pitch), extent))
            .chain([(paper, wgpu::Extent3d { width: paper_w, ..extent })])
            .chain([&self.atlas.dry_cov, &self.atlas.hold].map(|plane| (slot_copy(&plane.texture, slot, pitch), extent)))
            .collect()
    }

    #[cfg(test)]
    fn fields(&self) -> [&wgpu::Texture; 4] {
        let current = &self.atlas.fields[self.parity];
        [&current.state.texture, &current.pops.texture, &current.deposit.texture, &self.atlas.fields[self.word_parity].words.texture]
    }

    #[cfg(test)]
    fn dry_cov_texture(&self) -> &wgpu::Texture {
        &self.atlas.dry_cov.texture
    }

    #[cfg(test)]
    pub(crate) fn brush_record_buffer(&self) -> &wgpu::Buffer {
        &self.brush_record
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

    #[cfg(test)]
    fn contact_list_counts(&self, device: &PipelineDevice, queue: &wgpu::Queue) -> [u32; 6] {
        let mut totals = [0u32; 6];
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: None, size: 16, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false,
        });
        let read_dim_z = |buf: &wgpu::Buffer, offset: u64| {
            let mut enc = device.create_command_encoder(&Default::default());
            enc.copy_buffer_to_buffer(buf, offset, &staging, 0, 16);
            queue.submit([enc.finish()]);
            staging.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
            crate::test_support::complete_device(device);
            let data = staging.slice(..).get_mapped_range().unwrap();
            let n = u32::from_le_bytes(data[8..12].try_into().unwrap());
            drop(data);
            staging.unmap();
            n
        };
        for (list, &count) in self.contact_groups.iter().zip(&self.inject_list.counts) {
            if count == 0 { continue; }
            for (i, total) in totals[..CONTACT_LISTS as usize].iter_mut().enumerate() {
                *total += read_dim_z(list, i as u64 * CONTACT_LIST_STRIDE + DISPATCH_BYTES as u64);
            }
        }
        totals[4] = read_dim_z(&self.disp_state, DISP_RIDGE_LIST * CONTACT_LIST_STRIDE + DISPATCH_BYTES as u64);
        totals[5] = read_dim_z(&self.disp_state, DISP_SHEAR_LIST * CONTACT_LIST_STRIDE + DISPATCH_BYTES as u64);
        totals
    }

    #[cfg(test)]
    fn contact_list_keys(&self, device: &PipelineDevice, queue: &wgpu::Queue, list_index: u64) -> Vec<u32> {
        let mut keys = Vec::new();
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: None, size: CONTACT_LIST_STRIDE, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false,
        });
        let mut read_list = |buf: &wgpu::Buffer, offset: u64| {
            let mut enc = device.create_command_encoder(&Default::default());
            enc.copy_buffer_to_buffer(buf, offset, &staging, 0, CONTACT_LIST_STRIDE);
            queue.submit([enc.finish()]);
            staging.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
            crate::test_support::complete_device(device);
            let data = staging.slice(..).get_mapped_range().unwrap();
            let n = u32::from_le_bytes(data[DISPATCH_BYTES + 8..DISPATCH_BYTES + 12].try_into().unwrap()) as usize;
            for &chunk in data[..n * 4].as_chunks::<4>().0 {
                keys.push(u32::from_le_bytes(chunk) & 0x7fff_ffff);
            }
            drop(data);
            staging.unmap();
        };
        if list_index < CONTACT_LISTS {
            for (list, &count) in self.contact_groups.iter().zip(&self.inject_list.counts) {
                if count == 0 { continue; }
                read_list(list, list_index * CONTACT_LIST_STRIDE);
            }
        } else {
            let disp_list = if list_index == 4 { DISP_RIDGE_LIST } else { DISP_SHEAR_LIST };
            read_list(&self.disp_state, disp_list * CONTACT_LIST_STRIDE);
        }
        keys
    }

    #[cfg(test)]
    fn set_test_disp_blocks(&mut self, queue: &wgpu::Queue, slot: u32, ridge_mask: u64, ridge_blocks: &[[u32; 2]], shear_mask: u64) {
        let zeros = vec![0u8; self.disp_state.size() as usize];
        queue.write_buffer(&self.disp_state, 0, &zeros);
        let words = [
            shear_mask as u32, (shear_mask >> 32) as u32,
            ridge_mask as u32, (ridge_mask >> 32) as u32,
            ridge_mask as u32, (ridge_mask >> 32) as u32,
        ];
        let base = DISP_LISTS_BYTES + u64::from(slot) * DISP_MASK_BYTES;
        queue.write_buffer(&self.disp_state, base, &words.map(u32::to_le_bytes).concat());
        let shear_keys: Vec<u32> = (0..64u32).filter(|&b| ((shear_mask >> b) & 1) != 0).map(|b| (slot << 6) | b).collect();
        if !shear_keys.is_empty() {
            let bytes: Vec<u8> = shear_keys.iter().flat_map(|k| k.to_le_bytes()).collect();
            queue.write_buffer(&self.disp_state, DISP_SHEAR_LIST * CONTACT_LIST_STRIDE, &bytes);
        }
        let shear_any = u32::from(!shear_keys.is_empty());
        queue.write_buffer(&self.disp_state, DISP_SHEAR_LIST * CONTACT_LIST_STRIDE + DISPATCH_BYTES as u64,
            &[1u32, 1, shear_keys.len() as u32, 0, 1, 1, shear_any, 0, 1, 1, shear_any, 0].map(u32::to_le_bytes).concat());
        let ridge_keys: Vec<u32> = ridge_blocks.iter().map(|&[bx, by]| (slot << 6) | (by << 3) | bx).collect();
        if !ridge_keys.is_empty() {
            let bytes: Vec<u8> = ridge_keys.iter().flat_map(|k| k.to_le_bytes()).collect();
            queue.write_buffer(&self.disp_state, DISP_RIDGE_LIST * CONTACT_LIST_STRIDE, &bytes);
        }
        queue.write_buffer(&self.disp_state, DISP_RIDGE_LIST * CONTACT_LIST_STRIDE + DISPATCH_BYTES as u64,
            &[1u32, 1, ridge_keys.len() as u32, 0].map(u32::to_le_bytes).concat());
    }

    #[cfg(test)]
    fn disp_mask_blocks(&self, device: &PipelineDevice, queue: &wgpu::Queue, is_ridge: bool) -> BTreeSet<u32> {
        let mask_bytes = self.disp_state.size() - DISP_LISTS_BYTES;
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: None, size: mask_bytes, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(&self.disp_state, DISP_LISTS_BYTES, &staging, 0, mask_bytes);
        queue.submit([enc.finish()]);
        staging.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        crate::test_support::complete_device(device);
        let data = staging.slice(..).get_mapped_range().unwrap();
        let word_off = if is_ridge { 4 } else { 0 };
        let mut out = BTreeSet::new();
        for (slot, chunk) in data.as_chunks::<{ DISP_MASK_BYTES as usize }>().0.iter().enumerate() {
            let lo = u32::from_le_bytes(chunk[word_off * 4..word_off * 4 + 4].try_into().unwrap());
            let hi = u32::from_le_bytes(chunk[(word_off + 1) * 4..(word_off + 1) * 4 + 4].try_into().unwrap());
            let bits = u64::from(lo) | (u64::from(hi) << 32);
            for blk in 0..64u32 {
                if ((bits >> blk) & 1) != 0 {
                    out.insert(((slot as u32) << 6) | blk);
                }
            }
        }
        drop(data);
        staging.unmap();
        out
    }

    #[cfg(test)]
    fn shear_indirect_dims(&self, device: &PipelineDevice, queue: &wgpu::Queue) -> [u32; 2] {
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: None, size: 32, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(&self.disp_state, DISP_SHEAR_SCALES_OFFSET, &staging, 0, 32);
        queue.submit([enc.finish()]);
        staging.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        crate::test_support::complete_device(device);
        let data = staging.slice(..).get_mapped_range().unwrap();
        let scales = u32::from_le_bytes(data[8..12].try_into().unwrap());
        let sum = u32::from_le_bytes(data[24..28].try_into().unwrap());
        drop(data);
        staging.unmap();
        [scales, sum]
    }

    #[cfg(test)]
    fn consumed_disp_keys(&self, device: &PipelineDevice, queue: &wgpu::Queue, is_ridge: bool) -> Vec<u32> {
        let list_idx = if is_ridge { 4 } else { 5 };
        let total: u32 = self.inject_list.counts.iter().sum();
        if self.span_wide_disp(total) {
            return self.contact_list_keys(device, queue, list_idx);
        }
        let mut keys = Vec::new();
        for (tiles, count) in self.inject_list.chunks() {
            let mut enc = CommandEncoder::new(device, &wgpu::CommandEncoderDescriptor::default());
            let meta = self.dab_meta([count, u32::from(is_ridge), 0, 0]).unwrap();
            self.dispatch(&mut enc, Entry::CompactDispChunk, &[
                tiles.as_entire_binding(), meta.as_entire_binding(), self.disp_state.as_entire_binding(),
            ], [1, 1, 1]);
            let _ = enc.submit(queue);
            crate::test_support::complete_device(device);
            let chunk_keys = self.contact_list_keys(device, queue, list_idx);
            assert!(chunk_keys.len() <= DISPATCH_SLOTS);
            keys.extend(chunk_keys);
        }
        keys
    }
}

fn slot_copy(texture: &wgpu::Texture, slot: u32, pitch: CellPitch) -> wgpu::TexelCopyTextureInfo<'_> {
    let [x, y] = slot_origin(slot, pitch);
    wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d { x, y, z: 0 }, aspect: wgpu::TextureAspect::All }
}

fn clear_slot(encoder: &mut CommandEncoder, zeros: &wgpu::Buffer, texture: &wgpu::Texture, slot: u32, pitch: CellPitch) {
    let side = pitch.slot_cells();
    let row = (side * texture.format().block_copy_size(None).unwrap()).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    encoder.copy_buffer_to_texture(
        wgpu::TexelCopyBufferInfo { buffer: zeros, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(side) } },
        slot_copy(texture, slot, pitch), pitch.slot_extent());
}
