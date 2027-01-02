pub(crate) mod binning;
pub(crate) mod contact;
pub(crate) mod pipelines;
pub(crate) mod pool;
pub(crate) mod qualify;
#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod live_edit_tests;

use crate::{
    GpuRasterError, IdMap, PAGE_SIZE, PixelRect, PipelineDevice, WgpuRasterizer, bindings,
    layer_masks::MaskPage,
    native_tiles::NativeTransfer,
    page_coordinates, page_rect, paper, residency, resident, submission::{self, ColorPass},
};
use binning::{
    AccumUniform, BatchSlices, BinnedBatch, CONTACT_JOB_BASE_U8, CONTACT_JOB_DENSE, CONTACT_JOB_FRESH,
    CONTACT_JOB_HAS_BASE, CompactDab, ContactPromoteParams, ContactSlotJob,
    CopyParams, FINISH_HARD_CUT, FINISH_INVERT_GRAIN,
    FINISH_NO_AA, FINISH_ORDERED, FINISH_PER_STROKE_GRAIN, FINISH_SHARP_GRAIN, FLAG_ALPHA_LOCKED,
    FLAG_CLASSIC_LOD, FLAG_DIRECT_FEEDBACK, FLAG_DIRECT_SEPARATE, FLAG_FRACTIONAL_CEILING,
    FLAG_HAS_EXTRA, FLAG_HAS_GRAIN, FLAG_INVERT_GRAIN, FLAG_MOVING_GRAIN, FLAG_NO_AA,
    FLAG_ORDERED_TIP, FLAG_SECOND_TAIL, FLAG_SHARP_GRAIN, FLAG_TILT_FADE, FinishSecondJob, FinishSecondParams,
    PaperToothUniform, PodBytes, PreviewDab, PreviewParams,
    PromoteParams, PromoteReducedParams, PromoteReducedSlot, RESOLVE_ALPHA_LOCKED,
    RESOLVE_ERASE, RESOLVE_GAMMA_BLEND,
    RESOLVE_HARD_CUT, RESOLVE_HAS_BASE, RESOLVE_INVERT_GRAIN, RESOLVE_MASK, RESOLVE_NO_AA, RESOLVE_ORDERED,
    RESOLVE_PER_STROKE_GRAIN, RESOLVE_PERCEPTUAL, RESOLVE_PITCH_4, RESOLVE_RECURSIVE, RESOLVE_REDUCE_PERCEPTUAL,
    RESOLVE_SHARP_GRAIN, RawStorageSlice, ResolveParams, SwatchReduceParams,
    TileJob, WetBatch, WetDepositUniform, WetPickupDab, WetPickupUniform, WetPlot, WetWalkDab, WetWalkUniform, as_bytes,
    bin_dabs_marked, bin_dabs_shifted, bin_wet_dabs, classify_storage, classify_storage_for, contact_uniform,
    dab_flow_cap, dab_is_fed, dab_pixel_bounds, dab_tilt_fade, encode_dab_rgb, first_fed_rgb,
    grain_lod, grain_mode_code, hairline, hairlines, max_storage, native_quant_params, needs_per_dab_blend,
    pack2x16unorm, pack_dab_grain_frame, paper_tooth_uniform, plan_batch_slices, resolve_batch_grain,
    RULE_UNIFORM_OVER, rule_code, stamp_wet_dab_factors, stroke_grain_transform, stroke_grain_transform_shifted,
    wet_paint_load, wet_unevened,
};
use layer_core::{
    BlendSpace, BrushAccumulation, BrushBlendMode, BrushTip,
    SourceTarget, StrokeId, color::DocumentColor,
    raster::{ContentName, ContentVersion, RasterData, RasterRevision},
};
use layer_render::{
    BrushStampRequest, CanvasRenderer, Dab, DabBatch, DabBatchKind, DabMode, DabStyle, ReadbackImage, StampDisplay,
};
use pipelines::StampPipelines;
use pool::{BlockPool, SLOT_SIDE, SlotPool, SlotRef, StorageMode};
use qualify::{ReducedCert, TipSource};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use wgpu::util::DeviceExt;

#[derive(Debug)]
pub(crate) struct MergeStep { pub stepped: bool, pub pages: usize }

#[derive(Clone, Copy, Debug)]
pub(crate) struct ContactTipSlice {
    pub offset_floats: u32,
    pub shift: u32,
    pub pigment: Option<[f32; 3]>,
}

#[derive(Clone, Debug)]
pub(crate) struct ContactTipPage {
    pub page: [u32; 2],
    pub offset_floats: u32,
    pub local: PixelRect,
    pub dabs: std::ops::Range<u32>,
    pub fresh: bool,
}

pub(crate) fn contact_tip_shift(local_level: u32, tail_cap: u32, exact: bool) -> u32 {
    if exact { 0 } else { local_level.min(tail_cap).min(8) }
}

pub(crate) fn contact_tip_page_floats(shift: u32) -> u32 {
    let side = PAGE_SIZE >> shift.min(8);
    side * side
}

pub(crate) fn contact_tail_level_cap(batches: &[DabBatch], dabs: &[Dab]) -> u32 {
    batches
        .iter()
        .map(|b| crate::reduced_preview_level_cap(b, dabs))
        .min()
        .unwrap_or(u32::MAX)
}

pub(crate) fn contact_accum_variant(style: &DabStyle) -> usize {
    usize::from(style.copies() > 1) | (usize::from(style.hard_contact()) << 1)
}
const MAX_DRY_STAMP_SUBTILES_PER_DISPATCH: usize = 524_288;
const PREVIEW_SLOT_BIT: u32 = 0x4000_0000;
const EDGE_IMAGE_SIDE: u32 = 8;
struct StampFieldTouched {
    touched_slots: Vec<[u32; 2]>,
    page_rects: IdMap<[u32; 2], PixelRect>,
    page_slots: IdMap<[u32; 2], u16>,
}

fn preview_max_slots(device: &PipelineDevice, mode: StorageMode) -> u32 {
    let cap = match mode {
        StorageMode::ReducedSingle | StorageMode::Scalar | StorageMode::ContactF32 => 1024,
        StorageMode::ReducedAnchor4 => 512,
        StorageMode::ColorSdr | StorageMode::ColorHdr16 | StorageMode::ColorF32 | StorageMode::ContactMixed => 256,
    };
    SlotPool::max_slots_for(device, mode).min(cap)
}

fn preview_initial_cap(device: &PipelineDevice, mode: StorageMode, count: usize) -> u32 {
    (count as u32)
        .max(SlotPool::INITIAL_SLOTS)
        .next_power_of_two()
        .min(preview_max_slots(device, mode).max(1))
}

fn preview_request_fits(mode: StorageMode, slots: usize, packed: bool, dabs: usize) -> bool {
    mode != StorageMode::ColorF32 || slots <= 128 || (packed && dabs == 1
        && slots as u64 * u64::from(SLOT_SIDE * SLOT_SIDE) <= layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION)
}

pub(crate) fn view_zoom(transform: [f32; 6]) -> f32 {
    crate::display_mips::view_scale(transform).unwrap_or(0.0) as f32
}

pub(crate) use layer_render::{stamp_second_field as second_field, stamp_second_hit as second_hit_dab, stamp_second_style as second_accum_style, stamp_wet_edge as wet_edge};

pub(crate) fn second_tip_assets(style: &DabStyle) -> Vec<layer_core::AssetId> {
    let mut assets = Vec::new();
    if let Some(second) = style.second_brush.as_deref().filter(|s| s.join.is_active() && s.strength > 0.0) {
        assets.extend(second.style.tip.assets().iter().cloned());
        if let Some(tex) = second.style.grain.as_ref().and_then(|g| g.texture.as_ref()) {
            assets.push(tex.clone());
        }
    }
    if let Some(sc) = style.second_color_tip.as_ref().filter(|sc| sc.strength > 0.0)
        && let Some(first) = sc.tip.assets().first()
    {
        assets.push(first.clone());
    }
    assets
}

pub(crate) fn second_needs_finish(style: &DabStyle, grain_depth: f32) -> bool {
    (style.ordered_stamp && style.rendering.wet_edge > 0.0)
        || (style.grain_eligibility().per_stroke() && grain_depth > 0.0)
        || style.rendering.alpha_threshold > 0.0
        || style.opacity < 1.0
}

pub(crate) fn second_may_need_finish(style: &DabStyle) -> bool {
    let depth = style.grain.as_ref().map_or(0.0, |g| g.depth);
    second_needs_finish(style, depth)
}

type FieldSlots = [IdMap<[u32; 2], SlotRef>; 4];
type PreviewFieldSlots = [IdMap<[u32; 2], u32>; 4];
const WET_AMOUNT: usize = 0;
const SECOND_HITS: usize = 1;
const EDGE_DEPTH: usize = 2;
const SECOND_FINISHED: usize = 3;

fn field_slot_count<T>(fields: &[IdMap<[u32; 2], T>; 4]) -> usize {
    fields.iter().map(|field| field.len()).sum()
}

fn drain_field_slots<T>(fields: &mut [IdMap<[u32; 2], T>; 4]) -> Vec<T> {
    fields.iter_mut().flat_map(|field| field.drain()).map(|(_, slot)| slot).collect()
}

fn slot_page(coord: [u32; 2]) -> [u32; 2] {
    [coord[0] / 4, coord[1] / 4]
}

fn dry_color_growth(style: &DabStyle, is_mask: bool) -> bool {
    !is_mask
        && !style.pooled_contact
        && !style.stamp_wet_mix()
        && !style.stamp_direct_feedback(is_mask)
        && style.mode != DabMode::Erase
}

fn scalar_page_reserve(style: &DabStyle, is_mask: bool, storage: StorageMode) -> u32 {
    let primary = u32::from(storage == StorageMode::Scalar);
    let wet_amount = u32::from(style.stamp_wet_mix() && !is_mask);
    let edge = u32::from(wet_edge(style, is_mask));
    let second = match second_field(style, is_mask) {
        Some(sec) => 1 + u32::from(second_may_need_finish(&second_accum_style(style, sec))),
        None => 0,
    };
    (primary + wet_amount + edge + second).max(1) * 16
}

fn mode_page_reserve(style: &DabStyle, is_mask: bool, stroke_storage: StorageMode, mode: StorageMode) -> u32 {
    if mode == StorageMode::Scalar {
        scalar_page_reserve(style, is_mask, stroke_storage)
    } else {
        16
    }
}

fn dispatch_chunks(len: usize, limit: u32) -> impl Iterator<Item = std::ops::Range<usize>> {
    let step = (limit as usize).max(1);
    (0..len).step_by(step).map(move |start| start..(start + step).min(len))
}

pub(crate) fn max_dry_dabs(style: &DabStyle, dabs: &[Dab], pad: u32) -> usize {
    let mut slots_per_dab = ((style.diameter.max(1.0) / SLOT_SIDE as f32).ceil() as usize + 1).pow(2);
    if dabs.iter().any(|dab| dab.live.size_scale != 1.0) {
        let pad = pad as f32;
        for dab in dabs {
            let [hx, hy] = layer_render::stamp_half_extent_full(dab, style, 0);
            let sx = ((2.0 * (hx + pad)).max(1.0) / SLOT_SIDE as f32).ceil() as usize + 1;
            let sy = ((2.0 * (hy + pad)).max(1.0) / SLOT_SIDE as f32).ceil() as usize + 1;
            slots_per_dab = slots_per_dab.max(sx.saturating_mul(sy));
        }
    }
    let copies = style.copies();
    (MAX_DRY_STAMP_SUBTILES_PER_DISPATCH / slots_per_dab.max(1) / copies).max(1) * copies
}

pub(crate) fn accum_variant(style: &DabStyle, is_mask: bool) -> usize {
    [
        (style.ordered_stamp, pipelines::ACCUM_ORDERED),
        (style.grain_eligibility().sharp, pipelines::ACCUM_SHARP),
        (style.stamp_direct_feedback(is_mask), pipelines::ACCUM_DIRECT),
        (style.symmetry.is_some(), pipelines::ACCUM_COPIES),
    ]
    .into_iter()
    .filter_map(|(on, bit)| on.then_some(bit))
    .sum()
}

pub(crate) fn draws_half_pages(depth: layer_core::color::SampleDepth, is_mask: bool) -> bool {
    !is_mask && !depth.is_float()
}

pub(crate) fn wet_resolve_edged(style: &DabStyle) -> bool {
    wet_edge(style, false) || (style.ordered_stamp && pools_wet_paint(style))
}

pub(crate) fn style_resolve_route(style: &DabStyle, is_mask: bool) -> pipelines::ResolveRoute {
    if style.stamp_direct_feedback(is_mask) {
        if style.stamp_direct_separate() { pipelines::ResolveRoute::OrderedDirect } else { pipelines::ResolveRoute::OrderedPacked }
    } else if style.ordered_stamp && (is_mask || !style.stamp_wet_mix()) {
        pipelines::ResolveRoute::OrderedSeparate
    } else if style.stamp_wet_mix() && !is_mask {
        if wet_resolve_edged(style) { pipelines::ResolveRoute::WetEdged } else { pipelines::ResolveRoute::Wet }
    } else if wet_edge(style, is_mask) {
        pipelines::ResolveRoute::PlainEdged
    } else {
        pipelines::ResolveRoute::Plain
    }
}

fn ordered_fast_resolve_possible(style: &DabStyle, is_mask: bool) -> bool {
    !is_mask
        && !style.gamma_blend
        && style.rendering.wet_edge <= 0.0
        && style.rendering.burnt_edge <= 0.0
        && style.rendering.alpha_cutoff_mode != layer_core::AlphaCutoffMode::Hard
        && style.rendering.alpha_threshold <= 0.0
        && !style.alpha_locked
        && style.selection.is_none()
        && second_field(style, is_mask).is_none()
        && !(style.grain_eligibility().per_stroke()
            && style.grain.as_ref().is_some_and(|g| g.depth > 0.0))
        && (style.mode == DabMode::Erase
            || style.rendering.blend_mode == BrushBlendMode::Normal)
}

pub(crate) fn accum_variants(style: &DabStyle, is_mask: bool) -> u32 {
    let variant = accum_variant(style, is_mask);
    let second = second_field(style, is_mask)
        .map_or(0, |second| 1 << accum_variant(&second_accum_style(style, second), false));
    let resolve = match style_resolve_route(style, is_mask) {
        pipelines::ResolveRoute::OrderedPacked => pipelines::RESOLVE_PACKED,
        pipelines::ResolveRoute::OrderedDirect => pipelines::RESOLVE_DIRECT,
        pipelines::ResolveRoute::OrderedSeparate => {
            pipelines::RESOLVE_ORDERED
                | if ordered_fast_resolve_possible(style, is_mask) {
                    pipelines::RESOLVE_FAST_BIT
                } else {
                    0
                }
        }
        pipelines::ResolveRoute::Wet => pipelines::RESOLVE_WET,
        pipelines::ResolveRoute::WetEdged => pipelines::RESOLVE_WET_EDGED,
        pipelines::ResolveRoute::PlainEdged => pipelines::RESOLVE_PLAIN_EDGED,
        pipelines::ResolveRoute::Plain | pipelines::ResolveRoute::Fast => {
            pipelines::RESOLVE_PLAIN | pipelines::RESOLVE_FAST_BIT
        }
        pipelines::ResolveRoute::Contact => 0,
    };
    1 << variant | second | resolve
}

#[allow(clippy::too_many_arguments)]
fn preview_dabs(
    style: &DabStyle, dabs_in: &[Dab], tip: &TipSource, relief: f32,
    grain_tile: [f32; 4], grain_axes: [f32; 4], grain_extent: [u32; 2], doc_step: [f32; 2],
    eg: layer_core::StampGrainEligibility,
) -> (Vec<PreviewDab>, Vec<[f32; 4]>) {
    let analytic = matches!(style.tip, BrushTip::AnalyticEllipse);
    let rule = style.rendering.accumulation;
    let placement = if eg.is_local() { eg.placement } else { layer_core::ResolvedGrainPlacement::None };
    let is_contact = eg.contact;
    let mut out = Vec::with_capacity(dabs_in.len().max(1));
    let mut extents = Vec::with_capacity(dabs_in.len().max(1));
    for dab in dabs_in {
        let mut dab = hairline(*dab, style, 0);
        let (ax, ay, lod, edge, signed_radii) = binning::encode_dab_geom_shifted(&dab, tip.side, style, 0);
        if !analytic && lod < 0.0 {
            dab.color_rgba_linear[3] *= tip.metrics().coverage_of(&dab);
        }
        let dab = &dab;
        let (eff_flow, cap) = dab_flow_cap(rule, dab);
        let (gd, grain_xform, goff, glod, softness, interior) = pack_dab_grain_frame(
            style, dab, grain_tile, grain_axes, grain_extent, 0, [1.0, 1.0], doc_step,
            placement, is_contact, relief, true,
        );
        let (gk, post) = if style.ordered_stamp {
            binning::ordered_post_params(dab, analytic, signed_radii[1].abs())
        } else if is_contact {
            (0.0, [softness, interior, 0.0])
        } else { (0.0, [0.0, 1.0, 0.0]) };
        let [fade_x, fade_y] = if style.ordered_stamp { [0.0; 2] } else { dab_tilt_fade(dab, 0) };
        out.push(PreviewDab {
            c_ax: [dab.center.x, dab.center.y, ax[0], ax[1]],
            ay_packed: [ay[0].to_bits(), ay[1].to_bits(), pack2x16unorm(eff_flow, cap), fade_y.to_bits()],
            extra: [lod, edge, gd, fade_x],
            grain_xform,
            grain_lod: [glod, goff[0], goff[1], gk],
            post: [post[0], post[1], post[2], 0.0],
        });
        let ext = if style.ordered_stamp {
            layer_render::ordered_dab_geom(dab, style, 0).world_bounds(dab.center)
        } else {
            let b = dab.bounds();
            [b.min.x, b.min.y, b.max.x, b.max.y]
        };
        extents.push(ext);
    }
    if out.is_empty() {
        out.push(PreviewDab {
            c_ax: [0.0; 4], ay_packed: [0; 4], extra: [0.0; 4],
            grain_xform: [0.0; 4], grain_lod: [0.0; 4], post: [0.0; 4],
        });
        extents.push([0.0; 4]);
    }
    (out, extents)
}

fn preview_grain_lod(
    grain_tile: [f32; 4], grain_axes: [f32; 4], grain_extent: [u32; 2], bounds: layer_core::Rect, size: [u32; 2],
) -> f32 {
    let dx = (bounds.max.x - bounds.min.x).abs() / size[0].max(1) as f32;
    let dy = (bounds.max.y - bounds.min.y).abs() / size[1].max(1) as f32;
    let rx = ((grain_axes[0] * dx).hypot(grain_axes[2] * dy) / grain_tile[0].max(1e-4)) * grain_extent[0].max(1) as f32;
    let ry = ((grain_axes[1] * dx).hypot(grain_axes[3] * dy) / grain_tile[1].max(1e-4)) * grain_extent[1].max(1) as f32;
    grain_lod([rx, ry])
}

fn push_binned_bounded(
    pass: SwatchPass,
    binned: BinnedBatch,
    pairs: u64,
    limit: u64,
    out: &mut VecDeque<SwatchWork>,
) {
    if binned.sub_tiles.is_empty() { return; }
    if pairs <= limit { out.push_back(SwatchWork::Accum(pass, binned, pairs)); return; }
    let tile_area = u64::from(binned.tile_size).pow(2);
    let mut i = 0;
    while i < binned.sub_tiles.len() {
        let (start_i, mut part_pairs, mut touched) = (i, 0u64, Vec::new());
        while i < binned.sub_tiles.len() {
            let slot = binned.sub_tiles[i].0;
            let (mut j, mut slot_pairs) = (i, 0u64);
            while j < binned.sub_tiles.len() && binned.sub_tiles[j].0 == slot {
                slot_pairs += u64::from(binned.sub_tiles[j].2.end - binned.sub_tiles[j].2.start) * tile_area;
                j += 1;
            }
            if i > start_i && part_pairs + slot_pairs > limit { break; }
            touched.push(slot);
            part_pairs += slot_pairs;
            i = j;
        }
        let (base, end) = (binned.sub_tiles[start_i].2.start, binned.sub_tiles[i - 1].2.end);
        let sub_tiles = binned.sub_tiles[start_i..i].iter()
            .map(|(s, o, r)| (*s, *o, (r.start - base)..(r.end - base)))
            .collect();
        out.push_back(SwatchWork::Accum(pass, BinnedBatch {
            dabs: binned.dabs[base as usize..end as usize].to_vec(),
            extras: binned.extras.clone(), radii: binned.radii.clone(), second_tail: binned.second_tail.clone(),
            encoded: Vec::new(), sources: Vec::new(), touched_slots: touched, pigment_slots: Vec::new(), sub_tiles, ..binned
        }, part_pairs));
    }
}

#[allow(clippy::too_many_arguments)]
fn bin_dabs_bounded(
    pass: SwatchPass,
    style: &DabStyle,
    dabs: &[Dab],
    extent: [u32; 2],
    tip: binning::TipMetrics,
    space: layer_core::color::RgbSpace,
    storage: StorageMode,
    relief: f32,
    grain_tile: [f32; 4],
    grain_axes: [f32; 4],
    grain_extent: [u32; 2],
    stroke_scale: Option<[f32; 2]>,
    limit: u64,
    out: &mut VecDeque<SwatchWork>,
) {
    if dabs.is_empty() { return; }
    let ts = binning::choose_tile_size(style, dabs, extent, 0);
    let mut start = 0usize;
    while start < dabs.len() {
        let (mut end, mut est) = (start, 0u64);
        while end < dabs.len() {
            let p = layer_render::stamp_dab_pixel_bounds_for_style(&dabs[end], style, extent, 0)
                .map_or(0, |(x0, y0, x1, y1)| {
                    u64::from(x1.div_ceil(ts) - x0 / ts) * u64::from(y1.div_ceil(ts) - y0 / ts) * u64::from(ts * ts)
                });
            if end > start && est + p > limit * 3 / 4 { break; }
            est += p;
            end += 1;
        }
        loop {
            let binned = bin_dabs_shifted(
                style, &dabs[start..end], extent, tip, space, storage, relief,
                grain_tile, grain_axes, grain_extent, None, 0, stroke_scale, start as u64, None, None,
            );
            let visits: u64 = binned.sub_tiles.iter().map(|(_, _, s)| u64::from(s.end - s.start)).sum();
            let pairs = visits * u64::from(binned.tile_size).pow(2);
            if pairs > limit && end - start > 1 { end = start + (end - start) / 2; continue; }
            push_binned_bounded(pass, binned, pairs, limit, out);
            break;
        }
        start = end;
    }
}

#[derive(Clone, Copy)]
struct SecondPigmentContext { down_rgb: [f32; 3], space: layer_core::color::RgbSpace, blend_space: BlendSpace, mode: DabMode }
impl SecondPigmentContext {
    fn from_parent(style: &DabStyle, fallback_rgb: [f32; 3], space: layer_core::color::RgbSpace, is_mask: bool) -> Option<Self> {
        second_field(style, is_mask).filter(|s| s.join.paints_outside_main())?;
        Some(Self { down_rgb: stroke_fallback_rgb(style, space).unwrap_or(fallback_rgb), space, blend_space: style.blend_space, mode: style.mode })
    }
    fn differs(&self, dab: &Dab) -> bool { dab.live.has_colors && encode_dab_rgb([dab.color_rgba_linear[0], dab.color_rgba_linear[1], dab.color_rgba_linear[2]], self.space, self.blend_space, self.mode) != self.down_rgb }
}

fn second_resolve_uniforms(
    style: &DabStyle,
    fallback_rgb: [f32; 3],
    space: layer_core::color::RgbSpace,
    second: Option<&layer_render::SecondBrushStyle>,
) -> ([f32; 4], [f32; 4]) {
    let rgb = stroke_fallback_rgb(style, space).unwrap_or(fallback_rgb);
    let color = [rgb[0], rgb[1], rgb[2], style.recursive_opacity.clamp(0.0, 1.0)];
    let params = second.map_or([0.0; 4], |sec| {
        [sec.strength.clamp(0.0, 1.0), f32::from_bits(sec.join as u32), 0.0, 0.0]
    });
    (color, params)
}

const SWATCH_INITIAL_WORK: u64 = layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION / 4;
const SWATCH_MIN_WORK: u64 = 1 << 16;
const SWATCH_MOVING_TARGET_NS: u64 = 5_000_000;
const SWATCH_REST_TARGET_NS: u64 = 25_000_000;
const SWATCH_RATE_WINDOW: usize = 5;

#[derive(Clone, Copy, Debug, Default)]
struct SwatchPace {
    rates: [f64; SWATCH_RATE_WINDOW],
    count: usize,
    next: usize,
    last_used: u64,
}

impl SwatchPace {
    fn observe(&mut self, used: u64, gpu_ns: u64) {
        if used == 0 { return; }
        self.rates[self.next] = used as f64 / gpu_ns as f64;
        self.next = (self.next + 1) % SWATCH_RATE_WINDOW;
        self.count = (self.count + 1).min(SWATCH_RATE_WINDOW);
        self.last_used = used;
    }

    fn budget(&self, moving: bool) -> u64 {
        if self.count == 0 { return SWATCH_INITIAL_WORK; }
        let (mut top, mut second) = (0.0_f64, 0.0_f64);
        for &r in &self.rates[..self.count] {
            if r >= top { (top, second) = (r, top); } else if r > second { second = r; }
        }
        let rate = if self.count > 1 { second } else { top };
        let target = if moving { SWATCH_MOVING_TARGET_NS } else { SWATCH_REST_TARGET_NS };
        let desired = (rate * target as f64).round().clamp(SWATCH_MIN_WORK as f64, (u64::MAX / 2) as f64) as u64;
        let cap = self.last_used.saturating_mul(4).max(SWATCH_INITIAL_WORK);
        desired.min(cap).max(SWATCH_MIN_WORK)
    }
}

type SwatchMark = std::sync::Arc<std::sync::OnceLock<(web_time::Instant, Option<u64>)>>;

struct SwatchStep {
    submission: submission::Submission,
    ahead: SwatchMark,
    submitted: web_time::Instant,
    done: SwatchMark,
    used: u64,
}

impl SwatchStep {
    fn measured_gpu_ns(
        submitted: web_time::Instant,
        ahead: Option<(web_time::Instant, Option<u64>)>,
        done: Option<(web_time::Instant, Option<u64>)>,
    ) -> Option<u64> {
        let (done, done_poll) = done?;
        let start = match ahead {
            Some((ahead, ahead_poll)) if ahead > submitted => {
                if ahead_poll.is_some() && ahead_poll == done_poll { return None; }
                ahead
            }
            _ => submitted,
        };
        Some(done.saturating_duration_since(start).as_nanos().min(u128::from(u64::MAX)) as u64)
    }

    fn gpu_ns(&self) -> Option<u64> {
        Self::measured_gpu_ns(self.submitted, self.ahead.get().copied(), self.done.get().copied())
    }
}

fn swatch_scratch_bytes(
    [sw, sh]: [u32; 2], [dw, dh]: [u32; 2], storage: StorageMode, field_passes: u64,
    emit_rgba: bool, extra_bytes: u64, limits: &wgpu::Limits,
) -> Option<u64> {
    let max_dim = limits.max_texture_dimension_2d;
    if sw == 0 || sh == 0 || sw > max_dim || sh > max_dim { return None; }
    let max_buf = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size);
    let slots = u64::from(sw.div_ceil(SLOT_SIDE)).checked_mul(u64::from(sh.div_ceil(SLOT_SIDE)))?;
    let pool_bytes = slots.checked_mul(storage.slot_bytes())?.max(16);
    let field_bytes = slots.checked_mul(field_passes)?.checked_mul(StorageMode::Scalar.slot_bytes())?;
    let out_tex_bytes = u64::from(sw).checked_mul(u64::from(sh))?.checked_mul(8)?;
    let row_bytes = u64::from(if emit_rgba { dw } else { dw.div_ceil(4) }).checked_mul(4)?;
    let dst_bytes = row_bytes.checked_mul(u64::from(dh))?;
    if pool_bytes > max_buf || field_bytes > max_buf || dst_bytes > max_buf { return None; }
    pool_bytes.checked_add(field_bytes)?.checked_add(out_tex_bytes)?
        .checked_add(dst_bytes.checked_mul(2)?)?.checked_add(extra_bytes)
}

fn decode_reduced_swatch(data: &[u8], [width, height]: [u32; 2], id: u64, emit_rgba: bool, collapse_mono: bool) -> ReadbackImage {
    if collapse_mono && emit_rgba
        && data.as_chunks::<4>().0.iter().all(|px| px[0].abs_diff(px[3]) <= 2 && px[1].abs_diff(px[3]) <= 2 && px[2].abs_diff(px[3]) <= 2)
    {
        return ReadbackImage { request_id: id, width, height, stride: width, bytes: data.as_chunks::<4>().0.iter().map(|px| px[3]).collect() };
    }
    if !emit_rgba {
        let row_bytes = width.div_ceil(4) as usize * 4;
        if row_bytes != width as usize {
            let bytes = data.chunks_exact(row_bytes).take(height as usize).flat_map(|r| &r[..width as usize]).copied().collect();
            return ReadbackImage { request_id: id, width, height, stride: width, bytes };
        }
    }
    ReadbackImage { request_id: id, width, height, stride: if emit_rgba { width * 4 } else { width }, bytes: data.to_vec() }
}

fn contact_resolve_mode_flags(style: &DabStyle, has_base: bool, reduce_perceptual: bool) -> u32 {
    let mut f = 0u32;
    if style.mode == DabMode::Erase { f |= RESOLVE_ERASE; }
    if style.blend_space == BlendSpace::Perceptual { f |= RESOLVE_PERCEPTUAL; }
    if has_base { f |= RESOLVE_HAS_BASE; }
    if reduce_perceptual { f |= RESOLVE_REDUCE_PERCEPTUAL; }
    f
}

#[allow(clippy::too_many_arguments)]
fn resolve_mode_flags(
    style: &DabStyle, is_mask: bool, wet_mix: bool, direct: bool,
    per_stroke_grain: bool, has_base: bool, reduce_perceptual: bool, pitch_4: bool,
) -> u32 {
    let mut f = 0u32;
    for (on, bit) in [
        (style.mode == DabMode::Erase, RESOLVE_ERASE),
        (
            (style.alpha_locked
                || (wet_mix
                    && style.wet_mix.transparency == layer_core::WetTransparency::Keep
                    && (second_field(style, is_mask).is_some()
                        || style.wet_mix.blends_at_stroke(style.rendering.blend_mode))))
                && !is_mask,
            RESOLVE_ALPHA_LOCKED,
        ),
        (style.blend_space == BlendSpace::Perceptual && !is_mask, RESOLVE_PERCEPTUAL),
        (per_stroke_grain, RESOLVE_PER_STROKE_GRAIN),
        (style.grain.as_ref().is_some_and(|g| g.invert), RESOLVE_INVERT_GRAIN),
        (style.grain_eligibility().sharp, RESOLVE_SHARP_GRAIN),
        (!style.rendering.anti_aliasing, RESOLVE_NO_AA),
        (has_base, RESOLVE_HAS_BASE),
        (is_mask, RESOLVE_MASK),
        (reduce_perceptual, RESOLVE_REDUCE_PERCEPTUAL),
        (pitch_4, RESOLVE_PITCH_4),
        (style.ordered_stamp && !direct && (!wet_mix || pools_wet_paint(style)), RESOLVE_ORDERED),
        (style.rendering.alpha_cutoff_mode == layer_core::AlphaCutoffMode::Hard, RESOLVE_HARD_CUT),
        (style.recursive_mixing, RESOLVE_RECURSIVE),
        (style.gamma_blend, RESOLVE_GAMMA_BLEND),
    ] {
        if on { f |= bit; }
    }
    f
}

fn pools_wet_paint(style: &DabStyle) -> bool {
    (style.rendering.wet_edge > 0.0 || style.rendering.burnt_edge > 0.0) && style.wet_mix.lays_paint()
}

fn retire_preview_slots(pool: &mut SlotPool, sub: Option<submission::Submission>, slots: Vec<u32>) {
    match sub {
        Some(s) if s.discarded() => {}
        Some(s) if !s.submitted() && !s.complete() => pool.retire_on_submit(s, slots),
        other => pool.retire(other, slots),
    }
}

#[allow(clippy::too_many_arguments)]
fn is_fast_resolve_style(
    style: &DabStyle,
    is_mask: bool,
    doc_color: DocumentColor,
    per_stroke_grain: bool,
    has_base: Option<bool>,
    blend_code: u32,
) -> bool {
    let ordered_ok = !style.ordered_stamp || ordered_fast_resolve_possible(style, is_mask);
    !is_mask
        && ordered_ok
        && !style.stamp_direct_feedback(is_mask)
        && !style.stamp_wet_mix()
        && second_field(style, is_mask).is_none()
        && style.selection.is_none()
        && !wet_edge(style, is_mask)
        && !per_stroke_grain
        && style.rendering.alpha_threshold <= 0.0
        && !style.alpha_locked
        && !doc_color.depth.is_float()
        && match style.mode {
            DabMode::Erase => has_base.unwrap_or(true),
            DabMode::Paint => {
                (has_base == Some(false) && style.rendering.blend_mode != BrushBlendMode::Shade)
                    || (blend_code & 0xff) <= 1
            }
        }
}

fn preview_slot_coords(dabs: &[Dab], style: &DabStyle, extent: [u32; 2], shift: u32) -> BTreeSet<[u32; 2]> {
    let display_extent = [extent[0].div_ceil(1u32 << shift), extent[1].div_ceil(1u32 << shift)];
    let (sx_max, sy_max) = (display_extent[0].div_ceil(SLOT_SIDE), display_extent[1].div_ceil(SLOT_SIDE));
    let mut slots = BTreeSet::new();
    for &raw_dab in dabs {
        let dab = hairline(raw_dab, style, shift);
        if let Some((x0, y0, x1, y1)) =
            layer_render::stamp_dab_pixel_bounds_for_style(&dab, style, display_extent, shift)
        {
            for sy in y0 / SLOT_SIDE..y1.div_ceil(SLOT_SIDE).min(sy_max) {
                for sx in x0 / SLOT_SIDE..x1.div_ceil(SLOT_SIDE).min(sx_max) {
                    slots.insert([sx, sy]);
                }
            }
        }
    }
    slots
}
fn preview_slot_count(dabs: &[Dab], style: &DabStyle, extent: [u32; 2], shift: u32) -> usize { preview_slot_coords(dabs, style, extent, shift).len() }

#[allow(clippy::too_many_arguments)]
fn choose_preview_display_shift_for(
    view: layer_render::ViewState,
    style: &DabStyle,
    resolve_style: &DabStyle,
    dabs: &[Dab],
    extent: [u32; 2],
    target_storage: StorageMode,
    is_mask: bool,
    grain_depth: f32,
    is_reduced: bool,
    existing_shift: u32,
    doc_color: DocumentColor,
    allow_display_preview: bool,
    max_slots: u32,
) -> u32 {
    if !allow_display_preview || is_reduced {
        return 0;
    }
    let bg = resolve_batch_grain(style, dabs, 1.0);
    let resolve_eg = resolve_style.grain_eligibility();
    let per_stroke_grain = resolve_eg.per_stroke() && grain_depth > 0.0;
    let blend_code = resolve_blend_code(resolve_style, doc_color);
    if !is_fast_resolve_style(
        resolve_style,
        is_mask,
        doc_color,
        per_stroke_grain,
        None,
        blend_code,
    ) {
        return 0;
    }
    let fractional_flow = bg.fractional_ceiling || resolve_eg.fractional_ceiling;
    let associative = match target_storage {
        StorageMode::Scalar => {
            style.rendering.accumulation == BrushAccumulation::Max
                || (style.rendering.accumulation == BrushAccumulation::Flow && !fractional_flow)
        }
        StorageMode::ColorSdr => {
            style.rendering.accumulation == BrushAccumulation::Flow
                && !fractional_flow
                && !needs_per_dab_blend(style, is_mask)
        }
        _ => false,
    };
    if !associative || view_zoom(view.document_to_surface) >= 0.75 {
        return 0;
    }
    let level = crate::display_mips::view_level(view.document_to_surface, 2).unwrap_or(0);
    if level == 0 || extent[0] < 256 || extent[1] < 256 {
        return 0;
    }
    let screen_level = crate::display_mips::view_level(
        view.document_to_surface,
        crate::display_mips::MAX_LEVEL,
    )
    .unwrap_or(level);
    let ceiling = (screen_level + 1).min(crate::display_mips::MAX_LEVEL);
    let limit = max_slots.max(1) as usize;
    if existing_shift != 0 {
        return if (level..=ceiling).contains(&existing_shift)
            && preview_slot_count(dabs, style, extent, existing_shift) <= limit
        {
            existing_shift
        } else {
            0
        };
    }
    let max_dab_diam = dabs
        .iter()
        .fold(0.0_f32, |m, d| m.max(d.radii[0].max(d.radii[1]) * 2.0));
    if style.diameter.max(max_dab_diam) < 256.0 {
        return 0;
    }
    let mut shift = level;
    loop {
        if preview_slot_count(dabs, style, extent, shift) <= limit { return shift; }
        if shift >= ceiling { return level; }
        shift += 1;
    }
}

#[allow(clippy::too_many_arguments)]
fn choose_preview_display_shift(
    view: layer_render::ViewState,
    style: &DabStyle,
    dabs: &[Dab],
    extent: [u32; 2],
    active: &StrokeResources,
    target_storage: StorageMode,
    active_empty: bool,
    doc_color: DocumentColor,
    allow_display_preview: bool,
    max_slots: u32,
) -> u32 {
    if !active.preview_slots.is_empty()
        || (!active_empty && (target_storage != active.storage || active.mixed_primaries))
    {
        return 0;
    }
    let resolve_style = if active_empty { style } else { &active.style };
    choose_preview_display_shift_for(
        view,
        style,
        resolve_style,
        dabs,
        extent,
        target_storage,
        active.is_mask,
        active.grain_depth,
        active.reduced.is_some(),
        active.display_preview_shift,
        doc_color,
        allow_display_preview,
        max_slots,
    )
}

fn init_buf<T: PodBytes>(
    device: &PipelineDevice,
    label: &str,
    data: &[T],
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: as_bytes(data),
        usage,
    })
}

#[derive(Clone, Copy)]
pub(crate) struct ResolveRegion {
    pub src_origin: [u32; 2],
    pub out_origin: [u32; 2],
    pub size: [u32; 2],
    pub valid_size: [u32; 2],
    pub reduce_shift: u32,
    pub reduce_perceptual: bool,
    pub slot_mask: u16,
    pub tone: u32,
}

impl ResolveRegion {
    pub const fn full_page() -> Self {
        Self {
            src_origin: [0, 0],
            out_origin: [0, 0],
            size: [PAGE_SIZE, PAGE_SIZE],
            valid_size: [PAGE_SIZE, PAGE_SIZE],
            reduce_shift: 0,
            reduce_perceptual: false,
            slot_mask: 0xffff,
            tone: 0,
        }
    }
}

fn union_page_rect(map: &mut IdMap<[u32; 2], PixelRect>, page: [u32; 2], rect: PixelRect) {
    if rect.is_empty() {
        return;
    }
    let entry = map.entry(page).or_insert(PixelRect::EMPTY);
    *entry = entry.union(rect);
}

fn rect_slot_mask(page: [u32; 2], rect: PixelRect) -> u16 {
    let local = rect.page_local(page);
    if local.is_empty() {
        return 0;
    }
    let sx0 = local.min_x() / SLOT_SIDE;
    let sy0 = local.min_y() / SLOT_SIDE;
    let sx1 = local.max_x().div_ceil(SLOT_SIDE).min(4);
    let sy1 = local.max_y().div_ceil(SLOT_SIDE).min(4);
    let mut mask = 0u16;
    for sy in sy0..sy1 {
        for sx in sx0..sx1 {
            mask |= 1u16 << (sy * 4 + sx);
        }
    }
    mask
}

pub(crate) fn slot_mask_bounds(mask: u16) -> PixelRect {
    (0..16u32).filter(|bit| mask & (1 << bit) != 0).fold(PixelRect::EMPTY, |bounds, bit| {
        let [x, y] = [bit % 4, bit / 4].map(|at| at * SLOT_SIDE);
        bounds.union(PixelRect::new(x, y, x + SLOT_SIDE, y + SLOT_SIDE))
    })
}

fn record_rect_page_slots(map: &mut IdMap<[u32; 2], u16>, rect: PixelRect) {
    if rect.is_empty() {
        return;
    }
    for page in page_coordinates(rect) {
        let mask = rect_slot_mask(page, rect);
        if mask != 0 {
            *map.entry(page).or_insert(0) |= mask;
        }
    }
}

fn record_rect_pages(map: &mut IdMap<[u32; 2], PixelRect>, rect: PixelRect) {
    if rect.is_empty() {
        return;
    }
    for page in page_coordinates(rect) {
        union_page_rect(map, page, rect.intersect(page_rect(page)));
    }
}

fn grain_tone_mode(style: &DabStyle, force_multiply: bool) -> (f32, f32, u32, bool) {
    let ord = if style.ordered_stamp { 32 } else { 0 };
    if !style.grain_eligibility().is_active() {
        return (0.0, 0.0, ord, false);
    }
    style.grain.as_ref().map_or((0.0, 0.0, ord, false), |g| {
        let c = g.contrast.clamp(-1.0, 1.0);
        let contrast = if style.ordered_stamp && c > 0.0 { c / (0.9 * (1.0 + c)) } else { c };
        let mode = if force_multiply { 0 } else { grain_mode_code(g.mode) };
        (g.brightness.clamp(-1.0, 1.0), contrast, mode | ord, g.invert)
    })
}

pub(crate) fn batch_has_fed_dabs(batch: &DabBatch, dabs: &[Dab]) -> bool {
    let start = batch.first_dab as usize;
    let end = start.saturating_add(batch.dab_count as usize);
    let Some(slice) = dabs.get(start..end) else {
        return false;
    };
    let second = second_field(&batch.style, batch.target.is_coverage())
        .map(|s| second_accum_style(&batch.style, s));
    slice.iter().any(|d| {
        if d.is_second_tip() {
            second.as_ref().is_some_and(|st| dab_is_fed(st.rendering.accumulation, &second_hit_dab(d)))
        } else {
            dab_is_fed(batch.style.rendering.accumulation, d)
        }
    })
}

fn stroke_fallback_rgb(
    style: &DabStyle,
    space: layer_core::color::RgbSpace,
) -> Option<[f32; 3]> {
    style.stroke_color.map(|rgb| encode_dab_rgb(rgb, space, style.blend_space, style.mode))
}

type LiveSlicePlan = (StorageMode, Option<[f32; 3]>, Option<(usize, usize)>);

#[allow(clippy::too_many_arguments)]
fn resolve_batch_slices(
    batch: &DabBatch, dabs: &[Dab], extent: [u32; 2], is_mask: bool, space: layer_core::color::RgbSpace,
    depth: layer_core::color::SampleDepth, existing: Option<(StorageMode, [f32; 3])>, live_edit: bool,
) -> (BatchSlices, Option<[f32; 3]>, Option<(usize, usize)>) {
    let b_start = (batch.first_dab as usize).min(dabs.len());
    let b_end = b_start.saturating_add(batch.dab_count as usize).min(dabs.len());
    let allow = dry_color_growth(&batch.style, is_mask);
    if !live_edit {
        let mut planned = plan_batch_slices(&batch.style, &dabs[b_start..b_end], extent, is_mask, space, depth, existing, allow);
        for s in &mut planned.0[..planned.1] { s.range = (b_start + s.range.0, b_start + s.range.1); }
        return (planned, None, None);
    }
    let logical = plan_batch_slices(&batch.style, dabs, extent, is_mask, space, depth, None, allow);
    let list = logical.as_slice();
    let stroke_rgb = list[0].first_rgb;
    let prefix = (list.len() > 1 && list[0].storage == StorageMode::Scalar).then_some(list[0].range);
    if list.len() == 1 || b_start >= b_end {
        return (BatchSlices::single(RawStorageSlice { range: (b_start, b_end), ..list[0] }), stroke_rgb, None);
    }
    let mut out = BatchSlices::empty();
    for l in list {
        let (s, e) = (b_start.max(l.range.0), b_end.min(l.range.1));
        if s < e { out.push(RawStorageSlice { range: (s, e), ..*l }); }
    }
    if out.1 == 0 { out.push(RawStorageSlice { range: (b_start, b_end), storage: list[0].storage, first_rgb: None }); }
    (out, stroke_rgb, prefix)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StampPreviewPreflight {
    Ready,
    Deferred,
    Refused,
}

fn insert_slot_pages(pages: &mut BTreeSet<[u32; 2]>, slot: [u32; 2], halo: u32, extent: [u32; 2]) {
    let min_x = slot[0] * SLOT_SIDE;
    let min_y = slot[1] * SLOT_SIDE;
    if min_x >= extent[0] || min_y >= extent[1] {
        return;
    }
    let rect = PixelRect::new(
        min_x,
        min_y,
        (min_x + SLOT_SIDE).min(extent[0]),
        (min_y + SLOT_SIDE).min(extent[1]),
    );
    let expanded = if halo > 0 {
        rect.expand(halo, extent)
    } else {
        rect
    };
    pages.extend(page_coordinates(expanded));
}

#[derive(Clone, Debug, Default)]
pub(crate) struct StampOverlaySignature {
    pub committed: layer_core::raster::ContentTree,
    pub tip: layer_core::raster::ContentTree,
    pub tip_id: u64,
    pub tip_level: u32,
}

impl StampOverlaySignature {
    pub fn is_empty(&self) -> bool {
        let empty = crate::raster::contents::empty_tree().root();
        self.committed.root() == empty && self.tip.root() == empty
    }

    pub fn committed_only(&self) -> Self {
        Self {
            committed: self.committed.clone(),
            tip: crate::raster::contents::empty_tree().clone(),
            tip_id: 0,
            tip_level: 0,
        }
    }

    pub fn changes(&self, now: &Self, mut visit: impl FnMut([u32; 2])) {
        self.committed.changes(&now.committed, &mut visit);
        if self.tip_id != now.tip_id || self.tip_level != now.tip_level {
            let empty = crate::raster::contents::empty_tree();
            empty.changes(&self.tip, &mut visit);
            empty.changes(&now.tip, &mut visit);
        } else {
            self.tip.changes(&now.tip, &mut visit);
        }
    }
}

pub(crate) struct PreparedStampResolve {
    offset: u32,
    group0: wgpu::BindGroup,
}

#[derive(Clone)]
struct ReducedSeamGather {
    slot_bytes: u64,
    remapped: IdMap<SlotRef, u32>,
    copies: Vec<(wgpu::Buffer, u64, u64)>,
}

impl ReducedSeamGather {
    fn new(slot_bytes: u64) -> Self {
        Self { slot_bytes, remapped: IdMap::default(), copies: Vec::new() }
    }

    fn remap(&mut self, pool: &BlockPool, sr: SlotRef) -> u32 {
        *self.remapped.entry(sr).or_insert_with(|| {
            let idx = self.copies.len() as u32;
            self.copies.push((
                pool.buffer(sr.block).clone(),
                u64::from(sr.slot) * self.slot_bytes,
                u64::from(idx) * self.slot_bytes,
            ));
            idx
        })
    }

    fn is_empty(&self) -> bool {
        self.copies.is_empty()
    }

    fn len(&self) -> usize {
        self.copies.len()
    }

    fn contains(&self, sr: SlotRef) -> bool {
        self.remapped.contains_key(&sr)
    }

    fn encode(
        &self,
        device: &PipelineDevice,
        encoder: &mut submission::CommandEncoder,
        label: &str,
    ) -> wgpu::Buffer {
        let size = (self.copies.len() as u64 * self.slot_bytes).max(16);
        let scratch = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        for (src_buf, src_off, dst_off) in &self.copies {
            encoder.copy_buffer_to_buffer(src_buf, *src_off, &scratch, *dst_off, self.slot_bytes);
        }
        scratch
    }
}

#[derive(Clone)]
pub(crate) struct StampResolveJob {
    pub target: SourceTarget,
    pub storage: StorageMode,
    pub route: pipelines::ResolveRoute,
    pub second: bool,
    pub edged: bool,
    pub mask_out: bool,
    pub half_out: bool,
    pub base: wgpu::TextureView,
    pub output: wgpu::TextureView,
    pub dispatch: [u32; 2],
    params: ResolveParams,
    grain: wgpu::TextureView,
    pool_buffer: wgpu::Buffer,
    preview_buffer: wgpu::Buffer,
    transfer_buffer: wgpu::Buffer,
    group1: wgpu::BindGroup,
    seam_gather: Option<ReducedSeamGather>,
    contact_tip: Option<contact::ContactTipRequest>,
}

fn box_shift(mask_out: bool, reduce_shift: u32) -> u32 {
    if mask_out || reduce_shift < 3 { 0 } else { reduce_shift }
}

fn resolve_groups(size: [u32; 2], box_shift: u32, route: pipelines::ResolveRoute) -> [u32; 2] {
    let share_shift = box_shift.saturating_sub(pipelines::least_share_shift(route)).min(3);
    size.map(|side| side.div_ceil(8 >> share_shift))
}

impl StampResolveJob {
    pub fn is_reduce_box(&self) -> bool {
        self.box_shift() > 0
    }

    fn box_shift(&self) -> u32 {
        box_shift(self.mask_out, self.params.out_origin_reduce[2] & 0xf)
    }

    pub fn work(&self) -> u64 {
        self.write_rect().area() << (2 * self.box_shift())
    }

    pub fn write_rect(&self) -> PixelRect {
        let [x, y] = [self.params.out_origin_reduce[0], self.params.out_origin_reduce[1]];
        PixelRect::new(x, y, x + self.params.dirty_origin_size[2], y + self.params.dirty_origin_size[3])
    }

    pub(crate) fn contact_tip_request(&self) -> Option<contact::ContactTipRequest> {
        self.contact_tip
    }

    pub fn crop(&mut self, [x, y, width, height]: [u32; 4]) {
        let [from_x, from_y, ..] = self.params.dirty_origin_size;
        self.params.dirty_origin_size = [from_x + x, from_y + y, width, height];
        self.params.out_origin_reduce[0] += x;
        self.params.out_origin_reduce[1] += y;
        self.dispatch = resolve_groups([width, height], self.box_shift(), self.route);
    }

    #[cfg(test)]
    pub fn between(base: &wgpu::TextureView, output: &wgpu::TextureView, buffer: &wgpu::Buffer, group: &wgpu::BindGroup) -> Self {
        Self {
            target: SourceTarget::Paint(layer_core::PaintHandle::from_index(1)),
            storage: StorageMode::Scalar,
            route: pipelines::ResolveRoute::Plain,
            second: false,
            edged: false,
            mask_out: false,
            half_out: false,
            base: base.clone(),
            output: output.clone(),
            dispatch: [32; 2],
            params: ResolveParams { dirty_origin_size: [0, 0, crate::PAGE_SIZE, crate::PAGE_SIZE], ..Default::default() },
            grain: base.clone(),
            pool_buffer: buffer.clone(),
            preview_buffer: buffer.clone(),
            transfer_buffer: buffer.clone(),
            group1: group.clone(),
            seam_gather: None,
            contact_tip: None,
        }
    }

    #[cfg(test)]
    fn page_origin(&self) -> [u32; 2] {
        let [x, y, ..] = self.params.page_origin_extent;
        [x, y]
    }

    pub fn pipeline<'a>(&self, pipelines: &'a StampPipelines) -> &'a crate::Deferred<wgpu::ComputePipeline> {
        if self.mask_out {
            pipelines.resolve_mask_pipeline(self.storage, self.edged)
        } else {
            pipelines.color_resolve_entry(self.storage, self.half_out, self.route, self.second, self.is_reduce_box())
        }
    }

    pub fn encode<'a>(
        &'a self,
        pass: &mut wgpu::ComputePass<'a>,
        pipelines: &'a StampPipelines,
        prepared: &'a PreparedStampResolve,
        disjoint: bool,
    ) {
        pass.set_pipeline(self.pipeline(pipelines));
        pass.set_bind_group(0, &prepared.group0, &[prepared.offset]);
        pass.set_bind_group(1, &self.group1, &[0]);
        if disjoint {
            unsafe { pass.dispatch_workgroups_disjoint_storage_writes(self.dispatch[0], self.dispatch[1], 1); }
        } else {
            pass.dispatch_workgroups(self.dispatch[0], self.dispatch[1], 1);
        }
    }
}

type ResolveKey = (
    u8,
    wgpu::Buffer,
    wgpu::Buffer,
    wgpu::Buffer,
    wgpu::Buffer,
    wgpu::TextureView,
    wgpu::TextureView,
    wgpu::TextureView,
);

#[derive(Default)]
struct ResolveStaging {
    buffer: Option<wgpu::Buffer>,
    capacity: usize,
    stride: usize,
    cursor: usize,
    last_submission: Option<submission::Submission>,
    upload: Vec<u8>,
    bindings: crate::scene::RecentBindings<ResolveKey>,
}

impl ResolveStaging {
    fn begin_frame(&mut self) {
        self.bindings.begin_frame();
    }

    #[allow(clippy::too_many_arguments)]
    fn stage(
        &mut self,
        device: &PipelineDevice,
        pipelines: &StampPipelines,
        grain_sampler: &wgpu::Sampler,
        uploads: &mut crate::Uploads,
        encoder: &mut submission::CommandEncoder,
        jobs: &[&StampResolveJob],
        contact_tips: Option<(&wgpu::Buffer, &crate::IdMap<contact::ContactTipRequest, u32>)>,
    ) -> Result<Vec<PreparedStampResolve>, GpuRasterError> {
        if jobs.is_empty() {
            return Ok(Vec::new());
        }
        let param_size = std::mem::size_of::<ResolveParams>();
        let align = (device.limits().min_uniform_buffer_offset_alignment as usize).max(1);
        let stride = param_size.next_multiple_of(align);
        let sub = encoder.submission();
        if self.last_submission.as_ref().is_none_or(|prev| !prev.same(&sub)) {
            self.cursor = 0;
            self.last_submission = Some(sub);
        }
        let mut base = self.cursor;
        let needed = base + jobs.len();
        if self.buffer.is_none() || needed > self.capacity || stride != self.stride {
            self.stride = stride;
            self.capacity = needed.max(256).next_power_of_two();
            let new_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("stamp resolve params ring"),
                size: (self.capacity * stride) as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let old = self.buffer.replace(new_buf);
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(old) = old {
                encoder.retire(old);
            }
            #[cfg(target_arch = "wasm32")]
            drop(old);
            self.bindings.clear();
            base = 0;
            self.cursor = jobs.len();
        } else {
            self.cursor = needed;
        }
        let buf = self.buffer.as_ref().unwrap().clone();
        self.upload.resize(jobs.len() * stride, 0);
        for (slot, job) in self.upload.chunks_exact_mut(stride).zip(jobs.iter()) {
            let mut params = job.params;
            if let Some((_, offsets)) = contact_tips
                && let Some(req) = job.contact_tip
                && let Some(&offset_units) = offsets.get(&req)
            {
                let shift = if req.mixed { 0 } else { req.shift.min(8) };
                let pitch = PAGE_SIZE >> shift;
                params.preview_slots = [offset_units as i32, pitch as i32, shift as i32, 0];
            }
            slot[..param_size].copy_from_slice(as_bytes(std::slice::from_ref(&params)));
        }
        uploads.write_at(encoder, &buf, (base * stride) as u64, &self.upload)?;

        let param_binding_size = std::num::NonZeroU64::new(param_size as u64);
        let mut prepared = Vec::with_capacity(jobs.len());
        for (i, job) in jobs.iter().enumerate() {
            let offset = ((base + i) * stride) as u32;
            let layout = if job.mask_out {
                &pipelines.resolve_mask_layout
            } else if job.half_out {
                &pipelines.resolve_half_layout
            } else {
                &pipelines.resolve_layout
            };
            let preview_buf = contact_tips
                .filter(|_| job.contact_tip.is_some())
                .map_or(&job.preview_buffer, |(buf, _)| buf);
            let make_group = |label: &str, pool_buf: &wgpu::Buffer| {
                bindings::group(
                    device,
                    label,
                    layout,
                    [
                        wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &buf,
                            offset: 0,
                            size: param_binding_size,
                        }),
                        wgpu::BindingResource::TextureView(&job.base),
                        wgpu::BindingResource::TextureView(&job.output),
                        pool_buf.as_entire_binding(),
                        wgpu::BindingResource::TextureView(&job.grain),
                        wgpu::BindingResource::Sampler(grain_sampler),
                        job.transfer_buffer.as_entire_binding(),
                        preview_buf.as_entire_binding(),
                    ],
                )
            };
            let group0 = if let Some(gather) = &job.seam_gather {
                let scratch = gather.encode(device, encoder, "stamp reduced seam scratch");
                let group = make_group("stamp resolve seam", &scratch);
                #[cfg(not(target_arch = "wasm32"))]
                encoder.retire(scratch);
                group
            } else {
                let out_kind = if job.mask_out { 2u8 } else if job.half_out { 1u8 } else { 0u8 };
                let key = (
                    out_kind,
                    buf.clone(),
                    job.pool_buffer.clone(),
                    preview_buf.clone(),
                    job.transfer_buffer.clone(),
                    job.base.clone(),
                    job.output.clone(),
                    job.grain.clone(),
                );
                self.bindings
                    .get(&key, || make_group("stamp resolve", &job.pool_buffer))
                    .clone()
            };
            prepared.push(PreparedStampResolve { offset, group0 });
        }
        Ok(prepared)
    }
}

struct PackedArena {
    bytes: Vec<u8>,
    align: usize,
}

impl PackedArena {
    fn new(align: u32) -> Self {
        Self { bytes: Vec::new(), align: (align as usize).max(1) }
    }

    fn push_bytes(&mut self, data: &[u8]) -> (u64, std::num::NonZeroU64) {
        let aligned = self.bytes.len().next_multiple_of(self.align);
        self.bytes.resize(aligned, 0);
        self.bytes.extend_from_slice(data);
        (aligned as u64, std::num::NonZeroU64::new(data.len() as u64).expect("non-empty slice"))
    }

    fn push_pod<T: PodBytes>(&mut self, slice: &[T]) -> (u64, std::num::NonZeroU64) {
        self.push_bytes(as_bytes(slice))
    }

    fn into_buffer(self, device: &PipelineDevice, label: &str, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        let mut bytes = self.bytes;
        if bytes.is_empty() {
            bytes.resize(16, 0);
        }
        let aligned = bytes.len().next_multiple_of(4);
        bytes.resize(aligned, 0);
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: &bytes,
            usage,
        })
    }
}

struct WetWalk {
    dabs: Vec<WetWalkDab>,
    site_box: [u32; 4],
    step_min: u32,
}

struct WetPickup {
    first_slot: u32,
    dabs: Vec<WetPickupDab>,
    seconds: Option<Vec<[f32; 3]>>,
    walk: Option<WetWalk>,
    grid_origin_dims: [i32; 4],
    slot_grid: Vec<Option<SlotRef>>,
}

type WetJob = (u32, u32, TileJob);
type RetiredPromotion = (StorageMode, Vec<SlotRef>, Vec<(u32, u32)>);

struct PreparedWetMicrobatch {
    pickups: Vec<WetPickup>,
    initialized: bool,
    jobs: Vec<WetJob>,
    tile_size: u32,
    accum_flags: u32,
    plots: Vec<WetPlot>,
    varying_plots: bool,
}

const WET_LOAD_SLOTS: u32 = 7;
const WET_WALK_WEIGHTS_BYTES: u64 = layer_render::MAX_WET_STAMP_PLOTS as u64 * 512 * 16;

fn wet_loads_bytes(style: &DabStyle) -> u64 {
    u64::from(WET_LOAD_SLOTS * SLOT_SIDE * SLOT_SIDE * 8) * style.copies() as u64
}

type DecodeStamp = Box<dyn FnOnce(&[u8]) -> Result<ReadbackImage, GpuRasterError> + Send>;

pub(crate) enum StampPreview {
    Swatch(Box<SwatchPreview>),
    Contact(Box<crate::brush_stamp::ContactStamp>),
    Reading(crate::frame_demand::Delivery<ReadbackImage>),
}

impl StampPreview {
    pub(crate) fn ready(&self) -> bool {
        match self {
            Self::Swatch(swatch) => swatch.step.as_ref().is_none_or(|s| s.submission.complete()),
            Self::Contact(contact) => contact.step_done(),
            Self::Reading(delivery) => delivery.arrived(),
        }
    }
}

type SwatchGrain = (wgpu::TextureView, [f32; 4], [f32; 4], f32, f32);

struct SwatchPassSources {
    tip: TipSource,
    grain: SwatchGrain,
    grain_extent: [u32; 2],
    relief: f32,
    strip_mode: u32,
    paper_tooth: Option<(wgpu::TextureView, PaperToothUniform)>,
}

#[derive(Clone, Copy)]
enum SwatchPass { Primary, Edge, Second }

enum SwatchWork {
    Accum(SwatchPass, BinnedBatch, u64),
    Wet(PreparedWetMicrobatch, u64),
}

impl SwatchWork {
    fn cost(&self) -> u64 {
        match self {
            Self::Accum(_, _, cost) | Self::Wet(_, cost) => *cost,
        }
    }
}

pub(crate) struct SwatchGround {
    texel: [u16; 4],
    left: wgpu::TextureView,
    seam: Option<wgpu::TextureView>,
    half_w: u32,
}

#[derive(Default)]
pub(crate) struct SwatchCache {
    ground: Option<SwatchGround>,
    pool: Option<wgpu::Buffer>,
    field: Option<wgpu::Buffer>,
    reservoir: Option<wgpu::Buffer>,
    walk_weights: Option<wgpu::Buffer>,
    out: Option<([u32; 2], wgpu::TextureView)>,
    _reservation: Option<(residency::Reservation, residency::Reservation)>,
}

pub(crate) struct SwatchWetState {
    reservoir: wgpu::Buffer,
    walk_weights: Option<wgpu::Buffer>,
    second_view: Option<(wgpu::TextureView, f32)>,
    amount_base: u32,
    blended: bool,
    is_f32: bool,
}

pub(crate) struct SwatchEdgePass {
    style: DabStyle,
    tip: wgpu::TextureView,
    base: u32,
    touched: Vec<bool>,
}

pub(crate) struct SwatchSecondPass {
    style: DabStyle,
    grain: SwatchGrain,
    paper_tooth: Option<(wgpu::TextureView, PaperToothUniform)>,
    tip: wgpu::TextureView,
    hits_base: u32,
    finished_base: Option<u32>,
    touched: Vec<bool>,
}

pub(crate) struct SwatchPreview {
    id: u64,
    style: DabStyle,
    storage: StorageMode,
    extents: [[u32; 2]; 2],
    grain: SwatchGrain,
    paper_tooth: Option<(wgpu::TextureView, PaperToothUniform)>,
    tip: wgpu::TextureView,
    tip_slot_modes: u32,
    strip_mode: u32,
    pool_buf: wgpu::Buffer,
    field_buf: Option<wgpu::Buffer>,
    transfer: wgpu::Buffer,
    touched: Vec<bool>,
    chunks: VecDeque<SwatchWork>,
    wet: Option<SwatchWetState>,
    ground: Option<SwatchGround>,
    edge: Option<SwatchEdgePass>,
    second: Option<SwatchSecondPass>,
    second_finished: bool,
    rgb: [f32; 3],
    emit_rgba: bool,
    collapse_mono: bool,
    letterbox: bool,
    doc_depth: layer_core::color::SampleDepth,
    space: layer_core::color::RgbSpace,
    step: Option<SwatchStep>,
    pace: SwatchPace,
    out_view: Option<wgpu::TextureView>,
    needs_init: bool,
    _reservation: Option<(residency::Reservation, residency::Reservation)>,
}

#[derive(Clone)]
struct WetGroupCarry {
    plots: Vec<WetPlot>,
    varying_plots: bool,
    accum_flags: u32,
}

struct StampWetMixState {
    preview: bool,
    reservoir: wgpu::Buffer,
    walk_weights: Option<wgpu::Buffer>,
    initialized: bool,
    cursor: WetCursor,
    pending_group: Option<WetGroupCarry>,
}

#[derive(Clone, Copy, Debug, Default)]
struct WetCursor {
    exchanged: u32,
    distance: f32,
}

impl StampWetMixState {
    fn new(device: &PipelineDevice, style: &DabStyle, preview: bool) -> Self {
        let reservoir = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stamp wet reservoir"),
            size: wet_loads_bytes(style),
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let walk_weights = style.wet_mix.mix_as_one.then(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("stamp wet walk weights"),
                size: WET_WALK_WEIGHTS_BYTES,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            })
        });
        Self {
            preview,
            reservoir,
            walk_weights,
            initialized: false,
            cursor: WetCursor::default(),
            pending_group: None,
        }
    }
}

fn sharp_grain_host(view: &wgpu::TextureView, sharp: bool, lod: f32) -> ([u32; 4], f32) {
    if !sharp { return ([0; 4], lod); }
    let s = view.texture().size();
    let max_lvl = view.texture().mip_level_count().saturating_sub(1);
    ([s.width, s.height, max_lvl, 0], lod.round().max(0.0).min(max_lvl as f32))
}

fn accum_flags<T>(style: &DabStyle, binned: &BinnedBatch<T>) -> u32 {
    let mut f = 0u32;
    if binned.has_grain { f |= FLAG_HAS_GRAIN; }
    if style.grain.as_ref().is_some_and(|g| g.invert) { f |= FLAG_INVERT_GRAIN; }
    if binned.has_extra { f |= FLAG_HAS_EXTRA; }
    if !style.rendering.anti_aliasing { f |= FLAG_NO_AA; }
    if binned.moving_grain { f |= FLAG_MOVING_GRAIN; }
    if binned.fractional_ceiling { f |= FLAG_FRACTIONAL_CEILING; }
    if binned.tilt_fade { f |= FLAG_TILT_FADE; }
    if style.ordered_stamp { f |= FLAG_ORDERED_TIP; }
    if style.classic_tip_lod { f |= FLAG_CLASSIC_LOD; }
    if style.grain_eligibility().sharp { f |= FLAG_SHARP_GRAIN; }
    if !binned.second_tail.is_empty() { f |= FLAG_SECOND_TAIL; }
    f
}

pub(crate) const WET_DEPOSIT_COPIES: usize = 8;
pub(crate) const WET_DEPOSIT_PLAIN_PAINT: usize = 2 * WET_DEPOSIT_COPIES;
pub(crate) const WET_DEPOSIT_COUNT: usize = WET_DEPOSIT_PLAIN_PAINT + 2;
const WET_PLAIN_DISQUALIFY_FLAGS: u32 = FLAG_HAS_GRAIN | FLAG_MOVING_GRAIN | FLAG_FRACTIONAL_CEILING;

pub(crate) fn wet_base_variant(is_f32: bool, style: &DabStyle) -> usize {
    usize::from(is_f32)
        + 2 * usize::from(wet_second(style).is_some())
        + 4 * usize::from(style.wet_mix.mix_space == layer_core::ColorMixSpace::Paint)
}

pub(crate) fn wet_grained_deposit(variant: usize) -> usize {
    variant.checked_sub(WET_DEPOSIT_PLAIN_PAINT).map_or(variant, |copies| 4 + copies * WET_DEPOSIT_COPIES)
}

pub(crate) fn wet_base_from_deposit(variant: usize) -> usize {
    wet_grained_deposit(variant) % WET_DEPOSIT_COPIES
}

fn style_may_use_dab_grain(style: &DabStyle) -> bool {
    layer_core::StampGrainEligibility::resolve(
        style.is_stamp() && style.native_grain && !style.ordered_stamp,
        style.grain.as_ref(),
        true,
        style.sharp_grain,
        style.rendering.accumulation,
        style.grain_ceiling_mapped,
    )
    .per_dab()
}

pub(crate) fn wet_deposit_variant(is_f32: bool, style: &DabStyle, accum_flags: Option<u32>) -> usize {
    let base = wet_base_variant(is_f32, style);
    let plain_paint = base == 4
        && !style_may_use_dab_grain(style)
        && accum_flags.is_none_or(|flags| (flags & WET_PLAIN_DISQUALIFY_FLAGS) == 0);
    let copies = usize::from(style.symmetry.is_some());
    if plain_paint { WET_DEPOSIT_PLAIN_PAINT + copies } else { base + copies * WET_DEPOSIT_COPIES }
}

pub(crate) fn wet_variant(is_f32: bool, style: &DabStyle) -> usize {
    wet_deposit_variant(is_f32, style, None)
}

pub(crate) const LOAD_BLURRED: u8 = 1;
pub(crate) const LOAD_AVERAGED: u8 = 2;
pub(crate) const LOAD_ONE: u8 = 4;
pub(crate) const LOAD_GRID: u8 = 8;
const WET_MIX_AS_ONE_CODE: u32 = 3;

pub(crate) fn load_spread(style: &DabStyle) -> u8 {
    if style.wet_mix.mix_as_one { LOAD_ONE }
    else if style.wet_mix.average > 0.0 { LOAD_GRID | LOAD_AVERAGED }
    else if style.wet_mix.blur > 0.0 { LOAD_GRID | LOAD_BLURRED }
    else { LOAD_GRID }
}

pub(crate) fn wet_requirements(mode: StorageMode, style: &DabStyle) -> (usize, u8) {
    (wet_variant(mode == StorageMode::ColorF32, style), load_spread(style))
}

pub(crate) fn wet_second(style: &DabStyle) -> Option<(&layer_core::TipSecondColor, [f32; 4])> {
    style
        .second_color_tip
        .as_ref()
        .filter(|second| second.strength > 0.0 && !second.tip.assets().is_empty())
        .map(|second| (second, [style.second_color[0], style.second_color[1], style.second_color[2], second.strength.clamp(0.0, 1.0)]))
}

fn wet_second_view(r: &WgpuRasterizer, style: &DabStyle) -> Result<Option<(wgpu::TextureView, f32)>, GpuRasterError> {
    let Some(first) = wet_second(style).and_then(|(second, _)| second.tip.assets().first()) else { return Ok(None) };
    let mask = r.mask(first)?;
    let side = mask.extent[0].max(mask.extent[1]).max(1) as f32;
    Ok(Some((mask.array_view.clone(), (side / SLOT_SIDE as f32).log2().max(0.0))))
}

fn build_wet_jobs(
    binned: &WetBatch,
    dab_count: u32,
    slot_for: impl Fn([u32; 2]) -> SlotRef,
    amount_slot_for: impl Fn([u32; 2]) -> SlotRef,
) -> Vec<WetJob> {
    let mut jobs = Vec::with_capacity(binned.sub_tiles.len());
    for &(slot_coord, origin, mask) in &binned.sub_tiles {
        let color = slot_for(slot_coord);
        let amount = amount_slot_for(slot_coord);
        jobs.push((
            color.block,
            amount.block,
            TileJob {
                origin_x: origin[0],
                origin_y: origin[1],
                slot_idx: color.slot,
                sub_origin: ((origin[0] - slot_coord[0] * SLOT_SIDE) & 0xffff)
                    | (((origin[1] - slot_coord[1] * SLOT_SIDE) & 0xffff) << 16),
                dab_start: mask,
                dab_count,
                tile_size: binned.tile_size,
                flags: amount.slot,
            },
        ));
    }
    jobs
}

fn wet_walk_mode(style: &DabStyle) -> usize {
    match style.wet_mix.mix_space {
        layer_core::ColorMixSpace::Classic => 0,
        layer_core::ColorMixSpace::Paint => 2,
        _ => 1,
    }
}

struct CopyPickups { count: usize, pickups: usize, seen: usize, step: f32, start: u32 }
impl CopyPickups {
    fn new(count: usize, max_pickups: usize, travel: f32, start: u32) -> Self {
        let pickups = count.min(max_pickups).max(usize::from(count > 0));
        Self { count, pickups, seen: 0, step: if pickups < count { travel / pickups as f32 } else { 0.0 }, start }
    }
    fn next_plot(&mut self) -> (usize, Option<usize>) {
        let i = self.seen;
        self.seen += 1;
        let b = i * self.pickups / self.count;
        let (s, e) = ((b * self.count).div_ceil(self.pickups), ((b + 1) * self.count).div_ceil(self.pickups));
        (b, (i == s + (e - s - 1) / 2).then_some(b))
    }
    fn factors(&self, style: &DabStyle, dab: &Dab, b: usize, factors: binning::WetDabFactors, evened: [f32; 2]) -> (binning::WetDabFactors, [f32; 2]) {
        if self.pickups == self.count { return (factors, evened); }
        let pf = stamp_wet_dab_factors(style, dab, self.start + b as u32, self.step / layer_core::BrushWetMix::PULL_STEP_DIAMETERS);
        (pf, [1.0 - wet_unevened(1.0, style.wet_mix.average, self.step * (b + 1) as f32), evened[1]])
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn prepare_wet_microbatch(
    style: &DabStyle,
    space: layer_core::color::RgbSpace,
    chunk: &[Dab],
    extent: [u32; 2],
    cursor: &mut WetCursor,
    binned: &WetBatch,
    max_pickups: usize,
    slot_for: impl Fn([u32; 2]) -> Option<SlotRef>,
    amount_slot_for: impl Fn([u32; 2]) -> SlotRef,
) -> Option<(Vec<WetPickup>, Vec<WetPlot>, bool, Vec<WetJob>)> {
    let &last_source = binned.sources.last()?;
    let analytic = matches!(style.tip, BrushTip::AnalyticEllipse);
    let mix_as_one = style.wet_mix.mix_as_one;
    let copies = style.copies();
    let has_second = wet_second(style).is_some();
    let down_sec = style.second_color;
    let mut pickups = vec![Vec::new(); copies];
    let mut pickup_seconds: Vec<Option<Vec<[f32; 3]>>> = vec![None; copies];
    let mut walk_dabs = vec![Vec::new(); copies];
    let mut walk_boxes: Vec<Option<layer_render::PixelBox>> = vec![None; copies];
    let mut walk_steps = vec![u32::MAX; copies];
    let mut plots: Vec<WetPlot> = Vec::with_capacity(binned.sources.len());
    let mut varying_plots = false;
    let mut copy_counts = vec![0usize; copies];
    for &s in &binned.sources { copy_counts[s as usize % copies] += 1; }
    let travel = if cursor.exchanged == 0 { f32::INFINITY } else { (chunk[last_source as usize].contact[2] - cursor.distance).max(0.0) };
    let mut plans: Vec<_> = copy_counts.into_iter().map(|c| CopyPickups::new(c, max_pickups, travel, cursor.exchanged)).collect();
    let (mut exchange, mut unevened) = (None, 1.0);
    for (((&source, encoded), extra), radii) in binned.sources.iter().zip(&binned.encoded).zip(&binned.extras).zip(&binned.radii) {
        let dab = &chunk[source as usize];
        let (contact, copy) = (source as usize / copies, source as usize % copies);
        let (factors, evened) = match exchange {
            Some((exchanged, step)) if exchanged == contact => step,
            _ => {
                let travelled = if cursor.exchanged == 0 {
                    f32::INFINITY
                } else {
                    (dab.contact[2] - cursor.distance).max(0.0)
                };
                let factors = stamp_wet_dab_factors(style, dab, cursor.exchanged, travelled / layer_core::BrushWetMix::PULL_STEP_DIAMETERS);
                unevened = wet_unevened(unevened, style.wet_mix.average, travelled);
                let rounding_phase = if style.wet_mix.average > 0.0 { (cursor.exchanged as f32 * 0.618_034).fract() } else { 0.0 };
                *cursor = WetCursor { exchanged: cursor.exchanged.wrapping_add(1), distance: dab.contact[2] };
                let step = (factors, [1.0 - unevened, rounding_phase]);
                exchange = Some((contact, step));
                step
            }
        };
        let [r, g, b, _] = dab.color_rgba_linear;
        let [x, y] = radii.map(f32::abs);
        let sway = style.random_turn.min(std::f32::consts::FRAC_PI_2).sin();
        let [rx, ry] = [x + y * sway, y + x * sway].map(|reach| reach.min(x.hypot(y)));
        let side = if style.mirrors(source as usize) { -ry } else { ry };
        let [cos, sin] = dab.motion;
        let (bucket, pick_idx) = plans[copy].next_plot();
        let slot = if mix_as_one {
            copy as u32 * WET_LOAD_SLOTS * 4096 + walk_dabs[copy].len() as u32
        } else {
            copy as u32 * WET_LOAD_SLOTS + bucket as u32
        };
        let sec_rgb = dab.live.base_colors().map_or(down_sec, |c| [c[1][0], c[1][1], c[1][2]]);
        let mut plot_extra = *extra;
        if has_second {
            if !varying_plots && sec_rgb != down_sec {
                for prev in &mut plots { prev.extra.color[..3].copy_from_slice(&down_sec); }
                varying_plots = true;
            }
            if varying_plots { plot_extra.color[..3].copy_from_slice(&sec_rgb); }
        }
        plots.push(WetPlot {
            dab: CompactDab { ay_packed: [encoded.ay_packed[0], encoded.ay_packed[1], slot, contact as u32], ..*encoded },
            extra: plot_extra,
            fresh: [r, g, b, factors.empty_alpha],
            load_axes: if mix_as_one { [dab.wet_fold_count(), 0.0, 0.0, 0.0] } else { [cos / rx, sin / rx, -sin / side, cos / side] },
        });
        let [fx, fy] = if binned.tilt_fade {
            [extra.fade_grain_lod[0], extra.fade_grain_lod[1]]
        } else {
            [0.0; 2]
        };
        if mix_as_one {
            let walked = hairline(*dab, style, 0);
            let step = layer_render::stamp_mix_as_one_step(style, &walked, extent);
            let sub_r = if step == 1 { ((64.0 / (2.0 * x.min(y)).max(1.0)).ceil() as u32).next_power_of_two().clamp(2, 32) } else { 2 };
            if let Some(b) = layer_render::stamp_mix_as_one_box(style, &walked, extent) {
                walk_boxes[copy] = Some(walk_boxes[copy].map_or(b, |u| (u.0.min(b.0), u.1.min(b.1), u.2.max(b.2), u.3.max(b.3))));
            }
            walk_steps[copy] = walk_steps[copy].min(step);
            walk_dabs[copy].push(WetWalkDab {
                center_radii: [dab.center.x, dab.center.y, radii[0], radii[1]],
                rot_fresh_kept: [dab.rotation[0], dab.rotation[1], factors.fresh, factors.kept],
                fg_hold: [
                    space.encode(f64::from(r)) as f32,
                    space.encode(f64::from(g)) as f32,
                    space.encode(f64::from(b)) as f32,
                    factors.hold,
                ],
                tip_fade: [extra.params[0], extra.params[1], fx, fy],
                flow: extra.params[3],
                step,
                sub_r,
                fold: if dab.wet_fold_count() > 1.5 { 2 } else { 1 },
            });
        } else if let Some(b_idx) = pick_idx {
            let (pf, pe) = plans[copy].factors(style, dab, b_idx, factors, evened);
            if has_second {
                if pickup_seconds[copy].is_none() && sec_rgb != down_sec {
                    pickup_seconds[copy] = Some(vec![down_sec; pickups[copy].len()]);
                }
                if let Some(list) = &mut pickup_seconds[copy] { list.push(sec_rgb); }
            }
            pickups[copy].push(WetPickupDab {
                center_radii: [dab.center.x, dab.center.y, radii[0], radii[1]],
                rot_fresh_kept: [dab.rotation[0], dab.rotation[1], pf.fresh, pf.kept],
                fg_hold: [r, g, b, pf.hold],
                tip_fade: [extra.params[0], extra.params[1], fx, fy],
                evened: [pe[0], pe[1], x / rx, y / ry],
                load_pose: [cos, sin, rx, side],
            });
        }
    }
    if plots.is_empty() { return None; }
    let pickups = pickups.into_iter().zip(pickup_seconds).zip(walk_dabs).enumerate().filter(|(_, ((g, _), w))| !g.is_empty() || !w.is_empty()).map(|(copy, ((dabs, seconds), wdabs))| {
        let (walk, low, high) = if mix_as_one {
            let (ux0, uy0, ux1, uy1) = walk_boxes[copy].unwrap_or((0, 0, 1, 1));
            let s = walk_steps[copy].max(1);
            let (cx0, cy0, cx1, cy1) = (ux0 / s, uy0 / s, (ux1 - 1) / s, (uy1 - 1) / s);
            let (gw, gh) = (cx1 - cx0 + 1, cy1 - cy0 + 1);
            debug_assert!(u64::from(gw) * u64::from(gh) <= layer_render::MIX_ONE_BATCH_BUDGET, "walk sites {gw}x{gh} exceed budget");
            debug_assert!(wdabs.len() <= layer_render::MAX_WET_STAMP_PLOTS, "walk dabs {} exceed max plots", wdabs.len());
            let (px0, py0) = (cx0 * s, cy0 * s);
            let (px1, py1) = (((cx1 + 1) * s).min(extent[0]).max(px0 + 1), ((cy1 + 1) * s).min(extent[1]).max(py0 + 1));
            (Some(WetWalk { dabs: wdabs, site_box: [cx0, cy0, gw, gh], step_min: s }), [px0 / SLOT_SIDE, py0 / SLOT_SIDE], [(px1 - 1) / SLOT_SIDE, (py1 - 1) / SLOT_SIDE])
        } else {
            let touched: BTreeSet<[u32; 2]> = style.copy_dabs(chunk, copy).filter_map(|dab| dab_pixel_bounds(dab, analytic, extent))
                .flat_map(|(x0, y0, x1, y1)| [[x0 / SLOT_SIDE, y0 / SLOT_SIDE], [(x1 - 1) / SLOT_SIDE, (y1 - 1) / SLOT_SIDE]]).collect();
            let [low, high] = [u32::min, u32::max].map(|pick| touched.iter().copied().reduce(|a, b| [pick(a[0], b[0]), pick(a[1], b[1])]).unwrap_or_default());
            (None, low, high)
        };
        WetPickup {
            first_slot: copy as u32 * WET_LOAD_SLOTS,
            dabs,
            seconds,
            walk,
            grid_origin_dims: [low[0] as i32, low[1] as i32, (high[0] - low[0] + 1) as i32, (high[1] - low[1] + 1) as i32],
            slot_grid: (low[1]..=high[1]).flat_map(|y| (low[0]..=high[0]).map(move |x| [x, y])).map(&slot_for).collect(),
        }
    }).collect();
    let jobs = build_wet_jobs(binned, plots.len() as u32, |slot| slot_for(slot).expect("a deposit writes prepared slots"), amount_slot_for);
    Some((pickups, plots, varying_plots, jobs))
}

#[derive(Clone)]
struct SavedReduced {
    mode: StorageMode,
    meta: ReducedPromoteMeta,
    grain_mode: u32,
    sharp_grain: bool,
    seams: IdMap<[u32; 2], SlotRef>,
}

fn reduced_slot_needed_as_seam(coord: [u32; 2], is_surviving: impl Fn([u32; 2]) -> bool) -> bool {
    let [px, py] = slot_page(coord);
    let nx = match coord[0] & 3 { 0 => px.checked_sub(1), 3 => Some(px + 1), _ => None };
    let ny = match coord[1] & 3 { 0 => py.checked_sub(1), 3 => Some(py + 1), _ => None };
    nx.is_some_and(|x| is_surviving([x, py])) || ny.is_some_and(|y| is_surviving([px, y]))
        || nx.zip(ny).is_some_and(|(x, y)| is_surviving([x, y]))
}

#[derive(Clone, Default)]
struct SecondPigment { committed: IdMap<[u32; 2], SlotRef>, preview: IdMap<[u32; 2], u32>, page_blocks: IdMap<[u32; 2], (u32, u32)> }
impl SecondPigment { fn is_empty(&self) -> bool { self.committed.is_empty() && self.preview.is_empty() && self.page_blocks.is_empty() } }
fn expand_second_pigment_missing(
    sp: Option<&SecondPigment>, differing: impl IntoIterator<Item = [u32; 2]>, touched: impl IntoIterator<Item = [u32; 2]>, preview: bool,
) -> Vec<[u32; 2]> {
    let mut need: BTreeSet<[u32; 2]> = differing.into_iter().collect();
    if let Some(sp) = sp {
        if preview {
            need.extend(touched.into_iter().filter(|c| sp.committed.contains_key(c) && !sp.preview.contains_key(c)));
            for page in need.iter().map(|&c| slot_page(c)).collect::<BTreeSet<_>>() {
                if !StrokeResources::page_has_slot(&sp.preview, page) {
                    need.extend((0..16u32).map(|i| [page[0] * 4 + (i & 3), page[1] * 4 + (i >> 2)]).filter(|c| sp.committed.contains_key(c)));
                }
            }
            need.retain(|c| !sp.preview.contains_key(c));
        } else { need.retain(|c| !sp.committed.contains_key(c)); }
    }
    need.into_iter().collect()
}

struct StrokeResources {
    target: SourceTarget,
    stroke_id: StrokeId,
    generation: u64,
    extent: [u32; 2],
    is_mask: bool,
    mask_default: f32,
    style: DabStyle,
    storage: StorageMode,
    mixed_primaries: bool,
    reduced: Option<ReducedCert>,
    saved_reduced: Option<SavedReduced>,
    constant_rgb: [f32; 3],
    grain_tile: [f32; 4],
    grain_axes: [f32; 4],
    grain_lod: f32,
    grain_depth: f32,
    grain_extent: [u32; 2],
    grain_view: wgpu::TextureView,
    paper_tooth: Option<PaperToothSource>,
    selection_bind_group: wgpu::BindGroup,
    committed_slots: IdMap<[u32; 2], SlotRef>,
    preview_slots: IdMap<[u32; 2], u32>,
    display_preview_shift: u32,
    display_preview_slots: IdMap<[u32; 2], u32>,
    committed_pages: BTreeSet<[u32; 2]>,
    committed_tree: layer_core::raster::ContentTree,
    committed_page_names: IdMap<[u32; 2], ContentName>,
    preview_pages: BTreeSet<[u32; 2]>,
    tip_tree: layer_core::raster::ContentTree,
    preview_page_damage: IdMap<[u32; 2], PixelRect>,
    preview_page_slots: IdMap<[u32; 2], u16>,
    committed_bounds: PixelRect,
    preview_bounds: PixelRect,
    live_preview_done: Option<bool>,
    last_submission: Option<submission::Submission>,
    last_preview_submission: Option<submission::Submission>,
    wet_mix: Option<StampWetMixState>,
    fields: FieldSlots,
    preview_fields: PreviewFieldSlots,
    page_blocks: [IdMap<[u32; 2], (u32, u32)>; StorageMode::COUNT],
    page_pigments: IdMap<[u32; 2], [f32; 3]>,
    contact_tail: Option<Arc<contact::PooledContactTail>>,
    second_needs_finish: bool,
    second_pigment: Option<SecondPigment>,
    finish_reserve: Option<residency::Reservation>,
}

struct ActiveSnapshot {
    target: SourceTarget,
    stroke_id: StrokeId,
    storage: StorageMode,
    mixed_primaries: bool,
    reduced: Option<ReducedCert>,
    saved_reduced: Option<SavedReduced>,
    reduced_live: Option<(DabStyle, [u32; 2], wgpu::TextureView, Option<PaperToothSource>)>,
    constant_rgb: [f32; 3],
    committed_slots: IdMap<[u32; 2], SlotRef>,
    wet_initialized: bool,
    wet_cursor: WetCursor,
    wet_pending_group: Option<WetGroupCarry>,
    preview_slots: IdMap<[u32; 2], u32>,
    display_preview_shift: u32,
    display_preview_slots: IdMap<[u32; 2], u32>,
    committed_pages: BTreeSet<[u32; 2]>,
    committed_tree: layer_core::raster::ContentTree,
    committed_page_names: IdMap<[u32; 2], ContentName>,
    preview_pages: BTreeSet<[u32; 2]>,
    tip_tree: layer_core::raster::ContentTree,
    preview_page_damage: IdMap<[u32; 2], PixelRect>,
    preview_page_slots: IdMap<[u32; 2], u16>,
    committed_bounds: PixelRect,
    preview_bounds: PixelRect,
    generation: u64,
    live_preview_done: Option<bool>,
    last_submission: Option<submission::Submission>,
    last_preview_submission: Option<submission::Submission>,
    fields: FieldSlots,
    preview_fields: PreviewFieldSlots,
    page_blocks: [IdMap<[u32; 2], (u32, u32)>; StorageMode::COUNT],
    page_pigments_added: Vec<[u32; 2]>,
    contact_tail: Option<Arc<contact::PooledContactTail>>,
    second_needs_finish: bool,
    second_pigment: Option<SecondPigment>,
}

enum FrameCheckpointState {
    Empty,
    Replaced(Box<StrokeResources>, Option<Box<ActiveSnapshot>>, bool),
    Mutated(Box<ActiveSnapshot>),
}

fn stamp_plane(is_mask: bool) -> layer_core::raster::RasterPlane {
    if is_mask {
        layer_core::raster::RasterPlane::Mask
    } else {
        layer_core::raster::RasterPlane::Color
    }
}
impl MergeCheckpoint {
    fn open(
        submission: submission::Submission,
        started_this_frame: bool,
        m: &MergingStampStroke,
        prev_last_submission: Option<submission::Submission>
    ) -> Self {
        Self {
            submission,
            started_this_frame,
            prev_next_page: m.next_page,
            prev_dest_len: m.destinations.len(),
            prev_capture_outputs: m.capture.as_ref().map_or(0, |c| c.output_count()),
            prev_last_submission,
            reused: Vec::new(),
            prev_candidate_tiles: Vec::new(),
            pending_handoff: None,
            committed: None
        }
    }
}

struct FrameCheckpoint {
    submission: submission::Submission,
    state: FrameCheckpointState,
    retired_on_submit: Vec<StrokeResources>,
}

enum DestinationSurface {
    Color(Box<crate::LayerPage>),
    Mask(MaskPage)
}
impl DestinationSurface {
    fn storage_bytes(&self) -> u64 {
        match self {
            Self::Color(p) => p.primary.storage_bytes(),
            Self::Mask(m) => m.storage_bytes()
        }
    }
    fn account_texture(&self, t: &mut crate::RetainedTextures) -> bool {
        match self {
            Self::Color(p) => p.primary.account_texture(t),
            Self::Mask(m) => m.account_texture(t)
        }
    }
    fn texture(&self) -> wgpu::Texture {
        match self {
            Self::Color(p) => p.primary.value_texture().clone(),
            Self::Mask(m) => m.value_texture().clone()
        }
    }
    fn reset_coord(&mut self, c: [u32; 2]) {
        if let Self::Color(p) = self {
            (p.coordinate, p.active_secondary, p.secondary, p.stroke_start, p.primary_needs_clear) =
                (c, false, None, None, false);
            p.release_bindings();
        }
    }
}

struct StagedDestination {
    coord: [u32; 2],
    surface: DestinationSurface,
    tile: Option<layer_core::raster::RasterTile>,
    written: resident::Written,
    submission: submission::Submission
}
impl StagedDestination {
    fn reusable(&self) -> bool {
        self.tile.as_ref().is_none_or(|t| matches!(t.try_backing(), Some(Ok(_))))
            && !self.submission.pending()
    }
    fn backing_failure(&self) -> Option<layer_core::raster::RasterFailure> {
        self.tile.as_ref().and_then(|t| match t.try_backing_outcome() {
            Some(Err(e)) => Some(e),
            _ => None
        })
    }
}

type DestMeta = ([u32; 2], Option<layer_core::raster::RasterTile>, resident::Written, submission::Submission);
#[derive(Default)]
enum MergeWait {
    #[default]
    None,
    Compile,
    Decode,
    Upload,
    Gpu(submission::Submission)
}

struct CommittedMergeRollback {
    merging: Box<MergingStampStroke>,
    adopted: Vec<DestMeta>,
    restore_paint: Vec<crate::LayerPage>,
    restore_masks: Vec<([u32; 2], MaskPage)>,
    prev_target: Option<(RasterRevision, crate::raster::contents::Contents)>,
    prev_backing: Option<Option<Arc<RasterData>>>,
    prev_predecessor: Option<PredecessorPages>,
    replaced_predecessor: bool,
    publish_revision: Option<(RasterRevision, Arc<RasterData>)>,
    final_capture: Option<crate::raster::NativeCapture>,
}

struct MergeCheckpoint {
    submission: submission::Submission,
    started_this_frame: bool,
    prev_next_page: usize,
    prev_dest_len: usize,
    prev_capture_outputs: usize,
    prev_last_submission: Option<submission::Submission>,
    reused: Vec<(usize, DestMeta)>,
    prev_candidate_tiles: Vec<(layer_core::raster::TileKey, Option<layer_core::raster::RasterTile>)>,
    pending_handoff: Option<crate::raster::NativeCapture>,
    committed: Option<CommittedMergeRollback>,
}

pub(crate) struct PredecessorPages {
    pub target: SourceTarget,
    pub stroke_id: Option<StrokeId>,
    pub predecessor_rev: RasterRevision,
    pub publication_rev: Option<RasterRevision>,
    pub adopted: bool,
    pub bounds: PixelRect,
    pub versions: crate::raster::contents::Versions,
    pub data: Arc<RasterData>,
    pub color_pages: IdMap<[u32; 2], Option<resident::Resident<crate::source_access::RawTile>>>,
    pub mask_pages: IdMap<[u32; 2], Option<MaskPage>>,
}

impl StrokeResources {
    #[allow(clippy::too_many_arguments)]
    fn new(
        target: SourceTarget,
        stroke_id: StrokeId,
        generation: u64,
        extent: [u32; 2],
        is_mask: bool,
        mask_default: f32,
        style: DabStyle,
        storage: StorageMode,
        constant_rgb: [f32; 3],
        grain_view: wgpu::TextureView,
        selection_bind_group: wgpu::BindGroup,
        finish_reserve: Option<residency::Reservation>,
    ) -> Self {
        Self {
            target,
            stroke_id,
            generation,
            extent,
            is_mask,
            mask_default,
            style,
            storage,
            mixed_primaries: false,
            reduced: None,
            saved_reduced: None,
            constant_rgb,
            grain_tile: [0.0; 4],
            grain_axes: [0.0; 4],
            grain_lod: 0.0,
            grain_depth: 0.0,
            grain_extent: [1, 1],
            grain_view,
            paper_tooth: None,
            selection_bind_group,
            committed_slots: IdMap::default(),
            preview_slots: IdMap::default(),
            display_preview_shift: 0,
            display_preview_slots: IdMap::default(),
            committed_pages: BTreeSet::new(),
            committed_tree: layer_core::raster::ContentTree::default(),
            committed_page_names: IdMap::default(),
            preview_pages: BTreeSet::new(),
            tip_tree: layer_core::raster::ContentTree::default(),
            preview_page_damage: IdMap::default(),
            preview_page_slots: IdMap::default(),
            committed_bounds: PixelRect::EMPTY,
            preview_bounds: PixelRect::EMPTY,
            live_preview_done: None,
            last_submission: None,
            last_preview_submission: None,
            wet_mix: None,
            fields: FieldSlots::default(),
            preview_fields: PreviewFieldSlots::default(),
            page_blocks: std::array::from_fn(|_| IdMap::default()),
            page_pigments: IdMap::default(),
            contact_tail: None,
            second_needs_finish: false,
            second_pigment: None,
            finish_reserve,
        }
    }

    fn tail_page_is_mixed(&self, tail: &contact::PooledContactTail, page: [u32; 2]) -> bool {
        if self.style.mode != DabMode::Paint {
            return false;
        }
        if tail.page_mixed.contains(&page) {
            return true;
        }
        match self.page_primary_mode(page) {
            Some(StorageMode::ContactMixed) => true,
            Some(StorageMode::ContactF32) => {
                let committed_rgb = self
                    .page_pigments
                    .get(&page)
                    .copied()
                    .unwrap_or(self.constant_rgb);
                tail.page_pigments
                    .get(&page)
                    .is_some_and(|&rgb| rgb != committed_rgb)
            }
            _ => false,
        }
    }

    fn refresh_live(
        &mut self, sel: wgpu::BindGroup, mask_default: f32,
        grain_extent: [u32; 2], grain_view: wgpu::TextureView,
        paper_tooth: Option<PaperToothSource>, style: DabStyle,
    ) {
        self.selection_bind_group = sel;
        self.mask_default = mask_default;
        if !self.storage.is_reduced() {
            self.grain_extent = grain_extent;
            self.grain_view = grain_view;
            self.paper_tooth = paper_tooth;
            self.style = style;
        }
    }

    fn total_bounds(&self) -> PixelRect {
        self.committed_bounds.union(self.preview_bounds)
    }

    fn committed_empty(&self) -> bool {
        self.committed_slots.is_empty()
            && self.committed_pages.is_empty()
            && field_slot_count(&self.fields) == 0
            && self.second_pigment.as_ref().is_none_or(|p| p.committed.is_empty())
            && !self.wet_mix.as_ref().is_some_and(|w| !w.preview && w.initialized)
    }

    fn has_preview_state(&self) -> bool {
        !self.preview_slots.is_empty()
            || field_slot_count(&self.preview_fields) > 0
            || self.second_pigment.as_ref().is_some_and(|p| !p.preview.is_empty())
            || !self.display_preview_slots.is_empty()
            || self.display_preview_shift > 0
            || !self.preview_pages.is_empty()
            || !self.preview_bounds.is_empty()
            || self.contact_tail.is_some()
    }

    fn has_any_pages(&self, include_preview: bool) -> bool {
        !self.committed_pages.is_empty() || (include_preview && !self.preview_pages.is_empty())
    }

    fn touches_page(&self, page: [u32; 2], include_preview: bool) -> bool {
        self.committed_pages.contains(&page)
            || (include_preview && self.preview_pages.contains(&page))
    }

    fn signature(&self, include_preview: bool) -> Option<StampOverlaySignature> {
        if !self.has_any_pages(include_preview) {
            return None;
        }
        let (tip_id, tip_level) = if include_preview {
            self.contact_tail
                .as_ref()
                .map_or((0, 0), |tail| (tail.id, tail.level_cap))
        } else {
            (0, 0)
        };
        Some(StampOverlaySignature {
            committed: self.committed_tree.clone(),
            tip: if include_preview {
                self.tip_tree.clone()
            } else {
                crate::raster::contents::empty_tree().clone()
            },
            tip_id,
            tip_level,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn record_batch_pages(
        &mut self,
        preview: bool,
        batch_pages: &BTreeSet<[u32; 2]>,
        batch_page_rects: &IdMap<[u32; 2], PixelRect>,
        batch_page_slots: &IdMap<[u32; 2], u16>,
        damage: PixelRect,
        generation: u64,
        receipt: submission::Submission,
    ) {
        self.generation = generation;
        if preview {
            self.preview_pages.extend(batch_pages.iter().copied());
            for (&page, &rect) in batch_page_rects {
                union_page_rect(&mut self.preview_page_damage, page, rect);
            }
            for (&page, &mask) in batch_page_slots {
                if mask != 0 {
                    *self.preview_page_slots.entry(page).or_insert(0) |= mask;
                }
            }
            self.preview_bounds = self.preview_bounds.union(damage);
            for &page in batch_pages {
                self.tip_tree.set(page, Some(ContentName::fresh()));
            }
            self.last_preview_submission = Some(receipt);
        } else {
            self.committed_pages.extend(batch_pages.iter().copied());
            self.committed_bounds = self.committed_bounds.union(damage);
            for &page in batch_pages {
                let name = ContentName::fresh();
                self.committed_tree.set(page, Some(name));
                self.committed_page_names.insert(page, name);
            }
            self.last_submission = Some(receipt);
        }
    }

    fn slot_at(&self, field: Option<usize>, preview: bool, coord: [u32; 2]) -> Option<SlotRef> {
        match (field, preview) {
            (None, true) => self.preview_slots.get(&coord).map(|&slot| SlotRef { block: 0, slot }),
            (None, false) => self.committed_slots.get(&coord).copied(),
            (Some(f), true) => self.preview_fields[f].get(&coord).map(|&slot| SlotRef { block: 0, slot }),
            (Some(f), false) => self.fields[f].get(&coord).copied(),
        }
    }

    fn insert_slot(&mut self, field: Option<usize>, preview: bool, coord: [u32; 2], slot_ref: SlotRef) {
        match (field, preview) {
            (None, true) => { self.preview_slots.insert(coord, slot_ref.slot); }
            (None, false) => { self.committed_slots.insert(coord, slot_ref); }
            (Some(f), true) => { self.preview_fields[f].insert(coord, slot_ref.slot); }
            (Some(f), false) => { self.fields[f].insert(coord, slot_ref); }
        }
    }

    fn full_slot_grid(&self, page: [u32; 2], use_preview: bool) -> [[i32; 4]; 9] {
        page_slot_grid(page, |c| {
            use_preview
                .then(|| self.preview_slots.get(&c).map(|&s| (s | PREVIEW_SLOT_BIT) as i32))
                .flatten()
                .or_else(|| self.committed_slots.get(&c).map(|sr| sr.slot as i32))
                .unwrap_or(-1)
        })
    }

    fn page_has_slot<T>(map: &IdMap<[u32; 2], T>, page: [u32; 2]) -> bool {
        (0..16u32).any(|i| map.contains_key(&[page[0] * 4 + (i & 3), page[1] * 4 + (i >> 2)]))
    }
    fn page_has_committed_primary(&self, page: [u32; 2]) -> bool { Self::page_has_slot(&self.committed_slots, page) }
    fn page_has_preview_primary(&self, page: [u32; 2]) -> bool {
        Self::page_has_slot(&self.preview_slots, page) || (self.display_preview_shift > 0 && self.preview_pages.contains(&page))
    }
    fn page_has_scalar_field(&self, page: [u32; 2], use_preview: bool) -> bool {
        [EDGE_DEPTH, SECOND_HITS, SECOND_FINISHED].into_iter().any(|f| {
            Self::page_has_slot(&self.fields[f], page) || (use_preview && Self::page_has_slot(&self.preview_fields[f], page))
        })
    }
    fn page_primary_mode(&self, page: [u32; 2]) -> Option<StorageMode> {
        if !self.page_has_committed_primary(page) { return None; }
        if !self.mixed_primaries { return Some(self.storage); }
        StorageMode::BY_RANK_DESC.into_iter().find(|m| self.page_blocks[m.index()].contains_key(&page)).or(Some(self.storage))
    }
    fn resolve_page_mode(&self, page: [u32; 2], use_preview: bool) -> StorageMode {
        if !self.mixed_primaries { return self.storage; }
        if let Some(mode) = self.page_primary_mode(page) { return mode; }
        if use_preview && self.page_has_preview_primary(page) { return self.storage; }
        if self.page_has_scalar_field(page, use_preview) { return StorageMode::Scalar; }
        self.storage
    }
    fn resident_primary_modes(&self) -> [bool; StorageMode::COUNT] {
        let mut modes = [false; StorageMode::COUNT];
        if self.mixed_primaries {
            for mode in StorageMode::ALL {
                modes[mode.index()] = self.page_blocks[mode.index()].keys().any(|&p| self.page_primary_mode(p) == Some(mode));
            }
        }
        if modes.iter().all(|&has| !has) { modes[self.storage.index()] = true; }
        modes
    }
    fn has_scalar_only_page(&self) -> bool {
        self.mixed_primaries && (self.page_blocks[StorageMode::Scalar.index()].keys().any(|&p| !self.page_has_committed_primary(p))
            || !self.preview_fields[SECOND_HITS].is_empty() || !self.preview_fields[SECOND_FINISHED].is_empty())
    }
    fn reduced_promote_meta(&self) -> Option<(ReducedPromoteMeta, u32)> {
        let cert = self.reduced.as_ref()?;
        let (gb, gc, gm, invert_grain) = grain_tone_mode(&self.style, cert.plan.post_grain_mult && self.grain_depth > 0.0);
        Some((ReducedPromoteMeta {
            pitch: cert.pitch, post_grain_mult: cert.plan.post_grain_mult,
            grain_view: self.grain_view.clone(), grain_tile: self.grain_tile, grain_axes: self.grain_axes,
            grain_params: [self.grain_depth, self.grain_lod, gb, gc], invert_grain,
        }, gm))
    }
    fn save_reduced_if_needed(&mut self) {
        if self.saved_reduced.is_none() && self.storage.is_reduced()
            && let Some((meta, grain_mode)) = self.reduced_promote_meta()
        {
            self.reduced = None;
            self.saved_reduced = Some(SavedReduced {
                mode: self.storage, meta, grain_mode,
                sharp_grain: self.style.grain_eligibility().sharp, seams: IdMap::default(),
            });
        }
    }
    fn reduced_slot_at(&self, coord: [u32; 2]) -> Option<SlotRef> {
        if !self.mixed_primaries { return self.committed_slots.get(&coord).copied(); }
        let saved = self.saved_reduced.as_ref()?;
        if self.page_primary_mode(slot_page(coord)) == Some(saved.mode) {
            self.committed_slots.get(&coord).copied()
        } else {
            saved.seams.get(&coord).copied()
        }
    }
    fn preview_requires_promotion(&self, page: [u32; 2], target_storage: StorageMode) -> bool {
        self.mixed_primaries && self.page_primary_mode(page).is_some_and(|m| m.rank() < target_storage.rank())
    }
    fn preview_dabs_require_promotion(&self, style: &DabStyle, dabs: &[Dab], extent: [u32; 2], target_storage: StorageMode) -> bool {
        if !self.mixed_primaries { return false; }
        let (rule, pad) = (style.rendering.accumulation, if target_storage.is_reduced() { layer_render::stamp_conservative_reduced_pad(style, self.is_mask) } else { 0 });
        let second = second_field(style, self.is_mask).map(|s| second_accum_style(style, s));
        let mut pages = PageBits::new(extent);
        for &dab in dabs {
            if !dab.is_second_tip() {
                if dab_is_fed(rule, &dab) { pages.mark_dab(dab, style, extent, pad); }
            } else if let Some(ss) = second.as_ref() {
                let hit = second_hit_dab(&dab);
                if dab_is_fed(ss.rendering.accumulation, &hit) { pages.mark_dab(hit, ss, extent, 0); }
            }
        }
        pages.any_page(|p| self.preview_requires_promotion(p, target_storage))
    }

    fn field_grid(&self, field: usize, page: [u32; 2], use_preview: bool, storage: StorageMode) -> [[i32; 4]; 9] {
        let (committed, preview) = (&self.fields[field], &self.preview_fields[field]);
        page_slot_grid(page, |c| match (use_preview, storage) {
            (true, StorageMode::Scalar) => preview
                .get(&c)
                .map(|&s| (s | PREVIEW_SLOT_BIT) as i32)
                .or_else(|| committed.get(&c).map(|sr| sr.slot as i32))
                .unwrap_or(-1),
            (true, _) => preview.get(&c).map_or(-1, |&s| s as i32),
            (false, _) => committed.get(&c).map_or(-1, |sr| sr.slot as i32),
        })
    }

    fn wet_merge_region(&self, page: [u32; 2]) -> Option<ResolveRegion> {
        self.wet_mix.as_ref().filter(|wet| !wet.preview)?;
        let normal_second = second_field(&self.style, self.is_mask)
            .is_some_and(|s| s.join.paints_outside_main());
        let mut slot_mask = 0u16;
        for bit in 0..16 {
            let local = [bit % 4, bit / 4];
            let slot = [page[0] * 4 + local[0], page[1] * 4 + local[1]];
            let main_hit = self.committed_slots.contains_key(&slot) && self.fields[WET_AMOUNT].contains_key(&slot);
            let second_hit = normal_second && self.fields[SECOND_HITS].contains_key(&slot);
            if main_hit || second_hit {
                slot_mask |= 1 << bit;
            }
        }
        let bounds = slot_mask_bounds(slot_mask);
        let origin = [bounds.min_x(), bounds.min_y()];
        (slot_mask != 0).then(|| ResolveRegion {
            src_origin: origin,
            out_origin: origin,
            size: [bounds.width(), bounds.height()],
            slot_mask,
            ..ResolveRegion::full_page()
        })
    }
}

fn page_slot_grid(page: [u32; 2], lookup: impl Fn([u32; 2]) -> i32) -> [[i32; 4]; 9] {
    let index = |tx: u32, ty: u32| -> i32 {
        if !(1..=4).contains(&tx) || !(1..=4).contains(&ty) {
            return -1;
        }
        lookup([page[0] * 4 + tx - 1, page[1] * 4 + ty - 1])
    };
    std::array::from_fn(|i| std::array::from_fn(|j| index(((i * 4 + j) % 6) as u32, ((i * 4 + j) / 6) as u32)))
}

fn reduced_slot_grid(
    page: [u32; 2],
    committed_at: impl Fn([u32; 2]) -> Option<SlotRef>,
    preview: Option<&IdMap<[u32; 2], u32>>,
    pool: Option<&BlockPool>,
) -> ([[i32; 4]; 9], Option<wgpu::Buffer>, Option<ReducedSeamGather>) {
    let mut single_block = None;
    let mut multi_block = false;
    let mut raw = [None::<SlotRef>; 36];
    let mut flat = [-1i32; 36];
    for idx in 0..36usize {
        let (Some(sx), Some(sy)) = ((page[0] * 4 + (idx % 6) as u32).checked_sub(1), (page[1] * 4 + (idx / 6) as u32).checked_sub(1)) else {
            continue;
        };
        if let Some(&pslot) = preview.and_then(|p| p.get(&[sx, sy])) {
            flat[idx] = (pslot | PREVIEW_SLOT_BIT) as i32;
        } else if let Some(sr) = committed_at([sx, sy]) {
            raw[idx] = Some(sr);
            flat[idx] = sr.slot as i32;
            multi_block |= single_block.is_some_and(|b| b != sr.block);
            single_block.get_or_insert(sr.block);
        }
    }
    let gather = multi_block.then(|| {
        let pool = pool.expect("reduced block pool exists");
        let mut g = ReducedSeamGather::new(pool.slot_bytes());
        for (entry, sr) in flat.iter_mut().zip(raw) {
            if let Some(sr) = sr {
                *entry = g.remap(pool, sr) as i32;
            }
        }
        g
    });
    let grid = std::array::from_fn(|i| [flat[i * 4], flat[i * 4 + 1], flat[i * 4 + 2], flat[i * 4 + 3]]);
    let buf = pool.and_then(|p| {
        if gather.is_none() {
            single_block.map(|b| p.buffer(b).clone()).or_else(|| p.any_buffer().cloned())
        } else {
            p.any_buffer().cloned()
        }
    });
    (grid, buf, gather)
}

struct ConsumedSources { tiles: Vec<crate::scene::sources::ConsumedTile>, slot_bytes: u64, submission: Option<submission::Submission> }
struct SpareDestination { surface: DestinationSurface, fresh: bool }
struct MergingStampStroke {
    stroke: StrokeResources,
    pages: Vec<[u32; 2]>,
    next_page: usize,
    publication: Option<(RasterRevision, bool)>,
    selection_intent: Option<crate::raster::contents::Intent>,
    candidate: RasterData,
    destinations: Vec<StagedDestination>,
    spare_destinations: Vec<SpareDestination>,
    max_destinations: usize,
    dest_budget: residency::Reservation,
    source_reserve: residency::Reservation,
    consumed: Vec<ConsumedSources>,
    capture: Option<crate::raster::NativeCapture>,
    capture_part_tiles: usize,
    returned: Option<Arc<std::sync::Mutex<residency::Reservation>>>,
    piece_inputs: Option<(usize, usize, crate::scene::sources::AcceptedInputs)>,
    wait: MergeWait,
}

type FramePageDamage = (IdMap<[u32; 2], PixelRect>, std::cell::OnceCell<Vec<PixelRect>>);

pub(crate) struct StampEngine {
    pools: [Option<BlockPool>; StorageMode::COUNT],
    preview_pools: [Option<SlotPool>; StorageMode::COUNT],
    approved_preview: [usize; StorageMode::COUNT],
    preview_tier: Arc<residency::Tier>,
    dummy_copy_src: Option<wgpu::Buffer>,
    active: Option<StrokeResources>,
    opening: Option<(SourceTarget, StrokeId, bool)>,
    merging: Option<MergingStampStroke>,
    predecessor: Option<PredecessorPages>,
    display: StampDisplay,
    display_dirty: bool,
    frame_checkpoint: Option<FrameCheckpoint>,
    merge_checkpoint: Option<MergeCheckpoint>,
    frame_page_damage: IdMap<SourceTarget, FramePageDamage>,
    frame_page_slots: IdMap<SourceTarget, IdMap<[u32; 2], u16>>,
    keep_frame_damage: bool,
    resolve_staging: ResolveStaging,
    contact_tip_scratch: contact::ContactTipScratch,
    pub(crate) swatch_cache: Option<SwatchCache>,
    pub(crate) swatch_moving: bool,
    next_generation: u64,
    next_tip_id: u64,
}

fn brush_blend_code(mode: BrushBlendMode, style: &DabStyle, color: DocumentColor) -> u32 {
    crate::brush_blend_code(mode, style.blend_space, color.depth.is_float(), style.ordered_stamp)
}

fn resolve_blend_code(style: &DabStyle, color: DocumentColor) -> u32 {
    brush_blend_code(style.rendering.blend_mode, style, color)
}

#[derive(Default)]
pub(crate) struct StampPacketRequirements {
    pub half: bool,
    pub modes: [bool; StorageMode::COUNT],
    pub paper_modes: [bool; StorageMode::COUNT],
    pub resolve_mask_modes: [[bool; 2]; StorageMode::COUNT],
    pub contact_accum: [bool; 4],
    pub contact_resolve: bool,
    pub contact_mixed_accum: [bool; 4],
    pub contact_mixed_resolve: bool,
    pub contact_promote: bool,
    pub second_plain: [[bool; 2]; 4],
    pub second_ordered: [bool; 4],
    pub second_wet: [[bool; 2]; 2],
    pub second_finish: bool,
    pub second_accum_variants: [u32; 2],
    pub edge_depth: bool,
    pub accum_variants: u32,
    pub promote: bool,
    pub promote_reduced: bool,
    pub copy_slots: bool,
    pub wet: [bool; WET_DEPOSIT_COUNT],
    pub wet_paper: [bool; WET_DEPOSIT_PLAIN_PAINT],
    pub wet_gather: [bool; WET_DEPOSIT_COPIES],
    pub wet_resolve: [[bool; 2]; 2],
    pub wet_spread: u8,
}

impl StampPacketRequirements {
    pub(crate) fn mark_second(
        &mut self,
        mode: StorageMode,
        style: &DabStyle,
        second: &layer_render::SecondBrushStyle,
    ) {
        if mode.is_reduced() {
            return;
        }
        let st = second_accum_style(style, second);
        self.second_accum_variants[usize::from(st.grain_eligibility().paper_tooth)] |= 1 << accum_variant(&st, false);
        self.second_finish |= second_may_need_finish(&st);
        self.copy_slots = true;
        match style_resolve_route(style, false) {
            pipelines::ResolveRoute::Plain => {
                if let Some(i) = pipelines::SECOND_MODES.iter().position(|&m| m == mode) {
                    self.second_plain[i][0] = true;
                }
            }
            pipelines::ResolveRoute::PlainEdged => {
                if let Some(i) = pipelines::SECOND_MODES.iter().position(|&m| m == mode) {
                    self.second_plain[i][1] = true;
                }
            }
            pipelines::ResolveRoute::OrderedSeparate => {
                if let Some(i) = pipelines::SECOND_MODES.iter().position(|&m| m == mode) {
                    self.second_ordered[i] = true;
                }
            }
            pipelines::ResolveRoute::Wet => {
                if let Some(i) = pipelines::WET_MODES.iter().position(|&m| m == mode) {
                    self.second_wet[i][0] = true;
                }
            }
            pipelines::ResolveRoute::WetEdged => {
                if let Some(i) = pipelines::WET_MODES.iter().position(|&m| m == mode) {
                    self.second_wet[i][1] = true;
                }
            }
            _ => {}
        }
    }
}

impl StampEngine {
    pub fn new(display_tier: &Arc<residency::Tier>) -> Self {
        Self {
            pools: std::array::from_fn(|_| None),
            preview_pools: std::array::from_fn(|_| None),
            approved_preview: [0; StorageMode::COUNT],
            preview_tier: residency::Tier::within(display_tier),
            dummy_copy_src: None,
            active: None,
            opening: None,
            merging: None,
            predecessor: None,
            display: StampDisplay::default(),
            display_dirty: false,
            frame_checkpoint: None,
            merge_checkpoint: None,
            frame_page_damage: IdMap::default(),
            frame_page_slots: IdMap::default(),
            keep_frame_damage: false,
            resolve_staging: ResolveStaging::default(),
            contact_tip_scratch: contact::ContactTipScratch::default(),
            swatch_cache: None,
            swatch_moving: false,
            next_generation: 1,
            next_tip_id: 1,
        }
    }

    pub(crate) fn recycle_swatch(&mut self, sw: Box<SwatchPreview>) {
        let (reservoir, walk_weights) = match sw.wet {
            Some(w) => (Some(w.reservoir), w.walk_weights),
            None => (None, None),
        };
        self.swatch_cache = Some(SwatchCache {
            ground: sw.ground, pool: Some(sw.pool_buf), field: sw.field_buf,
            reservoir, walk_weights, out: sw.out_view.map(|v| (sw.extents[0], v)), _reservation: sw._reservation,
        });
    }

    pub(crate) fn rebind_preview_tier(&mut self, display_tier: &Arc<residency::Tier>) {
        self.preview_pools = std::array::from_fn(|_| None);
        if self.contact_tip_scratch.clear() {
            self.resolve_staging.bindings.clear();
        }
        self.preview_tier = residency::Tier::within(display_tier);
    }

    pub fn begin_frame(&mut self, batches: &[DabBatch]) {
        self.opening = batches
            .iter()
            .find(|batch| {
                batch.kind == DabBatchKind::Preview
                    && batch.stroke_start
                    && crate::uses_stamp_storage_batch(batch)
                    && !batches.iter().any(|other| other.kind == DabBatchKind::Persistent && other.stroke_id == batch.stroke_id)
            })
            .map(|batch| (batch.target, batch.stroke_id, crate::is_pooled_contact_batch(batch)));
        if !std::mem::take(&mut self.keep_frame_damage) {
            self.frame_page_damage.clear();
            self.frame_page_slots.clear();
        }
        self.resolve_staging.begin_frame();
    }

    pub fn keep_frame_damage_for_next_commit(&mut self) {
        self.keep_frame_damage = true;
    }

    pub fn note_frame_page_slots(
        &mut self,
        target: SourceTarget,
        slots: &IdMap<[u32; 2], u16>,
    ) {
        if slots.is_empty() {
            return;
        }
        let dst = self.frame_page_slots.entry(target).or_default();
        for (&page, &mask) in slots {
            if mask != 0 {
                *dst.entry(page).or_insert(0) |= mask;
            }
        }
    }

    pub fn frame_page_slot_mask(&self, target: SourceTarget, page: [u32; 2]) -> Option<u16> {
        self.frame_page_slots
            .get(&target)
            .and_then(|pages| pages.get(&page).copied())
    }

    pub fn note_frame_page_damage(
        &mut self,
        target: SourceTarget,
        pages: &IdMap<[u32; 2], PixelRect>,
    ) {
        if pages.is_empty() {
            return;
        }
        let (dst, joined) = self.frame_page_damage.entry(target).or_default();
        joined.take();
        for (&page, &rect) in pages {
            union_page_rect(dst, page, rect);
        }
    }

    pub fn frame_damage_regions(&self, target: SourceTarget) -> &[PixelRect] {
        self.frame_page_damage.get(&target).map_or(&[], |(pages, joined)| {
            joined.get_or_init(|| crate::scene::scale::Damage::from_regions(pages.values().copied()).regions)
        })
    }

    fn bump_generation(&mut self) -> u64 {
        let g = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        g
    }

    pub(crate) fn bump_tip_id(&mut self) -> u64 {
        let id = self.next_tip_id;
        self.next_tip_id = self.next_tip_id.wrapping_add(1).max(1);
        id
    }

    fn release_idle_stamp_preview_pools(&mut self) {
        let mut released = false;
        for slot in &mut self.preview_pools {
            if slot.as_mut().is_some_and(SlotPool::is_idle) {
                *slot = None;
                released = true;
            }
        }
        if released {
            self.resolve_staging.bindings.clear();
        }
    }

    fn release_idle_preview_pools(&mut self) {
        let mut released = false;
        for slot in &mut self.preview_pools {
            if slot.as_mut().is_some_and(SlotPool::is_idle) {
                *slot = None;
                released = true;
            }
        }
        if !self.has_retained_contact_tail() && !self.contact_tip_scratch.is_reserved() {
            released |= self.contact_tip_scratch.clear();
        }
        if released {
            self.resolve_staging.bindings.clear();
        }
    }

    pub(crate) fn forget_resolve_views(&mut self, retired: &[wgpu::TextureView]) {
        if retired.is_empty() { return; }
        self.resolve_staging.bindings.forget(|key| retired.contains(&key.5) || retired.contains(&key.6));
    }

    pub(crate) fn reclaim_idle_preview_pools(&mut self) {
        if self.active.is_none()
            || self.preview_tier.headroom(residency::Class::Refinement) == 0
        {
            self.release_idle_preview_pools();
        } else if !self.has_retained_contact_tail()
            && !self.contact_tip_scratch.is_reserved()
            && self.contact_tip_scratch.clear()
        {
            self.resolve_staging.bindings.clear();
        }
    }

    pub(crate) fn clear_contact_tip_reservation(&mut self) {
        self.contact_tip_scratch.set_reserved(false);
        self.reclaim_idle_preview_pools();
    }

    fn can_alloc_preview_modes(&mut self, device: &PipelineDevice, demand: &[(StorageMode, usize)], reclaim: bool) -> bool {
        let mut by_mode = [0usize; StorageMode::COUNT];
        for &(mode, count) in demand { by_mode[mode.index()] = by_mode[mode.index()].saturating_add(count); }
        let Some(total) = StorageMode::ALL.into_iter().try_fold(0u64, |sum, mode| {
            let count = by_mode[mode.index()];
            if count == 0 { return Some(sum); }
            if count as u32 > preview_max_slots(device, mode).max(1) { return None; }
            let reclaimed = if reclaim {
                self.active.as_ref().filter(|a| a.last_preview_submission.as_ref().is_none_or(|sub| sub.submitted())).map_or(0, |a| {
                    usize::from(a.storage == mode) * (a.preview_slots.len() + a.display_preview_slots.len())
                        + usize::from(mode == StorageMode::Scalar) * field_slot_count(&a.preview_fields)
                        + usize::from(mode == StorageMode::ColorF32) * a.second_pigment.as_ref().map_or(0, |p| p.preview.len())
                })
            } else { 0 };
            let effective = count.saturating_sub(reclaimed);
            if effective == 0 { return Some(sum); }
            let bytes = match self.preview_pools[mode.index()].as_mut() {
                Some(pool) => pool.can_allocate(effective).then(|| pool.growth_bytes(effective))?,
                None => u64::from(preview_initial_cap(device, mode, effective)) * mode.slot_bytes(),
            };
            Some(sum.saturating_add(bytes))
        }) else {
            return false;
        };
        if total == 0 || self.preview_tier.headroom(residency::Class::Visible) >= total {
            return true;
        }
        self.release_idle_preview_pools();
        self.preview_tier.headroom(residency::Class::Visible) >= total
    }

    pub(crate) fn clear_approved_preview(&mut self) { self.approved_preview = [0; StorageMode::COUNT]; }

    fn try_alloc_preview_slots(
        &mut self,
        device: &PipelineDevice,
        encoder: &mut submission::CommandEncoder,
        mode: StorageMode,
        count: usize,
    ) -> Option<Vec<u32>> {
        if count == 0 {
            return Some(Vec::new());
        }
        let max_slots = preview_max_slots(device, mode).max(1);
        if count as u32 > max_slots {
            return None;
        }
        let plan = count.max(self.approved_preview[mode.index()]);
        if self.preview_pools[mode.index()].is_none() {
            let initial_cap = preview_initial_cap(device, mode, plan);
            let needed_bytes = u64::from(initial_cap) * mode.slot_bytes();
            if self.preview_tier.headroom(residency::Class::Visible) < needed_bytes {
                self.release_idle_preview_pools();
                if self.preview_tier.headroom(residency::Class::Visible) < needed_bytes {
                    return None;
                }
            }
            self.preview_pools[mode.index()] = Some(SlotPool::with_initial_capacity(
                device,
                &self.preview_tier,
                mode,
                initial_cap,
                max_slots,
            ));
        }
        if !self.preview_pools[mode.index()]
            .as_mut()?
            .can_allocate_within(count, plan, &self.preview_tier)
        {
            for (idx, slot) in self.preview_pools.iter_mut().enumerate() {
                if idx != mode.index() && slot.as_mut().is_some_and(SlotPool::is_idle) {
                    *slot = None;
                }
            }
            if !self.preview_pools[mode.index()]
                .as_mut()?
                .can_allocate_within(count, plan, &self.preview_tier)
            {
                return None;
            }
        }
        let slots = self.preview_pools[mode.index()].as_mut()?.alloc_many_planned(device, encoder, count, plan).ok()?;
        self.approved_preview[mode.index()] = self.approved_preview[mode.index()].saturating_sub(count);
        Some(slots)
    }

    fn dummy_copy_src_buf(&mut self, device: &PipelineDevice) -> wgpu::Buffer {
        self.dummy_copy_src
            .get_or_insert_with(|| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("stamp copy dummy source"),
                    size: 16,
                    usage: wgpu::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                })
            })
            .clone()
    }

    fn pool(&self, mode: StorageMode) -> Option<&BlockPool> {
        self.pools[mode.index()].as_ref()
    }

    fn preview_pool(&self, mode: StorageMode) -> Option<&SlotPool> {
        self.preview_pools[mode.index()].as_ref()
    }

    fn work_buffer(&self, mode: StorageMode, preview: bool, block: u32) -> &wgpu::Buffer {
        if preview {
            self.preview_pools[mode.index()].as_ref().expect("stamp preview pool exists").buffer()
        } else {
            self.pools[mode.index()].as_ref().expect("stamp pool exists").buffer(block)
        }
    }

    pub fn force_reclaim_all(&mut self) {
        let mut released = false;
        for pool in self.pools.iter_mut().flatten() {
            released |= pool.force_reclaim_all();
        }
        for pool in self.preview_pools.iter_mut().flatten() {
            pool.force_reclaim_all();
        }
        if released {
            self.resolve_staging.bindings.clear();
        }
        self.reclaim_idle_preview_pools();
    }

    fn restore_snapshot(active: &mut StrokeResources, snap: ActiveSnapshot) {
        active.storage = snap.storage;
        active.mixed_primaries = snap.mixed_primaries;
        active.reduced = snap.reduced;
        active.saved_reduced = snap.saved_reduced;
        if let Some((style, grain_extent, grain_view, paper_tooth)) = snap.reduced_live {
            (active.style, active.grain_extent, active.grain_view, active.paper_tooth) =
                (style, grain_extent, grain_view, paper_tooth);
        }
        active.constant_rgb = snap.constant_rgb;
        active.committed_slots = snap.committed_slots;
        if let Some(wet) = active.wet_mix.as_mut() {
            wet.initialized = snap.wet_initialized;
            wet.cursor = snap.wet_cursor;
            wet.pending_group = snap.wet_pending_group;
        }
        active.preview_slots = snap.preview_slots;
        active.display_preview_shift = snap.display_preview_shift;
        active.display_preview_slots = snap.display_preview_slots;
        active.committed_pages = snap.committed_pages;
        active.committed_tree = snap.committed_tree;
        active.committed_page_names = snap.committed_page_names;
        active.preview_pages = snap.preview_pages;
        active.tip_tree = snap.tip_tree;
        active.preview_page_damage = snap.preview_page_damage;
        active.preview_page_slots = snap.preview_page_slots;
        active.committed_bounds = snap.committed_bounds;
        active.preview_bounds = snap.preview_bounds;
        active.generation = snap.generation;
        active.live_preview_done = snap.live_preview_done;
        active.last_submission = snap.last_submission;
        active.last_preview_submission = snap.last_preview_submission;
        active.fields = snap.fields;
        active.preview_fields = snap.preview_fields;
        active.page_blocks = snap.page_blocks;
        for page in snap.page_pigments_added {
            active.page_pigments.remove(&page);
        }
        active.contact_tail = snap.contact_tail;
        active.second_needs_finish = snap.second_needs_finish;
        active.second_pigment = snap.second_pigment;
    }

    fn record_frame_checkpoint(&mut self, submission: submission::Submission, replacing: bool) {
        if let Some(cp) = self.frame_checkpoint.as_mut() {
            if cp.submission.same(&submission)
                && replacing
                && let Some(active) = self.active.take()
            {
                let same_mutated = matches!(
                    &cp.state,
                    FrameCheckpointState::Mutated(s) if s.target == active.target && s.stroke_id == active.stroke_id
                );
                if same_mutated {
                    let prev = std::mem::replace(&mut cp.state, FrameCheckpointState::Empty);
                    if let FrameCheckpointState::Mutated(snap) = prev {
                        cp.state = FrameCheckpointState::Replaced(Box::new(active), Some(snap), false);
                    }
                } else {
                    cp.retired_on_submit.push(active);
                }
            }
            return;
        }
        let state = if replacing {
            match self.active.take() {
                Some(old) => FrameCheckpointState::Replaced(Box::new(old), None, false),
                None => FrameCheckpointState::Empty,
            }
        } else if let Some(active) = &self.active {
            FrameCheckpointState::Mutated(Box::new(ActiveSnapshot {
                target: active.target,
                stroke_id: active.stroke_id,
                storage: active.storage,
                mixed_primaries: active.mixed_primaries,
                reduced: active.reduced.clone(),
                saved_reduced: active.saved_reduced.clone(),
                reduced_live: active.reduced.is_some().then(|| (active.style.clone(), active.grain_extent, active.grain_view.clone(), active.paper_tooth.clone())),
                constant_rgb: active.constant_rgb,
                committed_slots: active.committed_slots.clone(),
                wet_initialized: active.wet_mix.as_ref().is_some_and(|w| w.initialized),
                wet_cursor: active.wet_mix.as_ref().map_or_else(WetCursor::default, |w| w.cursor),
                wet_pending_group: active.wet_mix.as_ref().and_then(|w| w.pending_group.clone()),
                preview_slots: active.preview_slots.clone(),
                display_preview_shift: active.display_preview_shift,
                display_preview_slots: active.display_preview_slots.clone(),
                committed_pages: active.committed_pages.clone(),
                committed_tree: active.committed_tree.clone(),
                committed_page_names: active.committed_page_names.clone(),
                preview_pages: active.preview_pages.clone(),
                tip_tree: active.tip_tree.clone(),
                preview_page_damage: active.preview_page_damage.clone(),
                preview_page_slots: active.preview_page_slots.clone(),
                committed_bounds: active.committed_bounds,
                preview_bounds: active.preview_bounds,
                generation: active.generation,
                live_preview_done: active.live_preview_done,
                last_submission: active.last_submission.clone(),
                last_preview_submission: active.last_preview_submission.clone(),
                fields: active.fields.clone(),
                preview_fields: active.preview_fields.clone(),
                page_blocks: active.page_blocks.clone(),
                page_pigments_added: Vec::new(),
                contact_tail: active.contact_tail.clone(),
                second_needs_finish: active.second_needs_finish,
                second_pigment: active.second_pigment.clone(),
            }))
        } else {
            FrameCheckpointState::Empty
        };
        self.frame_checkpoint = Some(FrameCheckpoint {
            submission,
            state,
            retired_on_submit: Vec::new(),
        });
    }

    fn record_contact_page_pigment(&mut self, page: [u32; 2], rgb: [f32; 3]) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        if let std::collections::hash_map::Entry::Vacant(entry) = active.page_pigments.entry(page) {
            entry.insert(rgb);
            if let Some(cp) = self.frame_checkpoint.as_mut()
                && let FrameCheckpointState::Mutated(snap) = &mut cp.state
                && snap.target == active.target
                && snap.stroke_id == active.stroke_id
            {
                snap.page_pigments_added.push(page);
            }
        }
    }

    fn release_replaced_previews(&mut self, frame: submission::Submission) {
        let Some(cp) = self.frame_checkpoint.as_mut() else {
            return;
        };
        if !cp.submission.same(&frame) {
            return;
        }
        let FrameCheckpointState::Replaced(old, _, retired) = &mut cp.state else {
            return;
        };
        if *retired {
            return;
        }
        *retired = true;
        let prev_sub = old.last_preview_submission.clone().or_else(|| Some(frame.clone()));
        let field_slots: Vec<u32> = old
            .preview_fields
            .iter()
            .flat_map(|f| f.values().copied())
            .collect();
        let pigment_slots: Vec<u32> = old.second_pigment.as_ref().map(|p| p.preview.values().copied().collect()).unwrap_or_default();
        let preview_slots: Vec<u32> = old.preview_slots.values().copied().collect();
        let display_slots: Vec<u32> = old.display_preview_slots.values().copied().collect();
        let storage = old.storage;
        if !field_slots.is_empty()
            && let Some(pool) = self.preview_pools[StorageMode::Scalar.index()].as_mut()
        {
            pool.retire_reusable(frame.clone(), prev_sub.clone(), field_slots);
        }
        if !pigment_slots.is_empty() && let Some(pool) = self.preview_pools[StorageMode::ColorF32.index()].as_mut() {
            pool.retire_reusable(frame.clone(), prev_sub.clone(), pigment_slots);
        }
        if let Some(pool) = self.preview_pools[storage.index()].as_mut() {
            if !preview_slots.is_empty() {
                pool.retire_reusable(frame.clone(), prev_sub.clone(), preview_slots);
            }
            if !display_slots.is_empty() {
                pool.retire_reusable(frame, prev_sub, display_slots);
            }
        }
    }

    pub fn reconcile_pools(&mut self) {
        let mut released = false;
        for pool in self.pools.iter_mut().flatten() {
            released |= pool.reclaim_completed();
        }
        for pool in self.preview_pools.iter_mut().flatten() {
            pool.reconcile();
        }
        if released {
            self.resolve_staging.bindings.clear();
        }
        if let Some(cp) = self.frame_checkpoint.take() {
            if cp.submission.discarded() || cp.submission.submitted() { self.clear_approved_preview(); }
            if cp.submission.discarded() {
                self.contact_tip_scratch.set_reserved(false);
                match cp.state {
                    FrameCheckpointState::Empty => {
                        self.active = None;
                    }
                    FrameCheckpointState::Replaced(mut old, snap, _) => {
                        if let Some(snap) = snap {
                            Self::restore_snapshot(&mut old, *snap);
                        }
                        self.active = Some(*old);
                    }
                    FrameCheckpointState::Mutated(snap) => {
                        if let Some(active) = self.active.as_mut()
                            && active.target == snap.target
                            && active.stroke_id == snap.stroke_id
                        {
                            Self::restore_snapshot(active, *snap);
                        }
                    }
                }
            } else if cp.submission.submitted() {
                if let FrameCheckpointState::Replaced(old, _, previews_retired) = cp.state {
                    self.retire_stroke_inner(*old, Some(cp.submission.clone()), !previews_retired);
                }
                for mid in cp.retired_on_submit {
                    self.retire_stroke(mid, Some(cp.submission.clone()));
                }
            } else {
                self.frame_checkpoint = Some(cp);
            }
        }
        self.reclaim_idle_preview_pools();
    }

    pub fn has_active(&self) -> bool {
        self.active.is_some()
    }

    pub fn merge_pending(&self) -> bool {
        self.merging.is_some()
    }

    pub fn merging_target(&self) -> Option<SourceTarget> {
        self.merging.as_ref().map(|m| m.stroke.target)
    }
    pub fn merging_remaining_pages(&self) -> usize {
        self.merging.as_ref().map_or(0, |m| m.pages.len().saturating_sub(m.next_page))
    }
    #[cfg(test)]
    pub fn merging_window_cap(&self) -> usize {
        self.merging.as_ref().map_or(0, |m| m.max_destinations)
    }
    pub fn owns_capture(&self, target: SourceTarget, submission: Option<&submission::Submission>) -> bool {
        self.merging.as_ref().is_some_and(|m| m.stroke.target == target)
            || self.merge_checkpoint.as_ref().is_some_and(|mcp| {
                mcp.committed.as_ref().is_some_and(|c| c.merging.stroke.target == target)
                    && submission.is_none_or(|sub| mcp.submission.same(sub))
            })
    }

    pub fn has_hidden_display(&self) -> bool {
        !self.display.is_empty()
    }

    pub fn display_dirty(&self) -> bool {
        self.display_dirty
    }

    pub fn clear_display_dirty(&mut self) {
        self.display_dirty = false;
        self.keep_frame_damage = false;
        self.frame_page_damage.clear();
        self.frame_page_slots.clear();
        self.contact_tip_scratch.set_reserved(false);
        if !self.has_retained_contact_tail() && self.contact_tip_scratch.clear() {
            self.resolve_staging.bindings.clear();
        }
    }

    pub fn mark_display_dirty(&mut self) {
        self.display_dirty = true;
    }

    pub fn set_display(&mut self, display: StampDisplay) -> Vec<(SourceTarget, PixelRect)> {
        if self.display == display {
            return Vec::new();
        }
        let previous = self.display;
        self.display = display;
        self.display_dirty = true;
        self.keep_frame_damage = false;
        self.frame_page_damage.clear();
        self.frame_page_slots.clear();
        let mut damaged = Vec::new();
        let toggled = |id: StrokeId| previous.hides(id) != display.hides(id);
        for stroke in [
            self.active.as_ref(),
            self.merging.as_ref().map(|m| &m.stroke),
        ]
        .into_iter()
        .flatten()
        {
            if toggled(stroke.stroke_id) {
                let bounds = stroke.total_bounds();
                if !bounds.is_empty() {
                    damaged.push((stroke.target, bounds));
                }
            }
        }
        if let Some(pred) = &self.predecessor
            && pred.stroke_id.is_some_and(toggled)
            && !pred.bounds.is_empty()
        {
            damaged.push((pred.target, pred.bounds));
        }
        damaged
    }

    fn hidden_predecessor(&self, target: SourceTarget) -> Option<&PredecessorPages> {
        self.predecessor.as_ref().filter(|p| {
            p.target == target && p.stroke_id.is_some_and(|id| self.display.hides(id))
        })
    }

    pub fn finish_live_preview(&mut self, stroke_id: StrokeId) {
        if let Some(active) = self.active.as_mut()
            && active.stroke_id == stroke_id
        {
            active.live_preview_done = Some(true);
        }
    }

    pub fn display_base_versions(
        &self,
        target: SourceTarget,
    ) -> Option<&crate::raster::contents::Versions> {
        self.hidden_predecessor(target).map(|p| &p.versions)
    }

    pub fn display_base_data(&self, target: SourceTarget) -> Option<&Arc<RasterData>> {
        self.hidden_predecessor(target).map(|p| &p.data)
    }

    pub fn display_base_color_page(
        &self,
        target: SourceTarget,
        coordinate: [u32; 2],
    ) -> Option<Option<&resident::Resident<crate::source_access::RawTile>>> {
        self.hidden_predecessor(target)?
            .color_pages
            .get(&coordinate)
            .map(Option::as_ref)
    }

    pub fn display_base_mask_page(
        &self,
        target: SourceTarget,
        coordinate: [u32; 2],
    ) -> Option<Option<&MaskPage>> {
        self.hidden_predecessor(target)?
            .mask_pages
            .get(&coordinate)
            .map(Option::as_ref)
    }

    pub fn matches_pending_predecessor(
        &self,
        target: SourceTarget,
        scene_rev: &RasterRevision,
        current_rev: &RasterRevision,
    ) -> bool {
        self.predecessor.as_ref().is_some_and(|p| {
            p.target == target
                && !p.adopted
                && p.predecessor_rev == *scene_rev
                && p.publication_rev.as_ref() == Some(current_rev)
        })
    }

    pub fn pending_private_publication(&self, target: SourceTarget, scene_rev: &RasterRevision, current_rev: &RasterRevision) -> Option<u64> {
        if self.hidden_predecessor(target).is_some() || current_rev.failed() { return None; }
        let p = self.predecessor.as_ref()?;
        let pub_rev = p.publication_rev.as_ref()?;
        (p.target == target && !p.adopted
            && p.predecessor_rev.identity() == scene_rev.identity()
            && pub_rev.identity() == current_rev.identity()
            && scene_rev.identity() != current_rev.identity()
            && !pub_rev.failed())
            .then_some(pub_rev.identity())
    }

    pub fn note_private_publication(
        &mut self,
        target: SourceTarget,
        predecessor_rev: RasterRevision,
        publication_rev: RasterRevision,
        versions: crate::raster::contents::Versions,
        data: Arc<RasterData>,
    ) {
        if let Some(entry) = self
            .predecessor
            .as_mut()
            .filter(|p| p.target == target && p.publication_rev.is_none())
        {
            entry.publication_rev = Some(publication_rev);
            return;
        }
        self.predecessor = Some(PredecessorPages {
            target,
            stroke_id: None,
            predecessor_rev,
            publication_rev: Some(publication_rev),
            adopted: false,
            bounds: PixelRect::EMPTY,
            versions,
            data,
            color_pages: IdMap::default(),
            mask_pages: IdMap::default(),
        });
    }

    pub fn mark_publication_adopted(&mut self, target: SourceTarget, revision: &RasterRevision) -> bool {
        if let Some(pred) = self.predecessor.as_mut()
            && pred.target == target
            && pred.publication_rev.as_ref() == Some(revision)
            && !pred.adopted
        {
            pred.adopted = true;
            return true;
        }
        false
    }

    pub fn prune_predecessors(&mut self, settling: bool) {
        let keep = self.predecessor.as_ref().is_some_and(|p| {
            if p.stroke_id.is_some_and(|id| self.display.hides(id)) {
                return true;
            }
            if !p.adopted {
                return p.publication_rev.as_ref().is_some_and(|r| !r.failed())
                    || (p.publication_rev.is_none() && settling);
            }
            false
        });
        if !keep {
            self.predecessor = None;
        }
    }

    pub fn clear_unadopted_publications(&mut self, target: SourceTarget) {
        if self
            .predecessor
            .as_ref()
            .is_some_and(|p| p.target == target && !p.adopted)
        {
            self.predecessor = None;
        }
    }

    pub fn backing_pending(&self) -> bool {
        self.predecessor.as_ref().is_some_and(|p| {
            !p.adopted
                && p.publication_rev
                    .as_ref()
                    .is_some_and(|r| !r.host_backed() && !r.failed())
        })
    }

    pub fn fail_pending_publications(&mut self, reason: &str) {
        if let Some(pub_rev) = self
            .predecessor
            .as_ref()
            .and_then(|p| p.publication_rev.as_ref())
            && pub_rev.try_data().is_none()
        {
            let _ = pub_rev.publish(Err(reason.to_owned()));
        }
        self.predecessor = None;
    }

    pub(crate) fn merging_page_bytes(&self, textures: &mut crate::RetainedTextures) -> u64 {
        let Some(m) = self.merging.as_ref() else { return 0; };
        m.destinations.iter().map(|d| &d.surface).chain(m.spare_destinations.iter().map(|spare| &spare.surface))
            .filter(|s| s.account_texture(textures)).map(DestinationSurface::storage_bytes).sum()
    }

    pub fn note_resolve_submission(&mut self, target: SourceTarget, submission: submission::Submission) {
        if let Some(active) = self.active.as_mut()
            && active.target == target
        {
            active.last_submission = Some(submission.clone());
            if !active.preview_slots.is_empty()
                || !active.display_preview_slots.is_empty()
                || field_slot_count(&active.preview_fields) > 0
                || active.second_pigment.as_ref().is_some_and(|p| !p.preview.is_empty())
            {
                active.last_preview_submission = Some(submission.clone());
            }
        }
        if let Some(merging) = self.merging.as_mut()
            && merging.stroke.target == target
        {
            merging.stroke.last_submission = Some(submission);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn packet_requirements(
        &self,
        device: &PipelineDevice,
        packet: &layer_render::FramePacket<'_>,
        space: layer_core::color::RgbSpace,
        depth: layer_core::color::SampleDepth,
        live_edit: bool,
        pooled_plan: Option<&contact::PooledContactPlan>,
        variants_of: impl Fn(&DabStyle, bool) -> u32,
    ) -> StampPacketRequirements {
        let mut reqs = StampPacketRequirements::default();
        let mark_mode = |reqs: &mut StampPacketRequirements, mode: StorageMode, is_mask: bool, edged: bool, paper: bool| {
            if paper {
                reqs.paper_modes[mode.index()] = true;
            } else {
                reqs.modes[mode.index()] = true;
            }
            if is_mask {
                reqs.resolve_mask_modes[mode.index()][usize::from(edged)] = true;
            }
        };
        let mark_wet_mode = |reqs: &mut StampPacketRequirements, mode: StorageMode, style: &DabStyle| {
            let (variant, spread) = wet_requirements(mode, style);
            if style.grain_eligibility().paper_tooth {
                reqs.wet_paper[wet_grained_deposit(variant)] = true;
            } else {
                reqs.wet[variant] = true;
            }
            reqs.wet_spread |= spread;
        };
        let mark_stroke_modes = |reqs: &mut StampPacketRequirements, stroke: &StrokeResources, is_active: bool, precomputed: Option<[bool; StorageMode::COUNT]>| {
            if stroke.storage.is_contact() {
                reqs.half |= draws_half_pages(depth, false);
                if !stroke.committed_slots.is_empty() {
                    let has_scalar_blocks = !stroke.page_blocks[StorageMode::ContactF32.index()].is_empty();
                    let has_mixed_blocks = !stroke.page_blocks[StorageMode::ContactMixed.index()].is_empty();
                    let has_scalar = has_scalar_blocks
                        || (!has_mixed_blocks && stroke.storage == StorageMode::ContactF32);
                    let has_mixed = has_mixed_blocks
                        || (!has_scalar_blocks && stroke.storage == StorageMode::ContactMixed);
                    if has_scalar {
                        reqs.contact_resolve = true;
                    }
                    if has_mixed {
                        reqs.contact_mixed_resolve = true;
                    }
                    if is_active {
                        let variant = contact_accum_variant(&stroke.style);
                        if has_scalar {
                            reqs.contact_accum[variant] = true;
                        }
                        if has_mixed {
                            reqs.contact_mixed_accum[variant] = true;
                        }
                    }
                }
                if is_active
                    && let Some(tail) = &stroke.contact_tail
                {
                    let mut tail_scalar = false;
                    let mut tail_mixed = false;
                    let mut tail_seeds = false;
                    for &page in &tail.pages {
                        if stroke.tail_page_is_mixed(tail, page) {
                            tail_mixed = true;
                            tail_seeds |= stroke.page_primary_mode(page).is_some();
                        } else {
                            tail_scalar = true;
                        }
                        if tail_scalar && tail_mixed && tail_seeds {
                            break;
                        }
                    }
                    if tail_scalar {
                        reqs.contact_resolve = true;
                        for tb in &tail.batches {
                            reqs.contact_accum[contact_accum_variant(&tb.style)] = true;
                        }
                    }
                    if tail_mixed {
                        reqs.contact_mixed_resolve = true;
                        for tb in &tail.batches {
                            reqs.contact_mixed_accum[contact_accum_variant(&tb.style)] = true;
                        }
                    }
                    if tail_seeds {
                        reqs.contact_promote = true;
                    }
                }
                return;
            }
            let edged = wet_edge(&stroke.style, stroke.is_mask);
            reqs.edge_depth |= edged;
            reqs.half |= draws_half_pages(depth, stroke.is_mask);
            let second = second_field(&stroke.style, stroke.is_mask);
            let paper = stroke.style.grain_eligibility().paper_tooth;
            if !stroke.is_mask && stroke.style.stamp_wet_mix() {
                if let Some(second) = second && !stroke.storage.is_reduced() {
                    reqs.mark_second(stroke.storage, &stroke.style, second);
                }
                mark_wet_mode(reqs, stroke.storage, &stroke.style);
                let wet_i = usize::from(stroke.storage == StorageMode::ColorF32);
                reqs.wet_resolve[wet_i][usize::from(wet_resolve_edged(&stroke.style))] = true;
                return;
            }
            reqs.accum_variants |= variants_of(&stroke.style, stroke.is_mask);
            if !stroke.mixed_primaries {
                if let Some(second) = second && !stroke.storage.is_reduced() {
                    reqs.mark_second(stroke.storage, &stroke.style, second);
                }
                mark_mode(reqs, stroke.storage, stroke.is_mask, edged, paper);
                if stroke.storage.is_reduced() { reqs.promote_reduced = true; }
                return;
            }
            let mut resident = precomputed.unwrap_or_else(|| stroke.resident_primary_modes());
            if stroke.has_scalar_only_page() { resident[StorageMode::Scalar.index()] = true; }
            for mode in StorageMode::ALL {
                if !resident[mode.index()] { continue; }
                if let Some(second) = second && !mode.is_reduced() {
                    reqs.mark_second(mode, &stroke.style, second);
                }
                mark_mode(reqs, mode, stroke.is_mask, edged, paper && !mode.is_reduced());
                if mode.is_reduced() { reqs.promote_reduced = true; }
            }
        };
        if let Some(m) = &self.merging
            && !packet.reset_layers
            && !packet.restore_rasters.iter().any(|(t, _)| *t == m.stroke.target)
        {
            mark_stroke_modes(&mut reqs, &m.stroke, false, None);
        }

        let has_wet = packet.dab_batches.iter().any(|b| {
            b.kind == DabBatchKind::Persistent && crate::is_stamp_batch(b)
                && !crate::layer_masks::MaskRenderer::is_mask(packet.scene, b.target) && b.style.stamp_wet_mix()
        });
        let (held, touched) = if has_wet {
            let held: usize = self.pools.iter().flatten().map(|p| p.reserved_slots().div_ceil(16) as usize).sum();
            let mut touched = 0usize;
            for b in packet.dab_batches.iter().filter(|b| b.kind == DabBatchKind::Persistent && crate::is_stamp_batch(b)) {
                let is_mask = crate::layer_masks::MaskRenderer::is_mask(packet.scene, b.target);
                let dabs = if live_edit { packet.dabs } else { packet.dabs.get(b.first_dab as usize..b.first_dab.saturating_add(b.dab_count) as usize).unwrap_or_default() };
                let (extent, pad) = (packet.scene.target_extent(b.target), layer_render::stamp_conservative_reduced_pad(&b.style, is_mask));
                let sec = second_field(&b.style, is_mask).map(|s| second_accum_style(&b.style, s));
                let mut pb = PageBits::new(extent);
                for &dab in dabs {
                    if !dab.is_second_tip() { pb.mark_dab(dab, &b.style, extent, pad); }
                    else if let Some(ss) = sec.as_ref() { pb.mark_dab(second_hit_dab(&dab), ss, extent, 0); }
                }
                touched += pb.count() as usize;
            }
            (held, touched)
        } else { (0, 0) };

        let active_contact = self.active.as_ref().filter(|a| {
            !packet.reset_layers && !packet.restore_rasters.iter().any(|(t, _)| *t == a.target)
        });
        let active_resident = active_contact.and_then(|a| {
            let modes = (!a.storage.is_contact() && a.mixed_primaries).then(|| a.resident_primary_modes());
            mark_stroke_modes(&mut reqs, a, true, modes);
            modes
        });
        if let Some(plan) = pooled_plan {
            let mut active_consumed = false;
            for op in &plan.persistent_ops {
                if active_contact
                    .is_some_and(|a| (a.target, a.stroke_id) != (op.target, op.stroke_id))
                {
                    active_consumed = true;
                }
                let active_for_op = (!active_consumed).then_some(active_contact).flatten().filter(|a| {
                    a.storage.is_contact() && a.target == op.target && a.stroke_id == op.stroke_id
                });
                let batch = &packet.dab_batches[op.batch_index];
                let variant = contact_accum_variant(&batch.style);
                let run = &plan.persistent_runs[op.run_index];
                reqs.half |= draws_half_pages(depth, false);
                for &page in op.pages.keys() {
                    if run.pages[&page].mixed {
                        reqs.contact_mixed_accum[variant] = true;
                        reqs.contact_mixed_resolve = true;
                        if active_for_op.is_some_and(|a| {
                            a.page_blocks[StorageMode::ContactF32.index()].contains_key(&page)
                        }) {
                            reqs.contact_promote = true;
                        }
                    } else {
                        reqs.contact_accum[variant] = true;
                        reqs.contact_resolve = true;
                    }
                }
                if active_for_op.is_some() && op.ends_stroke {
                    active_consumed = true;
                }
            }
            if let Some(last) = plan.preview_batches.last() {
                reqs.half |= draws_half_pages(depth, false);
                struct PreviewPageState {
                    pigment: Option<[f32; 3]>,
                    mixed: bool,
                    paint: bool,
                    variant_bits: u8,
                }
                let mut page_states: BTreeMap<[u32; 2], PreviewPageState> = BTreeMap::new();
                for pb in &plan.preview_batches {
                    if pb.target != last.target || pb.stroke_id != last.stroke_id {
                        continue;
                    }
                    let variant_bit = 1u8 << contact_accum_variant(&packet.dab_batches[pb.batch_index].style);
                    for tile in &pb.tiles {
                        let entry = page_states.entry(tile.coordinate).or_insert(PreviewPageState {
                            pigment: tile.pigment,
                            mixed: false,
                            paint: pb.paint,
                            variant_bits: 0,
                        });
                        if entry.pigment.is_none() {
                            entry.pigment = tile.pigment;
                        }
                        entry.mixed |= tile.mixed;
                        entry.paint |= pb.paint;
                        entry.variant_bits |= variant_bit;
                    }
                }
                let run = plan
                    .persistent_runs
                    .iter()
                    .rev()
                    .find(|r| r.target == last.target && r.stroke_id == last.stroke_id && !r.ends);
                let active_for_preview = (!active_consumed)
                    .then_some(active_contact)
                    .flatten()
                    .filter(|a| {
                        a.storage.is_contact()
                            && a.target == last.target
                            && a.stroke_id == last.stroke_id
                    });
                for (page, state) in page_states {
                    let (has_committed, committed_mixed, committed_pigment) =
                        if let Some(pp) = run.and_then(|r| r.pages.get(&page)) {
                            (true, pp.mixed, pp.pigment)
                        } else if let Some(a) = active_for_preview {
                            if a.page_blocks[StorageMode::ContactMixed.index()].contains_key(&page) {
                                (true, true, None)
                            } else if a.page_blocks[StorageMode::ContactF32.index()].contains_key(&page)
                            {
                                (
                                    true,
                                    false,
                                    Some(a.page_pigments.get(&page).copied().unwrap_or(a.constant_rgb)),
                                )
                            } else {
                                (false, false, None)
                            }
                        } else {
                            (false, false, None)
                        };
                    let page_mixed = state.paint
                        && (state.mixed
                            || committed_mixed
                            || committed_pigment
                                .zip(state.pigment)
                                .is_some_and(|(a, b)| a != b));
                    if page_mixed {
                        reqs.contact_mixed_resolve = true;
                        for (v, flag) in reqs.contact_mixed_accum.iter_mut().enumerate() {
                            if (state.variant_bits & (1u8 << v)) != 0 {
                                *flag = true;
                            }
                        }
                        if has_committed {
                            reqs.contact_promote = true;
                        }
                    } else {
                        reqs.contact_resolve = true;
                        for (v, flag) in reqs.contact_accum.iter_mut().enumerate() {
                            if (state.variant_bits & (1u8 << v)) != 0 {
                                *flag = true;
                            }
                        }
                    }
                }
            }
        } else {
            for b in packet.dab_batches.iter().filter(|b| crate::is_pooled_contact_batch(b)) {
                let variant = contact_accum_variant(&b.style);
                reqs.half |= draws_half_pages(depth, false);
                reqs.contact_resolve = true;
                reqs.contact_accum[variant] = true;
                if b.style.mode == DabMode::Paint && b.dab_count > 0 {
                    reqs.contact_mixed_accum[variant] = true;
                    reqs.contact_mixed_resolve = true;
                    reqs.contact_promote = true;
                }
            }
        }
        self.walk_packet_batches(packet, packet.reset_layers, space, depth, live_edit, active_resident, |c| {
            reqs.edge_depth |= c.edged;
            reqs.half |= draws_half_pages(depth, c.is_mask);
            if !c.wet_mix { reqs.accum_variants |= variants_of(&c.batch.style, c.is_mask); }
            if let Some(second) = c.second {
                reqs.mark_second(c.storage, &c.batch.style, second);
                if let Some(prev) = c.prev_storage && prev != c.storage { reqs.mark_second(prev, &c.batch.style, second); }
                if c.mixed {
                    for mode in StorageMode::ALL {
                        if c.resident_modes[mode.index()] && !mode.is_reduced() && mode != c.storage && Some(mode) != c.prev_storage {
                            reqs.mark_second(mode, &c.batch.style, second);
                        }
                    }
                    if c.storage != StorageMode::Scalar && c.prev_storage != Some(StorageMode::Scalar) {
                        reqs.mark_second(StorageMode::Scalar, &c.batch.style, second);
                    }
                }
            }
            if !c.has_primary { return; }
            let paper = c.batch.style.grain_eligibility().paper_tooth;
            if c.wet_mix {
                mark_wet_mode(&mut reqs, c.storage, &c.batch.style);
                let wet_i = usize::from(c.storage == StorageMode::ColorF32);
                reqs.wet_resolve[wet_i][usize::from(wet_resolve_edged(&c.batch.style))] = true;
            } else {
                if let Some(rmode) = c.reduced {
                    mark_mode(&mut reqs, rmode, c.is_mask, c.edged, false);
                    reqs.promote_reduced = true;
                }
                reqs.copy_slots = true;
                mark_mode(&mut reqs, c.storage, c.is_mask, c.edged, paper);
            }
            if c.promote {
                if c.prev_storage.unwrap().is_reduced() { reqs.promote_reduced = true; } else { reqs.promote = true; }
            }
            if c.mixed && dry_color_growth(&c.batch.style, c.is_mask) {
                for mode in StorageMode::ALL {
                    if c.resident_modes[mode.index()] && mode.rank() < c.storage.rank() {
                        if mode.is_reduced() { reqs.promote_reduced = true; } else { reqs.promote = true; }
                    }
                }
            }
            if c.wet_mix {
                let block_pages = (self
                    .pool(c.storage)
                    .map_or_else(|| SlotPool::max_slots_for(device, c.storage), BlockPool::block_max_slots)
                    / 16) as usize;
                if self.pool(c.storage).is_some_and(|p| p.block_count() > 1) || held + touched > block_pages {
                    reqs.wet_gather[wet_base_variant(c.storage == StorageMode::ColorF32, &c.batch.style)] = true;
                }
            }
        });
        reqs
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_packet_batches<'a>(
        &self, packet: &layer_render::FramePacket<'a>, reset: bool,
        space: layer_core::color::RgbSpace, depth: layer_core::color::SampleDepth,
        live_edit: bool, active_resident: Option<[bool; StorageMode::COUNT]>, mut visit: impl FnMut(&BatchClass<'a>),
    ) {
        let mut sim = self.active.as_ref().filter(|a| {
            !reset && !a.storage.is_contact() && !packet.restore_rasters.iter().any(|(t, _)| *t == a.target)
        }).map(|a| {
            let has_primary = !a.committed_slots.is_empty()
                || (a.live_preview_done.is_some() && (!a.preview_slots.is_empty() || !a.display_preview_slots.is_empty()));
            let resident_modes = if !has_primary {
                [false; StorageMode::COUNT]
            } else if a.mixed_primaries {
                active_resident.unwrap_or_else(|| a.resident_primary_modes())
            } else {
                let mut m = [false; StorageMode::COUNT];
                m[a.storage.index()] = true;
                m
            };
            (a.target, a.stroke_id, a.storage, a.constant_rgb, has_primary, a.mixed_primaries, resident_modes)
        });
        for is_mask in [true, false] {
            for batch in packet.dab_batches {
                if batch.kind != DabBatchKind::Persistent || !crate::is_stamp_batch(batch)
                    || crate::layer_masks::MaskRenderer::is_mask(packet.scene, batch.target) != is_mask
                { continue; }
                let extent = packet.scene.target_extent(batch.target);
                let existing0 = sim.as_ref().filter(|s| s.0 == batch.target && s.1 == batch.stroke_id && s.4).map(|s| (s.2, s.3));
                let (slices, live_rgb, live_prefix) = resolve_batch_slices(batch, packet.dabs, extent, is_mask, space, depth, existing0, live_edit);
                let (wet_mix, edged, second) = (!is_mask && batch.style.stamp_wet_mix(), wet_edge(&batch.style, is_mask), second_field(&batch.style, is_mask));
                let reduced_style = (!wet_mix).then(|| qualify::static_reduced_mode_for_style(&batch.style, is_mask)).flatten();
                for (slice_idx, slice) in slices.as_slice().iter().enumerate() {
                    let range = packet.dabs.get(slice.range.0..slice.range.1).unwrap_or_default();
                    let continues = sim.as_ref().is_some_and(|st| st.0 == batch.target && st.1 == batch.stroke_id);
                    let empty_stroke = continues && !sim.as_ref().unwrap().4;
                    let prev_storage = sim.as_ref().filter(|_| continues).map(|st| st.2);
                    let resident_modes = sim.as_ref().filter(|_| continues).map_or([false; StorageMode::COUNT], |st| st.6);
                    let has_primary = !range.is_empty() && slice.first_rgb.is_some();
                    let target_storage = prev_storage.map_or(slice.storage, |prev| max_storage(prev, slice.storage));
                    let promote = continues && !empty_stroke && has_primary && target_storage.rank() > prev_storage.unwrap().rank();
                    let partial_rise = promote && dry_color_growth(&batch.style, is_mask) && target_storage.rank() > StorageMode::Scalar.rank();
                    let mixed = sim.as_ref().filter(|_| continues).is_some_and(|st| st.5) || partial_rise;
                    let storage = if has_primary { target_storage } else { prev_storage.unwrap_or(slice.storage) };
                    let reduced = if !live_edit || (live_prefix.is_some() && slice.storage == StorageMode::Scalar) { reduced_style } else { None };
                    let stroke_end = batch.stroke_end && slice_idx + 1 == slices.1;
                    let constant_rgb = if continues && !empty_stroke { sim.as_ref().unwrap().3 }
                        else { live_rgb.or(slice.first_rgb).or_else(|| stroke_fallback_rgb(&batch.style, space)).unwrap_or([0.0; 3]) };
                    visit(&BatchClass { batch, is_mask, dabs: range, extent, continues, empty_stroke, prev_storage, storage, constant_rgb, mixed, resident_modes, has_primary, promote, wet_mix, edged, second, reduced, stroke_end });
                    if let Some(rgb) = has_primary.then_some(live_rgb.or(slice.first_rgb)).flatten() {
                        if !continues {
                            let mut modes = [false; StorageMode::COUNT];
                            modes[storage.index()] = true;
                            sim = Some((batch.target, batch.stroke_id, storage, rgb, true, false, modes));
                        } else if let Some(st) = sim.as_mut() {
                            if !st.4 { (st.2, st.3, st.5, st.6) = (storage, rgb, false, [false; StorageMode::COUNT]); st.6[storage.index()] = true; }
                            else if promote { st.2 = storage; if partial_rise { st.5 = true; } else { st.5 = false; st.6 = [false; StorageMode::COUNT]; } st.6[storage.index()] = true; }
                            st.4 = true;
                        }
                    } else if !continues && second.is_some() && range.iter().any(|d| d.is_second_tip()) {
                        sim = Some((batch.target, batch.stroke_id, slice.storage, constant_rgb, false, false, [false; StorageMode::COUNT]));
                    }
                    if stroke_end { sim = None; }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn required_storage(
        &self,
        target: SourceTarget,
        stroke_id: StrokeId,
        style: &DabStyle,
        dabs: &[Dab],
        is_mask: bool,
        space: layer_core::color::RgbSpace,
        depth: layer_core::color::SampleDepth,
    ) -> (StorageMode, bool) {
        if let Some(active) = &self.active
            && active.target == target
            && active.stroke_id == stroke_id
        {
            let empty_stroke = active.committed_slots.is_empty()
                && active.preview_slots.is_empty()
                && active.display_preview_slots.is_empty();
            let current = active.storage;
            let existing = (!empty_stroke).then_some((current, active.constant_rgb));
            let target_mode = classify_storage_for(style, dabs, is_mask, space, depth, existing);
            let promote = !empty_stroke && target_mode.rank() > current.rank();
            return (target_mode, promote);
        }
        (classify_storage(style, dabs, is_mask, space, depth), false)
    }

    fn stroke_for_target(&self, target: SourceTarget) -> Option<(&StrokeResources, bool)> {
        [
            self.active.as_ref().map(|a| (a, true)),
            self.merging.as_ref().map(|m| (&m.stroke, false)),
        ]
        .into_iter()
        .flatten()
        .find(|(s, _)| s.target == target && s.live_preview_done != Some(false) && !self.display.hides(s.stroke_id))
    }

    pub fn has_overlay(&self, target: SourceTarget) -> bool {
        self.stroke_for_target(target)
            .is_some_and(|(s, is_live)| s.has_any_pages(is_live))
    }

    pub fn has_any_overlay(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|s| s.live_preview_done != Some(false) && !self.display.hides(s.stroke_id) && s.has_any_pages(true))
            || self
                .merging
                .as_ref()
                .is_some_and(|m| !self.display.hides(m.stroke.stroke_id) && m.stroke.has_any_pages(false))
    }

    pub fn overlay_targets(&self) -> impl Iterator<Item = SourceTarget> + '_ {
        self.active
            .iter()
            .filter(|s| !self.display.hides(s.stroke_id) && s.has_any_pages(true))
            .map(|s| s.target)
            .chain(
                self.merging
                    .iter()
                    .filter(|m| !self.display.hides(m.stroke.stroke_id) && m.stroke.has_any_pages(false))
                    .map(|m| m.stroke.target),
            )
    }

    pub fn has_preview(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|s| !s.preview_pages.is_empty() || s.contact_tail.is_some())
    }

    pub(crate) fn require_contact_tip_pipelines<'a>(
        &self,
        pipelines: &'a StampPipelines,
        tip: contact::ContactTipRequest,
        mut require: impl FnMut(&'a crate::Deferred<wgpu::ComputePipeline>),
    ) {
        let Some(active) = self.active.as_ref().filter(|a| a.target == tip.target) else {
            return;
        };
        let Some(tail) = active.contact_tail.as_ref() else {
            return;
        };
        if tip.mixed {
            if active.page_primary_mode(tip.page).is_some() {
                require(&pipelines.contact_promote);
            }
            for batch in &tail.batches {
                if batch.pages.contains_key(&tip.page) {
                    require(pipelines.contact_accum_mixed_pipeline(
                        batch.style.copies() > 1,
                        batch.style.hard_contact(),
                    ));
                }
            }
        } else {
            for batch in &tail.batches {
                if batch.pages.contains_key(&tip.page) {
                    require(pipelines.contact_accum_pipeline(
                        batch.style.copies() > 1,
                        batch.style.hard_contact(),
                    ));
                }
            }
        }
    }

    pub(crate) fn has_contact_tail(&self) -> bool {
        self.active.as_ref().is_some_and(|s| s.contact_tail.is_some())
    }

    fn has_retained_contact_tail(&self) -> bool {
        self.has_contact_tail()
            || self.frame_checkpoint.as_ref().is_some_and(|cp| {
                let state_tail = match &cp.state {
                    FrameCheckpointState::Empty => false,
                    FrameCheckpointState::Mutated(snap) => snap.contact_tail.is_some(),
                    FrameCheckpointState::Replaced(old, snap, _) => {
                        old.contact_tail.is_some()
                            || snap.as_ref().is_some_and(|s| s.contact_tail.is_some())
                    }
                };
                state_tail || cp.retired_on_submit.iter().any(|s| s.contact_tail.is_some())
            })
    }

    pub(crate) fn contact_tip_scratch_cap(&self) -> Option<u64> {
        self.has_contact_tail()
            .then(|| self.contact_tip_scratch.capacity_bytes())
            .filter(|&bytes| bytes > 0)
    }

    pub(crate) fn holds_contact_tail(
        &self,
        target: SourceTarget,
        stroke_id: StrokeId,
        candidate: &contact::PooledContactTail,
    ) -> bool {
        self.active.as_ref().is_some_and(|a| {
            a.target == target
                && a.stroke_id == stroke_id
                && a.style.pooled_contact
                && a.contact_tail.as_ref().is_some_and(|held| held.same_content(candidate))
        })
    }

    pub fn note_preview_clear_damage(&mut self) -> Option<(SourceTarget, PixelRect)> {
        let (target, bounds, page_damage, page_slots) = {
            let s = self.active.as_ref()?;
            if s.preview_bounds.is_empty() && s.preview_page_damage.is_empty() {
                return None;
            }
            (
                s.target,
                s.preview_bounds,
                s.preview_page_damage.clone(),
                s.preview_page_slots.clone(),
            )
        };
        if !page_damage.is_empty() {
            self.note_frame_page_damage(target, &page_damage);
            if !page_slots.is_empty() {
                self.note_frame_page_slots(target, &page_slots);
            }
        } else if !bounds.is_empty() {
            let mut pages = IdMap::default();
            let mut slots = IdMap::default();
            record_rect_pages(&mut pages, bounds);
            record_rect_page_slots(&mut slots, bounds);
            self.note_frame_page_damage(target, &pages);
            self.note_frame_page_slots(target, &slots);
        }
        Some((target, bounds))
    }

    pub fn overlay_signature(&self, target: SourceTarget) -> Option<StampOverlaySignature> {
        self.stroke_for_target(target)
            .and_then(|(s, is_live)| s.signature(is_live))
    }

    pub fn active_stroke(&self, target: SourceTarget) -> Option<StrokeId> {
        self.active
            .as_ref()
            .map(|s| (s.target, s.stroke_id))
            .or_else(|| self.opening.map(|(t, id, _)| (t, id)))
            .filter(|(stroke_target, _)| *stroke_target == target)
            .map(|(_, id)| id)
    }

    #[cfg(test)]
    pub(crate) fn committed_pages(&self, target: SourceTarget, stroke: StrokeId) -> Option<&BTreeSet<[u32; 2]>> {
        self.active.as_ref().filter(|s| s.target == target && s.stroke_id == stroke).map(|s| &s.committed_pages)
    }

    pub fn overlay_touches(&self, target: SourceTarget, page: [u32; 2]) -> bool {
        self.stroke_for_target(target)
            .is_some_and(|(s, is_live)| s.touches_page(page, is_live))
    }

    fn retire_stroke(&mut self, stroke: StrokeResources, submission: Option<submission::Submission>) {
        self.retire_stroke_inner(stroke, submission, true);
    }

    fn retire_stroke_inner(
        &mut self,
        mut stroke: StrokeResources,
        submission: Option<submission::Submission>,
        include_preview: bool,
    ) {
        let sub = submission.or(stroke.last_submission.take());
        let prev_sub = stroke.last_preview_submission.take().or_else(|| sub.clone());
        let mut slots_by_mode: [Vec<SlotRef>; StorageMode::COUNT] = std::array::from_fn(|_| Vec::new());
        if stroke.mixed_primaries {
            let mut page_modes: IdMap<[u32; 2], StorageMode> = IdMap::default();
            for (&coord, &slot) in &stroke.committed_slots {
                let page = slot_page(coord);
                let mode = *page_modes
                    .entry(page)
                    .or_insert_with(|| stroke.page_primary_mode(page).unwrap_or(stroke.storage));
                slots_by_mode[mode.index()].push(slot);
            }
            stroke.committed_slots.clear();
        } else {
            slots_by_mode[stroke.storage.index()].extend(stroke.committed_slots.drain().map(|(_, s)| s));
        }
        if let Some(mut saved) = stroke.saved_reduced.take() {
            slots_by_mode[saved.mode.index()].extend(saved.seams.drain().map(|(_, s)| s));
        }
        slots_by_mode[StorageMode::Scalar.index()].extend(drain_field_slots(&mut stroke.fields));
        let (mut sp_reserves, mut prev_pigment) = (Vec::new(), Vec::new());
        if let Some(mut sp) = stroke.second_pigment.take() {
            slots_by_mode[StorageMode::ColorF32.index()].extend(sp.committed.drain().map(|(_, s)| s));
            sp_reserves.extend(sp.page_blocks.drain().map(|(_, br)| br));
            prev_pigment.extend(sp.preview.drain().map(|(_, s)| s));
        }
        let mut released = false;
        for mode in StorageMode::ALL {
            let i = mode.index();
            let mut reserves: Vec<(u32, u32)> = stroke.page_blocks[i].drain().map(|(_, br)| br).collect();
            if mode == StorageMode::ColorF32 { reserves.append(&mut sp_reserves); }
            if (!slots_by_mode[i].is_empty() || !reserves.is_empty())
                && let Some(pool) = self.pools[i].as_mut()
            {
                released |= pool.retire(sub.clone(), &slots_by_mode[i], &reserves);
            }
        }
        if released {
            self.resolve_staging.bindings.clear();
        }
        if include_preview {
            let prev_fields = drain_field_slots(&mut stroke.preview_fields);
            if !prev_fields.is_empty()
                && let Some(pool) = self.preview_pools[StorageMode::Scalar.index()].as_mut()
            {
                pool.retire(prev_sub.clone(), prev_fields);
            }
            if !prev_pigment.is_empty() && let Some(pool) = self.preview_pools[StorageMode::ColorF32.index()].as_mut() {
                pool.retire(prev_sub.clone(), prev_pigment);
            }
            if let Some(pool) = self.preview_pools[stroke.storage.index()].as_mut() {
                pool.retire(prev_sub.clone(), stroke.preview_slots.drain().map(|(_, s)| s).collect());
                pool.retire(prev_sub, stroke.display_preview_slots.drain().map(|(_, s)| s).collect());
            }
        }
        self.reclaim_idle_preview_pools();
    }

    pub fn clear_preview_for_frame(&mut self, submission: submission::Submission) {
        let Some(active) = self.active.as_ref() else {
            return;
        };
        if active.committed_empty() {
            self.record_frame_checkpoint(submission.clone(), true);
            self.release_replaced_previews(submission);
            return;
        }
        if active.has_preview_state() {
            self.record_frame_checkpoint(submission.clone(), false);
            self.clear_preview_for(Some(submission));
        }
    }

    pub fn clear_preview(&mut self) {
        self.clear_approved_preview();
        let pending_frame = self
            .frame_checkpoint
            .as_ref()
            .filter(|cp| !cp.submission.submitted() && !cp.submission.discarded())
            .map(|cp| cp.submission.clone());
        self.clear_preview_for(pending_frame);
    }

    fn clear_preview_for(&mut self, frame_sub: Option<submission::Submission>) {
        self.clear_active_preview(frame_sub, true);
    }

    fn clear_active_preview(&mut self, frame_sub: Option<submission::Submission>, drop_if_empty: bool) {
        let Some(active) = self.active.as_ref() else {
            return;
        };
        let committed_empty = drop_if_empty && active.committed_empty();
        if committed_empty
            && let Some(frame) = frame_sub
        {
            self.record_frame_checkpoint(frame.clone(), true);
            self.release_replaced_previews(frame);
            return;
        }
        if !committed_empty && !active.has_preview_state() {
            return;
        }
        let active = self.active.as_mut().unwrap();
        let slots: Vec<u32> = active.preview_slots.drain().map(|(_, s)| s).collect();
        let disp_slots: Vec<u32> = active.display_preview_slots.drain().map(|(_, s)| s).collect();
        let field_slots = drain_field_slots(&mut active.preview_fields);
        let pigment_slots: Vec<u32> = active.second_pigment.as_mut().map(|p| p.preview.drain().map(|(_, s)| s).collect()).unwrap_or_default();
        if active.second_pigment.as_ref().is_some_and(SecondPigment::is_empty) { active.second_pigment = None; }
        active.display_preview_shift = 0;
        let sub = active.last_preview_submission.take();
        let retire = |pool: &mut SlotPool, list: Vec<u32>| {
            if let Some(frame) = frame_sub.clone() {
                let prev = sub.clone().or_else(|| Some(frame.clone()));
                pool.retire_reusable(frame, prev, list);
            } else {
                retire_preview_slots(pool, sub.clone(), list);
            }
        };
        if !field_slots.is_empty()
            && let Some(pool) = self.preview_pools[StorageMode::Scalar.index()].as_mut()
        {
            retire(pool, field_slots);
        }
        if !pigment_slots.is_empty() && let Some(pool) = self.preview_pools[StorageMode::ColorF32.index()].as_mut() { retire(pool, pigment_slots); }
        if let Some(pool) = self.preview_pools[active.storage.index()].as_mut() {
            if !slots.is_empty() {
                retire(pool, slots);
            }
            if !disp_slots.is_empty() {
                retire(pool, disp_slots);
            }
        }
        active.preview_pages.clear();
        active.tip_tree = layer_core::raster::ContentTree::default();
        active.preview_page_damage.clear();
        active.preview_page_slots.clear();
        active.preview_bounds = PixelRect::EMPTY;
        active.contact_tail = None;
        active.generation = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        if committed_empty {
            self.active = None;
        }
        self.reclaim_idle_preview_pools();
    }

    pub fn cancel_active(&mut self) {
        if let Some(active) = self.active.take() {
            self.retire_stroke(active, None);
        }
    }

    pub fn fail_merge(&mut self, reason: &str) {
        if let Some((pub_rev, _)) = self.merging.as_ref().and_then(|m| m.publication.as_ref())
            && pub_rev.try_data().is_none()
        {
            let _ = pub_rev.publish(Err(reason.to_owned()));
        }
        self.cancel_merge();
        self.display_dirty = true;
    }

    pub fn cancel_merge(&mut self) {
        self.merge_checkpoint = None;
        if let Some(merging) = self.merging.take() {
            self.retire_stroke(merging.stroke, None);
        }
    }

    pub fn cancel_active_target(&mut self, target: SourceTarget, stroke_id: StrokeId) {
        if self.opening == Some((target, stroke_id, true)) {
            self.opening = None;
        }
        if self
            .active
            .as_ref()
            .is_some_and(|s| s.target == target && s.stroke_id == stroke_id)
        {
            let active = self.active.take().unwrap();
            self.retire_stroke(active, None);
            self.display_dirty = true;
        }
    }

    pub fn cancel_target(&mut self, target: SourceTarget) {
        if self.opening.is_some_and(|(t, _, pooled)| pooled && t == target) {
            self.opening = None;
        }
        if self.active.as_ref().is_some_and(|s| s.target == target) {
            let active = self.active.take().unwrap();
            self.retire_stroke(active, None);
        }
        if self.merging.as_ref().is_some_and(|m| m.stroke.target == target) {
            let merging = self.merging.take().unwrap();
            self.retire_stroke(merging.stroke, None);
        }
        if self.predecessor.as_ref().is_some_and(|p| p.target == target) {
            self.predecessor = None;
        }
        self.frame_page_damage.remove(&target);
        self.frame_page_slots.remove(&target);
    }

    pub fn cancel_all(&mut self) {
        if self.opening.is_some_and(|(_, _, pooled)| pooled) {
            self.opening = None;
        }
        if let Some(cp) = self.frame_checkpoint.take() {
            if let FrameCheckpointState::Replaced(old, _, previews_retired) = cp.state {
                self.retire_stroke_inner(*old, None, !previews_retired);
            }
            for mid in cp.retired_on_submit {
                self.retire_stroke(mid, None);
            }
        }
        if let Some(mut mcp) = self.merge_checkpoint.take()
            && let Some(committed) = mcp.committed.take()
        {
            self.retire_stroke(committed.merging.stroke, None);
        }
        self.cancel_active();
        self.cancel_merge();
        self.predecessor = None;
        self.display = StampDisplay::default();
        self.display_dirty = false;
        self.keep_frame_damage = false;
        self.frame_page_damage.clear();
        self.frame_page_slots.clear();
        if !self.contact_tip_scratch.is_reserved() && self.contact_tip_scratch.clear() {
            self.resolve_staging.bindings.clear();
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prepare_resolve_job(
        &self,
        empty_view: &wgpu::TextureView,
        transfer: &NativeTransfer,
        native_enabled: bool,
        doc_color: DocumentColor,
        target: SourceTarget,
        page: [u32; 2],
        base: Option<&wgpu::TextureView>,
        output: &wgpu::TextureView,
        convert_mode: u32,
        mask_out: bool,
        region: ResolveRegion,
    ) -> Option<StampResolveJob> {
        let (stroke, is_live) = self
            .stroke_for_target(target)
            .filter(|(s, live)| s.touches_page(page, *live))?;
        self.prepare_resolve_job_for_stroke(
            stroke,
            is_live,
            empty_view,
            transfer,
            native_enabled,
            doc_color,
            page,
            base,
            output,
            convert_mode,
            mask_out,
            region,
            None,
        )
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare_contact_resolve_job(
        &self,
        empty_view: &wgpu::TextureView,
        transfer: &NativeTransfer,
        native_enabled: bool,
        doc_color: DocumentColor,
        target: SourceTarget,
        page: [u32; 2],
        base: Option<&wgpu::TextureView>,
        output: &wgpu::TextureView,
        convert_mode: u32,
        region: ResolveRegion,
        contact_tip: Option<(&wgpu::Buffer, ContactTipSlice)>,
    ) -> Option<StampResolveJob> {
        let (stroke, is_live) = self
            .stroke_for_target(target)
            .filter(|(s, _)| s.storage.is_contact())?;
        self.prepare_resolve_job_for_stroke(
            stroke,
            is_live,
            empty_view,
            transfer,
            native_enabled,
            doc_color,
            page,
            base,
            output,
            convert_mode,
            false,
            region,
            contact_tip,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_resolve_job_for_stroke(
        &self,
        stroke: &StrokeResources,
        is_live: bool,
        empty_view: &wgpu::TextureView,
        transfer: &NativeTransfer,
        native_enabled: bool,
        doc_color: DocumentColor,
        page: [u32; 2],
        base: Option<&wgpu::TextureView>,
        output: &wgpu::TextureView,
        convert_mode: u32,
        mask_out: bool,
        region: ResolveRegion,
        contact_tip: Option<(&wgpu::Buffer, ContactTipSlice)>,
    ) -> Option<StampResolveJob> {
        let target = stroke.target;
        let use_preview = is_live && !stroke.storage.is_contact() && stroke.preview_pages.contains(&page);
        let committed_storage = stroke.resolve_page_mode(page, use_preview);
        let is_contact = committed_storage.is_contact();
        let live_tip = contact_tip.filter(|_| is_live && is_contact);
        if (!stroke.touches_page(page, is_live) && live_tip.is_none())
            || region.size[0] == 0
            || region.size[1] == 0
        {
            return None;
        }
        let contact_tip = (is_contact && is_live && live_tip.is_none())
            .then(|| stroke.contact_tail.as_ref().filter(|tail| tail.pages.contains(&page)))
            .flatten()
            .map(|tail| {
                if stroke.tail_page_is_mixed(tail, page) {
                    contact::ContactTipRequest::mixed(target, page)
                } else {
                    let shift = contact_tip_shift(
                        region.reduce_shift,
                        tail.level_cap,
                        region.reduce_shift == 0,
                    );
                    contact::ContactTipRequest::scalar(target, page, shift)
                }
            });
        let storage = if contact_tip.is_some_and(|req| req.mixed) {
            StorageMode::ContactMixed
        } else {
            committed_storage
        };
        let has_display_preview = use_preview && !is_contact && stroke.display_preview_shift > 0 && storage == stroke.storage;
        let real_pool = self.pool(storage);
        let preview_pool = self.preview_pool(storage);
        let wet_mix = !is_contact && stroke.style.stamp_wet_mix() && !stroke.is_mask;
        let second = (!is_contact)
            .then(|| second_field(&stroke.style, stroke.is_mask).filter(|_| !storage.is_reduced()))
            .flatten();
        let edged = !is_contact && wet_edge(&stroke.style, stroke.is_mask);
        let apart = !is_contact && storage != StorageMode::Scalar && (wet_mix || second.is_some() || edged);
        let preview_primary = !is_contact && use_preview && storage == stroke.storage && stroke.page_has_preview_primary(page);
        let (slots, real_buf, seam_gather) = if apart && preview_primary {
            (page_slot_grid(page, |c| stroke.preview_slots.get(&c).map_or(-1, |&s| s as i32)), None, None)
        } else if storage.is_reduced() {
            reduced_slot_grid(
                page,
                |c| stroke.reduced_slot_at(c),
                (use_preview && !has_display_preview && storage == stroke.storage).then_some(&stroke.preview_slots),
                real_pool,
            )
        } else {
            let slots = stroke.full_slot_grid(page, use_preview && !has_display_preview && storage == stroke.storage);
            let primary_block = stroke.page_blocks[storage.index()].get(&page).map(|&(b, _)| b);
            let buf = real_pool.and_then(|p| {
                primary_block
                    .map(|b| p.buffer(b).clone())
                    .or_else(|| p.any_buffer().cloned())
            });
            (slots, buf, None)
        };
        let scalar_block = stroke.page_blocks[StorageMode::Scalar.index()].get(&page).map(|&(b, _)| b);
        let real_scalar_buf = self.pool(StorageMode::Scalar).and_then(|p| {
            scalar_block
                .map(|b| p.buffer(b).clone())
                .or_else(|| p.any_buffer().cloned())
        });
        let preview_scalar_buf = self.preview_pool(StorageMode::Scalar).map(|p| p.buffer().clone());
        let preview_buf_primary = preview_pool.map(|p| p.buffer().clone());
        let field_buf = if use_preview {
            preview_scalar_buf.or(real_scalar_buf)
        } else {
            real_scalar_buf.or(preview_scalar_buf)
        };
        let (pool_buffer, preview_buffer) = if is_contact {
            match live_tip {
                Some((tip_buf, _)) => (real_buf.unwrap_or_else(|| tip_buf.clone()), tip_buf.clone()),
                None if contact_tip.is_some() => {
                    let buf = real_buf.unwrap_or_else(|| transfer.table.clone());
                    (buf.clone(), buf)
                }
                None => {
                    let buf = real_buf?;
                    (buf.clone(), buf)
                }
            }
        } else {
            let pool_buffer = if apart && preview_primary {
                preview_buf_primary.clone().or_else(|| real_buf.clone()).or_else(|| field_buf.clone())
            } else {
                real_buf.clone().or_else(|| preview_buf_primary.clone()).or_else(|| field_buf.clone())
            }?;
            let preview_buffer = if apart {
                field_buf.or(real_buf).or(preview_buf_primary)
            } else {
                preview_buf_primary.or(real_buf)
            }?;
            (pool_buffer, preview_buffer)
        };
        let saved_red = storage.is_reduced().then_some(stroke.saved_reduced.as_ref()).flatten();
        let reduced_pitch = storage.is_reduced().then(|| stroke.reduced.as_ref().map(|c| c.pitch).or_else(|| saved_red.map(|s| s.meta.pitch))).flatten();
        let (r_grain_view, r_grain_tile, r_grain_axes, r_grain_depth, r_grain_lod, r_invert_grain, r_sharp_grain) =
            saved_red.map_or_else(
                || (&stroke.grain_view, stroke.grain_tile, stroke.grain_axes, stroke.grain_depth, stroke.grain_lod,
                    stroke.style.grain.as_ref().is_some_and(|g| g.invert), stroke.style.grain_eligibility().sharp),
                |sr| (&sr.meta.grain_view, sr.meta.grain_tile, sr.meta.grain_axes, sr.meta.grain_params[0], sr.meta.grain_params[1],
                    sr.meta.invert_grain, sr.sharp_grain),
            );
        let post_grain_mult = storage.is_reduced() && r_grain_depth > 0.0
            && stroke.reduced.as_ref().map_or_else(|| saved_red.is_some_and(|s| s.meta.post_grain_mult), |c| c.plan.post_grain_mult);
        let per_stroke_grain = !is_contact && (post_grain_mult || (stroke.style.grain_eligibility().per_stroke() && r_grain_depth > 0.0));
        let direct = !is_contact && stroke.style.stamp_direct_feedback(stroke.is_mask);
        let mut mode_flags = if is_contact {
            contact_resolve_mode_flags(&stroke.style, base.is_some(), region.reduce_perceptual)
        } else {
            resolve_mode_flags(
                &stroke.style, stroke.is_mask, wet_mix, direct, per_stroke_grain,
                base.is_some(), region.reduce_perceptual, reduced_pitch == Some(4),
            )
        };
        if saved_red.is_some() {
            mode_flags = (mode_flags & !(RESOLVE_INVERT_GRAIN | RESOLVE_SHARP_GRAIN))
                | if r_invert_grain { RESOLVE_INVERT_GRAIN } else { 0 }
                | if r_sharp_grain { RESOLVE_SHARP_GRAIN } else { 0 };
        }
        let native_base_max = if base.is_some_and(|view| view.texture().format() == wgpu::TextureFormat::Rgba8Unorm) { 255. } else { 0. };

        let rendering = stroke.style.rendering;
        let constant_color = if stroke.is_mask {
            [stroke.mask_default, 0.0, 0.0, stroke.style.opacity.clamp(0.0, 1.0)]
        } else {
            let rgb = if is_contact {
                stroke
                    .page_pigments
                    .get(&page)
                    .copied()
                    .or_else(|| live_tip.and_then(|(_, tip)| tip.pigment))
                    .or_else(|| {
                        is_live
                            .then(|| stroke.contact_tail.as_ref().and_then(|t| t.page_pigments.get(&page).copied()))
                            .flatten()
                    })
                    .unwrap_or(stroke.constant_rgb)
            } else {
                stroke.constant_rgb
            };
            [rgb[0], rgb[1], rgb[2], stroke.style.opacity.clamp(0.0, 1.0)]
        };

        let blend_code = if wet_mix
            && stroke.style.rendering.blend_mode != BrushBlendMode::Behind
            && !stroke.style.wet_mix.blends_at_stroke(stroke.style.rendering.blend_mode)
        {
            0
        } else {
            resolve_blend_code(&stroke.style, doc_color)
        };
        let mut native_quant = native_quant_params(
            native_enabled,
            stroke.is_mask,
            doc_color,
            transfer.curve,
        );
        debug_assert_eq!(region.tone >> 23, 0);
        let fast = !is_contact
            && region.tone == 0
            && !wet_mix
            && !direct
            && matches!(storage, StorageMode::Scalar | StorageMode::ColorSdr)
            && ((native_quant[3] & 2) == 0 || (native_quant[0] > 0 && (native_quant[3] & 1) != 0))
            && is_fast_resolve_style(
                &stroke.style,
                mask_out,
                doc_color,
                per_stroke_grain,
                Some(base.is_some()),
                blend_code,
            );
        native_quant[3] |= region.tone << 2;
        let valid_packed = (region.valid_size[0] & 0xffff) | ((region.valid_size[1] & 0xffff) << 16);
        let (grain_brightness, grain_contrast, grain_mode) = if let Some(sr) = saved_red {
            (sr.meta.grain_params[2], sr.meta.grain_params[3], sr.grain_mode)
        } else {
            let (b, c, m, _) = grain_tone_mode(&stroke.style, post_grain_mult);
            (b, c, m)
        };
        let half_out = !mask_out && output.texture().format() == wgpu::TextureFormat::Rgba16Float;
        let preview_shift = if has_display_preview {
            stroke.display_preview_shift
        } else {
            0
        };
        let preview_slots = if is_contact {
            match live_tip {
                Some((_, tip)) => {
                    let shift = tip.shift.min(8);
                    let pitch = PAGE_SIZE >> shift;
                    [tip.offset_floats as i32, pitch as i32, shift as i32, 0]
                }
                None => [-1; 4],
            }
        } else if preview_shift > 0 {
            let mut ps = [-1i32; 4];
            if preview_shift == 1 {
                let bx = page[0] * 2;
                let by = page[1] * 2;
                for dy in 0..2u32 {
                    for dx in 0..2u32 {
                        if let Some(&slot) = stroke.display_preview_slots.get(&[bx + dx, by + dy]) {
                            ps[(dy * 2 + dx) as usize] = slot as i32;
                        }
                    }
                }
            } else {
                let bx = page[0] >> (preview_shift - 2);
                let by = page[1] >> (preview_shift - 2);
                if let Some(&slot) = stroke.display_preview_slots.get(&[bx, by]) {
                    ps[0] = slot as i32;
                }
            }
            ps
        } else {
            [-1; 4]
        };
        let preview_is_max =
            preview_shift > 0 && stroke.style.rendering.accumulation == BrushAccumulation::Max;
        let packed_reduce = (region.reduce_shift & 0xf)
            | ((preview_shift & 0xf) << 4)
            | (u32::from(preview_is_max) << 8);
        let amount_slots = if wet_mix {
            stroke.field_grid(WET_AMOUNT, page, use_preview, storage)
        } else {
            [[-1; 4]; 9]
        };
        let second_slots = if second.is_some() {
            let field = if stroke.second_needs_finish { SECOND_FINISHED } else { SECOND_HITS };
            stroke.field_grid(field, page, use_preview, storage)
        } else {
            [[-1; 4]; 9]
        };
        let (second_color, second_params) = second_resolve_uniforms(
            &stroke.style, stroke.constant_rgb, doc_color.space, second,
        );
        let (grain_sharp, grain_lod) = sharp_grain_host(r_grain_view, r_sharp_grain, r_grain_lod);
        let edge_code = brush_blend_code(stroke.style.burnt_edge_blend, &stroke.style, doc_color);
        let conv = if stroke.is_mask { 0 } else { convert_mode };
        let params = ResolveParams {
            page_origin_extent: [page[0] * PAGE_SIZE, page[1] * PAGE_SIZE, stroke.extent[0], stroke.extent[1]],
            constant_color,
            grain_tile: r_grain_tile,
            grain_axes: r_grain_axes,
            grain_edge: [
                r_grain_depth, rendering.wet_edge.clamp(0.0, 1.0),
                rendering.burnt_edge.clamp(0.0, 1.0), 0.0,
            ],
            grain_tone: [grain_brightness, grain_contrast, grain_sharp[0] as f32, grain_sharp[1] as f32],
            alpha_threshold_grain_lod: [rendering.alpha_threshold.clamp(0.0, 1.0), grain_lod, wet_paint_load(&stroke.style), native_base_max],
            flags: [
                blend_code, mode_flags, conv | (edge_code << 8),
                u32::from(region.slot_mask) | (grain_mode << 16),
            ],
            native_quant,
            dirty_origin_size: [region.src_origin[0], region.src_origin[1], region.size[0], region.size[1]],
            out_origin_reduce: [region.out_origin[0], region.out_origin[1], packed_reduce, valid_packed],
            slots,
            amount_slots,
            depth_slots: stroke.field_grid(EDGE_DEPTH, page, use_preview, storage),
            second_slots,
            preview_slots,
            second_color,
            second_params,
        };

        let route = if is_contact {
            pipelines::ResolveRoute::Contact
        } else if fast {
            pipelines::ResolveRoute::Fast
        } else {
            style_resolve_route(&stroke.style, stroke.is_mask)
        };
        Some(StampResolveJob {
            target,
            storage,
            route,
            second: second.is_some(),
            edged,
            mask_out,
            half_out,
            output: output.clone(),
            dispatch: resolve_groups(region.size, box_shift(mask_out, region.reduce_shift), route),
            params,
            base: base.unwrap_or(empty_view).clone(),
            grain: r_grain_view.clone(),
            pool_buffer,
            preview_buffer,
            transfer_buffer: transfer.table.clone(),
            group1: stroke.selection_bind_group.clone(),
            seam_gather,
            contact_tip,
        })
    }
}

struct BatchClass<'a> {
    batch: &'a DabBatch, is_mask: bool, dabs: &'a [Dab], extent: [u32; 2],
    continues: bool, empty_stroke: bool, prev_storage: Option<StorageMode>, storage: StorageMode,
    constant_rgb: [f32; 3], mixed: bool, resident_modes: [bool; StorageMode::COUNT],
    has_primary: bool, promote: bool, wet_mix: bool, edged: bool,
    second: Option<&'a layer_render::SecondBrushStyle>, reduced: Option<StorageMode>, stroke_end: bool,
}

struct PageBits { pw: u32, ph: u32, stride: usize, words: Vec<u64> }

impl PageBits {
    fn new(extent: [u32; 2]) -> Self {
        let (pw, ph) = (extent[0].div_ceil(PAGE_SIZE), extent[1].div_ceil(PAGE_SIZE));
        let stride = pw.div_ceil(64) as usize;
        Self { pw, ph, stride, words: vec![0; ph as usize * stride] }
    }

    fn mark_page(&mut self, p: [u32; 2]) {
        if p[0] < self.pw && p[1] < self.ph {
            self.words[p[1] as usize * self.stride + (p[0] / 64) as usize] |= 1u64 << (p[0] & 63);
        }
    }

    fn mark_rect(&mut self, x0: u32, y0: u32, x1: u32, y1: u32) {
        if x0 >= x1 || y0 >= y1 || self.words.is_empty() { return; }
        let (px0, py0) = (x0 / PAGE_SIZE, y0 / PAGE_SIZE);
        let (px1, py1) = (x1.div_ceil(PAGE_SIZE).min(self.pw), y1.div_ceil(PAGE_SIZE).min(self.ph));
        if px0 >= px1 || py0 >= py1 { return; }
        let (w0, w1) = ((px0 / 64) as usize, ((px1 - 1) / 64) as usize);
        let (first, last) = (!0u64 << (px0 & 63), !0u64 >> (63 - ((px1 - 1) & 63)));
        for py in py0 as usize..py1 as usize {
            let row = py * self.stride;
            if w0 == w1 { self.words[row + w0] |= first & last; } else {
                self.words[row + w0] |= first;
                self.words[row + w0 + 1..row + w1].fill(!0u64);
                self.words[row + w1] |= last;
            }
        }
    }

    fn mark_dab(&mut self, dab: Dab, style: &DabStyle, extent: [u32; 2], pad: u32) {
        if let Some((x0, y0, x1, y1)) = layer_render::stamp_dab_full_pixel_bounds(&hairline(dab, style, 0), style, extent, 0) {
            self.mark_rect(x0.saturating_sub(pad), y0.saturating_sub(pad), x1.saturating_add(pad).min(extent[0]), y1.saturating_add(pad).min(extent[1]));
        }
    }

    fn or_from(&mut self, other: &Self) {
        for (dst, &src) in self.words.iter_mut().zip(&other.words) { *dst |= src; }
    }

    fn count(&self) -> u32 { self.words.iter().map(|w| w.count_ones()).sum() }

    fn any_page(&self, mut f: impl FnMut([u32; 2]) -> bool) -> bool {
        for py in 0..self.ph {
            for w in 0..self.stride {
                let mut bits = self.words[py as usize * self.stride + w];
                while bits != 0 {
                    if f([w as u32 * 64 + bits.trailing_zeros(), py]) { return true; }
                    bits &= bits - 1;
                }
            }
        }
        false
    }
}

fn grain_paper_identity(id: &layer_core::AssetId) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in id.0.as_bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash.max(1)
}

type GrainSource = (wgpu::TextureView, [u32; 2], paper::Grain, f32, u64, bool, u32);
type PaperToothSource = (wgpu::TextureView, [u32; 2], paper::Grain);

fn resolve_paper_tooth_source(r: &WgpuRasterizer, style: &DabStyle) -> Result<Option<PaperToothSource>, GpuRasterError> {
    let Some(binding) = WgpuRasterizer::tooth_paper_binding(style) else {
        return Ok(None);
    };
    let tile = paper::PaperTile::new(&binding.surface)?;
    let id = tile.id(&binding.surface);
    let view = r.papers.view(&id).ok_or(GpuRasterError::NotReady)?;
    Ok(Some((view.clone(), tile.texels(), tile.grain(&binding))))
}

fn paper_tooth_binding<'a>(
    source: &'a Option<PaperToothSource>,
    style: &DabStyle,
    out_to_target: [f32; 4],
) -> Option<(&'a wgpu::TextureView, PaperToothUniform)> {
    let (view, texels, grain) = source.as_ref()?;
    let gaps = style.grain.as_ref().is_some_and(|g| g.gaps_stay_empty);
    Some((view, paper_tooth_uniform(*grain, *texels, out_to_target, gaps)))
}

fn grain_strip_mode(style: &DabStyle, kind: layer_core::tip_masks::PictureKind) -> u32 {
    match (style.active_ribbon_color(), kind) {
        (Some(layer_core::PictureColor::SecondColor), layer_core::tip_masks::PictureKind::GrayAlpha) => 1,
        (Some(layer_core::PictureColor::Picture), layer_core::tip_masks::PictureKind::Rgba) => 2,
        _ => 0,
    }
}

fn resolve_grain_source(r: &WgpuRasterizer, style: &DabStyle) -> Result<GrainSource, GpuRasterError> {
    let Some(grain) = style.grain.as_ref() else {
        return Ok((r.empty_paper_view.clone(), [1, 1], paper::Grain::FLAT, 0.0, 0, true, 0));
    };
    if let Some(binding) = WgpuRasterizer::grain_paper_binding(style) {
        if let Ok(tile) = paper::PaperTile::new(&binding.surface) {
            let id = tile.id(&binding.surface);
            if let Some(view) = r.papers.view(&id) {
                let relief = r.papers.relief(&id).unwrap_or(1.0);
                let identity = if grain.texture.is_some() { grain_paper_identity(&id) } else { 0 };
                return Ok((view.clone(), tile.texels(), tile.grain(&binding), relief, identity, relief <= 0.0, 0));
            }
        }
        return Ok((r.empty_paper_view.clone(), [1, 1], paper::Grain::FLAT, 0.0, 0, true, 0));
    }
    if let Some(asset_id) = &grain.texture {
        let mask = r.mask(asset_id)?;
        let strip_mode = grain_strip_mode(style, mask.picture_kind());
        return Ok((
            mask.view.clone(), [mask.extent[0], mask.extent[1]], paper::Grain::FLAT,
            1.0, mask.identity, mask.l_tip_euc == 0.0 && strip_mode == 0, strip_mode,
        ));
    }
    Ok((r.empty_paper_view.clone(), [1, 1], paper::Grain::FLAT, 0.0, 0, true, 0))
}

fn tip_slot_mode(style: &DabStyle, index: usize, kind: layer_core::tip_masks::PictureKind) -> u32 {
    if !style.has_active_tip_colors() {
        return 0;
    }
    match (style.tip_colors.get(index).copied().flatten(), kind) {
        (Some(layer_core::PictureColor::SecondColor), layer_core::tip_masks::PictureKind::GrayAlpha) => 1,
        (Some(layer_core::PictureColor::Picture), layer_core::tip_masks::PictureKind::Rgba) => 2,
        _ => 0,
    }
}

fn resolve_tip_source(r: &mut WgpuRasterizer, style: &DabStyle) -> Result<TipSource, GpuRasterError> {
    let assets = style.tip.assets();
    let bounds = style.ink_bounds(|id| r.tip_bounds(id));
    match assets {
        [] => Ok(TipSource {
            view: r.empty_tip_array_view.clone(),
            side: 1,
            identity: 0,
            is_bitmap: false,
            l_tip_euc: f32::INFINITY,
            rim_max: 1.0,
            coverage: vec![1.0],
            mean_pigment: vec![[0.0; 3]],
            slot_modes: 0,
            bounds,
        }),
        [id] => {
            let mask = r.mask(id)?;
            let slot_modes = tip_slot_mode(style, 0, mask.picture_kind());
            Ok(TipSource {
                view: mask.array_view.clone(),
                side: mask.extent[0].max(mask.extent[1]).max(1),
                identity: mask.identity,
                is_bitmap: true,
                l_tip_euc: mask.l_tip_euc,
                rim_max: mask.rim_max,
                coverage: vec![mask.coverage],
                mean_pigment: vec![mask.mean_pigment],
                slot_modes,
                bounds,
            })
        }
        many => {
            let mut slot_modes = 0u32;
            let mut dst_kind = layer_core::tip_masks::PictureKind::Gray;
            let mut coverage = Vec::with_capacity(many.len());
            let mut mean_pigment = Vec::with_capacity(many.len());
            for (i, id) in many.iter().enumerate() {
                let mask = r.mask(id)?;
                coverage.push(mask.coverage);
                mean_pigment.push(mask.mean_pigment);
                if i < 16 {
                    let mode = tip_slot_mode(style, i, mask.picture_kind());
                    slot_modes |= mode << (i * 2);
                    if mode == 2 {
                        dst_kind = layer_core::tip_masks::PictureKind::Rgba;
                    } else if mode == 1 && dst_kind == layer_core::tip_masks::PictureKind::Gray {
                        dst_kind = layer_core::tip_masks::PictureKind::GrayAlpha;
                    }
                }
            }
            let (view, side, identity) = r.resolve_tip_array(many, dst_kind, style.tip_array_max_side())?;
            Ok(TipSource {
                view,
                side,
                identity,
                is_bitmap: true,
                l_tip_euc: f32::INFINITY,
                rim_max: 1.0,
                coverage,
                mean_pigment,
                slot_modes,
                bounds,
            })
        }
    }
}

struct ContactPromotePage {
    page: [u32; 2],
    pigment: [f32; 3],
    src_mode: StorageMode,
    src_block: u32,
    dst_block: u32,
    dense_dst: bool,
    base_view: Option<wgpu::TextureView>,
    jobs: Vec<[u32; 4]>,
}

#[derive(Clone)]
struct ReducedPromoteMeta {
    pitch: u32,
    post_grain_mult: bool,
    grain_view: wgpu::TextureView,
    grain_tile: [f32; 4],
    grain_axes: [f32; 4],
    grain_params: [f32; 4],
    invert_grain: bool,
}

impl WgpuRasterizer {
    pub(crate) fn dispatched_accum_variants(&self, style: &DabStyle, is_mask: bool) -> u32 {
        if style.sharp_grain && resolve_grain_source(self, style).is_ok_and(|grain| grain.5) {
            return accum_variants(&DabStyle { sharp_grain: false, ..style.clone() }, is_mask);
        }
        accum_variants(style, is_mask)
    }

    pub(crate) fn encode_contact_tip_slice(
        &mut self,
        encoder: &mut submission::CommandEncoder,
        scratch: &wgpu::Buffer,
        staged: &[contact::StagedContactTipPage],
    ) -> Result<(), GpuRasterError> {
        let mut scalar_groups: BTreeMap<_, Vec<_>> = BTreeMap::new();
        let mut mixed_groups: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for item in staged {
            if item.request.mixed {
                let offset_pixels = u32::try_from(item.byte_offset / item.request.unit_bytes())
                    .map_err(|_| GpuRasterError::SizeOverflow)?;
                mixed_groups
                    .entry(item.request.target)
                    .or_default()
                    .push((offset_pixels, item.request.page, item.base_view.clone()));
            } else {
                let offset_floats = u32::try_from(item.byte_offset / item.request.unit_bytes())
                    .map_err(|_| GpuRasterError::SizeOverflow)?;
                scalar_groups
                    .entry((item.request.target, item.request.shift))
                    .or_default()
                    .push((offset_floats, item.request.page));
            }
        }
        for ((target, shift), items) in scalar_groups {
            let (extent, tail, selection_group) = {
                let Some(active) = self.stamp.active.as_ref().filter(|a| a.target == target) else {
                    continue;
                };
                let Some(tail) = active.contact_tail.clone() else {
                    continue;
                };
                let selection = tail
                    .selection_bind_group
                    .clone()
                    .unwrap_or_else(|| active.selection_bind_group.clone());
                (active.extent, tail, selection)
            };
            let mut written = crate::IdSet::default();
            for batch in &tail.batches {
                let mut pages = Vec::new();
                for &(offset_floats, page) in &items {
                    if let Some(tp) = batch.pages.get(&page) {
                        pages.push(ContactTipPage {
                            page,
                            offset_floats,
                            local: tp.local,
                            dabs: tp.dabs.clone(),
                            fresh: written.insert(page),
                        });
                    }
                }
                if pages.is_empty() {
                    continue;
                }
                let style_group = batch
                    .style_group
                    .as_ref()
                    .ok_or(GpuRasterError::Invariant("contact tail style missing"))?;
                let dabs_buf = batch
                    .dabs_buffer
                    .as_ref()
                    .ok_or(GpuRasterError::Invariant("contact tail dabs missing"))?;
                let tex_group = batch
                    .texture_group
                    .as_ref()
                    .ok_or(GpuRasterError::Invariant("contact tail texture missing"))?;
                self.dispatch_contact_tip_pages(
                    encoder,
                    &batch.style,
                    style_group,
                    0,
                    Some(tex_group),
                    Some(&selection_group),
                    dabs_buf,
                    scratch,
                    extent,
                    shift,
                    &pages,
                )?;
                if tail.batches.len() > 1 {
                    encoder.end_compute_pass();
                }
            }
        }
        for (target, items) in mixed_groups {
            let (extent, opacity, perceptual, tail, selection_group, seed_pages, mut written) = {
                let Some(active) = self.stamp.active.as_ref().filter(|a| a.target == target) else {
                    continue;
                };
                let Some(tail) = active.contact_tail.clone() else {
                    continue;
                };
                let selection = tail
                    .selection_bind_group
                    .clone()
                    .unwrap_or_else(|| active.selection_bind_group.clone());
                let mut seed_pages = Vec::new();
                let mut written = crate::IdSet::default();
                for (offset_pixels, page, base_view) in &items {
                    let Some(src_mode) = active.page_primary_mode(*page) else {
                        continue;
                    };
                    let Some(&(src_block, _)) = active.page_blocks[src_mode.index()].get(page) else {
                        continue;
                    };
                    let pigment = active
                        .page_pigments
                        .get(page)
                        .copied()
                        .unwrap_or(active.constant_rgb);
                    let mut jobs = Vec::with_capacity(16);
                    for sy in 0..4u32 {
                        for sx in 0..4u32 {
                            let coord = [page[0] * 4 + sx, page[1] * 4 + sy];
                            let src_slot = active
                                .committed_slots
                                .get(&coord)
                                .map_or(u32::MAX, |sr| sr.slot);
                            jobs.push([src_slot, *offset_pixels, sx * SLOT_SIDE, sy * SLOT_SIDE]);
                        }
                    }
                    seed_pages.push(ContactPromotePage {
                        page: *page,
                        pigment,
                        src_mode,
                        src_block,
                        dst_block: 0,
                        dense_dst: true,
                        base_view: base_view.clone(),
                        jobs,
                    });
                    written.insert(*page);
                }
                (
                    active.extent,
                    active.style.opacity.clamp(0.0, 1.0),
                    active.style.blend_space == BlendSpace::Perceptual,
                    tail,
                    selection,
                    seed_pages,
                    written,
                )
            };
            if !seed_pages.is_empty() {
                self.dispatch_contact_promote(
                    encoder,
                    extent,
                    opacity,
                    perceptual,
                    Some(scratch),
                    &seed_pages,
                );
            }
            for batch in &tail.batches {
                let grouped = batch.style.opacity < 1.0;
                let mut groups = Vec::new();
                for (offset_pixels, page, base_view) in &items {
                    let Some(tp) = batch.pages.get(page) else {
                        continue;
                    };
                    let fresh = written.insert(*page);
                    let has_base = (fresh || grouped) && base_view.is_some();
                    let base_u8 = has_base
                        && base_view
                            .as_ref()
                            .is_some_and(|v| v.texture().format() == wgpu::TextureFormat::Rgba8Unorm);
                    let flags = CONTACT_JOB_DENSE
                        | if fresh { CONTACT_JOB_FRESH } else { 0 }
                        | if has_base { CONTACT_JOB_HAS_BASE } else { 0 }
                        | if base_u8 { CONTACT_JOB_BASE_U8 } else { 0 };
                    let page_ox = page[0] * PAGE_SIZE;
                    let page_oy = page[1] * PAGE_SIZE;
                    let valid_x = extent[0].saturating_sub(page_ox).min(PAGE_SIZE);
                    let valid_y = extent[1].saturating_sub(page_oy).min(PAGE_SIZE);
                    let has_dabs = !tp.local.is_empty() && !tp.dabs.is_empty();
                    let (rx0, ry0, rx1, ry1) = if has_dabs {
                        (
                            tp.local.min_x().min(valid_x),
                            tp.local.min_y().min(valid_y),
                            tp.local.max_x().min(valid_x),
                            tp.local.max_y().min(valid_y),
                        )
                    } else {
                        (0, 0, 0, 0)
                    };
                    let mut jobs = Vec::new();
                    for cy in 0..4u32 {
                        let chunk_y0 = cy * SLOT_SIDE;
                        let clip_y0 = ry0.saturating_sub(chunk_y0).min(SLOT_SIDE);
                        let clip_y1 = ry1.saturating_sub(chunk_y0).min(SLOT_SIDE);
                        for cx in 0..4u32 {
                            let chunk_x0 = cx * SLOT_SIDE;
                            let clip_x0 = rx0.saturating_sub(chunk_x0).min(SLOT_SIDE);
                            let clip_x1 = rx1.saturating_sub(chunk_x0).min(SLOT_SIDE);
                            let intersects = clip_x0 < clip_x1 && clip_y0 < clip_y1;
                            if !intersects && !fresh {
                                continue;
                            }
                            let (clip_min, clip_max, dab_start, dab_count) = if intersects {
                                (
                                    clip_x0 | (clip_y0 << 16),
                                    clip_x1 | (clip_y1 << 16),
                                    tp.dabs.start,
                                    tp.dabs.len() as u32,
                                )
                            } else {
                                (0, 0, 0, 0)
                            };
                            jobs.push(ContactSlotJob {
                                origin_x: page_ox + chunk_x0,
                                origin_y: page_oy + chunk_y0,
                                slot_idx: *offset_pixels + chunk_y0 * PAGE_SIZE + chunk_x0,
                                flags,
                                clip_min,
                                clip_max,
                                dab_start,
                                dab_count,
                            });
                        }
                    }
                    if !jobs.is_empty() {
                        groups.push((0u32, has_base.then(|| base_view.clone()).flatten(), jobs));
                    }
                }
                if groups.is_empty() {
                    continue;
                }
                let style_group = batch
                    .style_group
                    .as_ref()
                    .ok_or(GpuRasterError::Invariant("contact tail style missing"))?;
                let dabs_buf = batch
                    .dabs_buffer
                    .as_ref()
                    .ok_or(GpuRasterError::Invariant("contact tail dabs missing"))?;
                let tex_group = batch
                    .texture_group
                    .as_ref()
                    .ok_or(GpuRasterError::Invariant("contact tail texture missing"))?;
                self.dispatch_contact_mixed_slots(
                    encoder,
                    &batch.style,
                    style_group,
                    0,
                    tex_group,
                    Some(&selection_group),
                    dabs_buf,
                    false,
                    Some(scratch),
                    &groups,
                    64,
                );
                encoder.end_compute_pass();
            }
        }
        Ok(())
    }

    pub(crate) fn stage_stamp_resolve_jobs(
        &mut self,
        encoder: &mut submission::CommandEncoder,
        jobs: &[&StampResolveJob],
    ) -> Result<Vec<PreparedStampResolve>, GpuRasterError> {
        let mut staged = Vec::new();
        let mut tip_offsets = crate::IdMap::default();
        let mut used_bytes = 0u64;
        for job in jobs {
            if let Some(request) = job.contact_tip_request()
                && !tip_offsets.contains_key(&request)
            {
                let (byte_offset, next_bytes) = request.next_offset(used_bytes);
                let offset_units = u32::try_from(byte_offset / request.unit_bytes())
                    .map_err(|_| GpuRasterError::SizeOverflow)?;
                tip_offsets.insert(request, offset_units);
                let base_view = ((job.params.flags[1] & RESOLVE_HAS_BASE) != 0)
                    .then(|| job.base.clone());
                staged.push(contact::StagedContactTipPage {
                    request,
                    byte_offset,
                    base_view,
                });
                used_bytes = next_bytes;
            }
        }
        let tip_buffer = if used_bytes > 0 {
            let buf = self
                .stamp
                .contact_tip_scratch
                .buffer()
                .filter(|buf| buf.bytes >= used_bytes)
                .ok_or(GpuRasterError::Invariant("contact tip scratch missing"))?;
            #[cfg(not(target_arch = "wasm32"))]
            encoder.retire(Arc::clone(&buf));
            self.encode_contact_tip_slice(encoder, &buf.buffer, &staged)?;
            Some(buf)
        } else {
            None
        };
        self.stamp.resolve_staging.stage(
            &self.device,
            &self.pipelines.stamp,
            &self.brush_sampler,
            &mut self.uploads,
            encoder,
            jobs,
            tip_buffer.as_ref().map(|buf| (&buf.buffer, &tip_offsets)),
        )
    }

    pub(crate) fn has_stamp_overlay(&self, target: SourceTarget) -> bool {
        self.stamp.has_overlay(target)
    }

    pub(crate) fn stamp_overlay_touches(&self, target: SourceTarget, page: [u32; 2]) -> bool {
        self.stamp.overlay_touches(target, page)
    }

    pub(crate) fn stamp_overlay_signature(&self, target: SourceTarget) -> Option<StampOverlaySignature> {
        self.stamp.overlay_signature(target)
    }

    pub(crate) fn stamp_active_stroke(&self, target: SourceTarget) -> Option<StrokeId> {
        self.stamp.active_stroke(target)
    }

    pub(crate) fn stamp_frame_damage_regions(
        &self,
        target: SourceTarget,
    ) -> impl Iterator<Item = PixelRect> + '_ {
        self.stamp.frame_damage_regions(target).iter().copied()
    }

    pub(crate) fn stamp_frame_slot_mask(&self, target: SourceTarget, page: [u32; 2]) -> Option<u16> {
        self.stamp.frame_page_slot_mask(target, page)
    }

    fn dispatch_promote_pairs(
        &self,
        encoder: &mut submission::CommandEncoder,
        src_mode: StorageMode,
        dst_mode: StorageMode,
        constant_rgb: [f32; 3],
        pairs: &[(SlotRef, SlotRef)],
    ) {
        if pairs.is_empty() {
            return;
        }
        let mut grouped: BTreeMap<(u32, u32), Vec<[u32; 2]>> = BTreeMap::new();
        for &(src, dst) in pairs {
            grouped.entry((src.block, dst.block)).or_default().push([src.slot, dst.slot]);
        }
        let src_pool = self.stamp.pools[src_mode.index()]
            .as_ref()
            .expect("source stamp pool exists");
        let dst_pool = self.stamp.pools[dst_mode.index()]
            .as_ref()
            .expect("destination stamp pool exists");
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("stamp promote"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipelines.stamp.promote);
        for ((src_block, dst_block), block_pairs) in grouped {
            let params = PromoteParams {
                constant_rgb: [constant_rgb[0], constant_rgb[1], constant_rgb[2], 1.0],
                modes_count: [src_mode.index() as u32, dst_mode.index() as u32, block_pairs.len() as u32, 0],
            };
            let params_buf = self.init_uniform("stamp promote params", &params);
            let pairs_buf = init_buf(&self.device, "stamp promote pairs", &block_pairs, wgpu::BufferUsages::STORAGE);
            let group = bindings::group(
                &self.device,
                "stamp promote",
                &self.pipelines.stamp.promote_layout,
                [
                    params_buf.as_entire_binding(),
                    pairs_buf.as_entire_binding(),
                    src_pool.buffer(src_block).as_entire_binding(),
                    dst_pool.buffer(dst_block).as_entire_binding(),
                ],
            );
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(64, block_pairs.len() as u32, 1);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_promote_reduced(
        &self,
        encoder: &mut submission::CommandEncoder,
        src_mode: StorageMode,
        dst_mode: StorageMode,
        constant_rgb: [f32; 3],
        src_map: &IdMap<[u32; 2], SlotRef>,
        meta: &ReducedPromoteMeta,
        out: &[([u32; 2], SlotRef)],
    ) {
        if out.is_empty() {
            return;
        }
        let src_pool = self.stamp.pools[src_mode.index()]
            .as_ref()
            .expect("source reduced stamp pool exists");
        let dst_pool = self.stamp.pools[dst_mode.index()]
            .as_ref()
            .expect("destination stamp pool exists");
        let limits = self.device.limits();
        let max_scratch_slots = (limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size)
            / src_pool.slot_bytes())
        .max(9) as usize;
        let max_wg = limits.max_compute_workgroups_per_dimension.max(1);
        let mut direct_groups: BTreeMap<(u32, u32), Vec<PromoteReducedSlot>> = BTreeMap::new();
        let mut seam_batches: Vec<(ReducedSeamGather, BTreeMap<u32, Vec<PromoteReducedSlot>>)> = Vec::new();
        let mut seam_groups: BTreeMap<u32, Vec<PromoteReducedSlot>> = BTreeMap::new();
        let mut seam_gather = ReducedSeamGather::new(src_pool.slot_bytes());

        for &(coord, dst_ref) in out {
            let mut refs = [None::<SlotRef>; 9];
            let mut single_src: Option<u32> = None;
            let mut multi = false;
            for dy in 0..3i32 {
                for dx in 0..3i32 {
                    let nx = coord[0] as i32 + dx - 1;
                    let ny = coord[1] as i32 + dy - 1;
                    if nx >= 0
                        && ny >= 0
                        && let Some(&sr) = src_map.get(&[nx as u32, ny as u32])
                    {
                        refs[(dy * 3 + dx) as usize] = Some(sr);
                        match single_src {
                            None => single_src = Some(sr.block),
                            Some(b) if b != sr.block => multi = true,
                            _ => {}
                        }
                    }
                }
            }
            if multi && !seam_gather.is_empty() {
                let mut added = 0usize;
                for (idx, r) in refs.iter().enumerate() {
                    if let Some(sr) = *r
                        && !seam_gather.contains(sr)
                        && !refs[..idx].contains(&Some(sr))
                    {
                        added += 1;
                    }
                }
                if seam_gather.len() + added > max_scratch_slots {
                    seam_batches.push((
                        std::mem::replace(&mut seam_gather, ReducedSeamGather::new(src_pool.slot_bytes())),
                        std::mem::take(&mut seam_groups),
                    ));
                }
            }
            let mut flat = [-1i32; 12];
            for (i, r) in refs.into_iter().enumerate() {
                if let Some(sr) = r {
                    flat[i] = if multi {
                        seam_gather.remap(src_pool, sr) as i32
                    } else {
                        sr.slot as i32
                    };
                }
            }
            let entry = PromoteReducedSlot {
                origin_dst: [coord[0] * SLOT_SIDE, coord[1] * SLOT_SIDE, dst_ref.slot, 0],
                neighbors: [
                    [flat[0], flat[1], flat[2], flat[3]],
                    [flat[4], flat[5], flat[6], flat[7]],
                    [flat[8], flat[9], flat[10], flat[11]],
                ],
            };
            if multi {
                seam_groups.entry(dst_ref.block).or_default().push(entry);
            } else {
                direct_groups.entry((single_src.unwrap_or(0), dst_ref.block)).or_default().push(entry);
            }
        }
        if !seam_gather.is_empty() {
            seam_batches.push((seam_gather, seam_groups));
        }

        let dispatch_group = |pass: &mut wgpu::ComputePass<'_>, src_buf: &wgpu::Buffer, dst_block: u32, slot_entries: &[PromoteReducedSlot]| {
            for range in dispatch_chunks(slot_entries.len(), max_wg) {
                let chunk = &slot_entries[range];
                let params = PromoteReducedParams {
                    constant_rgb: [constant_rgb[0], constant_rgb[1], constant_rgb[2], 1.0],
                    grain_tile: meta.grain_tile,
                    grain_axes: meta.grain_axes,
                    grain_params: meta.grain_params,
                    modes_count: [
                        u32::from(src_mode == StorageMode::ReducedAnchor4),
                        dst_mode.index() as u32,
                        meta.pitch,
                        chunk.len() as u32,
                    ],
                    flags: [u32::from(meta.post_grain_mult), u32::from(meta.invert_grain), 0, 0],
                };
                let params_buf = self.init_uniform("stamp promote reduced params", &params);
                let slots_buf = init_buf(&self.device, "stamp promote reduced slots", chunk, wgpu::BufferUsages::STORAGE);
                let group = bindings::group(
                    &self.device,
                    "stamp promote reduced",
                    &self.pipelines.stamp.promote_reduced_layout,
                    [
                        params_buf.as_entire_binding(),
                        slots_buf.as_entire_binding(),
                        src_buf.as_entire_binding(),
                        dst_pool.buffer(dst_block).as_entire_binding(),
                        wgpu::BindingResource::TextureView(&meta.grain_view),
                        wgpu::BindingResource::Sampler(&self.brush_sampler),
                    ],
                );
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(32, chunk.len() as u32, 1);
            }
        };

        if !direct_groups.is_empty() {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("stamp promote reduced"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipelines.stamp.promote_reduced);
            for ((src_block, dst_block), entries) in direct_groups {
                dispatch_group(&mut pass, src_pool.buffer(src_block), dst_block, &entries);
            }
        }
        for (gather, groups) in seam_batches {
            let scratch = gather.encode(&self.device, encoder, "stamp promote reduced seam scratch");
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("stamp promote reduced"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.pipelines.stamp.promote_reduced);
                for (dst_block, entries) in groups {
                    dispatch_group(&mut pass, &scratch, dst_block, &entries);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            encoder.retire(scratch);
        }
    }

    fn alloc_stamp_slots(&mut self, encoder: &mut submission::CommandEncoder, mode: StorageMode, coords: &[[u32; 2]], page_reserve: u32) -> Result<Vec<SlotRef>, GpuRasterError> {
        self.alloc_stamp_slots_in(encoder, mode, coords, page_reserve, false)
    }
    fn alloc_stamp_slots_in(&mut self, encoder: &mut submission::CommandEncoder, mode: StorageMode, coords: &[[u32; 2]], page_reserve: u32, second_pigment: bool) -> Result<Vec<SlotRef>, GpuRasterError> {
        if coords.is_empty() { return Ok(Vec::new()); }
        let mut pool = self.stamp.pools[mode.index()].take().unwrap_or_else(|| BlockPool::new(&self.device, &self.raster_tiers.paint, mode));
        let active = self.stamp.active.as_mut().expect("active stamp");
        let mut page_blocks = std::mem::take(if second_pigment { &mut active.second_pigment.get_or_insert_with(SecondPigment::default).page_blocks } else { &mut active.page_blocks[mode.index()] });
        let res = pool.alloc(&self.device, encoder, coords, page_reserve, &mut page_blocks, || { self.stamp.release_idle_preview_pools(); });
        let active = self.stamp.active.as_mut().expect("active stamp");
        if second_pigment { let sp = active.second_pigment.get_or_insert_with(SecondPigment::default); sp.page_blocks = page_blocks; if sp.is_empty() { active.second_pigment = None; } }
        else { active.page_blocks[mode.index()] = page_blocks; }
        self.stamp.pools[mode.index()] = Some(pool);
        res
    }

    fn alloc_planned_stamp_slots(
        &mut self,
        encoder: &mut submission::CommandEncoder,
        mode: StorageMode,
        coords: &[[u32; 2]],
        page_reserve: u32,
        run_index: usize,
    ) -> Result<Vec<SlotRef>, GpuRasterError> {
        if coords.is_empty() {
            return Ok(Vec::new());
        }
        let mut pool = self.stamp.pools[mode.index()]
            .take()
            .ok_or(GpuRasterError::Invariant("planned pooled contact pool missing"))?;
        let mut page_blocks = std::mem::take(
            &mut self.stamp.active.as_mut().expect("active stamp").page_blocks[mode.index()],
        );
        let alloc_plan = self
            .pooled_contact_plan
            .as_ref()
            .and_then(|p| p.alloc_plan.as_ref())
            .ok_or(GpuRasterError::Invariant("pooled contact allocation plan missing"))?;
        let res = pool.alloc_planned(
            &self.device,
            encoder,
            coords,
            page_reserve,
            &mut page_blocks,
            |page| alloc_plan.page_blocks.get(&(run_index, page, mode)).copied(),
        );
        self.stamp.active.as_mut().expect("active stamp").page_blocks[mode.index()] = page_blocks;
        self.stamp.pools[mode.index()] = Some(pool);
        res
    }

    #[allow(clippy::too_many_arguments)]
    fn promote_slot_entries(
        &mut self,
        encoder: &mut submission::CommandEncoder,
        src_mode: StorageMode,
        dst_mode: StorageMode,
        constant_rgb: [f32; 3],
        dst_page_reserve: u32,
        entries: &[([u32; 2], SlotRef)],
        reduced_src: Option<(&IdMap<[u32; 2], SlotRef>, &ReducedPromoteMeta)>,
        retire_old: Option<RetiredPromotion>,
    ) -> Result<Vec<([u32; 2], SlotRef)>, GpuRasterError> {
        let coords: Vec<[u32; 2]> = entries.iter().map(|&(c, _)| c).collect();
        let allocated = self.alloc_stamp_slots(encoder, dst_mode, &coords, dst_page_reserve)?;
        let mut pairs = Vec::with_capacity(entries.len());
        let mut out = Vec::with_capacity(entries.len());
        for (&(coord, src_slot), dst_slot) in entries.iter().zip(allocated) {
            pairs.push((src_slot, dst_slot));
            out.push((coord, dst_slot));
        }
        if !out.is_empty() {
            if src_mode.is_reduced() {
                let (src_map, meta) = reduced_src.expect("reduced promotion metadata");
                self.dispatch_promote_reduced(
                    encoder,
                    src_mode,
                    dst_mode,
                    constant_rgb,
                    src_map,
                    meta,
                    &out,
                );
            } else {
                self.dispatch_promote_pairs(encoder, src_mode, dst_mode, constant_rgb, &pairs);
            }
        }
        if let Some((mode, slots, reserves)) = retire_old
            && (!slots.is_empty() || !reserves.is_empty())
            && let Some(pool) = self.stamp.pools[mode.index()].as_mut()
        {
            pool.retire_on_submit(encoder.submission(), &slots, &reserves);
        }
        Ok(out)
    }

    fn promote_stamp_storage(
        &mut self,
        encoder: &mut submission::CommandEncoder,
        dst_mode: StorageMode,
    ) -> Result<(), GpuRasterError> {
        let Some(active) = self.stamp.active.as_ref() else {
            return Ok(());
        };
        let committed_mode = active.storage;
        if committed_mode.is_contact() || dst_mode.is_contact() || dst_mode.rank() <= committed_mode.rank() {
            return Ok(());
        }
        let constant_rgb = active.constant_rgb;
        let style = active.style.clone();
        let is_mask = active.is_mask;
        let reduced_meta = active.reduced_promote_meta().map(|(m, _)| m);
        let src_entries: Vec<_> = active.committed_slots.iter().map(|(&c, &s)| (c, s)).collect();
        let src_map = committed_mode.is_reduced().then(|| active.committed_slots.clone());
        let dst_reserve = mode_page_reserve(&style, is_mask, dst_mode, dst_mode);

        let _ = self.stamp.note_preview_clear_damage();
        self.stamp.clear_preview_for(Some(encoder.submission()));
        let old_slots: Vec<SlotRef> = src_entries.iter().map(|&(_, s)| s).collect();
        let keep_scalar_aux = committed_mode == StorageMode::Scalar
            && (wet_edge(&style, is_mask)
                || second_field(&style, is_mask).is_some()
                || (style.stamp_wet_mix() && !is_mask));
        let old_reserves: Vec<(u32, u32)> = {
            let active = self.stamp.active.as_mut().unwrap();
            if keep_scalar_aux {
                let mut released = Vec::new();
                for (block, res) in active.page_blocks[StorageMode::Scalar.index()].values_mut() {
                    let drop_res = (*res).min(16);
                    *res -= drop_res;
                    if drop_res > 0 {
                        released.push((*block, drop_res));
                    }
                }
                released
            } else {
                active.page_blocks[committed_mode.index()]
                    .drain()
                    .map(|(_, br)| br)
                    .collect()
            }
        };
        let moved = self.promote_slot_entries(
            encoder,
            committed_mode,
            dst_mode,
            constant_rgb,
            dst_reserve,
            &src_entries,
            src_map.as_ref().zip(reduced_meta.as_ref()),
            Some((committed_mode, old_slots, old_reserves)),
        )?;
        let generation = self.stamp.bump_generation();
        let receipt = encoder.submission();
        let active = self.stamp.active.as_mut().unwrap();
        active.committed_slots = moved.into_iter().collect();
        active.storage = dst_mode;
        active.mixed_primaries = false;
        active.reduced = None;
        active.saved_reduced = None;
        let (target, pages, bounds) = (active.target, active.committed_pages.clone(), active.committed_bounds);
        let rects = pages.iter().map(|&page| (page, page_rect(page))).collect();
        let slots = pages.iter().map(|&page| (page, 0xffff)).collect();
        active.record_batch_pages(false, &pages, &rects, &slots, bounds, generation, receipt);
        self.stamp.note_frame_page_damage(target, &rects);
        self.stamp.note_frame_page_slots(target, &slots);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn convert_touched_dry_pages(
        &mut self, encoder: &mut submission::CommandEncoder, touched_slots: &[[u32; 2]], extent: [u32; 2],
        batch_pages: &mut BTreeSet<[u32; 2]>, batch_page_rects: &mut IdMap<[u32; 2], PixelRect>,
        batch_page_slots: &mut IdMap<[u32; 2], u16>, damage: &mut PixelRect,
    ) -> Result<(), GpuRasterError> {
        let (dst_mode, constant_rgb, dst_reserve, by_mode) = {
            let active = self.stamp.active.as_ref().unwrap();
            let (dst_mode, mut seen) = (active.storage, BTreeSet::new());
            let mut by_mode: [Vec<[u32; 2]>; StorageMode::COUNT] = std::array::from_fn(|_| Vec::new());
            for &coord in touched_slots {
                let page = slot_page(coord);
                if seen.insert(page) && let Some(m) = active.page_primary_mode(page) && m.rank() < dst_mode.rank() {
                    by_mode[m.index()].push(page);
                }
            }
            if by_mode.iter().all(Vec::is_empty) { return Ok(()); }
            (dst_mode, active.constant_rgb, mode_page_reserve(&active.style, active.is_mask, dst_mode, dst_mode), by_mode)
        };
        for src_mode in StorageMode::ALL {
            let pages = &by_mode[src_mode.index()];
            if pages.is_empty() { continue; }
            let (entries, src_map, reduced_meta, src_pitch) = {
                let active = self.stamp.active.as_ref().unwrap();
                let mut entries = Vec::new();
                for &p in pages {
                    for i in 0..16u32 {
                        let c = [p[0] * 4 + (i & 3), p[1] * 4 + (i >> 2)];
                        if let Some(&slot) = active.committed_slots.get(&c) { entries.push((c, slot)); }
                    }
                }
                if src_mode.is_reduced() {
                    let saved = active.saved_reduced.as_ref().expect("saved reduced metadata");
                    let mut map = IdMap::default();
                    for &(c, _) in &entries {
                        for dy in -1..=1i32 {
                            for dx in -1..=1i32 {
                                if let (Ok(nx), Ok(ny)) = (u32::try_from(c[0] as i32 + dx), u32::try_from(c[1] as i32 + dy))
                                    && let Some(sr) = active.reduced_slot_at([nx, ny]) { map.insert([nx, ny], sr); }
                            }
                        }
                    }
                    (entries, Some(map), Some(saved.meta.clone()), saved.meta.pitch)
                } else { (entries, None, None, 0) }
            };
            let moved = self.promote_slot_entries(encoder, src_mode, dst_mode, constant_rgb, dst_reserve, &entries, src_map.as_ref().zip(reduced_meta.as_ref()), None)?;
            let (old_slots, old_reserves) = {
                let active = self.stamp.active.as_mut().unwrap();
                for &(c, dst_slot) in &moved {
                    active.committed_slots.insert(c, dst_slot);
                    let page = slot_page(c);
                    let sr = PixelRect::new(c[0] * SLOT_SIDE, c[1] * SLOT_SIDE, ((c[0] + 1) * SLOT_SIDE).min(extent[0]), ((c[1] + 1) * SLOT_SIDE).min(extent[1]));
                    let sr = if src_pitch > 0 { sr.expand(src_pitch, extent).intersect(page_rect(page)) } else { sr };
                    batch_pages.insert(page);
                    union_page_rect(batch_page_rects, page, sr);
                    *batch_page_slots.entry(page).or_insert(0) |= rect_slot_mask(page, sr);
                    *damage = damage.union(sr);
                }
                let (mut old_slots, mut old_reserves) = (Vec::new(), Vec::new());
                if src_mode.is_reduced() {
                    let surviving: BTreeSet<[u32; 2]> = active.page_blocks[src_mode.index()].keys().copied().filter(|&p| active.page_primary_mode(p) == Some(src_mode)).collect();
                    let mut seam_pages = BTreeSet::new();
                    if let Some(saved) = active.saved_reduced.as_mut() {
                        if surviving.is_empty() {
                            old_slots.extend(entries.iter().map(|&(_, s)| s).chain(saved.seams.drain().map(|(_, s)| s)));
                            active.saved_reduced = None;
                        } else {
                            let need = |c| reduced_slot_needed_as_seam(c, |p| surviving.contains(&p));
                            saved.seams.retain(|&c, &mut s| if need(c) { seam_pages.insert(slot_page(c)); true } else { old_slots.push(s); false });
                            for &(c, s) in &entries { if need(c) { saved.seams.insert(c, s); seam_pages.insert(slot_page(c)); } else { old_slots.push(s); } }
                        }
                    }
                    active.page_blocks[src_mode.index()].retain(|&p, &mut br| if surviving.contains(&p) || seam_pages.contains(&p) { true } else { old_reserves.push(br); false });
                } else {
                    old_slots.extend(entries.iter().map(|&(_, s)| s));
                    for &page in pages {
                        if let Some((block, res)) = active.page_blocks[src_mode.index()].get_mut(&page) {
                            let drop_res = (*res).min(16);
                            *res -= drop_res;
                            if drop_res > 0 { old_reserves.push((*block, drop_res)); }
                            if *res == 0 { active.page_blocks[src_mode.index()].remove(&page); }
                        }
                    }
                }
                (old_slots, old_reserves)
            };
            if (!old_slots.is_empty() || !old_reserves.is_empty()) && let Some(pool) = self.stamp.pools[src_mode.index()].as_mut() {
                pool.retire_on_submit(encoder.submission(), &old_slots, &old_reserves);
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_binned_accum(
        &self,
        encoder: &mut submission::CommandEncoder,
        storage: StorageMode,
        dst_preview: bool,
        style: &DabStyle,
        is_mask: bool,
        extent: [u32; 2],
        grain_tile: [f32; 4],
        grain_axes: [f32; 4],
        grain_depth: f32,
        grain_lod: f32,
        grain_view: &wgpu::TextureView,
        tip_view: &wgpu::TextureView,
        picture_modes: (u32, u32),
        pitch: u32,
        binned: &binning::BinnedBatch,
        slot_fresh: &IdMap<[u32; 2], (SlotRef, bool)>,
        paper_tooth: Option<(&wgpu::TextureView, PaperToothUniform)>,
        custom: Option<(&wgpu::Buffer, &wgpu::BindGroup)>,
        edge_depth: bool,
    ) {
        if binned.sub_tiles.is_empty() {
            return;
        }
        let (sel_group, allow_fast_color) = match custom {
            Some((_, sel)) => (sel, false),
            None => {
                let skip_selection = style.selection.is_none()
                    || (style.ordered_stamp && second_field(style, is_mask).is_some());
                let sel = if skip_selection {
                    &self.target_bind_group
                } else {
                    &self.stamp.active.as_ref().expect("active stamp").selection_bind_group
                };
                (sel, true)
            }
        };
        let mut by_block: BTreeMap<u32, Vec<TileJob>> = BTreeMap::new();
        for (slot_coord, origin, range) in &binned.sub_tiles {
            let &(slot_ref, fresh) = &slot_fresh[slot_coord];
            let sub_x = origin[0] - slot_coord[0] * SLOT_SIDE;
            let sub_y = origin[1] - slot_coord[1] * SLOT_SIDE;
            let job = TileJob {
                origin_x: origin[0],
                origin_y: origin[1],
                slot_idx: slot_ref.slot,
                sub_origin: (sub_x & 0xffff) | ((sub_y & 0xffff) << 16),
                dab_start: range.start,
                dab_count: range.end - range.start,
                tile_size: binned.tile_size,
                flags: u32::from(fresh),
            };
            by_block.entry(slot_ref.block).or_default().push(job);
        }
        let mut accum_flags = accum_flags(style, binned);
        if !is_mask && style.blend_space == BlendSpace::Perceptual {
            accum_flags |= binning::FLAG_PERCEPTUAL;
        }
        if style.stamp_direct_feedback(is_mask) {
            accum_flags |= FLAG_DIRECT_FEEDBACK;
            if style.stamp_direct_separate() { accum_flags |= FLAG_DIRECT_SEPARATE; }
            if style.alpha_locked { accum_flags |= FLAG_ALPHA_LOCKED; }
        }
        let (tip_modes, strip_mode) = if !is_mask && !edge_depth && storage != StorageMode::Scalar {
            (picture_modes.0, if picture_modes.0 == 0 { picture_modes.1 } else { 0 })
        } else {
            (0, 0)
        };
        let tip_second_color = if tip_modes != 0 || strip_mode != 0 {
            let s = if tip_modes != 0 || strip_mode == 1 {
                binned.second_uniform.unwrap_or_else(|| {
                    crate::dry_material::encode_perceptual_rgb(style.second_color, self.device.working_space())
                })
            } else {
                [0.0; 3]
            };
            [s[0], s[1], s[2], strip_mode as f32]
        } else {
            [0.0; 4]
        };
        let (grain_brightness, grain_contrast, grain_mode, _) = grain_tone_mode(style, false);
        let blend_code = if needs_per_dab_blend(style, is_mask) {
            resolve_blend_code(style, self.document_color)
        } else {
            0
        };
        let (mut grain_sharp, grain_lod) = sharp_grain_host(grain_view, style.grain_eligibility().sharp, grain_lod);
        grain_sharp[3] = (binned.dabs.len() * 2) as u32;
        let rule = if style.rendering.accumulation == BrushAccumulation::Uniform
            && (tip_modes != 0 || strip_mode != 0)
        {
            RULE_UNIFORM_OVER
        } else {
            rule_code(style.rendering.accumulation)
        };
        let uniform = AccumUniform {
            extent_rule_flags: [extent[0], extent[1], rule, accum_flags],
            grain_tile,
            grain_axes,
            grain_params: [grain_depth, grain_lod, grain_brightness, grain_contrast],
            blend_params: [blend_code, grain_mode, pitch, tip_modes],
            grain_sharp,
            contact_params: contact_uniform(style),
            tip_second_color,
        };
        let dab_bytes = [as_bytes(&binned.dabs), as_bytes(&binned.extras), as_bytes(&binned.second_tail)].concat();
        let dabs_buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("stamp dab stream"), contents: &dab_bytes, usage: wgpu::BufferUsages::STORAGE,
        });
        let uniform_buf = self.init_uniform("stamp accum uniform", &uniform);
        let pt_buf = paper_tooth.map(|(_, u)| self.init_uniform("stamp paper tooth uniform", &u));
        let tex_group = self.stamp_tex_group(
            "stamp accum textures", &self.pipelines.stamp.accum_tex_layout, &self.pipelines.stamp.accum_tex_paper_layout,
            [
                wgpu::BindingResource::TextureView(tip_view), wgpu::BindingResource::TextureView(grain_view),
                wgpu::BindingResource::Sampler(&self.sampler), wgpu::BindingResource::Sampler(self.grain_sampler_for(style)),
                uniform_buf.as_entire_binding(),
            ],
            paper_tooth.zip(pt_buf.as_ref()).map(|((v, _), b)| (v, b.as_entire_binding())),
        );
        let use_fast_color = allow_fast_color
            && tip_modes == 0
            && strip_mode == 0
            && paper_tooth.is_none()
            && storage == StorageMode::ColorSdr
            && !(style.ordered_stamp && style.selection.is_some())
            && (blend_code & 0xff) <= 1
            && (accum_flags & FLAG_MOVING_GRAIN) == 0
            && ((accum_flags & FLAG_HAS_GRAIN) == 0
                || (grain_mode == 0 && grain_brightness == 0.0 && grain_contrast == 0.0));
        let wg_y = match storage {
            StorageMode::Scalar => (binned.tile_size >> 4).pow(2),
            StorageMode::ColorSdr | StorageMode::ColorHdr16 | StorageMode::ColorF32 => {
                (binned.tile_size >> 4) * (binned.tile_size >> 3)
            }
            StorageMode::ReducedSingle => ((SLOT_SIDE / pitch) >> 4).pow(2),
            StorageMode::ReducedAnchor4 => ((SLOT_SIDE / pitch) >> 3).pow(2),
            StorageMode::ContactF32 | StorageMode::ContactMixed => {
                unreachable!("contact storage dispatches via dispatch_contact_slots")
            }
        };
        let variant = accum_variant(style, is_mask);
        let accum_pipeline = if edge_depth {
            &self.pipelines.stamp.accum_edge_depth
        } else if use_fast_color {
            &self.pipelines.stamp.accum_color_fast[variant]
        } else {
            self.pipelines.stamp.accum_pipeline_for(storage, variant, paper_tooth.is_some())
        };
        #[cfg(test)] crate::test_support::record_accum_variant(variant);
        #[cfg(test)] {
            let jobs: Vec<TileJob> = by_block.values().flatten().copied().collect();
            crate::test_support::record_stamp_job_pairs(encoder.submission(), &jobs, false);
            crate::test_support::record_stamp_dab_bytes(dab_bytes.len(), as_bytes(&binned.second_tail).len());
        }
        let max_wg = self.device.limits().max_compute_workgroups_per_dimension.max(1);
        let pass = encoder.compute_pass();
        pass.set_pipeline(accum_pipeline);
        pass.set_bind_group(1, &tex_group, &[]);
        pass.set_bind_group(2, sel_group, &[0]);
        for (block_idx, block_jobs) in by_block {
            let pool_buf = match custom {
                Some((pool, _)) => pool,
                None => self.stamp.work_buffer(storage, dst_preview, block_idx),
            };
            for range in dispatch_chunks(block_jobs.len(), max_wg) {
                let chunk = &block_jobs[range];
                let jobs_buf = init_buf(&self.device, "stamp tile jobs", chunk, wgpu::BufferUsages::STORAGE);
                let data_group = bindings::group(&self.device, "stamp accum data", &self.pipelines.stamp.accum_data_layout, [
                    pool_buf.as_entire_binding(), jobs_buf.as_entire_binding(), dabs_buf.as_entire_binding(),
                ]);
                pass.set_bind_group(0, &data_group, &[]);
                pass.dispatch_workgroups(chunk.len() as u32, wg_y, 1);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn dispatch_contact_slots(
        &self,
        encoder: &mut submission::CommandEncoder,
        style: &DabStyle,
        style_group: &wgpu::BindGroup,
        style_offset: u32,
        tex_group: &wgpu::BindGroup,
        selection_group: Option<&wgpu::BindGroup>,
        dabs_buf: &wgpu::Buffer,
        preview: bool,
        custom_pool: Option<&wgpu::Buffer>,
        by_block: &BTreeMap<u32, Vec<ContactSlotJob>>,
        wg_y: u32,
    ) {
        if by_block.is_empty() {
            return;
        }
        let target_group = selection_group.unwrap_or_else(|| self.paint_target_binding(style));
        let pipeline = self.pipelines.stamp.contact_accum_pipeline(style.copies() > 1, style.hard_contact());
        let max_wg = self.device.limits().max_compute_workgroups_per_dimension.max(1);
        let pass = encoder.compute_pass();
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, style_group, &[style_offset]);
        pass.set_bind_group(1, target_group, &[0]);
        pass.set_bind_group(3, tex_group, &[]);
        for (&block_idx, block_jobs) in by_block {
            let pool_buf = match custom_pool {
                Some(buf) => buf,
                None => self.stamp.work_buffer(StorageMode::ContactF32, preview, block_idx),
            };
            for range in dispatch_chunks(block_jobs.len(), max_wg) {
                let chunk = &block_jobs[range];
                let jobs_buf = init_buf(&self.device, "contact slot jobs", chunk, wgpu::BufferUsages::STORAGE);
                let data_group = bindings::group(
                    &self.device,
                    "contact accum data",
                    &self.pipelines.stamp.contact_accum_data_layout,
                    [pool_buf.as_entire_binding(), jobs_buf.as_entire_binding(), dabs_buf.as_entire_binding()],
                );
                pass.set_bind_group(2, &data_group, &[]);
                pass.dispatch_workgroups(chunk.len() as u32, wg_y, 1);
            }
        }
    }

    fn dispatch_contact_promote(
        &self,
        encoder: &mut submission::CommandEncoder,
        extent: [u32; 2],
        opacity: f32,
        perceptual: bool,
        custom_dst: Option<&wgpu::Buffer>,
        pages: &[ContactPromotePage],
    ) {
        if pages.is_empty() {
            return;
        }
        let max_wg = self.device.limits().max_compute_workgroups_per_dimension.max(1);
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("contact promote"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipelines.stamp.contact_promote);
        for item in pages {
            if item.jobs.is_empty() {
                continue;
            }
            let src_buf = self.stamp.pools[item.src_mode.index()]
                .as_ref()
                .expect("source contact pool exists")
                .buffer(item.src_block);
            let dst_buf = custom_dst.unwrap_or_else(|| {
                self.stamp.pools[StorageMode::ContactMixed.index()]
                    .as_ref()
                    .expect("destination contact mixed pool exists")
                    .buffer(item.dst_block)
            });
            let base = item.base_view.as_ref().unwrap_or(&self.empty_view);
            let base_u8 = item
                .base_view
                .as_ref()
                .is_some_and(|v| v.texture().format() == wgpu::TextureFormat::Rgba8Unorm);
            let flags = u32::from(item.base_view.is_some())
                | (u32::from(perceptual) << 1)
                | (u32::from(item.dense_dst) << 2)
                | (u32::from(item.src_mode.is_contact_mixed()) << 3)
                | (u32::from(base_u8) << 4);
            for range in dispatch_chunks(item.jobs.len(), max_wg) {
                let chunk = &item.jobs[range];
                let params = ContactPromoteParams {
                    pigment_opacity: [item.pigment[0], item.pigment[1], item.pigment[2], opacity],
                    page_origin_extent: [
                        item.page[0] * PAGE_SIZE,
                        item.page[1] * PAGE_SIZE,
                        extent[0],
                        extent[1],
                    ],
                    flags_count: [flags, chunk.len() as u32, 0, 0],
                };
                let params_buf = self.init_uniform("contact promote params", &params);
                let jobs_buf = init_buf(&self.device, "contact promote jobs", chunk, wgpu::BufferUsages::STORAGE);
                let group = bindings::group(
                    &self.device,
                    "contact promote",
                    &self.pipelines.stamp.contact_promote_layout,
                    [
                        params_buf.as_entire_binding(),
                        jobs_buf.as_entire_binding(),
                        src_buf.as_entire_binding(),
                        dst_buf.as_entire_binding(),
                        wgpu::BindingResource::TextureView(base),
                    ],
                );
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(chunk.len() as u32, 64, 1);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_contact_mixed_slots(
        &self,
        encoder: &mut submission::CommandEncoder,
        style: &DabStyle,
        style_group: &wgpu::BindGroup,
        style_offset: u32,
        tex_group: &wgpu::BindGroup,
        selection_group: Option<&wgpu::BindGroup>,
        dabs_buf: &wgpu::Buffer,
        preview: bool,
        custom_pool: Option<&wgpu::Buffer>,
        groups: &[(u32, Option<wgpu::TextureView>, Vec<ContactSlotJob>)],
        wg_y: u32,
    ) {
        if groups.is_empty() {
            return;
        }
        let target_group = selection_group.unwrap_or_else(|| self.paint_target_binding(style));
        let pipeline = self.pipelines.stamp.contact_accum_mixed_pipeline(style.copies() > 1, style.hard_contact());
        let max_wg = self.device.limits().max_compute_workgroups_per_dimension.max(1);
        let pass = encoder.compute_pass();
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, style_group, &[style_offset]);
        pass.set_bind_group(1, target_group, &[0]);
        pass.set_bind_group(3, tex_group, &[]);
        for (block_idx, base_view, block_jobs) in groups {
            if block_jobs.is_empty() {
                continue;
            }
            let pool_buf = match custom_pool {
                Some(buf) => buf,
                None => self.stamp.work_buffer(StorageMode::ContactMixed, preview, *block_idx),
            };
            let base = base_view.as_ref().unwrap_or(&self.empty_view);
            for range in dispatch_chunks(block_jobs.len(), max_wg) {
                let chunk = &block_jobs[range];
                let jobs_buf = init_buf(&self.device, "contact mixed slot jobs", chunk, wgpu::BufferUsages::STORAGE);
                let data_group = bindings::group(
                    &self.device,
                    "contact accum mixed data",
                    &self.pipelines.stamp.contact_accum_mixed_data_layout,
                    [
                        pool_buf.as_entire_binding(),
                        jobs_buf.as_entire_binding(),
                        dabs_buf.as_entire_binding(),
                        wgpu::BindingResource::TextureView(base),
                    ],
                );
                pass.set_bind_group(2, &data_group, &[]);
                pass.dispatch_workgroups(chunk.len() as u32, wg_y, 1);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn dispatch_contact_tip_pages(
        &mut self,
        encoder: &mut submission::CommandEncoder,
        style: &DabStyle,
        style_group: &wgpu::BindGroup,
        style_offset: u32,
        tex_group: Option<&wgpu::BindGroup>,
        selection_group: Option<&wgpu::BindGroup>,
        dabs_buf: &wgpu::Buffer,
        scratch_buf: &wgpu::Buffer,
        extent: [u32; 2],
        shift: u32,
        pages: &[ContactTipPage],
    ) -> Result<(), GpuRasterError> {
        if pages.is_empty() {
            return Ok(());
        }
        let owned_tex = match tex_group {
            Some(group) => group.clone(),
            None => {
                let tex_key = self.ensure_texture_set(style)?;
                self.texture_sets
                    .iter()
                    .find(|set| set.key == tex_key)
                    .expect("contact texture set prepared")
                    .bind_group
                    .clone()
            }
        };
        if selection_group.is_none() {
            self.prepare_target_selection(encoder, style, extent)?;
        }
        let shift = shift.min(8);
        let step = 1u32 << shift;
        let pitch = PAGE_SIZE >> shift;
        let chunk_side = pitch.min(SLOT_SIDE);
        let chunks = pitch / chunk_side;
        let dense_flags = CONTACT_JOB_DENSE | (shift << 8) | (pitch << 16);
        let mut jobs = Vec::new();
        for item in pages {
            let page_ox = item.page[0] * PAGE_SIZE;
            let page_oy = item.page[1] * PAGE_SIZE;
            let valid_rx = extent[0].saturating_sub(page_ox).min(PAGE_SIZE).div_ceil(step);
            let valid_ry = extent[1].saturating_sub(page_oy).min(PAGE_SIZE).div_ceil(step);
            let has_dabs = !item.local.is_empty() && !item.dabs.is_empty();
            let (rx0, ry0, rx1, ry1) = if has_dabs {
                (
                    item.local.min_x() >> shift,
                    item.local.min_y() >> shift,
                    item.local.max_x().div_ceil(step).min(valid_rx),
                    item.local.max_y().div_ceil(step).min(valid_ry),
                )
            } else {
                (0, 0, 0, 0)
            };
            for cy in 0..chunks {
                let chunk_y0 = cy * chunk_side;
                let clip_y0 = ry0.saturating_sub(chunk_y0).min(chunk_side);
                let clip_y1 = ry1.saturating_sub(chunk_y0).min(chunk_side);
                for cx in 0..chunks {
                    let chunk_x0 = cx * chunk_side;
                    let clip_x0 = rx0.saturating_sub(chunk_x0).min(chunk_side);
                    let clip_x1 = rx1.saturating_sub(chunk_x0).min(chunk_side);
                    let intersects = clip_x0 < clip_x1 && clip_y0 < clip_y1;
                    if !intersects && !item.fresh {
                        continue;
                    }
                    let (clip_min, clip_max, dab_start, dab_count) = if intersects {
                        (
                            clip_x0 | (clip_y0 << 16),
                            clip_x1 | (clip_y1 << 16),
                            item.dabs.start,
                            item.dabs.len() as u32,
                        )
                    } else {
                        (0, 0, 0, 0)
                    };
                    jobs.push(ContactSlotJob {
                        origin_x: page_ox + (chunk_x0 << shift),
                        origin_y: page_oy + (chunk_y0 << shift),
                        slot_idx: item.offset_floats + chunk_y0 * pitch + chunk_x0,
                        flags: dense_flags | if item.fresh { CONTACT_JOB_FRESH } else { 0 },
                        clip_min,
                        clip_max,
                        dab_start,
                        dab_count,
                    });
                }
            }
        }
        if jobs.is_empty() {
            return Ok(());
        }
        let mut by_block = BTreeMap::new();
        by_block.insert(0, jobs);
        let grid = chunk_side.max(8) >> 3;
        self.dispatch_contact_slots(
            encoder,
            style,
            style_group,
            style_offset,
            &owned_tex,
            selection_group,
            dabs_buf,
            false,
            Some(scratch_buf),
            &by_block,
            grid * grid,
        );
        Ok(())
    }

    fn collect_seed_page_views_for_pages(
        &mut self, target: SourceTarget, pages: &BTreeSet<[u32; 2]>, receipt: &submission::Submission,
    ) -> Result<IdMap<[u32; 2], Option<wgpu::TextureView>>, GpuRasterError> {
        let mut views = IdMap::default();
        let plane = layer_core::raster::RasterPlane::Color;
        for &page in pages {
            let view = self.paint_layers.iter().find(|l| l.id == target)
                .and_then(|l| l.pages.at(page))
                .and_then(|p| self.read_color_page(target, p, false, Some(receipt)).ok())
                .map(|read| read.value().view.clone());
            if view.is_none()
                && self.raster.is_some()
                && !self.raster_intent(target, plane, page).ok()
                    .is_some_and(|i| self.empty_page(target, plane, page, i.version()))
            {
                return Err(GpuRasterError::NotReady);
            }
            views.insert(page, view);
        }
        Ok(views)
    }

    fn collect_seed_page_views(
        &mut self, target: SourceTarget, coords: &[[u32; 2]], receipt: &submission::Submission,
    ) -> Result<IdMap<[u32; 2], Option<wgpu::TextureView>>, GpuRasterError> {
        let pages: BTreeSet<[u32; 2]> = coords.iter().map(|c| [c[0] / 4, c[1] / 4]).collect();
        self.collect_seed_page_views_for_pages(target, &pages, receipt)
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_seed_color_slots(
        &self, encoder: &mut submission::CommandEncoder, storage: StorageMode, dst_preview: bool, seed_mode: u32,
        page_views: &IdMap<[u32; 2], Option<wgpu::TextureView>>, seeded_by_page: IdMap<[u32; 2], (u32, Vec<[u32; 4]>)>,
        clear_empty: &mut Vec<(Option<SlotRef>, SlotRef)>,
    ) {
        let mut page_seeds = Vec::new();
        for (page, (block, entries)) in seeded_by_page {
            if let Some(Some(base_view)) = page_views.get(&page) {
                page_seeds.push((block, base_view.clone(), page, entries));
            } else {
                clear_empty.extend(entries.into_iter().map(|e| (None, SlotRef { block, slot: e[2] })));
            }
        }
        if page_seeds.is_empty() { return; }
        let limits = self.device.limits();
        let mut u_arena = PackedArena::new(limits.min_uniform_buffer_offset_alignment);
        let mut s_arena = PackedArena::new(limits.min_storage_buffer_offset_alignment);
        let seed_slices: Vec<_> = page_seeds.iter().map(|(block, base_view, page, entries)| (
            *block, base_view, entries.len() as u32,
            u_arena.push_pod(&[[page[0], page[1], entries.len() as u32, seed_mode]]), s_arena.push_pod(entries),
        )).collect();
        let params_buf = u_arena.into_buffer(&self.device, "stamp seed params", wgpu::BufferUsages::UNIFORM);
        let slots_buf = s_arena.into_buffer(&self.device, "stamp seed slots", wgpu::BufferUsages::STORAGE);
        let pass = encoder.compute_pass();
        pass.set_pipeline(&self.pipelines.stamp.wet_seed[usize::from(storage == StorageMode::ColorF32)]);
        for (block, base_view, count, p, s) in seed_slices {
            let pool_buf = self.stamp.work_buffer(storage, dst_preview, block);
            let bind = |buffer, (offset, size)| wgpu::BindingResource::Buffer(
                wgpu::BufferBinding { buffer, offset, size: Some(size) },
            );
            let bg = bindings::group(&self.device, "stamp seed", &self.pipelines.stamp.wet_seed_layout, [
                pool_buf.as_entire_binding(), bind(&params_buf, p), bind(&slots_buf, s),
                wgpu::BindingResource::TextureView(base_view),
            ]);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(8, 8, count);
        }
    }

    fn dispatch_slot_ops(
        &mut self,
        encoder: &mut submission::CommandEncoder,
        storage: StorageMode,
        dst_preview: bool,
        pairs: &[(Option<SlotRef>, SlotRef)],
    ) {
        if pairs.is_empty() {
            return;
        }
        let dummy = self.stamp.dummy_copy_src_buf(&self.device);
        let stride_words = (storage.slot_bytes() / 16) as u32;
        let mut grouped: BTreeMap<(Option<u32>, u32), Vec<[u32; 2]>> = BTreeMap::new();
        for &(src, dst) in pairs {
            grouped
                .entry((src.map(|s| s.block), dst.block))
                .or_default()
                .push([src.map_or(u32::MAX, |s| s.slot), dst.slot]);
        }
        let mut dispatches = Vec::with_capacity(grouped.len());
        for ((src_block, dst_block), block_pairs) in grouped {
            let dst_buf = self.stamp.work_buffer(storage, dst_preview, dst_block).clone();
            let src_buf = src_block
                .and_then(|b| self.stamp.pools[storage.index()].as_ref().map(|p| p.buffer(b).clone()))
                .unwrap_or_else(|| dummy.clone());
            let copy_params = CopyParams { stride_words, pair_count: block_pairs.len() as u32, pad0: 0, pad1: 0 };
            let params_buf = self.init_uniform("stamp copy params", &copy_params);
            let pairs_buf = init_buf(&self.device, "stamp copy pairs", &block_pairs, wgpu::BufferUsages::STORAGE);
            let group = bindings::group(&self.device, "stamp copy slots", &self.pipelines.stamp.copy_slots_layout, [
                params_buf.as_entire_binding(), pairs_buf.as_entire_binding(), src_buf.as_entire_binding(), dst_buf.as_entire_binding(),
            ]);
            dispatches.push((group, block_pairs.len() as u32));
        }
        let pass = encoder.compute_pass();
        pass.set_pipeline(&self.pipelines.stamp.copy_slots);
        for (group, count) in dispatches {
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(stride_words.div_ceil(64), count, 1);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_display_preview_batch(
        &mut self,
        encoder: &mut submission::CommandEncoder,
        batch: &layer_render::DabBatch,
        slice: &[Dab],
        display_shift: u32,
        grain_view: wgpu::TextureView,
        grain_extent: [u32; 2],
        paper_grain: paper::Grain,
        relief: f32,
        strip_mode: u32,
        tip: &TipSource,
    ) -> Result<PixelRect, GpuRasterError> {
        let space = self.device.working_space();
        let (extent, is_mask, storage, grain_axes, grain_depth) = {
            let active = self.stamp.active.as_ref().unwrap();
            (
                active.extent,
                active.is_mask,
                active.storage,
                active.grain_axes,
                active.grain_depth,
            )
        };
        let display_extent = [
            extent[0].div_ceil(1u32 << display_shift),
            extent[1].div_ceil(1u32 << display_shift),
        ];
        let (display_grain_tile, _, display_grain_lod) = stroke_grain_transform_shifted(
            &batch.style,
            paper_grain,
            grain_extent,
            Some(batch.style.grain_seed.unwrap_or(batch.stroke_id.0)),
            display_shift,
        );
        let hairlined = hairlines(slice, &batch.style, display_shift);
        let binned = bin_dabs_shifted(
            &batch.style,
            &hairlined,
            display_extent,
            tip.metrics_with_strip(strip_mode),
            space,
            storage,
            relief,
            display_grain_tile,
            grain_axes,
            grain_extent,
            None,
            display_shift,
            None,
            0,
            None,
            None,
        );
        if binned.sub_tiles.is_empty() {
            if self.stamp.active.as_ref().is_some_and(|a| {
                a.committed_slots.is_empty()
                    && a.preview_slots.is_empty()
                    && a.display_preview_slots.is_empty()
            }) {
                self.stamp.active = None;
            }
            return Ok(PixelRect::EMPTY);
        }

        let missing_coords: Vec<[u32; 2]> = {
            let active = self.stamp.active.as_ref().unwrap();
            binned
                .touched_slots
                .iter()
                .copied()
                .filter(|coord| !active.display_preview_slots.contains_key(coord))
                .collect()
        };
        let Some(allocated_slots) =
            self.stamp
                .try_alloc_preview_slots(&self.device, encoder, storage, missing_coords.len())
        else {
            if self.stamp.active.as_ref().is_some_and(|a| {
                a.committed_slots.is_empty()
                    && a.preview_slots.is_empty()
                    && a.display_preview_slots.is_empty()
            }) {
                self.stamp.active = None;
            }
            return Ok(PixelRect::EMPTY);
        };
        let active = self.stamp.active.as_mut().unwrap();

        let mut slot_fresh: IdMap<[u32; 2], (SlotRef, bool)> = IdMap::default();
        for &slot_coord in &binned.touched_slots {
            if let Some(&existing) = active.display_preview_slots.get(&slot_coord) {
                slot_fresh.insert(slot_coord, (SlotRef { block: 0, slot: existing }, false));
            }
        }
        let mut clear_pairs: Vec<(Option<SlotRef>, SlotRef)> = Vec::with_capacity(missing_coords.len());
        for (slot_coord, slot) in missing_coords.into_iter().zip(allocated_slots) {
            let sr = SlotRef { block: 0, slot };
            clear_pairs.push((None, sr));
            slot_fresh.insert(slot_coord, (sr, true));
            active.display_preview_slots.insert(slot_coord, slot);
        }
        active.display_preview_shift = display_shift;

        let step = (1u32 << display_shift) as f32;
        let pt_source = self.stamp.active.as_ref().unwrap().paper_tooth.clone();
        let pt = paper_tooth_binding(&pt_source, &batch.style, [step, step, 0.0, 0.0]);
        self.dispatch_slot_ops(encoder, storage, true, &clear_pairs);
        self.dispatch_binned_accum(
            encoder, storage, true, &batch.style, is_mask, display_extent, display_grain_tile,
            grain_axes, grain_depth, display_grain_lod, &grain_view, &tip.view, (tip.slot_modes, strip_mode), 0, &binned,
            &slot_fresh, pt, None, false,
        );

        let mut batch_page_rects: IdMap<[u32; 2], PixelRect> = IdMap::default();
        let mut batch_page_slots: IdMap<[u32; 2], u16> = IdMap::default();
        let mut damage = PixelRect::EMPTY;
        for dab in hairlined.iter() {
            if let Some((min_x, min_y, max_x, max_y)) =
                layer_render::stamp_dab_pixel_bounds_for_style(dab, &batch.style, display_extent, display_shift)
            {
                let rect = PixelRect::new(
                    (min_x << display_shift).min(extent[0]),
                    (min_y << display_shift).min(extent[1]),
                    (max_x << display_shift).min(extent[0]),
                    (max_y << display_shift).min(extent[1]),
                );
                damage = damage.union(rect);
                record_rect_pages(&mut batch_page_rects, rect);
                record_rect_page_slots(&mut batch_page_slots, rect);
            }
        }
        let batch_pages: BTreeSet<[u32; 2]> = batch_page_rects.keys().copied().collect();
        let generation = self.stamp.bump_generation();
        let receipt = encoder.submission();
        if let Some(active) = self.stamp.active.as_mut() {
            active.record_batch_pages(true, &batch_pages, &batch_page_rects, &batch_page_slots, damage, generation, receipt);
        }
        self.stamp.note_frame_page_damage(batch.target, &batch_page_rects);
        self.stamp.note_frame_page_slots(batch.target, &batch_page_slots);
        Ok(damage)
    }

    #[allow(clippy::too_many_arguments)]
    fn preflight_second_slots(
        style: &DabStyle, second: &layer_render::SecondBrushStyle, raw_slice: &[Dab], extent: [u32; 2],
        fallback_rgb: [f32; 3], space: layer_core::color::RgbSpace, is_mask: bool, active: Option<&StrokeResources>,
    ) -> (usize, usize) {
        let (second_style, pigment_ctx) = (second_accum_style(style, second), SecondPigmentContext::from_parent(style, fallback_rgb, space, is_mask));
        let (sx_max, sy_max, mut second_slots, mut differing) = (extent[0].div_ceil(SLOT_SIDE), extent[1].div_ceil(SLOT_SIDE), BTreeSet::new(), BTreeSet::new());
        for hit in raw_slice.iter().filter(|d| d.is_second_tip()) {
            let dab = hairline(second_hit_dab(hit), &second_style, 0);
            if !dab_is_fed(second_style.rendering.accumulation, &dab) { continue; }
            if let Some((x0, y0, x1, y1)) = layer_render::stamp_dab_pixel_bounds_for_style(&dab, &second_style, extent, 0) {
                let diff = pigment_ctx.is_some_and(|ctx| ctx.differs(&dab));
                for sy in y0 / SLOT_SIDE..y1.div_ceil(SLOT_SIDE).min(sy_max) {
                    for sx in x0 / SLOT_SIDE..x1.div_ceil(SLOT_SIDE).min(sx_max) { second_slots.insert([sx, sy]); if diff { differing.insert([sx, sy]); } }
                }
            }
        }
        let fin = usize::from(second_may_need_finish(&second_style));
        let scalar = active.map_or_else(|| second_slots.len() * (1 + fin), |a| second_slots.iter().filter(|c| !a.preview_fields[SECOND_HITS].contains_key(*c)).count() + fin * second_slots.iter().filter(|c| !a.preview_fields[SECOND_FINISHED].contains_key(*c)).count());
        let pigment = pigment_ctx.map_or(0, |_| expand_second_pigment_missing(active.and_then(|a| a.second_pigment.as_ref()), differing, second_slots, true).len());
        (scalar, pigment)
    }
    fn preflight_preview_room(&mut self, demand: &[(StorageMode, usize)], existing: &[usize; StorageMode::COUNT], packed_primary_only: bool, dab_count: usize, reclaim: bool) -> StampPreviewPreflight {
        let mut missing = [0usize; StorageMode::COUNT];
        for &(mode, count) in demand { missing[mode.index()] = missing[mode.index()].saturating_add(count); }
        let f32_i = StorageMode::ColorF32.index();
        if StorageMode::ALL.into_iter().any(|m| { let t = existing[m.index()].saturating_add(missing[m.index()]); t > 0 && t as u32 > preview_max_slots(&self.device, m).max(1) })
            || (missing[f32_i] > 0 && !preview_request_fits(StorageMode::ColorF32, existing[f32_i].saturating_add(missing[f32_i]), packed_primary_only, dab_count))
        { return StampPreviewPreflight::Refused; }
        if self.stamp.can_alloc_preview_modes(&self.device, demand, reclaim) { self.stamp.approved_preview = missing; return StampPreviewPreflight::Ready; }
        let needed_bytes = StorageMode::ALL.into_iter().fold(0u64, |sum, mode| {
            let count = missing[mode.index()];
            if count == 0 { return sum; }
            sum.saturating_add(match self.stamp.preview_pools[mode.index()].as_mut() { Some(pool) if !reclaim => pool.growth_bytes(count), _ => u64::from(preview_initial_cap(&self.device, mode, count)) * mode.slot_bytes() })
        });
        if self.stamp.preview_tier.headroom(residency::Class::Visible) < needed_bytes { StampPreviewPreflight::Refused } else { StampPreviewPreflight::Deferred }
    }

    pub(crate) fn preflight_stamp_preview(
        &mut self,
        batch: &layer_render::DabBatch,
        dabs: &[Dab],
        view: layer_render::ViewState,
    ) -> StampPreviewPreflight {
        self.stamp.clear_approved_preview();
        if self.stamp.merging.is_some() {
            return StampPreviewPreflight::Deferred;
        }
        if !batch.stroke_start {
            let Some(active) = self.stamp.active.as_ref().filter(|a| a.target == batch.target && a.stroke_id == batch.stroke_id) else {
                return StampPreviewPreflight::Deferred;
            };
            let (extent, is_mask, space) = (self.target_extent(batch.target), matches!(batch.target, SourceTarget::Coverage(_)), self.device.working_space());
            let raw_slice = if self.live_edit_frame.is_some() { dabs } else {
                let start = batch.first_dab as usize;
                let Some(slice) = dabs.get(start..start.saturating_add(batch.dab_count as usize)) else { return StampPreviewPreflight::Refused; };
                slice
            };
            let active_dabs = binning::filter_active_dabs(&batch.style, raw_slice, extent);
            let (target_storage, promote) = if active.committed_slots.is_empty() || active_dabs.is_empty() { (active.storage, false) } else {
                let (mode, prom) = self.stamp.required_storage(batch.target, batch.stroke_id, &batch.style, &active_dabs, is_mask, space, self.document_color.depth);
                if active.storage.is_reduced() && mode == StorageMode::Scalar { (active.storage, false) } else { (mode, prom) }
            };
            let aux_blocked = !batch.style.stamp_wet_mix() && !batch.stroke_id.is_transient()
                && target_storage != StorageMode::Scalar
                && (wet_edge(&batch.style, is_mask) || second_field(&batch.style, is_mask).is_some());
            if promote || aux_blocked || active.preview_dabs_require_promotion(&batch.style, raw_slice, extent, target_storage) { return StampPreviewPreflight::Refused; }
            let p_coords = preview_slot_coords(&active_dabs, &batch.style, extent, active.display_preview_shift);
            let p_map = if active.display_preview_shift > 0 { &active.display_preview_slots } else { &active.preview_slots };
            let p_missing = p_coords.iter().filter(|c| !p_map.contains_key(*c)).count();
            let e_missing = if wet_edge(&batch.style, is_mask) {
                (if active.display_preview_shift > 0 { preview_slot_coords(&active_dabs, &batch.style, extent, 0) } else { p_coords.clone() }).iter().filter(|c| !active.preview_fields[EDGE_DEPTH].contains_key(*c)).count()
            } else { 0 };
            let w_missing = usize::from(batch.style.stamp_wet_mix() && !is_mask) * p_coords.iter().filter(|c| !active.preview_fields[WET_AMOUNT].contains_key(*c)).count();
            let (s_missing, pig_missing) = second_field(&batch.style, is_mask).map_or((0, 0), |sec| Self::preflight_second_slots(&active.style, sec, raw_slice, extent, active.constant_rgb, space, is_mask, Some(active)));
            let (mut existing, ex_pig) = ([0usize; StorageMode::COUNT], active.second_pigment.as_ref().map_or(0, |p| p.preview.len()));
            existing[active.storage.index()] += active.preview_slots.len() + active.display_preview_slots.len();
            existing[StorageMode::Scalar.index()] += field_slot_count(&active.preview_fields);
            existing[StorageMode::ColorF32.index()] += ex_pig;
            let packed = batch.style.stamp_direct_feedback(is_mask) && !batch.style.stamp_direct_separate();
            return self.preflight_preview_room(&[(target_storage, p_missing), (StorageMode::Scalar, e_missing + w_missing + s_missing), (StorageMode::ColorF32, pig_missing)], &existing, packed && ex_pig + pig_missing == 0, raw_slice.len(), false);
        }
        if !self.frame_pace.allow_stamp_preview() {
            return StampPreviewPreflight::Deferred;
        }
        if self.stamp.active.as_ref().is_some_and(|active| {
            !active.committed_slots.is_empty()
                || field_slot_count(&active.fields) > 0
                || active.wet_mix.as_ref().is_some_and(|w| !w.preview && w.initialized)
        }) {
            return StampPreviewPreflight::Deferred;
        }
        let is_mask = matches!(batch.target, SourceTarget::Coverage(_));
        let extent = self.target_extent(batch.target);
        if extent[0] == 0 || extent[1] == 0 {
            return StampPreviewPreflight::Ready;
        }
        let raw_slice = if self.live_edit_frame.is_some() {
            dabs
        } else {
            let start = batch.first_dab as usize;
            let Some(slice) = dabs.get(start..start.saturating_add(batch.dab_count as usize)) else {
                return StampPreviewPreflight::Refused;
            };
            slice
        };
        let active_dabs = binning::filter_active_dabs(&batch.style, raw_slice, extent);
        let has_second_hits =
            second_field(&batch.style, is_mask).is_some() && raw_slice.iter().any(|d| d.is_second_tip());
        if active_dabs.is_empty() && !has_second_hits {
            return StampPreviewPreflight::Ready;
        }
        let Ok(tip) = resolve_tip_source(self, &batch.style) else {
            return StampPreviewPreflight::Deferred;
        };
        let _ = self.prepare_paper(&batch.style, crate::startup::BRUSH);
        let Ok((_, _, _, relief, grain_identity, _, _)) = resolve_grain_source(self, &batch.style) else {
            return StampPreviewPreflight::Deferred;
        };
        if resolve_paper_tooth_source(self, &batch.style).is_err() {
            return StampPreviewPreflight::Deferred;
        }
        let doc_depth = self.document_color.depth;
        let is_float = doc_depth.is_float();
        let half = draws_half_pages(doc_depth, is_mask);
        let space = self.device.working_space();
        let grain_depth = batch
            .style
            .grain
            .as_ref()
            .map_or(0.0, |g| (g.depth * relief).clamp(0.0, 1.0));
        let constant_rgb = first_fed_rgb(&batch.style, &active_dabs, space).unwrap_or([0.0; 3]);
        let (planned_storage, is_reduced) = if self.live_edit_frame.is_none()
            && let Some(cert) = qualify::try_initial_reduced(
                &batch.style, &active_dabs, &tip, grain_identity, extent, space, is_mask,
                is_float, grain_depth, relief, constant_rgb,
            )
        {
            (cert.plan.mode, true)
        } else {
            (classify_storage(&batch.style, &active_dabs, is_mask, space, doc_depth), false)
        };
        let wet_mix = batch.style.stamp_wet_mix() && !is_mask;
        let paper = batch.style.grain_eligibility().paper_tooth;
        let variants = self.dispatched_accum_variants(&batch.style, is_mask);
        let edged = wet_edge(&batch.style, is_mask);
        if wet_mix {
            let (variant, spread) = wet_requirements(planned_storage, &batch.style);
            let wet_edged = wet_resolve_edged(&batch.style);
            if !self.pipelines.stamp.wet_stroke_ready(variant, spread, half, paper, wet_edged) {
                self.compilation.require(
                    self.pipelines.stamp.wet_stroke_pipelines(variant, spread, half, paper, wet_edged),
                    crate::startup::BRUSH,
                );
                return StampPreviewPreflight::Deferred;
            }
            if wet_second_view(self, &batch.style).is_err() {
                return StampPreviewPreflight::Deferred;
            }
        } else if !self.pipelines.stamp.preview_ready(planned_storage, variants, half, is_mask, paper) {
            self.compilation.require(
                std::iter::once(&self.pipelines.stamp.copy_slots)
                    .chain(self.pipelines.stamp.mode_pipelines_for(planned_storage, variants, half, is_mask, paper)),
                crate::startup::BRUSH,
            );
            return StampPreviewPreflight::Deferred;
        }
        if edged && !self.pipelines.stamp.edge_depth_pipelines().all(crate::Deferred::ready) {
            self.compilation.require(self.pipelines.stamp.edge_depth_pipelines(), crate::startup::BRUSH);
            return StampPreviewPreflight::Deferred;
        }
        let transient = batch.stroke_id.is_transient();
        let second = second_field(&batch.style, is_mask);
        if !wet_mix && !transient && planned_storage != StorageMode::Scalar && (edged || second.is_some()) {
            return StampPreviewPreflight::Refused;
        }
        let (second_needed, pigment_needed) = if let Some(second) = second {
            let second_style = second_accum_style(&batch.style, second);
            let route = style_resolve_route(&batch.style, is_mask);
            let second_paper = second_style.grain_eligibility().paper_tooth;
            let needs_finish = second_may_need_finish(&second_style);
            let second_variants = 1 << accum_variant(&second_style, false);
            if !self.pipelines.stamp.second_ready(planned_storage, second_variants, half, route, second_paper, needs_finish) {
                self.compilation.require(
                    self.pipelines.stamp.second_pipelines(planned_storage, second_variants, half, route, second_paper, needs_finish),
                    crate::startup::BRUSH,
                );
                return StampPreviewPreflight::Deferred;
            }
            if resolve_tip_source(self, &second_style).is_err()
                || resolve_grain_source(self, &second_style).is_err()
                || resolve_paper_tooth_source(self, &second_style).is_err()
            {
                return StampPreviewPreflight::Deferred;
            }
            Self::preflight_second_slots(&batch.style, second, raw_slice, extent, constant_rgb, space, is_mask, None)
        } else { (0, 0) };
        let display_shift = choose_preview_display_shift_for(
            view,
            &batch.style,
            &batch.style,
            &active_dabs,
            extent,
            planned_storage,
            is_mask,
            grain_depth,
            is_reduced,
            0,
            self.document_color,
            self.live_edit_frame.is_none(),
            preview_max_slots(&self.device, planned_storage).max(1),
        );
        let slot_count = preview_slot_count(&active_dabs, &batch.style, extent, display_shift);
        let packed = batch.style.stamp_direct_feedback(is_mask) && !batch.style.stamp_direct_separate();
        let fields = slot_count * (usize::from(wet_mix) + usize::from(edged)) + second_needed;
        let demand = [(planned_storage, slot_count), (StorageMode::Scalar, fields), (StorageMode::ColorF32, pigment_needed)];
        self.preflight_preview_room(&demand, &[0; StorageMode::COUNT], packed && pigment_needed == 0, raw_slice.len(), true)
    }

    pub(crate) fn stamp_dest_bytes(&self, is_mask: bool) -> u64 {
        u64::from(PAGE_SIZE).pow(2)
            * u64::from(
                (if is_mask { self.device.scalar_format() } else { self.device.working_format() })
                    .block_copy_size(None)
                    .unwrap()
            )
    }
    fn stamp_finish_base(&self, is_mask: bool) -> u64 {
        self.stamp_dest_bytes(is_mask).saturating_add(self.stamp_capture_minimum(is_mask).unwrap_or(0))
    }
    pub(crate) fn stamp_source_reserve_bytes(&self, target: SourceTarget, scene: Option<crate::SceneView<'_>>) -> u64 {
        let base = (!target.is_coverage()).then(|| scene.and_then(|s| s.paint_base(target)).or_else(|| self.tiled_sources.get(&target)));
        self.source_tiles.borrow().stamp_source_reserve_bytes(self.document_color(), target.is_coverage(), base.flatten())
    }
    pub(crate) fn stamp_finish_need(&self, target: SourceTarget, scene: Option<crate::SceneView<'_>>) -> u64 {
        self.stamp_finish_base(target.is_coverage()).saturating_add(self.stamp_source_reserve_bytes(target, scene))
    }
    fn take_finish_reserve(&mut self, target: SourceTarget) -> Option<residency::Reservation> {
        let need = self.stamp_finish_need(target, None); self.stamp_reservation.as_mut()?.1.split(need)
    }
    pub(crate) fn release_stamp_reservation(&mut self) {
        if let Some((_, reservation)) = self.stamp_reservation.take() { self.commit_raster_working(reservation); }
    }
    pub(crate) fn build_pooled_contact_plan(
        &self,
        packet: layer_render::FramePacket<'_>,
        plans: &[Vec<crate::brush_tiles::BrushTile>],
    ) -> Option<contact::PooledContactPlan> {
        let reset = packet.reset_layers || packet.document_extent != self.document_extent;
        let active_pages = self
            .stamp
            .active
            .as_ref()
            .filter(|a| {
                !reset
                    && a.style.pooled_contact
                    && !packet.restore_rasters.iter().any(|(t, _)| *t == a.target)
            })
            .map(|a| contact::ActiveContactPages {
                target: a.target,
                stroke_id: a.stroke_id,
                pigments: &a.page_pigments,
                mixed_blocks: &a.page_blocks[StorageMode::ContactMixed.index()],
            });
        contact::PooledContactPlan::build(packet, plans, self.device.working_space(), active_pages)
    }

    pub(crate) fn collect_pooled_mixed_base_pages(
        &self,
        packet: layer_render::FramePacket<'_>,
        runs: &[contact::PooledStrokeRun],
        required: &mut BTreeMap<SourceTarget, BTreeSet<[u32; 2]>>,
    ) {
        if runs.is_empty() {
            return;
        }
        let reset = packet.reset_layers || packet.document_extent != self.document_extent;
        let active = self
            .stamp
            .active
            .as_ref()
            .filter(|a| !reset && !packet.restore_rasters.iter().any(|(t, _)| *t == a.target));
        let mut active_consumed = false;
        for run in runs {
            let existing = (!active_consumed).then_some(active).flatten().filter(|a| {
                a.target == run.target && a.stroke_id == run.stroke_id && a.storage.is_contact()
            });
            for (&page, page_plan) in &run.pages {
                if !page_plan.mixed {
                    continue;
                }
                let promoting = existing
                    .is_some_and(|a| a.page_primary_mode(page) == Some(StorageMode::ContactF32));
                let has_unclaimed_slot = match existing {
                    Some(a) if !promoting => (0..16u32).any(|bit| {
                        (page_plan.slot_mask & (1u16 << bit)) != 0
                            && !a.committed_slots.contains_key(&[
                                page[0] * 4 + (bit & 3),
                                page[1] * 4 + (bit >> 2),
                            ])
                    }),
                    _ => true,
                };
                if promoting || run.opacity < 1.0 || has_unclaimed_slot {
                    required.entry(run.target).or_default().insert(page);
                }
            }
            if existing.is_some() && run.ends {
                active_consumed = true;
            }
        }
    }
    fn grow_contact_tip_scratch(
        &mut self,
        wanted: u64,
        min_page: u64,
        display_min: Option<residency::Reservation>,
    ) {
        if wanted == 0 || min_page == 0 {
            drop(display_min);
            self.stamp.clear_contact_tip_reservation();
            return;
        }
        if let Some(display_min) = display_min {
            let extra_avail = self.scene_tiers.display.headroom(residency::Class::Visible);
            let avail = min_page.saturating_add(extra_avail);
            let target = if avail >= wanted {
                wanted
            } else {
                ((avail / min_page) * min_page).max(min_page)
            };
            let extra = (target > min_page)
                .then(|| {
                    self.admit_display(
                        None,
                        residency::Class::Visible,
                        target - min_page,
                        crate::frame_demand::Allowance::Fresh,
                    )
                    .ok()
                })
                .flatten();
            let alloc_bytes = if extra.is_some() { target } else { min_page };
            drop(extra);
            drop(display_min);
            self.stamp
                .contact_tip_scratch
                .replace(&self.device, &self.stamp.preview_tier, alloc_bytes);
            self.stamp.resolve_staging.bindings.clear();
            self.stamp.contact_tip_scratch.set_reserved(true);
            return;
        }
        let current = self.stamp.contact_tip_scratch.capacity_bytes();
        if current < wanted {
            if self.scene_tiers.display.headroom(residency::Class::Visible) < wanted {
                self.stamp.release_idle_stamp_preview_pools();
            }
            let avail = self.scene_tiers.display.headroom(residency::Class::Visible);
            let target = if avail >= wanted {
                wanted
            } else {
                ((avail / min_page) * min_page).max(min_page)
            };
            if target > current
                && let Ok(reservation) = self.admit_display(
                    None,
                    residency::Class::Visible,
                    target,
                    crate::frame_demand::Allowance::Fresh,
                )
            {
                drop(reservation);
                self.stamp
                    .contact_tip_scratch
                    .replace(&self.device, &self.stamp.preview_tier, target);
                self.stamp.resolve_staging.bindings.clear();
            }
        }
        self.stamp.contact_tip_scratch.set_reserved(true);
    }

    pub(crate) fn reserve_stamp(
        &mut self,
        packet: layer_render::FramePacket<'_>,
        plans: &[Vec<crate::brush_tiles::BrushTile>],
    ) -> bool {
        let pooled = self.build_pooled_contact_plan(packet, plans);
        let reset = packet.reset_layers || packet.document_extent != self.document_extent;
        let (tip_wanted, tip_min_page) = pooled.as_ref().map_or((0, 0), |plan| {
            let active = self.stamp.active.as_ref().filter(|a| {
                !reset
                    && a.storage.is_contact()
                    && !packet.restore_rasters.iter().any(|(t, _)| *t == a.target)
            });
            plan.preview_scratch_demand(|target, stroke_id, page, pigment| {
                if let Some(run) = plan
                    .persistent_runs
                    .iter()
                    .rev()
                    .find(|r| r.target == target && r.stroke_id == stroke_id && !r.ends)
                    && let Some(pp) = run.pages.get(&page)
                {
                    if pp.mixed {
                        return true;
                    }
                    if pp.pigment.zip(pigment).is_some_and(|(a, b)| a != b) {
                        return true;
                    }
                }
                let Some(a) = active.filter(|a| a.target == target && a.stroke_id == stroke_id) else {
                    return false;
                };
                match a.page_primary_mode(page) {
                    Some(StorageMode::ContactMixed) => true,
                    Some(StorageMode::ContactF32) => {
                        let committed = a.page_pigments.get(&page).copied().unwrap_or(a.constant_rgb);
                        pigment.is_some_and(|rgb| rgb != committed)
                    }
                    _ => false,
                }
            })
        });
        let finish_need = packet
            .dab_batches
            .iter()
            .enumerate()
            .filter(|(idx, b)| {
                if b.kind != DabBatchKind::Persistent {
                    return false;
                }
                let stamp = crate::is_stamp_batch(b) && b.dab_count > 0;
                let contact = crate::is_pooled_contact_batch(b)
                    && pooled.as_ref().is_some_and(|p| p.batch_has_persistent_work(*idx));
                if !stamp && !contact {
                    return false;
                }
                reset
                    || (contact && packet.restore_rasters.iter().any(|(t, _)| *t == b.target))
                    || !self.stamp.active.as_ref().is_some_and(|a| {
                        a.target == b.target && a.stroke_id == b.stroke_id && a.finish_reserve.is_some()
                    })
            })
            .map(|(_, b)| self.stamp_finish_need(b.target, Some(packet.scene)))
            .max()
            .unwrap_or(0);
        let contact_bytes = pooled
            .as_ref()
            .filter(|p| p.has_persistent_work())
            .map_or(0, |plan| self.plan_contact_extra_bytes(packet, plan, finish_need));
        let bytes = self
            .plan_stamp_extra_bytes(packet)
            .saturating_add(contact_bytes)
            .saturating_add(finish_need);
        let tip_max_cap = contact::ContactTipScratch::max_bytes(&self.device);
        if tip_wanted > 0 && tip_min_page > tip_max_cap {
            self.release_stamp_reservation();
            let blocked = self
                .scene_tiers
                .display
                .wanting(residency::Class::Authored, tip_min_page);
            let blocked = self.hold_lane(blocked, crate::frame_demand::Allowance::Spent, None);
            self.note_restore_admission::<()>(&Err(blocked));
            self.stamp.contact_tip_scratch.set_reserved(false);
            return false;
        }
        let tip_wanted = if tip_wanted > 0 && tip_min_page > 0 {
            tip_wanted.clamp(tip_min_page, tip_max_cap)
        } else {
            0
        };
        let tip_current = self.stamp.contact_tip_scratch.capacity_bytes();
        let tip_min_need = if tip_wanted > 0 && tip_current < tip_min_page {
            tip_min_page
        } else {
            0
        };
        if bytes == 0 && tip_min_need == 0 {
            self.release_stamp_reservation();
            self.grow_contact_tip_scratch(tip_wanted, tip_min_page, None);
            return true;
        }
        let op = { let p = packet.operation(); if p.0 != 0 { p } else { self.live_edit_frame.map_or(StrokeId(0), |f| f.attempt) } };
        let need_raster = if bytes == 0 {
            self.release_stamp_reservation();
            false
        } else {
            if let Some((_, held)) = &mut self.stamp_reservation {
                drop(held.split(held.bytes().saturating_sub(bytes)));
            }
            self.stamp_reservation
                .as_ref()
                .is_none_or(|(id, held)| *id != op || held.bytes() < bytes)
        };
        let display_min = if need_raster || tip_min_need > 0 {
            if bytes > 0 {
                self.stamp_reservation = None;
            }
            self.retire_consumed_restore_dependencies();
            if tip_min_need > 0
                && self.scene_tiers.display.headroom(residency::Class::Visible) < tip_wanted
            {
                self.stamp.release_idle_stamp_preview_pools();
            }
            let admitted = self.admit_group(
                bytes,
                tip_min_need,
                crate::frame_demand::Allowance::Fresh,
            );
            self.note_restore_admission(&admitted);
            let Ok((display_min, raster_res)) = admitted else {
                self.stamp.contact_tip_scratch.set_reserved(false);
                return false;
            };
            if bytes > 0 {
                self.stamp_reservation = Some((op, raster_res));
            }
            (tip_min_need > 0).then_some(display_min)
        } else {
            None
        };
        self.grow_contact_tip_scratch(tip_wanted, tip_min_page, display_min);
        true
    }

    fn plan_pooled_contact_allocations(
        &mut self,
        active_valid: bool,
        restored_targets: &[(SourceTarget, layer_core::raster::RasterRevision)],
        plan: &contact::PooledContactPlan,
    ) -> contact::ContactPacketAllocPlan {
        const CONTACT_MODES: [StorageMode; 2] = [StorageMode::ContactF32, StorageMode::ContactMixed];
        self.stamp.reconcile_pools();
        let pools = CONTACT_MODES.map(|mode| {
            self.stamp.pools[mode.index()]
                .as_mut()
                .map_or_else(
                    || pool::PoolState {
                        mode,
                        max_slots: contact::contact_max_slots(&self.device, mode),
                        blocks: Vec::new(),
                    },
                    BlockPool::snapshot_state,
                )
        });
        let active = self.stamp.active.as_ref().filter(|a| {
            active_valid
                && a.storage.is_contact()
                && !restored_targets.iter().any(|(t, _)| *t == a.target)
        });
        let active_identity = active.map(|a| (a.target, a.stroke_id));
        contact::plan_contact_allocations(
            pools,
            &plan.persistent_runs,
            &plan.persistent_ops,
            active_identity,
            |page| {
                let a = active?;
                let mode = a.page_primary_mode(page)?;
                let block_idx = a.page_blocks[mode.index()].get(&page)?.0;
                let mut claimed = 0u16;
                for sy in 0..4u32 {
                    for sx in 0..4u32 {
                        if a.committed_slots
                            .contains_key(&[page[0] * 4 + sx, page[1] * 4 + sy])
                        {
                            claimed |= 1u16 << (sy * 4 + sx);
                        }
                    }
                }
                Some((mode, block_idx, claimed))
            },
        )
    }

    pub(crate) fn prepare_pooled_contact_blocks(
        &mut self,
        encoder: &mut submission::CommandEncoder,
    ) -> Result<u64, GpuRasterError> {
        const CONTACT_MODES: [StorageMode; 2] = [StorageMode::ContactF32, StorageMode::ContactMixed];
        let Some(plan) = self.pooled_contact_plan.take() else {
            return Ok(0);
        };
        if !plan.has_persistent_work() {
            self.pooled_contact_plan = Some(plan);
            return Ok(0);
        }
        let alloc_plan = self.plan_pooled_contact_allocations(true, &[], &plan);
        if alloc_plan.overflow {
            self.pooled_contact_plan = Some(plan);
            return Err(GpuRasterError::StrokeMemory);
        }
        let mut allocated_bytes = 0u64;
        for (mi, mode) in CONTACT_MODES.into_iter().enumerate() {
            let targets = &alloc_plan.modes[mi].block_targets;
            if targets.is_empty() {
                continue;
            }
            let mut pool = self.stamp.pools[mode.index()]
                .take()
                .unwrap_or_else(|| BlockPool::new(&self.device, &self.raster_tiers.paint, mode));
            let res = pool.prepare_planned_blocks(&self.device, encoder, targets, || {
                self.stamp.release_idle_preview_pools();
            });
            self.stamp.pools[mode.index()] = Some(pool);
            allocated_bytes = allocated_bytes.saturating_add(res?);
        }
        debug_assert_eq!(allocated_bytes, alloc_plan.extra_bytes());
        let mut plan = plan;
        plan.alloc_plan = Some(alloc_plan);
        self.pooled_contact_plan = Some(plan);
        Ok(allocated_bytes)
    }

    fn plan_contact_extra_bytes(
        &mut self,
        packet: layer_render::FramePacket<'_>,
        plan: &contact::PooledContactPlan,
        finish_need: u64,
    ) -> u64 {
        const CONTACT_MODES: [StorageMode; 2] = [StorageMode::ContactF32, StorageMode::ContactMixed];
        if !plan.has_persistent_work() {
            return 0;
        }
        let active_valid =
            !(packet.reset_layers || packet.document_extent != self.document_extent);
        let mut alloc = self.plan_pooled_contact_allocations(active_valid, packet.restore_rasters, plan);
        let total = alloc.extra_bytes();
        let has_extra_blocks = alloc
            .modes
            .iter()
            .any(|m| m.block_targets.iter().any(|&(idx, _)| idx > 0));
        let need_total = total.saturating_add(finish_need);
        let over_headroom = need_total > 0
            && self.raster_tiers.raster.headroom(residency::Class::Authored) < need_total;
        if (has_extra_blocks || over_headroom) && total < u64::MAX {
            self.stamp.release_idle_preview_pools();
            let mut released = false;
            for (idx, pool) in self.stamp.pools.iter_mut().enumerate() {
                let Some(pool) = pool.as_mut() else {
                    continue;
                };
                let keep_b0 = CONTACT_MODES.iter().enumerate().any(|(mi, m)| {
                    m.index() == idx
                        && alloc.modes[mi].mode_used
                        && !alloc.modes[mi].b0_grows_or_created
                });
                released |= if keep_b0 {
                    pool.release_idle_extra_blocks()
                } else {
                    pool.release_all_idle_blocks()
                };
            }
            if released {
                self.stamp.resolve_staging.bindings.clear();
                alloc = self.plan_pooled_contact_allocations(
                    active_valid,
                    packet.restore_rasters,
                    plan,
                );
            }
        }
        alloc.extra_bytes()
    }

    pub(crate) fn plan_stamp_extra_bytes(&mut self, packet: layer_render::FramePacket<'_>) -> u64 {
        let (space, reset) = (self.device.working_space(), packet.reset_layers || packet.document_extent != self.document_extent);
        let (mut need_slots, mut max_reserve, mut has_child_pigment) = (0u32, 0u32, false);
        for b in packet.dab_batches {
            if b.kind != DabBatchKind::Persistent || !crate::is_stamp_batch(b) || b.dab_count == 0 { continue; }
            let is_mask = b.target.is_coverage();
            let range = packet.dabs.get(b.first_dab as usize..b.first_dab.saturating_add(b.dab_count) as usize).unwrap_or_default();
            let (extent, pad) = (packet.scene.target_extent(b.target), layer_render::stamp_conservative_reduced_pad(&b.style, is_mask));
            let reserve = scalar_page_reserve(&b.style, is_mask, StorageMode::Scalar);
            max_reserve = max_reserve.max(reserve);
            let second = b.style.second_brush.is_some().then(|| second_field(&b.style, is_mask).map(|s| (s.join.paints_outside_main(), second_accum_style(&b.style, s)))).flatten();
            let (rule, mut pages, mut ux0, mut uy0, mut ux1, mut uy1) = (b.style.rendering.accumulation, 0u32, u32::MAX, u32::MAX, 0u32, 0u32);
            for &dab in range {
                let (d, s, p, child_color) = if !dab.is_second_tip() {
                    if !dab_is_fed(rule, &dab) { continue; }
                    (dab, &b.style, pad, false)
                } else if let Some((normal, ss)) = second.as_ref() {
                    let hit = second_hit_dab(&dab);
                    if !dab_is_fed(ss.rendering.accumulation, &hit) { continue; }
                    (hit, ss, 0, *normal && hit.live.has_colors)
                } else { continue; };
                if let Some((x0, y0, x1, y1)) = layer_render::stamp_dab_full_pixel_bounds(&hairline(d, s, 0), s, extent, 0) {
                    let (x0, y0, x1, y1) = (x0.saturating_sub(p), y0.saturating_sub(p), x1.saturating_add(p).min(extent[0]), y1.saturating_add(p).min(extent[1]));
                    if x0 < x1 && y0 < y1 {
                        has_child_pigment |= child_color;
                        pages = pages.saturating_add((x1.div_ceil(PAGE_SIZE) - x0 / PAGE_SIZE).saturating_mul(y1.div_ceil(PAGE_SIZE) - y0 / PAGE_SIZE));
                        ux0 = ux0.min(x0); uy0 = uy0.min(y0); ux1 = ux1.max(x1); uy1 = uy1.max(y1);
                    }
                }
            }
            if ux0 < ux1 && uy0 < uy1 {
                pages = pages.min((ux1.div_ceil(PAGE_SIZE) - ux0 / PAGE_SIZE).saturating_mul(uy1.div_ceil(PAGE_SIZE) - uy0 / PAGE_SIZE));
            }
            need_slots = need_slots.saturating_add(pages.saturating_mul(reserve));
        }
        if need_slots == 0 { return 0; }
        let (active_pages, mixed_active) = self
            .stamp
            .active
            .as_ref()
            .filter(|a| !a.storage.is_contact())
            .map_or((0u32, false), |a| {
                if a.mixed_primaries {
                    (a.page_blocks.iter().map(|m| m.len() as u32).fold(0u32, u32::saturating_add), true)
                } else {
                    (a.page_blocks[a.storage.index()].len() as u32, false)
                }
            });
        let bound = need_slots.saturating_add(active_pages.saturating_mul(max_reserve));
        let cold_max = SlotPool::max_slots_for(&self.device, StorageMode::ColorF32);
        if !mixed_active && !has_child_pigment && StorageMode::STAMP_MODES.iter().all(|&m| {
            self.stamp.pools[m.index()].as_ref().map_or(bound <= cold_max, |pool| {
                pool.first_reserved().saturating_add(bound) <= pool.block_max_slots()
            })
        }) {
            return 0;
        }
        self.stamp.reconcile_pools();
        let max_slots = StorageMode::ALL.map(|m| self.stamp.pools[m.index()].as_ref().map_or_else(|| SlotPool::max_slots_for(&self.device, m), BlockPool::block_max_slots));
        let mut rooms: [Vec<u32>; StorageMode::COUNT] = StorageMode::ALL.map(|m| self.stamp.pools[m.index()].as_mut().map_or_else(|| vec![max_slots[m.index()]], BlockPool::extra_rooms));
        let active = self.stamp.active.as_ref().filter(|a| !reset && !packet.restore_rasters.iter().any(|(t, _)| *t == a.target));
        struct StrokePages { target: SourceTarget, stroke_id: StrokeId, extent: [u32; 2], reduced: Option<StorageMode>, modes: [Option<(PageBits, u32, u32)>; StorageMode::COUNT], second_pigment: Option<(PageBits, u32)> }
        let (mut cur, mut total) = (None::<StrokePages>, 0u64);
        let flush = |cur: &mut Option<StrokePages>, rooms: &mut [Vec<u32>; StorageMode::COUNT], total: &mut u64| {
            let Some(st) = cur.take() else { return; };
            for (i, slot) in st.modes.into_iter().enumerate().chain(st.second_pigment.map(|(pb, init)| (StorageMode::ColorF32.index(), Some((pb, init, 16))))) {
                let Some((pb, init, res)) = slot else { continue; };
                let mut pages = pb.count().saturating_sub(init);
                if pages == 0 { continue; }
                let max = max_slots[i];
                if res > max { *total = u64::MAX; return; }
                for r in &mut rooms[i] {
                    let take = pages.min(*r / res);
                    *r -= take * res;
                    pages -= take;
                    if pages == 0 { break; }
                }
                if pages > 0 {
                    let per = max / res;
                    let extra = pages.div_ceil(per);
                    let rem = pages % per;
                    rooms[i].resize(rooms[i].len() + extra as usize, 0);
                    if rem != 0 { *rooms[i].last_mut().unwrap() = max - rem * res; }
                    *total = total.saturating_add(u64::from(extra) * u64::from(max) * StorageMode::ALL[i].slot_bytes());
                }
            }
        };
        let ensure = |st: &mut StrokePages, m: StorageMode, res: u32| {
            let i = m.index();
            let entry = st.modes[i].get_or_insert_with(|| {
                let mut pb = PageBits::new(st.extent);
                if let Some(a) = active.filter(|a| a.target == st.target && a.stroke_id == st.stroke_id) {
                    for &p in a.page_blocks[i].keys() { pb.mark_page(p); }
                }
                let init = pb.count();
                (pb, init, res)
            });
            entry.2 = entry.2.max(res);
        };
        let ensure_pigment = |st: &mut StrokePages| {
            st.second_pigment.get_or_insert_with(|| {
                let mut pb = PageBits::new(st.extent);
                if let Some(sp) = active.filter(|a| a.target == st.target && a.stroke_id == st.stroke_id).and_then(|a| a.second_pigment.as_ref()) { for &p in sp.page_blocks.keys() { pb.mark_page(p); } }
                let init = pb.count();
                (pb, init)
            });
        };
        let live_edit = self.live_edit_frame.is_some();
        let live_unclipped = self.live_edit_frame.is_none_or(|f| f.sub_range.is_none());
        self.stamp.walk_packet_batches(&packet, reset, space, self.document_color.depth, live_edit, None, |c| {
            if !c.continues { flush(&mut cur, &mut rooms, &mut total); }
            if c.dabs.is_empty() { if c.stroke_end { flush(&mut cur, &mut rooms, &mut total); } return; }
            let empty_active = c.empty_stroke || active.is_some_and(|a| a.target == c.batch.target && a.stroke_id == c.batch.stroke_id && a.committed_slots.is_empty());
            let st = cur.get_or_insert_with(|| StrokePages {
                target: c.batch.target, stroke_id: c.batch.stroke_id, extent: c.extent,
                reduced: if c.continues && !empty_active { c.prev_storage.filter(|m| m.is_reduced()) } else if !live_edit || live_unclipped { c.reduced } else { None },
                modes: std::array::from_fn(|_| None), second_pigment: None,
            });
            let (pm, s_idx) = (c.storage, StorageMode::Scalar.index());
            let (p_res, s_res) = (mode_page_reserve(&c.batch.style, c.is_mask, pm, pm), scalar_page_reserve(&c.batch.style, c.is_mask, pm));
            let partial_dry = dry_color_growth(&c.batch.style, c.is_mask)
                && pm.rank() > StorageMode::Scalar.rank();
            if c.has_primary {
                if let Some(rm) = st.reduced {
                    ensure(st, rm, 16);
                    ensure(st, pm, p_res);
                    if !partial_dry {
                        let src = st.modes[rm.index()].take().unwrap();
                        st.modes[pm.index()].as_mut().unwrap().0.or_from(&src.0);
                        st.modes[rm.index()] = Some(src);
                    }
                    if pm.rank() > StorageMode::Scalar.rank() { st.reduced = None; }
                }
                if c.promote && !partial_dry {
                    for prev in StorageMode::ALL {
                        if !c.resident_modes[prev.index()] || prev == pm || prev.is_reduced() {
                            continue;
                        }
                        ensure(st, prev, mode_page_reserve(&c.batch.style, c.is_mask, prev, prev));
                        ensure(st, pm, p_res);
                        let src = st.modes[prev.index()].take().unwrap();
                        st.modes[pm.index()].as_mut().unwrap().0.or_from(&src.0);
                        st.modes[prev.index()] = Some(src);
                    }
                }
                ensure(st, pm, p_res);
            }
            let aux_scalar = c.wet_mix || (c.edged && pm != StorageMode::Scalar);
            if c.has_primary && aux_scalar { ensure(st, StorageMode::Scalar, s_res); }
            let second_style = c.second.map(|sec| second_accum_style(&c.batch.style, sec));
            let pigment_ctx = SecondPigmentContext::from_parent(&c.batch.style, c.constant_rgb, space, c.is_mask);
            let (rule, pad) = (c.batch.style.rendering.accumulation, layer_render::stamp_conservative_reduced_pad(&c.batch.style, c.is_mask));
            for &dab in c.dabs {
                if !dab.is_second_tip() {
                    if !c.has_primary || !dab_is_fed(rule, &dab) { continue; }
                    st.modes[pm.index()].as_mut().unwrap().0.mark_dab(dab, &c.batch.style, c.extent, pad);
                    if aux_scalar { st.modes[s_idx].as_mut().unwrap().0.mark_dab(dab, &c.batch.style, c.extent, pad); }
                    if let Some(rm) = st.reduced { st.modes[rm.index()].as_mut().unwrap().0.mark_dab(dab, &c.batch.style, c.extent, pad); }
                } else if let Some(ss) = second_style.as_ref() {
                    let hit = second_hit_dab(&dab);
                    if !dab_is_fed(ss.rendering.accumulation, &hit) { continue; }
                    ensure(st, StorageMode::Scalar, s_res);
                    st.modes[s_idx].as_mut().unwrap().0.mark_dab(hit, ss, c.extent, 0);
                    if pigment_ctx.is_some_and(|ctx| ctx.differs(&hit)) { ensure_pigment(st); st.second_pigment.as_mut().unwrap().0.mark_dab(hit, ss, c.extent, 0); }
                }
            }
            if c.stroke_end { flush(&mut cur, &mut rooms, &mut total); }
        });
        flush(&mut cur, &mut rooms, &mut total);
        if total > 0 && total < u64::MAX {
            self.stamp.release_idle_preview_pools();
            let mut released = false;
            for pool in self.stamp.pools.iter_mut().flatten() { released |= pool.release_all_idle_blocks(); }
            if released { self.stamp.resolve_staging.bindings.clear(); }
        }
        total
    }

    pub(crate) fn encode_pooled_contact_batch(
        &mut self,
        encoder: &mut submission::CommandEncoder,
        batch_index: usize,
        batch: &layer_render::DabBatch,
        tiles: &[crate::brush_tiles::BrushTile],
    ) -> Result<PixelRect, GpuRasterError> {
        self.stamp.reconcile_pools();
        if self
            .pooled_contact_plan
            .as_ref()
            .is_some_and(|p| p.alloc_plan.is_none())
        {
            self.prepare_pooled_contact_blocks(encoder)?;
        }
        let extent = self.target_extent(batch.target);
        struct PlannedSlot {
            coord: [u32; 2],
            clip_min: u32,
            clip_max: u32,
            dab_start: u32,
            dab_count: u32,
            mixed: bool,
        }
        let mut planned = Vec::new();
        let mut batch_pages = BTreeSet::new();
        let mut mixed_pages = BTreeSet::new();
        let mut batch_page_rects: IdMap<[u32; 2], PixelRect> = IdMap::default();
        let mut batch_page_slots: IdMap<[u32; 2], u16> = IdMap::default();
        let mut page_pigments: Vec<([u32; 2], [f32; 3])> = Vec::new();
        let mut damage = PixelRect::EMPTY;
        let run_index;
        {
            let Some(plan) = self.pooled_contact_plan.as_ref() else {
                return Ok(PixelRect::EMPTY);
            };
            let Some(op) = plan.batch_op(batch_index) else {
                return Ok(PixelRect::EMPTY);
            };
            run_index = op.run_index;
            let run = &plan.persistent_runs[run_index];
            for tile in tiles {
                if tile.dabs.is_empty() {
                    continue;
                }
                let Some(page_plan) = run.pages.get(&tile.coordinate) else {
                    continue;
                };
                let Some((sx0, sy0, sx1, sy1)) = contact::tile_slot_bounds(tile.local) else {
                    continue;
                };
                let dab_start = tile.dabs.start;
                let dab_count = tile.dabs.len() as u32;
                let mut tile_mask = 0u16;
                let mut tile_rect = PixelRect::EMPTY;
                for sy in sy0..sy1 {
                    let slot_y0 = sy * SLOT_SIDE;
                    let coord_y = tile.coordinate[1] * 4 + sy;
                    let origin_y = coord_y * SLOT_SIDE;
                    let max_valid_y = extent[1].saturating_sub(origin_y).min(SLOT_SIDE);
                    let clip_y0 = tile.local.min_y().saturating_sub(slot_y0).min(SLOT_SIDE);
                    let clip_y1 = tile.local.max_y().saturating_sub(slot_y0).min(max_valid_y);
                    if clip_y0 >= clip_y1 {
                        continue;
                    }
                    for sx in sx0..sx1 {
                        let bit = 1u16 << (sy * 4 + sx);
                        if (page_plan.slot_mask & bit) == 0 {
                            continue;
                        }
                        let slot_x0 = sx * SLOT_SIDE;
                        let coord_x = tile.coordinate[0] * 4 + sx;
                        let origin_x = coord_x * SLOT_SIDE;
                        let max_valid_x = extent[0].saturating_sub(origin_x).min(SLOT_SIDE);
                        let clip_x0 = tile.local.min_x().saturating_sub(slot_x0).min(SLOT_SIDE);
                        let clip_x1 = tile.local.max_x().saturating_sub(slot_x0).min(max_valid_x);
                        if clip_x0 >= clip_x1 {
                            continue;
                        }
                        tile_mask |= bit;
                        tile_rect = tile_rect.union(PixelRect::new(
                            origin_x + clip_x0,
                            origin_y + clip_y0,
                            origin_x + clip_x1,
                            origin_y + clip_y1,
                        ));
                        planned.push(PlannedSlot {
                            coord: [coord_x, coord_y],
                            clip_min: clip_x0 | (clip_y0 << 16),
                            clip_max: clip_x1 | (clip_y1 << 16),
                            dab_start,
                            dab_count,
                            mixed: page_plan.mixed,
                        });
                    }
                }
                if tile_mask != 0 {
                    batch_pages.insert(tile.coordinate);
                    if page_plan.mixed {
                        mixed_pages.insert(tile.coordinate);
                    }
                    union_page_rect(&mut batch_page_rects, tile.coordinate, tile_rect);
                    *batch_page_slots.entry(tile.coordinate).or_insert(0) |= tile_mask;
                    if let Some(rgb) = page_plan.pigment {
                        page_pigments.push((tile.coordinate, rgb));
                    }
                    damage = damage.union(tile_rect);
                }
            }
        }
        if planned.is_empty() {
            return Ok(PixelRect::EMPTY);
        }
        let tex_key = self.ensure_texture_set(&batch.style)?;
        self.prepare_target_selection(encoder, &batch.style, extent)?;
        if batch.style.selection.is_some() {
            self.selection_clip.share_buffer();
        }
        let selection_bind_group = self.paint_target_binding(&batch.style).clone();
        let need_new = match &self.stamp.active {
            Some(active) => {
                active.target != batch.target
                    || active.stroke_id != batch.stroke_id
                    || !active.storage.is_contact()
            }
            None => true,
        };
        let mut promoting_pages = Vec::new();
        let mut missing_scalar = Vec::new();
        let mut fresh_scalar = BTreeSet::new();
        let mut missing_mixed = Vec::new();
        let mut fresh_mixed = BTreeSet::new();
        let mut base_pages = BTreeSet::new();
        {
            let existing = (!need_new).then_some(self.stamp.active.as_ref()).flatten();
            if let Some(active) = existing {
                for &page in &mixed_pages {
                    if active.page_primary_mode(page) == Some(StorageMode::ContactF32) {
                        promoting_pages.push(page);
                        base_pages.insert(page);
                    }
                }
            }
            let grouped = existing.map_or(batch.style.opacity, |a| a.style.opacity) < 1.0;
            for item in &planned {
                let page = slot_page(item.coord);
                let has_slot = existing.is_some_and(|a| a.committed_slots.contains_key(&item.coord));
                if item.mixed {
                    if !has_slot && fresh_mixed.insert(item.coord) {
                        missing_mixed.push(item.coord);
                        base_pages.insert(page);
                    }
                    if grouped {
                        base_pages.insert(page);
                    }
                } else if !has_slot && fresh_scalar.insert(item.coord) {
                    missing_scalar.push(item.coord);
                }
            }
        }
        let receipt = encoder.submission();
        let base_views = if base_pages.is_empty() {
            IdMap::default()
        } else {
            self.collect_seed_page_views_for_pages(batch.target, &base_pages, &receipt)?
        };

        self.stamp.record_frame_checkpoint(receipt.clone(), need_new);
        let first_rgb = page_pigments.first().map(|&(_, rgb)| rgb);
        if need_new {
            let finish_reserve = self.take_finish_reserve(batch.target);
            let generation = self.stamp.bump_generation();
            let constant_rgb = first_rgb
                .or_else(|| stroke_fallback_rgb(&batch.style, self.device.working_space()))
                .unwrap_or([0.0; 3]);
            self.stamp.active = Some(StrokeResources::new(
                batch.target,
                batch.stroke_id,
                generation,
                extent,
                false,
                0.0,
                batch.style.clone(),
                StorageMode::ContactF32,
                constant_rgb,
                self.empty_paper_view.clone(),
                selection_bind_group,
                finish_reserve,
            ));
        } else {
            if self.stamp.active.as_ref().is_some_and(|a| a.finish_reserve.is_none()) {
                let reserve = self.take_finish_reserve(batch.target);
                self.stamp.active.as_mut().unwrap().finish_reserve = reserve;
            }
            let active = self.stamp.active.as_mut().unwrap();
            active.selection_bind_group = selection_bind_group;
            if active.committed_slots.is_empty()
                && let Some(rgb) = first_rgb
            {
                active.constant_rgb = rgb;
            }
        }

        struct PendingPromotePage {
            page: [u32; 2],
            pigment: [f32; 3],
            src_block: u32,
            old_reserve: (u32, u32),
            old_entries: Vec<([u32; 2], SlotRef)>,
        }
        let mut pending_promotes = Vec::with_capacity(promoting_pages.len());
        let mut mixed_alloc_coords = Vec::new();
        let (stroke_opacity, stroke_perceptual) = {
            let active = self.stamp.active.as_ref().unwrap();
            for page in promoting_pages {
                let mut old_entries = Vec::new();
                for sy in 0..4u32 {
                    for sx in 0..4u32 {
                        let coord = [page[0] * 4 + sx, page[1] * 4 + sy];
                        if let Some(&old_ref) = active.committed_slots.get(&coord) {
                            old_entries.push((coord, old_ref));
                            mixed_alloc_coords.push(coord);
                        }
                    }
                }
                let old_reserve = active.page_blocks[StorageMode::ContactF32.index()][&page];
                let pigment = active.page_pigments.get(&page).copied().unwrap_or(active.constant_rgb);
                pending_promotes.push(PendingPromotePage {
                    page,
                    pigment,
                    src_block: old_reserve.0,
                    old_reserve,
                    old_entries,
                });
            }
            (
                active.style.opacity.clamp(0.0, 1.0),
                active.style.blend_space == BlendSpace::Perceptual,
            )
        };
        let promote_slot_count = mixed_alloc_coords.len();
        mixed_alloc_coords.extend(missing_mixed.iter().copied());

        let allocated_scalar = self.alloc_planned_stamp_slots(
            encoder,
            StorageMode::ContactF32,
            &missing_scalar,
            contact::CONTACT_PAGE_RESERVE,
            run_index,
        )?;
        let allocated_mixed = self.alloc_planned_stamp_slots(
            encoder,
            StorageMode::ContactMixed,
            &mixed_alloc_coords,
            contact::CONTACT_PAGE_RESERVE,
            run_index,
        )?;
        let (promoted_slots, fresh_mixed_slots) = allocated_mixed.split_at(promote_slot_count);

        let mut promote_dispatches = Vec::with_capacity(pending_promotes.len());
        let mut retire_scalar_slots = Vec::with_capacity(promote_slot_count);
        let mut retire_scalar_reserves = Vec::with_capacity(pending_promotes.len());
        {
            let active = self.stamp.active.as_mut().unwrap();
            let mut cursor = 0usize;
            for pp in pending_promotes {
                let count = pp.old_entries.len();
                let new_slice = &promoted_slots[cursor..cursor + count];
                cursor += count;
                let dst_block = active.page_blocks[StorageMode::ContactMixed.index()][&pp.page].0;
                let mut jobs = Vec::with_capacity(count);
                for (&(coord, old_ref), &new_ref) in pp.old_entries.iter().zip(new_slice) {
                    jobs.push([
                        old_ref.slot,
                        new_ref.slot,
                        (coord[0] & 3) * SLOT_SIDE,
                        (coord[1] & 3) * SLOT_SIDE,
                    ]);
                    retire_scalar_slots.push(old_ref);
                    active.committed_slots.insert(coord, new_ref);
                }
                active.mixed_primaries = true;
                active.page_blocks[StorageMode::ContactF32.index()].remove(&pp.page);
                retire_scalar_reserves.push(pp.old_reserve);
                promote_dispatches.push(ContactPromotePage {
                    page: pp.page,
                    pigment: pp.pigment,
                    src_mode: StorageMode::ContactF32,
                    src_block: pp.src_block,
                    dst_block,
                    dense_dst: false,
                    base_view: base_views.get(&pp.page).cloned().flatten(),
                    jobs,
                });
            }
        }
        if !promote_dispatches.is_empty() {
            self.dispatch_contact_promote(
                encoder,
                extent,
                stroke_opacity,
                stroke_perceptual,
                None,
                &promote_dispatches,
            );
            if let Some(pool) = self.stamp.pools[StorageMode::ContactF32.index()].as_mut() {
                pool.retire_on_submit(receipt.clone(), &retire_scalar_slots, &retire_scalar_reserves);
            }
        }

        let generation = self.stamp.bump_generation();
        let mut scalar_by_block: BTreeMap<u32, Vec<ContactSlotJob>> = BTreeMap::new();
        let mut mixed_by_key: BTreeMap<(u32, Option<[u32; 2]>), Vec<ContactSlotJob>> = BTreeMap::new();
        {
            let active = self.stamp.active.as_mut().unwrap();
            for (coord, slot_ref) in missing_scalar.into_iter().zip(allocated_scalar) {
                active.committed_slots.insert(coord, slot_ref);
            }
            for (coord, &slot_ref) in missing_mixed.into_iter().zip(fresh_mixed_slots) {
                active.committed_slots.insert(coord, slot_ref);
            }
            if !mixed_pages.is_empty() {
                active.mixed_primaries = true;
            }
            let grouped = stroke_opacity < 1.0;
            for item in &planned {
                let slot_ref = active.committed_slots[&item.coord];
                if item.mixed {
                    let page = slot_page(item.coord);
                    let fresh = fresh_mixed.contains(&item.coord);
                    let has_base = (fresh || grouped)
                        && base_views.get(&page).is_some_and(Option::is_some);
                    let flags = if fresh { CONTACT_JOB_FRESH } else { 0 }
                        | if has_base { CONTACT_JOB_HAS_BASE } else { 0 };
                    mixed_by_key
                        .entry((slot_ref.block, has_base.then_some(page)))
                        .or_default()
                        .push(ContactSlotJob {
                            origin_x: item.coord[0] * SLOT_SIDE,
                            origin_y: item.coord[1] * SLOT_SIDE,
                            slot_idx: slot_ref.slot,
                            flags,
                            clip_min: item.clip_min,
                            clip_max: item.clip_max,
                            dab_start: item.dab_start,
                            dab_count: item.dab_count,
                        });
                } else {
                    let fresh = fresh_scalar.contains(&item.coord);
                    scalar_by_block.entry(slot_ref.block).or_default().push(ContactSlotJob {
                        origin_x: item.coord[0] * SLOT_SIDE,
                        origin_y: item.coord[1] * SLOT_SIDE,
                        slot_idx: slot_ref.slot,
                        flags: if fresh { CONTACT_JOB_FRESH } else { 0 },
                        clip_min: item.clip_min,
                        clip_max: item.clip_max,
                        dab_start: item.dab_start,
                        dab_count: item.dab_count,
                    });
                }
            }
            active.record_batch_pages(
                false,
                &batch_pages,
                &batch_page_rects,
                &batch_page_slots,
                damage,
                generation,
                receipt,
            );
        }
        for (page, rgb) in page_pigments {
            self.stamp.record_contact_page_pigment(page, rgb);
        }
        self.stamp.note_frame_page_damage(batch.target, &batch_page_rects);
        self.stamp.note_frame_page_slots(batch.target, &batch_page_slots);
        let style_offset = u64::try_from(batch_index)
            .ok()
            .and_then(|idx| idx.checked_mul(self.style_stride))
            .and_then(|off| u32::try_from(off).ok())
            .ok_or(GpuRasterError::SizeOverflow)?;
        let tex_group = self
            .texture_sets
            .iter()
            .find(|set| set.key == tex_key)
            .expect("contact texture set prepared")
            .bind_group
            .clone();
        if !scalar_by_block.is_empty() {
            self.dispatch_contact_slots(
                encoder,
                &batch.style,
                &self.style_bind_group,
                style_offset,
                &tex_group,
                None,
                &self.dab_buffer,
                false,
                None,
                &scalar_by_block,
                64,
            );
        }
        if !mixed_by_key.is_empty() {
            let mixed_groups: Vec<_> = mixed_by_key
                .into_iter()
                .map(|((block_idx, page), jobs)| {
                    let view = page.and_then(|p| base_views.get(&p).cloned().flatten());
                    (block_idx, view, jobs)
                })
                .collect();
            self.dispatch_contact_mixed_slots(
                encoder,
                &batch.style,
                &self.style_bind_group,
                style_offset,
                &tex_group,
                None,
                &self.dab_buffer,
                false,
                None,
                &mixed_groups,
                64,
            );
        }
        encoder.end_compute_pass();
        Ok(damage)
    }

    pub(crate) fn install_pooled_contact_preview(
        &mut self,
        encoder: &mut submission::CommandEncoder,
        target: SourceTarget,
        stroke_id: StrokeId,
        mut tail: contact::PooledContactTail,
    ) -> Result<PixelRect, GpuRasterError> {
        if self.stamp.merging.is_some() || tail.pages.is_empty() {
            return Ok(PixelRect::EMPTY);
        }
        let extent = self.target_extent(target);
        for batch in &mut tail.batches {
            let key = match self.ensure_texture_set(&batch.style) {
                Ok(key) => key,
                Err(err) if err.is_preparation_pending() => return Ok(PixelRect::EMPTY),
                Err(err) => return Err(err),
            };
            let tex_group = self
                .texture_sets
                .iter()
                .find(|set| set.key == key)
                .expect("contact texture set prepared")
                .bind_group
                .clone();
            let synth_batch = DabBatch {
                target,
                stroke_id,
                kind: DabBatchKind::Preview,
                stroke_start: batch.stroke_start,
                stroke_end: false,
                held_preview: false,
                first_dab: 0,
                dab_count: batch.base_dab_count,
                first_stroke_dab: 0,
                preview_end: batch.preview_end,
                style: batch.style.clone(),
                damage: layer_core::Rect::EMPTY,
            };
            let style_rec = crate::StyleGpu::brush(
                extent,
                &synth_batch,
                1,
                &self.device,
                self.paper_style(&batch.style),
            );
            let style_buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("contact tail style"),
                contents: crate::style_bytes(&style_rec),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let dabs_buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("contact tail dabs"),
                contents: crate::dab_bytes(&batch.dabs),
                usage: wgpu::BufferUsages::STORAGE,
            });
            batch.texture_group = Some(tex_group);
            batch.dabs_buffer = Some(dabs_buf);
            batch.style_group = Some(crate::create_style_bind_group(
                &self.device,
                &self.style_layout,
                &style_buf,
            ));
        }
        let style = tail.batches[0].style.clone();
        let need_new = self
            .stamp
            .active
            .as_ref()
            .is_none_or(|a| a.target != target || a.stroke_id != stroke_id);
        let selection_bind_group = if !need_new {
            self.stamp.active.as_ref().unwrap().selection_bind_group.clone()
        } else {
            if let Some(geometry) = &style.selection {
                if !(self.selection_clip.matches(extent, geometry)
                    && self.selection_clip.binding.is_some())
                {
                    match self.prepare_target_selection(encoder, &style, extent) {
                        Ok(()) => {}
                        Err(err) if err.is_preparation_pending() => return Ok(PixelRect::EMPTY),
                        Err(err) => return Err(err),
                    }
                }
                self.selection_clip.share_buffer();
            }
            self.paint_target_binding(&style).clone()
        };
        tail.selection_bind_group = Some(selection_bind_group.clone());
        let generation = self.stamp.bump_generation();
        let receipt = encoder.submission();
        self.stamp.record_frame_checkpoint(receipt.clone(), need_new);
        let tail_arc = Arc::new(tail);
        if need_new {
            let constant_rgb = tail_arc
                .page_pigments
                .values()
                .next()
                .copied()
                .unwrap_or([0.0; 3]);
            let mut stroke = StrokeResources::new(
                target,
                stroke_id,
                generation,
                extent,
                false,
                0.0,
                style,
                StorageMode::ContactF32,
                constant_rgb,
                self.empty_paper_view.clone(),
                selection_bind_group,
                None,
            );
            stroke.contact_tail = Some(tail_arc.clone());
            self.stamp.active = Some(stroke);
        } else if let Some(active) = self.stamp.active.as_mut() {
            active.contact_tail = Some(tail_arc.clone());
        }
        if let Some(active) = self.stamp.active.as_mut() {
            active.record_batch_pages(
                true,
                &tail_arc.pages,
                &tail_arc.page_rects,
                &tail_arc.page_slots,
                tail_arc.damage,
                generation,
                receipt,
            );
        }
        self.stamp.note_frame_page_damage(target, &tail_arc.page_rects);
        self.stamp.note_frame_page_slots(target, &tail_arc.page_slots);
        Ok(tail_arc.damage)
    }

    fn live_tile_grid(&self) -> Option<([u32; 4], u32)> {
        let live = self.live_edit_frame?;
        Some((live.sub_range.map_or([0, 0, u32::MAX, u32::MAX], |r| r.tile_clip), live.tile_size?))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_stamp_batch(
        &mut self,
        encoder: &mut submission::CommandEncoder,
        batch: &layer_render::DabBatch,
        dabs: &[Dab],
        preview: bool,
        view: layer_render::ViewState,
        allow_display_preview: bool,
    ) -> Result<PixelRect, GpuRasterError> {
        let b_start = (batch.first_dab as usize).min(dabs.len());
        let b_end = b_start.saturating_add(batch.dab_count as usize).min(dabs.len());
        let range = &dabs[b_start..b_end];
        if preview && let Some(active) = self.stamp.active.as_ref().filter(|a| a.target == batch.target && a.stroke_id == batch.stroke_id)
            && active.preview_dabs_require_promotion(&batch.style, range, active.extent, active.storage)
        {
            return Ok(PixelRect::EMPTY);
        }
        let (is_mask, extent, live_edit) = (batch.target.is_coverage(), self.target_extent(batch.target), self.live_edit_frame.is_some());
        let (slices, live_rgb, live_prefix) = if preview || !(live_edit || range.iter().any(|d| d.live.has_colors)) {
            (BatchSlices::single(RawStorageSlice { range: (b_start, b_end), storage: StorageMode::Scalar, first_rgb: None }), None, None)
        } else {
            let existing = self.stamp.active.as_ref()
                .filter(|a| a.target == batch.target && a.stroke_id == batch.stroke_id && !a.committed_slots.is_empty())
                .map(|a| (a.storage, a.constant_rgb));
            resolve_batch_slices(batch, dabs, extent, is_mask, self.device.working_space(), self.document_color.depth, existing, live_edit)
        };
        let saved_preview = preview.then(|| (self.stamp.frame_page_damage.get(&batch.target).cloned(), self.stamp.frame_page_slots.get(&batch.target).cloned()));
        let restore_preview = |stamp: &mut StampEngine, saved| {
            if let Some((d, s)) = saved {
                if let Some(d) = d { stamp.frame_page_damage.insert(batch.target, d); } else { stamp.frame_page_damage.remove(&batch.target); }
                if let Some(s) = s { stamp.frame_page_slots.insert(batch.target, s); } else { stamp.frame_page_slots.remove(&batch.target); }
            }
        };
        let mut total_damage = PixelRect::EMPTY;
        for (idx, slice) in slices.as_slice().iter().enumerate() {
            let (s, e) = slice.range;
            let sub_range = &dabs[s..e];
            let sub_batch = (slices.1 > 1).then(|| layer_render::DabBatch {
                stroke_start: batch.stroke_start && idx == 0,
                stroke_end: batch.stroke_end && idx + 1 == slices.1,
                first_dab: s as u32, dab_count: (e - s) as u32,
                first_stroke_dab: batch.first_stroke_dab.saturating_add((s - b_start) as u64),
                ..batch.clone()
            });
            let cur_batch = sub_batch.as_ref().unwrap_or(batch);
            let live_plan = (!preview && live_edit).then_some((slice.storage, live_rgb, live_prefix.filter(|_| slice.storage == StorageMode::Scalar)));
            let split = sub_range.iter().any(|dab| dab.is_second_tip())
                .then(|| sub_range.iter().partition::<Vec<Dab>, _>(|dab| dab.is_second_tip()));
            let (hits, primaries) = split.as_ref().map_or((&[][..], sub_range), |(hits, primaries)| (hits, primaries));
            let opens = !hits.is_empty() && second_field(&cur_batch.style, is_mask).is_some();
            let damage = self.encode_stamp_primaries(encoder, cur_batch, primaries, dabs, opens, preview, view, allow_display_preview, live_plan)?;
            if !damage.is_empty() && wet_edge(&cur_batch.style, is_mask)
                && !self.encode_edge_depth(encoder, &cur_batch.style, is_mask, primaries, dabs, preview)?
            { restore_preview(&mut self.stamp, saved_preview); return Ok(PixelRect::EMPTY); }
            let slice_damage = if hits.is_empty() { damage } else {
                let sec = self.encode_second_hits(encoder, cur_batch, hits, dabs, preview)?;
                if preview && self.stamp.active.as_ref().is_none_or(|a| !a.has_preview_state()) { restore_preview(&mut self.stamp, saved_preview); return Ok(PixelRect::EMPTY); }
                damage.union(sec)
            };
            total_damage = total_damage.union(slice_damage);
        }
        Ok(total_damage)
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_stamp_primaries(
        &mut self,
        encoder: &mut submission::CommandEncoder,
        batch: &layer_render::DabBatch,
        raw_slice: &[Dab],
        all_dabs: &[Dab],
        opens: bool,
        preview: bool,
        view: layer_render::ViewState,
        allow_display_preview: bool,
        live_plan: Option<LiveSlicePlan>,
    ) -> Result<PixelRect, GpuRasterError> {
        self.stamp.reconcile_pools();
        let extent = self.target_extent(batch.target);
        let is_mask = batch.target.is_coverage();
        let mask_default = if is_mask {
            self.layer_masks
                .definitions
                .get(&batch.target)
                .map_or(1.0, |m| m.default_coverage)
        } else {
            1.0
        };
        let need_new = match &self.stamp.active {
            Some(active) => active.target != batch.target || active.stroke_id != batch.stroke_id,
            None => true,
        };
        let transient_preview = preview && batch.stroke_id.is_transient();
        let sub_range = self.live_edit_frame.and_then(|live| live.sub_range);
        let tile_clip = self.live_tile_grid();
        if preview {
            if let Some(active) = &self.stamp.active {
                if need_new || active.style.selection != batch.style.selection {
                    return Ok(PixelRect::EMPTY);
                }
            } else if self.stamp.merging.is_some() {
                return Ok(PixelRect::EMPTY);
            } else if !transient_preview
                && let Some(geometry) = &batch.style.selection
                && !(self.selection_clip.matches(extent, geometry)
                    && self.selection_clip.binding.is_some())
            {
                return Ok(PixelRect::EMPTY);
            }
        }
        let selection_bind_group = if preview && !transient_preview {
            if let Some(active) = &self.stamp.active {
                active.selection_bind_group.clone()
            } else {
                self.paint_target_binding(&batch.style).clone()
            }
        } else {
            self.prepare_target_selection(encoder, &batch.style, extent)?;
            if batch.style.selection.is_some() {
                self.selection_clip.share_buffer();
            }
            self.paint_target_binding(&batch.style).clone()
        };
        let space = self.device.working_space();
        let disk_clip_mask = is_mask && !batch.style.is_stamp();
        let mut style: std::borrow::Cow<'_, DabStyle> = if disk_clip_mask {
            let mut normalized = batch.style.clone();
            normalized.execution = layer_core::BrushExecution::Dry;
            normalized.grain = None;
            normalized.rendering = Default::default();
            normalized.opacity = 1.0;
            std::borrow::Cow::Owned(normalized)
        } else {
            std::borrow::Cow::Borrowed(&batch.style)
        };
        let mut active_dabs = binning::filter_active_dabs(&style, raw_slice, extent);
        if disk_clip_mask && batch.style.opacity != 1.0 {
            for dab in active_dabs.to_mut() {
                dab.flow *= batch.style.opacity;
            }
        }
        let slice: &[Dab] = &active_dabs;

        let tip = match resolve_tip_source(self, &style) {
            Ok(tip) => tip,
            Err(_) if preview => return Ok(PixelRect::EMPTY),
            Err(err) => return Err(err),
        };
        self.prepare_paper(&style, crate::startup::BRUSH)?;
        let (grain_view, grain_extent, paper_grain, relief, grain_identity, grain_uniform, strip_mode) =
            match resolve_grain_source(self, &style) {
                Ok(grain) => grain,
                Err(_) if preview => return Ok(PixelRect::EMPTY),
                Err(err) => return Err(err),
            };
        if grain_uniform && style.sharp_grain { style.to_mut().sharp_grain = false; }
        let paper_tooth = if !need_new && self.stamp.active.as_ref().is_some_and(|a| {
            a.style.paper == style.paper && a.style.grain_eligibility().paper_tooth == style.grain_eligibility().paper_tooth && a.paper_tooth.is_some()
        }) {
            self.stamp.active.as_ref().unwrap().paper_tooth.clone()
        } else {
            match resolve_paper_tooth_source(self, &style) {
                Ok(tooth) => tooth,
                Err(_) if preview => return Ok(PixelRect::EMPTY),
                Err(err) => return Err(err),
            }
        };

        let doc_depth = self.document_color.depth;
        let is_float = doc_depth.is_float();
        let half = draws_half_pages(doc_depth, is_mask);
        if preview && !transient_preview && style.stamp_wet_mix() {
            return Ok(PixelRect::EMPTY);
        }
        let second_opens = opens && (!preview || transient_preview);
        let opening = slice.is_empty() && second_opens && need_new;
        if slice.is_empty() && !opening {
            if !need_new
                && !preview
                && let Some(active) = self.stamp.active.as_mut()
            {
                active.refresh_live(selection_bind_group, mask_default, grain_extent, grain_view, paper_tooth, style.into_owned());
            }
            return Ok(PixelRect::EMPTY);
        }
        let (grain_tile, grain_axes, grain_lod) = stroke_grain_transform(
            &style,
            paper_grain,
            grain_extent,
            Some(style.grain_seed.unwrap_or(batch.stroke_id.0)),
        );
        let grain_depth = style
            .grain
            .as_ref()
            .map_or(0.0, |g| (g.depth * relief).clamp(0.0, 1.0));

        let active = self.stamp.active.as_ref().filter(|_| !need_new);
        let active_empty = active.is_some_and(|a| a.committed_slots.is_empty()
            && (!preview || (a.preview_slots.is_empty() && a.display_preview_slots.is_empty())));
        let (planned_storage, mut next_reduced, promote_needed, constant_rgb) = if let Some(active) = active.filter(|_| !active_empty) {
            if active.storage.is_reduced() {
                let checked = live_plan.is_none_or(|(m, _, _)| m.rank() <= StorageMode::Scalar.rank())
                    .then_some(active.reduced.as_ref()).flatten()
                    .and_then(|cert| qualify::check_batch_cert(
                        cert.plan, cert.pitch, Some(cert), &style, slice, &tip,
                        grain_identity, extent, space, is_mask, is_float, relief, active.constant_rgb,
                    ));
                if let Some(updated) = checked {
                    (active.storage, Some(updated), false, active.constant_rgb)
                } else {
                    let full = live_plan.map_or_else(
                        || classify_storage_for(&style, slice, is_mask, space, doc_depth, Some((active.storage, active.constant_rgb))),
                        |(m, _, _)| m,
                    );
                    (full, None, true, active.constant_rgb)
                }
            } else {
                let (target_mode, promote) = match live_plan {
                    Some((m, _, _)) => (m, m.rank() > active.storage.rank()),
                    None => self.stamp.required_storage(batch.target, batch.stroke_id, &style, slice, is_mask, space, doc_depth),
                };
                let planned = if promote { target_mode } else { active.storage };
                (planned, active.reduced.clone(), promote, active.constant_rgb)
            }
        } else {
            let mut whole = std::borrow::Cow::Borrowed(slice);
            if live_plan.is_none() && self.live_edit_frame.is_some() && all_dabs.len() != raw_slice.len() {
                whole = binning::filter_active_dabs(&style, all_dabs, extent);
                if disk_clip_mask && batch.style.opacity != 1.0 {
                    for dab in whole.to_mut() { dab.flow *= batch.style.opacity; }
                }
            }
            let rgb = live_plan.and_then(|(_, rgb, _)| rgb)
                .or_else(|| first_fed_rgb(&style, &whole, space))
                .or(active.map(|a| a.constant_rgb))
                .or_else(|| stroke_fallback_rgb(&style, space))
                .unwrap_or([0.0; 3]);
            let depth = active.map_or(grain_depth, |a| a.grain_depth);
            let cert = match live_plan {
                Some((_, _, Some((ps, pe)))) if sub_range.is_none() => qualify::try_initial_reduced(
                    &style, &binning::filter_active_dabs(&style, &all_dabs[ps..pe], extent),
                    &tip, grain_identity, extent, space, is_mask, is_float, depth, relief, rgb,
                ),
                Some(_) => None,
                None => self.live_edit_frame.is_none().then(|| qualify::try_initial_reduced(
                    &style, &whole, &tip, grain_identity, extent, space, is_mask, is_float, depth, relief, rgb,
                )).flatten(),
            };
            match cert {
                Some(cert) => (cert.plan.mode, Some(cert), false, rgb),
                None => {
                    let mode = live_plan.map_or_else(
                        || classify_storage(&style, &whole, is_mask, space, doc_depth),
                        |(m, _, _)| active.map_or(m, |a| max_storage(a.storage, m)),
                    );
                    (mode, None, false, rgb)
                }
            }
        };

        let wet_mix = style.stamp_wet_mix() && !is_mask;
        let paper = style.grain_eligibility().paper_tooth;
        if preview
            && (promote_needed
                || (!need_new
                    && !active_empty
                    && planned_storage != self.stamp.active.as_ref().unwrap().storage)
                || if wet_mix {
                    let (variant, spread) = wet_requirements(planned_storage, &style);
                    !self.pipelines.stamp.wet_stroke_ready(variant, spread, half, paper, wet_resolve_edged(&style))
                } else {
                    !self.pipelines.stamp.preview_ready(planned_storage, accum_variants(&style, is_mask), half, is_mask, paper)
                }
                || (planned_storage != StorageMode::Scalar && !transient_preview
                    && (wet_edge(&style, is_mask) || second_field(&style, is_mask).is_some()))
                || (wet_edge(&style, is_mask) && !self.pipelines.stamp.edge_depth_pipelines().all(crate::Deferred::ready))
                || (second_field(&style, is_mask).is_some_and(|second| {
                    let st = second_accum_style(&style, second);
                    !self.pipelines.stamp.second_ready(
                        planned_storage,
                        1 << accum_variant(&st, false),
                        half,
                        style_resolve_route(&style, is_mask),
                        st.grain_eligibility().paper_tooth,
                        second_may_need_finish(&st),
                    )
                })))
            {
                return Ok(PixelRect::EMPTY);
            }

        self.stamp.record_frame_checkpoint(encoder.submission(), need_new);
        if need_new {
            let finish_reserve = (!preview).then(|| self.take_finish_reserve(batch.target)).flatten();
            let generation = self.stamp.bump_generation();
            let mut stroke = StrokeResources::new(
                batch.target,
                batch.stroke_id,
                generation,
                extent,
                is_mask,
                mask_default,
                style.as_ref().clone(),
                planned_storage,
                constant_rgb,
                grain_view.clone(),
                selection_bind_group.clone(),
                finish_reserve,
            );
            stroke.reduced = next_reduced.take();
            stroke.grain_tile = grain_tile;
            stroke.grain_axes = grain_axes;
            stroke.grain_lod = grain_lod;
            stroke.grain_depth = grain_depth;
            stroke.grain_extent = grain_extent;
            stroke.paper_tooth = paper_tooth.clone();
            stroke.live_preview_done = transient_preview.then_some(false);
            stroke.wet_mix = (style.stamp_wet_mix() && !is_mask)
                .then(|| StampWetMixState::new(&self.device, &style, preview));
            self.stamp.active = Some(stroke);
        } else if !preview && self.stamp.active.as_ref().is_some_and(|a| a.finish_reserve.is_none()) {
            let reserve = self.take_finish_reserve(batch.target);
            self.stamp.active.as_mut().unwrap().finish_reserve = reserve;
        }
        if opening {
            return Ok(PixelRect::EMPTY);
        }

        if (!preview || transient_preview) && wet_mix {
            let promote_wet = !need_new && !preview && !active_empty && promote_needed;
            if !need_new {
                let active = self.stamp.active.as_mut().unwrap();
                if active_empty {
                    active.storage = planned_storage;
                    active.mixed_primaries = false;
                    active.saved_reduced = None;
                }
                if !preview {
                    active.refresh_live(selection_bind_group, mask_default, grain_extent, grain_view, paper_tooth, style.into_owned());
                }
            }
            return self.encode_wet_stamp_batch(
                encoder, batch.target, slice, relief, &tip, need_new, second_opens,
                promote_wet, planned_storage, preview, sub_range,
            );
        }

        if preview {
            let disp_shift = choose_preview_display_shift(
                view,
                &style,
                slice,
                extent,
                self.stamp.active.as_ref().unwrap(),
                planned_storage,
                active_empty,
                self.document_color,
                allow_display_preview && self.live_edit_frame.is_none(),
                preview_max_slots(&self.device, planned_storage).max(1),
            );
            if disp_shift > 0 {
                return self.encode_display_preview_batch(
                    encoder,
                    batch,
                    slice,
                    disp_shift,
                    grain_view,
                    grain_extent,
                    paper_grain,
                    relief,
                    strip_mode,
                    &tip,
                );
            }
            if self.stamp.active.as_ref().unwrap().display_preview_shift > 0 {
                return Ok(PixelRect::EMPTY);
            }
        }

        let (grain_tile, grain_axes) = {
            let active = self.stamp.active.as_ref().unwrap();
            (active.grain_tile, active.grain_axes)
        };
        let reduced_pitch = planned_storage
            .is_reduced()
            .then(|| {
                next_reduced
                    .as_ref()
                    .or_else(|| self.stamp.active.as_ref().and_then(|a| a.reduced.as_ref()))
                    .map(|c| c.pitch)
            })
            .flatten();
        let direct = style.stamp_direct_feedback(is_mask);
        let needs_seed = style.stamp_starts_from_canvas(is_mask);
        let hairlined = hairlines(slice, &style, 0);
        let edit_stream = tile_clip.map(|_| binning::filter_active_dabs(&style, all_dabs, extent));
        let mut damage = PixelRect::EMPTY;
        let mut batch_page_rects: IdMap<[u32; 2], PixelRect> = IdMap::default();
        let mut batch_page_slots: IdMap<[u32; 2], u16> = IdMap::default();
        let mut batch_pages: BTreeSet<[u32; 2]> = BTreeSet::new();
        let mut updated_active = false;
        let chunks_src: &[Dab] = if direct { raw_slice } else { &hairlined };
        let max_dry_dabs = max_dry_dabs(&style, chunks_src, reduced_pitch.unwrap_or(0));
        for (chunk_idx, chunk) in chunks_src.chunks(max_dry_dabs).enumerate() {
            let first_hit = batch.first_stroke_dab.saturating_add((chunk_idx * max_dry_dabs) as u64);
            let binned = bin_dabs_shifted(
                &style, chunk, extent, tip.metrics_with_strip(strip_mode), space, planned_storage,
                relief, grain_tile, grain_axes, grain_extent, reduced_pitch, 0, None, first_hit, tile_clip, edit_stream.as_deref(),
            );
            if binned.sub_tiles.is_empty() {
                continue;
            }
            if !updated_active {
                updated_active = true;
                if !need_new && !preview {
                    if active_empty {
                        let _ = self.stamp.note_preview_clear_damage();
                        self.stamp.clear_active_preview(Some(encoder.submission()), false);
                        let active = self.stamp.active.as_mut().unwrap();
                        active.storage = planned_storage;
                        active.mixed_primaries = false;
                        active.reduced = next_reduced.take();
                        active.saved_reduced = None;
                        if live_plan.and_then(|(_, rgb, _)| rgb).is_none()
                            && let Some(rgb) = first_fed_rgb(&style, slice, space)
                        {
                            active.constant_rgb = rgb;
                        }
                    } else if promote_needed {
                        if dry_color_growth(&style, is_mask) && planned_storage.rank() > StorageMode::Scalar.rank() {
                            self.stamp.clear_preview_for(Some(encoder.submission()));
                            let active = self.stamp.active.as_mut().unwrap();
                            active.save_reduced_if_needed();
                            active.storage = planned_storage;
                            active.mixed_primaries = true;
                        } else {
                            self.promote_stamp_storage(encoder, planned_storage)?;
                        }
                    } else {
                        self.stamp.active.as_mut().unwrap().reduced = next_reduced.take();
                    }
                    if let Some(active) = self.stamp.active.as_mut() {
                        active.refresh_live(
                            selection_bind_group.clone(), mask_default, grain_extent,
                            grain_view.clone(), paper_tooth.clone(), style.as_ref().clone(),
                        );
                    }
                }
            }
            if !preview && self.stamp.active.as_ref().is_some_and(|a| a.mixed_primaries) && dry_color_growth(&style, is_mask) {
                self.convert_touched_dry_pages(encoder, &binned.touched_slots, extent, &mut batch_pages, &mut batch_page_rects, &mut batch_page_slots, &mut damage)?;
            }

            let storage = self.stamp.active.as_ref().unwrap().storage;
            let missing_coords: Vec<[u32; 2]> = {
                let active = self.stamp.active.as_ref().unwrap();
                binned
                    .touched_slots
                    .iter()
                    .copied()
                    .filter(|&coord| active.slot_at(None, preview, coord).is_none())
                    .collect()
            };
            let seed_views = if needs_seed {
                let seed_coords: Vec<[u32; 2]> = {
                    let active = self.stamp.active.as_ref().unwrap();
                    missing_coords.iter().copied()
                        .filter(|c| !preview || !active.committed_slots.contains_key(c)).collect()
                };
                match self.collect_seed_page_views(batch.target, &seed_coords, &encoder.submission()) {
                    Ok(views) => views,
                    Err(GpuRasterError::NotReady) if preview => {
                        self.stamp.clear_preview();
                        if need_new { self.stamp.active = None; }
                        return Err(GpuRasterError::NotReady);
                    }
                    Err(err) => return Err(err),
                }
            } else { IdMap::default() };
            let allocated_slots = if preview {
                let count = missing_coords.len();
                let slots = preview_request_fits(storage, count, needs_seed, raw_slice.len())
                    .then(|| self.stamp.try_alloc_preview_slots(&self.device, encoder, storage, count)).flatten();
                let Some(slots) = slots else {
                    self.stamp.clear_preview();
                    if need_new {
                        self.stamp.active = None;
                    }
                    return Ok(PixelRect::EMPTY);
                };
                slots.into_iter().map(|slot| SlotRef { block: 0, slot }).collect::<Vec<_>>()
            } else {
                let reserve = {
                    let active = self.stamp.active.as_ref().unwrap();
                    mode_page_reserve(&active.style, active.is_mask, storage, storage)
                };
                self.alloc_stamp_slots(encoder, storage, &missing_coords, reserve)?
            };
            let active = self.stamp.active.as_mut().unwrap();

            let mut slot_fresh: IdMap<[u32; 2], (SlotRef, bool)> = IdMap::default();
            let mut copy_pairs: Vec<(Option<SlotRef>, SlotRef)> = Vec::new();
            let mut seeded_by_page: IdMap<[u32; 2], (u32, Vec<[u32; 4]>)> = IdMap::default();
            for &slot_coord in &binned.touched_slots {
                if let Some(existing) = active.slot_at(None, preview, slot_coord) {
                    slot_fresh.insert(slot_coord, (existing, false));
                }
            }
            for (slot_coord, slot_ref) in missing_coords.into_iter().zip(allocated_slots) {
                let page = slot_page(slot_coord);
                let fresh = if preview && let Some(&committed) = active.committed_slots.get(&slot_coord) {
                    copy_pairs.push((Some(committed), slot_ref));
                    false
                } else if needs_seed && seed_views.get(&page).is_some_and(Option::is_some) {
                    seeded_by_page
                        .entry(page)
                        .or_insert_with(|| (slot_ref.block, Vec::new()))
                        .1
                        .push([slot_coord[0] % 4, slot_coord[1] % 4, slot_ref.slot, 0]);
                    false
                } else {
                    copy_pairs.push((None, slot_ref));
                    true
                };
                slot_fresh.insert(slot_coord, (slot_ref, fresh));
                active.insert_slot(None, preview, slot_coord, slot_ref);
            }
            let pitch = if storage.is_reduced() {
                active.reduced.as_ref().map_or(2, |c| c.pitch)
            } else {
                0
            };
            for dab in chunk {
                if !dab_is_fed(style.rendering.accumulation, dab) { continue; }
                if let Some((min_x, min_y, max_x, max_y)) =
                    layer_render::stamp_dab_pixel_bounds_for_style(dab, &style, extent, 0)
                {
                    let (min_x, min_y, max_x, max_y) = match tile_clip {
                        Some(([cx0, cy0, cx1, cy1], _)) => (min_x.max(cx0), min_y.max(cy0), max_x.min(cx1), max_y.min(cy1)),
                        None => (min_x, min_y, max_x, max_y),
                    };
                    if min_x < max_x && min_y < max_y {
                        let rect = PixelRect::new(min_x, min_y, max_x, max_y);
                        let expanded = if pitch > 0 { rect.expand(pitch, extent) } else { rect };
                        record_rect_pages(&mut batch_page_rects, expanded);
                        record_rect_page_slots(&mut batch_page_slots, expanded);
                    }
                }
            }
            batch_pages.extend(batch_page_rects.keys().copied());
            for &slot_coord in &binned.touched_slots {
                insert_slot_pages(&mut batch_pages, slot_coord, pitch, extent);
            }
            for (_, origin, _) in &binned.sub_tiles {
                let tile_rect = PixelRect::new(
                    origin[0],
                    origin[1],
                    (origin[0] + binned.tile_size).min(extent[0]),
                    (origin[1] + binned.tile_size).min(extent[1]),
                );
                damage = damage.union(tile_rect);
            }
            let (active_grain_tile, active_grain_axes, active_grain_depth, active_grain_lod, active_is_mask) = (
                active.grain_tile,
                active.grain_axes,
                active.grain_depth,
                active.grain_lod,
                active.is_mask,
            );

            let seed_mode = if style.blend_space == BlendSpace::Perceptual { 2 } else { 1 };
            let pt = paper_tooth_binding(&paper_tooth, &style, [1.0, 1.0, 0.0, 0.0]);
            self.dispatch_seed_color_slots(
                encoder, storage, preview, seed_mode, &seed_views, seeded_by_page, &mut copy_pairs,
            );
            self.dispatch_slot_ops(encoder, storage, preview, &copy_pairs);
            self.dispatch_binned_accum(
                encoder, storage, preview, &style, active_is_mask, extent, active_grain_tile,
                active_grain_axes, active_grain_depth, active_grain_lod, &grain_view, &tip.view,
                (tip.slot_modes, strip_mode), pitch, &binned, &slot_fresh, pt, None, false,
            );
        }

        if !updated_active {
            if need_new && sub_range.is_none() && !second_opens {
                self.stamp.active = None;
            } else if !preview
                && let Some(active) = self.stamp.active.as_mut()
            {
                active.refresh_live(selection_bind_group, mask_default, grain_extent, grain_view, paper_tooth, style.into_owned());
            }
            return Ok(PixelRect::EMPTY);
        }

        let active = self.stamp.active.as_ref().unwrap();
        let pitch = if active.storage.is_reduced() {
            active.reduced.as_ref().map_or(2, |c| c.pitch)
        } else {
            0
        };
        let dirty = if pitch > 0 {
            damage.expand(pitch, extent)
        } else {
            damage
        };
        let generation = self.stamp.bump_generation();
        let receipt = encoder.submission();
        if let Some(active) = self.stamp.active.as_mut() {
            active.record_batch_pages(preview, &batch_pages, &batch_page_rects, &batch_page_slots, damage, generation, receipt);
        }
        self.stamp.note_frame_page_damage(batch.target, &batch_page_rects);
        self.stamp.note_frame_page_slots(batch.target, &batch_page_slots);
        Ok(dirty)
    }

    fn encode_second_hits(
        &mut self,
        encoder: &mut submission::CommandEncoder,
        batch: &layer_render::DabBatch,
        hits: &[Dab],
        all_dabs: &[Dab],
        preview: bool,
    ) -> Result<PixelRect, GpuRasterError> {
        let Some(second) = second_field(&batch.style, batch.target.is_coverage()) else {
            return Ok(PixelRect::EMPTY);
        };
        let Some(active) = self
            .stamp
            .active
            .as_ref()
            .filter(|a| a.target == batch.target && a.stroke_id == batch.stroke_id)
        else {
            return Ok(PixelRect::EMPTY);
        };
        let pigment_ctx = SecondPigmentContext::from_parent(&active.style, active.constant_rgb, self.device.working_space(), active.is_mask);
        let mut style = second_accum_style(&batch.style, second);
        let second_paper = style.grain_eligibility().paper_tooth;
        let second_variants = 1 << accum_variant(&style, false);
        let route = style_resolve_route(&batch.style, false);
        let transient_preview = preview && batch.stroke_id.is_transient();
        if preview
            && ((!transient_preview && active.storage != StorageMode::Scalar)
                || !self.pipelines.stamp.second_ready(
                    active.storage, second_variants, draws_half_pages(self.document_color.depth, active.is_mask), route, second_paper, second_may_need_finish(&style),
                ))
        {
            return Ok(PixelRect::EMPTY);
        }
        let tip = match resolve_tip_source(self, &style) {
            Ok(tip) => tip,
            Err(_) if preview => return Ok(PixelRect::EMPTY),
            Err(err) => return Err(err),
        };
        self.prepare_paper(&style, crate::startup::BRUSH)?;
        let (grain_view, grain_extent, paper_grain, relief, _, grain_uniform, _) =
            match resolve_grain_source(self, &style) {
                Ok(grain) => grain,
                Err(_) if preview => return Ok(PixelRect::EMPTY),
                Err(err) => return Err(err),
            };
        if grain_uniform && style.sharp_grain { style.sharp_grain = false; }
        let paper_tooth = match resolve_paper_tooth_source(self, &style) {
            Ok(tooth) => tooth,
            Err(_) if preview => return Ok(PixelRect::EMPTY),
            Err(err) => return Err(err),
        };
        let (grain_tile, grain_axes, grain_lod) = stroke_grain_transform(
            &style,
            paper_grain,
            grain_extent,
            Some(style.grain_seed.unwrap_or(batch.stroke_id.0 ^ 0x5345_4332)),
        );
        let grain_depth = style.grain.as_ref().map_or(0.0, |g| (g.depth * relief).clamp(0.0, 1.0));
        let dabs: Vec<Dab> = hits.iter().map(second_hit_dab).collect();
        let stream: Option<Vec<Dab>> =
            self.live_tile_grid().map(|_| all_dabs.iter().filter(|d| d.is_second_tip()).map(second_hit_dab).collect());
        let Some(mut touched) = self.fill_stamp_field(
            encoder, SECOND_HITS, &style, &hairlines(&dabs, &style, 0), stream.as_deref(),
            &tip.view, tip.metrics(), grain_tile, grain_axes, grain_depth, grain_lod,
            grain_extent, &grain_view, relief, paper_tooth.as_ref(), preview, pigment_ctx,
        )? else {
            return Ok(PixelRect::EMPTY);
        };
        if touched.page_rects.is_empty() {
            return Ok(PixelRect::EMPTY);
        }
        if second_needs_finish(&style, grain_depth) {
            if !self.finish_second_slots(
                encoder, &style, &touched.touched_slots, grain_tile, grain_axes, grain_depth, grain_lod, &grain_view, preview,
            )? {
                return Ok(PixelRect::EMPTY);
            }
            self.stamp.active.as_mut().unwrap().second_needs_finish = true;
        }
        let expands = second.join.paints_outside_main();
        let active = self.stamp.active.as_mut().unwrap();
        if !expands {
            let clip = if preview { active.total_bounds() } else { active.committed_bounds };
            touched.page_rects.retain(|page, rect| {
                if !active.touches_page(*page, preview) {
                    return false;
                }
                *rect = rect.intersect(clip);
                !rect.is_empty()
            });
            touched.page_slots.retain(|page, mask| {
                let Some(&rect) = touched.page_rects.get(page) else { return false; };
                *mask &= rect_slot_mask(*page, rect);
                *mask != 0
            });
        }
        if touched.page_rects.is_empty() {
            return Ok(PixelRect::EMPTY);
        }
        let pages: BTreeSet<[u32; 2]> = touched.page_rects.keys().copied().collect();
        let damage = touched.page_rects.values().fold(PixelRect::EMPTY, |rect, page| rect.union(*page));
        let generation = self.stamp.bump_generation();
        let receipt = encoder.submission();
        let active = self.stamp.active.as_mut().unwrap();
        active.record_batch_pages(preview, &pages, &touched.page_rects, &touched.page_slots, damage, generation, receipt);
        self.stamp.note_frame_page_damage(batch.target, &touched.page_rects);
        self.stamp.note_frame_page_slots(batch.target, &touched.page_slots);
        Ok(damage)
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_second_slots(
        &mut self,
        encoder: &mut submission::CommandEncoder,
        style: &DabStyle,
        touched: &[[u32; 2]],
        grain_tile: [f32; 4],
        grain_axes: [f32; 4],
        grain_depth: f32,
        grain_lod: f32,
        grain_view: &wgpu::TextureView,
        preview: bool,
    ) -> Result<bool, GpuRasterError> {
        if touched.is_empty() {
            return Ok(true);
        }
        let extent = self.stamp.active.as_ref().unwrap().extent;
        let missing: Vec<[u32; 2]> = {
            let active = self.stamp.active.as_ref().unwrap();
            touched
                .iter()
                .copied()
                .filter(|&coord| active.slot_at(Some(SECOND_FINISHED), preview, coord).is_none())
                .collect()
        };
        if !missing.is_empty() {
            let allocated = if preview {
                let Some(slots) = self.stamp.try_alloc_preview_slots(&self.device, encoder, StorageMode::Scalar, missing.len()) else {
                    self.stamp.clear_preview();
                    return Ok(false);
                };
                slots.into_iter().map(|slot| SlotRef { block: 0, slot }).collect()
            } else {
                let reserve = {
                    let active = self.stamp.active.as_ref().unwrap();
                    scalar_page_reserve(&active.style, active.is_mask, active.storage)
                };
                self.alloc_stamp_slots(encoder, StorageMode::Scalar, &missing, reserve)?
            };
            let active = self.stamp.active.as_mut().unwrap();
            for (coord, slot_ref) in missing.into_iter().zip(allocated) {
                active.insert_slot(Some(SECOND_FINISHED), preview, coord, slot_ref);
            }
        }
        let mut by_block: BTreeMap<u32, Vec<FinishSecondJob>> = BTreeMap::new();
        {
            let active = self.stamp.active.as_ref().unwrap();
            for &coord in touched {
                if let (Some(src), Some(dst)) = (
                    active.slot_at(Some(SECOND_HITS), preview, coord),
                    active.slot_at(Some(SECOND_FINISHED), preview, coord),
                ) {
                    debug_assert_eq!(src.block, dst.block);
                    by_block.entry(dst.block).or_default().push(FinishSecondJob {
                        src_slot: src.slot,
                        dst_slot: dst.slot,
                        origin_x: coord[0] * SLOT_SIDE,
                        origin_y: coord[1] * SLOT_SIDE,
                    });
                }
            }
        }
        if by_block.is_empty() {
            return Ok(true);
        }
        let groups: Vec<(&wgpu::Buffer, &[FinishSecondJob])> = by_block
            .iter()
            .map(|(&block_idx, jobs)| (self.stamp.work_buffer(StorageMode::Scalar, preview, block_idx), jobs.as_slice()))
            .collect();
        self.dispatch_finish_second(
            encoder, style, extent, grain_view, grain_tile, grain_axes, grain_depth, grain_lod, &groups,
        );
        Ok(true)
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_finish_second(
        &self,
        encoder: &mut submission::CommandEncoder,
        style: &DabStyle,
        extent: [u32; 2],
        grain_view: &wgpu::TextureView,
        grain_tile: [f32; 4],
        grain_axes: [f32; 4],
        grain_depth: f32,
        grain_lod: f32,
        groups: &[(&wgpu::Buffer, &[FinishSecondJob])],
    ) {
        if groups.iter().all(|(_, jobs)| jobs.is_empty()) {
            return;
        }
        let per_stroke_grain = style.grain_eligibility().per_stroke() && grain_depth > 0.0;
        let (gb, gc, gm, invert) = grain_tone_mode(style, false);
        let (g_sharp, f_lod) = sharp_grain_host(grain_view, style.grain_eligibility().sharp, grain_lod);
        let mut flags = 0u32;
        if per_stroke_grain { flags |= FINISH_PER_STROKE_GRAIN; }
        if invert { flags |= FINISH_INVERT_GRAIN; }
        if style.grain_eligibility().sharp { flags |= FINISH_SHARP_GRAIN; }
        if !style.rendering.anti_aliasing { flags |= FINISH_NO_AA; }
        if style.ordered_stamp { flags |= FINISH_ORDERED; }
        if style.rendering.alpha_cutoff_mode == layer_core::AlphaCutoffMode::Hard { flags |= FINISH_HARD_CUT; }
        let params = FinishSecondParams {
            grain_tile,
            grain_axes,
            grain_tone: [gb, gc, g_sharp[0] as f32, g_sharp[1] as f32],
            finish_params: [
                grain_depth,
                if style.ordered_stamp { style.rendering.wet_edge.clamp(0.0, 1.0) } else { 0.0 },
                style.rendering.alpha_threshold.clamp(0.0, 1.0),
                style.opacity.clamp(0.0, 1.0),
            ],
            extent_flags: [extent[0], extent[1], flags, gm],
            grain_lod: [f_lod, 0.0, 0.0, 0.0],
        };
        let params_buf = self.init_uniform("stamp finish second params", &params);
        let max_wg = self.device.limits().max_compute_workgroups_per_dimension.max(1);
        let pass = encoder.compute_pass();
        pass.set_pipeline(&self.pipelines.stamp.finish_second);
        for &(field_buf, jobs) in groups {
            for range in dispatch_chunks(jobs.len(), max_wg) {
                let chunk = &jobs[range];
                let jobs_buf = init_buf(&self.device, "stamp finish second jobs", chunk, wgpu::BufferUsages::STORAGE);
                let group = bindings::group(&self.device, "stamp finish second", &self.pipelines.stamp.finish_second_layout, [
                    field_buf.as_entire_binding(),
                    jobs_buf.as_entire_binding(),
                    params_buf.as_entire_binding(),
                    wgpu::BindingResource::TextureView(grain_view),
                    wgpu::BindingResource::Sampler(self.grain_sampler_for(style)),
                ]);
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(chunk.len() as u32, 4, 1);
            }
        }
    }

    fn encode_edge_depth(
        &mut self,
        encoder: &mut submission::CommandEncoder,
        style: &DabStyle,
        is_mask: bool,
        dabs: &[Dab],
        all_dabs: &[Dab],
        preview: bool,
    ) -> Result<bool, GpuRasterError> {
        let depth = |dabs: &[Dab]| -> Vec<Dab> { dabs.iter().filter_map(|dab| layer_render::stamp_depth_dab(style, dab, is_mask)).collect() };
        let stream = self.live_tile_grid().map(|_| depth(all_dabs));
        let tip = resolve_tip_source(self, style)?;
        let level = (tip.side / EDGE_IMAGE_SIDE).max(1).ilog2();
        let view = tip.view.texture().create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array), base_mip_level: level, ..Default::default()
        });
        let metrics = binning::TipMetrics { side: tip.side >> level, slot_modes: 0, ..tip.metrics() };
        let (grain_tile, grain_axes, grain_extent, grain_view) = {
            let a = self.stamp.active.as_ref().unwrap();
            (a.grain_tile, a.grain_axes, a.grain_extent, a.grain_view.clone())
        };
        let filled = self.fill_stamp_field(
            encoder, EDGE_DEPTH, &layer_render::stamp_depth_style(style), &depth(dabs), stream.as_deref(),
            &view, metrics, grain_tile, grain_axes, 0.0, 0.0, grain_extent, &grain_view, 0.0, None, preview, None,
        )?;
        Ok(filled.is_some())
    }

    #[allow(clippy::too_many_arguments)]
    fn fill_stamp_field(
        &mut self,
        encoder: &mut submission::CommandEncoder,
        field: usize,
        style: &DabStyle,
        dabs: &[Dab],
        stream: Option<&[Dab]>,
        tip_view: &wgpu::TextureView,
        tip: binning::TipMetrics<'_>,
        grain_tile: [f32; 4],
        grain_axes: [f32; 4],
        grain_depth: f32,
        grain_lod: f32,
        grain_extent: [u32; 2],
        grain_view: &wgpu::TextureView,
        relief: f32,
        paper_tooth: Option<&PaperToothSource>,
        preview: bool,
        pigment: Option<SecondPigmentContext>,
    ) -> Result<Option<StampFieldTouched>, GpuRasterError> {
        let extent = self.stamp.active.as_ref().unwrap().extent;
        let tile_clip = self.live_tile_grid();
        let mut page_rects: IdMap<[u32; 2], PixelRect> = IdMap::default();
        let mut page_slots: IdMap<[u32; 2], u16> = IdMap::default();
        let mut touched_set: BTreeSet<[u32; 2]> = BTreeSet::new();
        let mark_fn = |d: &Dab| pigment.is_some_and(|ctx| ctx.differs(d));
        let mark_ref = pigment.is_some().then_some(&mark_fn as &dyn Fn(&Dab) -> bool);
        for chunk in dabs.chunks(max_dry_dabs(style, dabs, 0)) {
            let binned = bin_dabs_marked(
                style, chunk, extent, tip, self.device.working_space(), StorageMode::Scalar, relief,
                grain_tile, grain_axes, grain_extent, None, 0, None, 0, tile_clip, stream, mark_ref,
            );
            if binned.sub_tiles.is_empty() { continue; }
            let mut slot_fresh: IdMap<[u32; 2], (SlotRef, bool)> = IdMap::default();
            let mut missing = Vec::new();
            let pigment_missing = {
                let active = self.stamp.active.as_ref().unwrap();
                for &coord in &binned.touched_slots {
                    touched_set.insert(coord);
                    match active.slot_at(Some(field), preview, coord) {
                        Some(slot_ref) => { slot_fresh.insert(coord, (slot_ref, false)); }
                        None => missing.push(coord),
                    }
                }
                pigment.map_or_else(Vec::new, |_| expand_second_pigment_missing(active.second_pigment.as_ref(), binned.pigment_slots.iter().copied(), binned.touched_slots.iter().copied(), preview))
            };
            self.stamp.record_frame_checkpoint(encoder.submission(), false);
            let (allocated, pigment_alloc) = if preview {
                let Some(scalar) = self.stamp.try_alloc_preview_slots(&self.device, encoder, StorageMode::Scalar, missing.len()) else { self.stamp.clear_preview(); return Ok(None); };
                let Some(p_slots) = self.stamp.try_alloc_preview_slots(&self.device, encoder, StorageMode::ColorF32, pigment_missing.len()) else {
                    if !scalar.is_empty() && let Some(pool) = self.stamp.preview_pools[StorageMode::Scalar.index()].as_mut() { pool.retire_on_submit(encoder.submission(), scalar); }
                    self.stamp.clear_preview();
                    return Ok(None);
                };
                let to_ref = |s: Vec<u32>| s.into_iter().map(|slot| SlotRef { block: 0, slot }).collect::<Vec<_>>();
                (to_ref(scalar), to_ref(p_slots))
            } else {
                let reserve = { let a = self.stamp.active.as_ref().unwrap(); scalar_page_reserve(&a.style, a.is_mask, a.storage) };
                (self.alloc_stamp_slots(encoder, StorageMode::Scalar, &missing, reserve)?, self.alloc_stamp_slots_in(encoder, StorageMode::ColorF32, &pigment_missing, 16, true)?)
            };
            let active = self.stamp.active.as_mut().unwrap();
            let mut copy_pairs = Vec::with_capacity(missing.len());
            for (coord, slot_ref) in missing.into_iter().zip(allocated) {
                let base = active.fields[field].get(&coord).copied().filter(|_| preview);
                copy_pairs.push((base, slot_ref));
                slot_fresh.insert(coord, (slot_ref, base.is_none()));
                active.insert_slot(Some(field), preview, coord, slot_ref);
            }
            let mut pigment_pairs = Vec::with_capacity(pigment_missing.len());
            if !pigment_missing.is_empty() {
                let sp = active.second_pigment.get_or_insert_with(SecondPigment::default);
                for (coord, slot_ref) in pigment_missing.into_iter().zip(pigment_alloc) {
                    pigment_pairs.push((sp.committed.get(&coord).copied().filter(|_| preview), slot_ref));
                    if preview { sp.preview.insert(coord, slot_ref.slot); } else { sp.committed.insert(coord, slot_ref); }
                }
            }
            for (_, origin, _) in &binned.sub_tiles {
                let tile_rect = PixelRect::new(
                    origin[0],
                    origin[1],
                    (origin[0] + binned.tile_size).min(extent[0]),
                    (origin[1] + binned.tile_size).min(extent[1]),
                );
                record_rect_pages(&mut page_rects, tile_rect);
                record_rect_page_slots(&mut page_slots, tile_rect);
            }
            let tooth_owned = paper_tooth.cloned();
            let tooth = paper_tooth_binding(&tooth_owned, style, [1.0, 1.0, 0.0, 0.0]);
            self.dispatch_slot_ops(encoder, StorageMode::Scalar, preview, &copy_pairs);
            self.dispatch_slot_ops(encoder, StorageMode::ColorF32, preview, &pigment_pairs);
            self.dispatch_binned_accum(
                encoder, StorageMode::Scalar, preview, style, false, extent, grain_tile, grain_axes,
                grain_depth, grain_lod, grain_view, tip_view, (0, 0), 0, &binned, &slot_fresh, tooth, None, field == EDGE_DEPTH,
            );
        }
        Ok(Some(StampFieldTouched {
            touched_slots: touched_set.into_iter().collect(),
            page_rects,
            page_slots,
        }))
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_wet_microbatches<'a>(
        &self,
        encoder: &mut submission::CommandEncoder,
        style: &DabStyle,
        extent: [u32; 2],
        is_f32: bool,
        grain_tile: [f32; 4],
        grain_axes: [f32; 4],
        grain_depth: f32,
        grain_lod: f32,
        grain_view: &wgpu::TextureView,
        paper_tooth: Option<(&wgpu::TextureView, PaperToothUniform)>,
        tip_view: &wgpu::TextureView,
        second: Option<&(wgpu::TextureView, f32)>,
        selection: &wgpu::BindGroup,
        pool_buf: impl Fn(u32) -> &'a wgpu::Buffer,
        amount_buf: impl Fn(u32) -> &'a wgpu::Buffer,
        reservoir_buf: &wgpu::Buffer,
        walk_weights: Option<&wgpu::Buffer>,
        chunks: &[PreparedWetMicrobatch],
    ) {
        if chunks.is_empty() {
            return;
        }
        #[cfg(test)] crate::test_support::record_wet_microbatches(encoder.submission(), chunks.len());
        #[cfg(test)]
        for c in chunks {
            let jobs: Vec<TileJob> = c.jobs.iter().map(|(_, _, j)| *j).collect();
            crate::test_support::record_stamp_job_pairs(encoder.submission(), &jobs, true);
        }
        let base_wet_idx = wet_base_variant(is_f32, style);
        let (second_view, second_lod) = second.map_or((tip_view, 0.0), |(view, lod)| (view, *lod));
        let second_color = wet_second(style).map_or([0.0; 4], |(_, color)| color);
        let (blur, spread, mix_as_one) = (style.wet_mix.blur.clamp(0.0, 1.0), load_spread(style), style.wet_mix.mix_as_one);
        let mix_space = style.wet_mix.mix_space as u32;
        let (grain_brightness, grain_contrast, grain_mode, _) = grain_tone_mode(style, false);
        let is_behind = style.mode == DabMode::Paint && style.rendering.blend_mode == BrushBlendMode::Behind;
        let blend_code = if is_behind && style.blend_space == BlendSpace::Perceptual {
            256
        } else {
            0
        };
        let limits = self.device.limits();
        let u_align = limits.min_uniform_buffer_offset_alignment;
        let s_align = limits.min_storage_buffer_offset_alignment;
        let max_wg = limits.max_compute_workgroups_per_dimension.max(1);
        let rule = rule_code(style.rendering.accumulation);
        let no_aa_flag = u32::from(!style.rendering.anti_aliasing) << 9;
        let transparency = if mix_as_one {
            WET_MIX_AS_ONE_CODE << 8
        } else if style.wet_mix.blends_at_stroke(style.rendering.blend_mode) {
            0
        } else {
            (style.wet_mix.transparency as u32) << 8
        };

        type Slice = (u64, std::num::NonZeroU64);
        enum PackedPickup {
            Direct { block: u32, pu: Slice, sg: Slice, k: u32, walk_sites: u32 },
            Gathered { pu: Slice, dummy_sg: Slice, tap: Slice, gathers: Vec<(u32, Slice)>, k: u32, walk_sites: u32 },
        }

        let arena_limit = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size).min(8 << 20);
        let tap_align = u64::from(s_align.max(1));
        let mut cursor = 0usize;
        while cursor < chunks.len() {
            let mut uniform_arena = PackedArena::new(u_align);
            let mut storage_arena = PackedArena::new(s_align);
            let mut tex_slices: Vec<(u32, Slice)> = Vec::new();
            let mut packed = Vec::new();
            let mut tap_cursor = 0u64;

            while cursor < chunks.len() {
                let chunk = &chunks[cursor];
                let mut need_storage = chunk.jobs.len() * 32 + storage_arena.align * 4;
                let mut need_tap = 0u64;
                let need_uniform = chunk.pickups.len() * 3_072 + 8_192;
                let pickup_blocks: Vec<Vec<u32>> = chunk.pickups.iter().map(|p| {
                    let blocks: Vec<u32> = p.slot_grid.iter().flatten().map(|s| s.block).collect::<BTreeSet<_>>().into_iter().collect();
                    let extra_sec = p.seconds.as_ref().map_or(0, |s| s.len() * 12);
                    let grid_bytes = p.slot_grid.len() * 4 + storage_arena.align;
                    if blocks.len() <= 1 {
                        need_storage += grid_bytes + extra_sec;
                    } else {
                        need_storage += grid_bytes * blocks.len() + 16 + extra_sec + storage_arena.align;
                        let tap_len = p.walk.as_ref().map_or(p.dabs.len() as u64 * 4096 * 4 * 16, |w| u64::from(w.site_box[2] * w.site_box[3]) * 16);
                        need_tap += tap_len.max(16).next_multiple_of(tap_align);
                    }
                    blocks
                }).collect();
                if !packed.is_empty()
                    && (storage_arena.bytes.len().saturating_add(need_storage) as u64 > arena_limit
                        || uniform_arena.bytes.len().saturating_add(need_uniform) as u64 > arena_limit
                        || tap_cursor.saturating_add(need_tap) > arena_limit)
                {
                    break;
                }
                cursor += 1;
                let pickups: Vec<PackedPickup> = chunk.pickups.iter().zip(pickup_blocks).map(|(pickup, blocks)| {
                    let flags = mix_space | (u32::from(chunk.initialized) << 8) | no_aa_flag | (pickup.first_slot << 16);
                    let (pu, k, walk_sites, tap_bytes) = if let Some(walk) = &pickup.walk {
                        let sites = walk.site_box[2] * walk.site_box[3];
                        debug_assert!(u64::from(sites) <= layer_render::MIX_ONE_BATCH_BUDGET, "walk sites {sites} exceed budget");
                        debug_assert!(walk.dabs.len() <= layer_render::MAX_WET_STAMP_PLOTS, "walk dabs {} exceed max plots", walk.dabs.len());
                        let mut dabs = [WetWalkDab::default(); layer_render::MAX_WET_STAMP_PLOTS];
                        dabs[..walk.dabs.len()].copy_from_slice(&walk.dabs);
                        let uniform = WetWalkUniform {
                            grid_origin_dims: pickup.grid_origin_dims,
                            site_box: walk.site_box,
                            extent_step_count: [extent[0], extent[1], walk.step_min, walk.dabs.len() as u32],
                            flags: [flags, 0, 0, 0],
                            dabs,
                        };
                        (uniform_arena.push_pod(std::slice::from_ref(&uniform)), walk.dabs.len() as u32, sites, u64::from(sites) * 16)
                    } else {
                        let mut dabs = [WetPickupDab::default(); 4];
                        dabs[..pickup.dabs.len()].copy_from_slice(&pickup.dabs);
                        let sec_offset = pickup.seconds.as_ref().map_or(0.0, |_| {
                            ((if blocks.len() <= 1 { pickup.slot_grid.len() } else { 4 }) + 1) as f32
                        });
                        let uniform = WetPickupUniform {
                            grid_origin_dims: pickup.grid_origin_dims,
                            extent_count_flags: [extent[0], extent[1], pickup.dabs.len() as u32, flags],
                            wet_params: [blur * 4.5, second_lod, sec_offset, 0.0],
                            dabs,
                            second: second_color,
                        };
                        (uniform_arena.push_pod(std::slice::from_ref(&uniform)), pickup.dabs.len() as u32, 0, pickup.dabs.len() as u64 * 4096 * 4 * 16)
                    };
                    let append_sec = |buf: &mut Vec<i32>| {
                        if let Some(list) = &pickup.seconds {
                            buf.extend(list.iter().flat_map(|rgb| rgb.map(|c| c.to_bits() as i32)));
                        }
                    };
                    if blocks.len() <= 1 {
                        let mut flat: Vec<i32> = pickup.slot_grid.iter().map(|o| o.map_or(-1, |sr| sr.slot as i32)).collect();
                        append_sec(&mut flat);
                        PackedPickup::Direct { block: blocks.first().copied().unwrap_or(0), pu, sg: storage_arena.push_pod(&flat), k, walk_sites }
                    } else {
                        let tap_offset = tap_cursor.next_multiple_of(tap_align);
                        let tap_bytes = tap_bytes.max(16);
                        tap_cursor = tap_offset + tap_bytes;
                        let tap = (tap_offset, std::num::NonZeroU64::new(tap_bytes).unwrap());
                        let dummy_sg = if pickup.seconds.is_some() {
                            let mut buf = vec![-1i32; 4];
                            append_sec(&mut buf);
                            storage_arena.push_pod(&buf)
                        } else {
                            storage_arena.push_pod(&[-1i32; 4])
                        };
                        let gathers = blocks.into_iter().map(|block| {
                            let flat: Vec<i32> = pickup.slot_grid.iter().map(|o| o.filter(|sr| sr.block == block).map_or(-1, |sr| sr.slot as i32)).collect();
                            (block, storage_arena.push_pod(&flat))
                        }).collect();
                        PackedPickup::Gathered { pu, dummy_sg, tap, gathers, k, walk_sites }
                    }
                }).collect();
                let mut deposit = WetDepositUniform {
                    second: second_color,
                    second_lod: [second_lod, f32::from(u8::from(chunk.varying_plots)), 0.0, 0.0],
                    plots: [WetPlot::EMPTY; _],
                };
                deposit.plots[..chunk.plots.len()].copy_from_slice(&chunk.plots);
                let wd_slice = uniform_arena.push_pod(std::slice::from_ref(&deposit));
                let mut grouped_jobs: BTreeMap<(u32, u32), Vec<TileJob>> = BTreeMap::new();
                for &(cb, ab, job) in &chunk.jobs { grouped_jobs.entry((cb, ab)).or_default().push(job); }
                let mut job_groups: Vec<(u32, u32, Slice, u32)> = Vec::new();
                for ((cb, ab), list) in grouped_jobs {
                    for range in dispatch_chunks(list.len(), max_wg) {
                        let count = range.len() as u32;
                        job_groups.push((cb, ab, storage_arena.push_pod(&list[range]), count));
                    }
                }
                let tex_idx = if let Some(idx) = tex_slices.iter().position(|(f, _)| *f == chunk.accum_flags) {
                    idx
                } else {
                    let (grain_sharp, wet_grain_lod) = sharp_grain_host(grain_view, style.grain_eligibility().sharp, grain_lod);
                    let uniform = AccumUniform {
                        extent_rule_flags: [extent[0], extent[1], rule, chunk.accum_flags],
                        grain_tile,
                        grain_axes,
                        grain_params: [grain_depth, wet_grain_lod, grain_brightness, grain_contrast],
                        blend_params: [blend_code, grain_mode, u32::from(is_behind), mix_space | transparency],
                        grain_sharp,
                        contact_params: contact_uniform(style),
                        tip_second_color: [0.0; 4],
                    };
                    let slice = uniform_arena.push_pod(std::slice::from_ref(&uniform));
                    tex_slices.push((chunk.accum_flags, slice));
                    tex_slices.len() - 1
                };
                let deposit_idx = wet_deposit_variant(is_f32, style, Some(chunk.accum_flags));
                packed.push((
                    pickups,
                    wd_slice,
                    job_groups,
                    tex_idx,
                    deposit_idx,
                    (chunk.tile_size / 16) * (chunk.tile_size / 8),
                ));
            }

            let pt_slice = paper_tooth.map(|(_, u)| uniform_arena.push_pod(std::slice::from_ref(&u)));
            let uniform_buf = uniform_arena.into_buffer(&self.device, "stamp wet uniforms", wgpu::BufferUsages::UNIFORM);
            let storage_buf = storage_arena.into_buffer(&self.device, "stamp wet storage", wgpu::BufferUsages::STORAGE);
            let tap_buf = (tap_cursor > 0).then(|| {
                self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("stamp wet pickup taps"),
                    size: tap_cursor.next_multiple_of(4),
                    usage: wgpu::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                })
            });
            let tooth_res = paper_tooth.zip(pt_slice).map(|((v, _), (offset, size))| {
                (v, wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &uniform_buf, offset, size: Some(size) }))
            });
            let tex_bgs: Vec<wgpu::BindGroup> = tex_slices
                .iter()
                .map(|&(_, (offset, size))| {
                    self.stamp_tex_group(
                        "stamp wet deposit textures", &self.pipelines.stamp.accum_tex_layout, &self.pipelines.stamp.accum_tex_paper_layout,
                        [
                            wgpu::BindingResource::TextureView(tip_view), wgpu::BindingResource::TextureView(grain_view),
                            wgpu::BindingResource::Sampler(&self.sampler), wgpu::BindingResource::Sampler(self.grain_sampler_for(style)),
                            wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &uniform_buf, offset, size: Some(size) }),
                        ],
                        tooth_res.clone(),
                    )
                })
                .collect();

            let pass = encoder.compute_pass();
            let slice_res = |buffer, (offset, size)| {
                wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer, offset, size: Some(size) })
            };
            for (pickups, wd_slice, job_groups, tex_idx, deposit_idx, blocks_per_tile) in packed {
                for pickup in pickups {
                    let (work_res, pu, sg, k, walk_sites, gathered) = match pickup {
                        PackedPickup::Direct { block, pu, sg, k, walk_sites } => (pool_buf(block).as_entire_binding(), pu, sg, k, walk_sites, false),
                        PackedPickup::Gathered { pu, dummy_sg, tap, gathers, k, walk_sites } => {
                            let tap_buffer = tap_buf.as_ref().expect("tap buffer exists");
                            let (pl, wg) = if walk_sites > 0 {
                                (&self.pipelines.stamp.wet_walk_gather[usize::from(is_f32)], [walk_sites.div_ceil(256), 1])
                            } else {
                                (&self.pipelines.stamp.wet_pickup_gather[usize::from(is_f32)], [8, 8])
                            };
                            pass.set_pipeline(pl);
                            for (block, sg) in gathers {
                                let gather_bg = bindings::group(
                                    &self.device, "stamp wet pickup gather", &self.pipelines.stamp.wet_pickup_gather_layout,
                                    [pool_buf(block).as_entire_binding(), slice_res(&uniform_buf, pu), slice_res(&storage_buf, sg), slice_res(tap_buffer, tap)],
                                );
                                pass.set_bind_group(0, &gather_bg, &[]);
                                pass.dispatch_workgroups(wg[0], wg[1], 1);
                            }
                            (slice_res(tap_buffer, tap), pu, dummy_sg, k, walk_sites, true)
                        }
                    };
                    if walk_sites > 0 {
                        let weights = walk_weights.expect("walk weights buffer exists");
                        let weigh_bg = bindings::group(
                            &self.device, "stamp wet walk weigh", &self.pipelines.stamp.wet_walk_weigh_layout,
                            [
                                slice_res(&uniform_buf, pu), weights.as_entire_binding(),
                                wgpu::BindingResource::TextureView(tip_view), wgpu::BindingResource::Sampler(&self.sampler),
                            ],
                        );
                        pass.set_pipeline(&self.pipelines.stamp.wet_walk_weigh);
                        pass.set_bind_group(0, &weigh_bg, &[]);
                        pass.set_bind_group(1, selection, &[0]);
                        pass.dispatch_workgroups(if walk_sites > 1024 { 8 } else { 4 }, k, 1);

                        let walk_bg = bindings::group(
                            &self.device, "stamp wet walk", &self.pipelines.stamp.wet_walk_layout,
                            [work_res, slice_res(&uniform_buf, pu), slice_res(&storage_buf, sg), reservoir_buf.as_entire_binding(), weights.as_entire_binding()],
                        );
                        let walk_mode = wet_walk_mode(style);
                        pass.set_pipeline(if gathered {
                            &self.pipelines.stamp.wet_walk_gathered[walk_mode]
                        } else {
                            &self.pipelines.stamp.wet_walk[walk_mode * 2 + usize::from(is_f32)]
                        });
                        pass.set_bind_group(0, &walk_bg, &[]);
                        pass.dispatch_workgroups(1, 1, 1);
                        continue;
                    }
                    let pickup_bg = bindings::group(
                        &self.device, "stamp wet pickup", &self.pipelines.stamp.wet_pickup_layout,
                        [
                            work_res, slice_res(&uniform_buf, pu), slice_res(&storage_buf, sg), reservoir_buf.as_entire_binding(),
                            wgpu::BindingResource::TextureView(tip_view), wgpu::BindingResource::Sampler(&self.sampler),
                            wgpu::BindingResource::TextureView(second_view),
                        ],
                    );
                    pass.set_pipeline(if gathered {
                        &self.pipelines.stamp.wet_pickup_gathered[base_wet_idx >> 1]
                    } else {
                        &self.pipelines.stamp.wet_pickup[base_wet_idx]
                    });
                    pass.set_bind_group(0, &pickup_bg, &[]);
                    pass.set_bind_group(1, selection, &[0]);
                    pass.dispatch_workgroups(8, 8, 1);
                    if spread & (LOAD_BLURRED | LOAD_AVERAGED) != 0 {
                        let along = if spread & LOAD_AVERAGED != 0 { &self.pipelines.stamp.wet_average_h } else { &self.pipelines.stamp.wet_blur_h };
                        pass.set_pipeline(&along[base_wet_idx >> 2]);
                        pass.set_bind_group(0, &pickup_bg, &[]);
                        pass.set_bind_group(1, selection, &[0]);
                        pass.dispatch_workgroups(8, 8, k);
                        pass.set_pipeline(&self.pipelines.stamp.wet_blur_v[base_wet_idx >> 2]);
                        pass.set_bind_group(0, &pickup_bg, &[]);
                        pass.set_bind_group(1, selection, &[0]);
                        pass.dispatch_workgroups(8, 8, k);
                    }
                }
                for (color_block, amount_block, jobs_slice, job_count) in job_groups {
                    let data_bg = bindings::group(
                        &self.device,
                        "stamp wet deposit data",
                        &self.pipelines.stamp.wet_deposit_data_layout,
                        [
                            pool_buf(color_block).as_entire_binding(),
                            wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: &storage_buf,
                                offset: jobs_slice.0,
                                size: Some(jobs_slice.1),
                            }),
                            reservoir_buf.as_entire_binding(),
                            amount_buf(amount_block).as_entire_binding(),
                            wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: &uniform_buf,
                                offset: wd_slice.0,
                                size: Some(wd_slice.1),
                            }),
                            wgpu::BindingResource::TextureView(second_view),
                        ],
                    );
                    pass.set_pipeline(if paper_tooth.is_some() {
                        &self.pipelines.stamp.wet_deposit_paper[wet_grained_deposit(deposit_idx)]
                    } else {
                        &self.pipelines.stamp.wet_deposit[deposit_idx]
                    });
                    pass.set_bind_group(0, &data_bg, &[]);
                    pass.set_bind_group(1, &tex_bgs[tex_idx], &[]);
                    pass.dispatch_workgroups(job_count, blocks_per_tile, 1);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_wet_stamp_batch(
        &mut self,
        encoder: &mut submission::CommandEncoder,
        target: SourceTarget,
        slice: &[Dab],
        relief: f32,
        tip: &TipSource,
        need_new: bool,
        second_opens: bool,
        promote_needed: bool,
        planned_storage: StorageMode,
        preview: bool,
        sub_range: Option<layer_render::StampSubRange>,
    ) -> Result<PixelRect, GpuRasterError> {
        let receipt = encoder.submission();
        let space = self.device.working_space();
        if !preview && promote_needed {
            self.promote_stamp_storage(encoder, planned_storage)?;
        }
        let (extent, storage, grain_tile, grain_axes, grain_extent, grain_depth, grain_lod, selection, grain_view, paper_tooth, style, exchanged) = {
            let a = self.stamp.active.as_ref().unwrap();
            let w = a.wet_mix.as_ref().unwrap();
            (
                a.extent, a.storage, a.grain_tile, a.grain_axes, a.grain_extent, a.grain_depth, a.grain_lod,
                a.selection_bind_group.clone(), a.grain_view.clone(), a.paper_tooth.clone(), a.style.clone(), w.cursor.exchanged,
            )
        };
        let is_f32 = storage == StorageMode::ColorF32;
        if !preview {
            let base = wet_base_variant(is_f32, &style);
            if style.wet_mix.mix_as_one {
                let _ = self.background_pipeline_ready(&self.pipelines.stamp.wet_walk_gather[base & 1]);
                let _ = self.background_pipeline_ready(&self.pipelines.stamp.wet_walk_gathered[wet_walk_mode(&style)]);
            } else {
                let _ = self.background_pipeline_ready(&self.pipelines.stamp.wet_pickup_gather[base & 1]);
                let _ = self.background_pipeline_ready(&self.pipelines.stamp.wet_pickup_gathered[base >> 1]);
            }
        }
        let second_view = wet_second_view(self, &style)?;
        let valid: Vec<Dab> = slice.chunks(style.copies()).filter(|contact| contact.iter().any(|&dab| layer_render::stamp_wet_valid_dab(&style, dab, extent).is_some()))
            .flatten().map(|&dab| layer_render::stamp_hairline(dab, &style, 0)).collect();
        let tile_clip = self.live_tile_grid();
        let groups: Vec<&[Dab]> = if sub_range.is_some() {
            vec![&valid]
        } else {
            layer_render::stamp_wet_groups(&style, &valid, extent, exchanged)
        };
        let mut binned_chunks: Vec<(&[Dab], WetBatch)> = Vec::new();
        let mut missing_set: BTreeSet<[u32; 2]> = BTreeSet::new();
        {
            let active = self.stamp.active.as_ref().unwrap();
            for chunk in groups {
                let mut binned = bin_wet_dabs(
                    &style, chunk, extent, tip.metrics(), space, storage, relief,
                    grain_tile, grain_axes, grain_extent, None, tile_clip.map(|(_, ts)| ([0, 0, u32::MAX, u32::MAX], ts)),
                );
                if let Some(([x0, y0, x1, y1], _)) = tile_clip {
                    binned.sub_tiles.retain(|(_, o, _)| (x0..x1).contains(&o[0]) && (y0..y1).contains(&o[1]));
                }
                if binned.radii.is_empty() { continue; }
                missing_set.extend(binned.touched_slots.iter().copied().filter(|&c| active.slot_at(None, preview, c).is_none()));
                binned_chunks.push((chunk, binned));
            }
        }
        let missing_coords: Vec<[u32; 2]> = missing_set.into_iter().collect();
        let blended = style.wet_mix.blends_at_stroke(style.rendering.blend_mode);
        let page_views = if blended {
            IdMap::default()
        } else {
            self.collect_seed_page_views(target, &missing_coords, &receipt)?
        };
        if !missing_coords.is_empty() {
            let (allocated, allocated_amounts) = if preview {
                let Some(color) = self.stamp.try_alloc_preview_slots(&self.device, encoder, storage, missing_coords.len()) else {
                    self.stamp.clear_preview();
                    return Ok(PixelRect::EMPTY);
                };
                let Some(amounts) = self.stamp.try_alloc_preview_slots(&self.device, encoder, StorageMode::Scalar, missing_coords.len()) else {
                    if let Some(pool) = self.stamp.preview_pools[storage.index()].as_mut() {
                        pool.retire_on_submit(encoder.submission(), color);
                    }
                    self.stamp.clear_preview();
                    return Ok(PixelRect::EMPTY);
                };
                (
                    color.into_iter().map(|slot| SlotRef { block: 0, slot }).collect::<Vec<_>>(),
                    amounts.into_iter().map(|slot| SlotRef { block: 0, slot }).collect::<Vec<_>>(),
                )
            } else {
                let scalar_reserve = {
                    let active = self.stamp.active.as_ref().unwrap();
                    scalar_page_reserve(&active.style, active.is_mask, storage)
                };
                let color = self.alloc_stamp_slots(encoder, storage, &missing_coords, 16)?;
                let amounts = self.alloc_stamp_slots(encoder, StorageMode::Scalar, &missing_coords, scalar_reserve)?;
                (color, amounts)
            };
            let (mut seeded_by_page, mut clear_empty) = (IdMap::<[u32; 2], (u32, Vec<[u32; 4]>)>::default(), Vec::new());
            let mut clear_amounts = Vec::with_capacity(allocated_amounts.len());
            {
                let active = self.stamp.active.as_mut().unwrap();
                for ((coord, slot_ref), amount_ref) in missing_coords.into_iter().zip(allocated).zip(allocated_amounts) {
                    active.insert_slot(None, preview, coord, slot_ref);
                    active.insert_slot(Some(WET_AMOUNT), preview, coord, amount_ref);
                    clear_amounts.push((None, amount_ref));
                    if blended {
                        clear_empty.push((None, slot_ref));
                    } else {
                        seeded_by_page
                            .entry(slot_page(coord))
                            .or_insert_with(|| (slot_ref.block, Vec::new()))
                            .1
                            .push([coord[0] % 4, coord[1] % 4, slot_ref.slot, 0]);
                    }
                }
            }
            self.dispatch_slot_ops(encoder, StorageMode::Scalar, preview, &clear_amounts);
            if !seeded_by_page.is_empty() {
                self.dispatch_seed_color_slots(encoder, storage, preview, 0, &page_views, seeded_by_page, &mut clear_empty);
            }
            if !clear_empty.is_empty() {
                self.dispatch_slot_ops(encoder, storage, preview, &clear_empty);
            }
        }

        let mut total_damage = PixelRect::EMPTY;
        let (mut batch_page_rects, mut batch_page_slots, mut batch_pages) = (IdMap::default(), IdMap::default(), BTreeSet::new());
        let mut prepared_chunks = Vec::with_capacity(binned_chunks.len());
        let (mut initialized, mut cursor, mut pending_group, reservoir_buf, walk_weights) = {
            let wet = self.stamp.active.as_ref().unwrap().wet_mix.as_ref().unwrap();
            (wet.initialized, wet.cursor, wet.pending_group.clone(), wet.reservoir.clone(), wet.walk_weights.clone())
        };
        {
            let active = self.stamp.active.as_ref().unwrap();
            let slot_lookup = |c: [u32; 2]| active.slot_at(None, preview, c);
            let amount_lookup = |c: [u32; 2]| active.slot_at(Some(WET_AMOUNT), preview, c).unwrap();
            for (chunk, binned) in binned_chunks {
                if let Some(sub) = sub_range && !sub.is_first {
                    let Some(carry) = pending_group.as_ref() else { continue; };
                    let jobs = build_wet_jobs(&binned, carry.plots.len() as u32, |c| slot_lookup(c).expect("wet slot exists"), amount_lookup);
                    if !jobs.is_empty() {
                        prepared_chunks.push(PreparedWetMicrobatch {
                            pickups: Vec::new(), initialized: true, jobs, tile_size: binned.tile_size,
                            accum_flags: carry.accum_flags, plots: carry.plots.clone(), varying_plots: carry.varying_plots,
                        });
                    }
                    if sub.is_last { pending_group = None; }
                } else {
                    let Some((pickups, plots, varying_plots, jobs)) =
                        prepare_wet_microbatch(&style, space, chunk, extent, &mut cursor, &binned, usize::MAX, slot_lookup, amount_lookup)
                    else { continue; };
                    let accum_flags = accum_flags(&style, &binned);
                    if let Some(sub) = sub_range {
                        pending_group = (!sub.is_last).then(|| WetGroupCarry { plots: plots.clone(), varying_plots, accum_flags });
                    }
                    prepared_chunks.push(PreparedWetMicrobatch {
                        pickups, initialized, jobs, tile_size: binned.tile_size, accum_flags, plots, varying_plots,
                    });
                    initialized = true;
                }
                for dab in chunk {
                    if !dab_is_fed(style.rendering.accumulation, dab) { continue; }
                    if let Some((mut x0, mut y0, mut x1, mut y1)) = layer_render::stamp_dab_pixel_bounds_for_style(dab, &style, extent, 0) {
                        if let Some(([cx0, cy0, cx1, cy1], _)) = tile_clip {
                            (x0, y0, x1, y1) = (x0.max(cx0), y0.max(cy0), x1.min(cx1), y1.min(cy1));
                        }
                        if x0 < x1 && y0 < y1 {
                            let rect = PixelRect::new(x0, y0, x1, y1);
                            record_rect_pages(&mut batch_page_rects, rect);
                            record_rect_page_slots(&mut batch_page_slots, rect);
                        }
                    }
                }
                for &slot_coord in &binned.touched_slots { insert_slot_pages(&mut batch_pages, slot_coord, 0, extent); }
                for (_, origin, _) in &binned.sub_tiles {
                    total_damage = total_damage.union(PixelRect::new(origin[0], origin[1], (origin[0] + binned.tile_size).min(extent[0]), (origin[1] + binned.tile_size).min(extent[1])));
                }
            }
        }
        {
            let wet = self.stamp.active.as_mut().unwrap().wet_mix.as_mut().unwrap();
            (wet.initialized, wet.cursor, wet.pending_group) = (initialized, cursor, pending_group);
        }
        if !prepared_chunks.is_empty() {
            let empty_pool = self.preview_buf("stamp wet empty pool", 16, wgpu::BufferUsages::STORAGE);
            let pt = paper_tooth_binding(&paper_tooth, &style, [1.0, 1.0, 0.0, 0.0]);
            if preview {
                let pool_buf = self.stamp.preview_pools[storage.index()].as_ref().map_or(&empty_pool, SlotPool::buffer);
                let amount_buf = self.stamp.preview_pools[StorageMode::Scalar.index()].as_ref().map_or(&empty_pool, SlotPool::buffer);
                self.dispatch_wet_microbatches(
                    encoder, &style, extent, is_f32, grain_tile, grain_axes, grain_depth, grain_lod, &grain_view, pt, &tip.view, second_view.as_ref(), &selection,
                    |_| pool_buf, |_| amount_buf, &reservoir_buf, walk_weights.as_ref(), &prepared_chunks,
                );
            } else {
                let color_pool = self.stamp.pools[storage.index()].as_ref();
                let scalar_pool = self.stamp.pools[StorageMode::Scalar.index()].as_ref();
                self.dispatch_wet_microbatches(
                    encoder, &style, extent, is_f32, grain_tile, grain_axes, grain_depth, grain_lod, &grain_view, pt, &tip.view, second_view.as_ref(), &selection,
                    |b| color_pool.and_then(|p| p.try_buffer(b).or_else(|| p.any_buffer())).unwrap_or(&empty_pool),
                    |b| scalar_pool.and_then(|p| p.try_buffer(b).or_else(|| p.any_buffer())).unwrap_or(&empty_pool),
                    &reservoir_buf, walk_weights.as_ref(), &prepared_chunks,
                );
            }
        }
        if total_damage.is_empty() {
            if prepared_chunks.is_empty() && need_new && sub_range.is_none() && !second_opens {
                self.stamp.active = None;
            } else if let Some(active) = self.stamp.active.as_mut() {
                if preview { active.last_preview_submission = Some(receipt); } else { active.last_submission = Some(receipt); }
            }
            return Ok(PixelRect::EMPTY);
        }
        batch_pages.extend(batch_page_rects.keys().copied());
        let generation = self.stamp.bump_generation();
        if let Some(active) = self.stamp.active.as_mut() {
            active.record_batch_pages(preview, &batch_pages, &batch_page_rects, &batch_page_slots, total_damage, generation, receipt);
        }
        self.stamp.note_frame_page_damage(target, &batch_page_rects);
        self.stamp.note_frame_page_slots(target, &batch_page_slots);
        Ok(total_damage)
    }

    fn encode_stamp_resolve_pass(
        &mut self,
        encoder: &mut submission::CommandEncoder,
        label: &str,
        jobs: &[StampResolveJob],
    ) -> Result<(), GpuRasterError> {
        let job_refs: Vec<&StampResolveJob> = jobs.iter().collect();
        let staged = self.stage_stamp_resolve_jobs(encoder, &job_refs)?;
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some(label),
            timestamp_writes: None,
        });
        #[cfg(test)]
        crate::test_support::PassCounts { stamp_resolve_passes: 1, ..Default::default() }.record();
        for (job, prepared) in jobs.iter().zip(&staged) {
            job.encode(&mut pass, &self.pipelines.stamp, prepared, false);
            #[cfg(test)]
            crate::test_support::record_stamp_merge(job.page_origin(), job.write_rect(), job.dispatch);
        }
        Ok(())
    }

    pub(crate) fn stamp_merge_backing_failure(&self) -> Option<layer_core::raster::RasterFailure> {
        self.raster_worker_failure().or_else(|| {
            self.stamp
                .merging
                .as_ref()?
                .destinations
                .iter()
                .find_map(StagedDestination::backing_failure)
        })
    }
    pub(crate) fn stamp_merge_source_failure(&self) -> Option<String> {
        self.stamp.merging.as_ref()?.piece_inputs.as_ref()?.2.failure(self)
    }
    pub(crate) fn fail_stamp_merge(&mut self, reason: &str, pub_rev: Option<&RasterRevision>) {
        self.stamp.fail_merge(reason);
        if let Some(pub_rev) = pub_rev && pub_rev.try_data().is_none() {
            let _ = pub_rev.publish(Err(reason.to_owned()));
        }
    }
    pub(crate) fn stamp_merge_wait(&self) -> Option<crate::frame_demand::Input> {
        use crate::frame_demand::{Input, Outstanding};
        let m = self.stamp.merging.as_ref()?;
        if self.stamp_merge_backing_failure().is_some() || self.stamp_merge_source_failure().is_some() {
            return None;
        }
        if let Some(Outstanding::Blocked(input)) = self.lane_hold().and_then(|w| w.demand(self)) {
            return Some(input);
        }
        let wake_gpu = || {
            if let Some(w) = &self.preparation_wake {
                self.device.on_next_completion(w);
            }
            Input::Gpu
        };
        let wake_worker = || {
            if let Some(b) = self.raster_backing_landed() {
                b.pending_with(self.preparation_wake.as_ref());
            }
            Input::Residency
        };
        match &m.wait {
            MergeWait::Compile
                if m.piece_inputs.as_ref().is_some_and(|(_, _, a)| {
                    a.pending().filter_map(|p| p.pipeline(&self.scene_pipelines.source)).any(|p| !p.ready())
                }) =>
            {
                return Some(Input::Compile);
            }
            MergeWait::Decode if self.stamp_merge_decode_waiting(m) => {
                return Some(Input::Decode);
            }
            MergeWait::Upload if self.source_tiles.borrow().uploads_full(residency::Class::Authored) => {
                return Some(wake_gpu());
            }
            MergeWait::Gpu(sub) if sub.pending() => return Some(wake_gpu()),
            _ => {}
        }
        if m.next_page >= m.pages.len() {
            return m
                .capture
                .as_ref()
                .is_some_and(|c| c.output_count() > 0 && !self.raster_can_accept(c.storage_bytes()))
                .then(wake_worker);
        }
        let tile = self.native_key_bytes(layer_core::raster::TileKey {
            plane: stamp_plane(m.stroke.is_mask),
            coordinate: [0; 2]
        });
        let need = self.stamp_capture_part_bytes(
            (m.pages.len() - m.next_page).min(m.capture_part_tiles.max(1)),
            m.stroke.is_mask,
        );
        if let (Some(cap), Some(ret)) = (&m.capture, &m.returned)
            && cap.window_capacity(tile) == 0
            && (if cap.output_count() > 0 {
                !self.raster_can_accept(cap.storage_bytes())
            } else {
                cap.available_bytes(ret) < need
            })
        {
            return Some(wake_worker());
        }
        if m.destinations.len() >= m.max_destinations && !m.destinations.iter().any(StagedDestination::reusable) {
            if m.destinations
                .iter()
                .any(|d| d.tile.as_ref().is_some_and(|t| matches!(t.try_backing(), Some(Ok(_)))))
            {
                return Some(wake_gpu());
            }
            return (!m.capture.as_ref().is_some_and(|c| c.output_count() > 0 && self.raster_can_accept(c.storage_bytes())))
                .then(wake_worker);
        }
        None
    }
    fn stamp_merge_decode_waiting(&self, m: &MergingStampStroke) -> bool {
        let Some((_, queue)) = self.moving_decode.as_ref() else {
            return false;
        };
        if queue.ready() {
            return false;
        }
        let Some((_, _, accepted)) = m.piece_inputs.as_ref() else {
            return false;
        };
        let needs_decode = |p: &Arc<crate::scene::sources::PendingTile>| !p.ready() && p.failure(self).is_none();
        let own_decoding = accepted
            .pending()
            .filter(|p| needs_decode(p))
            .any(|p| p.decode().is_some_and(|key| queue.decodes(&key)));
        own_decoding || (!queue.has_room() && queue.pending() && accepted.pending().any(needs_decode))
    }
    pub(crate) fn stamp_merge_ready(&self) -> bool {
        self.stamp_merge_wait().is_none()
    }
    fn rollback_committed_merge(&mut self, mut c: CommittedMergeRollback) {
        let (target, is_mask) = (c.merging.stroke.target, c.merging.stroke.is_mask);
        if let Some(scene) = &self.scene {
            scene.drop_work_of(target);
        }
        if c.replaced_predecessor {
            self.stamp.predecessor = c.prev_predecessor.take();
        }
        if let (Some((rev, contents)), Some(cur)) =
            (c.prev_target.take(), self.raster.as_mut().and_then(|r| r.targets.get_mut(&target)))
        {
            (cur.revision, cur.contents) = (rev, contents);
        }
        if let (Some(native), Some(prev)) = (self.native_edit.as_mut(), c.prev_backing.take()) {
            match prev {
                Some(d) => {
                    native.backing.insert(target, d);
                }
                None => {
                    native.backing.remove(&target);
                }
            }
        }
        if is_mask {
            c.merging.destinations = c
                .adopted
                .into_iter()
                .filter_map(|(coord, tile, written, submission)| {
                    Some(StagedDestination {
                        coord,
                        surface: DestinationSurface::Mask(self.layer_masks.pages.remove(&(target, coord))?),
                        tile,
                        written,
                        submission
                    })
                })
                .collect();
            for (coord, old) in c.restore_masks {
                self.layer_masks.pages.insert((target, coord), old);
            }
        } else if let Some(layer) = self.paint_layers.iter_mut().find(|l| l.id == target) {
            let mut returned_spares: IdMap<[u32; 2], resident::Resident<crate::PageSurface>> =
                IdMap::default();
            c.merging.destinations = c
                .adopted
                .into_iter()
                .filter_map(|(coord, tile, written, submission)| {
                    let idx = layer.pages.index_of(coord)?;
                    let mut page = layer.pages.swap_remove(idx);
                    if let Some(spare) = page.secondary.take() {
                        returned_spares.insert(coord, spare);
                    }
                    page.active_secondary = false;
                    Some(StagedDestination {
                        coord,
                        surface: DestinationSurface::Color(Box::new(page)),
                        tile,
                        written,
                        submission
                    })
                })
                .collect();
            for mut old in c.restore_paint {
                if old.secondary.is_none()
                    && let Some(spare) = returned_spares.remove(&old.coordinate)
                {
                    old.secondary = Some(spare);
                }
                layer.pages.push(old);
            }
        }
        if let (Some(cap), Some(fin)) = (c.merging.capture.as_mut(), c.final_capture.take()) {
            cap.restore_stamp_window(fin);
        }
        self.stamp.merging = Some(*c.merging);
    }
    fn reclaim_stamp_sources(&mut self, only_ready: bool) {
        let Some(merging) = self.stamp.merging.as_mut() else { return; };
        merging.consumed.retain_mut(|batch| {
            let ended = match &batch.submission {
                Some(sub) => if only_ready { !sub.pending() } else { sub.discarded() },
                None => !only_ready,
            };
            if !ended { return true; }
            let direct = batch.submission.as_ref().is_some_and(submission::Submission::complete);
            self.source_tiles.borrow_mut().reclaim_consumed(&mut batch.tiles, direct);
            let returned = std::mem::take(&mut batch.slot_bytes);
            merging.source_reserve.merge(self.raster_tiers.admitted.wanting(residency::Class::Authored, returned).overcommit());
            direct && !batch.tiles.is_empty()
        });
    }
    pub(crate) fn reconcile_stamp_frame(&mut self) {
        if let Some(mut mcp) = self.stamp.merge_checkpoint.take() {
            if mcp.submission.discarded() {
                if let Some(committed) = mcp.committed.take() {
                    self.rollback_committed_merge(committed);
                }
                if let Some(m) = self.stamp.merging.as_mut() {
                    if let (Some(cap), Some(h)) = (m.capture.as_mut(), mcp.pending_handoff.take()) {
                        cap.restore_stamp_window(h);
                    }
                    if let Some(cap) = m.capture.as_mut() {
                        cap.rollback_outputs(mcp.prev_capture_outputs);
                    }
                    for (key, prev) in mcp.prev_candidate_tiles.into_iter().rev() {
                        match prev {
                            Some(t) => {
                                m.candidate.tiles.insert(key, t);
                            }
                            None => {
                                m.candidate.tiles.remove(&key);
                            }
                        }
                    }
                    let mut tail: Vec<_> =
                        m.destinations.drain(mcp.prev_dest_len.saturating_sub(mcp.reused.len())..).collect();
                    for (idx, (coord, tile, written, submission)) in mcp.reused.into_iter().rev() {
                        if let Some(mut d) = tail.pop() {
                            if let DestinationSurface::Color(p) = &mut d.surface {
                                p.coordinate = coord;
                            }
                            m.destinations.insert(
                                idx.min(m.destinations.len()),
                                StagedDestination { coord, surface: d.surface, tile, written, submission }
                            );
                        }
                    }
                    m.spare_destinations.extend(tail.into_iter().map(|d| SpareDestination { surface: d.surface, fresh: false }));
                    (m.next_page, m.stroke.last_submission) = (mcp.prev_next_page, mcp.prev_last_submission);
                    if mcp.started_this_frame || !matches!(m.wait, MergeWait::Compile | MergeWait::Decode) {
                        (m.piece_inputs, m.wait) = (None, MergeWait::None);
                    }
                }
                if self.stamp.merging.as_ref().is_some_and(|m| m.piece_inputs.is_none()) { self.reclaim_stamp_sources(false); }
                self.source_receipt = None;
                if mcp.started_this_frame && let Some(mut m) = self.stamp.merging.take() {
                    if let Some((pub_rev, _)) = m.publication.take() && pub_rev.try_data().is_none() {
                        let _ = pub_rev.publish(Err("Native raster backing was abandoned".into()));
                    }
                    let (min, mut budget) = (self.stamp_finish_base(m.stroke.is_mask), m.dest_budget);
                    if let (Some(mut cap), Some(ret)) = (m.capture.take(), m.returned.take()) {
                        cap.reclaim_into(&mut budget, &ret);
                    }
                    m.destinations.clear();
                    m.spare_destinations.clear();
                    m.stroke.finish_reserve = budget.split(min).map(|mut reserve| { reserve.merge(m.source_reserve); reserve });
                    self.commit_raster_working(budget);
                    self.stamp.active = Some(m.stroke);
                }
            } else if mcp.submission.submitted() {
                if let Some(h) = mcp.pending_handoff.take().filter(|c| c.output_count() > 0) {
                    let _ = self.submit_private_tiles(h);
                }
                if let Some(mut c) = mcp.committed.take() {
                    let err = c
                        .final_capture
                        .take()
                        .filter(|cap| cap.output_count() > 0)
                        .and_then(|cap| self.submit_private_tiles(cap).err());
                    if let Some((pub_rev, data)) = c.publish_revision.take() && pub_rev.try_data().is_none() {
                        let _ = match err {
                            Some(e) => pub_rev.publish(Err(e.to_string())),
                            None => pub_rev.publish(Ok((*data).clone()))
                        };
                    }
                    self.stamp.retire_stroke(c.merging.stroke, Some(mcp.submission));
                }
                self.prepare_stamp_destinations();
            } else {
                self.stamp.merge_checkpoint = Some(mcp);
            }
        }
        self.stamp.reconcile_pools();
    }
    fn create_stamp_destination(&mut self, coordinate: [u32; 2]) -> Option<DestinationSurface> {
        let is_mask = self.stamp.merging.as_ref()?.stroke.is_mask;
        let bytes = self.stamp_dest_bytes(is_mask);
        drop(self.stamp.merging.as_mut()?.dest_budget.split(bytes)?);
        Some(if is_mask {
            DestinationSurface::Mask(MaskPage::new(&self.device, &self.raster_tiers.paint))
        } else {
            let mut page = self.create_page(coordinate, "stamp merge destination");
            page.primary_needs_clear = false;
            DestinationSurface::Color(Box::new(page))
        })
    }
    fn prepare_stamp_destinations(&mut self) {
        let target = self.frame_pace.step_hint(crate::frame_pace::FinishKind::StampMerge);
        while let Some(&coordinate) = self.stamp.merging.as_ref().and_then(|m| {
            let spares = m.spare_destinations.len();
            (spares < target && m.destinations.len() + spares < m.max_destinations)
                .then(|| m.pages.get(m.next_page + spares))
                .flatten()
        }) {
            let Some(surface) = self.create_stamp_destination(coordinate) else { break };
            self.stamp.merging.as_mut().unwrap().spare_destinations.push(SpareDestination { surface, fresh: true });
        }
    }
    pub(crate) fn begin_stamp_merge(
        &mut self,
        encoder: &mut submission::CommandEncoder,
        target: SourceTarget,
        stroke_id: StrokeId,
        scene: Option<crate::SceneView<'_>>,
        stamp_publication: Option<(SourceTarget, &RasterRevision)>
    ) -> Result<PixelRect, GpuRasterError> {
        self.reconcile_stamp_frame();
        if self.stamp.merge_pending() {
            return Err(GpuRasterError::Invariant(
                "stamp stroke cannot finish while another stamp merge is pending",
            ));
        }
        self.stamp.clear_preview();
        if self.stamp.active.as_ref().is_some_and(|s| {
            s.target != target
                || s.stroke_id != stroke_id
                || s.total_bounds().is_empty()
                || s.committed_pages.is_empty()
        }) {
            self.stamp.record_frame_checkpoint(encoder.submission(), true);
            return Ok(PixelRect::EMPTY);
        }
        if self.stamp.active.as_ref().is_some_and(|s| {
            s.target == target
                && s.stroke_id == stroke_id
                && s.style.pooled_contact
                && self.native_edit.is_none()
        }) {
            return Err(GpuRasterError::Invariant(
                "pooled contact merge requires bounded native capture",
            ));
        }
        self.stamp.record_frame_checkpoint(encoder.submission(), false);
        let Some(mut stroke) = self.stamp.active.take() else {
            return Ok(PixelRect::EMPTY);
        };
        let (is_mask, bounds, prev_last_submission) =
            (stroke.is_mask, stroke.total_bounds(), stroke.last_submission.clone());
        let (pages, plane) = (stroke.committed_pages.iter().copied().collect::<Vec<_>>(), stamp_plane(is_mask));
        let selection_intent = self.raster_intent(target, plane, pages[0]).ok();
        let candidate = self
            .raster
            .as_ref()
            .and_then(|r| r.targets.get(&target))
            .map(|c| (**c.contents.data()).clone())
            .unwrap_or_default();
        let publication = stamp_publication
            .filter(|(t, r)| *t == target && r.try_data().is_none())
            .map(|(_, r)| (r.clone(), true))
            .or_else(|| {
                scene
                    .and_then(|s| s.raster(target))
                    .filter(|r| r.try_data().is_none())
                    .map(|r| (r.clone(), false))
            });
        if let Some((pub_rev, _)) = &publication && self.native_edit.is_some() {
            pub_rev.reserve_pending_bytes(
                (pages.len() as u64).saturating_mul(
                    layer_core::raster::TileBlob::max_compressed_len(plane.descriptor(self.document_color()))
                        .unwrap_or(0) as u64
                )
            );
        }
        let _ = self.source_tiles.borrow_mut().prepare_transfer(&self.device, self.document_color.space)?;
        let (dest_bytes, source_need) = (self.stamp_dest_bytes(is_mask), self.stamp_source_reserve_bytes(target, scene));
        let finish_min = self.stamp_finish_base(is_mask).saturating_add(source_need);
        let mut budget = match stroke.finish_reserve.take() {
            Some(r) if r.bytes() >= finish_min => r,
            other => {
                if let Some(r) = other {
                    self.commit_raster_working(r);
                }
                match self.admit_raster_working(finish_min, crate::frame_demand::Allowance::Fresh) {
                    Ok(r) => r,
                    Err(blocked) => {
                        self.stamp.active = Some(stroke);
                        return Err(crate::frame_demand::Waiting::error(blocked));
                    }
                }
            }
        };
        let source_reserve = budget.split(source_need).unwrap();
        if let Some(extra) = self.free_stamp_window(pages.len(), budget.bytes(), 0, is_mask) {
            budget.merge(extra);
        }
        let want_capture = self.native_edit.is_some()
            && (publication.is_some() || (pages.len() as u64).saturating_mul(dest_bytes) > budget.bytes());
        let plan = if want_capture {
            self.stamp_window_plan(budget.bytes(), pages.len(), dest_bytes, is_mask)?
        } else {
            crate::raster::native_edit::StampWindowPlan {
                max_destinations: pages.len(),
                capture_bytes: 0,
                part_tiles: pages.len().max(1),
            }
        };
        let (capture_alloc, dest_budget) = (
            budget.split(plan.capture_bytes).unwrap(),
            budget.split((plan.max_destinations as u64).saturating_mul(dest_bytes)).unwrap(),
        );
        if budget.bytes() > 0 {
            self.commit_raster_working(budget);
        }
        let (capture, returned) = if want_capture {
            let (c, r) = self.open_stamp_capture(
                capture_alloc,
                plan.max_destinations,
                pages.len(),
                plan.part_tiles,
                is_mask,
            )?;
            (Some(c), Some(r))
        } else {
            self.commit_raster_working(capture_alloc);
            (None, None)
        };
        let page_count = pages.len();
        let merging = MergingStampStroke {
            stroke,
            pages,
            next_page: 0,
            publication,
            selection_intent,
            candidate,
            destinations: Vec::with_capacity(plan.max_destinations),
            spare_destinations: Vec::new(),
            max_destinations: plan.max_destinations,
            dest_budget,
            source_reserve,
            consumed: Vec::new(),
            capture,
            capture_part_tiles: plan.part_tiles,
            returned,
            piece_inputs: None,
            wait: MergeWait::None
        };
        self.stamp.merge_checkpoint = Some(MergeCheckpoint::open(
            encoder.submission(),
            true,
            &merging,
            prev_last_submission
        ));
        self.stamp.merging = Some(merging);
        let Some(mut guard) = (page_count <= plan.max_destinations)
            .then(|| self.frame_pace.reserve_inline(crate::frame_pace::FinishKind::StampMerge, page_count))
            .flatten()
        else {
            return Ok(PixelRect::EMPTY);
        };
        let earlier = self.device.latest_completion(&self.queue);
        match self.step_stamp_merge_pages(encoder, page_count) {
            Ok(step) => {
                if step.pages > 0 {
                    guard.adjust(step.pages, false);
                    crate::frame_pace::FramePace::attach_finish(guard, encoder, earlier, web_time::Instant::now());
                }
                Ok(if self.stamp.merge_pending() { PixelRect::EMPTY } else { bounds })
            }
            Err(err) if err.is_preparation_pending() => Ok(PixelRect::EMPTY),
            Err(GpuRasterError::Color(reason)) if self.stamp_merge_source_failure().is_some() => {
                self.fail_stamp_merge(&reason, stamp_publication.map(|(_, r)| r));
                Ok(bounds)
            }
            Err(err) => {
                self.stamp.cancel_merge();
                Err(err)
            }
        }
    }
    #[cfg(test)]
    pub(crate) fn step_stamp_merge(
        &mut self,
        encoder: &mut submission::CommandEncoder
    ) -> Result<bool, GpuRasterError> {
        let cap = self.frame_pace.step_hint(crate::frame_pace::FinishKind::StampMerge);
        self.step_stamp_merge_pages(encoder, cap).map(|step| step.stepped)
    }
    fn flush_stamp_window_now(&mut self, defer: bool) -> Result<bool, GpuRasterError> {
        let ready = self
            .stamp
            .merging
            .as_ref()
            .and_then(|m| m.capture.as_ref())
            .is_some_and(|c| c.output_count() > 0 && self.raster_can_accept(c.storage_bytes()));
        if !ready {
            return Ok(false);
        }
        let handoff = {
            let m = self.stamp.merging.as_mut().unwrap();
            m.capture.as_mut().unwrap().flush_stamp_window(m.returned.as_ref().unwrap())
        };
        if defer {
            self.stamp.merge_checkpoint.as_mut().unwrap().pending_handoff = Some(handoff);
            return Ok(true);
        }
        if let Some(mcp) = self.stamp.merge_checkpoint.as_mut() {
            mcp.prev_capture_outputs = 0;
        }
        self.submit_private_tiles(handoff).map(|()| true)
    }
    fn stamp_window_bytes(&self, pages: usize, is_mask: bool) -> u64 {
        (pages as u64)
            .saturating_mul(self.stamp_dest_bytes(is_mask))
            .saturating_add(self.stamp_full_capture_bytes(pages, is_mask))
    }
    fn free_stamp_window(&mut self, pages: usize, held: u64, shared: u64, is_mask: bool) -> Option<residency::Reservation> {
        let window = self.stamp_window_bytes(pages, is_mask).min(layer_core::raster::MAX_PUBLICATION_BYTES).saturating_sub(held);
        let free = self.fresh_raster_headroom(window.saturating_mul(2).saturating_add(shared));
        let mut ask = window.min(free.saturating_sub(shared) / 2);
        while ask > 0 {
            if let Some(extra) = self.admit_free_raster(ask) {
                return Some(extra);
            }
            ask /= 2;
        }
        None
    }
    fn widen_stamp_window(&mut self, remaining: usize, is_mask: bool) {
        let tile = self.stamp_tile_bytes(is_mask);
        let target = self.frame_pace.step_hint(crate::frame_pace::FinishKind::StampMerge);
        let m = self.stamp.merging.as_ref().unwrap();
        let open = m.max_destinations;
        if open >= remaining.min(target)
            || m.capture.as_ref().is_none_or(|c| c.output_count() > 0 || c.window_capacity(tile) > 0)
        {
            return;
        }
        let held = self.stamp_window_bytes(open, is_mask);
        let Some(mut extra) = self.free_stamp_window(remaining, held, held, is_mask) else { return };
        let dest_bytes = self.stamp_dest_bytes(is_mask);
        if let Ok(plan) = self.stamp_window_plan(extra.bytes(), remaining - open, dest_bytes, is_mask) {
            let m = self.stamp.merging.as_mut().unwrap();
            m.dest_budget.merge(extra.split((plan.max_destinations as u64).saturating_mul(dest_bytes)).unwrap());
            m.capture.as_mut().unwrap().extend_stamp_window(extra.split(plan.capture_bytes).unwrap());
            m.max_destinations += plan.max_destinations;
            m.capture_part_tiles = m.capture_part_tiles.max(plan.part_tiles);
            let slots = m.max_destinations;
            self.reserve_stamp_scratch(is_mask, slots);
        }
        if extra.bytes() > 0 {
            self.commit_raster_working(extra);
        }
    }
    fn reopen_merge_capture(&mut self, remaining: usize, is_mask: bool) -> Result<bool, GpuRasterError> {
        self.widen_stamp_window(remaining, is_mask);
        let (mut cap, ret, part_tiles) = {
            let m = self.stamp.merging.as_mut().unwrap();
            (m.capture.take().unwrap(), m.returned.clone().unwrap(), m.capture_part_tiles)
        };
        let ok = self.reopen_stamp_capture(&mut cap, &ret, remaining, part_tiles, is_mask);
        self.stamp.merging.as_mut().unwrap().capture = Some(cap);
        ok
    }
    pub(crate) fn step_stamp_merge_pages(
        &mut self,
        encoder: &mut submission::CommandEncoder,
        max_pages: usize
    ) -> Result<MergeStep, GpuRasterError> {
        let Some(merging) = self.stamp.merging.as_ref() else {
            return Ok(MergeStep { stepped: false, pages: 0 });
        };
        let (target, is_mask, has_capture, plane) = (
            merging.stroke.target,
            merging.stroke.is_mask,
            merging.capture.is_some(),
            stamp_plane(merging.stroke.is_mask)
        );
        if let Some(failure) = self.stamp_merge_backing_failure() {
            return Err(GpuRasterError::Effect(failure.to_string()));
        }
        if let Some(intent) = merging.selection_intent.as_ref() {
            self.validate_raster_intent(target, intent)?;
        }
        if !is_mask && !self.paint_layers.iter().any(|l| l.id == target) {
            return Err(GpuRasterError::MissingPaintLayer(target));
        }
        if self.stamp.merge_checkpoint.is_none() {
            let m = self.stamp.merging.as_ref().unwrap();
            self.stamp.merge_checkpoint = Some(MergeCheckpoint::open(
                encoder.submission(),
                false,
                m,
                m.stroke.last_submission.clone()
            ));
        }
        let transfer = self.source_tiles.borrow_mut().prepare_transfer(&self.device, self.document_color.space)?;
        self.reclaim_stamp_sources(true);
        let tile_bytes = if has_capture {
            self.native_key_bytes(layer_core::raster::TileKey { plane, coordinate: [0; 2] })
        } else {
            0
        };
        let (next_page, total_pages) = {
            let m = self.stamp.merging.as_ref().unwrap();
            (m.next_page, m.pages.len())
        };
        if next_page >= total_pages {
            if self
                .stamp
                .merging
                .as_ref()
                .is_some_and(|m| m.capture.as_ref().is_some_and(|c| c.output_count() > 0 && !self.raster_can_accept(c.storage_bytes())))
            {
                return Err(GpuRasterError::NotReady);
            }
            let done = self.stamp.merging.take().unwrap();
            return self.commit_stamp_merge(done, encoder.submission()).map(|()| MergeStep { stepped: true, pages: 0 });
        }
        if has_capture
            && !self.reopen_merge_capture(total_pages - next_page, is_mask)?
            && (!self.flush_stamp_window_now(false)? || !self.reopen_merge_capture(total_pages - next_page, is_mask)?)
        {
            return Err(GpuRasterError::NotReady);
        }
        let mut take = {
            let m = self.stamp.merging.as_ref().unwrap();
            let room = m.max_destinations.saturating_sub(m.destinations.len())
                + m.destinations.iter().filter(|d| d.reusable()).count();
            (total_pages - next_page)
                .min(max_pages)
                .min(room)
                .min(m.capture.as_ref().map_or(usize::MAX, |c| c.window_capacity(tile_bytes)))
        };
        if take == 0 {
            let _ = self.flush_stamp_window_now(false)?;
            let sub = self.stamp.merging.as_ref().unwrap().destinations.iter().find_map(|d| {
                (d.tile.as_ref().is_some_and(|t| matches!(t.try_backing(), Some(Ok(_))))
                    && d.submission.pending())
                .then(|| d.submission.clone())
            });
            self.stamp.merging.as_mut().unwrap().wait = sub.map_or(MergeWait::None, MergeWait::Gpu);
            return Err(GpuRasterError::NotReady);
        }
        self.stamp.merging.as_mut().unwrap().wait = MergeWait::None;
        let receipt = encoder.submission();
        if let Some((_, len, _)) = self
            .stamp
            .merging
            .as_ref()
            .unwrap()
            .piece_inputs
            .as_ref()
            .filter(|(s, l, _)| *s == next_page && *l <= take)
        {
            take = *len;
        } else {
            self.stamp.merging.as_mut().unwrap().piece_inputs = None;
            let declare_n = |this: &Self, n: usize| {
                crate::scene::sources::declare(
                    crate::scene::sources::Inputs::default(),
                    crate::scene::sources::Declaration::raw(None, None, Some(receipt.clone())),
                    |inputs| {
                        for &c in &this.stamp.merging.as_ref().unwrap().pages[next_page..next_page + n] {
                            if is_mask {
                                let _ = inputs.raw_scalar(this, target, plane, c)?;
                            } else {
                                let _ = inputs.raw_native_color(this, target, c)?;
                            }
                        }
                        Ok(())
                    }
                )
            };
            let mut declared = declare_n(self, take)?;
            if declared.additional_bytes(&self.source_tiles.borrow()) > self.scene_tiers.display.headroom(residency::Class::Authored) {
                let m = self.stamp.merging.as_mut().unwrap();
                if let Some(sub) = m.consumed.iter().find_map(|batch| batch.submission.clone().filter(submission::Submission::pending)) {
                    m.wait = MergeWait::Gpu(sub);
                    return Err(GpuRasterError::NotReady);
                }
            }
            let (accepted, slot_bytes) = loop {
                if let Some(accepted) = declared.accept_optional_lane(self)? { break (accepted, 0); }
                if take > 1 { take = (take / 2).max(1); declared = declare_n(self, take)?; continue; }
                let (setup_bytes, slot_bytes) = declared.additional_cost(&self.source_tiles.borrow());
                let m = self.stamp.merging.as_mut().unwrap();
                let bytes = setup_bytes.saturating_add(slot_bytes);
                let spend = bytes.min(m.source_reserve.bytes());
                debug_assert!(bytes <= m.source_reserve.bytes(), "stamp source reserve short by {} bytes", bytes - spend);
                if let Some(spent) = (spend > 0).then(|| m.source_reserve.split(spend).unwrap()) {
                    self.commit_raster_working(spent);
                }
                break (declared.accept_overdraft(self, bytes)?, slot_bytes.min(spend));
            };
            let tiles = accepted.consumed(&self.source_tiles.borrow());
            if !tiles.is_empty() {
                self.stamp.merging.as_mut().unwrap().consumed.push(ConsumedSources { tiles, slot_bytes, submission: None });
            }
            self.stamp.merging.as_mut().unwrap().piece_inputs = Some((next_page, take, accepted));
        }
        let accepted = self.stamp.merging.as_ref().unwrap().piece_inputs.as_ref().unwrap().2.clone();
        let pipes: Vec<_> = accepted
            .pending()
            .filter_map(|p| p.pipeline(&self.scene_pipelines.source))
            .cloned()
            .collect();
        let compiled = pipes.is_empty() || self.compilation.require(&pipes, crate::startup::BRUSH);
        let mut drained_queue = false;
        for pending in accepted.pending().filter(|p| !p.ready()) {
            self.source_receipt = Some(Arc::downgrade(pending));
            loop {
                let (before_p, before_r) = (self.preparation_progress, self.source_results.len());
                self.drain_image_decode(encoder)?;
                if pending.ready()
                    || (self.preparation_progress == before_p && self.source_results.len() == before_r)
                    || (drained_queue && !self.held_result_ready())
                {
                    break;
                }
            }
            drained_queue = true;
        }
        let (mut waiting_decode, mut queue_full) = (false, false);
        for pending in accepted.pending().filter(|p| !p.ready()) {
            if let Some(error) = pending.failure(self) {
                self.source_receipt = None;
                return Err(GpuRasterError::Color(error));
            }
            if !queue_full {
                self.source_receipt = Some(Arc::downgrade(pending));
                match pending.prepare(self, residency::Class::Authored) {
                    Ok(true) => {}
                    Ok(false) => queue_full = true,
                    Err(e) if e.is_preparation_pending() => {}
                    Err(e) => {
                        self.source_receipt = None;
                        return Err(e);
                    }
                }
            }
            if !pending.ready() {
                waiting_decode = true;
            }
        }
        self.source_receipt = None;
        if queue_full { self.drain_image_decodes(encoder)?; }
        let wait = if waiting_decode {
            Some(MergeWait::Decode)
        } else if !compiled {
            Some(MergeWait::Compile)
        } else if !accepted.encode(self, encoder, residency::Class::Authored)? {
            Some(MergeWait::Upload)
        } else {
            None
        };
        if let Some(wait) = wait {
            self.stamp.merging.as_mut().unwrap().wait = wait;
            return if encoder.has_work() { Ok(MergeStep { stepped: true, pages: 0 }) } else { Err(GpuRasterError::NotReady) };
        }
        let mut accepted = self.stamp.merging.as_mut().unwrap().piece_inputs.take().unwrap().2;
        let chunk: Vec<([u32; 2], ContentName)> = {
            let m = self.stamp.merging.as_ref().unwrap();
            m.pages[next_page..next_page + take]
                .iter()
                .copied()
                .map(|c| {
                    (c, m.stroke.committed_page_names.get(&c).copied().unwrap_or_else(ContentName::fresh))
                })
                .collect()
        };
        let (mut jobs, mut batch_dests) = (Vec::with_capacity(take), Vec::with_capacity(take));
        for &(c, name) in &chunk {
            let intent = self.raster_intent(target, plane, c)?;
            let (mut base_complete, mut base_view) = (true, None);
            if let Some(read) = if is_mask {
                accepted.raw_scalar(self, target, plane, c)?
            } else {
                accepted.raw_native_color(self, target, c)?.into_iter().next().flatten()
            } {
                base_view = Some(read.sampled().take(&mut base_complete).view.clone());
            }
            let (mut surface, fresh) = {
                let m = self.stamp.merging.as_mut().unwrap();
                if m.destinations.len() + batch_dests.len() < m.max_destinations {
                    if let Some(SpareDestination { mut surface, fresh }) = m.spare_destinations.pop() {
                        surface.reset_coord(c);
                        (surface, fresh)
                    } else {
                        (
                            self.create_stamp_destination(c)
                                .ok_or(GpuRasterError::Invariant("stamp merge destination exceeds budget"))?,
                            true
                        )
                    }
                } else {
                    let idx = m
                        .destinations
                        .iter()
                        .position(StagedDestination::reusable)
                        .ok_or(GpuRasterError::Invariant("reusable stamp destination missing"))?;
                    let mut old = m.destinations.remove(idx);
                    if let Some(mcp) = self.stamp.merge_checkpoint.as_mut() {
                        mcp.reused.push((idx, (old.coord, old.tile, old.written, old.submission)));
                    }
                    old.surface.reset_coord(c);
                    (old.surface, false)
                }
            };
            let s = &self.stamp.merging.as_ref().unwrap().stroke;
            let partial_wet = !is_mask && fresh && base_view.is_none() && base_complete && s.style.stamp_wet_mix();
            let region = if partial_wet { s.wet_merge_region(c) } else { Some(ResolveRegion::full_page()) };
            let (out_view, encoding) = match &mut surface {
                DestinationSurface::Color(page) => {
                    let write = page
                        .primary
                        .overwrite_for(&intent, &receipt)
                        .ok_or(GpuRasterError::Invariant("stamp merge paint target not writable"))?
                        .completed(base_complete);
                    if partial_wet && region.is_none_or(|r| r.slot_mask != 0xffff) {
                        write.value().clear(&self.zero_pages, encoder);
                    }
                    (write.value().view.clone(), write.encoded(name))
                }
                DestinationSurface::Mask(mask) => {
                    let write = mask
                        .pixels_mut()
                        .overwrite_for(&intent, &receipt)
                        .ok_or(GpuRasterError::Invariant("stamp mask merge target not writable"))?
                        .completed(base_complete);
                    (write.value().view.clone(), write.encoded(name))
                }
            };
            if let Some(region) = region {
                let stroke = &self.stamp.merging.as_ref().unwrap().stroke;
                jobs.push(
                    self.stamp
                        .prepare_resolve_job_for_stroke(
                            stroke,
                            false,
                            &self.empty_view,
                            &transfer,
                            self.native_edit.is_some() && !stroke.style.pooled_contact,
                            self.document_color,
                            c,
                            base_view.as_ref(),
                            &out_view,
                            0,
                            is_mask,
                            region,
                            None,
                        )
                        .ok_or(GpuRasterError::Invariant("stamp merge job missing"))?
                );
            }
            batch_dests.push((c, name, surface, encoding));
        }
        if !jobs.is_empty() {
            self.encode_stamp_resolve_pass(encoder, "stamp merge chunk", &jobs)?;
        }
        accepted.track(encoder);
        let actual = encoder.submission();
        for batch in self.stamp.merging.as_mut().unwrap().consumed.iter_mut().filter(|batch| batch.submission.is_none()) {
            self.source_tiles.borrow().refresh_consumed(&mut batch.tiles);
            batch.submission = Some(actual.clone());
        }
        if has_capture {
            let desc = plane.descriptor(self.document_color());
            let (mut items, mut tiles, mut encs, mut dests) = (
                Vec::with_capacity(take),
                Vec::with_capacity(take),
                Vec::with_capacity(take),
                Vec::with_capacity(take)
            );
            for (c, name, mut surface, encoding) in batch_dests {
                let (written, (tile, writer)) = (
                    encoding.publish(&actual),
                    layer_core::raster::RasterTile::pending_from_live(desc, ContentVersion::from(name))
                );
                let canon = match &mut surface {
                    DestinationSurface::Color(p) => p
                        .primary
                        .revise(written.version(), &actual)
                        .ok_or(GpuRasterError::Invariant("stamp destination not revisable"))?
                        .encoded(tile.content_version()),
                    DestinationSurface::Mask(m) => m.revise(written.version(), &actual)?.encoded(tile.content_version()),
                };
                items.push((surface.texture(), tile.clone(), Some(writer)));
                tiles.push(tile);
                encs.push(canon);
                dests.push((c, surface));
            }
            let mut cap = self.stamp.merging.as_mut().unwrap().capture.take().unwrap();
            let res = self.encode_stamp_native_batch(&mut cap, items, encoder);
            self.stamp.merging.as_mut().unwrap().capture = Some(cap);
            res?;
            let (after, m, mcp) = (
                encoder.submission(),
                self.stamp.merging.as_mut().unwrap(),
                self.stamp.merge_checkpoint.as_mut().unwrap()
            );
            for (((c, surface), tile), enc) in dests.into_iter().zip(tiles).zip(encs) {
                let key = layer_core::raster::TileKey { plane, coordinate: c };
                mcp.prev_candidate_tiles.push((key, m.candidate.tiles.insert(key, tile.clone())));
                m.destinations.push(StagedDestination {
                    coord: c,
                    surface,
                    tile: Some(tile),
                    written: enc.publish(&after),
                    submission: after.clone()
                });
            }
            m.stroke.last_submission = Some(after);
        } else {
            let m = self.stamp.merging.as_mut().unwrap();
            for (c, _, surface, encoding) in batch_dests {
                m.destinations.push(StagedDestination {
                    coord: c,
                    surface,
                    tile: None,
                    written: encoding.publish(&actual),
                    submission: actual.clone()
                });
            }
            m.stroke.last_submission = Some(actual);
        }
        let (done_pages, tail_bytes) = {
            let m = self.stamp.merging.as_mut().unwrap();
            m.next_page += take;
            (
                m.next_page >= m.pages.len(),
                m.capture.as_ref().filter(|c| c.output_count() > 0).map(crate::raster::NativeCapture::storage_bytes),
            )
        };
        if done_pages {
            if tail_bytes.is_some_and(|bytes| !self.raster_can_accept(bytes)) {
                return Ok(MergeStep { stepped: true, pages: take });
            }
            let done = self.stamp.merging.take().unwrap();
            return self.commit_stamp_merge(done, encoder.submission()).map(|()| MergeStep { stepped: true, pages: take });
        }
        let m = self.stamp.merging.as_ref().unwrap();
        if m.capture.as_ref().is_some_and(|c| {
            c.output_count() > 0
                && (c.window_capacity(tile_bytes) == 0
                    || m.destinations.len() >= m.max_destinations
                        && !m.destinations.iter().any(StagedDestination::reusable))
        }) {
            self.flush_stamp_window_now(true)?;
        }
        Ok(MergeStep { stepped: true, pages: take })
    }
    fn commit_stamp_merge(
        &mut self,
        mut done: MergingStampStroke,
        submission: submission::Submission
    ) -> Result<(), GpuRasterError> {
        let (target, is_mask, native, plane) = (
            done.stroke.target,
            done.stroke.is_mask,
            done.capture.is_some(),
            stamp_plane(done.stroke.is_mask)
        );
        let pred_snap = self.raster.as_ref().and_then(|r| r.targets.get(&target)).map(|c| {
            (c.revision.clone(), c.contents.clone(), c.contents.versions(), c.contents.data().clone())
        });
        let retain_old = |c: [u32; 2]| {
            !native
                || pred_snap.as_ref().is_none_or(|(_, contents, _, data)| {
                    match data.tiles.get(&layer_core::raster::TileKey { plane, coordinate: c }) {
                        Some(tile) => !matches!(tile.try_backing(), Some(Ok(_))),
                        None => contents.modified(c),
                    }
                })
        };
        let warm_set: BTreeSet<[u32; 2]> = done.destinations.iter().map(|d| d.coord).collect();
        let (mut pred_color_pages, mut pred_mask_pages) = (IdMap::default(), IdMap::default());
        let (mut adopted, mut restore_paint, mut restore_masks, destinations) = (
            Vec::with_capacity(done.destinations.len()),
            Vec::new(),
            Vec::new(),
            std::mem::take(&mut done.destinations)
        );
        let res = (|| -> Result<(), GpuRasterError> {
            if let Some(intent) = done.selection_intent.as_ref() {
                self.validate_raster_intent(target, intent)?;
            }
            if !native && destinations.iter().any(|d| !self.can_record_raster_write(target, &d.written)) {
                return Err(GpuRasterError::Invariant("authored publication does not match its target"));
            }
            if native && self.raster.as_ref().and_then(|r| r.targets.get(&target)).is_some_and(|t| !t.contents.modified_coordinates().is_empty()) {
                return Err(GpuRasterError::Invariant("captured stamp merge would drop unpublished edits"));
            }
            if is_mask {
                let mut record = |c, old: Option<MaskPage>| {
                    pred_mask_pages.insert(c, retain_old(c).then(|| old.clone()).flatten());
                    if let Some(m) = old {
                        restore_masks.push((c, m));
                    }
                };
                for d in destinations {
                    let DestinationSurface::Mask(mask) = d.surface else { unreachable!() };
                    record(d.coord, self.layer_masks.pages.insert((target, d.coord), mask));
                    self.layer_masks.previews.remove(&(target, d.coord));
                    if !native {
                        self.record_raster_write(target, d.written.clone().with_submission(submission.clone()))?;
                    }
                    adopted.push((d.coord, d.tile, d.written, d.submission));
                }
                for &c in done.pages.iter().filter(|c| !warm_set.contains(*c)) {
                    record(c, self.layer_masks.pages.remove(&(target, c)));
                    self.layer_masks.previews.remove(&(target, c));
                }
            } else {
                let li = self
                    .paint_layers
                    .iter()
                    .position(|l| l.id == target)
                    .ok_or(GpuRasterError::MissingPaintLayer(target))?;
                let mut record = |c, old: Option<crate::LayerPage>| {
                    pred_color_pages.insert(
                        c,
                        retain_old(c).then(|| old.as_ref().map(|p| p.active().texture_reference())).flatten()
                    );
                    if let Some(p) = old {
                        restore_paint.push(p);
                    }
                };
                for d in destinations {
                    let DestinationSurface::Color(mut page) = d.surface else { unreachable!() };
                    let old = match self.paint_layers[li].pages.index_of(d.coord) {
                        Some(i) => {
                            page.secondary = self.paint_layers[li].take_spare(i);
                            Some(std::mem::replace(&mut self.paint_layers[li].pages[i], *page))
                        }
                        None => {
                            self.paint_layers[li].pages.push(*page);
                            None
                        }
                    };
                    record(d.coord, old);
                    if !native {
                        self.record_raster_write(target, d.written.clone().with_submission(submission.clone()))?;
                    }
                    adopted.push((d.coord, d.tile, d.written, d.submission));
                }
                for &c in done.pages.iter().filter(|c| !warm_set.contains(*c)) {
                    record(
                        c,
                        self.paint_layers[li]
                            .pages
                            .index_of(c)
                            .map(|i| self.paint_layers[li].pages.swap_remove(i))
                    );
                }
            }
            Ok(())
        })();
        if let Err(err) = res {
            self.stamp.merge_checkpoint = None;
            self.stamp.retire_stroke(done.stroke, Some(submission));
            return Err(err);
        }
        if let Some(scene) = &self.scene {
            scene.drop_work_of(target);
        }
        let (mut prev_target, mut prev_backing, mut publish_revision, mut final_capture) = (None, None, None, None);
        if native {
            let arc = Arc::new(done.candidate.clone());
            if let Some(cur) = self.raster.as_mut().and_then(|r| r.targets.get_mut(&target)) {
                prev_target = Some((cur.revision.clone(), cur.contents.clone()));
                if let Some((pub_rev, _)) = &done.publication {
                    cur.revision = pub_rev.clone();
                    publish_revision = Some((pub_rev.clone(), arc.clone()));
                }
                cur.contents.published(arc.clone());
            }
            if let Some(regions) = &mut self.regions {
                for &c in &done.pages {
                    regions.page_written(target, c, self.document_extent);
                }
            }
            if let Some(n) = self.native_edit.as_mut() {
                prev_backing = Some(n.backing.insert(target, arc));
            }
            if let (Some(cap), Some(ret)) = (&mut done.capture, &done.returned) && cap.output_count() > 0 {
                final_capture = Some(cap.flush_stamp_window(ret));
            }
        }
        let pub_rev_pred = done.publication.as_ref().filter(|(_, priv_)| *priv_).map(|(r, _)| r.clone());
        let (replaced_predecessor, prev_predecessor) = match pred_snap {
            Some((predecessor_rev, _, versions, data)) => (
                true,
                self.stamp.predecessor.replace(PredecessorPages {
                    target,
                    stroke_id: Some(done.stroke.stroke_id),
                    predecessor_rev,
                    publication_rev: pub_rev_pred,
                    adopted: false,
                    bounds: done.stroke.total_bounds(),
                    versions,
                    data,
                    color_pages: pred_color_pages,
                    mask_pages: pred_mask_pages,
                })
            ),
            None => (false, None),
        };
        debug_assert!(!submission.submitted() && !submission.discarded() && self.stamp.merge_checkpoint.is_some());
        self.stamp.merge_checkpoint.as_mut().unwrap().committed = Some(CommittedMergeRollback {
            merging: Box::new(done),
            adopted,
            restore_paint,
            restore_masks,
            prev_target,
            prev_backing,
            prev_predecessor,
            replaced_predecessor,
            publish_revision,
            final_capture,
        });
        Ok(())
    }

    #[allow(clippy::type_complexity)]
    fn preview_sources(
        &mut self, style: &mut DabStyle, seed: Option<u64>,
    ) -> Result<(TipSource, wgpu::TextureView, [u32; 2], f32, [f32; 4], [f32; 4], f32, f32, u32), GpuRasterError> {
        let seed = seed.or_else(|| style.grain_eligibility().follows_stroke().then_some(style.grain_seed.unwrap_or(1)));
        let tip = resolve_tip_source(self, style)?;
        let (grain_view, grain_extent, paper_grain, relief, _, grain_uniform, strip_mode) = resolve_grain_source(self, style)?;
        if grain_uniform && style.sharp_grain { style.sharp_grain = false; }
        let (grain_tile, grain_axes, grain_lod) = stroke_grain_transform(style, paper_grain, grain_extent, seed);
        let grain_depth = style.grain.as_ref().map_or(0.0, |g| (g.depth * relief).clamp(0.0, 1.0));
        Ok((tip, grain_view, grain_extent, relief, grain_tile, grain_axes, grain_lod, grain_depth, strip_mode))
    }

    fn submit_preview_readback(
        &mut self,
        encoder: submission::CommandEncoder,
        readback: wgpu::Buffer,
        size: u64,
        decode: DecodeStamp,
    ) -> StampPreview {
        self.last_submission = encoder.submit(&self.queue);
        let (tx, delivery) = crate::frame_demand::Delivery::channel(self.device.loss());
        crate::raster::map_then(&self.device, None, &readback, size, decode, move |result| {
            let _ = tx.send(result);
        });
        StampPreview::Reading(delivery)
    }

    fn preview_encoder(&self, label: &str) -> submission::CommandEncoder {
        submission::CommandEncoder::new(&self.device, &wgpu::CommandEncoderDescriptor { label: Some(label) })
    }

    fn preview_buf(&self, label: &str, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label), size, usage, mapped_at_creation: false,
        })
    }

    fn init_uniform<T: PodBytes>(&self, label: &str, data: &T) -> wgpu::Buffer {
        init_buf(&self.device, label, std::slice::from_ref(data), wgpu::BufferUsages::UNIFORM)
    }

    fn swatch_ground_textures(&self, texel: [u16; 4], src_w: u32) -> SwatchGround {
        let (half_w, side) = (src_w / 2, PAGE_SIZE);
        let extent = wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 };
        let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(side * 8), rows_per_image: Some(side) };
        let upload = |label: &str, data: &[[u8; 8]]| {
            let tex = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label), size: extent, mip_level_count: 1, sample_count: 1,
                dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, view_formats: &[],
            });
            self.queue.write_texture(tex.as_image_copy(), data.as_flattened(), layout, extent);
            tex.create_view(&wgpu::TextureViewDescriptor::default())
        };
        let px: [u8; 8] = std::array::from_fn(|i| texel[i / 2].to_le_bytes()[i % 2]);
        let mut data = vec![px; (side * side) as usize];
        let left = upload("stamp swatch ground left", &data);
        let seam_cols = (half_w % side) as usize;
        let seam = (seam_cols > 0).then(|| {
            for row in data.chunks_exact_mut(side as usize) { row[seam_cols..].fill([0; 8]); }
            upload("stamp swatch ground seam", &data)
        });
        SwatchGround { texel, left, seam, half_w }
    }

    fn reuse_swatch_buf(&self, old: Option<wgpu::Buffer>, label: &str, size: u64) -> wgpu::Buffer {
        old.filter(|b| b.size() == size).unwrap_or_else(|| self.preview_buf(label, size, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST))
    }

    fn dispatch_swatch_seed(
        &self, encoder: &mut submission::CommandEncoder, pool_buf: &wgpu::Buffer, [nx, ny]: [u32; 2], is_f32: bool, g: &SwatchGround,
    ) {
        let (mut left, mut seam) = (Vec::new(), Vec::new());
        for slot in 0..nx * ny {
            let sx = slot % nx;
            if (sx + 1) * SLOT_SIDE <= g.half_w { left.push([0u32, 0, slot, 0]); }
            else if sx * SLOT_SIDE < g.half_w { seam.push([sx % 4, 0, slot, 0]); }
        }
        let pass = encoder.compute_pass();
        pass.set_pipeline(&self.pipelines.stamp.wet_seed[usize::from(is_f32)]);
        for (view, entries) in [(&g.left, &left), (g.seam.as_ref().unwrap_or(&g.left), &seam)] {
            if entries.is_empty() { continue; }
            let pbuf = self.init_uniform("stamp seed params", &[0u32, 0, entries.len() as u32, 0]);
            let sbuf = init_buf(&self.device, "stamp seed slots", entries, wgpu::BufferUsages::STORAGE);
            let bg = bindings::group(&self.device, "stamp seed", &self.pipelines.stamp.wet_seed_layout, [
                pool_buf.as_entire_binding(), pbuf.as_entire_binding(), sbuf.as_entire_binding(), wgpu::BindingResource::TextureView(view),
            ]);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(8, 8, entries.len() as u32);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn swatch_pass_sources(
        &mut self, style: &mut DabStyle, request: &BrushStampRequest, src_extent: [u32; 2],
        stroke_scale: Option<[f32; 2]>, use_paper: bool, seed: Option<u64>,
    ) -> Result<SwatchPassSources, GpuRasterError> {
        let (tip, grain_view, grain_extent, relief, mut tile, mut axes, raw_lod, depth, strip_mode) =
            self.preview_sources(style, seed)?;
        let identity = stroke_scale.is_some_and(|[sx, sy]| {
            (sx - 1.0).abs() <= 1e-5 && (sy - 1.0).abs() <= 1e-5
                && request.bounds.min.x == 0.0 && request.bounds.min.y == 0.0
        });
        let lod = if let Some([sx, sy]) = stroke_scale.filter(|_| !identity) {
            let out_lod = if style.ordered_stamp {
                let raw = (raw_lod - sx.min(sy).max(1e-6).log2()).max(0.0);
                if style.sharp_grain { raw.round() } else { raw }
            } else {
                preview_grain_lod(tile, axes, grain_extent, request.bounds, src_extent)
            };
            let eg = style.grain_eligibility();
            if matches!(eg.placement, layer_core::ResolvedGrainPlacement::CanvasFixed | layer_core::ResolvedGrainPlacement::PerStroke) {
                axes = [axes[0] / sx, axes[1] / sx, axes[2] / sy, axes[3] / sy];
                tile[2] = (f64::from(sx) * (f64::from(request.bounds.min.x) + f64::from(tile[2]))) as f32;
                tile[3] = (f64::from(sy) * (f64::from(request.bounds.min.y) + f64::from(tile[3]))) as f32;
            } else if !eg.follows_stroke() {
                tile[0] *= sx;
                tile[1] *= sy;
            }
            out_lod
        } else {
            raw_lod
        };
        let paper_src = if use_paper { resolve_paper_tooth_source(self, style)? } else { None };
        let [sx, sy] = stroke_scale.unwrap_or([1.0, 1.0]);
        let paper_tooth = paper_tooth_binding(&paper_src, style, [1.0 / sx, 1.0 / sy, request.bounds.min.x, request.bounds.min.y])
            .map(|(v, u)| (v.clone(), u));
        Ok(SwatchPassSources { tip, grain: (grain_view, tile, axes, depth, lod), grain_extent, relief, strip_mode, paper_tooth })
    }

    #[allow(clippy::too_many_arguments)]
    fn admit_swatch_extent(
        &mut self, want: [u32; 2], dst: [u32; 2], can_shrink: bool, even_width: bool,
        storage: StorageMode, field_passes: u64, emit_rgba: bool, extra_bytes: u64,
    ) -> Option<([u32; 2], (residency::Reservation, residency::Reservation))> {
        let limits = self.device.limits();
        let max_dim = limits.max_texture_dimension_2d;
        let [mut cw, ch] = if want[0] <= max_dim && want[1] <= max_dim {
            [want[0].max(1), want[1].max(1)]
        } else {
            let s = (max_dim as f32 / want[0] as f32).min(max_dim as f32 / want[1] as f32);
            [((want[0] as f32 * s).floor() as u32).max(1), ((want[1] as f32 * s).floor() as u32).max(1)]
        };
        if even_width && cw > 1 { cw &= !1; }
        let mut cand = [cw, ch];
        for _ in 0..5 {
            if let Some(bytes) = swatch_scratch_bytes(cand, dst, storage, field_passes, emit_rgba, extra_bytes, &limits)
                && let Ok(res) = self.admit_optional_group(bytes, 0, &mut Vec::new())
            {
                return Some((cand, res));
            }
            if !can_shrink || cand == dst { break; }
            let mut nw = ((cand[0] as f32 * std::f32::consts::FRAC_1_SQRT_2).floor() as u32).max(dst[0]);
            if even_width && nw > 1 { nw &= !1; }
            let next = [nw.max(dst[0]), ((cand[1] as f32 * std::f32::consts::FRAC_1_SQRT_2).floor() as u32).max(dst[1])];
            cand = if next == cand { dst } else { next };
        }
        None
    }

    fn request_swatch_preview(
        &mut self, id: u64, request: &BrushStampRequest,
    ) -> Result<Option<StampPreview>, GpuRasterError> {
        let mut style = request.style.clone();
        let bw = (request.bounds.max.x - request.bounds.min.x).abs().max(1e-4);
        let bh = (request.bounds.max.y - request.bounds.min.y).abs().max(1e-4);
        let is_pad = request.pad;
        let rgba_out = request.colored_ground.is_some() || style.has_active_picture_colors();
        let (want_extent, can_shrink, emit_rgba, collapse_mono, letterbox, allow_effects, doc_depth) = if is_pad {
            let mut w = (bw.round() as u32).max(request.size[0]);
            if request.colored_ground.is_some() && w % 2 != 0 { w += 1; }
            let h = (bh.round() as u32).max(request.size[1]);
            ([w, h], true, rgba_out, false, false, true, self.document_color.depth)
        } else if request.is_ordered_swatch_preview() {
            style.rendering.burnt_edge = 0.0;
            let w = bw.round().clamp(16.0, 2048.0) as u32;
            let h = bh.round().clamp(16.0, 1024.0) as u32;
            ([w, h], false, true, true, true, false, layer_core::color::SampleDepth::U8)
        } else {
            (request.size, false, rgba_out, false, false, true, self.document_color.depth)
        };
        style.alpha_locked = false;
        style.selection = None;
        let wet_mix = style.stamp_wet_mix() && request.shape_strength.is_none();
        let direct = style.stamp_direct_feedback(false);
        if direct && !allow_effects { style.rendering.wet_edge = 0.0; }
        let space = self.device.working_space();
        let (raw_primaries, raw_hits): (Vec<Dab>, Vec<Dab>) = if allow_effects {
            request.dabs.iter().copied().partition(|dab| !dab.is_second_tip())
        } else {
            (request.dabs.clone(), Vec::new())
        };
        let storage = classify_storage(&style, &raw_primaries, false, space, doc_depth);
        let is_f32 = storage == StorageMode::ColorF32;
        let edged = allow_effects && wet_edge(&style, false);
        let second_cfg = allow_effects.then(|| second_field(&style, false).cloned()).flatten();
        let use_paper = allow_effects && style.grain_eligibility().paper_tooth;
        let primary_ready = if wet_mix {
            self.pipelines.stamp.wet_pipelines(wet_variant(is_f32, &style), load_spread(&style), use_paper)
                .cloned().collect::<Vec<_>>().into_iter().all(|pl| self.background_pipeline_ready(&pl))
        } else {
            let variants = self.dispatched_accum_variants(&style, false);
            let accum_pl: Vec<_> = if use_paper {
                self.pipelines.stamp.accum_paper_pipelines(storage, variants).cloned().collect()
            } else {
                self.pipelines.stamp.accum_pipelines(storage, variants).cloned().collect()
            };
            accum_pl.iter().all(|pipeline| self.background_pipeline_ready(pipeline))
        };
        let route = style_resolve_route(&style, false);
        let resolve_pl = self.pipelines.stamp.color_resolve_with_second(storage, true, route, second_cfg.is_some()).clone();
        let reduce_pl = self.pipelines.stamp.swatch_reduce.clone();
        let edge_ready = !edged || self.pipelines.stamp.edge_depth_pipelines().all(|pl| self.background_pipeline_ready(pl));
        let mut second_may_finish = false;
        let second_ready = match second_cfg.as_ref() {
            None => true,
            Some(sec) => {
                let st = second_accum_style(&style, sec);
                let sec_paper = st.grain_eligibility().paper_tooth;
                let sec_variants = 1 << accum_variant(&st, false);
                second_may_finish = second_may_need_finish(&st);
                let pl_ok = self.pipelines.stamp.second_pipelines(
                    storage, sec_variants, true, route, sec_paper, second_may_finish,
                ).cloned().collect::<Vec<_>>().into_iter().all(|pl| self.background_pipeline_ready(&pl));
                pl_ok && self.paper_ready(&st, crate::startup::OTHER)? && self.missing_brush_texture(&st).is_none()
            }
        };
        if !primary_ready
            || !self.background_pipeline_ready(&resolve_pl)
            || !self.background_pipeline_ready(&reduce_pl)
            || !edge_ready || !second_ready
            || !self.paper_ready(&style, crate::startup::OTHER)?
            || self.missing_brush_texture(&style).is_some()
        {
            return Ok(None);
        }
        let field_passes = u64::from(wet_mix)
            + u64::from(edged)
            + u64::from(second_cfg.is_some()) * (1 + u64::from(second_may_finish));
        let ground_bytes = if request.colored_ground.is_some() { 2 * u64::from(PAGE_SIZE * PAGE_SIZE * 8) } else { 0 };
        let extra_bytes = ground_bytes
            + if wet_mix { wet_loads_bytes(&style) + if style.wet_mix.mix_as_one { WET_WALK_WEIGHTS_BYTES } else { 0 } } else { 0 };
        let mut cached = self.stamp.swatch_cache.take().unwrap_or_default();
        cached._reservation = None;
        let Some((src_extent, reservation)) = self.admit_swatch_extent(
            want_extent, request.size, can_shrink, request.colored_ground.is_some(),
            storage, field_passes, emit_rgba, extra_bytes,
        ) else {
            return Ok(None);
        };
        let [src_w, src_h] = src_extent;
        let stroke_scale = if !is_pad && request.is_ordered_swatch_preview() {
            None
        } else {
            Some([src_w as f32 / bw, src_h as f32 / bh])
        };
        let scale_dab = |mut dab: Dab, st: &DabStyle| -> Dab {
            if let Some([sx, sy]) = stroke_scale {
                dab = hairline(dab, st, 0);
                dab.center.x = (dab.center.x - request.bounds.min.x) * sx;
                dab.center.y = (dab.center.y - request.bounds.min.y) * sy;
                dab.radii[0] *= sx;
                dab.radii[1] *= sy;
                if sx < 1.0 || sy < 1.0 { dab = hairline(dab, st, 0); }
            }
            dab
        };
        let primaries: Vec<Dab> = if wet_mix {
            let expanded = layer_render::stamp_expand_wet_dabs(&style, &raw_primaries, &mut None);
            let scaled: Vec<Dab> = expanded.into_iter().map(|d| scale_dab(d, &style)).collect();
            scaled
                .chunks(style.copies())
                .filter(|contact| contact.iter().any(|&dab| layer_render::stamp_wet_valid_dab(&style, dab, src_extent).is_some()))
                .flatten()
                .copied()
                .collect()
        } else {
            raw_primaries.into_iter().map(|d| scale_dab(d, &style)).collect()
        };
        let active_dabs = (!direct && !wet_mix).then(|| binning::filter_active_dabs(&style, &primaries, src_extent));
        let dabs_src: &[Dab] = active_dabs.as_deref().unwrap_or(&primaries);
        let prim_seed = is_pad.then(|| style.grain_seed.unwrap_or(1));
        let SwatchPassSources { tip, grain, grain_extent, relief, strip_mode, paper_tooth } =
            self.swatch_pass_sources(&mut style, request, src_extent, stroke_scale, use_paper, prim_seed)?;
        if style.tip_bounds.is_empty() {
            style.tip_bounds = tip.bounds.clone();
        }
        let transfer = self.prepare_native_transfer(space)?.table;
        let (nx, ny) = (src_w.div_ceil(SLOT_SIDE), src_h.div_ceil(SLOT_SIDE));
        let n_slots = nx * ny;
        let blended = wet_mix && style.wet_mix.blends_at_stroke(style.rendering.blend_mode);
        let pool_buf = self.reuse_swatch_buf(cached.pool.take(), "stamp swatch pool", (u64::from(n_slots) * storage.slot_bytes()).max(16));
        let ground = request.colored_ground.map(|g| g.map(|v| layer_core::color::f16::from_f32(v).to_bits()))
            .map(|px| cached.ground.take().filter(|g| g.texel == px && g.half_w == src_w / 2).unwrap_or_else(|| self.swatch_ground_textures(px, src_w)));
        let limit = layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION;
        let mut chunks: VecDeque<SwatchWork> = VecDeque::new();
        let mut touched = vec![false; n_slots as usize];
        let mut next_field_slot = 0u32;
        let wet = if wet_mix {
            let amount_base = next_field_slot;
            next_field_slot += n_slots;
            let reservoir = self.reuse_swatch_buf(cached.reservoir.take(), "stamp swatch reservoir", wet_loads_bytes(&style));
            let walk_weights = style.wet_mix.mix_as_one.then(|| {
                self.reuse_swatch_buf(cached.walk_weights.take(), "stamp swatch walk weights", WET_WALK_WEIGHTS_BYTES)
            });
            let second_view = wet_second_view(self, &style)?;
            let (mut initialized, mut cursor) = (false, WetCursor::default());
            for group in layer_render::stamp_wet_strip_groups(&style, &primaries, src_extent) {
                let binned = bin_wet_dabs(
                    &style, group, src_extent, tip.metrics(), space, storage, relief,
                    grain.1, grain.2, grain_extent, stroke_scale, None,
                );
                if binned.radii.is_empty() { continue; }
                let max_pickups = if wet_second(&style).is_some() { 3 } else { 1 };
                let Some((pickups, mut plots, varying_plots, jobs)) = prepare_wet_microbatch(
                    &style, space, group, src_extent, &mut cursor, &binned, max_pickups,
                    |c| (c[0] < nx && c[1] < ny).then_some(SlotRef { block: 0, slot: c[1] * nx + c[0] }),
                    |c| SlotRef { block: 0, slot: amount_base + c[1] * nx + c[0] },
                ) else { continue; };
                for &(_, _, job) in &jobs { touched[job.slot_idx as usize] = true; }
                let pickup_dabs: u64 = pickups.iter().map(|p| (p.dabs.len() + p.walk.as_ref().map_or(0, |w| w.dabs.len())) as u64).sum();
                let pickup_cells = if pickups.is_empty() { 0 } else { layer_render::stamp_wet_pickup_cells(&style, pickup_dabs) + 16_384 };
                let (a_flags, ts_sq) = (accum_flags(&style, &binned), u64::from(binned.tile_size).pow(2));
                let (mut pickups_opt, mut init_flag, mut pos) = (Some(pickups), initialized, 0usize);
                while pos < jobs.len() || pickups_opt.is_some() {
                    let p_vec = pickups_opt.take().unwrap_or_default();
                    let (start, mut cost) = (pos, if p_vec.is_empty() { 0 } else { pickup_cells });
                    while pos < jobs.len() {
                        let jc = u64::from(jobs[pos].2.dab_start.count_ones()) * ts_sq;
                        if (pos > start || !p_vec.is_empty()) && cost.saturating_add(jc) > SWATCH_INITIAL_WORK { break; }
                        cost = cost.saturating_add(jc);
                        pos += 1;
                    }
                    let plots_chunk = if pos < jobs.len() { plots.clone() } else { std::mem::take(&mut plots) };
                    chunks.push_back(SwatchWork::Wet(PreparedWetMicrobatch {
                        pickups: p_vec, initialized: init_flag, accum_flags: a_flags, jobs: jobs[start..pos].to_vec(),
                        tile_size: binned.tile_size, plots: plots_chunk, varying_plots,
                    }, cost));
                    init_flag = true;
                }
                initialized = true;
            }
            Some(SwatchWetState { reservoir, walk_weights, second_view, amount_base, blended, is_f32 })
        } else {
            bin_dabs_bounded(
                SwatchPass::Primary, &style, &primaries, src_extent, tip.metrics_with_strip(strip_mode), space, storage, relief,
                grain.1, grain.2, grain_extent, stroke_scale, limit, &mut chunks,
            );
            None
        };
        let edge = if edged {
            let depth_style = layer_render::stamp_depth_style(&style);
            let depth_dabs: Vec<Dab> = primaries.iter().filter_map(|dab| layer_render::stamp_depth_dab(&style, dab, false)).collect();
            let level = (tip.side / EDGE_IMAGE_SIDE).max(1).ilog2();
            let depth_tip = tip.view.texture().create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array), base_mip_level: level, ..Default::default()
            });
            let metrics = binning::TipMetrics { side: tip.side >> level, slot_modes: 0, ..tip.metrics() };
            bin_dabs_bounded(
                SwatchPass::Edge, &depth_style, &depth_dabs, src_extent, metrics, space, StorageMode::Scalar, 0.0,
                grain.1, grain.2, grain_extent, stroke_scale, limit, &mut chunks,
            );
            let base = next_field_slot;
            next_field_slot += n_slots;
            Some(SwatchEdgePass { style: depth_style, tip: depth_tip, base, touched: vec![false; n_slots as usize] })
        } else {
            None
        };
        let second = if let Some(sec) = second_cfg.as_ref() {
            let mut st = second_accum_style(&style, sec);
            let sec_paper = st.grain_eligibility().paper_tooth;
            let sec_seed = is_pad.then(|| st.grain_seed.unwrap_or(1 ^ 0x5345_4332));
            let SwatchPassSources { tip: stip, grain: sgrain, grain_extent: sgrain_extent, relief: srelief, paper_tooth: spt, .. } =
                self.swatch_pass_sources(&mut st, request, src_extent, stroke_scale, sec_paper, sec_seed)?;
            let hd: Vec<Dab> = raw_hits.iter().map(|d| scale_dab(second_hit_dab(d), &st)).collect();
            bin_dabs_bounded(
                SwatchPass::Second, &st, &hd, src_extent, stip.metrics(), space, StorageMode::Scalar, srelief,
                sgrain.1, sgrain.2, sgrain_extent, stroke_scale, limit, &mut chunks,
            );
            let hits_base = next_field_slot;
            next_field_slot += n_slots;
            let finished_base = second_needs_finish(&st, sgrain.3).then(|| {
                let base = next_field_slot;
                next_field_slot += n_slots;
                base
            });
            Some(SwatchSecondPass {
                style: st, grain: sgrain, paper_tooth: spt, tip: stip.view,
                hits_base, finished_base, touched: vec![false; n_slots as usize],
            })
        } else {
            None
        };
        let field_buf = (next_field_slot > 0).then(|| self.reuse_swatch_buf(
            cached.field.take(), "stamp swatch fields", (u64::from(next_field_slot) * StorageMode::Scalar.slot_bytes()).max(16),
        ));
        let out_view = cached.out.filter(|(ext, _)| *ext == src_extent).map(|(_, v)| v);
        let rgb = first_fed_rgb(&style, dabs_src, space)
            .or_else(|| stroke_fallback_rgb(&style, space))
            .unwrap_or([1.0; 3]);
        Ok(Some(self.step_stamp_preview(StampPreview::Swatch(Box::new(SwatchPreview {
            id, style, storage, extents: [src_extent, request.size], grain, paper_tooth,
            tip: tip.view, tip_slot_modes: tip.slot_modes, strip_mode, pool_buf, field_buf, transfer,
            touched, chunks, wet, ground, edge, second, second_finished: false, rgb, emit_rgba, collapse_mono,
            letterbox, doc_depth, space, step: None, pace: SwatchPace::default(), out_view, needs_init: true, _reservation: Some(reservation),
        })))))
    }

    fn submit_swatch_step(
        &mut self, mut encoder: submission::CommandEncoder, mut sw: Box<SwatchPreview>, used: u64, ahead: SwatchMark,
    ) -> StampPreview {
        #[cfg(test)]
        if used > 0 { crate::test_support::record_brush_stamp_pairs(used); }
        let epoch = self.device.poll_epoch();
        let done = SwatchMark::default();
        let done_cb = done.clone();
        encoder.on_submitted_work_done(move || { let _ = done_cb.set((web_time::Instant::now(), epoch())); });
        let submission = encoder.submission();
        let submitted = web_time::Instant::now();
        self.last_submission = encoder.submit(&self.queue);
        sw.step = Some(SwatchStep { submission, ahead, submitted, done, used });
        StampPreview::Swatch(sw)
    }

    fn flush_swatch_wet(
        &self, encoder: &mut submission::CommandEncoder, sw: &SwatchPreview, batch: &mut Vec<PreparedWetMicrobatch>,
    ) {
        if batch.is_empty() { return; }
        let (Some(wet), Some(field_buf)) = (sw.wet.as_ref(), sw.field_buf.as_ref()) else { unreachable!() };
        let (grain_view, grain_tile, grain_axes, grain_depth, grain_lod) = &sw.grain;
        let pt = sw.paper_tooth.as_ref().map(|(v, u)| (v, *u));
        self.dispatch_wet_microbatches(
            encoder, &sw.style, sw.extents[0], wet.is_f32, *grain_tile, *grain_axes,
            *grain_depth, *grain_lod, grain_view, pt, &sw.tip, wet.second_view.as_ref(),
            &self.target_bind_group, |_| &sw.pool_buf, |_| field_buf, &wet.reservoir, wet.walk_weights.as_ref(), batch,
        );
        batch.clear();
    }

    fn step_swatch_preview(&mut self, mut sw: Box<SwatchPreview>) -> StampPreview {
        if sw.step.as_ref().is_some_and(|s| !s.submission.complete()) { return StampPreview::Swatch(sw); }
        if let Some(prev) = sw.step.take() && let Some(gpu_ns) = prev.gpu_ns() { sw.pace.observe(prev.used, gpu_ns); }
        let ahead = SwatchMark::default();
        if !sw.chunks.is_empty() || (!sw.second_finished && sw.second.as_ref().is_some_and(|s| s.finished_base.is_some())) {
            let (ahead_cb, ahead_epoch) = (ahead.clone(), self.device.poll_epoch());
            self.device.on_queue_done(&self.queue, move || { let _ = ahead_cb.set((web_time::Instant::now(), ahead_epoch())); });
            let _ = self.device.poll(wgpu::PollType::Poll);
        }
        let mut encoder = self.preview_encoder("stamp swatch preview");
        let ([src_w, src_h], [width, height]) = (sw.extents[0], sw.extents[1]);
        let (nx, ny) = (src_w.div_ceil(SLOT_SIDE), src_h.div_ceil(SLOT_SIDE));
        if std::mem::take(&mut sw.needs_init) {
            let p = encoder.prologue();
            for b in [Some(&sw.pool_buf), sw.field_buf.as_ref(), sw.wet.as_ref().map(|w| &w.reservoir)].into_iter().flatten() { p.clear_buffer(b, 0, None); }
            if let (Some(w), Some(g)) = (sw.wet.as_ref(), sw.ground.as_ref()) && !w.blended { self.dispatch_swatch_seed(&mut encoder, &sw.pool_buf, [nx, ny], w.is_f32, g); }
        }
        let budget = sw.pace.budget(self.stamp.swatch_moving);
        let mut used = 0u64;
        let mut wet_batch = Vec::new();
        while let Some(front) = sw.chunks.front() {
            if used > 0 && used.saturating_add(front.cost()) > budget { break; }
            match sw.chunks.pop_front().unwrap() {
                SwatchWork::Wet(batch, cost) => {
                    used = used.saturating_add(cost);
                    wet_batch.push(batch);
                }
                SwatchWork::Accum(pass, binned, pairs) => {
                    self.flush_swatch_wet(&mut encoder, &sw, &mut wet_batch);
                    used = used.saturating_add(pairs);
                    let make_slots = |touched: &mut [bool], base: u32| -> IdMap<[u32; 2], (SlotRef, bool)> {
                        binned.touched_slots.iter().map(|&c| {
                            let idx = c[1] * nx + c[0];
                            (c, (SlotRef { block: 0, slot: base + idx }, !std::mem::replace(&mut touched[idx as usize], true)))
                        }).collect()
                    };
                    match pass {
                        SwatchPass::Primary => {
                            let slot_fresh = make_slots(&mut sw.touched, 0);
                            let (grain_view, grain_tile, grain_axes, grain_depth, grain_lod) = &sw.grain;
                            let pt = sw.paper_tooth.as_ref().map(|(v, u)| (v, *u));
                            self.dispatch_binned_accum(
                                &mut encoder, sw.storage, false, &sw.style, false, [src_w, src_h], *grain_tile, *grain_axes,
                                *grain_depth, *grain_lod, grain_view, &sw.tip, (sw.tip_slot_modes, sw.strip_mode), 1, &binned, &slot_fresh, pt,
                                Some((&sw.pool_buf, &self.target_bind_group)), false,
                            );
                        }
                        SwatchPass::Edge => {
                            let (Some(field_buf), Some(edge)) = (sw.field_buf.as_ref(), sw.edge.as_mut()) else { continue };
                            let slot_fresh = make_slots(&mut edge.touched, edge.base);
                            let (grain_view, grain_tile, grain_axes, _, _) = &sw.grain;
                            self.dispatch_binned_accum(
                                &mut encoder, StorageMode::Scalar, false, &edge.style, false, [src_w, src_h],
                                *grain_tile, *grain_axes, 0.0, 0.0, grain_view, &edge.tip, (0, 0), 0, &binned, &slot_fresh,
                                None, Some((field_buf, &self.target_bind_group)), true,
                            );
                        }
                        SwatchPass::Second => {
                            let (Some(field_buf), Some(sec)) = (sw.field_buf.as_ref(), sw.second.as_mut()) else { continue };
                            let slot_fresh = make_slots(&mut sec.touched, sec.hits_base);
                            let (sgrain_view, sgrain_tile, sgrain_axes, sgrain_depth, sgrain_lod) = &sec.grain;
                            let spt = sec.paper_tooth.as_ref().map(|(v, u)| (v, *u));
                            self.dispatch_binned_accum(
                                &mut encoder, StorageMode::Scalar, false, &sec.style, false, [src_w, src_h],
                                *sgrain_tile, *sgrain_axes, *sgrain_depth, *sgrain_lod, sgrain_view, &sec.tip, (0, 0), 0,
                                &binned, &slot_fresh, spt, Some((field_buf, &self.target_bind_group)), false,
                            );
                        }
                    }
                }
            }
        }
        self.flush_swatch_wet(&mut encoder, &sw, &mut wet_batch);
        if !sw.chunks.is_empty() { return self.submit_swatch_step(encoder, sw, used, ahead); }
        if !sw.second_finished
            && let (Some(field_buf), Some(sec)) = (sw.field_buf.as_ref(), sw.second.as_ref())
            && let Some(fin_base) = sec.finished_base
        {
            let jobs: Vec<FinishSecondJob> = (0..ny).flat_map(|sy| (0..nx).map(move |sx| (sx, sy)))
                .filter(|&(sx, sy)| sec.touched[(sy * nx + sx) as usize])
                .map(|(sx, sy)| {
                    let idx = sy * nx + sx;
                    FinishSecondJob {
                        src_slot: sec.hits_base + idx,
                        dst_slot: fin_base + idx,
                        origin_x: sx * SLOT_SIDE,
                        origin_y: sy * SLOT_SIDE,
                    }
                })
                .collect();
            let finish_work = jobs.len() as u64 * u64::from(SLOT_SIDE * SLOT_SIDE);
            if used > 0 && used.saturating_add(finish_work) > budget { return self.submit_swatch_step(encoder, sw, used, ahead); }
            let (sgrain_view, sgrain_tile, sgrain_axes, sgrain_depth, sgrain_lod) = &sec.grain;
            self.dispatch_finish_second(
                &mut encoder, &sec.style, [src_w, src_h], sgrain_view, *sgrain_tile, *sgrain_axes,
                *sgrain_depth, *sgrain_lod, &[(field_buf, &jobs)],
            );
            sw.second_finished = true;
            used = used.saturating_add(finish_work);
        }
        let doc_color = DocumentColor { space: sw.space, depth: sw.doc_depth };
        let sw_eg = sw.style.grain_eligibility();
        let per_stroke = sw_eg.per_stroke() && sw.grain.3 > 0.0;
        let direct = sw.style.stamp_direct_feedback(false);
        let wet_mix = sw.wet.is_some();
        let blended = sw.wet.as_ref().is_some_and(|w| w.blended);
        let bcode = if wet_mix && sw.style.rendering.blend_mode != BrushBlendMode::Behind && !blended {
            0
        } else {
            resolve_blend_code(&sw.style, doc_color)
        };
        let ecode = brush_blend_code(sw.style.burnt_edge_blend, &sw.style, doc_color);
        let second_cfg = sw.second.as_ref().and_then(|_| second_field(&sw.style, false));
        let (second_color, second_params) = second_resolve_uniforms(&sw.style, sw.rgb, sw.space, second_cfg);
        let sec_outside = second_cfg.is_some_and(|sec| sec.join.paints_outside_main());
        let field_bit = if sw.storage == StorageMode::Scalar { PREVIEW_SLOT_BIT } else { 0 };
        let slot_at = |touched: &[bool], base: u32, tag: u32, c: [u32; 2]| -> i32 {
            if c[0] < nx && c[1] < ny {
                let idx = c[1] * nx + c[0];
                if touched[idx as usize] { return ((base + idx) | tag) as i32; }
            }
            -1
        };
        let (mut resolve_pixels, mut page_plan) = (0u64, Vec::new());
        for py in 0..src_h.div_ceil(PAGE_SIZE) {
            for px in 0..src_w.div_ceil(PAGE_SIZE) {
                let base_kind = match sw.ground.as_ref() {
                    Some(g) if (px + 1) * PAGE_SIZE <= g.half_w => 1u8,
                    Some(g) if px * PAGE_SIZE < g.half_w => 2u8,
                    _ => 0u8,
                };
                let slots = page_slot_grid([px, py], |c| slot_at(&sw.touched, 0, 0, c));
                let second_slots = sw.second.as_ref().map_or([[-1; 4]; 9], |sec| {
                    let base = sec.finished_base.unwrap_or(sec.hits_base);
                    page_slot_grid([px, py], |c| slot_at(&sec.touched, base, field_bit, c))
                });
                let any = base_kind != 0
                    || slots.iter().flatten().any(|&s| s >= 0)
                    || (sec_outside && second_slots.iter().flatten().any(|&s| s >= 0));
                if !any { continue; }
                let (pw, ph) = ((src_w - px * PAGE_SIZE).min(PAGE_SIZE), (src_h - py * PAGE_SIZE).min(PAGE_SIZE));
                resolve_pixels = resolve_pixels.saturating_add(u64::from(pw) * u64::from(ph));
                page_plan.push((px, py, pw, ph, base_kind, slots, second_slots));
            }
        }
        let final_work = resolve_pixels.saturating_add(u64::from(width) * u64::from(height));
        if used > 0 && used.saturating_add(final_work) > budget { return self.submit_swatch_step(encoder, sw, used, ahead); }
        #[cfg(test)]
        if used > 0 { crate::test_support::record_brush_stamp_pairs(used); }
        let (ref grain_view, grain_tile, grain_axes, grain_depth, grain_lod) = sw.grain;
        let out_view = sw.out_view.take().unwrap_or_else(|| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("stamp swatch out"),
                size: wgpu::Extent3d { width: src_w, height: src_h, depth_or_array_layers: 1 },
                mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            }).create_view(&wgpu::TextureViewDescriptor::default())
        });
        { let _ = encoder.color_pass("stamp swatch clear", &out_view, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)); }
        let (gb, gc, gm, _) = grain_tone_mode(&sw.style, false);
        let (g_sharp, r_lod) = sharp_grain_host(grain_view, sw_eg.sharp, grain_lod);
        let mut arena = PackedArena::new(self.device.limits().min_uniform_buffer_offset_alignment);
        let mut dispatches = Vec::with_capacity(page_plan.len());
        for (px, py, pw, ph, base_kind, slots, second_slots) in page_plan {
            let amount_slots = sw.wet.as_ref().map_or([[-1; 4]; 9], |wet| {
                page_slot_grid([px, py], |c| slot_at(&sw.touched, wet.amount_base, field_bit, c))
            });
            let depth_slots = sw.edge.as_ref().map_or([[-1; 4]; 9], |edge| {
                std::array::from_fn(|i| std::array::from_fn(|j| {
                    let sx = px as i32 * 4 + ((i * 4 + j) % 6) as i32 - 1;
                    let sy = py as i32 * 4 + ((i * 4 + j) / 6) as i32 - 1;
                    if sx >= 0 && sy >= 0 { slot_at(&edge.touched, edge.base, field_bit, [sx as u32, sy as u32]) } else { -1 }
                }))
            });
            let mode_flags = resolve_mode_flags(&sw.style, false, wet_mix, direct, per_stroke, base_kind != 0, false, false);
            let r = sw.style.rendering;
            let rp = ResolveParams {
                page_origin_extent: [px * PAGE_SIZE, py * PAGE_SIZE, src_w, src_h],
                constant_color: [sw.rgb[0], sw.rgb[1], sw.rgb[2], sw.style.opacity.clamp(0.0, 1.0)],
                grain_tile, grain_axes,
                grain_edge: [grain_depth, r.wet_edge.clamp(0.0, 1.0), r.burnt_edge.clamp(0.0, 1.0), 0.0],
                grain_tone: [gb, gc, g_sharp[0] as f32, g_sharp[1] as f32],
                alpha_threshold_grain_lod: [r.alpha_threshold.clamp(0.0, 1.0), r_lod, wet_paint_load(&sw.style), 0.0],
                flags: [bcode, mode_flags, ecode << 8, 0xffff | (gm << 16)],
                native_quant: [0; 4], dirty_origin_size: [0, 0, pw, ph],
                out_origin_reduce: [px * PAGE_SIZE, py * PAGE_SIZE, 0, pw | (ph << 16)],
                slots, amount_slots, depth_slots,
                second_slots, preview_slots: [-1; 4],
                second_color, second_params,
            };
            dispatches.push((base_kind, arena.push_pod(std::slice::from_ref(&rp)).0 as u32, [pw.div_ceil(8), ph.div_ceil(8)]));
        }
        if !dispatches.is_empty() {
            let resolve_pl = self.pipelines.stamp.color_resolve_with_second(
                sw.storage, true, style_resolve_route(&sw.style, false), sw.second.is_some(),
            ).clone();
            let pbuf = arena.into_buffer(&self.device, "stamp swatch resolve", wgpu::BufferUsages::UNIFORM);
            let psize = std::num::NonZeroU64::new(std::mem::size_of::<ResolveParams>() as u64);
            let field_binding = sw.field_buf.as_ref().unwrap_or(&sw.pool_buf).as_entire_binding();
            let make_group = |base_view: &wgpu::TextureView| {
                bindings::group(&self.device, "stamp swatch resolve", &self.pipelines.stamp.resolve_half_layout, [
                    wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &pbuf, offset: 0, size: psize }),
                    wgpu::BindingResource::TextureView(base_view),
                    wgpu::BindingResource::TextureView(&out_view),
                    sw.pool_buf.as_entire_binding(),
                    wgpu::BindingResource::TextureView(grain_view),
                    wgpu::BindingResource::Sampler(&self.brush_sampler),
                    sw.transfer.as_entire_binding(),
                    field_binding.clone(),
                ])
            };
            let g_empty = dispatches.iter().any(|(k, ..)| *k == 0).then(|| make_group(&self.empty_view));
            let g_left = sw.ground.as_ref().filter(|_| dispatches.iter().any(|(k, ..)| *k == 1)).map(|g| make_group(&g.left));
            let g_seam = sw.ground.as_ref().and_then(|g| g.seam.as_ref()).filter(|_| dispatches.iter().any(|(k, ..)| *k == 2)).map(make_group);
            let pass = encoder.compute_pass();
            pass.set_pipeline(&resolve_pl);
            pass.set_bind_group(1, &self.target_bind_group, &[0]);
            for (base_kind, off, disp) in dispatches {
                let g0 = match base_kind {
                    1 => g_left.as_ref().unwrap(),
                    2 => g_seam.as_ref().unwrap(),
                    _ => g_empty.as_ref().unwrap(),
                };
                pass.set_bind_group(0, g0, &[off]);
                pass.dispatch_workgroups(disp[0], disp[1], 1);
            }
        }
        let scale_off = if sw.letterbox {
            let k = (width as f64 / src_w as f64).min(height as f64 / src_h as f64);
            [
                (1.0 / k) as f32,
                (1.0 / k) as f32,
                (0.5 * (width as f64 - src_w as f64 * k)) as f32,
                (0.5 * (height as f64 - src_h as f64 * k)) as f32,
            ]
        } else {
            [src_w as f32 / width as f32, src_h as f32 / height as f32, 0.0, 0.0]
        };
        let m = sw.space.linear_transform(layer_core::color::RgbSpace::Srgb);
        let reduce_params = SwatchReduceParams {
            src_dst: [src_w, src_h, width, height],
            scale_off,
            flags: [u32::from(sw.emit_rgba), 0, 0, 0],
            to_srgb0: [m[0][0] as f32, m[0][1] as f32, m[0][2] as f32, 0.0],
            to_srgb1: [m[1][0] as f32, m[1][1] as f32, m[1][2] as f32, 0.0],
            to_srgb2: [m[2][0] as f32, m[2][1] as f32, m[2][2] as f32, 0.0],
        };
        let cols = if sw.emit_rgba { width } else { width.div_ceil(4) };
        let readback_bytes = u64::from(cols) * 4 * u64::from(height);
        let dst_out = self.preview_buf(
            "stamp swatch reduced", readback_bytes, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        );
        let reduce_ubuf = self.init_uniform("stamp swatch reduce params", &reduce_params);
        let reduce_group = bindings::group(&self.device, "stamp swatch reduce", &self.pipelines.stamp.swatch_reduce_layout, [
            reduce_ubuf.as_entire_binding(),
            wgpu::BindingResource::TextureView(&out_view),
            dst_out.as_entire_binding(),
        ]);
        let reduce_pl = self.pipelines.stamp.swatch_reduce.clone();
        {
            let pass = encoder.compute_pass();
            pass.set_pipeline(&reduce_pl);
            pass.set_bind_group(0, &reduce_group, &[]);
            pass.dispatch_workgroups(cols.div_ceil(8), height.div_ceil(8), 1);
        }
        let readback = self.preview_buf(
            "stamp swatch readback", readback_bytes, wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        );
        encoder.copy_buffer_to_buffer(&dst_out, 0, &readback, 0, readback_bytes);
        let (id, emit_rgba, collapse_mono) = (sw.id, sw.emit_rgba, sw.collapse_mono);
        sw.out_view = Some(out_view);
        self.stamp.recycle_swatch(sw);
        self.submit_preview_readback(encoder, readback, readback_bytes, Box::new(move |data| {
            Ok(decode_reduced_swatch(data, [width, height], id, emit_rgba, collapse_mono))
        }))
    }

    pub(crate) fn step_stamp_preview(&mut self, preview: StampPreview) -> StampPreview {
        match preview {
            StampPreview::Swatch(sw) => self.step_swatch_preview(sw),
            other => other,
        }
    }

    pub(crate) fn request_stamp_preview(
        &mut self, id: u64, request: &BrushStampRequest,
    ) -> Result<Option<StampPreview>, GpuRasterError> {
        if request.is_chunked_preview()
            || ((request.style.stamp_wet_mix() || request.style.has_active_picture_colors())
                && request.shape_strength.is_none())
        {
            return self.request_swatch_preview(id, request);
        }
        let second = second_field(&request.style, false);
        let use_paper = request.style.grain_eligibility().paper_tooth && request.shape_strength.is_none();
        let second_paper = second.is_some_and(|s| second_accum_style(&request.style, s).grain_eligibility().paper_tooth);
        let second_pipeline = self.pipelines.stamp.preview_pipeline(false, second_paper).clone();
        let primary_pipeline = self.pipelines.stamp.preview_pipeline(second.is_some(), use_paper).clone();
        if !self.background_pipeline_ready(&primary_pipeline)
            || (second.is_some() && !self.background_pipeline_ready(&second_pipeline))
            || !self.paper_ready(&request.style, crate::startup::OTHER)?
            || self.missing_brush_texture(&request.style).is_some()
        {
            return Ok(None);
        }
        let [width, height] = request.size;
        let mut style = request.style.clone();
        let (tip, grain_view, grain_extent, relief, grain_tile, grain_axes, _, grain_depth, _) =
            self.preview_sources(&mut style, None)?;
        let bw = (request.bounds.max.x - request.bounds.min.x).abs();
        let bh = (request.bounds.max.y - request.bounds.min.y).abs();
        let doc_step = [bw / width.max(1) as f32, bh / height.max(1) as f32];
        let paper_tooth_src = if use_paper { resolve_paper_tooth_source(self, &style)? } else { None };
        let paper_tooth = paper_tooth_binding(&paper_tooth_src, &style, [
            (request.bounds.max.x - request.bounds.min.x) / width.max(1) as f32,
            (request.bounds.max.y - request.bounds.min.y) / height.max(1) as f32,
            request.bounds.min.x,
            request.bounds.min.y,
        ]);
        let grain_lod = preview_grain_lod(grain_tile, grain_axes, grain_extent, request.bounds, request.size);
        let (no_aa, rule) = (!style.rendering.anti_aliasing, style.rendering.accumulation);
        let (primaries, hits): (Vec<Dab>, Vec<Dab>) = request.dabs.iter().partition(|dab| !dab.is_second_tip());
        let bg = resolve_batch_grain(&style, &primaries, relief);
        let (dabs, extents) = preview_dabs(
            &style, &primaries, &tip, relief, grain_tile, grain_axes, grain_extent, doc_step, bg.eg,
        );
        let per_stroke_grain = bg.eg.per_stroke() && grain_depth > 0.0;
        let (gb, gc, gm, invert_grain) = grain_tone_mode(&style, false);
        let pflags = u32::from(bg.has_grain) | (u32::from(per_stroke_grain) << 1)
            | (u32::from(invert_grain) << 2) | (u32::from(no_aa) << 3)
            | (u32::from(request.shape_strength.is_some()) << 4)
            | (u32::from(bg.moving_grain) << 5);
        let params = PreviewParams {
            bounds: [request.bounds.min.x, request.bounds.min.y, request.bounds.max.x, request.bounds.max.y],
            grain_tile, grain_axes,
            grain_tone: [
                gb, gc, second.map_or(0.0, |s| s.join as u32 as f32), second.map_or(0.0, |s| s.strength),
            ],
            contact_params: contact_uniform(&style),
            params_f: [request.shape_strength.unwrap_or(1.0), grain_lod, style.opacity.clamp(0.0, 1.0), grain_depth],
            params_u: [
                width, height, primaries.len() as u32,
                (rule_code(rule) & 7) | (pflags << 3) | ((gm & 63) << 9)
                    | (u32::from(style.ordered_stamp) << 15) | (u32::from(style.classic_tip_lod) << 16),
            ],
        };
        let output = self.create_stamp_output_buffer("stamp preview output", width, height);
        let tex_group = self.stamp_preview_textures(&tip.view, &grain_view, &style, paper_tooth);
        let mut second_data = None;
        let second_pass = if let Some(sec) = second {
            let mut st = second_accum_style(&style, sec);
            let (stip, sgrain_view, sgrain_extent, srelief, sgrain_tile, sgrain_axes, _, sgrain_depth, _) =
                self.preview_sources(&mut st, None)?;
            let spt_src = if second_paper { resolve_paper_tooth_source(self, &st)? } else { None };
            let spt = paper_tooth_binding(&spt_src, &st, [
                (request.bounds.max.x - request.bounds.min.x) / width.max(1) as f32,
                (request.bounds.max.y - request.bounds.min.y) / height.max(1) as f32,
                request.bounds.min.x,
                request.bounds.min.y,
            ]);
            let sgrain_lod = preview_grain_lod(sgrain_tile, sgrain_axes, sgrain_extent, request.bounds, request.size);
            let hd: Vec<Dab> = hits.iter().map(second_hit_dab).collect();
            let sbg = resolve_batch_grain(&st, &hd, srelief);
            let (hdabs, hext) = preview_dabs(
                &st, &hd, &stip, srelief, sgrain_tile, sgrain_axes, sgrain_extent, doc_step, sbg.eg,
            );
            let sper_stroke = sbg.eg.per_stroke() && sgrain_depth > 0.0;
            let (sgb, sgc, sgm, sinvert) = grain_tone_mode(&st, false);
            let sf = u32::from(sbg.has_grain)
                | (u32::from(sper_stroke) << 1)
                | (u32::from(sinvert) << 2)
                | (u32::from(!st.rendering.anti_aliasing) << 3)
                | (u32::from(sbg.moving_grain) << 5);
            let hp = PreviewParams {
                bounds: params.bounds,
                grain_tile: sgrain_tile,
                grain_axes: sgrain_axes,
                grain_tone: [sgb, sgc, 0.0, 0.0],
                contact_params: contact_uniform(&st),
                params_f: [1.0, sgrain_lod, st.opacity.clamp(0.0, 1.0), sgrain_depth],
                params_u: [
                    width, height, hits.len() as u32,
                    (rule_code(st.rendering.accumulation) & 7) | (sf << 3) | ((sgm & 63) << 9)
                        | (u32::from(st.ordered_stamp) << 15) | (u32::from(st.classic_tip_lod) << 16),
                ],
            };
            let field = self.create_stamp_output_buffer("stamp preview second", width, height);
            let data = self.stamp_preview_data(&hp, &hdabs, &hext, &field, None);
            let tex = self.stamp_preview_textures(&stip.view, &sgrain_view, &st, spt);
            second_data = Some(field);
            Some((data, tex))
        } else { None };
        let data_group = self.stamp_preview_data(&params, &dabs, &extents, &output, second_data.as_ref());
        let passes = second_pass.iter().map(|(data, tex)| (&*second_pipeline, data, tex))
            .chain([(&*primary_pipeline, &data_group, &tex_group)])
            .collect::<Vec<_>>();
        Ok(Some(StampPreview::Reading(self.dispatch_stamp_readback(id, [width, height, 1], "stamp preview", &passes, &output))))
    }

    fn stamp_preview_data(
        &self, params: &PreviewParams, dabs: &[PreviewDab], extents: &[[f32; 4]],
        output: &wgpu::Buffer, second: Option<&wgpu::Buffer>,
    ) -> wgpu::BindGroup {
        let pbuf = self.init_uniform("stamp preview params", params);
        let dbuf = init_buf(&self.device, "stamp preview dabs", dabs, wgpu::BufferUsages::STORAGE);
        let ebuf = init_buf(&self.device, "stamp preview extents", extents, wgpu::BufferUsages::STORAGE);
        let layout = if second.is_some() {
            &self.pipelines.stamp.preview_second_data_layout
        } else { &self.pipelines.stamp.preview_data_layout };
        bindings::group(
            &self.device, "stamp preview data", layout,
            [pbuf.as_entire_binding(), dbuf.as_entire_binding(), ebuf.as_entire_binding(), output.as_entire_binding()]
                .into_iter().chain(second.map(wgpu::Buffer::as_entire_binding)),
        )
    }

    fn grain_sampler_for(&self, style: &DabStyle) -> &wgpu::Sampler {
        if style.grain_eligibility().follows_stroke() && style.grain.as_ref().is_some_and(|g| !g.repeat_across) {
            &self.brush_clamp_v_sampler
        } else {
            &self.brush_sampler
        }
    }

    fn stamp_tex_group<'a>(
        &'a self, label: &str, plain: &crate::bindings::Layout, paper: &crate::bindings::Layout,
        base: impl IntoIterator<Item = wgpu::BindingResource<'a>>,
        tooth: Option<(&'a wgpu::TextureView, wgpu::BindingResource<'a>)>,
    ) -> wgpu::BindGroup {
        let (layout, extra) = match tooth {
            Some((view, uniform)) => (paper, Some([
                wgpu::BindingResource::TextureView(view),
                wgpu::BindingResource::Sampler(&self.brush_sampler),
                uniform,
            ])),
            None => (plain, None),
        };
        bindings::group(&self.device, label, layout, base.into_iter().chain(extra.into_iter().flatten()))
    }

    fn stamp_preview_textures(
        &self, tip: &wgpu::TextureView, grain: &wgpu::TextureView, style: &DabStyle,
        paper_tooth: Option<(&wgpu::TextureView, PaperToothUniform)>,
    ) -> wgpu::BindGroup {
        let pt_buf = paper_tooth.map(|(_, u)| self.init_uniform("stamp preview paper tooth", &u));
        self.stamp_tex_group(
            "stamp preview textures", &self.pipelines.stamp.preview_tex_layout, &self.pipelines.stamp.preview_tex_paper_layout,
            [
                wgpu::BindingResource::TextureView(tip), wgpu::BindingResource::TextureView(grain),
                wgpu::BindingResource::Sampler(&self.sampler), wgpu::BindingResource::Sampler(self.grain_sampler_for(style)),
            ],
            paper_tooth.zip(pt_buf.as_ref()).map(|((v, _), b)| (v, b.as_entire_binding())),
        )
    }
}
