use super::pool::{SLOT_SIDE, StorageMode};
use crate::paper;
use layer_core::{
    BlendSpace, BrushAccumulation, BrushBlendMode, BrushTip, GrainBlendMode, GrainPlacement,
    color::{RgbSpace, SampleDepth},
};
use layer_render::{Dab, DabMode, DabStyle};

pub(crate) const FLAG_HAS_GRAIN: u32 = 1;
pub(crate) const FLAG_INVERT_GRAIN: u32 = 2;
pub(crate) const FLAG_HAS_EXTRA: u32 = 4;
pub(crate) const FLAG_NO_AA: u32 = 8;
pub(crate) const FLAG_MOVING_GRAIN: u32 = 16;
pub(crate) const FLAG_TILT_FADE: u32 = 32;
pub(crate) const FLAG_ORDERED_TIP: u32 = 64;
pub(crate) const FLAG_CLASSIC_LOD: u32 = 128;
pub(crate) const FLAG_SHARP_GRAIN: u32 = 256;
pub(crate) const FLAG_DIRECT_FEEDBACK: u32 = 512;
pub(crate) const FLAG_DIRECT_SEPARATE: u32 = 1024;
pub(crate) const FLAG_ALPHA_LOCKED: u32 = 2048;
pub(crate) const FLAG_FRACTIONAL_CEILING: u32 = 4096;
pub(crate) const FLAG_PERCEPTUAL: u32 = 8192;
pub(crate) const FLAG_SECOND_TAIL: u32 = 16384;

const JOINS_CONTACT: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct CompactDab {
    pub c_ax: [f32; 4],
    pub ay_packed: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct DabExtra {
    pub color: [f32; 4],
    pub params: [f32; 4],
    pub grain_xform: [f32; 4],
    pub fade_grain_lod: [f32; 4],
    pub post: [f32; 3],
    pub hit_id: u32,
}

impl DabExtra {
    pub(crate) const EMPTY: Self = Self {
        color: [0.0; 4], params: [0.0; 4], grain_xform: [0.0; 4],
        fade_grain_lod: [0.0; 4], post: [0.0, 1.0, 0.0], hit_id: 0,
    };
}

pub(crate) fn dab_has_tilt_fade(dab: &Dab) -> bool {
    dab.previous_contact[0] != 0.0 || dab.previous_contact[1] != 0.0
}

pub(crate) fn dab_tilt_fade(dab: &Dab, display_shift: u32) -> [f32; 2] {
    let fade = [dab.previous_contact[0], dab.previous_contact[1]];
    let strength = fade[0].hypot(fade[1]);
    if !strength.is_finite() || strength <= 0.0 {
        return [0.0; 2];
    }
    let [cos, sin] = dab.rotation;
    let (ux, uy) = (fade[0] / strength, fade[1] / strength);
    let reach = (dab.radii[0] * (cos * ux + sin * uy)).hypot(dab.radii[1] * (cos * uy - sin * ux));
    let scale = (1u32 << display_shift) as f32 / reach.max(1e-4);
    [fade[0] * scale, fade[1] * scale]
}

pub(crate) const CONTACT_JOB_FRESH: u32 = 1;
pub(crate) const CONTACT_JOB_DENSE: u32 = 2;
pub(crate) const CONTACT_JOB_HAS_BASE: u32 = 4;
pub(crate) const CONTACT_JOB_BASE_U8: u32 = 8;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ContactSlotJob {
    pub origin_x: u32,
    pub origin_y: u32,
    pub slot_idx: u32,
    pub flags: u32,
    pub clip_min: u32,
    pub clip_max: u32,
    pub dab_start: u32,
    pub dab_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct ContactPromoteParams {
    pub pigment_opacity: [f32; 4],
    pub page_origin_extent: [u32; 4],
    pub flags_count: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct TileJob {
    pub origin_x: u32,
    pub origin_y: u32,
    pub slot_idx: u32,
    pub sub_origin: u32,
    pub dab_start: u32,
    pub dab_count: u32,
    pub tile_size: u32,
    pub flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct AccumUniform {
    pub extent_rule_flags: [u32; 4],
    pub grain_tile: [f32; 4],
    pub grain_axes: [f32; 4],
    pub grain_params: [f32; 4],
    pub blend_params: [u32; 4],
    pub grain_sharp: [u32; 4],
    pub contact_params: [f32; 4],
    pub tip_second_color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct PaperToothUniform {
    pub u_row: [f32; 4],
    pub v_row: [f32; 3],
    pub flags: u32,
}

pub(crate) const RESOLVE_ERASE: u32 = 1;
pub(crate) const RESOLVE_ALPHA_LOCKED: u32 = 4;
pub(crate) const RESOLVE_PERCEPTUAL: u32 = 8;
pub(crate) const RESOLVE_PER_STROKE_GRAIN: u32 = 16;
pub(crate) const RESOLVE_INVERT_GRAIN: u32 = 32;
pub(crate) const RESOLVE_NO_AA: u32 = 128;
pub(crate) const RESOLVE_HAS_BASE: u32 = 256;
pub(crate) const RESOLVE_MASK: u32 = 512;
pub(crate) const RESOLVE_REDUCE_PERCEPTUAL: u32 = 1024;
pub(crate) const RESOLVE_PITCH_4: u32 = 2048;
pub(crate) const RESOLVE_SHARP_GRAIN: u32 = 16384;
pub(crate) const RESOLVE_ORDERED: u32 = 131072;
pub(crate) const RESOLVE_HARD_CUT: u32 = 262144;
pub(crate) const RESOLVE_RECURSIVE: u32 = 524288;
pub(crate) const RESOLVE_GAMMA_BLEND: u32 = 1048576;

pub(crate) const FINISH_PER_STROKE_GRAIN: u32 = 1;
pub(crate) const FINISH_INVERT_GRAIN: u32 = 2;
pub(crate) const FINISH_SHARP_GRAIN: u32 = 4;
pub(crate) const FINISH_NO_AA: u32 = 8;
pub(crate) const FINISH_ORDERED: u32 = 16;
pub(crate) const FINISH_HARD_CUT: u32 = 32;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct FinishSecondParams {
    pub grain_tile: [f32; 4],
    pub grain_axes: [f32; 4],
    pub grain_tone: [f32; 4],
    pub finish_params: [f32; 4],
    pub extent_flags: [u32; 4],
    pub grain_lod: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct FinishSecondJob {
    pub src_slot: u32,
    pub dst_slot: u32,
    pub origin_x: u32,
    pub origin_y: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct SwatchReduceParams {
    pub src_dst: [u32; 4],
    pub scale_off: [f32; 4],
    pub flags: [u32; 4],
    pub to_srgb0: [f32; 4],
    pub to_srgb1: [f32; 4],
    pub to_srgb2: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ResolveParams {
    pub page_origin_extent: [u32; 4],
    pub constant_color: [f32; 4],
    pub grain_tile: [f32; 4],
    pub grain_axes: [f32; 4],
    pub grain_edge: [f32; 4],
    pub grain_tone: [f32; 4],
    pub alpha_threshold_grain_lod: [f32; 4],
    pub flags: [u32; 4],
    pub native_quant: [u32; 4],
    pub dirty_origin_size: [u32; 4],
    pub out_origin_reduce: [u32; 4],
    pub slots: [[i32; 4]; 9],
    pub amount_slots: [[i32; 4]; 9],
    pub depth_slots: [[i32; 4]; 9],
    pub second_slots: [[i32; 4]; 9],
    pub preview_slots: [i32; 4],
    pub second_color: [f32; 4],
    pub second_params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct WetPickupDab {
    pub center_radii: [f32; 4],
    pub rot_fresh_kept: [f32; 4],
    pub fg_hold: [f32; 4],
    pub tip_fade: [f32; 4],
    pub evened: [f32; 4],
    pub load_pose: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct WetPickupUniform {
    pub grid_origin_dims: [i32; 4],
    pub extent_count_flags: [u32; 4],
    pub wet_params: [f32; 4],
    pub dabs: [WetPickupDab; 4],
    pub second: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct WetWalkDab {
    pub center_radii: [f32; 4],
    pub rot_fresh_kept: [f32; 4],
    pub fg_hold: [f32; 4],
    pub tip_fade: [f32; 4],
    pub flow: f32,
    pub step: u32,
    pub sub_r: u32,
    pub fold: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct WetWalkUniform {
    pub grid_origin_dims: [i32; 4],
    pub site_box: [u32; 4],
    pub extent_step_count: [u32; 4],
    pub flags: [u32; 4],
    pub dabs: [WetWalkDab; layer_render::MAX_WET_STAMP_PLOTS],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct WetPlot {
    pub dab: CompactDab,
    pub extra: DabExtra,
    pub fresh: [f32; 4],
    pub load_axes: [f32; 4],
}

impl WetPlot {
    pub(crate) const EMPTY: Self = Self {
        dab: CompactDab { c_ax: [0.0; 4], ay_packed: [0; 4] }, extra: DabExtra::EMPTY, fresh: [0.0; 4], load_axes: [0.0; 4],
    };
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct WetDepositUniform {
    pub second: [f32; 4],
    pub second_lod: [f32; 4],
    pub plots: [WetPlot; layer_render::MAX_WET_STAMP_PLOTS],
}

const AVERAGE_STEP_DIAMETERS: f32 = 0.15;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WetDabFactors {
    pub fresh: f32,
    pub empty_alpha: f32,
    pub kept: f32,
    pub hold: f32,
}

pub(crate) fn stamp_wet_dab_factors(style: &DabStyle, dab: &Dab, dab_index: u32, steps: f32) -> WetDabFactors {
    let wm = style.wet_mix;
    let dil = dab.dilution.clamp(0.0, 1.0);
    let load = dab.material[2].clamp(0.0, 1.0);
    let pull = dab.material[1].clamp(0.0, 1.0);
    if wm.mix_as_one {
        let kept = if dab.wet_fold_count() > 1.5 { pull * pull } else { pull };
        return WetDabFactors { fresh: load, empty_alpha: 0.0, kept, hold: 1.0 - dil };
    }
    let atk = wm.attack.clamp(0.0, 1.0);
    let jit = wm.wetness_jitter.clamp(0.0, 1.0);
    let p = dab.contact[0].clamp(0.0, 1.0);
    let mut h = dab.contact[3].to_bits() ^ dab_index.wrapping_mul(0x9e37_79b9);
    h = (h ^ (h >> 16)).wrapping_mul(0x7feb_352d);
    h = (h ^ (h >> 15)).wrapping_mul(0x846c_a68b);
    h ^= h >> 16;
    let r_jit = (h >> 8) as f32 / 16_777_216.0;
    let dil_eff = (dil + (r_jit - 0.5) * jit * 0.8).clamp(0.0, 1.0);
    let atk_scale = 0.15 + 0.85 * atk * p.powf(1.0 - atk);
    let jit_scale = 1.0 - 0.5 * r_jit * jit;
    let full = (load * atk_scale * (1.0 - dil_eff) * (1.0 - 0.8 * pull) * jit_scale).clamp(0.0, 1.0);
    let (fresh, kept) = wet_exchange(full, pull, steps);
    let empty_alpha = if full > 0.0 { (load * atk_scale * (1.0 - 0.75 * dil_eff) * jit_scale).clamp(0.0, 1.0) } else { 0.0 };
    let more = if wm.over_paint < 0.0 { wm.over_paint } else { wm.over_paint * (1.0 / full.max(f32::EPSILON) - 1.0) };
    let hold = (1.0 - full) * pull;
    WetDabFactors { fresh, empty_alpha, kept, hold: hold - (1.0 - hold) * more }
}

pub(crate) fn wet_paint_load(style: &DabStyle) -> f32 {
    let wm = style.wet_mix;
    let unit = |v: f32| v.clamp(0.0, 1.0);
    unit(wm.charge) * (0.15 + 0.85 * unit(wm.attack)) * (1.0 - 0.75 * unit(wm.dilution))
}

pub(crate) fn wet_exchange(fresh: f32, pull: f32, steps: f32) -> (f32, f32) {
    let kept = (1.0 - fresh) * pull;
    if steps.is_infinite() {
        return (fresh, kept);
    }
    if steps <= 0.0 || kept >= 1.0 {
        return (0.0, 1.0);
    }
    let kept_now = kept.powf(steps);
    (fresh * (1.0 - kept_now) / (1.0 - kept), kept_now)
}

pub(crate) fn wet_unevened(before: f32, average: f32, travelled: f32) -> f32 {
    let spread = 1.0 - average.clamp(0.0, 1.0);
    if travelled.is_infinite() { spread } else { before * spread.powf(travelled / AVERAGE_STEP_DIAMETERS) }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct CopyParams {
    pub stride_words: u32,
    pub pair_count: u32,
    pub pad0: u32,
    pub pad1: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct PromoteParams {
    pub constant_rgb: [f32; 4],
    pub modes_count: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct PromoteReducedParams {
    pub constant_rgb: [f32; 4],
    pub grain_tile: [f32; 4],
    pub grain_axes: [f32; 4],
    pub grain_params: [f32; 4],
    pub modes_count: [u32; 4],
    pub flags: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct PromoteReducedSlot {
    pub origin_dst: [u32; 4],
    pub neighbors: [[i32; 4]; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct PreviewParams {
    pub bounds: [f32; 4],
    pub grain_tile: [f32; 4],
    pub grain_axes: [f32; 4],
    pub grain_tone: [f32; 4],
    pub contact_params: [f32; 4],
    pub params_f: [f32; 4],
    pub params_u: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct PreviewDab {
    pub c_ax: [f32; 4],
    pub ay_packed: [u32; 4],
    pub extra: [f32; 4],
    pub grain_xform: [f32; 4],
    pub grain_lod: [f32; 4],
    pub post: [f32; 4],
}

pub(crate) fn ordered_post_params(dab: &Dab, analytic: bool, hy: f32) -> (f32, [f32; 3]) {
    let fin = |v: f32| if v.is_finite() { v } else { 0.0 };
    let gk = fin(dab.previous_contact[0]).max(0.0).sqrt().min(1.0);
    let gh = if analytic { 0.5 * hy / (hy + std::f32::consts::FRAC_1_SQRT_2) } else { 0.5 };
    let bb = 8.0 * fin(dab.material[3]).clamp(0.0, 2.0);
    let bp = fin(dab.contact[3]).clamp(0.0, 1.0);
    let bsub = if bb > 0.0 { bb / (bb * bp).max(1e-4).sqrt() } else { 0.0 };
    (gk, [gh, 1.0 + bb, bsub])
}

pub(crate) fn native_quant_params(
    enabled: bool,
    is_mask: bool,
    color: layer_core::color::DocumentColor,
    curve: u32,
) -> [u32; 4] {
    if !enabled {
        return [0, 32, curve, 0];
    }
    if is_mask {
        let depth = color.depth.coverage();
        return [depth.maximum(), 1, curve, 2];
    }
    let desc = layer_core::raster::RasterPlane::Color.descriptor(color);
    let straight = u32::from(desc.alpha == layer_core::color::AlphaAssociation::Straight);
    let [max, scale_or_bits] = crate::native_tiles::depth_quant_words(color.depth);
    [max, scale_or_bits, curve, straight | 2]
}

/// # Safety
/// Implementors must contain no padding or uninitialized bytes when reinterpreted as `&[u8]`.
pub(crate) unsafe trait PodBytes: Copy {}
unsafe impl PodBytes for u32 {}
unsafe impl PodBytes for i32 {}
unsafe impl PodBytes for [u32; 2] {}
unsafe impl PodBytes for [u32; 4] {}
unsafe impl PodBytes for [f32; 4] {}
unsafe impl PodBytes for TileJob {}
unsafe impl PodBytes for ContactSlotJob {}
unsafe impl PodBytes for ContactPromoteParams {}
unsafe impl PodBytes for CompactDab {}
unsafe impl PodBytes for DabExtra {}
unsafe impl PodBytes for AccumUniform {}
unsafe impl PodBytes for PaperToothUniform {}
unsafe impl PodBytes for ResolveParams {}
unsafe impl PodBytes for FinishSecondParams {}
unsafe impl PodBytes for SwatchReduceParams {}
unsafe impl PodBytes for FinishSecondJob {}
unsafe impl PodBytes for PromoteParams {}
unsafe impl PodBytes for PromoteReducedParams {}
unsafe impl PodBytes for PromoteReducedSlot {}
unsafe impl PodBytes for CopyParams {}
unsafe impl PodBytes for PreviewParams {}
unsafe impl PodBytes for PreviewDab {}
unsafe impl PodBytes for WetPickupUniform {}
unsafe impl PodBytes for WetPickupDab {}
unsafe impl PodBytes for WetWalkUniform {}
unsafe impl PodBytes for WetWalkDab {}
unsafe impl PodBytes for WetDepositUniform {}

pub(crate) fn as_bytes<T: PodBytes>(slice: &[T]) -> &[u8] {
    unsafe {
        std::slice::from_raw_parts(slice.as_ptr().cast::<u8>(), std::mem::size_of_val(slice))
    }
}

pub(crate) const RULE_UNIFORM_OVER: u32 = 5;

pub(crate) fn rule_code(acc: BrushAccumulation) -> u32 {
    match acc {
        BrushAccumulation::Flow => 0,
        BrushAccumulation::Uniform => 1,
        BrushAccumulation::Max => 2,
        BrushAccumulation::Gradual => 3,
        BrushAccumulation::Capped => 4,
    }
}

pub(crate) fn grain_mode_code(mode: GrainBlendMode) -> u32 {
    mode as u32
}

pub(crate) use layer_render::{
    stamp_dab_flow_cap as dab_flow_cap, stamp_dab_is_fed as dab_is_fed,
    stamp_dab_pixel_bounds_shifted as dab_pixel_bounds_shifted, stamp_hairline as hairline,
    stamp_is_hairline as is_hairline,
};

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TipMetrics<'a> {
    pub side: u32,
    pub coverage: &'a [f32],
    pub mean_pigment: &'a [[f32; 3]],
    pub slot_modes: u32,
    pub strip_mode: u32,
    pub bounds: &'a [layer_render::TipBounds],
}

impl TipMetrics<'_> {
    fn layer_of(&self, dab: &Dab) -> usize {
        let count = self.coverage.len().max(1);
        ((dab.previous[3].max(0.0) + 0.5) as usize).min(count - 1)
    }

    pub(crate) fn coverage_of(&self, dab: &Dab) -> f32 {
        self.coverage.get(self.layer_of(dab)).copied().unwrap_or(1.0)
    }

    pub(crate) fn slot_mode_of(&self, dab: &Dab) -> u32 {
        let layer = self.layer_of(dab).min(15);
        (self.slot_modes >> (layer * 2)) & 3
    }

    pub(crate) fn mean_pigment_of(&self, dab: &Dab) -> [f32; 3] {
        self.mean_pigment.get(self.layer_of(dab)).copied().unwrap_or([0.0; 3])
    }

    pub(crate) fn local_rect(
        &self, style: &DabStyle, lod: f32, edge: f32, has_extra: bool, reduced: bool,
    ) -> Option<[f32; 4]> {
        let bounds = self.bounds[((edge.max(0.0) + 0.5) as usize).min(self.bounds.len() - 1)];
        let gpu_lod = if reduced || (style.ordered_stamp && !style.rendering.anti_aliasing && lod >= 0.0) { 0.0 }
            else if has_extra { lod } else { layer_core::color::f16::from_f32(lod).to_f32() };
        bounds.local_rect(gpu_lod)
    }
}

pub(crate) fn hairlines<'a>(dabs: &'a [Dab], style: &DabStyle, display_shift: u32) -> std::borrow::Cow<'a, [Dab]> {
    if dabs.iter().any(|dab| is_hairline(dab, style, display_shift)) {
        std::borrow::Cow::Owned(dabs.iter().map(|&dab| hairline(dab, style, display_shift)).collect())
    } else {
        std::borrow::Cow::Borrowed(dabs)
    }
}

pub(crate) fn encode_dab_geom_shifted(
    dab: &Dab,
    tip_side: u32,
    style: &DabStyle,
    display_shift: u32,
) -> ([f32; 2], [f32; 2], f32, f32, [f32; 2]) {
    let analytic = matches!(style.tip, BrushTip::AnalyticEllipse);
    let no_aa = !style.rendering.anti_aliasing;
    let inv_scale = 1.0 / (1u32 << display_shift) as f32;
    let [cos, sin] = if dab.rotation[0].is_finite() && dab.rotation[1].is_finite() {
        dab.rotation
    } else { [1.0, 0.0] };
    let fx = if dab.texture_sign[0] < 0.0 { -1.0 } else { 1.0 };
    let fy = if dab.texture_sign[1] < 0.0 { -1.0 } else { 1.0 };
    if style.ordered_stamp {
        let g = layer_render::ordered_dab_geom(dab, style, display_shift);
        let (ax, ay) = ([g.cos * fx / g.hx, g.sin * fx / g.hx], [-g.sin * fy / g.hy, g.cos * fy / g.hy]);
        if analytic {
            return (ax, ay, -g.r, dab.hardness.clamp(0.0, 1.0), [g.hx * fx, g.hy * fy]);
        }
        return (ax, ay, g.tip_lod(style, tip_side), dab.previous[3].max(0.0), [g.hx * fx, g.hy * fy]);
    }
    let disk_clip = !analytic && !style.is_stamp();
    let mut rx = (dab.radii[0] * inv_scale).max(0.005);
    let mut ry = (dab.radii[1] * inv_scale).max(0.005);
    let mut lod = if analytic { -rx.min(ry) } else { layer_render::stamp_tip_lod(dab, style, tip_side, display_shift) };
    let cone = lod < 0.0;
    let ramp = if analytic { 1.0 - dab.hardness.clamp(0.0, 1.0) } else { 0.0 };
    if cone && !analytic && !no_aa {
        rx += 0.5;
        ry += 0.5;
    }
    let ax = [cos * fx / rx, sin * fx / rx];
    let ay = [-sin * fy / ry, cos * fy / ry];
    let min_r = rx.min(ry);
    let edge = if cone {
        let own = if no_aa { ramp } else { ramp.max(1.0 / min_r) };
        if analytic && !no_aa {
            let edge = own.max((style.edge_softening().stamp_pixels * inv_scale / min_r).min(1.0));
            lod *= own / edge;
            edge
        } else {
            own
        }
    } else if disk_clip {
        -1.0
    } else {
        dab.previous[3].max(0.0)
    };
    (ax, ay, lod, edge, [rx * fx, ry * fy])
}

pub(crate) fn dab_moving_grain_xform(
    style: &DabStyle,
    dab: &Dab,
    grain_tile: [f32; 4],
    grain_axes: [f32; 4],
    grain_extent: [u32; 2],
    display_shift: u32,
) -> ([f32; 4], [f32; 2], f32) {
    let Some(grain) = style.grain.as_ref() else {
        return ([0.0; 4], [0.0; 2], 0.0);
    };
    let [a0, a1, a2, a3] = grain_axes;
    if style.ordered_stamp {
        let sz = if dab.previous_contact[3].is_finite() && dab.previous_contact[3] != 0.0 {
            dab.previous_contact[3]
        } else { 1.0 };
        let period = (grain_tile[0] * sz.abs()).max(1e-4);
        let sy = if sz < 0.0 { -period } else { period };
        let (sj, cj) = if dab.previous_contact[2].is_finite() { dab.previous_contact[2].sin_cos() } else { (0.0, 1.0) };
        let xf = [
            (a0 * cj + a2 * sj) / period, (-a0 * sj + a2 * cj) / period,
            (a1 * cj + a3 * sj) / sy, (-a1 * sj + a3 * cj) / sy,
        ];
        let inv = 1.0 / (1u32 << display_shift) as f32;
        let ox = if dab.previous[1].is_finite() { dab.previous[1] * inv } else { 0.0 };
        let oy = if dab.previous[2].is_finite() { dab.previous[2] * inv } else { 0.0 };
        let raw_lod = (grain_extent[0].max(1) as f32 / period).log2().max(0.0);
        let lod = if style.sharp_grain { raw_lod.round() } else { raw_lod };
        return (xf, [(a0 * ox + a2 * oy) / period, (a1 * ox + a3 * oy) / sy], lod);
    }
    let dab_diam = (dab.radii[0].max(dab.radii[1]) * 2.0).max(0.01);
    let base_diam = if dab.previous_contact[3] > 0.0 { dab.previous_contact[3] } else { dab_diam };
    let size_ratio = (dab_diam / base_diam).clamp(0.05, 16.0);
    let size_scale = (1.0 + (size_ratio - 1.0) * grain.scale_with_size.clamp(0.0, 1.0)).max(0.05);
    let tilt_compress = if grain.tilt_size_compression {
        (1.0 - 0.65 * dab.contact[1].clamp(0.0, 1.0)).max(0.2)
    } else { 1.0 };
    let tile_x = (grain_tile[0] * size_scale).max(1e-4);
    let tile_y = (grain_tile[1] * size_scale * tilt_compress).max(1e-4);
    let (s, c) = (dab.previous_contact[2] * grain.rotate_with_stroke.clamp(-1.0, 1.0)).sin_cos();
    let xf = [
        (a0 * c - a2 * s) / tile_x, (a0 * s + a2 * c) / tile_x,
        (a1 * c - a3 * s) / tile_y, (a1 * s + a3 * c) / tile_y,
    ];
    (xf, [0.0; 2], moving_grain_lod(xf, grain_extent, [1.0, 1.0]))
}

pub(crate) fn dab_stroke_grain_xform(
    style: &DabStyle,
    dab: &Dab,
    grain_tile: [f32; 4],
    grain_axes: [f32; 4],
    grain_extent: [u32; 2],
    scale: [f32; 2],
    step: [f32; 2],
) -> ([f32; 4], [f32; 2], f32) {
    let l_doc = (grain_tile[0] * dab.live.size_scale).max(1e-4);
    let repeat = grain_tile[1].max(0.25);
    let w_doc = if dab.previous_contact[3].is_finite() && dab.previous_contact[3] > 0.0 {
        dab.previous_contact[3]
    } else {
        let width_mult = style.grain.as_ref().map_or(1.0, |g| g.texture_width);
        (dab.radii[0].max(dab.radii[1]) * 2.0 * width_mult).max(0.01)
    };
    let dir = if dab.previous_contact[2].is_finite() { dab.previous_contact[2] } else { 0.0 };
    let (s, c) = dir.sin_cos();
    let [sx, sy] = [scale[0].max(1e-4), scale[1].max(1e-4)];
    let xf = [c / (l_doc * sx), s / (l_doc * sy), -s / (w_doc * sx), c / (w_doc * sy)];
    let cp_x = if dab.previous[1].is_finite() { dab.previous[1] } else { 0.0 };
    let cp_y = if dab.previous[2].is_finite() { dab.previous[2] } else { 0.0 };
    let s_over_l = if dab.contact[2].is_finite() { dab.contact[2] / repeat } else { 0.0 };
    let u0 = s_over_l + (c * cp_x + s * cp_y) / l_doc + grain_axes[2];
    let v0 = 0.5 + (-s * cp_x + c * cp_y) / w_doc + grain_axes[3];
    (xf, [u0, v0], moving_grain_lod(xf, grain_extent, step))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn pack_dab_grain_frame(
    style: &DabStyle,
    dab: &Dab,
    grain_tile: [f32; 4],
    grain_axes: [f32; 4],
    grain_extent: [u32; 2],
    display_shift: u32,
    stroke_scale: [f32; 2],
    step: [f32; 2],
    placement: layer_core::ResolvedGrainPlacement,
    is_contact: bool,
    relief: f32,
    for_swatch: bool,
) -> (f32, [f32; 4], [f32; 2], f32, f32, f32) {
    let gd = if is_contact { dab.material[0] } else { (dab.material[0] * relief).clamp(0.0, 1.0) };
    let (xf, off, lod) = match placement {
        layer_core::ResolvedGrainPlacement::FollowsStroke => {
            dab_stroke_grain_xform(style, dab, grain_tile, grain_axes, grain_extent, stroke_scale, step)
        }
        layer_core::ResolvedGrainPlacement::Moving => {
            let (xf, mut off, lod) = dab_moving_grain_xform(style, dab, grain_tile, grain_axes, grain_extent, display_shift);
            let glod = if for_swatch {
                if style.ordered_stamp {
                    (lod + step[0].max(step[1]).max(1e-6).log2()).max(0.0)
                } else {
                    off = [
                        (grain_axes[0] * grain_tile[2] + grain_axes[2] * grain_tile[3]) / grain_tile[0],
                        (grain_axes[1] * grain_tile[2] + grain_axes[3] * grain_tile[3]) / grain_tile[1],
                    ];
                    moving_grain_lod(xf, grain_extent, step)
                }
            } else {
                lod
            };
            (xf, off, glod)
        }
        _ => ([0.0; 4], [0.0; 2], 0.0),
    };
    let softness = if is_contact { dab_contact_softness(style, dab, placement) } else { 0.0 };
    let interior = if is_contact { dab.material[3].clamp(0.0, 1.0) } else { 0.0 };
    (gd, xf, off, lod, softness, interior)
}

pub(crate) fn contact_uniform(style: &DabStyle) -> [f32; 4] {
    let paper = style.grain_eligibility().paper_tooth;
    style.grain.as_ref().map_or(
        [1.0, layer_core::DEFAULT_CONTACT_RIM_RELIEF, layer_core::DEFAULT_CONTACT_RIM_FADE, 0.0],
        |g| {
            let c = g.contact_contrast.clamp(0.0, 4.0);
            let p = if paper { let r = g.paper_tooth.clamp(0.0, 1.0); if g.gaps_stay_empty { r.min(c) } else { r } } else { 0.0 };
            [c, g.contact_rim_relief.clamp(0.0, 2.0), g.contact_rim_fade.clamp(0.01, 1.0), p]
        },
    )
}

pub(crate) fn paper_tooth_uniform(grain: paper::Grain, texels: [u32; 2], out_to_target: [f32; 4], gaps_stay_empty: bool) -> PaperToothUniform {
    let ([sx, sy, bx, by], [tx, ty, ox, oy], [a0, a1, a2, a3]) =
        (out_to_target.map(f64::from), grain.tile.map(f64::from), grain.axes.map(f64::from));
    let (inv_tx, inv_ty) = (1.0 / tx.max(1e-6), 1.0 / ty.max(1e-6));
    let (du_x, du_y) = ((a0 * sx * inv_tx) as f32, (a2 * sy * inv_tx) as f32);
    let (dv_x, dv_y) = ((a1 * sx * inv_ty) as f32, (a3 * sy * inv_ty) as f32);
    let u0 = ((a0 * (bx + ox) + a2 * (by + oy)) * inv_tx).rem_euclid(1.0) as f32;
    let v0 = ((a1 * (bx + ox) + a3 * (by + oy)) * inv_ty).rem_euclid(1.0) as f32;
    let [ex, ey] = texels.map(|v| v.max(1) as f32);
    let last_mip = (31 - texels[0].max(texels[1]).max(1).leading_zeros()) as f32;
    let lod = grain_lod([(ex * du_x).hypot(ey * dv_x), (ex * du_y).hypot(ey * dv_y)]).clamp(0.0, last_mip);
    PaperToothUniform { u_row: [du_x, du_y, u0, lod], v_row: [dv_x, dv_y, v0], flags: u32::from(gaps_stay_empty) }
}

pub(crate) fn dab_contact_softness(style: &DabStyle, dab: &Dab, placement: layer_core::ResolvedGrainPlacement) -> f32 {
    let raw = if placement == layer_core::ResolvedGrainPlacement::Moving { dab.previous[1] } else { dab.contact[1] };
    if raw.is_finite() && raw >= 0.005 {
        raw.clamp(0.005, 1.0)
    } else {
        style.grain.as_ref().map_or(layer_core::DEFAULT_EDGE_SOFTNESS, |g| g.edge_softness.clamp(0.005, 1.0))
    }
}

pub(crate) fn grain_lod(texels_per_px: [f32; 2]) -> f32 {
    let rate = texels_per_px[0].max(texels_per_px[1]);
    if rate > 1.0 { rate.log2() } else { 0.0 }
}

pub(crate) fn moving_grain_lod(xform: [f32; 4], grain_extent: [u32; 2], step: [f32; 2]) -> f32 {
    grain_lod([
        (xform[0] * step[0]).hypot(xform[1] * step[1]) * grain_extent[0].max(1) as f32,
        (xform[2] * step[0]).hypot(xform[3] * step[1]) * grain_extent[1].max(1) as f32,
    ])
}

pub(crate) fn pack2x16unorm(a: f32, b: f32) -> u32 {
    let lo = (a.clamp(0.0, 1.0) * 65535.0 + 0.5) as u32;
    let hi = (b.clamp(0.0, 1.0) * 65535.0 + 0.5) as u32;
    (lo & 0xffff) | ((hi & 0xffff) << 16)
}

pub(crate) fn pack2x16float(a: f32, b: f32) -> u32 {
    let lo = u32::from(layer_core::color::f16::from_f32(a).to_bits());
    let hi = u32::from(layer_core::color::f16::from_f32(b).to_bits());
    lo | (hi << 16)
}

pub(crate) fn encode_dab_rgb(rgb: [f32; 3], space: RgbSpace, blend_space: BlendSpace, mode: DabMode) -> [f32; 3] {
    if mode == DabMode::Erase || blend_space != BlendSpace::Perceptual {
        return rgb;
    }
    crate::dry_material::encode_perceptual_rgb(rgb, space)
}

fn hash_unit_pair(seed: u64) -> [f32; 2] {
    let mut x = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    let u = (x & 0x00ff_ffff) as f32 / 16_777_216.0;
    let v = ((x >> 24) & 0x00ff_ffff) as f32 / 16_777_216.0;
    [u, v]
}

pub(crate) fn stroke_grain_transform(
    style: &DabStyle,
    paper: paper::Grain,
    grain_extent: [u32; 2],
    jitter_seed: Option<u64>,
) -> ([f32; 4], [f32; 4], f32) {
    let Some(grain) = style.grain.as_ref() else {
        return (paper.tile, paper.axes, 0.0);
    };
    if style.grain_eligibility().follows_stroke() {
        let (phase, offset) = if grain.start_at_stroke_start {
            (0.0, 0.0)
        } else {
            let [u, v] = hash_unit_pair(jitter_seed.unwrap_or(1) ^ 0x464f_4c4c_4f57_5354);
            (u, if grain.repeat_across { v } else { 0.1 * (2.0 * v - 1.0) })
        };
        let repeat = grain.repeat_length.clamp(0.25, 64.0);
        let l_doc = (repeat * style.diameter.max(0.01)).max(1e-4);
        return ([l_doc, repeat, 0.0, 0.0], [1.0, 0.0, phase, offset], 0.0);
    }
    let uses_mask_extent = grain
        .texture
        .as_ref()
        .is_some_and(|asset| !layer_core::paper::is_builtin_paper_asset(&asset.0));
    if style.ordered_stamp {
        let (a_px, f) = layer_core::ordered_grain_base(grain.scale);
        let k = if uses_mask_extent && grain.placement == GrainPlacement::PerStroke {
            (grain_extent[0].max(1) as f32 * f * std::f32::consts::FRAC_1_SQRT_2).max(1.0)
        } else { a_px.max(1.0) };
        let (sin, cos) = grain.rotation_radians.sin_cos();
        let raw_lod = (grain_extent[0].max(1) as f32 / k).log2().max(0.0);
        let lod = if style.sharp_grain { raw_lod.round() } else { raw_lod };
        return ([k, k, 0.0, 0.0], [cos, sin, -sin, cos], lod);
    }
    let (base_tile, base_axes) = if uses_mask_extent {
        (
            [grain_extent[0].max(1) as f32, grain_extent[1].max(1) as f32, 0.0, 0.0],
            [1.0, 0.0, 0.0, 1.0],
        )
    } else {
        (paper.tile, paper.axes)
    };
    let scale = grain.scale.clamp(0.05, 16.0);
    let (sin, cos) = grain.rotation_radians.sin_cos();
    let [a0, a1, a2, a3] = base_axes;
    let rot_axes = [
        cos * a0 - sin * a1,
        sin * a0 + cos * a1,
        cos * a2 - sin * a3,
        sin * a2 + cos * a3,
    ];
    let tile_x = (base_tile[0] * scale).max(1e-4);
    let tile_y = (base_tile[1] * scale).max(1e-4);
    let jitter_doc = if grain.offset_jitter
        && let Some(seed) = jitter_seed
    {
        let [u, v] = hash_unit_pair(seed);
        let du = u * tile_x;
        let dv = v * tile_y;
        let det = rot_axes[0] * rot_axes[3] - rot_axes[2] * rot_axes[1];
        if det.abs() > 1e-12 {
            [
                (rot_axes[3] * du - rot_axes[2] * dv) / det,
                (-rot_axes[1] * du + rot_axes[0] * dv) / det,
            ]
        } else {
            [du, dv]
        }
    } else {
        [0.0, 0.0]
    };
    let tile = [
        tile_x,
        tile_y,
        base_tile[2] + jitter_doc[0],
        base_tile[3] + jitter_doc[1],
    ];
    let rate_x = (rot_axes[0].hypot(rot_axes[2]) / tile_x) * grain_extent[0].max(1) as f32;
    let rate_y = (rot_axes[1].hypot(rot_axes[3]) / tile_y) * grain_extent[1].max(1) as f32;
    (tile, rot_axes, grain_lod([rate_x, rate_y]))
}

pub(crate) struct BinnedBatch<T = std::ops::Range<u32>> {
    pub tile_size: u32,
    pub dabs: Vec<CompactDab>,
    pub encoded: Vec<CompactDab>,
    pub sources: Vec<u32>,
    pub extras: Vec<DabExtra>,
    pub radii: Vec<[f32; 2]>,
    pub touched_slots: Vec<[u32; 2]>,
    pub pigment_slots: Vec<[u32; 2]>,
    pub sub_tiles: Vec<([u32; 2], [u32; 2], T)>,
    pub has_extra: bool,
    pub has_grain: bool,
    pub moving_grain: bool,
    pub fractional_ceiling: bool,
    pub tilt_fade: bool,
    pub second_uniform: Option<[f32; 3]>,
    pub second_tail: Vec<[f32; 4]>,
}

pub(crate) type WetBatch = BinnedBatch<u32>;

pub(crate) fn dab_needs_f32_coverage(rule: BrushAccumulation, dab: &Dab) -> bool {
    let (eff_flow, cap) = dab_flow_cap(rule, dab);
    if eff_flow <= 0.0 || cap <= 0.0 {
        return false;
    }
    let eps = 1.0 / 32768.0;
    eff_flow < eps || cap < eps
}

pub(crate) fn stroke_grain_transform_shifted(
    style: &DabStyle,
    paper: paper::Grain,
    grain_extent: [u32; 2],
    jitter_seed: Option<u64>,
    display_shift: u32,
) -> ([f32; 4], [f32; 4], f32) {
    let (tile, rot_axes, lod) = stroke_grain_transform(style, paper, grain_extent, jitter_seed);
    if display_shift == 0 || style.grain.is_none() || style.grain_eligibility().follows_stroke() {
        return (tile, rot_axes, lod);
    }
    let inv = 1.0 / (1u32 << display_shift) as f32;
    let disp_tile = [tile[0] * inv, tile[1] * inv, tile[2] * inv, tile[3] * inv];
    let rate_x = (rot_axes[0].hypot(rot_axes[2]) / disp_tile[0].max(1e-4)) * grain_extent[0].max(1) as f32;
    let rate_y = (rot_axes[1].hypot(rot_axes[3]) / disp_tile[1].max(1e-4)) * grain_extent[1].max(1) as f32;
    let texels_per_px = rate_x.max(rate_y);
    let lod = if texels_per_px > 1.0 { texels_per_px.log2() } else { 0.0 };
    (disp_tile, rot_axes, lod)
}

pub(crate) fn choose_tile_size(
    style: &DabStyle,
    dabs: &[Dab],
    extent: [u32; 2],
    display_shift: u32,
) -> u32 {
    layer_render::stamp_tile_size(style, dabs, extent, display_shift)
}

pub(crate) fn dab_pixel_bounds(dab: &Dab, analytic: bool, extent: [u32; 2]) -> Option<(u32, u32, u32, u32)> {
    dab_pixel_bounds_shifted(dab, analytic, extent, 0)
}

#[derive(Default)]
struct ColorRange {
    max_abs: f32,
    outside_unit: bool,
}

impl ColorRange {
    fn include(&mut self, rgb: [f32; 3]) {
        for c in rgb {
            if !c.is_finite() {
                self.max_abs = f32::INFINITY;
            } else {
                self.max_abs = self.max_abs.max(c.abs());
                if !(0.0..=1.0).contains(&c) {
                    self.outside_unit = true;
                }
            }
        }
    }

    fn mode(&self) -> StorageMode {
        if self.max_abs > 65000.0 {
            StorageMode::ColorF32
        } else if self.outside_unit {
            StorageMode::ColorHdr16
        } else {
            StorageMode::ColorSdr
        }
    }
}

pub(crate) fn dab_second_color(style: &DabStyle, dab: &Dab) -> [f32; 3] {
    dab.live.base_colors().map_or(style.second_color, |c| [c[1][0], c[1][1], c[1][2]])
}

pub(crate) fn classify_color_range(
    style: &DabStyle,
    dabs: &[Dab],
    space: RgbSpace,
    extra_rgb: Option<[f32; 3]>,
) -> StorageMode {
    let mut range = ColorRange::default();
    if let Some(rgb) = extra_rgb {
        range.include(rgb);
    }
    let rule = style.rendering.accumulation;
    let two_ink = style.has_active_two_ink();
    for dab in dabs {
        if !dab_is_fed(rule, dab) {
            continue;
        }
        if dab_needs_f32_coverage(rule, dab) {
            return StorageMode::ColorF32;
        }
        range.include(encode_dab_rgb(
            [dab.color_rgba_linear[0], dab.color_rgba_linear[1], dab.color_rgba_linear[2]],
            space,
            style.blend_space,
            style.mode,
        ));
        if two_ink && !dab.is_second_tip() && dab.live.has_colors {
            let sec = dab_second_color(style, dab);
            if sec != style.second_color {
                range.include(encode_dab_rgb(sec, space, style.blend_space, style.mode));
                range.include(sec);
            }
        }
    }
    range.mode()
}

pub(crate) fn needs_per_dab_blend(style: &DabStyle, is_mask: bool) -> bool {
    !is_mask
        && !style.ordered_stamp
        && style.mode == DabMode::Paint
        && style.rendering.accumulation == BrushAccumulation::Flow
        && !matches!(
            style.rendering.blend_mode,
            BrushBlendMode::Normal | BrushBlendMode::Behind | BrushBlendMode::Shade
        )
}

pub(crate) fn blend_mode_may_exceed_unit(mode: BrushBlendMode) -> bool {
    matches!(
        mode,
        BrushBlendMode::Add
            | BrushBlendMode::Screen
            | BrushBlendMode::ColorDodge
            | BrushBlendMode::Divide
            | BrushBlendMode::LinearLight
            | BrushBlendMode::VividLight
            | BrushBlendMode::PinLight
            | BrushBlendMode::Luminosity
            | BrushBlendMode::Hue
            | BrushBlendMode::Saturation
            | BrushBlendMode::Color
    )
}

fn needs_f32_storage(style: &DabStyle, is_mask: bool) -> bool {
    style.stamp_direct_feedback(is_mask)
        || (style.ordered_stamp && style.rendering.alpha_cutoff_mode == layer_core::AlphaCutoffMode::Hard)
}

pub(crate) fn max_storage(a: StorageMode, b: StorageMode) -> StorageMode {
    if a.rank() >= b.rank() { a } else { b }
}

fn srgb_picture_exceeds_unit(space: RgbSpace) -> bool {
    static TABLE: std::sync::OnceLock<[bool; 4]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        [RgbSpace::Srgb, RgbSpace::DisplayP3, RgbSpace::AdobeRgb, RgbSpace::ProPhoto].map(|s| {
            if s == RgbSpace::Srgb {
                return false;
            }
            RgbSpace::Srgb.linear_transform(s).iter().any(|row| {
                let min: f64 = row.iter().copied().filter(|&v| v < 0.0).sum();
                let max: f64 = row.iter().copied().filter(|&v| v > 0.0).sum();
                min < -1e-5 || max > 1.0 + 1e-5
            })
        })
    });
    match space {
        RgbSpace::Srgb => table[0],
        RgbSpace::DisplayP3 => table[1],
        RgbSpace::AdobeRgb => table[2],
        RgbSpace::ProPhoto => table[3],
    }
}

fn resolve_tiny_tip_rgb(
    slot_mode: u32,
    dab_lin: [f32; 3],
    second_enc: [f32; 3],
    mean_pigment: [f32; 3],
    space: RgbSpace,
    blend_space: BlendSpace,
) -> [f32; 3] {
    if slot_mode == 1 {
        let m_enc = crate::dry_material::encode_perceptual_rgb(dab_lin, space);
        let g = mean_pigment[0].clamp(0.0, 1.0);
        let mixed = [0, 1, 2].map(|i| m_enc[i] + (second_enc[i] - m_enc[i]) * g);
        if blend_space == BlendSpace::Perceptual {
            mixed
        } else {
            mixed.map(|c| space.decode(f64::from(c)) as f32)
        }
    } else {
        let srgb = mean_pigment.map(|c| f64::from(c.clamp(0.0, 1.0)));
        if blend_space == BlendSpace::Perceptual {
            RgbSpace::Srgb.convert(space, srgb).map(|c| c as f32)
        } else {
            layer_core::color::rgb::apply(
                RgbSpace::Srgb.linear_transform(space),
                srgb.map(|c| RgbSpace::Srgb.decode(c)),
            )
            .map(|c| c as f32)
        }
    }
}

pub(crate) fn style_storage(style: &DabStyle, is_mask: bool, space: RgbSpace, depth: SampleDepth) -> StorageMode {
    if needs_f32_storage(style, is_mask) {
        StorageMode::ColorF32
    } else if !is_mask && style.stamp_wet_mix() {
        if depth != SampleDepth::U8 { StorageMode::ColorF32 } else { StorageMode::ColorHdr16 }
    } else if !is_mask && style.has_active_picture_colors() {
        if depth.is_float() {
            return StorageMode::ColorF32;
        }
        let mut range = ColorRange::default();
        if style.has_active_two_ink() {
            range.include(encode_dab_rgb(style.second_color, space, style.blend_space, style.mode));
            range.include(style.second_color);
        }
        if let Some(rgb) = style.stroke_color
            && (style.has_active_two_ink()
                || style.active_ribbon_color().is_some()
                || style.tip_colors.iter().any(|c| !matches!(c, Some(layer_core::PictureColor::Picture))))
        {
            range.include(encode_dab_rgb(rgb, space, style.blend_space, style.mode));
            range.include(rgb);
        }
        let mode = range.mode();
        if style.has_active_picture() && srgb_picture_exceeds_unit(space) {
            max_storage(mode, StorageMode::ColorHdr16)
        } else {
            mode
        }
    } else if needs_per_dab_blend(style, is_mask) {
        if depth.is_float() && blend_mode_may_exceed_unit(style.rendering.blend_mode) {
            StorageMode::ColorF32
        } else {
            StorageMode::ColorSdr
        }
    } else {
        StorageMode::Scalar
    }
}

pub(crate) fn classify_storage_for(
    style: &DabStyle,
    dabs: &[Dab],
    is_mask: bool,
    space: RgbSpace,
    depth: SampleDepth,
    existing: Option<(StorageMode, [f32; 3])>,
) -> StorageMode {
    if needs_f32_storage(style, is_mask) { return StorageMode::ColorF32; }
    let existing_mode = existing.map_or(StorageMode::Scalar, |(m, _)| m);
    let floor = style_storage(style, is_mask, space, depth);
    let rule = style.rendering.accumulation;
    let first_fed = dabs.iter().find(|d| dab_is_fed(rule, d));
    let Some(first_fed) = first_fed else {
        return if !is_mask && (style.stamp_wet_mix() || style.has_active_picture_colors()) {
            max_storage(floor, existing_mode)
        } else {
            existing_mode
        };
    };
    if dabs.iter().any(|d| dab_needs_f32_coverage(rule, &hairline(*d, style, 0))) {
        return StorageMode::ColorF32;
    }
    if is_mask || style.mode == DabMode::Erase {
        return match existing {
            Some((StorageMode::ColorF32, _)) => StorageMode::ColorF32,
            _ => StorageMode::Scalar,
        };
    }
    if style.stamp_wet_mix() {
        return max_storage(floor, existing_mode);
    }
    if style.has_active_picture_colors() || needs_per_dab_blend(style, is_mask) {
        let range = classify_color_range(style, dabs, space, existing.map(|(_, rgb)| rgb));
        return max_storage(max_storage(range, floor), existing_mode);
    }
    let first = encode_dab_rgb(
        [first_fed.color_rgba_linear[0], first_fed.color_rgba_linear[1], first_fed.color_rgba_linear[2]],
        space,
        style.blend_space,
        style.mode,
    );
    match existing {
        None | Some((StorageMode::Scalar | StorageMode::ReducedSingle | StorageMode::ReducedAnchor4, _)) => {
            let base = existing.map_or(first, |(_, rgb)| rgb);
            let varying = dabs.iter().filter(|d| dab_is_fed(rule, d)).any(|d| {
                encode_dab_rgb(
                    [d.color_rgba_linear[0], d.color_rgba_linear[1], d.color_rgba_linear[2]],
                    space,
                    style.blend_space,
                    style.mode,
                ) != base
            });
            if !varying {
                StorageMode::Scalar
            } else {
                classify_color_range(style, dabs, space, existing.map(|(_, rgb)| rgb))
            }
        }
        Some((current, _)) => max_storage(classify_color_range(style, dabs, space, None), current),
    }
}

pub(crate) fn classify_storage(
    style: &DabStyle,
    dabs: &[Dab],
    is_mask: bool,
    space: RgbSpace,
    depth: SampleDepth,
) -> StorageMode {
    classify_storage_for(style, dabs, is_mask, space, depth, None)
}

pub(crate) fn first_fed_rgb(style: &DabStyle, dabs: &[Dab], space: RgbSpace) -> Option<[f32; 3]> {
    let rule = style.rendering.accumulation;
    dabs.iter().find(|d| !d.is_second_tip() && dab_is_fed(rule, d)).map(|d| {
        encode_dab_rgb([d.color_rgba_linear[0], d.color_rgba_linear[1], d.color_rgba_linear[2]], space, style.blend_space, style.mode)
    })
}

pub(crate) struct BatchDecision {
    pub storage: StorageMode,
    pub first_rgb: Option<[f32; 3]>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct RawStorageSlice {
    pub range: (usize, usize),
    pub storage: StorageMode,
    pub first_rgb: Option<[f32; 3]>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct BatchSlices(pub [RawStorageSlice; 4], pub usize);

impl BatchSlices {
    pub(crate) fn single(entry: RawStorageSlice) -> Self { Self([entry; 4], 1) }
    pub(crate) fn empty() -> Self { Self([RawStorageSlice { range: (0, 0), storage: StorageMode::Scalar, first_rgb: None }; 4], 0) }
    pub(crate) fn push(&mut self, entry: RawStorageSlice) { self.0[self.1] = entry; self.1 += 1; }
    pub(crate) fn as_slice(&self) -> &[RawStorageSlice] { &self.0[..self.1] }
}

pub(crate) fn filter_active_dabs<'a>(
    style: &DabStyle,
    dabs: &'a [Dab],
    extent: [u32; 2],
) -> std::borrow::Cow<'a, [Dab]> {
    let rule = style.rendering.accumulation;
    let ok = |contact: &&[Dab]| contact.iter().any(|d| {
        !d.is_second_tip()
            && dab_is_fed(rule, d)
            && layer_render::stamp_dab_full_pixel_bounds(d, style, extent, 0).is_some()
    });
    let contacts = dabs.chunks(style.copies());
    if contacts.clone().all(|contact| ok(&contact)) {
        std::borrow::Cow::Borrowed(dabs)
    } else {
        std::borrow::Cow::Owned(contacts.filter(ok).flatten().copied().collect())
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn classify_batch_dabs(
    style: &DabStyle,
    dabs: &[Dab],
    extent: [u32; 2],
    is_mask: bool,
    space: RgbSpace,
    depth: SampleDepth,
    existing: Option<(StorageMode, [f32; 3])>,
) -> BatchDecision {
    let active_dabs = filter_active_dabs(style, dabs, extent);
    let storage = classify_storage_for(style, &active_dabs, is_mask, space, depth, existing);
    BatchDecision { storage, first_rgb: first_fed_rgb(style, &active_dabs, space) }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_batch_slices(
    style: &DabStyle, dabs: &[Dab], extent: [u32; 2], is_mask: bool, space: RgbSpace,
    depth: SampleDepth, existing: Option<(StorageMode, [f32; 3])>, allow_split: bool,
) -> BatchSlices {
    if !allow_split || needs_f32_storage(style, is_mask) || !dabs.iter().any(|d| !d.is_second_tip() && d.live.has_colors) {
        let dec = classify_batch_dabs(style, dabs, extent, is_mask, space, depth, existing);
        return BatchSlices::single(RawStorageSlice { range: (0, dabs.len()), storage: dec.storage, first_rgb: dec.first_rgb });
    }
    let (copies, rule, floor) = (style.copies().max(1), style.rendering.accumulation, style_storage(style, is_mask, space, depth));
    let mut cur_mode = existing.map_or(floor, |(m, _)| max_storage(if m.is_reduced() { StorageMode::Scalar } else { m }, floor));
    let (mut stroke_rgb, mut slice_rgb, mut cur_start, mut cur_has_primary) = (existing.map(|(_, r)| r), None, 0usize, false);
    let (mut first_base, mut same_run, mut out) = (None, true, BatchSlices::empty());

    for (group_idx, group) in dabs.chunks(copies).enumerate() {
        if !group.iter().any(|d| !d.is_second_tip() && dab_is_fed(rule, d) && layer_render::stamp_dab_full_pixel_bounds(d, style, extent, 0).is_some()) {
            continue;
        }
        let first_fed = group.iter().find(|d| !d.is_second_tip() && dab_is_fed(rule, d)).unwrap();
        let group_rgb = encode_dab_rgb([first_fed.color_rgba_linear[0], first_fed.color_rgba_linear[1], first_fed.color_rgba_linear[2]], space, style.blend_space, style.mode);
        let group_base = first_fed.live.base_colors();
        let next_mode = max_storage(classify_storage_for(style, group, is_mask, space, depth, stroke_rgb.map(|r| (cur_mode, r))), cur_mode);
        if !cur_has_primary {
            (cur_mode, slice_rgb, first_base, same_run, cur_has_primary) = (next_mode, Some(group_rgb), Some(group_base), true, true);
            stroke_rgb.get_or_insert(group_rgb);
            continue;
        }
        let same_base = first_base.is_some_and(|fb| {
            group.iter().filter(|d| !d.is_second_tip() && dab_is_fed(rule, d)).all(|d| d.live.base_colors() == fb)
        });
        if next_mode.rank() > cur_mode.rank() {
            if same_base && same_run { cur_mode = next_mode; } else {
                let cut = group_idx * copies;
                out.push(RawStorageSlice { range: (cur_start, cut), storage: cur_mode, first_rgb: slice_rgb });
                (cur_start, cur_mode, slice_rgb, first_base, same_run) = (cut, next_mode, Some(group_rgb), Some(group_base), true);
            }
        } else if !same_base { same_run = false; }
    }
    let final_mode = if cur_has_primary { cur_mode } else if let Some((m, _)) = existing {
        if !is_mask && (style.stamp_wet_mix() || style.has_active_picture_colors()) { max_storage(floor, m) } else { m }
    } else { floor };
    out.push(RawStorageSlice { range: (cur_start, dabs.len()), storage: final_mode, first_rgb: slice_rgb });
    out
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct BatchGrain {
    pub eg: layer_core::StampGrainEligibility,
    pub has_grain: bool,
    pub moving_grain: bool,
    pub fractional_ceiling: bool,
    pub grain_varies: bool,
}

pub(crate) fn resolve_batch_grain(style: &DabStyle, dabs: &[Dab], relief: f32) -> BatchGrain {
    let eg = style.grain_eligibility();
    if !eg.per_dab() || relief <= 0.0 {
        return BatchGrain { eg, has_grain: false, moving_grain: false, fractional_ceiling: false, grain_varies: false };
    }
    let base_depth = style.grain.as_ref().map_or(0.0, |g| (g.depth * relief).clamp(0.0, 1.0));
    let (mut any_depth, mut varies, mut any_streaks) = (false, false, false);
    for d in dabs.iter().filter(|d| !d.is_second_tip()) {
        let depth = (d.material[0] * relief).clamp(0.0, 1.0);
        any_depth |= depth > 0.0;
        varies |= depth != base_depth;
        any_streaks |= d.material[3] > 0.0;
    }
    let colored_strip = style.active_ribbon_color().is_some();
    let has_grain = eg.per_dab() && relief > 0.0 && (eg.contact || base_depth > 0.0 || any_depth || colored_strip);
    let moving_grain = has_grain && eg.is_local();
    let fractional_ceiling = has_grain && eg.ceiling_rule && (eg.fractional_ceiling || (eg.contact && any_streaks));
    BatchGrain { eg, has_grain, moving_grain, fractional_ceiling, grain_varies: has_grain && (eg.contact || varies) }
}

pub(crate) fn classify_packing_for(
    style: &DabStyle,
    active_dabs: &[Dab],
    storage: StorageMode,
    relief: f32,
    reduced_pitch: Option<u32>,
) -> (BatchGrain, bool) {
    let mut bg = resolve_batch_grain(style, active_dabs, relief);
    if reduced_pitch.is_some() {
        bg.has_grain = false;
        bg.moving_grain = false;
        bg.fractional_ceiling = false;
        bg.grain_varies = false;
    }
    let discontinuous = bg.has_grain
        && (bg.eg.contact
            || style.grain.as_ref().is_some_and(|g| matches!(g.mode, GrainBlendMode::HardMix | GrainBlendMode::Compare)));
    let has_extra = reduced_pitch.is_none()
        && (storage != StorageMode::Scalar || bg.grain_varies || bg.moving_grain || discontinuous || style.ordered_stamp);
    (bg, has_extra)
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn bin_dabs(
    style: &DabStyle, dabs: &[Dab], extent: [u32; 2], tip: TipMetrics, space: RgbSpace,
    storage: StorageMode, relief: f32, grain_tile: [f32; 4], grain_axes: [f32; 4],
    grain_extent: [u32; 2], reduced_pitch: Option<u32>,
) -> BinnedBatch {
    bin_dabs_shifted(
        style, dabs, extent, tip, space, storage, relief,
        grain_tile, grain_axes, grain_extent, reduced_pitch, 0, None, 0, None, None,
    )
}

type DabBound = (u32, u32, u32, u32, f32, Option<[f32; 4]>);

fn dab_tiles(
    bounds: &[DabBound], encoded: &[CompactDab], tile_size: u32, pad: u32, extent: [u32; 2], idx: usize,
) -> impl Iterator<Item = [u32; 2]> {
    let (x0, y0, x1, y1, radius2, oriented_rect) = bounds[idx];
    let [cx, cy, ax0, ax1] = encoded[idx].c_ax;
    let (ay0, ay1) = (f32::from_bits(encoded[idx].ay_packed[0]), f32::from_bits(encoded[idx].ay_packed[1]));
    let (side, pad_f) = (tile_size as f32, pad as f32);
    (y0..y1).flat_map(move |ty| {
        let mut row = x0..x1;
        if radius2.is_finite() {
            let dy = ((cy - (ty as f32 + 0.5) * side).abs() - 0.5 * side).max(0.0);
            let dx = (radius2 - dy * dy).max(0.0).sqrt() + 1.0;
            row.start = x0.max((cx - dx).floor() as u32 / tile_size);
            row.end = x1.min(((cx + dx).ceil() as u32).div_ceil(tile_size));
        }
        let (py0, py1) = (ty * tile_size, ((ty + 1) * tile_size).min(extent[1]));
        let (my, hy) = (0.5 * (py0 + py1) as f32 - cy, 0.5 * (py1 - py0) as f32 + pad_f);
        row.filter(move |&tx| {
            let Some([lx0, ly0, lx1, ly1]) = oriented_rect else { return true; };
            let (px0, px1) = (tx * tile_size, ((tx + 1) * tile_size).min(extent[0]));
            let (mx, hx) = (0.5 * (px0 + px1) as f32 - cx, 0.5 * (px1 - px0) as f32 + pad_f);
            let (mid_u, rad_u) = (mx * ax0 + my * ax1, hx * ax0.abs() + hy * ax1.abs());
            let (mid_v, rad_v) = (mx * ay0 + my * ay1, hx * ay0.abs() + hy * ay1.abs());
            mid_u + rad_u >= lx0 && mid_u - rad_u <= lx1 && mid_v + rad_v >= ly0 && mid_v - rad_v <= ly1
        })
        .map(move |tx| [tx, ty])
    })
}

#[derive(Clone, Copy)]
struct SlotRow { x0: u32, len: u32, offset: usize }

struct SlotGrid { side: u32, cells: usize, y0: u32, rows: Vec<SlotRow>, slots: Vec<u32>, data: Vec<u32> }

impl SlotGrid {
    fn new(bounds: &[DabBound], tile_size: u32) -> Self {
        let side = SLOT_SIDE / tile_size;
        let cells = (side as usize).checked_mul(side as usize).expect("slot cells overflow");
        let (mut y0, mut y1) = (u32::MAX, 0u32);
        for b in bounds.iter().filter(|b| b.0 < b.2 && b.1 < b.3) {
            y0 = y0.min(b.1 / side);
            y1 = y1.max(b.3.div_ceil(side));
        }
        let mut rows = vec![SlotRow { x0: u32::MAX, len: 0, offset: 0 }; y1.saturating_sub(y0) as usize];
        for b in bounds.iter().filter(|b| b.0 < b.2 && b.1 < b.3) {
            let (sx0, sx1) = (b.0 / side, b.2.div_ceil(side));
            for row in &mut rows[(b.1 / side - y0) as usize..(b.3.div_ceil(side) - y0) as usize] {
                row.x0 = row.x0.min(sx0);
                row.len = row.len.max(sx1);
            }
        }
        let mut total = 0usize;
        for row in &mut rows {
            if row.len > row.x0 {
                row.len -= row.x0;
                row.offset = total;
                total = total.checked_add(row.len as usize).expect("stamp slot grid overflow");
            } else {
                *row = SlotRow { x0: 0, len: 0, offset: total };
            }
        }
        Self { side, cells, y0, rows, slots: vec![0; total], data: Vec::new() }
    }
    fn at(&self, [tx, ty]: [u32; 2]) -> (usize, usize) {
        let row = self.rows[(ty / self.side - self.y0) as usize];
        (row.offset + (tx / self.side - row.x0) as usize,
         (ty % self.side) as usize * self.side as usize + (tx % self.side) as usize)
    }
    fn cell_index(&self, tile: [u32; 2]) -> usize { let (si, local) = self.at(tile); (self.slots[si] as usize - 1) * self.cells + local }
    fn cell_mut(&mut self, tile: [u32; 2]) -> &mut u32 {
        let (si, local) = self.at(tile);
        if self.slots[si] == 0 {
            let next = self.data.len().checked_add(self.cells).expect("stamp cell grid overflow");
            self.data.resize(next, 0);
            self.slots[si] = (next / self.cells) as u32;
        }
        &mut self.data[(self.slots[si] as usize - 1) * self.cells + local]
    }
    fn finish<T>(&mut self, batch: &mut BinnedBatch<T>, mut emit: impl FnMut(&mut u32) -> Option<T>) {
        batch.touched_slots.reserve(self.data.len() / self.cells);
        batch.sub_tiles.reserve(self.data.len());
        let ts = batch.tile_size;
        for (ry, row) in self.rows.iter().enumerate() {
            let sy = self.y0 + ry as u32;
            for (dx, &slot) in self.slots[row.offset..row.offset + row.len as usize].iter().enumerate() {
                if slot == 0 { continue; }
                let coord = [row.x0 + dx as u32, sy];
                batch.touched_slots.push(coord);
                let base = (slot as usize - 1) * self.cells;
                for (cell, entry) in self.data[base..base + self.cells].iter_mut().enumerate() {
                    if let Some(value) = emit(entry) {
                        batch.sub_tiles.push((coord, [coord[0] * SLOT_SIDE + cell as u32 % self.side * ts, coord[1] * SLOT_SIDE + cell as u32 / self.side * ts], value));
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn prepare_bins<T>(
    style: &DabStyle, dabs: &[Dab], extent: [u32; 2], tip: TipMetrics, space: RgbSpace,
    storage: StorageMode, relief: f32, grain_tile: [f32; 4], grain_axes: [f32; 4],
    grain_extent: [u32; 2], reduced_pitch: Option<u32>, display_shift: u32, stroke_scale: Option<[f32; 2]>,
    first_stroke_dab: u64, tile_clip: Option<([u32; 4], u32)>, edit_stream: Option<&[Dab]>,
) -> (BinnedBatch<T>, Vec<DabBound>) {
    let analytic = matches!(style.tip, BrushTip::AnalyticEllipse);
    let rule = style.rendering.accumulation;
    let direct = storage == StorageMode::ColorF32 && style.stamp_direct_feedback(false);
    let tile_size = if reduced_pitch.is_some() {
        SLOT_SIDE
    } else if let Some((_, forced)) = tile_clip {
        forced
    } else {
        choose_tile_size(style, dabs, extent, display_shift)
    };
    let tx_max = extent[0].div_ceil(tile_size);
    let ty_max = extent[1].div_ceil(tile_size);
    let (cx0, cy0, cx1, cy1) = tile_clip.map_or((0, 0, tx_max, ty_max), |(c, _)| {
        (
            c[0] / tile_size,
            c[1] / tile_size,
            c[2].div_ceil(tile_size).min(tx_max),
            c[3].div_ceil(tile_size).min(ty_max),
        )
    });
    let touches_clip = |(x0, y0, x1, y1): (u32, u32, u32, u32)| {
        x0 / tile_size < cx1 && x1.div_ceil(tile_size) > cx0 && y0 / tile_size < cy1 && y1.div_ceil(tile_size) > cy0
    };
    let copies = style.copies();
    let mut active_with_bounds = Vec::with_capacity(dabs.len());
    let mut sources = Vec::with_capacity(dabs.len());
    let mut has_live_pairs = false;
    for (raw_idx, dab) in dabs.iter().enumerate() {
        if !dab_is_fed(rule, dab) { continue; }
        if layer_render::stamp_dab_full_pixel_bounds(dab, style, extent, display_shift).is_some_and(touches_clip) {
            let b = layer_render::stamp_dab_pixel_bounds_for_style(dab, style, extent, display_shift);
            let hit_id = first_stroke_dab.saturating_add((raw_idx / copies) as u64 + 1).min(u64::from(u32::MAX)) as u32;
            has_live_pairs |= dab.live.has_colors;
            active_with_bounds.push((*dab, b, hit_id));
            sources.push(raw_idx as u32);
        }
    }
    let packing_set: Vec<Dab> = match edit_stream {
        Some(stream) => stream.iter().filter(|d| dab_is_fed(rule, d)
            && layer_render::stamp_dab_full_pixel_bounds(d, style, extent, display_shift).is_some()).copied().collect(),
        None => active_with_bounds.iter().map(|(d, _, _)| *d).collect(),
    };
    let (bg, has_extra) = classify_packing_for(style, &packing_set, storage, relief, reduced_pitch);
    let (has_grain, moving_grain, fractional_ceiling) = (bg.has_grain, bg.moving_grain, bg.fractional_ceiling);
    let is_contact = has_grain && bg.eg.contact;
    let grain_placement = if moving_grain { bg.eg.placement } else { layer_core::ResolvedGrainPlacement::None };
    let tilt_fade = !style.ordered_stamp && reduced_pitch.is_none() && packing_set.iter().any(dab_has_tilt_fade);
    let has_extra = has_extra || tilt_fade;

    let mut encoded = Vec::with_capacity(active_with_bounds.len());
    let mut extras = Vec::with_capacity(if has_extra { active_with_bounds.len() } else { 1 });
    let mut radii = Vec::with_capacity(active_with_bounds.len());
    let mut bounds = Vec::with_capacity(active_with_bounds.len());
    let turns: Vec<_> = style.symmetry.filter(|_| copies > 1).into_iter().flat_map(|symmetry| symmetry.guide.copies()).collect();
    let pad = reduced_pitch.unwrap_or(0);
    let inv_scale = 1.0 / (1u32 << display_shift) as f32;
    let grain_scale = stroke_scale.unwrap_or([inv_scale, inv_scale]);
    let colored_slots = tip.slot_modes != 0 && storage != StorageMode::Scalar && !analytic;
    let strip_mode = if tip.strip_mode != 0 && storage != StorageMode::Scalar && tip.slot_modes == 0 {
        tip.strip_mode
    } else {
        0
    };
    let second_enc = if colored_slots || (has_live_pairs && moving_grain && strip_mode == 1) {
        crate::dry_material::encode_perceptual_rgb(style.second_color, space)
    } else {
        [0.0; 3]
    };
    let mut second_uniform = None;
    let mut second_tail: Vec<[f32; 4]> = Vec::new();
    let hit_second_enc = |dab: &Dab| {
        if !has_live_pairs || !dab.live.has_colors {
            return second_enc;
        }
        let sec = dab_second_color(style, dab);
        if sec == style.second_color {
            second_enc
        } else {
            crate::dry_material::encode_perceptual_rgb(sec, space)
        }
    };

    for (dab, ink, hit_id) in &active_with_bounds {
        let (min_x, min_y, max_x, max_y) = ink.unwrap_or_default();
        let min_x = min_x.saturating_sub(pad);
        let min_y = min_y.saturating_sub(pad);
        let max_x = max_x.saturating_add(pad).min(extent[0]);
        let max_y = max_y.saturating_add(pad).min(extent[1]);
        let (ax, ay, lod, edge, signed_radii) = encode_dab_geom_shifted(dab, tip.side, style, display_shift);
        radii.push(signed_radii);
        let culls = !tip.bounds.is_empty() && lod >= 0.0 && [ax[0], ax[1], ay[0], ay[1]].into_iter().all(f32::is_finite);
        let clip = if ink.is_none() { Some(None) }
            else { culls.then(|| tip.local_rect(style, lod, edge, has_extra, reduced_pitch.is_some())) };
        let mut dab = *dab;
        if !analytic && lod < 0.0 {
            dab.color_rgba_linear[3] *= tip.coverage_of(&dab);
        }
        let dab = &dab;
        let (mut eff_flow, cap) = dab_flow_cap(rule, dab);
        if direct { eff_flow = (eff_flow * style.opacity.clamp(0.0, 1.0)).clamp(0.0, 1.0); }
        let word7 = if has_extra {
            let dab_lin = [dab.color_rgba_linear[0], dab.color_rgba_linear[1], dab.color_rgba_linear[2]];
            let slot_mode = if colored_slots { tip.slot_mode_of(dab) } else { 0 };
            let rgb = match (slot_mode, strip_mode) {
                (1 | 2, _) if lod < 0.0 => resolve_tiny_tip_rgb(
                    slot_mode,
                    dab_lin,
                    if slot_mode == 1 { hit_second_enc(dab) } else { second_enc },
                    tip.mean_pigment_of(dab),
                    space,
                    style.blend_space,
                ),
                (1, _) | (0, 1) => crate::dry_material::encode_perceptual_rgb(dab_lin, space),
                (2, _) => [0.0; 3],
                _ => encode_dab_rgb(dab_lin, space, style.blend_space, style.mode),
            };
            let extra_hit_id = if has_live_pairs
                && !style.ordered_stamp
                && ((slot_mode == 1 && lod >= 0.0) || (moving_grain && strip_mode == 1))
            {
                let enc = hit_second_enc(dab);
                let uniform = *second_uniform.get_or_insert(enc);
                if enc == uniform {
                    0
                } else {
                    if second_tail.last().is_none_or(|t| [t[0], t[1], t[2]] != enc) {
                        second_tail.push([enc[0], enc[1], enc[2], 0.0]);
                    }
                    (5 * active_with_bounds.len() + second_tail.len() - 1) as u32
                }
            } else {
                *hit_id
            };
            let (gd, grain_xform, goff, glod, softness, interior) = pack_dab_grain_frame(
                style, dab, grain_tile, grain_axes, grain_extent, display_shift, grain_scale, [1.0, 1.0],
                grain_placement, is_contact, relief, false,
            );
            let turn = turns.get(sources[encoded.len()] as usize % copies);
            let [a, b, c, d] = grain_xform;
            let [[a, b], [c, d]] = [[a, b], [c, d]].map(|row| turn.map_or(row, |copy| copy.vector(row)));
            let grain_xform = [a, b, c, d];
            let extra_idx = extras.len() as u32;
            let (fade, post) = if style.ordered_stamp {
                let (gk, post) = ordered_post_params(dab, analytic, signed_radii[1].abs());
                ([goff[0], goff[1], glod, gk], post)
            } else {
                let [fx, fy] = dab_tilt_fade(dab, display_shift);
                let post = if moving_grain || is_contact {
                    [goff[0], goff[1], interior]
                } else {
                    [0.0, 0.0, 0.0]
                };
                ([fx, fy, glod, softness], post)
            };
            extras.push(DabExtra {
                color: [rgb[0], rgb[1], rgb[2], cap],
                params: [lod, edge, gd, eff_flow],
                grain_xform,
                fade_grain_lod: fade,
                post,
                hit_id: extra_hit_id,
            });
            extra_idx
        } else {
            pack2x16float(lod, edge)
        };
        encoded.push(CompactDab {
            c_ax: [dab.center.x * inv_scale, dab.center.y * inv_scale, ax[0], ax[1]],
            ay_packed: [
                ay[0].to_bits(),
                ay[1].to_bits(),
                pack2x16unorm(eff_flow, cap),
                word7,
            ],
        });
        let radius2 = if analytic && style.ordered_stamp && rule == BrushAccumulation::Max
            && storage == StorageMode::Scalar && !has_grain && reduced_pitch.is_none() && style.second_brush.is_none()
        {
            let g = layer_render::ordered_dab_geom(dab, style, display_shift);
            (g.hx + g.pad_x).max(g.hy + g.pad_y).powi(2) / (g.cos * g.cos + g.sin * g.sin)
        } else { f32::INFINITY };
        match clip {
            Some(None) => bounds.push((0, 0, 0, 0, f32::INFINITY, None)),
            other => {
                let x0 = (min_x / tile_size).max(cx0);
                let y0 = (min_y / tile_size).max(cy0);
                let x1 = max_x.div_ceil(tile_size).min(cx1);
                let y1 = max_y.div_ceil(tile_size).min(cy1);
                bounds.push(if x0 < x1 && y0 < y1 {
                    (x0, y0, x1, y1, radius2, other.flatten())
                } else {
                    (0, 0, 0, 0, f32::INFINITY, None)
                });
            }
        }
    }

    if extras.is_empty() {
        extras.push(DabExtra::EMPTY);
    }

    (BinnedBatch {
        tile_size, dabs: Vec::new(), encoded, sources, extras, radii, touched_slots: Vec::new(), pigment_slots: Vec::new(), sub_tiles: Vec::new(),
        has_extra, has_grain, moving_grain, fractional_ceiling, tilt_fade, second_uniform, second_tail,
    }, bounds)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn bin_dabs_shifted(
    style: &DabStyle, dabs: &[Dab], extent: [u32; 2], tip: TipMetrics, space: RgbSpace,
    storage: StorageMode, relief: f32, grain_tile: [f32; 4], grain_axes: [f32; 4],
    grain_extent: [u32; 2], reduced_pitch: Option<u32>, display_shift: u32, stroke_scale: Option<[f32; 2]>,
    first_stroke_dab: u64, tile_clip: Option<([u32; 4], u32)>, edit_stream: Option<&[Dab]>,
) -> BinnedBatch {
    bin_dabs_marked(style, dabs, extent, tip, space, storage, relief, grain_tile, grain_axes, grain_extent, reduced_pitch, display_shift, stroke_scale, first_stroke_dab, tile_clip, edit_stream, None)
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn bin_dabs_marked(
    style: &DabStyle, dabs: &[Dab], extent: [u32; 2], tip: TipMetrics, space: RgbSpace, storage: StorageMode, relief: f32,
    grain_tile: [f32; 4], grain_axes: [f32; 4], grain_extent: [u32; 2], reduced_pitch: Option<u32>, display_shift: u32,
    stroke_scale: Option<[f32; 2]>, first_stroke_dab: u64, tile_clip: Option<([u32; 4], u32)>, edit_stream: Option<&[Dab]>,
    mark_pigment: Option<&dyn Fn(&Dab) -> bool>,
) -> BinnedBatch {
    let (mut batch, bounds) = prepare_bins(
        style, dabs, extent, tip, space, storage, relief, grain_tile, grain_axes,
        grain_extent, reduced_pitch, display_shift, stroke_scale, first_stroke_dab, tile_clip, edit_stream,
    );
    let (pad, copies, mut grid, mut total) = (reduced_pitch.unwrap_or(0), style.copies(), SlotGrid::new(&bounds, batch.tile_size), 0usize);
    let mut pigment_set = std::collections::BTreeSet::new();
    for i in 0..bounds.len() {
        let differs = mark_pigment.is_some_and(|f| f(&dabs[batch.sources[i] as usize]));
        for tile in dab_tiles(&bounds, &batch.encoded, batch.tile_size, pad, extent, i) {
            *grid.cell_mut(tile) += 1;
            if differs { pigment_set.insert([tile[0] / grid.side, tile[1] / grid.side]); }
            total += 1;
        }
    }
    batch.pigment_slots = pigment_set.into_iter().collect();
    let mut cursor = 0u32;
    grid.finish(&mut batch, |count| { let start = cursor; cursor += std::mem::replace(count, start); (cursor != start).then_some(start..cursor) });
    batch.dabs = vec![CompactDab { c_ax: [0.0; 4], ay_packed: [0; 4] }; total];
    let mut contacts = vec![u32::MAX; if copies > 1 { grid.data.len() } else { 0 }];
    for (idx, &dab) in batch.encoded.iter().enumerate() {
        for tile in dab_tiles(&bounds, &batch.encoded, batch.tile_size, pad, extent, idx) {
            let (mut dab, cell) = (dab, grid.cell_index(tile));
            if copies > 1 {
                let contact = batch.sources[idx] / copies as u32;
                let joins = std::mem::replace(&mut contacts[cell], contact) == contact;
                dab.ay_packed[0] = dab.ay_packed[0] & !JOINS_CONTACT | if joins { JOINS_CONTACT } else { 0 };
            }
            batch.dabs[grid.data[cell] as usize] = dab;
            grid.data[cell] += 1;
        }
    }
    batch
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn bin_wet_dabs(
    style: &DabStyle, dabs: &[Dab], extent: [u32; 2], tip: TipMetrics, space: RgbSpace,
    storage: StorageMode, relief: f32, grain_tile: [f32; 4], grain_axes: [f32; 4],
    grain_extent: [u32; 2], stroke_scale: Option<[f32; 2]>, tile_clip: Option<([u32; 4], u32)>,
) -> WetBatch {
    let (mut batch, bounds) = prepare_bins(
        style, dabs, extent, tip, space, storage, relief, grain_tile, grain_axes,
        grain_extent, None, 0, stroke_scale, 0, tile_clip, None,
    );
    let n = batch.encoded.len();
    assert!(n == batch.sources.len() && n == batch.radii.len() && (n == 0 || (batch.has_extra && batch.extras.len() == n)));
    assert!(n <= layer_render::MAX_WET_STAMP_PLOTS, "wet batch has {n} plots");
    let mut grid = SlotGrid::new(&bounds, batch.tile_size);
    for i in 0..n {
        for tile in dab_tiles(&bounds, &batch.encoded, batch.tile_size, 0, extent, i) { *grid.cell_mut(tile) |= 1u32 << i; }
    }
    grid.finish(&mut batch, |mask| (*mask != 0).then_some(*mask));
    batch
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[allow(clippy::too_many_arguments)]
    fn ref_bin_dabs(
        style: &DabStyle, dabs: &[Dab], extent: [u32; 2], tip: TipMetrics, space: RgbSpace,
        storage: StorageMode, relief: f32, grain_tile: [f32; 4], grain_axes: [f32; 4],
        grain_extent: [u32; 2], reduced_pitch: Option<u32>, display_shift: u32, stroke_scale: Option<[f32; 2]>,
        first_stroke_dab: u64, tile_clip: Option<([u32; 4], u32)>, edit_stream: Option<&[Dab]>,
    ) -> BinnedBatch {
        let (mut batch, bounds) = prepare_bins(
            style, dabs, extent, tip, space, storage, relief, grain_tile, grain_axes,
            grain_extent, reduced_pitch, display_shift, stroke_scale, first_stroke_dab, tile_clip, edit_stream,
        );
        let (pad, copies) = (reduced_pitch.unwrap_or(0), style.copies());
        let mut by_key: BTreeMap<[u32; 4], Vec<(usize, CompactDab)>> = BTreeMap::new();
        for (idx, &dab) in batch.encoded.iter().enumerate() {
            for [tx, ty] in dab_tiles(&bounds, &batch.encoded, batch.tile_size, pad, extent, idx) {
                let (sx, sy) = ((tx * batch.tile_size) / SLOT_SIDE, (ty * batch.tile_size) / SLOT_SIDE);
                by_key.entry([sy, sx, ty, tx]).or_default().push((idx, dab));
            }
        }
        for ([sy, sx, ty, tx], hits) in by_key {
            let slot = [sx, sy];
            if batch.touched_slots.last() != Some(&slot) { batch.touched_slots.push(slot); }
            let start = batch.dabs.len() as u32;
            let mut last_contact = None;
            for (idx, mut dab) in hits {
                if copies > 1 {
                    let contact = batch.sources[idx] / copies as u32;
                    let joins = last_contact == Some(contact);
                    last_contact = Some(contact);
                    dab.ay_packed[0] = dab.ay_packed[0] & !JOINS_CONTACT | if joins { JOINS_CONTACT } else { 0 };
                }
                batch.dabs.push(dab);
            }
            batch.sub_tiles.push((slot, [tx * batch.tile_size, ty * batch.tile_size], start..batch.dabs.len() as u32));
        }
        batch
    }

    fn test_dab(x: f32, y: f32, r: f32, flow: f32) -> Dab {
        Dab {
            center: layer_core::Point { x, y },
            radii: [r, r],
            rotation: [1.0, 0.0],
            motion: [1.0, 0.0],
            texture_sign: [1.0, 1.0],
            hardness: 0.8,
            flow,
            dilution: 0.2,
            color_rgba_linear: [0.3, 0.5, 0.7, 1.0],
            previous: [0.0; 4],
            contact: [1.0; 4],
            previous_contact: [0.0; 4],
            material: [0.0, 0.5, 1.0, 0.0],
            live: Default::default(),
        }
    }

    fn assert_dry_matches(label: &str, actual: &BinnedBatch, expected: &BinnedBatch) {
        assert_eq!(actual.tile_size, expected.tile_size, "{label}: tile_size");
        assert_eq!(actual.touched_slots, expected.touched_slots, "{label}: touched_slots");
        assert_eq!(actual.sub_tiles, expected.sub_tiles, "{label}: sub_tiles");
        assert_eq!(actual.sources, expected.sources, "{label}: sources");
        assert_eq!(actual.radii, expected.radii, "{label}: radii");
        assert_eq!(actual.dabs.len(), expected.dabs.len(), "{label}: dabs len");
        for (i, (a, e)) in actual.dabs.iter().zip(&expected.dabs).enumerate() {
            assert_eq!(a.c_ax.map(f32::to_bits), e.c_ax.map(f32::to_bits), "{label}: dab {i} c_ax");
            assert_eq!(a.ay_packed, e.ay_packed, "{label}: dab {i} ay_packed");
        }
        assert_eq!(actual.extras.len(), expected.extras.len(), "{label}: extras len");
        for (i, (a, e)) in actual.extras.iter().zip(&expected.extras).enumerate() {
            assert_eq!(a.hit_id, e.hit_id, "{label}: extra {i} hit_id");
            assert_eq!(a.color.map(f32::to_bits), e.color.map(f32::to_bits), "{label}: extra {i} color");
        }
    }

    #[test]
    fn array_binning_matches_reference_order_joins_mirrors_edges_and_modes() {
        let tip = TipMetrics { side: 64, coverage: &[1.0], ..Default::default() };
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        let style = DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
        let mut mirrored = style.clone();
        mirrored.symmetry = Some(layer_render::DabSymmetry {
            guide: layer_core::Symmetry {
                center: layer_core::Point { x: 128.0, y: 128.0 },
                axis: layer_core::Point { x: 0.0, y: 1.0 },
                mode: layer_core::SymmetryMode::Mirror,
                sections: 2,
            },
            placed: true,
        });

        let aba_dabs = vec![
            test_dab(124.0, 128.0, 16.0, 1.0),
            test_dab(132.0, 128.0, 16.0, 1.0),
            test_dab(128.0, 128.0, 16.0, 1.0),
            test_dab(128.0, 128.0, 16.0, 1.0),
            test_dab(124.0, 128.0, 16.0, 1.0),
            test_dab(-200.0, 128.0, 16.0, 1.0),
        ];
        let actual_aba = bin_dabs_shifted(&mirrored, &aba_dabs, [257, 259], tip, RgbSpace::Srgb, StorageMode::ColorHdr16, 0.0, [0.0; 4], [0.0; 4], [1, 1], None, 0, None, 10, None, None);
        let expected_aba = ref_bin_dabs(&mirrored, &aba_dabs, [257, 259], tip, RgbSpace::Srgb, StorageMode::ColorHdr16, 0.0, [0.0; 4], [0.0; 4], [1, 1], None, 0, None, 10, None, None);
        assert_dry_matches("aba mirrored odd edge", &actual_aba, &expected_aba);
        let middle = actual_aba.sub_tiles.iter().find(|(_, o, _)| o[0] <= 128 && o[0] + actual_aba.tile_size > 128 && o[1] <= 128 && o[1] + actual_aba.tile_size > 128).unwrap();
        let joins: Vec<bool> = actual_aba.dabs[middle.2.start as usize..middle.2.end as usize].iter().map(|d| (d.ay_packed[0] & JOINS_CONTACT) != 0).collect();
        assert_eq!(joins, vec![false, true, false, true, false]);

        let zero_bounds = [layer_render::TipBounds::of_bytes(&vec![0u8; 64 * 64], 64, 64)];
        let mut culled_style = style.clone();
        culled_style.tip_bounds = std::sync::Arc::from(zero_bounds.as_slice());
        let culled_tip = TipMetrics { side: 64, coverage: &[0.0], bounds: &zero_bounds, ..Default::default() };
        let empty = bin_dabs_shifted(&style, &[], [257, 259], tip, RgbSpace::Srgb, StorageMode::Scalar, 0.0, [0.0; 4], [0.0; 4], [1, 1], None, 0, None, 0, None, None);
        assert!(empty.sub_tiles.is_empty() && empty.touched_slots.is_empty() && empty.dabs.is_empty() && empty.encoded.is_empty());
        let culled = bin_dabs_shifted(&culled_style, &[test_dab(64.0, 64.0, 16.0, 1.0)], [257, 259], culled_tip, RgbSpace::Srgb, StorageMode::ColorHdr16, 0.0, [0.0; 4], [0.0; 4], [1, 1], None, 0, None, 0, None, None);
        assert!(culled.sub_tiles.is_empty() && culled.touched_slots.is_empty() && culled.dabs.is_empty() && culled.encoded.len() == 1);

        let spread = vec![test_dab(10.0, 10.0, 12.0, 1.0), test_dab(256.0, 258.0, 12.0, 1.0), test_dab(130.0, 70.0, 40.0, 1.0)];
        for forced in [16u32, 32, 64] {
            let a = bin_dabs_shifted(&style, &spread, [257, 259], tip, RgbSpace::Srgb, StorageMode::Scalar, 0.0, [0.0; 4], [0.0; 4], [1, 1], None, 0, None, 0, Some(([0, 0, 257, 259], forced)), Some(&spread));
            let e = ref_bin_dabs(&style, &spread, [257, 259], tip, RgbSpace::Srgb, StorageMode::Scalar, 0.0, [0.0; 4], [0.0; 4], [1, 1], None, 0, None, 0, Some(([0, 0, 257, 259], forced)), Some(&spread));
            assert_dry_matches(&format!("forced {forced}"), &a, &e);
        }
        let a_red = bin_dabs_shifted(&style, &spread, [257, 259], tip, RgbSpace::Srgb, StorageMode::Scalar, 0.0, [0.0; 4], [0.0; 4], [1, 1], Some(4), 0, None, 0, None, None);
        let e_red = ref_bin_dabs(&style, &spread, [257, 259], tip, RgbSpace::Srgb, StorageMode::Scalar, 0.0, [0.0; 4], [0.0; 4], [1, 1], Some(4), 0, None, 0, None, None);
        assert_dry_matches("reduced pitch", &a_red, &e_red);
        let a_shift = bin_dabs_shifted(&style, &spread, [65, 65], tip, RgbSpace::Srgb, StorageMode::ColorHdr16, 0.0, [0.0; 4], [0.0; 4], [1, 1], None, 2, None, 0, None, None);
        let e_shift = ref_bin_dabs(&style, &spread, [65, 65], tip, RgbSpace::Srgb, StorageMode::ColorHdr16, 0.0, [0.0; 4], [0.0; 4], [1, 1], None, 2, None, 0, None, None);
        assert_dry_matches("display shift 2", &a_shift, &e_shift);
    }

    #[test]
    fn wet_binning_masks_match_dry_ranges_including_bit_31_symmetry_empty_ink_and_strip_clip() {
        let compare_wet_to_dry = |label: &str, style: &DabStyle, dabs: &[Dab], extent: [u32; 2], tip: TipMetrics, tile_clip: Option<([u32; 4], u32)>| {
            let dry = bin_dabs_shifted(style, dabs, extent, tip, RgbSpace::Srgb, StorageMode::ColorHdr16, 0.0, [0.0; 4], [0.0; 4], [1, 1], None, 0, None, 0, tile_clip, None);
            let wet = bin_wet_dabs(style, dabs, extent, tip, RgbSpace::Srgb, StorageMode::ColorHdr16, 0.0, [0.0; 4], [0.0; 4], [1, 1], None, tile_clip);
            assert!(wet.dabs.is_empty(), "{label}: wet batch skips compact dab stream");
            assert_eq!(wet.tile_size, dry.tile_size, "{label}: tile_size");
            assert_eq!(wet.touched_slots, dry.touched_slots, "{label}: touched_slots");
            assert_eq!(wet.sources, dry.sources, "{label}: sources");
            assert_eq!(wet.radii, dry.radii, "{label}: radii");
            assert_eq!(wet.encoded.len(), dry.encoded.len(), "{label}: encoded len");
            assert_eq!(wet.extras.len(), dry.extras.len(), "{label}: extras len");
            let expected_tiles: Vec<([u32; 2], [u32; 2], u32)> = dry.sub_tiles.iter().map(|(slot, origin, range)| {
                let mut mask = 0u32;
                for cd in &dry.dabs[range.start as usize..range.end as usize] {
                    mask |= 1u32 << (cd.ay_packed[3] as usize);
                }
                (*slot, *origin, mask)
            }).collect();
            assert_eq!(wet.sub_tiles, expected_tiles, "{label}: sub_tiles masks");
            wet
        };

        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        brush.wet_mix = layer_core::BrushWetMix { pull: 0.5, dilution: 0.2, ..Default::default() };
        let style = DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
        let tip = TipMetrics { side: 64, coverage: &[1.0], ..Default::default() };

        let dabs_32: Vec<Dab> = (0..32).map(|i| test_dab(32.0 + (i as f32) * 2.0, 32.0, 20.0, 1.0)).collect();
        let wet_32 = compare_wet_to_dry("32 plots bit 31", &style, &dabs_32, [256, 128], tip, None);
        assert!(wet_32.sub_tiles.iter().any(|(_, _, m)| (m & (1u32 << 31)) != 0), "bit 31 must be set");

        let mut sym = style.clone();
        sym.symmetry = Some(layer_render::DabSymmetry {
            guide: layer_core::Symmetry {
                center: layer_core::Point { x: 64.0, y: 64.0 },
                axis: layer_core::Point { x: 0.0, y: 1.0 },
                mode: layer_core::SymmetryMode::Rotate,
                sections: 4,
            },
            placed: true,
        });
        let sym_dabs = vec![
            test_dab(32.0, 32.0, 16.0, 1.0),
            test_dab(-200.0, 32.0, 16.0, 1.0),
            test_dab(96.0, 32.0, 16.0, 1.0),
            test_dab(96.0, -200.0, 16.0, 1.0),
        ];
        compare_wet_to_dry("filtered symmetry", &sym, &sym_dabs, [128, 128], tip, None);

        let right_only = [layer_render::TipBounds::of_bytes(&{
            let mut m = vec![0u8; 64 * 64];
            for y in 0..64 { for x in 48..64 { m[y * 64 + x] = 255; } }
            m
        }, 64, 64)];
        let mut sparse = style.clone();
        sparse.tip = BrushTip::Mask(layer_core::AssetId::from("test:sparse"));
        sparse.tip_bounds = std::sync::Arc::from(right_only.as_slice());
        let sparse_tip = TipMetrics { side: 64, coverage: &[0.25], bounds: &right_only, ..Default::default() };
        let empty_ink_first = vec![
            Dab { texture_sign: [-1.0, 1.0], ..test_dab(5.0, 32.0, 20.0, 1.0) },
            test_dab(64.0, 32.0, 20.0, 1.0),
        ];
        let wet_sparse = compare_wet_to_dry("empty ink survivor keeps index", &sparse, &empty_ink_first, [128, 64], sparse_tip, None);
        assert_eq!(wet_sparse.encoded.len(), 2);
        assert!(wet_sparse.sub_tiles.iter().all(|(_, _, m)| (*m & 1) == 0 && (*m & 2) != 0));

        let strip_dabs = vec![test_dab(32.0, 32.0, 20.0, 1.0), test_dab(200.0, 32.0, 20.0, 1.0)];
        let mut wet_strip = compare_wet_to_dry("donor outside strip", &style, &strip_dabs, [256, 64], tip, Some(([0, 0, u32::MAX, u32::MAX], 32)));
        assert!(wet_strip.touched_slots.contains(&[0, 0]) && wet_strip.touched_slots.contains(&[3, 0]));
        wet_strip.sub_tiles.retain(|(_, o, _)| (128..256).contains(&o[0]) && (0..64).contains(&o[1]));
        assert!(!wet_strip.sub_tiles.is_empty());
        assert!(wet_strip.touched_slots.contains(&[0, 0]), "donor outside strip stays in touched_slots");
        wet_strip.sub_tiles.retain(|(_, o, _)| (1024..2048).contains(&o[0]));
        assert!(wet_strip.sub_tiles.is_empty() && !wet_strip.radii.is_empty(), "no-write strip preserves radii");
    }

    #[test]
    fn slot_grid_row_spans_stay_compact_for_opposite_corner_symmetry_copies() {
        let extent = [16384u32, 16384u32];
        let tip = TipMetrics { side: 64, coverage: &[1.0], ..Default::default() };
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        let mut style = DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
        style.symmetry = Some(layer_render::DabSymmetry {
            guide: layer_core::Symmetry {
                center: layer_core::Point { x: 8192.0, y: 8192.0 },
                axis: layer_core::Point { x: 0.0, y: 1.0 },
                mode: layer_core::SymmetryMode::Rotate,
                sections: 2,
            },
            placed: true,
        });
        let corners = [
            test_dab(16.0, 16.0, 10.0, 1.0),
            test_dab(16368.0, 16368.0, 10.0, 1.0),
        ];
        let (prepared, bounds): (BinnedBatch, Vec<DabBound>) = prepare_bins(
            &style, &corners, extent, tip, RgbSpace::Srgb, StorageMode::Scalar, 0.0,
            [0.0; 4], [0.0; 4], [1, 1], None, 0, None, 0, None, None,
        );
        let grid = SlotGrid::new(&bounds, prepared.tile_size);
        assert_eq!(grid.rows.len(), 256);
        assert_eq!(grid.slots.len(), 2);

        let actual = bin_dabs_shifted(
            &style, &corners, extent, tip, RgbSpace::Srgb, StorageMode::Scalar, 0.0,
            [0.0; 4], [0.0; 4], [1, 1], None, 0, None, 0, None, None,
        );
        let expected = ref_bin_dabs(
            &style, &corners, extent, tip, RgbSpace::Srgb, StorageMode::Scalar, 0.0,
            [0.0; 4], [0.0; 4], [1, 1], None, 0, None, 0, None, None,
        );
        assert_eq!(actual.touched_slots, vec![[0, 0], [255, 255]]);
        assert_dry_matches("opposite corner symmetry 16384", &actual, &expected);

        let mut wet_brush = brush;
        wet_brush.wet_mix = layer_core::BrushWetMix { pull: 0.5, dilution: 0.2, ..Default::default() };
        let mut wet_style = DabStyle::for_brush(&wet_brush, layer_core::StrokeTool::Brush);
        wet_style.symmetry = style.symmetry;
        let wet = bin_wet_dabs(
            &wet_style, &corners, extent, tip, RgbSpace::Srgb, StorageMode::ColorHdr16, 0.0,
            [0.0; 4], [0.0; 4], [1, 1], None, None,
        );
        assert_eq!(wet.touched_slots, vec![[0, 0], [255, 255]]);
        assert!(wet.sub_tiles.iter().any(|(s, _, m)| *s == [0, 0] && *m == 1));
        assert!(wet.sub_tiles.iter().any(|(s, _, m)| *s == [255, 255] && *m == 2));
    }
}
