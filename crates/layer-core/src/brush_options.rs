use crate::{BrushError, BrushSnapshot, BrushTarget, BrushTip};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::f32::consts::{FRAC_1_SQRT_2, SQRT_2};
use std::sync::Arc;

pub const NATURAL_CURVE_SAMPLES: usize = 1024;
pub const MAX_NATURAL_CURVE_KNOTS: usize = 4096;

pub const SIZE_UNIT_PX: f32 = 256.0;
pub const ANALYTIC_UNIT_SCALE: f32 = 0.8157;
pub const SPACING_FLOOR: f32 = 0.0083;
pub const DEFAULT_TILT_ANGLE_FRACTION: f32 = 0.1;
pub const DEFAULT_PREVIEW_SIZE: f32 = 0.3;
pub const MAX_CHOSEN_BRUSH_DIAMETER: f32 = 10_000.0;

fn canonical_zero(v: f32) -> f32 { if v == 0.0 { 0.0 } else { v } }

pub fn parse_curve_point(text: &str) -> Option<[f32; 2]> {
    let inner = text
        .trim_start_matches(|c: char| c.is_whitespace() || c == '{')
        .trim_end_matches(|c: char| c.is_whitespace() || c == '}');
    let (rx, ry) = inner.split_once(',')?;
    let x = rx.trim().parse::<f32>().ok().filter(|v| v.is_finite())?;
    let y = ry.trim().parse::<f32>().ok().filter(|v| v.is_finite())?;
    Some([x, y])
}

pub fn is_diagonal_raw(raw_points: &[[f32; 2]]) -> bool {
    raw_points.iter().all(|&[x, y]| (x - y).abs() < 0.001)
}

pub fn normalize_natural_knots(points: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let mut clamped: Vec<[f32; 2]> = points.iter()
        .filter(|p| p[0].is_finite() && p[1].is_finite())
        .map(|&[x, y]| [canonical_zero(x.clamp(0.0, 1.0)), canonical_zero(y.clamp(0.0, 1.0))])
        .collect();
    clamped.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let mut out = Vec::with_capacity(clamped.len());
    for pt in clamped {
        if out.last().is_none_or(|prev: &[f32; 2]| pt[0] - prev[0] >= 1e-6) { out.push(pt); }
    }
    if out.len() < 2 { vec![[0.0, 0.0], [1.0, 1.0]] } else { out }
}

pub fn valid_natural_knots(knots: &[[f32; 2]]) -> bool {
    (2..=MAX_NATURAL_CURVE_KNOTS).contains(&knots.len())
        && knots.iter().flatten().all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        && knots.windows(2).all(|w| w[1][0] - w[0][0] >= 1e-6)
}

pub fn compile_natural_curve(knots: &[[f32; 2]]) -> [f32; NATURAL_CURVE_SAMPLES] {
    let owned;
    let pts = if valid_natural_knots(knots) { knots } else { owned = normalize_natural_knots(knots); &owned };
    let (n, scale) = (pts.len(), NATURAL_CURVE_SAMPLES as f32);
    let xs: Vec<f32> = pts.iter().map(|p| p[0] * scale).collect();
    let ys: Vec<f32> = pts.iter().map(|p| p[1] * scale).collect();
    let mut second = vec![0.0_f32; n];
    if n >= 3 {
        let interior = n - 2;
        let (mut diag, mut upper, mut rhs) = (vec![0.0_f32; interior], vec![0.0_f32; interior], vec![0.0_f32; interior]);
        for i in 1..n - 1 {
            let (hl, hr, idx) = (xs[i] - xs[i - 1], xs[i + 1] - xs[i], i - 1);
            (diag[idx], upper[idx], rhs[idx]) = (2.0 * (hl + hr), hr, 6.0 * ((ys[i + 1] - ys[i]) / hr - (ys[i] - ys[i - 1]) / hl));
            if idx > 0 {
                let factor = hl / diag[idx - 1];
                diag[idx] -= factor * upper[idx - 1];
                rhs[idx] -= factor * rhs[idx - 1];
            }
        }
        second[n - 2] = rhs[interior - 1] / diag[interior - 1];
        for idx in (0..interior - 1).rev() { second[idx + 1] = (rhs[idx] - upper[idx] * second[idx + 2]) / diag[idx]; }
    }
    let max_index = (NATURAL_CURVE_SAMPLES - 1) as f32;
    let (mut table, mut span) = ([0.0_f32; NATURAL_CURVE_SAMPLES], 0usize);
    for (j, slot) in table.iter_mut().enumerate() {
        let x = j as f32;
        let y = if x <= xs[0] { ys[0] } else if x >= xs[n - 1] { ys[n - 1] } else {
            while span + 1 < n - 1 && xs[span + 1] < x { span += 1; }
            let h = xs[span + 1] - xs[span];
            let (a, b) = ((xs[span + 1] - x) / h, (x - xs[span]) / h);
            a * ys[span] + b * ys[span + 1] + ((a * a * a - a) * second[span] + (b * b * b - b) * second[span + 1]) * (h * h) / 6.0
        };
        *slot = (y / max_index).clamp(0.0, 1.0);
    }
    table
}

pub fn sample_uniform_table<const N: usize>(table: &[f32; N], x: f32) -> f32 {
    let pos = x.clamp(0.0, 1.0) * (N - 1) as f32;
    let lo = (pos as usize).min(N - 1);
    let hi = (lo + 1).min(N - 1);
    table[lo] + (table[hi] - table[lo]) * (pos - lo as f32)
}

pub fn sample_natural_curve(table: &[f32; NATURAL_CURVE_SAMPLES], x: f32) -> f32 {
    if !x.is_finite() { table[0] } else { sample_uniform_table(table, x) }
}

#[derive(Debug)]
struct NaturalCurveData { knots: Arc<[[u32; 2]]>, samples: [f32; NATURAL_CURVE_SAMPLES] }

#[derive(Clone, Debug)]
pub struct NaturalCurveTable(Arc<NaturalCurveData>);
impl PartialEq for NaturalCurveTable {
    fn eq(&self, other: &Self) -> bool { Arc::ptr_eq(&self.0, &other.0) || self.0.samples == other.0.samples }
}

fn knot_bits(normalized: &[[f32; 2]]) -> Vec<[u32; 2]> {
    normalized.iter().map(|&[x, y]| [x.to_bits(), y.to_bits()]).collect()
}

fn same_slot(a: &Option<NaturalCurveTable>, b: &Option<NaturalCurveTable>) -> bool {
    matches!((a, b), (None, None)) || matches!((a, b), (Some(a), Some(b)) if a.shares_storage_with(b))
}

impl NaturalCurveTable {
    pub fn from_knots(knots: &[[f32; 2]]) -> Self { CompiledCurveSet::resolve_table(knots, |_| None) }
    fn from_normalized(knots: Arc<[[u32; 2]]>, normalized: &[[f32; 2]]) -> Self {
        Self(Arc::new(NaturalCurveData { knots, samples: compile_natural_curve(normalized) }))
    }
    fn matches_raw(&self, knots: &[[f32; 2]]) -> bool {
        let eq = |pts: &[[f32; 2]]| pts.len() == self.0.knots.len()
            && pts.iter().zip(&*self.0.knots).all(|(&[x, y], &[kx, ky])| {
                canonical_zero(x).to_bits() == kx && canonical_zero(y).to_bits() == ky
            });
        eq(knots) || eq(&normalize_natural_knots(knots))
    }
    pub fn sample(&self, x: f32) -> f32 { sample_natural_curve(&self.0.samples, x) }
    pub(crate) fn samples(&self) -> &[f32] { &self.0.samples }
    pub(crate) fn knots(&self) -> Vec<[f32; 2]> { self.0.knots.iter().map(|point| point.map(f32::from_bits)).collect() }
    pub fn shares_storage_with(&self, other: &Self) -> bool { Arc::ptr_eq(&self.0, &other.0) }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum ResponseChannel {
    PressureOverall = 0, PressureSize = 1, PressureOpacity = 2,
    PlotJitter = 3, PlotJitterLongitudinal = 4, StampCount = 5, StampCountJitter = 6,
    SizeJitter = 7, OpacityJitter = 8, ShapeScatter = 9,
    ShapeRoundnessVerticalJitter = 10, ShapeRoundnessHorizontalJitter = 11,
    GrainMovement = 12, GrainScale = 13, GrainZoom = 14, GrainDepth = 15, GrainDepthJitter = 16,
    Grade = 17, Blur = 18, BlurJitter = 19, Wetness = 20,
    Hue = 21, Saturation = 22, Brightness = 23, SecondaryColor = 24,
    HueJitter = 25, SaturationJitter = 26, LightnessJitter = 27, DarknessJitter = 28, SecondaryColorJitter = 29,
    TransferModulation = 30, Bleed = 31, ShapeRoundness = 32,
    Dilution = 33, Charge = 34, Attack = 35, WetPull = 36, SmudgePull = 37, PlotSpacingJitter = 38,
}

const RESPONSE_CHANNEL_KEYS: [(ResponseChannel, &str); ResponseChannel::COUNT] = {
    use ResponseChannel::*;
    [
        (PressureOverall, "pressure"), (PressureSize, "size@pressure"), (PressureOpacity, "opacity@pressure"),
        (PlotJitter, "scatter_across@pressure"), (PlotJitterLongitudinal, "scatter_along@pressure"), (StampCount, "count@pressure"),
        (StampCountJitter, "count_jitter@pressure"), (SizeJitter, "size_jitter@pressure"), (OpacityJitter, "opacity_jitter@pressure"),
        (ShapeScatter, "rotation_jitter@pressure"), (ShapeRoundnessVerticalJitter, "roundness_v_jitter@pressure"), (ShapeRoundnessHorizontalJitter, "roundness_h_jitter@pressure"),
        (GrainMovement, "grain_movement@pressure"), (GrainScale, "grain_scale@pressure"), (GrainZoom, "grain_zoom@pressure"),
        (GrainDepth, "grain_depth@pressure"), (GrainDepthJitter, "grain_depth_jitter@pressure"), (Grade, "grade@pressure"),
        (Blur, "blur@pressure"), (BlurJitter, "blur_jitter@pressure"), (Wetness, "wetness@pressure"),
        (Hue, "stamp_hue_jitter@pressure"), (Saturation, "stamp_saturation_jitter@pressure"), (Brightness, "stamp_lightness_jitter@pressure"),
        (SecondaryColor, "stamp_secondary_jitter@pressure"), (HueJitter, "color_hue_jitter@pressure"), (SaturationJitter, "color_saturation_jitter@pressure"),
        (LightnessJitter, "color_lightness_jitter@pressure"), (DarknessJitter, "color_darkness_jitter@pressure"), (SecondaryColorJitter, "color_secondary_jitter@pressure"),
        (TransferModulation, "flow@pressure"), (Bleed, "bleed@pressure"), (ShapeRoundness, "roundness@pressure"),
        (Dilution, "dilution@pressure"), (Charge, "charge@pressure"), (Attack, "attack@pressure"),
        (WetPull, "pull@pressure"), (SmudgePull, "smudge_pull@pressure"), (PlotSpacingJitter, "spacing_jitter@pressure"),
    ]
};

impl ResponseChannel {
    pub const COUNT: usize = 39;
    pub const fn saved_key(self) -> &'static str { RESPONSE_CHANNEL_KEYS[self as usize].1 }
    pub fn from_saved_key(key: &str) -> Option<Self> { RESPONSE_CHANNEL_KEYS.iter().find(|&&(_, k)| k == key).map(|&(ch, _)| ch) }
    pub const fn is_through(self) -> bool {
        matches!(self, Self::PressureOverall | Self::PressureSize | Self::PressureOpacity | Self::TransferModulation
            | Self::Bleed | Self::ShapeRoundness | Self::Dilution | Self::Attack | Self::WetPull | Self::SmudgePull)
    }
    pub const fn for_pressure_target(target: BrushTarget) -> Option<Self> {
        Some(match target {
            BrushTarget::Diameter => Self::PressureSize,
            BrushTarget::Opacity => Self::PressureOpacity,
            BrushTarget::Flow => Self::TransferModulation,
            BrushTarget::Aspect => Self::ShapeRoundness,
            BrushTarget::ScatterAcross => Self::PlotJitter,
            BrushTarget::ScatterAlong => Self::PlotJitterLongitudinal,
            BrushTarget::Count => Self::StampCount,
            BrushTarget::GrainDepth => Self::GrainDepth,
            BrushTarget::Hue => Self::Hue,
            BrushTarget::Saturation => Self::Saturation,
            BrushTarget::Lightness => Self::Brightness,
            BrushTarget::SecondaryColor => Self::SecondaryColor,
            BrushTarget::Pull => Self::WetPull,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompiledCurveSet { tables: [Option<NaturalCurveTable>; ResponseChannel::COUNT] }

impl CompiledCurveSet {
    fn resolve_table(
        knots: &[[f32; 2]], find: impl FnOnce(&[[u32; 2]]) -> Option<NaturalCurveTable>,
    ) -> NaturalCurveTable {
        let normalized = normalize_natural_knots(knots);
        let key = knot_bits(&normalized);
        find(&key).unwrap_or_else(|| NaturalCurveTable::from_normalized(key.into(), &normalized))
    }
    pub fn compile_updating<'a>(
        previous: Option<&Arc<Self>>,
        entries: impl IntoIterator<Item = (ResponseChannel, &'a [[f32; 2]])>,
    ) -> Arc<Self> {
        let mut local: HashMap<Arc<[[u32; 2]]>, NaturalCurveTable> = HashMap::new();
        for table in previous.into_iter().flat_map(|p| p.tables.iter().flatten()) {
            local.entry(Arc::clone(&table.0.knots)).or_insert_with(|| table.clone());
        }
        let mut tables: [Option<NaturalCurveTable>; ResponseChannel::COUNT] = std::array::from_fn(|_| None);
        for (channel, knots) in entries {
            let table = Self::resolve_table(knots, |key| local.get(key).cloned());
            local.entry(Arc::clone(&table.0.knots)).or_insert_with(|| table.clone());
            tables[channel as usize] = Some(table);
        }
        if let Some(prev) = previous && tables.iter().zip(&prev.tables).all(|(a, b)| same_slot(a, b)) {
            return Arc::clone(prev);
        }
        Arc::new(Self { tables })
    }
    pub fn with_channel(previous: Option<&Arc<Self>>, channel: ResponseChannel, knots: Option<&[[f32; 2]]>) -> Arc<Self> {
        let mut tables = previous.map_or_else(|| std::array::from_fn(|_| None), |p| p.tables.clone());
        let next_slot = knots.map(|pts| {
            Self::resolve_table(pts, |key| {
                previous.and_then(|p| p.tables.iter().flatten().find(|t| t.0.knots.as_ref() == key)).cloned()
            })
        });
        if let Some(prev) = previous && same_slot(&tables[channel as usize], &next_slot) {
            return Arc::clone(prev);
        }
        tables[channel as usize] = next_slot;
        Arc::new(Self { tables })
    }
    pub fn matches_entries<'a>(&self, entries: impl IntoIterator<Item = (ResponseChannel, &'a [[f32; 2]])>) -> bool {
        let mut seen = [false; ResponseChannel::COUNT];
        for (channel, knots) in entries {
            seen[channel as usize] = true;
            if !self.tables[channel as usize].as_ref().is_some_and(|t| t.matches_raw(knots)) { return false; }
        }
        self.tables.iter().zip(seen).all(|(slot, present)| slot.is_some() == present)
    }
    pub fn table(&self, channel: ResponseChannel) -> Option<&NaturalCurveTable> { self.tables[channel as usize].as_ref() }
    pub fn any(&self) -> bool { self.tables.iter().any(Option::is_some) }
    pub fn sample_opt(set: Option<&Self>, channel: ResponseChannel, p: f32) -> f32 {
        set.and_then(|s| s.table(channel)).map_or(if channel.is_through() { p } else { 1.0 }, |t| t.sample(p))
    }
    pub fn sample(&self, channel: ResponseChannel, p: f32) -> f32 { Self::sample_opt(Some(self), channel, p) }
    pub fn sample_with_overall(&self, ch: ResponseChannel, p: f32) -> f32 {
        self.sample(ch, self.sample(ResponseChannel::PressureOverall, p))
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum CurveEvaluator { #[default] CapyResponse = 0, NaturalTable = 1 }

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")] #[repr(u8)]
pub enum InputFilter { #[default] Causal = 0, Ordered = 1 }
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")] #[repr(u8)]
pub enum CountLaw { #[default] InclusiveRange = 0, GatedExcess = 1 }
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")] #[repr(u8)]
pub enum AmplitudeLaw { #[default] Symmetric = 0, OneSided = 1 }
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")] #[repr(u8)]
pub enum AngleLaw { #[default] FollowRegister = 0, Simultaneous = 1 }

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum AlphaCutoffMode { #[default] Smooth = 0, Hard = 1 }

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum TaperClock { Classic = 0, Timed = 1 }

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AlphaCutoff { Off, Smooth(f32), Hard(f32) }

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolSlot { #[default] Paint = 0, Smudge = 1, Erase = 2 }

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolSliderPair { pub size: f32, pub opacity: f32 }

impl ToolSliderPair {
    pub fn from_raw(size: f64, opacity: f64) -> Self {
        Self { size: (size.clamp(0.0, 1.0).powf(1.0 / 2.2) as f32).clamp(0.0, 1.0), opacity: opacity.clamp(0.0, 1.0) as f32 }
    }
    pub fn preview_fallback(preview_size: f32) -> Self {
        Self { size: (f64::from(preview_size).clamp(0.0, 1.0).powf(1.0 / 2.2) as f32).clamp(0.0, 1.0), opacity: 1.0 }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TiltGateChannel {
    ScatterAcross, ScatterAlong, StampCount, GrainDepth, Size, Opacity, Gradation, Bleed, Roundness,
    Hue, Saturation, Brightness, SecondaryColor,
    HueJitter, SaturationJitter, LightnessJitter, DarknessJitter, SecondaryColorJitter,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TiltGate {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub angle: Option<f32>,
}

use crate::{default_one, is_one_f32, is_zero_f32};

fn default_preview_size() -> f32 { DEFAULT_PREVIEW_SIZE }
fn default_preview_pressure_scale() -> f32 { 0.5 }
fn default_finger_pressure() -> [f32; 3] { [1.0; 3] }
fn default_tilt_angle() -> f32 { DEFAULT_TILT_ANGLE_FRACTION }
fn is_no_tool_pairs(v: &[Option<ToolSliderPair>; 3]) -> bool { v.iter().all(Option::is_none) }
fn is_default_finger_pressure(v: &[f32; 3]) -> bool { *v == [1.0; 3] }
fn is_true_bool(v: &bool) -> bool { *v }
fn is_zero_arr<const N: usize>(v: &[f32; N]) -> bool { *v == [0.0; N] }
fn is_default_tilt_angle(v: &f32) -> bool { *v == DEFAULT_TILT_ANGLE_FRACTION }

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrokePreviewParams {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub stamp: bool,
    #[serde(default = "default_preview_size")] pub size: f32,
    #[serde(default, skip_serializing_if = "is_zero_f32")] pub pressure_min: f32,
    #[serde(default = "default_preview_pressure_scale")] pub pressure_scale: f32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub tilt_enabled: bool,
    #[serde(default, skip_serializing_if = "is_zero_f32")] pub tilt_offset: f32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub wet_mix: bool,
}

impl Default for StrokePreviewParams {
    fn default() -> Self {
        Self { stamp: false, size: DEFAULT_PREVIEW_SIZE, pressure_min: 0.0, pressure_scale: 0.5, tilt_enabled: false, tilt_offset: 0.0, wet_mix: false }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrushOptions {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub spacing_caps_size: bool,
    #[serde(default, skip_serializing_if = "is_no_tool_pairs")] pub tool_pairs: [Option<ToolSliderPair>; 3],
    #[serde(default = "default_finger_pressure", skip_serializing_if = "is_default_finger_pressure")] pub finger_pressure: [f32; 3],
    #[serde(default, skip_serializing_if = "is_zero_f32")] pub spacing_speed: f32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub legacy_spacing_stride: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub recursive_mixing: bool,
    #[serde(default = "default_tilt_angle", skip_serializing_if = "is_default_tilt_angle")] pub global_tilt_angle: f32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub tilt_gates: BTreeMap<TiltGateChannel, TiltGate>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub classic_tip_lod: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub sharp_grain: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub preview: Option<StrokePreviewParams>,
    #[serde(default, skip_serializing_if = "is_zero_arr")] pub motion: [f32; 3],
    #[serde(default, skip_serializing_if = "is_zero_arr")] pub lane_response: [f32; 5],
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub screen_size: bool,
    #[serde(default, skip_serializing_if = "is_zero_arr")] pub axis_jitter: [f32; 2],
    #[serde(default = "default_one", skip_serializing_if = "is_one_f32")] pub tilt_compression: f32,
    #[serde(default = "default_one", skip_serializing_if = "is_one_f32")] pub tilt_roundness_max: f32,
    #[serde(default, skip_serializing_if = "is_zero_f32")] pub tilt_roundness_amount: f32,
    #[serde(default, skip_serializing_if = "is_zero_f32")] pub pressure_roundness_amount: f32,
    #[serde(default, skip_serializing_if = "is_zero_f32")] pub size_tilt: f32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub oriented: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub roll_relative: bool,
    #[serde(default, skip_serializing_if = "is_zero_f32")] pub run_out: f32,
    #[serde(default, skip_serializing_if = "is_zero_arr")] pub darkness_jitter: [f32; 2],
    #[serde(default, skip_serializing_if = "is_zero_f32")] pub grain_depth_min: f32,
    #[serde(default, skip_serializing_if = "is_zero_f32")] pub grain_depth_jitter: f32,
    #[serde(default, skip_serializing_if = "is_zero_f32")] pub grain_movement: f32,
    #[serde(default, skip_serializing_if = "is_zero_f32")] pub grain_zoom: f32,
    #[serde(default, skip_serializing_if = "is_zero_arr")] pub bleed: [f32; 2],
    #[serde(default, skip_serializing_if = "Option::is_none")] pub burnt_edge_blend: Option<crate::BrushBlendMode>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub gamma_blend: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub touch_taper: Option<[f32; 5]>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub pen_taper: Option<[f32; 5]>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub taper_clock: Option<TaperClock>,
    #[serde(default, skip_serializing_if = "is_zero_f32")] pub taper_pressure: f32,
    #[serde(default = "default_true", skip_serializing_if = "is_true_bool")] pub animate_tip: bool,
}

impl Default for BrushOptions {
    fn default() -> Self {
        Self {
            spacing_caps_size: false, tool_pairs: [None; 3], finger_pressure: [1.0; 3], spacing_speed: 0.0,
            legacy_spacing_stride: false, recursive_mixing: false, global_tilt_angle: DEFAULT_TILT_ANGLE_FRACTION,
            tilt_gates: BTreeMap::new(), classic_tip_lod: false, sharp_grain: false, preview: None,
            motion: [0.0; 3], lane_response: [0.0; 5], screen_size: false, axis_jitter: [0.0; 2],
            tilt_compression: 1.0, tilt_roundness_max: 1.0, tilt_roundness_amount: 0.0,
            pressure_roundness_amount: 0.0, size_tilt: 0.0, oriented: false, roll_relative: false,
            run_out: 0.0, darkness_jitter: [0.0; 2], grain_depth_min: 0.0, grain_depth_jitter: 0.0,
            grain_movement: 0.0, grain_zoom: 0.0, bleed: [0.0; 2], burnt_edge_blend: None, gamma_blend: false,
            touch_taper: None, pen_taper: None, taper_clock: None, taper_pressure: 0.0, animate_tip: true,
        }
    }
}

impl BrushOptions {
    pub fn is_default(&self) -> bool { *self == Self::default() }
    pub fn stride(&self) -> f32 { if self.legacy_spacing_stride { FRAC_1_SQRT_2 } else { 1.0 } }
    pub fn shape_lod_ceiling(&self) -> u32 { if self.classic_tip_lod { 4 } else { 5 } }
    pub fn effective_tilt_angle(&self, channel: TiltGateChannel) -> f32 {
        self.tilt_gates.get(&channel).and_then(|g| g.angle).unwrap_or(self.global_tilt_angle)
    }
    pub fn tilt_enabled(&self, channel: TiltGateChannel) -> bool {
        self.tilt_gates.get(&channel).is_some_and(|g| g.enabled)
    }
    pub fn effective_pair(&self, slot: ToolSlot) -> ToolSliderPair {
        let fallback = self.preview.map_or(DEFAULT_PREVIEW_SIZE, |p| p.size);
        self.tool_pairs[slot as usize].unwrap_or_else(|| ToolSliderPair::preview_fallback(fallback))
    }
    pub fn validate(&self) -> Result<(), BrushError> {
        let unit = |v: f32| v.is_finite() && (0.0..=1.0).contains(&v);
        let signed = |v: f32| v.is_finite() && (-1.0..=1.0).contains(&v);
        let scalars = [
            self.spacing_speed, self.global_tilt_angle, self.tilt_compression, self.tilt_roundness_max,
            self.run_out, self.grain_depth_min, self.grain_depth_jitter,
            self.grain_movement, self.grain_zoom, self.taper_pressure,
        ];
        let valid = self.tool_pairs.iter().flatten().all(|p| unit(p.size) && unit(p.opacity))
            && self.finger_pressure.into_iter().chain(self.motion).chain(self.lane_response)
                .chain(self.axis_jitter).chain(self.darkness_jitter).chain(self.bleed).chain(scalars).all(unit)
            && self.touch_taper.is_none_or(|t| t.into_iter().all(unit))
            && self.pen_taper.is_none_or(|t| t.into_iter().all(unit))
            && (0.0..=1000.0).contains(&self.size_tilt)
            && signed(self.tilt_roundness_amount) && signed(self.pressure_roundness_amount)
            && self.tilt_gates.values().all(|g| g.angle.is_none_or(unit))
            && self.preview.is_none_or(|p| {
                [p.size, p.pressure_min, p.pressure_scale, p.tilt_offset].into_iter().all(signed)
            });
        if valid { Ok(()) } else { Err(BrushError::InvalidAdvanced) }
    }
}

pub fn tilt_reach(lean: f32, angle: f32) -> f32 {
    if !lean.is_finite() { return 0.0; }
    let flat = (1.0 - lean / std::f32::consts::FRAC_PI_2).clamp(0.0, 1.0).max(0.28648);
    (1.0 - (flat - 0.19099) / (0.19099 + 0.61802 * angle.clamp(0.0, 1.0))).clamp(1.0 / 1024.0, 1.0)
}
pub fn tilt_compression_factor(compression: f32, heading: f32, azimuth_alpha: f32, chord_len: f32) -> f32 {
    let c = compression.clamp(0.0, 1.0);
    if c <= 0.0 || !chord_len.is_finite() || chord_len <= 0.0 { return 1.0; }
    let q = (((heading - azimuth_alpha) / std::f32::consts::FRAC_PI_2 + 1.0).rem_euclid(2.0) - 1.0).abs();
    (1.0 - c + c * q * (q + (1.0 - 1.0 / (chord_len * chord_len))).max(0.0).sqrt()).clamp(0.0, 1.0)
}

pub fn tip_unit_px(analytic: bool) -> f32 { SIZE_UNIT_PX * if analytic { ANALYTIC_UNIT_SCALE } else { 1.0 } }
pub fn tip_size_unit_px(tip: &BrushTip) -> f32 { tip_unit_px(*tip == BrushTip::AnalyticEllipse) }
pub fn decode_spacing(raw: f64) -> f32 { SPACING_FLOOR + (2.0 * SQRT_2) * ((raw / 2.0).max(0.0).powf(1.0 / 2.2) as f32).clamp(0.0, 1.0).powf(2.2) }
pub fn recovered_raw_spacing(spacing: f32) -> f32 { (spacing - SPACING_FLOOR) / SQRT_2 }
pub fn spacing_offset_px(spacing: f32) -> f32 { 0.5 + (spacing.max(0.005) - SPACING_FLOOR).max(0.0) / SQRT_2 }
pub fn spacing_ceiling_px(spacing: f32, analytic: bool) -> f32 {
    tip_unit_px(analytic) * (1.0 + 15.0 * (recovered_raw_spacing(spacing) / 0.02).clamp(0.0, 1.0))
}
pub fn resolve_size_bounds_px(spacing: f32, analytic: bool, capped: bool, min_px: f32, max_px: f32) -> (f32, f32) {
    let raw = if capped { spacing_ceiling_px(spacing, analytic).min(max_px.max(0.5)) } else { max_px };
    let upper = raw.clamp(0.01, crate::MAX_BRUSH_DIAMETER);
    (upper.min(min_px).max(0.0), upper)
}
pub fn slider_diameter_px(lower: f32, upper: f32, slider: f32) -> f32 { (lower + (upper - lower) * slider.clamp(0.0, 1.0).powf(2.2)).max(0.5) }
pub fn spacing_step_raw_px(spacing: f32, legacy_stride: bool, diameter: f32, analytic: bool, aspect: f32, taper_thinning: f32) -> f32 {
    let square = if analytic { diameter / ANALYTIC_UNIT_SCALE } else { diameter };
    let stride = if legacy_stride { FRAC_1_SQRT_2 } else { 1.0 };
    spacing.max(0.005) * square * taper_thinning * (262.0 / 256.0) * aspect.min(1.0) * stride + spacing_offset_px(spacing)
}
pub fn spacing_step_px(spacing: f32, legacy_stride: bool, diameter: f32, analytic: bool, aspect: f32, taper_thinning: f32) -> f32 {
    spacing_step_raw_px(spacing, legacy_stride, diameter, analytic, aspect, taper_thinning).max(0.25)
}
pub fn decode_scatter_diameters(raw: f64) -> f32 { 3.0 * ((raw / 3.0).max(0.0).powf(1.0 / 2.2) as f32).clamp(0.0, 2.0).powf(2.2) }
pub const MIN_GRAIN_SCALE: f32 = 16.0 * (4.0 / 1024.0) * (4.0 / 1024.0);
pub fn ordered_grain_base(scale: f32) -> (f32, f32) {
    let a = (1024.0 * (scale.max(0.0) / 16.0).sqrt().clamp(0.0, 1.0)).max(4.0);
    (a, 16.0 * (a / 1024.0) * (a / 1024.0))
}

#[derive(Clone, Debug, PartialEq)]
pub struct MotionKernel { pub radius: usize, pub weights: Arc<[f32]> }
pub fn compile_motion_kernel(motion_amount: f32, expression: f32, rate: f64) -> MotionKernel {
    let (amount, expr) = (f64::from(motion_amount.clamp(0.0, 1.0)), f64::from(expression.clamp(0.0, 1.0)));
    if amount <= 0.0 || !rate.is_finite() || rate <= 0.0 { return MotionKernel { radius: 0, weights: Arc::from([1.0_f32]) }; }
    let a = amount.powf(0.01);
    let cutoff = rate * (1.0 - a) + a / 16.0;
    let wanted = (rate / cutoff) * (1.0 + 7.0 * expr);
    let n = (wanted.ceil().max(1.0) as usize).next_power_of_two().clamp(2, 1024);
    let (span, pi, half) = (wanted.min((n - 1) as f64), std::f64::consts::PI, n / 2);
    let (count, b, inv_n) = (span.floor().max(0.0) as usize, 2.0 * cutoff / rate, 2.0 * pi / (n as f64));
    if count == 0 { return MotionKernel { radius: 0, weights: Arc::from([1.0_f32]) }; }
    let h: Vec<f64> = (0..count).map(|i| { let (x, t) = ((i as f64 + 1.0 - span * 0.5) * b * pi, 2.0 * pi * (i as f64) / span); b * (if x == 0.0 { 1.0 } else { x.sin() / x }) * (0.35875 - 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() - 0.01168 * (3.0 * t).cos()) }).collect();
    let mag: Vec<f64> = (0..=half).map(|k| { let (re, im) = h.iter().enumerate().fold((0.0_f64, 0.0_f64), |(re, im), (i, &hi)| { let (s, c) = (inv_n * k as f64 * (i % n) as f64).sin_cos(); (re + hi * c, im + hi * s) }); re.hypot(im) }).collect();
    let w: Vec<f64> = (0..=half).map(|j| mag.iter().enumerate().map(|(k, &mk)| (if k == 0 || k == half { 1.0 } else { 2.0 }) * mk * (inv_n * j as f64 * k as f64).cos()).sum()).collect();
    let radius = if w[0] != 0.0 { (0..=half).rev().find(|&j| w[j].abs() > 1e-5 * w[0].abs()).unwrap_or(0) } else { 0 };
    let full: Vec<f64> = (1..=radius).rev().chain(0..=radius).map(|j| w[j]).collect();
    let sum: f64 = full.iter().sum();
    if sum != 0.0 && sum.is_finite() { MotionKernel { radius, weights: full.into_iter().map(|v| (v / sum) as f32).collect() } } else { MotionKernel { radius: 0, weights: Arc::from([1.0_f32]) } }
}
#[derive(Clone, Debug, PartialEq)]
pub struct MotionKernels { params: [u32; 2], kernels: [MotionKernel; 2] }
impl MotionKernels {
    pub fn compile_reusing(previous: Option<&Arc<Self>>, amount: f32, expression: f32) -> Option<Arc<Self>> {
        let (a, e) = (amount.clamp(0.0, 1.0), expression.clamp(0.0, 1.0));
        if a <= 0.0 { return None; }
        if let Some(prev) = previous.filter(|p| p.matches(a, e)) { return Some(Arc::clone(prev)); }
        Some(Arc::new(Self { params: [a.to_bits(), e.to_bits()], kernels: [compile_motion_kernel(a, e, 120.0), compile_motion_kernel(a, e, 240.0)] }))
    }
    pub fn matches(&self, amount: f32, expression: f32) -> bool { self.params == [amount.clamp(0.0, 1.0).to_bits(), expression.clamp(0.0, 1.0).to_bits()] }
    pub fn for_pointer(&self, is_pen: bool) -> &MotionKernel { &self.kernels[usize::from(is_pen)] }
}
#[derive(Clone, Debug, Default)]
pub struct PreparedMotionKernels(pub Option<Arc<MotionKernels>>);
impl PartialEq for PreparedMotionKernels { fn eq(&self, _: &Self) -> bool { true } }
fn default_true() -> bool { true }
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct OrderedStrokeContext {
    pub is_pen: bool, #[serde(default = "default_true")] pub tilt_measured: bool,
    pub zoom: f32, pub display_scale: f32, pub pen_scale: f32, pub pressure_enabled: bool,
    pub finger_force: Option<f32>, #[serde(default)] pub view_rotation: f32,
    pub in_pad: bool, pub exact: bool, #[serde(default)] pub guided: bool,
    pub steady: bool, pub detached_motion: bool, pub destep_until: u32,
}
impl Default for OrderedStrokeContext {
    fn default() -> Self {
        Self { is_pen: true, tilt_measured: true, zoom: 1.0, display_scale: 1.0, pen_scale: 1.0,
            pressure_enabled: true, finger_force: None, view_rotation: 0.0,
            in_pad: false, exact: false, guided: false, steady: false, detached_motion: false, destep_until: 0 }
    }
}
impl OrderedStrokeContext {
    pub fn positive_or_one(v: f32) -> f32 { if v.is_finite() && v > 0.0 { v } else { 1.0 } }
    pub fn has_tilt(self) -> bool { self.is_pen && self.tilt_measured }
    pub fn has_pressure(self) -> bool { self.is_pen || self.finger_force.is_some() }
    pub fn pressure_active(self) -> bool { self.pressure_enabled && self.has_pressure() }
    pub fn plain_chords(self) -> bool { self.exact || self.guided }
    pub fn for_view(is_pen: bool, zoom: f32, display_scale: f32) -> Self {
        Self { is_pen, tilt_measured: is_pen, zoom: Self::positive_or_one(zoom),
            display_scale: Self::positive_or_one(display_scale), pressure_enabled: is_pen, ..Self::default() }
    }
    pub fn rate(self) -> f64 { if self.is_pen { 240.0 } else { 120.0 } }
    pub fn period_ms(self) -> f64 { 1000.0 / self.rate() }
    pub fn diameter_scale(self, brush: &BrushSnapshot) -> f32 {
        if self.in_pad || !brush.sizes_on_screen() { return 1.0; }
        let main = brush.resolved_diameter();
        let largest = brush.active_second_brush().map_or(main, |second| main.max(second.resolved_diameter(main)));
        (1.0 / Self::positive_or_one(self.zoom)).clamp(0.001, 1000.0)
            .min((MAX_CHOSEN_BRUSH_DIAMETER / largest).max(1.0))
    }
    pub fn sized(self, brush: &BrushSnapshot) -> Option<BrushSnapshot> {
        let scale = self.diameter_scale(brush);
        (scale != 1.0).then(|| brush.resized(scale))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_clamps_sorts_dedupes_and_checks_raw_diagonal() {
        assert_eq!(parse_curve_point("{0.25, 0.75}"), Some([0.25, 0.75]));
        assert_eq!(parse_curve_point("{{0.25, 0.75}}"), Some([0.25, 0.75]));
        assert_eq!(parse_curve_point(" { { -0.2 , 1.4 } } "), Some([-0.2, 1.4]));
        assert_eq!(parse_curve_point(" { -0.2 , 1.4 } "), Some([-0.2, 1.4]));
        assert_eq!(parse_curve_point("0.1, 0.9"), Some([0.1, 0.9]));
        assert_eq!(parse_curve_point("{0.1, {0.2}}"), None);
        assert_eq!(parse_curve_point("{0.1, 0.2, 0.3}"), None);
        assert_eq!(parse_curve_point("{NaN, 0.5}"), None);
        assert_eq!(parse_curve_point("{0.5, inf}"), None);

        assert!(is_diagonal_raw(&[[0.0, 0.0], [0.5, 0.5009], [1.0, 1.0]]));
        assert!(!is_diagonal_raw(&[[0.0, 0.0], [0.5, 0.5011], [1.0, 1.0]]));
        assert!(!is_diagonal_raw(&[[-0.2, 0.0], [1.0, 1.0]]));

        let normalized = normalize_natural_knots(&[
            [1.2, 1.5], [0.5, 0.8], [0.5 + 5e-7, 0.2], [f32::NAN, 0.5], [-0.1, -0.3],
        ]);
        assert_eq!(normalized, vec![[0.0, 0.0], [0.5, 0.8], [1.0, 1.0]]);
        assert_eq!(normalize_natural_knots(&[[0.4, 0.7], [0.4 + 2e-7, 0.1]]), vec![[0.0, 0.0], [1.0, 1.0]]);
        assert_eq!(normalize_natural_knots(&[[0.4, 0.7]]), vec![[0.0, 0.0], [1.0, 1.0]]);

        let dense: Vec<[f32; 2]> = (0..80).map(|i| [i as f32 / 79.0, (i as f32 / 79.0).sqrt()]).collect();
        assert_eq!(normalize_natural_knots(&dense).len(), 80);
    }

    #[test]
    fn natural_cubic_spline_matches_analytic_solutions_and_sampling() {
        let diag = compile_natural_curve(&[[0.0, 0.0], [1.0, 1.0]]);
        for &x in &[0.0_f32, 0.25, 0.5, 0.75, 1.0] {
            assert!((sample_natural_curve(&diag, x) - x).abs() < 1e-6, "x={x}");
        }

        let three = compile_natural_curve(&[[0.0, 0.0], [0.5, 0.8], [1.0, 1.0]]);
        assert!((three[0] - 0.0).abs() < 1e-6);
        assert!((three[256] - 467.2 / 1023.0).abs() < 1e-5);
        assert!((three[512] - 819.2 / 1023.0).abs() < 1e-5);
        assert!((three[768] - 979.2 / 1023.0).abs() < 1e-5);
        assert!((three[1023] - 1.0).abs() < 1e-3);

        let four = compile_natural_curve(&[[0.0, 0.0], [0.25, 0.5], [0.75, 0.25], [1.0, 1.0]]);
        assert!((four[128] - 322.0 / 1023.0).abs() < 1e-5);
        assert!((four[512] - 336.0 / 1023.0).abs() < 1e-5);
        assert!((four[896] - 562.0 / 1023.0).abs() < 1e-5);

        let held = compile_natural_curve(&[[0.25, 0.3], [0.75, 0.8]]);
        let low_hold = (0.3_f32 * 1024.0 / 1023.0).clamp(0.0, 1.0);
        let high_hold = (0.8_f32 * 1024.0 / 1023.0).clamp(0.0, 1.0);
        assert!((held[0] - low_hold).abs() < 1e-6);
        assert!((held[256] - low_hold).abs() < 1e-6);
        assert!((held[768] - high_hold).abs() < 1e-6);
        assert!((held[1023] - high_hold).abs() < 1e-6);

        assert_eq!(sample_natural_curve(&held, f32::NAN), held[0]);
        assert_eq!(sample_natural_curve(&held, f32::INFINITY), held[0]);
        assert_eq!(sample_natural_curve(&held, f32::NEG_INFINITY), held[0]);
        assert_eq!(sample_natural_curve(&held, -0.5), held[0]);
        assert_eq!(sample_natural_curve(&held, 1.5), held[1023]);
        assert!((sample_natural_curve(&four, 0.5) - 0.5 * (four[511] + four[512])).abs() < 1e-6);
    }

    #[test]
    fn a04b_compiled_curve_set_deduplicates_identical_bits_and_distinguishes_through_vs_multiplier() {
        let knots_a = vec![[0.0, 0.0], [0.5, 0.8], [1.0, 1.0]];
        let knots_b = vec![[0.0, 0.0], [0.5, f32::from_bits(0.8_f32.to_bits() + 1)], [1.0, 1.0]];
        let mut authored = BTreeMap::new();
        authored.insert(ResponseChannel::PressureOverall, knots_a.clone());
        authored.insert(ResponseChannel::PlotJitter, knots_a.clone());
        authored.insert(ResponseChannel::PlotJitterLongitudinal, knots_a);
        authored.insert(ResponseChannel::PressureSize, knots_b);
        authored.insert(ResponseChannel::StampCount, vec![[0.0, 0.0], [1.0, 1.0]]);

        let compiled = CompiledCurveSet::compile_updating(None, authored.iter().map(|(&ch, pts)| (ch, pts.as_slice())));
        let mut distinct: Vec<&NaturalCurveTable> = Vec::new();
        for ch in RESPONSE_CHANNEL_KEYS.iter().map(|&(ch, _)| ch) {
            if let Some(t) = compiled.table(ch) && !distinct.iter().any(|d| d.shares_storage_with(t)) {
                distinct.push(t);
            }
        }
        assert_eq!(distinct.len(), 3);
        assert!(compiled.table(ResponseChannel::PressureOverall).unwrap().shares_storage_with(compiled.table(ResponseChannel::PlotJitter).unwrap()));
        assert!(compiled.table(ResponseChannel::PlotJitter).unwrap().shares_storage_with(compiled.table(ResponseChannel::PlotJitterLongitudinal).unwrap()));
        assert!(!compiled.table(ResponseChannel::PressureOverall).unwrap().shares_storage_with(compiled.table(ResponseChannel::PressureSize).unwrap()));

        assert!(compiled.table(ResponseChannel::TransferModulation).is_none());
        assert_eq!(compiled.sample(ResponseChannel::TransferModulation, 0.37), 0.37);
        assert_eq!(compiled.sample(ResponseChannel::Bleed, 0.37), 0.37);
        assert_eq!(compiled.sample(ResponseChannel::ShapeRoundness, 0.37), 0.37);
        assert!(compiled.table(ResponseChannel::GrainDepth).is_none());
        assert_eq!(compiled.sample(ResponseChannel::GrainDepth, 0.37), 1.0);
        assert_eq!(compiled.sample(ResponseChannel::PlotSpacingJitter, 0.37), 1.0);
        assert!(compiled.table(ResponseChannel::StampCount).is_some());
        assert!((compiled.sample(ResponseChannel::StampCount, 0.37) - 0.37).abs() < 1e-5);

        let overall_at_half = compiled.sample(ResponseChannel::PressureOverall, 0.5);
        assert_eq!(compiled.sample_with_overall(ResponseChannel::PressureSize, 0.5), compiled.sample(ResponseChannel::PressureSize, overall_at_half));

        for (index, &(ch, key)) in RESPONSE_CHANNEL_KEYS.iter().enumerate() {
            assert_eq!(ch as usize, index);
            assert_eq!(ch.saved_key(), key);
            assert_eq!(ResponseChannel::from_saved_key(key), Some(ch));
        }

        let unchanged = CompiledCurveSet::compile_updating(
            Some(&compiled),
            authored.iter().map(|(&ch, pts)| (ch, pts.as_slice())),
        );
        assert!(Arc::ptr_eq(&compiled, &unchanged));
        assert!(compiled.matches_entries(authored.iter().map(|(&ch, pts)| (ch, pts.as_slice()))));

        let edited_size = vec![[0.0, 0.0], [0.25, 0.9], [1.0, 1.0]];
        let mut updated_map = authored.clone();
        updated_map.insert(ResponseChannel::PressureSize, edited_size.clone());
        let updated = CompiledCurveSet::compile_updating(
            Some(&compiled),
            updated_map.iter().map(|(&ch, pts)| (ch, pts.as_slice())),
        );
        assert!(!Arc::ptr_eq(&compiled, &updated));
        assert!(updated.table(ResponseChannel::PressureOverall).unwrap().shares_storage_with(compiled.table(ResponseChannel::PressureOverall).unwrap()));
        assert!(updated.table(ResponseChannel::StampCount).unwrap().shares_storage_with(compiled.table(ResponseChannel::StampCount).unwrap()));
        assert!(!updated.table(ResponseChannel::PressureSize).unwrap().shares_storage_with(compiled.table(ResponseChannel::PressureSize).unwrap()));

        let single = CompiledCurveSet::with_channel(Some(&compiled), ResponseChannel::PressureSize, Some(&edited_size));
        assert!(single.table(ResponseChannel::PressureOverall).unwrap().shares_storage_with(compiled.table(ResponseChannel::PressureOverall).unwrap()));
        assert_eq!(single.sample(ResponseChannel::PressureSize, 0.5), updated.sample(ResponseChannel::PressureSize, 0.5));
        let same_single = CompiledCurveSet::with_channel(Some(&single), ResponseChannel::PressureSize, Some(&edited_size));
        assert!(Arc::ptr_eq(&single, &same_single));
        let removed = CompiledCurveSet::with_channel(Some(&single), ResponseChannel::PressureSize, None);
        assert!(removed.table(ResponseChannel::PressureSize).is_none());
        assert!(removed.table(ResponseChannel::PressureOverall).unwrap().shares_storage_with(compiled.table(ResponseChannel::PressureOverall).unwrap()));
    }

    #[test]
    fn equations_match_closed_form() {
        let s0 = decode_spacing(0.0);
        assert_eq!(s0, SPACING_FLOOR);
        let s_tenth = decode_spacing(0.1);
        let c_tenth = ((0.1_f64 / 2.0).powf(1.0 / 2.2) as f32).clamp(0.0, 1.0);
        assert_eq!(s_tenth, SPACING_FLOOR + 2.0 * SQRT_2 * c_tenth.powf(2.2));
        assert!((recovered_raw_spacing(s_tenth) - 0.1).abs() < 1e-5);
        assert!((spacing_offset_px(s_tenth) - 0.6).abs() < 1e-5);

        let expected_step = (s_tenth * (100.0 / ANALYTIC_UNIT_SCALE) * (262.0 / 256.0) * 0.5 * FRAC_1_SQRT_2 + spacing_offset_px(s_tenth)).max(0.25);
        assert!((spacing_step_px(s_tenth, true, 100.0, true, 0.5, 1.0) - expected_step).abs() < 1e-4);
        let expected_tiny_step = SPACING_FLOOR * 0.5 * (262.0 / 256.0) * 0.05 + 0.5;
        assert!((spacing_step_px(SPACING_FLOOR, false, 0.5, false, 0.05, 1.0) - expected_tiny_step).abs() < 1e-6);

        assert!((spacing_ceiling_px(s0, false) - 256.0).abs() < 1e-4);
        let (low0, high0) = resolve_size_bounds_px(s0, false, true, 1.0, 4.0 * 256.0);
        assert_eq!(low0, 1.0);
        assert!((high0 - 256.0).abs() < 1e-4);
        let s_half_ceil = decode_spacing(0.01);
        assert!((spacing_ceiling_px(s_half_ceil, false) - 256.0 * 8.5).abs() < 0.05);
        let (low1, high1) = resolve_size_bounds_px(s_half_ceil, false, true, 1.0, 4.0 * 256.0);
        assert_eq!(low1, 1.0);
        assert!((high1 - 1024.0).abs() < 1e-3);

        let pair = ToolSliderPair::from_raw(0.25, 0.6);
        assert!((pair.size.powf(2.2) - 0.25).abs() < 1e-5);
        assert_eq!(pair.opacity, 0.6);
        assert!((slider_diameter_px(low1, high1, pair.size) - (1.0 + (1024.0 - 1.0) * 0.25)).abs() < 1e-3);

        let (tiny_low, tiny_high) = resolve_size_bounds_px(s0, false, true, 1.0, 0.0);
        assert_eq!((tiny_low, tiny_high, slider_diameter_px(tiny_low, tiny_high, 0.0)), (0.5, 0.5, 0.5));
        let (zero_low, zero_high) = resolve_size_bounds_px(s0, false, true, 0.0, 256.0);
        assert_eq!((zero_low, zero_high), (0.0, 256.0));

        assert_eq!(decode_scatter_diameters(0.0), 0.0);
        assert!((decode_scatter_diameters(3.0) - 3.0).abs() < 1e-5);
        assert!((decode_scatter_diameters(100.0) - 3.0 * 2.0_f32.powf(2.2)).abs() < 1e-4);
        assert!((decode_scatter_diameters(1.5) - 1.5).abs() < 1e-5);
    }

    #[test]
    fn brush_options_json_round_trips_compactly_and_skips_defaults() {
        let mut opts = BrushOptions {
            spacing_caps_size: true,
            tool_pairs: [None, Some(ToolSliderPair::from_raw(0.4, 0.7)), None],
            finger_pressure: [0.5, 0.8, 0.3],
            spacing_speed: 0.25,
            legacy_spacing_stride: true,
            recursive_mixing: true,
            classic_tip_lod: true,
            sharp_grain: true,
            preview: Some(StrokePreviewParams { stamp: true, size: -0.2, ..StrokePreviewParams::default() }),
            ..BrushOptions::default()
        };
        opts.tilt_gates.insert(TiltGateChannel::ScatterAcross, TiltGate { enabled: true, angle: Some(0.35) });
        opts.validate().unwrap();

        let json = serde_json::to_string(&opts).unwrap();
        assert!(!json.contains("compiled") && !json.contains("tables"));
        let restored: BrushOptions = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, opts);

        assert_eq!(serde_json::to_string(&BrushOptions::default()).unwrap(), "{}");
    }
}
