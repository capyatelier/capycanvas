use super::binning::{
    TipMetrics, dab_flow_cap, dab_has_tilt_fade, dab_is_fed, dab_needs_f32_coverage, dab_pixel_bounds, encode_dab_rgb,
    is_hairline,
};
use super::pool::{SLOT_SIDE, StorageMode};
use crate::IdMap;
use layer_core::{
    BlendSpace, BrushAccumulation, BrushTip, GrainPlacement,
    color::{LayerColorMode, RgbSpace},
};
use layer_render::{Dab, DabMode, DabStyle};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TipBounds {
    pub extent: [u32; 2],
    pub min: [u32; 2],
    pub max: [u32; 2],
}

impl TipBounds {
    pub const FULL: Self = Self { extent: [0, 0], min: [0, 0], max: [0, 0] };

    pub fn of_bytes(bytes: &[u8], width: u32, height: u32) -> Self {
        let (w, h) = (width as usize, height as usize);
        if w == 0 || h == 0 || bytes.len() < w.saturating_mul(h) { return Self::FULL; }
        let (mut min, mut max) = ([width, height], [0u32; 2]);
        for (y, row) in bytes[..w * h].chunks_exact(w).enumerate() {
            if let Some(first) = row.iter().position(|&b| b != 0) {
                let last = row.iter().rposition(|&b| b != 0).unwrap() + 1;
                min = [min[0].min(first as u32), min[1].min(y as u32)];
                max = [max[0].max(last as u32), y as u32 + 1];
            }
        }
        Self { extent: [width, height], min: [min[0].min(max[0]), min[1].min(max[1])], max }
    }

    pub fn local_rect(self, lod: f32) -> Option<[f32; 4]> {
        if self.extent[0] == 0 || self.extent[1] == 0 || !lod.is_finite() || lod < 0.0 {
            return Some([-1.0, -1.0, 1.0, 1.0]);
        }
        if self.min[0] >= self.max[0] || self.min[1] >= self.max[1] { return None; }
        let max_lvl = (32 - self.extent[0].max(self.extent[1]).leading_zeros()).saturating_sub(1);
        let levels = [(lod.floor() as u32).min(max_lvl), (lod.ceil() as u32).min(max_lvl)];
        let axis = |a: usize| {
            let uv = levels.into_iter().fold([1.0f32, 0.0f32], |[lo_u, hi_u], level| {
                let shift = level.min(31);
                let dim = (self.extent[a] >> shift).max(1);
                if dim == 1 { return [0.0, 1.0]; }
                let (lo, hi) = (self.min[a] >> shift, self.max[a].div_ceil(1u32 << shift).min(dim));
                [lo_u.min(((lo as f32 - 2.0) / dim as f32).clamp(0.0, 1.0)), hi_u.max(((hi as f32 + 2.0) / dim as f32).clamp(0.0, 1.0))]
            });
            [2.0 * uv[0] - 1.0, 2.0 * uv[1] - 1.0]
        };
        let ([lx0, lx1], [ly0, ly1]) = (axis(0), axis(1));
        Some([lx0, ly0, lx1, ly1])
    }
}

pub(crate) struct TipSource {
    pub view: wgpu::TextureView,
    pub side: u32,
    pub identity: u64,
    pub is_bitmap: bool,
    pub l_tip_euc: f32,
    pub rim_max: f32,
    pub coverage: Vec<f32>,
    pub bounds: Vec<TipBounds>,
}

impl TipSource {
    pub(crate) fn metrics(&self) -> TipMetrics<'_> {
        TipMetrics { side: self.side, coverage: &self.coverage, bounds: &self.bounds }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ReducedPlan {
    pub mode: StorageMode,
    pub post_grain_mult: bool,
    pub grain_depth: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SlotCertState {
    pub sum_b: f64,
    pub sum_grad: f64,
    pub max_grad: f64,
    pub sum_sample_err: f64,
    pub max_sample_err: f64,
    pub dab_hits: u32,
    pub batch_writes: u32,
}

#[derive(Clone, Debug)]
pub(crate) struct ReducedCert {
    pub plan: ReducedPlan,
    pub pitch: u32,
    pub tip_identity: u64,
    pub grain_identity: u64,
    pub fixed_cap: Option<f32>,
    pub max_cap: f32,
    pub slots: IdMap<[u32; 2], SlotCertState>,
}

const BERNOULLI_E: [f64; 64] = [
    0.012746, 0.035914, 0.065871, 0.099176, 0.133450, 0.167216, 0.199635, 0.230282,
    0.258992, 0.285752, 0.310633, 0.333751, 0.355241, 0.375241, 0.393884, 0.411296,
    0.427591, 0.442872, 0.457233, 0.470755, 0.483514, 0.495574, 0.506994, 0.517827,
    0.528120, 0.537913, 0.547246, 0.556151, 0.564659, 0.572798, 0.580593, 0.588067,
    0.595240, 0.602132, 0.608759, 0.615138, 0.621283, 0.627208, 0.632924, 0.638445,
    0.643779, 0.648937, 0.653928, 0.658761, 0.663443, 0.667982, 0.672384, 0.676657,
    0.680806, 0.684836, 0.688754, 0.692564, 0.696270, 0.699877, 0.703390, 0.706812,
    0.710147, 0.713398, 0.716569, 0.719662, 0.722682, 0.725630, 0.728509, 0.731322,
];

const ETA: f64 = 0.5 / 65535.0;
const EPS: f64 = 1.0 / 16_777_216.0;
const FILTER_UNIT_ERR: f64 = 1.0 / 510.0;
const DELTA_APPLY: f64 = 0.15 / 255.0;
const BUDGET: f64 = 2.0 / 255.0;
const LAMBDA_ANCHOR4: f64 = 1.632;

pub(crate) fn e_bernoulli(d: f64) -> f64 {
    let d = d.clamp(0.0, 1.0);
    if d <= 0.0 {
        return 0.0;
    }
    let mut dk = d * d * d * d;
    let mut worst = 0.0_f64;
    for &ek in &BERNOULLI_E {
        worst = worst.max(dk * ek);
        dk *= d;
    }
    worst.max(2.64 * dk)
}

pub(crate) fn mask_coverage(bytes: &[u8]) -> f32 {
    let total: u64 = bytes.iter().map(|&b| u64::from(b)).sum();
    let mean = total as f32 / (255.0 * bytes.len().max(1) as f32);
    (mean / std::f32::consts::FRAC_PI_4).min(1.0)
}

pub(crate) fn compute_mask_gradient_and_rim(bytes: &[u8], width: u32, height: u32) -> (f32, f32) {
    if width == 0 || height == 0 || bytes.len() < (width as usize).saturating_mul(height as usize) {
        return (f32::INFINITY, 1.0);
    }
    let w = width as usize;
    let h = height as usize;
    let mut rim_max = 0u8;
    for x in 0..w {
        rim_max = rim_max.max(bytes[x]).max(bytes[(h - 1) * w + x]);
    }
    for y in 0..h {
        rim_max = rim_max.max(bytes[y * w]).max(bytes[y * w + (w - 1)]);
    }
    let mut l_tip = 0.0_f32;
    for y in 0..h.saturating_sub(1) {
        let row0 = y * w;
        let row1 = (y + 1) * w;
        for x in 0..w.saturating_sub(1) {
            let a = f32::from(bytes[row0 + x]) / 255.0;
            let b = f32::from(bytes[row0 + x + 1]) / 255.0;
            let c = f32::from(bytes[row1 + x]) / 255.0;
            let d = f32::from(bytes[row1 + x + 1]) / 255.0;
            let l_cell = (b - a)
                .hypot(c - a)
                .max((b - a).hypot(d - b))
                .max((d - c).hypot(c - a))
                .max((d - c).hypot(d - b));
            l_tip = l_tip.max(l_cell);
        }
    }
    (l_tip, f32::from(rim_max) / 255.0)
}

fn classify_reduced_plan(
    style: &DabStyle,
    is_mask: bool,
    grain_depth: f32,
) -> Option<ReducedPlan> {
    match layer_render::stamp_reduced_plan_kind(style, is_mask, grain_depth)? {
        layer_render::StampReducedKind::Single => Some(ReducedPlan {
            mode: StorageMode::ReducedSingle,
            post_grain_mult: false,
            grain_depth: 0.0,
        }),
        layer_render::StampReducedKind::SinglePostGrain => Some(ReducedPlan {
            mode: StorageMode::ReducedSingle,
            post_grain_mult: true,
            grain_depth,
        }),
        layer_render::StampReducedKind::Anchor4 => Some(ReducedPlan {
            mode: StorageMode::ReducedAnchor4,
            post_grain_mult: false,
            grain_depth,
        }),
    }
}

pub(crate) fn static_reduced_mode_for_style(style: &DabStyle, is_mask: bool) -> Option<StorageMode> {
    if !style.is_stamp() || (!is_mask && style.stamp_wet_mix()) || !matches!(style.tip, BrushTip::Mask(_)) {
        return None;
    }
    let depth = style.grain.as_ref().map_or(0.0, |g| g.depth);
    classify_reduced_plan(style, is_mask, depth).map(|plan| plan.mode)
}

pub(crate) fn static_reduced_plan(
    style: &DabStyle,
    tip: &TipSource,
    is_mask: bool,
    is_float: bool,
    color_mode: LayerColorMode,
    grain_depth: f32,
) -> Option<ReducedPlan> {
    if !style.is_stamp()
        || is_float
        || color_mode == LayerColorMode::TwoTone
        || !tip.is_bitmap
        || tip.side == 0
        || tip.rim_max != 0.0
        || !tip.l_tip_euc.is_finite()
    {
        return None;
    }
    classify_reduced_plan(style, is_mask, grain_depth)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn check_batch_cert(
    plan: ReducedPlan,
    pitch: u32,
    existing: Option<&ReducedCert>,
    style: &DabStyle,
    dabs: &[Dab],
    tip: &TipSource,
    grain_identity: u64,
    extent: [u32; 2],
    space: RgbSpace,
    is_mask: bool,
    is_float: bool,
    color_mode: LayerColorMode,
    relief: f32,
    base_rgb: [f32; 3],
) -> Option<ReducedCert> {
    if is_float
        || color_mode == LayerColorMode::TwoTone
        || !tip.is_bitmap
        || tip.side == 0
        || tip.rim_max != 0.0
        || !tip.l_tip_euc.is_finite()
        || (!style.ordered_stamp && dabs.iter().any(dab_has_tilt_fade))
        || dabs.iter().any(|dab| is_hairline(dab, style, 0))
    {
        return None;
    }
    if let Some(prev) = existing
        && (prev.tip_identity != tip.identity || prev.grain_identity != grain_identity)
    {
        return None;
    }
    let rule = style.rendering.accumulation;
    let check_color = !is_mask && style.mode != DabMode::Erase;
    if check_color && base_rgb.iter().any(|&c| !c.is_finite() || !(0.0..=1.0).contains(&c)) {
        return None;
    }
    let check_canvas_grain = style
        .grain
        .as_ref()
        .is_some_and(|g| {
            g.placement == GrainPlacement::CanvasFixed
                && (g.texture.is_some() || style.paper.is_some())
        });
    let mut fixed_cap = existing.and_then(|c| c.fixed_cap);
    let mut max_cap = existing.map_or(0.0_f32, |c| c.max_cap);
    let mut slots = existing.map_or_else(IdMap::default, |c| c.slots.clone());
    let mut touched_this_batch = Vec::new();
    let sx_max = extent[0].div_ceil(SLOT_SIDE);
    let sy_max = extent[1].div_ceil(SLOT_SIDE);
    let max_extent = f64::from(extent[0].max(extent[1]));
    let filter_tex_err = std::f64::consts::SQRT_2 / 16.0;

    for dab in dabs {
        if !dab_is_fed(rule, dab) {
            continue;
        }
        if dab_needs_f32_coverage(rule, dab) {
            return None;
        }
        if check_color {
            let lin = [
                dab.color_rgba_linear[0],
                dab.color_rgba_linear[1],
                dab.color_rgba_linear[2],
            ];
            if lin.iter().any(|&c| !c.is_finite() || !(0.0..=1.0).contains(&c)) {
                return None;
            }
            let rgb = encode_dab_rgb(lin, space, style.blend_space, style.mode);
            if rgb != base_rgb {
                return None;
            }
        }
        if check_canvas_grain {
            let gd = (dab.material[0] * relief).clamp(0.0, 1.0);
            if gd != plan.grain_depth {
                return None;
            }
        }
        let (eff_flow, cap) = dab_flow_cap(rule, dab);
        if rule == BrushAccumulation::Uniform {
            match fixed_cap {
                Some(fc) if plan.mode == StorageMode::ReducedAnchor4 && cap != fc => {
                    return None;
                }
                None => fixed_cap = Some(cap),
                _ => {}
            }
            max_cap = max_cap.max(cap);
        }
        let rx = dab.radii[0].max(0.005);
        let ry = dab.radii[1].max(0.005);
        let min_r = rx.min(ry);
        let max_r = rx.max(ry);
        let m_i = 2.0 * f64::from(min_r) / f64::from(tip.side);
        if m_i < f64::from(pitch) {
            return None;
        }
        let Some((min_x, min_y, max_x, max_y)) = dab_pixel_bounds(dab, false, extent) else {
            continue;
        };
        if min_x < pitch
            || min_y < pitch
            || max_x + pitch > extent[0]
            || max_y + pitch > extent[1]
        {
            return None;
        }
        let sx0 = (min_x - pitch) / SLOT_SIDE;
        let sy0 = (min_y - pitch) / SLOT_SIDE;
        let sx1 = (max_x + pitch).div_ceil(SLOT_SIDE).min(sx_max);
        let sy1 = (max_y + pitch).div_ceil(SLOT_SIDE).min(sy_max);
        let b = f64::from(eff_flow);
        let grad = b * f64::from(tip.l_tip_euc) / m_i;
        let aspect = f64::from(max_r) / f64::from(min_r);
        let coord_tex_err = std::f64::consts::SQRT_2
            * (4.0 * aspect + max_extent / f64::from(min_r) + 1.0)
            * EPS
            * f64::from(tip.side);
        let sample_err =
            b * ((filter_tex_err + coord_tex_err) * f64::from(tip.l_tip_euc) + FILTER_UNIT_ERR);
        for sy in sy0..sy1 {
            for sx in sx0..sx1 {
                let coord = [sx, sy];
                let entry = slots.entry(coord).or_default();
                entry.sum_b += b;
                entry.sum_grad += grad;
                entry.max_grad = entry.max_grad.max(grad);
                entry.sum_sample_err += sample_err;
                entry.max_sample_err = entry.max_sample_err.max(sample_err);
                entry.dab_hits = entry.dab_hits.saturating_add(1);
                touched_this_batch.push(coord);
            }
        }
    }

    touched_this_batch.sort_unstable();
    touched_this_batch.dedup();
    let h = f64::from(pitch);
    let cap_scale = if rule == BrushAccumulation::Uniform {
        f64::from(max_cap.clamp(0.0, 1.0))
    } else {
        1.0
    };
    let lambda = if plan.mode == StorageMode::ReducedAnchor4 {
        LAMBDA_ANCHOR4
    } else {
        1.0
    };
    let d = f64::from(plan.grain_depth);
    let resolve_gain = if !is_mask
        && style.mode != DabMode::Erase
        && style.blend_space == BlendSpace::Perceptual
    {
        match space {
            RgbSpace::Srgb | RgbSpace::DisplayP3 => 2.4 / 1.055,
            RgbSpace::AdobeRgb => 563.0 / 256.0,
            RgbSpace::ProPhoto => 1.8,
        }
    } else {
        1.0
    };

    for coord in touched_this_batch {
        let state = slots.get_mut(&coord)?;
        state.batch_writes = state.batch_writes.saturating_add(1);
        let e_spatial = match rule {
            BrushAccumulation::Max => state.max_grad * h * std::f64::consts::FRAC_1_SQRT_2,
            BrushAccumulation::Flow => state.sum_grad * h * std::f64::consts::FRAC_1_SQRT_2,
            BrushAccumulation::Uniform => {
                cap_scale * state.sum_grad * h * std::f64::consts::FRAC_1_SQRT_2
            }
            BrushAccumulation::Gradual | BrushAccumulation::Capped => return None,
        };
        let e_grain = if plan.mode == StorageMode::ReducedAnchor4 && state.dab_hits >= 4 {
            let lagrange = state.sum_b.powi(4) * d.powi(4) / 1944.0;
            cap_scale * e_bernoulli(d).min(lagrange)
        } else {
            0.0
        };
        let e_sample = match rule {
            BrushAccumulation::Max => state.max_sample_err,
            BrushAccumulation::Flow => state.sum_sample_err,
            BrushAccumulation::Uniform => cap_scale * state.sum_sample_err,
            BrushAccumulation::Gradual | BrushAccumulation::Capped => return None,
        };
        let delta_num = match rule {
            BrushAccumulation::Max => ETA + 2.0 * EPS,
            _ => {
                f64::from(state.batch_writes) * (ETA + EPS)
                    + 16.0 * f64::from(state.dab_hits) * EPS
            }
        };
        let delta_record = match rule {
            BrushAccumulation::Max => ETA,
            BrushAccumulation::Flow => f64::from(state.dab_hits) * ETA,
            BrushAccumulation::Uniform => ETA + cap_scale * f64::from(state.dab_hits) * ETA,
            BrushAccumulation::Gradual | BrushAccumulation::Capped => return None,
        };
        let total = resolve_gain
            * (e_spatial
                + e_grain
                + (lambda + 1.0) * e_sample
                + lambda * (delta_num + delta_record)
                + DELTA_APPLY);
        if !total.is_finite() || total > BUDGET {
            return None;
        }
    }

    Some(ReducedCert {
        plan,
        pitch,
        tip_identity: tip.identity,
        grain_identity,
        fixed_cap,
        max_cap,
        slots,
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn try_initial_reduced(
    style: &DabStyle,
    dabs: &[Dab],
    tip: &TipSource,
    grain_identity: u64,
    extent: [u32; 2],
    space: RgbSpace,
    is_mask: bool,
    is_float: bool,
    color_mode: LayerColorMode,
    grain_depth: f32,
    relief: f32,
    base_rgb: [f32; 3],
) -> Option<ReducedCert> {
    if style.stamp_wet_mix() {
        return None;
    }
    let plan = static_reduced_plan(style, tip, is_mask, is_float, color_mode, grain_depth)?;
    if !dabs.iter().any(|d| dab_is_fed(style.rendering.accumulation, d)) {
        return None;
    }
    for pitch in [4u32, 2u32] {
        if let Some(cert) = check_batch_cert(
            plan,
            pitch,
            None,
            style,
            dabs,
            tip,
            grain_identity,
            extent,
            space,
            is_mask,
            is_float,
            color_mode,
            relief,
            base_rgb,
        ) {
            return Some(cert);
        }
    }
    None
}
