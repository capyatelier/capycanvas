//! Portable, renderer-agnostic artwork and editor state.
//!
//! This crate contains no window, graphics API, inference runtime, async
//! executor, or window types. Immutable raster revisions back committed edits,
//! undo/redo and project snapshots. Live contacts retain bounded shared samples.

#[cfg(not(target_arch = "wasm32"))]
pub mod atomic_file;
#[cfg(unix)]
pub use atomic_file::atomic_write_checked;
mod cancellable;
pub use cancellable::{Cancellable, cancel, unless_cancelled};
pub mod temp_files;
pub mod dates;
pub mod run_log;
pub mod memory_budget;
mod document_memory;
pub use document_memory::DocumentMemory;
pub use memory_budget::{CoverageFailure, MemoryBudget, MemoryFacts, DeviceMemoryFacts, MemoryDevice, MemoryLedger, MemoryOwner, MemoryRoom, MemoryReservation, MemoryWatch, MemoryOwnerKind, MemoryClass, MemoryReport, MemoryGrant, MemoryBudgetSnapshot, MemoryOwnerTotals, MemoryDeviceSnapshot};

use std::collections::BTreeSet;
pub mod color;
pub mod authored;
pub mod package;
pub mod binary_payload;
mod image_metadata;
pub use image_metadata::{ImageResolution, PhotoMetadata, ResolutionUnit};
mod brush_options;
pub use brush_options::*;
mod brush_rules;
pub use brush_rules::{BrushCondition, BrushRule, BrushRuleScale, BrushTipImage, RuleCurve, RuleSum, MAX_RULE_VALUE, combine};
mod contact;
pub use contact::{BrushContact, BrushDryMedia, BrushDryPose};
mod contact_presets;
pub use contact_presets::CONTACT_BRUSH_PRESETS;
mod stamp_presets;
mod effect_catalog;
mod effects;
pub mod paper;
pub mod brush_pictures;
pub mod tip_masks;
mod gradient;
pub mod lut3d;
pub use lut3d::Lut3d;
#[cfg(test)]
mod lut3d_tests;
pub mod raster;
pub mod liquify;
pub mod raster_storage;
pub mod tile_io;
pub use effect_catalog::*;
mod layers;
pub mod recipe;
mod retouch;
pub use retouch::{CloneSource, Retouch, RetouchSource};
mod selection;
pub mod tonal;
pub mod levels;
pub mod curves;
mod pressure;
pub use pressure::PressureResponse;
mod tilt;
pub use tilt::{TiltAxes, TiltCalibration, TiltResponse};
mod rotation_snap;
pub use rotation_snap::{Catch, RotationSnap};
#[cfg(test)]
mod curves_tests;
#[cfg(test)]
mod levels_tests;
#[cfg(test)]
mod color_adjustment_schema_tests;
pub use selection::*;
pub use effects::*;
pub use gradient::*;
mod presets;
pub use layers::*;
mod figures;
pub use figures::{Figure, FigurePaint, FigureShape, ellipse_outline};
mod rulers;
pub use rulers::{
    ActiveGuide, CURVE_FILL_TOLERANCE_PX, GuideCurve, MAX_PERSPECTIVE_LINES, MAX_PERSPECTIVE_SLOTS,
    PERSPECTIVE_CHOOSE_PX, PERSPECTIVE_LENS_MAX_MM, PERSPECTIVE_LENS_MIN_MM, Perspective,
    PerspectiveCamera, PerspectiveDirection, PerspectiveFace, PerspectiveFisheye, PerspectiveGrid, PerspectiveLine,
    PerspectiveOff, PerspectivePoints, PerspectivePreset, PerspectiveTarget, Ruler,
    RulerConstraint, RulerGeometry, RulerKind, RulerPath, choose_ruler, match_edges_coincide, match_pair,
};
mod symmetry;
pub use symmetry::{MAX_SYMMETRY_SECTIONS, Symmetry, SymmetryCopy, SymmetryMode};
mod affine;
pub mod offsets;
pub use affine::{Affine, ImageTransform, Interpolation, LayerPlacement, TRANSFORM_SOURCE_PAGES};
mod projective;
pub use projective::{Projective, clip_convex};
mod warp;
pub use warp::{MeshMap, Tessellation};
mod project;
mod transform_pixels;
pub use transform_pixels::{TransformPixelsPlan, TransformPixelsRefusal, TransformPixelsScope, TransformPixelsTarget};
mod canvas_geometry;
pub mod sample_remap;
pub use canvas_geometry::{CanvasGeometry, CanvasGeometryError, CanvasGeometryPlan, CanvasRect, ImageOrientation, BaseRemap, RemapPlan, RemapResult, RemapSpec};
mod content_bounds;
pub use content_bounds::{ContentBoundsCache, ContentBoundsRequest, ContentScope};
mod align;
pub use align::{AlignError, AlignOp, AlignRounding, align_boxes};
mod artwork_query;
pub use artwork_query::{ARTWORK_SAMPLE_WIDTHS, ArtworkSample, ArtworkSampleRequest, ArtworkQuery, ArtworkStatisticsRequest, ArtworkSource, SnapshotSource, EffectInputKey, white_balance_neutral};
#[cfg(test)]
mod operation_test_support;
#[cfg(test)]
mod artwork_query_tests;
#[cfg(test)]
mod second_tip_tests;
mod merge;
pub use merge::{MergeDown, MergeKind, MergePlan, MergeRefusal, Reach, SupportBounds, object_support, output_support};
mod conversions;
pub use conversions::{ConversionRefusal, ImageCapture, ObjectConversion};
mod retouch_layers;
pub use retouch_layers::{RetouchLayerPlan, RetouchLayerRefusal, SeparationFilters};
mod history_budget;
mod color_edit;
mod color_history;
pub use color_history::{ColorTransition, PreparedColorTransition};
pub use project::{ProjectAsset, ProjectAssetFormat, ProjectLimits};

pub use presets::{
    BRISTLE_LINES_TIP_ASSET, DefaultBrushPreset, LEAF_TIP_ASSET, NARROW_ELLIPSE_TIP_ASSET,
    ROUGH_BLOB_TIP_ASSET, SCATTERED_DOTS_TIP_ASSET, SPLATTER_TIP_ASSET,
    WATERCOLOR_FIBER_PER_CHARACTER, WATERCOLOR_TIP_TEXTURE_ASSET, default_brush, stamp_baseline,
    watercolor_paint_amount, watercolor_strength,
};

use std::{
    collections::BTreeMap,
    fmt,
    sync::Arc,
};

pub type Revision = u64;

/// Largest canvas or layer extent, in pixels per side.
pub const MAX_EXTENT: u32 = 131072;
pub const MEMORY_BUDGET_EXCEEDED: &str = "The drawing exceeds the memory limit";
pub const DRAWING_MEMORY_EXCEEDED: &str = "drawing_memory_exceeded";
pub const SAVE_CAPACITY_EXCEEDED: &str = "The drawing holds the most pixels a drawing file can save";

#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    Eq,
    Hash,
    Ord,
    PartialEq,
    PartialOrd,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct StrokeId(pub u64);

impl StrokeId {
    pub const TRANSIENT_BIT: u64 = 1 << 63;

    pub const fn transient(seq: u64) -> Self {
        Self(Self::TRANSIENT_BIT | seq)
    }

    pub const fn is_transient(self) -> bool {
        self.0 & Self::TRANSIENT_BIT != 0
    }
}

#[derive(
    Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, serde::Serialize, serde::Deserialize,
)]
pub struct AssetId(pub Arc<str>);

impl From<&str> for AssetId {
    fn from(value: &str) -> Self {
        Self(Arc::from(value))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[repr(C)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    #[inline]
    pub fn distance(self, other: Self) -> f32 {
        (self.x - other.x).hypot(self.y - other.y)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[repr(C)]
pub struct Rect {
    pub min: Point,
    pub max: Point,
}

impl Rect {
    #[inline]
    pub fn from_extent(extent: [u32; 2]) -> Self {
        Self { min: Point::default(), max: Point { x: extent[0] as f32, y: extent[1] as f32 } }
    }

    pub const EMPTY: Self = Self {
        min: Point {
            x: f32::INFINITY,
            y: f32::INFINITY,
        },
        max: Point {
            x: f32::NEG_INFINITY,
            y: f32::NEG_INFINITY,
        },
    };

    pub const UNBOUNDED: Self = Self {
        min: Point {
            x: f32::NEG_INFINITY,
            y: f32::NEG_INFINITY,
        },
        max: Point {
            x: f32::INFINITY,
            y: f32::INFINITY,
        },
    };

    pub fn is_empty(self) -> bool {
        self.min.x > self.max.x || self.min.y > self.max.y
    }

    pub fn include_circle(&mut self, center: Point, radius: f32) {
        self.min.x = self.min.x.min(center.x - radius);
        self.min.y = self.min.y.min(center.y - radius);
        self.max.x = self.max.x.max(center.x + radius);
        self.max.y = self.max.y.max(center.y + radius);
    }

    pub fn around(points: impl IntoIterator<Item = Point>) -> Self {
        let mut bounds = Self::EMPTY;
        for p in points {
            bounds.include_circle(p, 0.);
        }
        bounds
    }

    pub fn translated(self, by: Point) -> Self {
        if self.is_empty() { return self; }
        Self { min: Point { x: self.min.x + by.x, y: self.min.y + by.y }, max: Point { x: self.max.x + by.x, y: self.max.y + by.y } }
    }
    pub fn outset(self, amount: f32) -> Self {
        Self {
            min: Point {
                x: self.min.x - amount,
                y: self.min.y - amount,
            },
            max: Point {
                x: self.max.x + amount,
                y: self.max.y + amount,
            },
        }
    }

    /// Top-left, top-right, bottom-right, then bottom-left.
    pub fn corners(self) -> [Point; 4] {
        [
            self.min,
            Point {
                x: self.max.x,
                y: self.min.y,
            },
            self.max,
            Point {
                x: self.min.x,
                y: self.max.y,
            },
        ]
    }

    /// The overlap of both, or empty when they don't overlap.
    pub fn intersect(self, other: Self) -> Self {
        let overlap = Self {
            min: Point { x: self.min.x.max(other.min.x), y: self.min.y.max(other.min.y) },
            max: Point { x: self.max.x.min(other.max.x), y: self.max.y.min(other.max.y) },
        };
        if overlap.is_empty() { Self::EMPTY } else { overlap }
    }

    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        Self {
            min: Point {
                x: self.min.x.min(other.min.x),
                y: self.min.y.min(other.min.y),
            },
            max: Point {
                x: self.max.x.max(other.max.x),
                y: self.max.y.max(other.max.y),
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum LayerKind {
    Paint,
    Object,
    Group,
    Effect,
    /// Named reusable coverage; never participates in artwork composition.
    Selection,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[repr(C)]
pub struct StrokePoint {
    pub position: Point,
    /// Normalized device pressure in the inclusive range `0..=1`.
    pub pressure: f32,
    /// Barrel direction in document axes, with length equal to inclination in radians.
    pub tilt: [f32; 2],
    /// Barrel rotation in radians. Zero when unavailable.
    pub twist: f32,
    /// Time since stroke start. Platform timestamps are normalized at input.
    pub elapsed_micros: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum StrokeTool {
    Brush,
    Eraser,
}

pub const BRUSH_CURVE_SAMPLES: usize = 16;
pub const MAX_BRUSH_DIAMETER: f32 = 32_768.0;
pub const MAX_BRUSH_MAPPINGS: usize = 88;
pub const MAX_BRUSH_SPACING: f32 = 10.0;
pub const MAX_BRUSH_SCATTER_DIAMETERS: f32 = 16.0;
pub const MAX_BRUSH_SHIFT_DIAMETERS: f32 = 16.0;
pub const SCATTER_DYNAMIC_DIAMETERS: f32 = 2.0;
pub const MAX_BRUSH_STAMP_COUNT: u8 = 100;
pub const MAX_BRUSH_TIP_IMAGES: usize = 16;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum BrushSensor {
    Pressure,
    Speed,
    Direction,
    TiltMagnitude,
    TiltDirection,
    Twist,
    StrokeDistance,
    StrokeTime,
    Random,
    FadeSteps,
    StrokeRandom,
    StrokeDiameters,
}

impl BrushSensor {
    pub const fn turns(self) -> bool { matches!(self, Self::Direction | Self::TiltDirection | Self::Twist) }

    pub const fn natural_range(self) -> (f32, f32) {
        match self {
            Self::Speed => (0.0, 2000.0),
            Self::StrokeDiameters => (0.0, 15.0),
            _ => (0.0, 1.0),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum BrushTarget {
    Diameter,
    Opacity,
    Flow,
    Hardness,
    Spacing,
    Aspect,
    Rotation,
    ScatterAlong,
    ScatterAcross,
    Hue,
    Saturation,
    Lightness,
    SecondaryColor,
    GrainDepth,
    Pull,
    Deposit,
    DeformStrength,
    Count,
    GrainFillGaps,
    GrainInteriorStreaks,
    GrainEdgeSoftness,
    GrainTextureWidth,
    Dilution,
    ShiftAlong,
    ShiftAcross,
}

impl BrushTarget {
    pub const fn starts_in_a_rule(self) -> bool {
        matches!(self, Self::ScatterAlong | Self::ScatterAcross | Self::Hue | Self::Saturation | Self::Lightness | Self::SecondaryColor)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum BrushCombine {
    Replace,
    Add,
    Multiply,
}

/// A compact response curve sampled uniformly over `0..=1`.
///
/// Preset editors may expose arbitrary control points, but compile them to this
/// bounded representation before a stroke begins. It is cheap to evaluate on
/// the CPU before resolved dabs are submitted to the renderer.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[repr(C)]
pub struct BrushCurve {
    pub samples: [f32; BRUSH_CURVE_SAMPLES],
}

impl BrushCurve {
    pub const LINEAR: Self = Self {
        samples: [
            0.0,
            1.0 / 15.0,
            2.0 / 15.0,
            3.0 / 15.0,
            4.0 / 15.0,
            5.0 / 15.0,
            6.0 / 15.0,
            7.0 / 15.0,
            8.0 / 15.0,
            9.0 / 15.0,
            10.0 / 15.0,
            11.0 / 15.0,
            12.0 / 15.0,
            13.0 / 15.0,
            14.0 / 15.0,
            1.0,
        ],
    };

    #[inline]
    pub fn sample(&self, input: f32) -> f32 {
        sample_uniform_table(&self.samples, input)
    }
}

/// One bounded instruction in the brush dynamics program.
///
/// Sensor values are normalized from `input_min..input_max`; the curve is then
/// sampled and transformed by `output = curve * scale + bias` before combining
/// it with the selected target register. Mappings are evaluated in order.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BrushMapping {
    pub sensor: BrushSensor,
    pub target: BrushTarget,
    pub combine: BrushCombine,
    pub input_min: f32,
    pub input_max: f32,
    pub output_scale: f32,
    pub output_bias: f32,
    pub curve: BrushCurve,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<Arc<BrushRule>>,
}

impl BrushMapping {
    pub const fn pressure_size() -> Self {
        Self {
            sensor: BrushSensor::Pressure,
            target: BrushTarget::Diameter,
            combine: BrushCombine::Multiply,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: 0.85,
            output_bias: 0.15,
            curve: BrushCurve::LINEAR,
            rule: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum BrushTipOrder {
    #[default]
    Repeat = 0,
    Reverse = 1,
    Random = 2,
    Once = 3,
}

impl BrushTipOrder {
    pub const ALL: [Self; 4] = [Self::Repeat, Self::Reverse, Self::Random, Self::Once];
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum PictureColor {
    SecondColor = 1,
    Picture = 2,
    Main = 3,
}

impl PictureColor {
    pub const ALL: [Self; 3] = [Self::SecondColor, Self::Picture, Self::Main];

    pub const fn id(self) -> &'static str {
        match self {
            Self::SecondColor => "second_color",
            Self::Picture => "picture",
            Self::Main => "main",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|word| word.id() == id)
    }

    pub const fn is_active(self) -> bool {
        !matches!(self, Self::Main)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum BrushTip {
    AnalyticEllipse,
    /// Content-addressed single-channel mask. The render backend prepares it
    /// as an R8 texture before a frame references the brush.
    Mask(AssetId),
    Masks {
        assets: Arc<[AssetId]>,
        #[serde(default)]
        order: BrushTipOrder,
    },
}

impl BrushTip {
    pub fn is_mask(&self) -> bool {
        !matches!(self, Self::AnalyticEllipse)
    }

    pub fn assets(&self) -> &[AssetId] {
        match self {
            Self::AnalyticEllipse => &[],
            Self::Mask(id) => std::slice::from_ref(id),
            Self::Masks { assets, .. } => assets,
        }
    }

    pub fn primary_asset(&self) -> Option<&AssetId> {
        self.assets().first()
    }

    pub fn order(&self) -> BrushTipOrder {
        match self {
            Self::Masks { order, .. } => *order,
            Self::AnalyticEllipse | Self::Mask(_) => BrushTipOrder::Repeat,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum SecondBrushJoin {
    #[default]
    Off = 0,
    Multiply = 1,
    #[serde(alias = "LinearHeight")]
    Wash = 2,
    Normal = 7,
    Darken = 8,
    Lighten = 9,
    LinearBurn = 10,
    ColorBurn = 11,
    ColorDodge = 12,
    Overlay = 13,
    HardMix = 14,
    Difference = 15,
    Divide = 16,
    #[serde(rename = "linear_height")]
    LinearHeight = 17,
    #[serde(rename = "linear_light")]
    LinearLight = 18,
}

impl SecondBrushJoin {
    pub fn combine(self, m: f32, s: f32, k: f32) -> f32 {
        if k <= 0.0 {
            return m;
        }
        if self == Self::Normal {
            return (m + k * s * (1.0 - m)).clamp(0.0, 1.0);
        }
        if m <= 0.0 {
            return 0.0;
        }
        let damp = |j: f32| m.min(j) + (m / (4.0 / 255.0)).clamp(0.0, 1.0) * (j - m).max(0.0);
        let raw = match self {
            Self::Multiply => m * s,
            Self::Wash => m.min(s).min((3.0 * m + s - 1.0).clamp(0.0, 1.0)),
            Self::Darken => m.min(s),
            Self::Lighten => damp(m.max(s)),
            Self::LinearBurn => (m + s - 1.0).max(0.0),
            Self::ColorBurn => {
                if m >= 1.0 {
                    1.0
                } else if s <= 0.0 {
                    0.0
                } else {
                    (1.0 - (1.0 - m) / s).max(0.0)
                }
            }
            Self::ColorDodge => {
                let j = if s >= 1.0 { 1.0 } else { (m / (1.0 - s)).min(1.0) };
                damp(j)
            }
            Self::Overlay => {
                if m < 0.5 { 2.0 * m * s } else { 1.0 - 2.0 * (1.0 - m) * (1.0 - s) }
            }
            Self::HardMix => damp(if m + s >= 1.0 { 1.0 } else { 0.0 }),
            Self::Difference => damp((m - s).abs()),
            Self::Divide => damp((m / s.max(1.0 / 16384.0)).min(1.0)),
            Self::LinearHeight => (m * (2.0 - s)).min(1.0),
            Self::LinearLight => damp((m + 2.0 * s - 1.0).clamp(0.0, 1.0)),
            Self::Off | Self::Normal => m,
        };
        m + (raw - m) * k
    }

    pub const ALL: [Self; 15] = [
        Self::Off,
        Self::Multiply,
        Self::Wash,
        Self::Normal,
        Self::Darken,
        Self::Lighten,
        Self::LinearBurn,
        Self::ColorBurn,
        Self::ColorDodge,
        Self::Overlay,
        Self::HardMix,
        Self::Difference,
        Self::Divide,
        Self::LinearHeight,
        Self::LinearLight,
    ];

    pub const ACTIVE: [Self; 14] = [
        Self::Multiply,
        Self::Wash,
        Self::Normal,
        Self::Darken,
        Self::Lighten,
        Self::LinearBurn,
        Self::ColorBurn,
        Self::ColorDodge,
        Self::Overlay,
        Self::HardMix,
        Self::Difference,
        Self::Divide,
        Self::LinearHeight,
        Self::LinearLight,
    ];

    pub fn is_active(self) -> bool {
        self != Self::Off
    }

    pub fn paints_outside_main(self) -> bool {
        self == Self::Normal
    }

    pub const fn version(self) -> u8 {
        match self {
            Self::LinearHeight | Self::LinearLight => 2,
            _ => 1,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Off),
            1 => Some(Self::Multiply),
            2 => Some(Self::Wash),
            7 => Some(Self::Normal),
            8 => Some(Self::Darken),
            9 => Some(Self::Lighten),
            10 => Some(Self::LinearBurn),
            11 => Some(Self::ColorBurn),
            12 => Some(Self::ColorDodge),
            13 => Some(Self::Overlay),
            14 => Some(Self::HardMix),
            15 => Some(Self::Difference),
            16 => Some(Self::Divide),
            17 => Some(Self::LinearHeight),
            18 => Some(Self::LinearLight),
            _ => None,
        }
    }
}

pub const MAX_SECOND_SIZE_RATIO: f64 = 100.0;
pub const MAX_SECOND_SIZE_OFFSET: f64 = 32_768.0;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TipSecondColor {
    pub tip: BrushTip,
    pub strength: f32,
}

impl Default for TipSecondColor {
    fn default() -> Self {
        Self {
            tip: BrushTip::AnalyticEllipse,
            strength: 1.0,
        }
    }
}

impl TipSecondColor {
    pub fn validate(&self) -> Result<(), BrushError> {
        let images = self.tip.assets().len();
        if !(0.0..=1.0).contains(&self.strength)
            || images == 0
            || images > MAX_BRUSH_TIP_IMAGES
        {
            return Err(BrushError::InvalidAdvanced);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BrushSecond {
    pub brush: Box<BrushSnapshot>,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub join: SecondBrushJoin,
    pub strength: f32,
    pub size_offset: f64,
    pub size_ratio: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_size: Option<f64>,
    #[serde(skip)]
    pub main_flow: Option<f32>,
}

impl Default for BrushSecond {
    fn default() -> Self {
        Self {
            brush: Box::new(BrushSnapshot {
                spacing: 0.25,
                flow: 1.0,
                hardness: 1.0,
                mappings: Arc::from([]),
                rendering: BrushRendering {
                    accumulation: BrushAccumulation::Max,
                    ..Default::default()
                },
                ..Default::default()
            }),
            join: SecondBrushJoin::Off,
            strength: 1.0,
            size_offset: 0.0,
            size_ratio: 1.0,
            main_size: None,
            main_flow: None,
        }
    }
}

impl BrushSecond {
    pub fn validate(&self, ordered: bool) -> Result<(), BrushError> {
        if !(0.0..=1.0).contains(&self.strength)
            || !self.size_ratio.is_finite()
            || !(0.0..=MAX_SECOND_SIZE_RATIO).contains(&self.size_ratio)
            || !self.size_offset.is_finite()
            || !(-MAX_SECOND_SIZE_OFFSET..=MAX_SECOND_SIZE_OFFSET).contains(&self.size_offset)
            || self.main_size.is_some_and(|s| !s.is_finite() || !(0.01..=f64::from(MAX_BRUSH_DIAMETER)).contains(&s))
            || self.main_flow.is_some_and(|f| !f.is_finite() || !(0.0..=1.0).contains(&f))
            || self.brush.second_brush.is_some()
            || self.brush.second_color.is_some()
            || self.brush.has_colored_tip()
            || self.brush.grain.as_ref().is_some_and(|g| g.color.is_some())
            || (self.join.is_active() && !ordered && self.brush.rendering.wet_edge > 0.0)
        {
            return Err(BrushError::InvalidAdvanced);
        }
        self.brush.validate()
    }

    pub fn diameter_for(main_size: f64, ratio: f64, offset: f64) -> f32 {
        (offset + ratio * main_size).clamp(0.01, f64::from(MAX_BRUSH_DIAMETER)) as f32
    }

    pub fn resolved_diameter(&self, main_diameter: f32) -> f32 {
        let main = self.main_size.filter(|&saved| saved as f32 == main_diameter).unwrap_or(f64::from(main_diameter));
        Self::diameter_for(main, self.size_ratio, self.size_offset)
    }

    pub fn follows_main_flow(join: SecondBrushJoin, main_flow: Option<f32>) -> bool {
        join.paints_outside_main() && main_flow.is_some_and(|b| b.is_finite() && b > 0.0)
    }

    pub fn flow_for(join: SecondBrushJoin, own: f32, main_flow: Option<f32>, current_main: f32) -> f32 {
        if !Self::follows_main_flow(join, main_flow) { return own; }
        let base = main_flow.unwrap();
        if current_main == base { own } else { (own * (current_main / base)).clamp(0.0, 1.0) }
    }

    pub fn resolved_flow(&self, main_flow: f32) -> f32 {
        Self::flow_for(self.join, self.brush.flow, self.main_flow, main_flow)
    }

    pub fn resolved_brush(&self, main: &BrushSnapshot) -> BrushSnapshot {
        let mut second = (*self.brush).clone();
        let diameter = self.resolved_diameter(main.resolved_diameter());
        second.diameter = diameter;
        second.flow = self.resolved_flow(main.flow);
        if second.options.as_deref().is_none_or(|o| !o.spacing_caps_size) {
            second.bounds.minimum_size = second.bounds.minimum_size.min(diameter);
            second.bounds.maximum_size = second.bounds.maximum_size.max(diameter);
        }
        second.execution = BrushExecution::Dry;
        second.contact = None;
        second.transport = None;
        second.deform = BrushDeform::default();
        second.wet_mix = BrushWetMix::default();
        second.second_brush = None;
        second.second_color = None;
        second.stabilization = main.stabilization;
        if let Some(main_opt) = main.options.as_deref() {
            let opt = Arc::make_mut(second.options.get_or_insert_with(Default::default));
            opt.motion = main_opt.motion;
            opt.finger_pressure = main_opt.finger_pressure;
        }
        second.motion_kernels = main.motion_kernels.clone();
        second.color_rgba_linear = [0.0, 0.0, 0.0, 1.0];
        second.color_dynamics = BrushColorDynamics::default();
        second.rendering.blend_mode = BrushBlendMode::Normal;
        second.rendering.burnt_edge = 0.0;
        if main.stabilization.filter != InputFilter::Ordered {
            second.rendering.wet_edge = 0.0;
        }
        second
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum BrushExecution {
    #[default]
    #[serde(alias = "Wet")]
    Dry,
    Smudge,
    Watercolor,
    Liquify,
    /// Copies the stroke's retouching source through its offset instead of
    /// laying down a color.
    Clone,
    /// Clones while the pen is down; at pen-up the copy takes on the tone and
    /// color around the stroke.
    Heal,
    /// Tints while the pen is down; at pen-up the stroke is replaced with
    /// nearby pixels healed into the stroke's surroundings.
    SpotHeal,
}

impl BrushExecution {
    /// Retouching executions paint from the stroke's source, not a color.
    pub fn retouches(self) -> bool {
        matches!(self, Self::Clone | Self::Heal | Self::SpotHeal)
    }

    pub fn mirrors(self) -> bool {
        !self.retouches()
    }

    /// Retouching executions that copy through an offset from a source point.
    pub fn copies_from_source(self) -> bool {
        matches!(self, Self::Clone | Self::Heal)
    }

    /// Executions blended into the stroke's surroundings at pen-up.
    pub fn heals(self) -> bool {
        matches!(self, Self::Heal | Self::SpotHeal)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum BrushBlendMode {
    #[default]
    Normal = 0,
    Multiply = 1,
    Screen = 2,
    Add = 3,
    Subtract = 4,
    Darken = 5,
    Lighten = 6,
    Overlay = 7,
    Behind = 8,
    SoftLight = 9,
    Color = 10,
    ColorBurn = 11,
    LinearBurn = 12,
    ColorDodge = 13,
    HardLight = 14,
    VividLight = 15,
    LinearLight = 16,
    PinLight = 17,
    HardMix = 18,
    Difference = 19,
    Exclusion = 20,
    Divide = 21,
    Hue = 22,
    Saturation = 23,
    Luminosity = 24,
    Shade = 25,
    DarkerColor = 26,
    LighterColor = 27,
}
impl BrushBlendMode {
    pub fn from_u8(v: u8) -> Option<Self> {
        [
            Self::Normal, Self::Multiply, Self::Screen, Self::Add, Self::Subtract, Self::Darken, Self::Lighten,
            Self::Overlay, Self::Behind, Self::SoftLight, Self::Color, Self::ColorBurn, Self::LinearBurn,
            Self::ColorDodge, Self::HardLight, Self::VividLight, Self::LinearLight, Self::PinLight, Self::HardMix,
            Self::Difference, Self::Exclusion, Self::Divide, Self::Hue, Self::Saturation, Self::Luminosity,
            Self::Shade, Self::DarkerColor, Self::LighterColor,
        ].get(usize::from(v)).copied()
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum BrushAccumulation {
    #[default]
    Flow = 0,
    Uniform = 1,
    Max = 2,
    Gradual = 3,
    Capped = 4,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum GrainPlacement {
    #[default]
    CanvasFixed = 0,
    PerStroke = 1,
    Moving = 2,
    FollowsStroke = 3,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum GrainBlendMode {
    #[default]
    Multiply = 0,
    Subtract = 1,
    Height = 2,
    LinearHeight = 3,
    Outline = 4,
    Burn = 5,
    Dodge = 6,
    Overlay = 7,
    Darken = 8,
    HardMix = 9,
    Compare = 10,
    Normal = 11, LinearBurn = 12, Lighten = 13, Difference = 14, Divide = 15,
    Screen = 16, LinearDodge = 17, Exclusion = 18, HardLight = 19, SoftLight = 20,
    VividLight = 21, LinearLight = 22, PinLight = 23, PassThrough = 24,
    Contact = 25,
}
impl GrainBlendMode {
    pub fn apply(self, tip: f64, g: f64, depth: f64) -> f64 {
        if tip <= 0.0 {
            return 0.0;
        }
        let d = depth.clamp(0.0, 1.0);
        if d <= 0.0 {
            return tip;
        }
        let mix = |a: f64, b: f64, t: f64| a + (b - a) * t;
        match self {
            Self::Multiply => tip * mix(1.0, g, d),
            Self::Subtract => (tip - (1.0 - g) * d).clamp(0.0, 1.0),
            Self::Height => (tip * (1.0 + 4.0 * d) - (1.0 - g) * (4.0 * d)).clamp(0.0, 1.0),
            Self::LinearHeight => (tip * (1.0 + 2.0 * d) - (1.0 - g) * d).clamp(0.0, 1.0),
            Self::Outline => {
                let edge = (1.0 - (2.0 * tip - 1.0).abs()).clamp(0.0, 1.0);
                mix(tip, tip * g, d * edge).clamp(0.0, 1.0)
            }
            Self::Burn => {
                let inv = 1.0 - tip;
                let burned = if tip >= 1.0 {
                    1.0
                } else if g > inv {
                    1.0 - inv / g
                } else {
                    0.0
                };
                mix(tip, burned, d).clamp(0.0, 1.0)
            }
            Self::Dodge => {
                let inv_g = 1.0 - g;
                let dodged = if inv_g > tip { tip / inv_g } else { 1.0 };
                mix(tip, dodged, d).clamp(0.0, 1.0)
            }
            Self::Overlay => {
                let ov = if tip < 0.5 {
                    2.0 * tip * g
                } else {
                    1.0 - 2.0 * (1.0 - tip) * (1.0 - g)
                };
                mix(tip, ov, d).clamp(0.0, 1.0)
            }
            Self::Darken => mix(tip, tip.min(g), d).clamp(0.0, 1.0),
            Self::HardMix => {
                let hm = if tip + g >= 1.0 { 1.0 } else { 0.0 };
                mix(tip, hm, d).clamp(0.0, 1.0)
            }
            Self::Compare => {
                let th = (1.0 - g) * d;
                if tip >= th { tip } else { tip * (1.0 - d) }
            }
            Self::LinearBurn => mix(tip, (tip + g - 1.0).max(0.0), d),
            Self::Divide => mix(tip, (tip / g.max(1.0 / 16384.0)).min(1.0), d),
            _ => tip * mix(1.0, g, d),
        }
    }

    pub fn from_u8(v: u8) -> Option<Self> {
        [
            Self::Multiply, Self::Subtract, Self::Height, Self::LinearHeight, Self::Outline, Self::Burn, Self::Dodge,
            Self::Overlay, Self::Darken, Self::HardMix, Self::Compare, Self::Normal, Self::LinearBurn, Self::Lighten,
            Self::Difference, Self::Divide, Self::Screen, Self::LinearDodge, Self::Exclusion, Self::HardLight,
            Self::SoftLight, Self::VividLight, Self::LinearLight, Self::PinLight, Self::PassThrough, Self::Contact,
        ].get(usize::from(v)).copied()
    }

    pub const fn is_ordered_only(self) -> bool {
        let code = self as u8;
        code >= 11 && code <= 24
    }
}

pub const DEFAULT_EDGE_SOFTNESS: f32 = 0.08;
pub const DEFAULT_REPEAT_LENGTH: f32 = 8.0;
pub const DEFAULT_CONTACT_RIM_RELIEF: f32 = 0.25;
pub const DEFAULT_CONTACT_RIM_FADE: f32 = 0.15;
pub const STROKE_REVERSAL_TURN_RADIANS: f32 = 0.35 * std::f32::consts::TAU;

pub fn wrapped_angle_delta(from_radians: f32, to_radians: f32) -> f32 {
    (to_radians - from_radians + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

pub fn is_stroke_reversal(from_radians: f32, to_radians: f32) -> bool {
    wrapped_angle_delta(from_radians, to_radians).abs() >= STROKE_REVERSAL_TURN_RADIANS
}

pub(crate) fn default_one() -> f32 { 1.0 }
pub(crate) fn is_zero_f32(v: &f32) -> bool { *v == 0.0 }
pub(crate) fn is_one_f32(v: &f32) -> bool { *v == 1.0 }

pub(crate) fn deserialize_or_default<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned + Default>(
    deserializer: D,
) -> Result<T, D::Error> {
    Ok(serde_json::from_value(<serde_json::Value as serde::Deserialize>::deserialize(deserializer)?).unwrap_or_default())
}

fn is_empty_slice<T>(slice: &[T]) -> bool { slice.is_empty() }

fn deserialize_tip_colors<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Arc<[Option<PictureColor>]>, D::Error> {
    let Ok(serde_json::Value::Array(items)) = <serde_json::Value as serde::Deserialize>::deserialize(deserializer) else {
        return Ok(Default::default());
    };
    let colors: Vec<_> = items.into_iter().map(|v| v.as_str().and_then(PictureColor::from_id)).collect();
    Ok(if colors.iter().any(Option::is_some) { colors.into() } else { Default::default() })
}

fn deserialize_or_f32<'de, D: serde::Deserializer<'de>>(deserializer: D, fallback: f32) -> Result<f32, D::Error> {
    Ok(serde_json::from_value(<serde_json::Value as serde::Deserialize>::deserialize(deserializer)?).unwrap_or(fallback))
}

pub(crate) fn deserialize_or_one<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<f32, D::Error> {
    deserialize_or_f32(deserializer, 1.0)
}

fn deserialize_or_zero_unit<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<f32, D::Error> {
    let value = deserialize_or_f32(deserializer, 0.0)?;
    Ok(if value.is_finite() && (0.0..=1.0).contains(&value) { value } else { 0.0 })
}

macro_rules! f32_default_serde {
    ($(($def:ident, $is:ident, $de:ident, $val:expr)),+ $(,)?) => {
        $(
            fn $def() -> f32 { $val }
            fn $is(v: &f32) -> bool { *v == $val }
            fn $de<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f32, D::Error> { deserialize_or_f32(d, $val) }
        )+
    };
}

f32_default_serde!(
    (default_edge_softness, is_default_edge_softness, deserialize_or_edge_softness, DEFAULT_EDGE_SOFTNESS),
    (default_repeat_length, is_default_repeat_length, deserialize_or_repeat_length, DEFAULT_REPEAT_LENGTH),
    (default_contact_rim_relief, is_default_contact_rim_relief, deserialize_or_contact_rim_relief, DEFAULT_CONTACT_RIM_RELIEF),
    (default_contact_rim_fade, is_default_contact_rim_fade, deserialize_or_contact_rim_fade, DEFAULT_CONTACT_RIM_FADE),
);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum WatercolorTip {
    #[default]
    Round = 0,
    Flat = 1,
    Mop = 2,
    Rigger = 3,
    Filbert = 4,
}

impl WatercolorTip {
    pub const ALL: [Self; 5] = [Self::Round, Self::Flat, Self::Mop, Self::Rigger, Self::Filbert];

    pub fn half_width(self, pressure: f32) -> f32 {
        match self {
            Self::Round => (0.25 + 0.75 * pressure) * (0.85 + 0.25 * pressure),
            Self::Flat => 0.28 * (0.6 + 0.6 * pressure),
            Self::Mop => 1.35 * (0.7 + 0.3 * pressure),
            Self::Rigger => 0.35 * (0.5 + 0.5 * pressure),
            Self::Filbert => 0.45 * (0.6 + 0.6 * pressure),
        }
    }

    pub fn light_touch_share(self) -> f32 { self.half_width(0.0) / self.half_width(1.0) }

    pub fn is_chisel(self) -> bool { matches!(self, Self::Flat | Self::Filbert) }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum WatercolorDrying {
    Timed { seconds: f32 },
}

impl WatercolorDrying {
    pub const MIN_SECONDS: f32 = 3.0;
    pub const DEFAULT_SECONDS: f32 = 20.0;
    pub const MAX_SECONDS: f32 = 300.0;

    pub fn timed(seconds: f32) -> Self {
        Self::Timed { seconds }
    }

    pub fn is_default(&self) -> bool {
        matches!(*self, Self::Timed { seconds } if seconds == Self::DEFAULT_SECONDS)
    }

    pub fn seconds(self) -> f32 {
        match self {
            Self::Timed { seconds } => seconds,
        }
    }

    pub fn evaporation(self) -> f32 {
        match self {
            Self::Timed { seconds } => {
                if !seconds.is_finite() || seconds == Self::DEFAULT_SECONDS {
                    1.0
                } else {
                    Self::DEFAULT_SECONDS / seconds.clamp(Self::MIN_SECONDS, Self::MAX_SECONDS)
                }
            }
        }
    }
}

impl Default for WatercolorDrying {
    fn default() -> Self {
        Self::Timed { seconds: Self::DEFAULT_SECONDS }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum ColorMixSpace {
    #[default]
    #[serde(rename = "LinearRgb")]
    LinearRgb = 0,
    #[serde(rename = "Oklab")]
    Oklab = 1,
    /// Encoded values under the document's transfer curve, as Clip Studio Paint mixes.
    #[serde(rename = "Classic")]
    Classic = 2,
    #[serde(rename = "Paint")]
    Paint = 3,
}

impl ColorMixSpace {
    pub const ALL: [Self; 4] = [Self::LinearRgb, Self::Oklab, Self::Classic, Self::Paint];
    pub const GRADIENT_ALL: [Self; 3] = [Self::LinearRgb, Self::Oklab, Self::Classic];
}

fn deserialize_mix_space_lenient<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<ColorMixSpace, D::Error> {
    let value = <serde_json::Value as serde::Deserialize>::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// How a wet stamp moves see-through paint.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum WetTransparency {
    /// Paint fills clear areas; nothing becomes more see-through.
    #[default]
    #[serde(rename = "Fill")]
    Fill = 0,
    /// Every pixel keeps its opacity while colours mix.
    #[serde(rename = "Keep")]
    Keep = 1,
    /// Clear areas smear like paint and thin the paint they reach.
    #[serde(rename = "Smear")]
    Smear = 2,
}

impl WetTransparency {
    pub const ALL: [Self; 3] = [Self::Fill, Self::Keep, Self::Smear];
}

fn deserialize_transparency_lenient<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<WetTransparency, D::Error> {
    let value = <serde_json::Value as serde::Deserialize>::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum LiquifyMode {
    #[default]
    Push,
    #[serde(rename = "TwirlClockwise")]
    TwirlCounterclockwise,
    #[serde(rename = "TwirlCounterClockwise")]
    TwirlClockwise,
    /// Shrinks content toward the dab centre.
    Pinch,
    /// Bulges content away from the dab centre.
    Expand,
    /// Scatters content in 4 px cells by up to `12 * distortion` pixels.
    Crystals,
    Edge,
    Reconstruct,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BrushPath {
    pub spacing_jitter: f32,
    pub jitter_along: f32,
    pub jitter_across: f32,
    pub falloff_distance: f32,
    pub continuous_rate_hz: f32,
    #[serde(default)]
    pub scatter_radial: bool,
    #[serde(default)]
    pub particle_bias: f32,
    #[serde(default)]
    pub fade_steps: u32,
    #[serde(default)]
    pub spacing_offset_px: f32,
    #[serde(default)]
    pub shift: [f32; 2],
}

impl Default for BrushPath {
    fn default() -> Self {
        Self {
            spacing_jitter: 0.0,
            jitter_along: 0.0,
            jitter_across: 0.0,
            falloff_distance: 0.0,
            continuous_rate_hz: 0.0,
            scatter_radial: false,
            particle_bias: 0.0,
            fade_steps: 0,
            spacing_offset_px: 0.0,
            shift: [0.0; 2],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BrushStabilization {
    pub strength: f32,
    pub input_scale: f32,
    pub pressure_smoothing: f32,
    #[serde(default)]
    pub filter: InputFilter,
}

impl Default for BrushStabilization {
    fn default() -> Self {
        Self {
            strength: 0.06,
            input_scale: 1.0,
            pressure_smoothing: 0.0,
            filter: InputFilter::Causal,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TaperMode {
    #[default]
    Off,
    Fixed,
    Proportional,
    Auto,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BrushTaper {
    pub mode: TaperMode,
    pub fixed_widths: [f32; 2],
    pub proportional_shares: [f32; 2],
    pub pointiness: f32,
}

impl BrushTaper {
    pub const MAX_FIXED_WIDTHS: f32 = 200.0;
    pub const MAX_PROPORTIONAL_SHARE: f32 = 0.5;
    pub const AUTO_WIDTHS: f32 = 5.0;
    pub const AUTO_POINTINESS: f32 = 0.5;

    fn for_input(self, pressure: bool, fixed_auto: bool) -> Self {
        match self.mode {
            TaperMode::Auto if pressure => Self { mode: TaperMode::Off, ..self },
            TaperMode::Auto => Self {
                mode: if fixed_auto { TaperMode::Fixed } else { TaperMode::Auto },
                fixed_widths: [Self::AUTO_WIDTHS; 2],
                pointiness: Self::AUTO_POINTINESS,
                ..self
            },
            _ => self,
        }
    }

    pub fn lengths(&self) -> Option<[f32; 2]> {
        match self.mode {
            TaperMode::Off => None,
            TaperMode::Auto => Some([Self::AUTO_WIDTHS; 2]),
            TaperMode::Fixed => Some(self.fixed_widths),
            TaperMode::Proportional => Some(self.proportional_shares),
        }
        .filter(|lengths| lengths.iter().any(|length| *length > 0.0))
    }

    fn valid(&self) -> bool {
        let within = |values: [f32; 2], maximum: f32| values.iter().all(|value| (0.0..=maximum).contains(value));
        within(self.fixed_widths, Self::MAX_FIXED_WIDTHS)
            && within(self.proportional_shares, Self::MAX_PROPORTIONAL_SHARE)
            && (0.0..=1.0).contains(&self.pointiness)
    }
}

impl Default for BrushTaper {
    fn default() -> Self {
        Self {
            mode: TaperMode::Off,
            fixed_widths: [5.0, 5.0],
            proportional_shares: [0.3, 0.3],
            pointiness: 0.5,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BrushShape {
    pub count: u8,
    pub count_jitter: f32,
    pub size_jitter: f32,
    pub rotation_jitter: f32,
    pub follow_direction: f32,
    pub follow_tilt: f32,
    pub follow_twist: f32,
    pub flip_x_probability: f32,
    pub flip_y_probability: f32,
    #[serde(default)]
    pub initial_direction: bool,
    #[serde(default)]
    pub tilt_gradation: f32,
    #[serde(default, deserialize_with = "deserialize_or_default")]
    pub watercolor_tip: WatercolorTip,
    #[serde(default)] pub count_law: CountLaw,
    #[serde(default)] pub amplitude_law: AmplitudeLaw,
    #[serde(default)] pub angle_law: AngleLaw,
}

impl Default for BrushShape {
    fn default() -> Self {
        Self {
            count: 1, count_jitter: 0.0, size_jitter: 0.0, rotation_jitter: 0.0,
            follow_direction: 0.0, follow_tilt: 0.0, follow_twist: 0.0,
            flip_x_probability: 0.0, flip_y_probability: 0.0, initial_direction: false,
            tilt_gradation: 0.0, watercolor_tip: WatercolorTip::Round,
            count_law: CountLaw::InclusiveRange, amplitude_law: AmplitudeLaw::Symmetric,
            angle_law: AngleLaw::FollowRegister,
        }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BrushGrain {
    pub depth: f32,
    #[serde(default)]
    pub texture: Option<AssetId>,
    #[serde(default, deserialize_with = "deserialize_or_default")]
    pub placement: GrainPlacement,
    #[serde(default, deserialize_with = "deserialize_or_default")]
    pub mode: GrainBlendMode,
    #[serde(default = "default_one")]
    pub scale: f32,
    #[serde(default)]
    pub rotation_radians: f32,
    #[serde(default)]
    pub brightness: f32,
    #[serde(default)]
    pub contrast: f32,
    #[serde(default)]
    pub invert: bool,
    #[serde(default)]
    pub offset_jitter: bool,
    #[serde(default)]
    pub scale_with_size: f32,
    #[serde(default)]
    pub rotate_with_stroke: f32,
    #[serde(default)]
    pub tilt_size_compression: bool,
    #[serde(default = "default_one", deserialize_with = "deserialize_or_one", skip_serializing_if = "is_one_f32")]
    pub contact_fill: f32,
    #[serde(default, deserialize_with = "deserialize_or_default", skip_serializing_if = "is_zero_f32")]
    pub interior_streaks: f32,
    #[serde(default = "default_edge_softness", deserialize_with = "deserialize_or_edge_softness", skip_serializing_if = "is_default_edge_softness")]
    pub edge_softness: f32,
    #[serde(default = "default_one", deserialize_with = "deserialize_or_one", skip_serializing_if = "is_one_f32")]
    pub texture_width: f32,
    #[serde(default, deserialize_with = "deserialize_or_default", skip_serializing_if = "is_zero_f32")]
    pub spread_with_pressure: f32,
    #[serde(default = "default_repeat_length", deserialize_with = "deserialize_or_repeat_length", skip_serializing_if = "is_default_repeat_length")]
    pub repeat_length: f32,
    #[serde(default, deserialize_with = "deserialize_or_default", skip_serializing_if = "std::ops::Not::not")]
    pub start_at_stroke_start: bool,
    #[serde(default, deserialize_with = "deserialize_or_default", skip_serializing_if = "std::ops::Not::not")]
    pub repeat_across: bool,
    #[serde(default, deserialize_with = "deserialize_or_default", skip_serializing_if = "std::ops::Not::not")]
    pub gaps_stay_empty: bool,
    #[serde(default = "default_one", deserialize_with = "deserialize_or_one", skip_serializing_if = "is_one_f32")]
    pub contact_gain: f32,
    #[serde(default = "default_one", deserialize_with = "deserialize_or_one", skip_serializing_if = "is_one_f32")]
    pub contact_contrast: f32,
    #[serde(default = "default_contact_rim_relief", deserialize_with = "deserialize_or_contact_rim_relief", skip_serializing_if = "is_default_contact_rim_relief")]
    pub contact_rim_relief: f32,
    #[serde(default = "default_contact_rim_fade", deserialize_with = "deserialize_or_contact_rim_fade", skip_serializing_if = "is_default_contact_rim_fade")]
    pub contact_rim_fade: f32,
    #[serde(default, deserialize_with = "deserialize_or_zero_unit", skip_serializing_if = "is_zero_f32")]
    pub paper_tooth: f32,
    #[serde(default, deserialize_with = "deserialize_or_default", skip_serializing_if = "Option::is_none")]
    pub color: Option<PictureColor>,
}

impl Default for BrushGrain {
    fn default() -> Self {
        Self::paper(1.0)
    }
}

impl BrushGrain {
    pub fn paper(depth: f32) -> Self {
        Self {
            depth,
            texture: None,
            placement: GrainPlacement::CanvasFixed,
            mode: GrainBlendMode::Multiply,
            scale: 1.0,
            rotation_radians: 0.0,
            brightness: 0.0,
            contrast: 0.0,
            invert: false,
            offset_jitter: false,
            scale_with_size: 0.0,
            rotate_with_stroke: 0.0,
            tilt_size_compression: false,
            contact_fill: 1.0,
            interior_streaks: 0.0,
            edge_softness: DEFAULT_EDGE_SOFTNESS,
            texture_width: 1.0,
            spread_with_pressure: 0.0,
            repeat_length: DEFAULT_REPEAT_LENGTH,
            start_at_stroke_start: false,
            repeat_across: false,
            gaps_stay_empty: false,
            contact_gain: 1.0,
            contact_contrast: 1.0,
            contact_rim_relief: DEFAULT_CONTACT_RIM_RELIEF,
            contact_rim_fade: DEFAULT_CONTACT_RIM_FADE,
            paper_tooth: 0.0,
            color: None,
        }
    }

    pub fn is_contact(&self) -> bool {
        self.mode == GrainBlendMode::Contact
    }

    pub fn follows_stroke(&self) -> bool {
        self.placement == GrainPlacement::FollowsStroke
    }

    pub fn spread_scale(&self, pressure: f32) -> f32 {
        (1.0 + self.spread_with_pressure * (pressure - 0.5)).max(0.05)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ResolvedGrainPlacement { #[default] None, CanvasFixed, Moving, FollowsStroke, PerStroke }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StampGrainRestriction { ContactNeedsDab, FollowsStrokeNeedsNative, ContactNeedsNative, OrderedModeNeedsNonFollows }

pub fn is_file_texture_asset(id: &AssetId) -> bool {
    id.0.as_ref() != crate::paper::DOCUMENT_PAPER_ASSET
        && !crate::tip_masks::is_builtin_stroke_texture(&id.0)
        && crate::paper::paper_id_from_asset(&id.0)
            .is_none_or(|raw| crate::paper::built_in_paper(raw).is_none())
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StampGrainEligibility {
    pub native: bool,
    pub placement: ResolvedGrainPlacement,
    pub contact: bool,
    pub paper_tooth: bool,
    pub sharp: bool,
    pub ceiling_rule: bool,
    pub fractional_ceiling: bool,
    pub restriction: Option<StampGrainRestriction>,
}

impl StampGrainEligibility {
    pub fn resolve(
        native: bool, grain: Option<&BrushGrain>, has_source: bool, sharp_grain: bool,
        accumulation: BrushAccumulation, ceiling_mapped: bool,
    ) -> Self {
        use {GrainPlacement as GP, ResolvedGrainPlacement as RGP, StampGrainRestriction as SGR};
        let ceiling_rule = matches!(accumulation, BrushAccumulation::Flow | BrushAccumulation::Uniform | BrushAccumulation::Capped);
        let Some(g) = grain else { return Self { native, sharp: sharp_grain, ceiling_rule, ..Self::default() }; };
        let restriction = if g.follows_stroke() && !native { Some(SGR::FollowsStrokeNeedsNative) }
            else if g.is_contact() && !native { Some(SGR::ContactNeedsNative) }
            else if g.is_contact() && g.placement == GP::PerStroke { Some(SGR::ContactNeedsDab) }
            else if g.follows_stroke() && g.mode.is_ordered_only() { Some(SGR::OrderedModeNeedsNonFollows) }
            else { None };
        let placement = if restriction.is_some() || !has_source { RGP::None } else {
            match g.placement { GP::CanvasFixed => RGP::CanvasFixed, GP::Moving => RGP::Moving, GP::FollowsStroke => RGP::FollowsStroke, GP::PerStroke => RGP::PerStroke }
        };
        let follows_stroke = placement == RGP::FollowsStroke;
        let contact = placement != RGP::None && g.is_contact();
        let paper_tooth = contact && g.paper_tooth > 0.0;
        let per_dab = matches!(placement, RGP::CanvasFixed | RGP::Moving | RGP::FollowsStroke);
        Self {
            native, placement, contact, paper_tooth, sharp: sharp_grain && !follows_stroke, ceiling_rule,
            fractional_ceiling: per_dab && contact && ceiling_rule && (g.interior_streaks > 0.0 || ceiling_mapped),
            restriction,
        }
    }

    pub const fn is_active(self) -> bool { !matches!(self.placement, ResolvedGrainPlacement::None) }
    pub const fn follows_stroke(self) -> bool { matches!(self.placement, ResolvedGrainPlacement::FollowsStroke) }
    pub const fn per_stroke(self) -> bool { matches!(self.placement, ResolvedGrainPlacement::PerStroke) }
    pub const fn per_dab(self) -> bool { matches!(self.placement, ResolvedGrainPlacement::CanvasFixed | ResolvedGrainPlacement::Moving | ResolvedGrainPlacement::FollowsStroke) }
    pub const fn is_local(self) -> bool { matches!(self.placement, ResolvedGrainPlacement::Moving | ResolvedGrainPlacement::FollowsStroke) }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum SecondColorSource {
    #[default]
    ColorPanel = 0,
    Brush = 1,
}

impl SecondColorSource {
    pub const ALL: [Self; 2] = [Self::ColorPanel, Self::Brush];

    pub fn is_default(&self) -> bool {
        *self == Self::ColorPanel
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BrushColorDynamics {
    #[serde(
        default,
        deserialize_with = "crate::deserialize_or_default",
        skip_serializing_if = "SecondColorSource::is_default"
    )]
    pub secondary_color_source: SecondColorSource,
    /// Straight linear document RGB and independent coverage alpha. Preset
    /// owners convert profiled colors into document coordinates before use.
    pub secondary_color_rgba_linear: [f32; 4],
    #[serde(default, deserialize_with = "crate::deserialize_or_default", skip_serializing_if = "std::ops::Not::not")]
    pub classic_second_color_mix: bool,
    pub stamp_hue_jitter: f32,
    pub stamp_saturation_jitter: f32,
    pub stamp_lightness_jitter: f32,
    pub stamp_secondary_jitter: f32,
    pub stroke_hue_jitter: f32,
    pub stroke_saturation_jitter: f32,
    pub stroke_lightness_jitter: f32,
    pub stroke_secondary_jitter: f32,
}

impl Default for BrushColorDynamics {
    fn default() -> Self {
        Self {
            secondary_color_source: SecondColorSource::ColorPanel,
            secondary_color_rgba_linear: [0.02, 0.02, 0.018, 1.0],
            classic_second_color_mix: false,
            stamp_hue_jitter: 0.0,
            stamp_saturation_jitter: 0.0,
            stamp_lightness_jitter: 0.0,
            stamp_secondary_jitter: 0.0,
            stroke_hue_jitter: 0.0,
            stroke_saturation_jitter: 0.0,
            stroke_lightness_jitter: 0.0,
            stroke_secondary_jitter: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AntiAliasingStrength {
    #[default]
    Weak,
    Medium,
    Strong,
}

impl AntiAliasingStrength {
    pub fn is_weak(&self) -> bool { *self == Self::Weak }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BrushRendering {
    pub blend_mode: BrushBlendMode,
    pub accumulation: BrushAccumulation,
    pub alpha_threshold: f32,
    #[serde(default)]
    pub alpha_cutoff_mode: AlphaCutoffMode,
    pub wet_edge: f32,
    pub burnt_edge: f32,
    pub edge_width: f32,
    #[serde(default = "default_true")]
    pub anti_aliasing: bool,
    #[serde(default, deserialize_with = "crate::deserialize_or_default", skip_serializing_if = "AntiAliasingStrength::is_weak")]
    pub anti_aliasing_strength: AntiAliasingStrength,
}

impl BrushRendering {
    pub fn alpha_cutoff(&self) -> AlphaCutoff {
        match self.alpha_cutoff_mode {
            AlphaCutoffMode::Hard => AlphaCutoff::Hard(self.alpha_threshold),
            AlphaCutoffMode::Smooth if self.alpha_threshold > 0.0 => AlphaCutoff::Smooth(self.alpha_threshold),
            AlphaCutoffMode::Smooth => AlphaCutoff::Off,
        }
    }
}

impl Default for BrushRendering {
    fn default() -> Self {
        Self {
            blend_mode: BrushBlendMode::Normal,
            accumulation: BrushAccumulation::Flow,
            alpha_threshold: 0.0,
            alpha_cutoff_mode: AlphaCutoffMode::Smooth,
            wet_edge: 0.0,
            burnt_edge: 0.0,
            edge_width: 0.0,
            anti_aliasing: true,
            anti_aliasing_strength: AntiAliasingStrength::Weak,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BrushWetMix {
    pub amount_of_paint: f32,
    pub density: f32,
    pub charge: f32,
    /// Exponential paint-load loss per brush diameter traveled. Zero keeps the
    /// initial charge for the whole stroke; the brush can still pick up
    /// canvas color between contacts.
    pub charge_depletion: f32,
    pub dilution: f32,
    pub attack: f32,
    pub pull: f32,
    pub blur: f32,
    pub wetness_jitter: f32,
    #[serde(default, deserialize_with = "deserialize_mix_space_lenient")]
    pub mix_space: ColorMixSpace,
    /// How much each part of the load mixes with the rest of the load: zero
    /// keeps the paint where the tip picked it up, one carries a single color
    /// averaged over the whole tip.
    pub average: f32,
    #[serde(default)]
    pub over_paint: f32,
    #[serde(default, deserialize_with = "deserialize_transparency_lenient")]
    pub transparency: WetTransparency,
    #[serde(default)]
    pub driven: bool,
    #[serde(default)]
    pub mix_as_one: bool,
}

impl BrushWetMix {
    /// The travel, in brush diameters, over which a mixing stamp keeps `pull`
    /// of the paint it carries.
    pub const PULL_STEP_DIAMETERS: f32 = 0.4;
    pub const SHARED_PICKUP_SPAN_DIAMETERS: f32 = 0.08;

    pub fn is_active(&self) -> bool {
        self.dilution > 0.0
            || self.pull > 0.0
            || self.blur > 0.0
            || self.charge_depletion > 0.0
            || self.wetness_jitter > 0.0
            || self.charge < 1.0
            || self.attack < 1.0
            || self.over_paint != 0.0
            || self.driven
            || self.mix_as_one
    }

    pub fn stamps_at_once(spacing: f32) -> usize {
        if spacing >= Self::SHARED_PICKUP_SPAN_DIAMETERS { 1 } else { 3 }
    }

    pub fn substeps(spacing: f32, pull: f32) -> usize {
        if pull > 0.0 && spacing > 0.06 && spacing <= 0.35 { (spacing / 0.05).ceil().clamp(1.0, 4.0) as usize } else { 1 }
    }

    pub fn in_effect(self) -> Self {
        if !self.mix_as_one { return self; }
        Self { blur: 0.0, average: 0.0, over_paint: 0.0, transparency: WetTransparency::Fill, ..self }
    }

    pub fn lays_paint(&self) -> bool {
        self.transparency == WetTransparency::Fill
            && (self.driven || (self.charge > 0.0 || self.mix_as_one) && (self.dilution < 1.0 || self.wetness_jitter > 0.0))
    }

    pub fn blends_at_stroke(&self, blend_mode: BrushBlendMode) -> bool {
        !matches!(blend_mode, BrushBlendMode::Normal | BrushBlendMode::Behind)
            && self.transparency != WetTransparency::Smear
    }
}

impl Default for BrushWetMix {
    fn default() -> Self {
        Self {
            amount_of_paint: 1.0,
            density: 1.0,
            charge: 1.0,
            charge_depletion: 0.0,
            dilution: 0.0,
            attack: 1.0,
            pull: 0.0,
            blur: 0.0,
            wetness_jitter: 0.0,
            mix_space: ColorMixSpace::LinearRgb,
            average: 0.0,
            over_paint: 0.0,
            transparency: WetTransparency::Fill,
            driven: false,
            mix_as_one: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BrushDeform {
    pub mode: LiquifyMode,
    pub strength: f32,
    pub pressure: f32,
    pub momentum: f32,
    pub distortion: f32,
}

impl Default for BrushDeform {
    fn default() -> Self {
        Self {
            mode: LiquifyMode::Push,
            strength: 0.5,
            pressure: 1.0,
            momentum: 0.0,
            distortion: 0.0,
        }
    }
}

/// How a Smudge brush moves and mixes the paint under it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum BlenderKind {
    /// Mixes each pixel with its neighbourhood while dragging it along.
    #[default]
    #[serde(alias = "Grainy")]
    Soft,
    /// Mixes each pixel with its neighbourhood in place.
    Blur,
    /// Increases contrast against the neighbourhood, never past its range.
    Sharpen,
    /// Drags paint unevenly across the tip, leaving hair streaks.
    Bristle,
    /// Blends the broad color and keeps each pixel's fine texture.
    TextureKeeping,
    /// Blends hue and saturation and keeps each pixel's lightness.
    Hue,
    /// Moves a band of paint along the blade without remixing it.
    Knife,
    /// Swaps pixels with random neighbours, dissolving edges into grit.
    Scatter,
    /// Flattens paint into stroke-shaped patches that keep their edges.
    Painterly,
    /// Mixes paint into flat crystal cells.
    Crystal,
    /// Swirls paint into marbled veins.
    Marbling,
    /// Smooths along the strands already painted, like combing hair.
    Comb,
    /// Dithers between colors already present without adding new ones.
    Dither,
}

impl BlenderKind {
    pub const ALL: [Self; 13] = [Self::Soft, Self::Blur, Self::Sharpen, Self::Bristle, Self::TextureKeeping,
        Self::Hue, Self::Knife, Self::Scatter, Self::Painterly, Self::Crystal, Self::Marbling, Self::Comb,
        Self::Dither];

    /// Kinds that imitate a tool touching the sheet, so they blend only the
    /// paper their tip reaches when the brush has Texture strength.
    pub fn touches_paper(self) -> bool {
        matches!(self, Self::Soft | Self::Bristle | Self::Knife)
    }

    /// Kinds whose tip can absorb pigment, as a tissue does, when the brush
    /// sets a lift.
    pub fn lifts(self) -> bool {
        self == Self::Soft
    }
}

/// Farthest a blender samples from a pixel's traced position, in document
/// pixels. With [`SMUDGE_CHUNK_TRAVEL_LIMIT`] it keeps every sample inside a
/// page job's neighbourhood.
pub const BLENDER_REACH_LIMIT: f32 = 112.0;

pub const BLENDER_CELL_SIZE_LIMIT: u32 = 50;

/// Longest path, in document pixels, that one Smudge chunk covers, and so the
/// farthest it can pull paint.
pub const SMUDGE_CHUNK_TRAVEL_LIMIT: f32 = 128.0;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BrushBlender {
    pub kind: BlenderKind,
    /// Neighbourhood radius as a fraction of the contact diameter.
    pub reach: f32,
    /// Mixing per diameter travelled at full coverage and Strength.
    pub rate: f32,
    /// Streaks, grain, texture kept, swirl, edge keeping or sharpening,
    /// depending on the kind.
    pub character: f32,
    /// Bristle, cell or texture size as a fraction of the contact diameter.
    pub scale: f32,
    /// Whole document pixels along a Dither or Scatter cell's side.
    pub cell_size: f32,
    /// How far pen pressure presses the tip into the paper's tooth, as the
    /// dry-media approach gain.
    pub pressure_gain: f32,
    /// Depth over which the tip goes from first touching the paper to full
    /// contact, in the dry-media height units.
    pub engagement: f32,
    /// How far the tip's rim stays above the paper: 0 for a finger or blade
    /// that conforms, larger for a rounded point.
    pub recess: f32,
    /// Pigment the tip absorbs per diameter travelled where it touches.
    pub lift: f32,
}

impl Default for BrushBlender {
    fn default() -> Self {
        Self { kind: BlenderKind::Soft, reach: 0.15, rate: 3.0, character: 0.0, scale: 0.0, cell_size: 1.0,
            pressure_gain: 1.4, engagement: 0.1, recess: 0.4, lift: 0.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BrushBounds {
    pub minimum_size: f32,
    pub maximum_size: f32,
    pub minimum_opacity: f32,
    pub maximum_opacity: f32,
}

/// Watercolor transport settings saved with a brush preset.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BrushTransport {
    /// Water deposited into the persistent R8 wetness field.
    pub water_load: f32,
    #[serde(default = "default_one", deserialize_with = "deserialize_or_one")]
    pub capacity: f32,
    #[serde(default = "default_one", deserialize_with = "deserialize_or_one")]
    pub pull_scale: f32,
}

impl Default for BrushBounds {
    fn default() -> Self {
        Self {
            minimum_size: 0.01,
            maximum_size: MAX_BRUSH_DIAMETER,
            minimum_opacity: 0.0,
            maximum_opacity: 1.0,
        }
    }
}

/// Exact, immutable brush semantics captured when a stroke begins.
///
/// Dynamic mappings are Arc-backed so strokes share preset data. Editing a
/// preset creates a new snapshot; the active contact retains its own settings.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BrushSnapshot {
    pub tip: BrushTip,
    #[serde(default)]
    pub tip_images: Arc<[BrushTipImage]>,
    #[serde(default, deserialize_with = "deserialize_tip_colors", skip_serializing_if = "is_empty_slice")]
    pub tip_colors: Arc<[Option<PictureColor>]>,
    #[serde(skip)]
    pub tip_ids: Arc<[Arc<str>]>,
    /// Straight linear document RGB; coverage alpha is bounded independently.
    pub color_rgba_linear: [f32; 4],
    pub diameter: f32,
    /// Maximum contribution of one stroke over the existing paint.
    pub opacity: f32,
    #[serde(default = "default_one")]
    pub stamp_opacity: f32,
    /// Analytic-tip edge hardness, applied independently to each emitted dab.
    /// Mask tips define their own coverage and ignore this value.
    pub hardness: f32,
    pub flow: f32,
    /// Dab distance as a fraction of pressure-adjusted diameter.
    pub spacing: f32,
    /// Width divided by height for the unrotated brush tip.
    pub aspect: f32,
    pub angle_radians: f32,
    /// Seed mixed with the stroke ID for deterministic per-dab variation.
    pub seed: u32,
    pub mappings: Arc<[BrushMapping]>,
    pub execution: BrushExecution,
    pub path: BrushPath,
    pub stabilization: BrushStabilization,
    pub taper: BrushTaper,
    #[serde(default, deserialize_with = "crate::deserialize_or_default", skip_serializing_if = "is_zero_f32")]
    pub corner_sharpness: f32,
    pub shape: BrushShape,
    pub grain: Option<BrushGrain>,
    pub color_dynamics: BrushColorDynamics,
    pub rendering: BrushRendering,
    pub wet_mix: BrushWetMix,
    pub transport: Option<BrushTransport>,
    pub deform: BrushDeform,
    pub blender: BrushBlender,
    pub bounds: BrushBounds,
    /// Optional coherent GPU contact model.
    pub contact: Option<BrushContact>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_brush: Option<BrushSecond>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_color: Option<TipSecondColor>,
    #[serde(default)]
    pub curve_evaluator: CurveEvaluator,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Arc<BrushOptions>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fixed_auto_taper: bool,
    #[serde(skip)]
    pub natural_curves: Option<Arc<CompiledCurveSet>>,
    #[serde(skip)]
    pub motion_kernels: PreparedMotionKernels,
}

impl Default for BrushSnapshot {
    fn default() -> Self {
        Self {
            tip: BrushTip::AnalyticEllipse,
            tip_images: Default::default(),
            tip_colors: Default::default(),
            tip_ids: Default::default(),
            color_rgba_linear: [0.02, 0.02, 0.018, 1.0],
            diameter: 12.0,
            opacity: 1.0,
            stamp_opacity: 1.0,
            hardness: 0.82,
            flow: 0.9,
            spacing: 0.12,
            aspect: 1.0,
            angle_radians: 0.0,
            seed: 0x4c41_5952,
            mappings: Arc::from([BrushMapping::pressure_size()]),
            execution: BrushExecution::Dry,
            path: BrushPath::default(),
            stabilization: BrushStabilization::default(),
            taper: BrushTaper::default(),
            corner_sharpness: 0.0,
            shape: BrushShape::default(),
            grain: None,
            color_dynamics: BrushColorDynamics::default(),
            rendering: BrushRendering::default(),
            wet_mix: BrushWetMix::default(),
            transport: None,
            deform: BrushDeform::default(),
            blender: BrushBlender::default(),
            bounds: BrushBounds::default(),
            contact: None,
            second_brush: None,
            second_color: None,
            curve_evaluator: CurveEvaluator::CapyResponse,
            options: None,
            fixed_auto_taper: false,
            natural_curves: None,
            motion_kernels: PreparedMotionKernels::default(),
        }
    }
}

pub fn is_stamp_config(execution: BrushExecution, contact: Option<BrushContact>) -> bool {
    execution == BrushExecution::Dry && contact.is_none()
}

pub fn is_hard_contact(execution: BrushExecution, contact: Option<BrushContact>, rendering: BrushRendering) -> bool {
    execution == BrushExecution::Dry && !rendering.anti_aliasing && contact.is_some_and(|contact| contact.dry.is_none())
}

impl BrushSnapshot {
    pub fn reference_diameter(&self) -> f32 {
        self.diameter * self.contact.and_then(|c| c.dry).map_or(1., |d| d.extent())
    }

    pub fn validate(&self) -> Result<(), BrushError> {
        let base = [
            self.color_rgba_linear[0],
            self.color_rgba_linear[1],
            self.color_rgba_linear[2],
            self.color_rgba_linear[3],
            self.diameter,
            self.opacity,
            self.stamp_opacity,
            self.hardness,
            self.flow,
            self.spacing,
            self.aspect,
            self.angle_radians,
        ];
        if base.iter().any(|value| !value.is_finite())
            || !(0.0..=1.0).contains(&self.color_rgba_linear[3])
            || !(0.01..=MAX_BRUSH_DIAMETER).contains(&self.diameter)
            || !(0.0..=1.0).contains(&self.opacity)
            || !(0.0..=1.0).contains(&self.hardness)
            || !(0.0..=1.0).contains(&self.flow)
            || !(0.005..=MAX_BRUSH_SPACING).contains(&self.spacing)
            || !(0.02..=50.0).contains(&self.aspect)
        {
            return Err(BrushError::InvalidBase);
        }
        self.validate_advanced()?;
        if let BrushTip::Masks { assets, .. } = &self.tip
            && (assets.is_empty() || assets.len() > MAX_BRUSH_TIP_IMAGES)
        {
            return Err(BrushError::InvalidAdvanced);
        }
        if let Some(contact) = self.contact {
            contact.validate()?;
            if (contact.paper > 0.0 && self.grain.is_none())
                || self.tip.is_mask()
            {
                return Err(BrushError::InvalidAdvanced);
            }
        }
        if let Some(second) = &self.second_brush {
            second.validate(self.stabilization.filter == InputFilter::Ordered)?;
        }
        if let Some(second_color) = &self.second_color {
            second_color.validate()?;
        }
        if let Some(options) = &self.options {
            options.validate()?;
        }
        if self.mappings.len() > MAX_BRUSH_MAPPINGS {
            return Err(BrushError::TooManyMappings);
        }
        if let Some(index) = self.all_rules().position(|mapping| !mapping.valid()) {
            return Err(BrushError::InvalidMapping(index));
        }
        Ok(())
    }

    pub fn all_rules(&self) -> impl Iterator<Item = &BrushMapping> {
        self.mappings.iter().chain(self.tip_images.iter().flat_map(|image| image.rules.iter()))
    }

    pub fn changes(&self, target: BrushTarget) -> bool { self.all_rules().any(|mapping| mapping.target == target) }

    pub fn senses(&self, sensor: BrushSensor) -> bool {
        self.all_rules().flat_map(BrushMapping::sensors).chain(self.tip_images.iter().flat_map(|image| &image.when).map(|when| when.sensor))
            .any(|sensed| sensed == sensor)
    }

    pub fn plain_dry_ink_contact(&self) -> bool {
        self.execution == BrushExecution::Dry
            && self.tip == BrushTip::AnalyticEllipse
            && self.transport.is_none()
            && self.contact.is_some_and(|contact| contact.dry.is_none())
    }

    pub fn needs_document_paper(&self) -> bool {
        self.grain.is_some()
            || self.execution == BrushExecution::Watercolor
            || self.active_second_brush().is_some_and(|second| second.brush.grain.is_some())
    }

    pub fn supports_native_stamp_grain(&self) -> bool {
        self.is_stamp()
            && self.shape.amplitude_law == AmplitudeLaw::Symmetric
            && self.stabilization.filter != InputFilter::Ordered
    }

    pub fn stamp_grain_eligibility(&self) -> StampGrainEligibility {
        StampGrainEligibility::resolve(
            self.supports_native_stamp_grain(),
            self.grain.as_ref(),
            self.grain.is_some(),
            false,
            self.rendering.accumulation,
            self.grain.as_ref().is_some_and(BrushGrain::is_contact)
                && self.changes(BrushTarget::GrainInteriorStreaks),
        )
    }

    pub fn taper_for_input(&self, pressure: bool) -> BrushTaper {
        self.taper.for_input(pressure, self.fixed_auto_taper)
    }

    pub fn supports_live_hardness(&self) -> bool {
        self.execution == BrushExecution::Watercolor
            || (self.tip == BrushTip::AnalyticEllipse && !self.contact.is_some_and(|c| c.dry.is_some()))
    }

    pub fn supports_live_aspect(&self) -> bool {
        self.execution != BrushExecution::Watercolor || self.shape.watercolor_tip == WatercolorTip::Round
    }

    pub fn supports_live_angle(&self) -> bool {
        self.execution != BrushExecution::Watercolor || self.shape.watercolor_tip.is_chisel()
    }

    pub fn scatter_by_rule(&self, target: BrushTarget) -> bool { self.mappings.iter().any(|r| r.target == target && r.combine != BrushCombine::Add) }
    pub fn displayed_scatter(&self, axis: usize) -> f32 { let (t, j) = [(BrushTarget::ScatterAlong, self.path.jitter_along), (BrushTarget::ScatterAcross, self.path.jitter_across)][axis]; self.starting_value(t).unwrap_or(j) }
    pub fn down_tip(&self) -> [f32; 7] { [self.hardness, self.aspect, self.angle_radians, self.displayed_scatter(0), self.displayed_scatter(1), self.path.shift[0], self.path.shift[1]] }

    pub fn draws_vector_lines(&self) -> bool {
        let Some(contact) = &self.contact else { return false };
        contact.dry.is_none() && contact.paper == 0. && contact.edge_roughness == 0.
            && contact.fiber_strength == 0. && contact.depletion == 0.
            && self.tip == BrushTip::AnalyticEllipse && self.execution == BrushExecution::Dry && self.grain.is_none()
            && self.hardness >= contact_presets::PEN_HARDNESS && self.flow >= contact_presets::PEN_FLOW
            && (self.aspect - 1.).abs() < 1e-3 && self.transport.is_none() && self.shape.count <= 1
            && self.shape.size_jitter == 0. && self.shape.count_jitter == 0.
            && self.color_dynamics.stamp_hue_jitter == 0. && self.color_dynamics.stamp_saturation_jitter == 0.
            && self.color_dynamics.stamp_lightness_jitter == 0. && self.color_dynamics.stamp_secondary_jitter == 0.
    }

    /// Moves or mixes paint already on the canvas without laying its own color.
    pub fn moves_paint_only(&self) -> bool {
        match self.execution {
            BrushExecution::Smudge | BrushExecution::Liquify => true,
            BrushExecution::Dry if self.mixes_stamp_paint() => {
                self.wet_mix.dilution >= 1.0 && self.wet_mix.charge == 0.0 && self.wet_mix.attack == 0.0 && !self.wet_mix.driven
            }
            _ => false,
        }
    }

    pub fn is_stamp(&self) -> bool {
        is_stamp_config(self.execution, self.contact)
    }

    pub fn is_recursive_mixing(&self) -> bool { self.options.as_ref().is_some_and(|o| o.recursive_mixing) }
    pub fn transfer_unset(&self) -> bool {
        self.is_recursive_mixing() && matches!(self.rendering.accumulation, BrushAccumulation::Max | BrushAccumulation::Capped)
    }
    pub fn authored_size_range(&self) -> (f32, f32) {
        resolve_size_bounds_px(
            self.spacing,
            self.tip == BrushTip::AnalyticEllipse,
            self.options.as_ref().is_some_and(|o| o.spacing_caps_size),
            self.bounds.minimum_size,
            self.bounds.maximum_size,
        )
    }
    pub fn size_bounds_for(&self, diameter: f32) -> (f32, f32) {
        let (lower, upper) = self.authored_size_range();
        if self.options.as_ref().is_some_and(|o| !o.spacing_caps_size) {
            (lower.min(diameter), upper.max(diameter))
        } else {
            (lower, upper)
        }
    }
    pub fn resolved_size_bounds(&self) -> (f32, f32) { self.size_bounds_for(self.diameter) }
    pub fn resolved_diameter(&self) -> f32 {
        let (lower, upper) = self.resolved_size_bounds();
        self.diameter.clamp(lower, upper).clamp(0.01, MAX_BRUSH_DIAMETER)
    }
    pub fn resolved_opacity(&self) -> f32 {
        let slider = self.opacity.clamp(0.0, 1.0);
        (self.bounds.minimum_opacity + (self.bounds.maximum_opacity - self.bounds.minimum_opacity) * slider).clamp(0.0, 1.0)
    }
    pub fn has_strength_scaled_cutoff(&self) -> bool {
        self.rendering.alpha_threshold > 0.0
            && self.shape.amplitude_law != AmplitudeLaw::OneSided
            && matches!(self.rendering.accumulation, BrushAccumulation::Uniform | BrushAccumulation::Max)
    }
    pub fn strength_scaled_cutoff(&self) -> f32 {
        self.rendering.alpha_threshold * if self.has_strength_scaled_cutoff() { self.flow.clamp(0.0, 1.0) } else { 1.0 }
    }
    pub fn dry_style_opacity(&self) -> f32 {
        if self.options.as_deref().is_some_and(|o| o.recursive_mixing) { 1.0 } else { self.resolved_opacity() }
    }
    pub fn natural_curve_sample(&self, channel: ResponseChannel, p: f32) -> f32 {
        CompiledCurveSet::sample_opt(self.natural_curves.as_deref(), channel, p)
    }
    pub fn prepare_motion_kernels(&mut self, previous: Option<&Arc<MotionKernels>>) {
        let ordered = self.stabilization.filter == InputFilter::Ordered;
        self.motion_kernels.0 = if ordered {
            let reuse = self.motion_kernels.0.as_ref().or(previous);
            self.options.as_ref().and_then(|o| MotionKernels::compile_reusing(reuse, o.motion[0], o.motion[1]))
        } else { None };
        if let Some(second) = self.second_brush.as_mut() {
            second.brush.motion_kernels.0 = if ordered {
                let reuse = second.brush.motion_kernels.0.as_ref();
                second.brush.options.as_ref().and_then(|o| MotionKernels::compile_reusing(reuse, o.motion[0], o.motion[1]))
            } else { None };
        }
    }

    pub fn mixes_stamp_paint(&self) -> bool {
        self.is_stamp() && self.wet_mix.is_active()
    }

    pub fn blends_wet_at_stroke(&self) -> bool {
        self.mixes_stamp_paint() && self.wet_mix.in_effect().blends_at_stroke(self.rendering.blend_mode)
    }

    pub fn random_tip_turn(&self) -> f32 {
        if self.all_rules().any(|rule| rule.target == BrushTarget::Rotation && rule.sensors().any(|sensor| sensor == BrushSensor::Random)) {
            return std::f32::consts::PI;
        }
        self.shape.rotation_jitter.abs() * std::f32::consts::TAU
    }

    pub fn tip_color(&self, index: usize) -> Option<PictureColor> {
        self.tip_colors.get(index).copied().flatten()
    }

    pub fn has_colored_tip(&self) -> bool {
        self.tip_colors.iter().any(Option::is_some)
    }

    fn allows_picture_color(&self) -> bool {
        self.is_stamp()
            && self.stabilization.filter != InputFilter::Ordered
            && !self.mixes_stamp_paint()
            && ![BrushTarget::Pull, BrushTarget::Deposit, BrushTarget::Dilution]
                .into_iter()
                .any(|target| self.changes(target))
            && self.second_color.is_none()
    }

    pub fn active_tip_colors(&self) -> bool {
        self.allows_picture_color()
            && self.tip_colors.iter().any(|color| color.is_some_and(PictureColor::is_active))
    }

    pub fn active_ribbon_color(&self) -> Option<PictureColor> {
        if !self.allows_picture_color()
            || self.has_colored_tip()
            || !self.stamp_grain_eligibility().follows_stroke()
        {
            return None;
        }
        self.grain
            .as_ref()
            .filter(|grain| grain.texture.as_ref().is_some_and(is_file_texture_asset))
            .and_then(|grain| grain.color)
            .filter(|color| color.is_active())
    }

    pub fn active_picture_colors(&self) -> bool {
        self.active_tip_colors() || self.active_ribbon_color().is_some()
    }

    pub fn active_two_ink(&self) -> bool {
        self.allows_picture_color()
            && (self.tip_colors.contains(&Some(PictureColor::SecondColor))
                || self.active_ribbon_color() == Some(PictureColor::SecondColor))
    }

    pub fn uses_second_color(&self) -> bool {
        if matches!(self.execution, BrushExecution::Smudge | BrushExecution::Liquify)
            || self.execution.retouches()
            || self.moves_paint_only()
        {
            return false;
        }
        self.active_second_color().is_some()
            || self.active_two_ink()
            || self.color_dynamics.stamp_secondary_jitter > 0.0
            || self.color_dynamics.stroke_secondary_jitter > 0.0
            || self.all_rules().any(|mapping| {
                mapping.target == BrushTarget::SecondaryColor
                    && (mapping.output_scale != 0.0 || mapping.output_bias != 0.0)
            })
    }

    pub fn follows_live_color(&self) -> bool {
        self.execution == BrushExecution::Dry
            && self.transport.is_none()
            && !self.moves_paint_only()
            && !self.active_two_ink()
            && !self.active_second_brush().is_some_and(|s| s.join == SecondBrushJoin::Normal)
    }

    pub fn follows_live_secondary(&self) -> bool {
        self.uses_second_color() && self.color_dynamics.secondary_color_source == SecondColorSource::ColorPanel
    }

    pub fn active_second_color(&self) -> Option<&TipSecondColor> {
        self.second_color
            .as_ref()
            .filter(|second| second.strength > 0.0 && !second.tip.assets().is_empty() && self.mixes_stamp_paint())
    }

    pub fn second_color_for(&self, tool: StrokeTool, coverage: bool) -> Option<&TipSecondColor> {
        self.active_second_color()
            .filter(|_| !coverage && tool == StrokeTool::Brush)
    }

    pub fn active_second_brush(&self) -> Option<&BrushSecond> {
        self.second_brush
            .as_ref()
            .filter(|second| second.join.is_active() && second.strength > 0.0 && self.is_stamp())
    }

    pub fn second_brush_for(&self, _tool: StrokeTool, coverage: bool) -> Option<&BrushSecond> {
        self.active_second_brush().filter(|_| !coverage)
    }

    pub fn with_resolved_second_flow(&self) -> Self {
        let mut brush = self.clone();
        if let Some(second) = brush.second_brush.as_mut() {
            second.brush.flow = second.resolved_flow(brush.flow);
            second.main_flow = second.join.paints_outside_main().then_some(brush.flow);
        }
        brush
    }

    pub fn can_size_on_screen(&self) -> bool {
        !matches!(self.execution, BrushExecution::Watercolor | BrushExecution::Liquify)
    }

    pub fn sizes_on_screen(&self) -> bool {
        self.options.as_ref().is_some_and(|o| o.screen_size) && self.can_size_on_screen()
    }

    pub fn resized(&self, scale: f32) -> Self {
        let resize = |length: f32| (length * scale).clamp(0.01, MAX_BRUSH_DIAMETER);
        let resize_rules = |rules: &mut Arc<[BrushMapping]>| {
            let pixels = |rule: &BrushMapping| rule.target == BrushTarget::Diameter && rule.combine != BrushCombine::Multiply;
            if !rules.iter().any(pixels) { return; }
            for rule in Arc::make_mut(rules).iter_mut().filter(|rule| pixels(rule)) {
                (rule.output_scale, rule.output_bias) = (rule.output_scale * scale, rule.output_bias * scale);
            }
        };
        let mut brush = self.clone();
        brush.diameter = resize(self.resolved_diameter());
        brush.bounds.minimum_size = (self.bounds.minimum_size * scale).min(MAX_BRUSH_DIAMETER);
        brush.bounds.maximum_size = resize(self.bounds.maximum_size);
        resize_rules(&mut brush.mappings);
        if brush.tip_images.iter().any(|image| !image.rules.is_empty()) {
            Arc::make_mut(&mut brush.tip_images).iter_mut().for_each(|image| resize_rules(&mut image.rules));
        }
        if let Some(options) = &mut brush.options {
            let options = Arc::make_mut(options);
            (options.screen_size, options.size_tilt) = (false, options.size_tilt * scale);
        }
        if let Some(second) = &mut brush.second_brush {
            *second.brush = second.brush.resized(scale);
            (second.size_offset, second.main_size) = (second.size_offset * f64::from(scale), None);
        }
        brush
    }

    pub fn normalized_for_mask(&self) -> Self {
        let mut brush = self.clone();
        if brush.execution == BrushExecution::Watercolor {
            brush.contact = None;
        }
        brush.execution = BrushExecution::Dry;
        if !brush.contact.is_some_and(|c| c.dry.is_some()) {
            let ribbon = brush.grain.take().filter(|g| g.color.is_some() && g.placement == GrainPlacement::FollowsStroke);
            brush.grain = ribbon.map(|mut g| {
                g.color = None;
                g
            });
            if let Some(contact) = &mut brush.contact {
                contact.paper = 0.;
            }
            brush.rendering = BrushRendering {
                anti_aliasing: brush.rendering.anti_aliasing,
                anti_aliasing_strength: brush.rendering.anti_aliasing_strength,
                accumulation: if brush.contact.is_some() { brush.rendering.accumulation } else { Default::default() },
                ..Default::default()
            };
        }
        brush.tip_colors = Default::default();
        brush.transport = None;
        brush.wet_mix = Default::default();
        brush.deform = Default::default();
        brush.second_brush = None;
        brush.second_color = None;
        brush
    }

    fn validate_advanced(&self) -> Result<(), BrushError> {
        let unit = [
            self.path.spacing_jitter,
            self.stabilization.strength,
            self.stabilization.pressure_smoothing,
            self.shape.count_jitter,
            self.shape.size_jitter,
            self.shape.rotation_jitter,
            self.shape.follow_tilt,
            self.shape.follow_twist,
            self.shape.flip_x_probability,
            self.shape.flip_y_probability,
            self.shape.tilt_gradation,
            self.color_dynamics.stamp_hue_jitter,
            self.color_dynamics.stamp_saturation_jitter,
            self.color_dynamics.stamp_lightness_jitter,
            self.color_dynamics.stamp_secondary_jitter,
            self.color_dynamics.stroke_hue_jitter,
            self.color_dynamics.stroke_saturation_jitter,
            self.color_dynamics.stroke_lightness_jitter,
            self.color_dynamics.stroke_secondary_jitter,
            self.rendering.alpha_threshold,
            self.rendering.wet_edge,
            self.rendering.burnt_edge,
            self.wet_mix.amount_of_paint,
            self.wet_mix.density,
            self.wet_mix.charge,
            self.wet_mix.charge_depletion,
            self.wet_mix.dilution,
            self.wet_mix.attack,
            self.wet_mix.pull,
            self.wet_mix.blur,
            self.wet_mix.wetness_jitter,
            self.wet_mix.average,
            self.stamp_opacity,
            self.blender.reach,
            self.blender.scale,
            self.blender.recess,
            self.deform.strength,
            self.deform.pressure,
            self.deform.momentum,
            self.deform.distortion,
            self.corner_sharpness,
        ];
        let finite_nonnegative = [
            self.path.jitter_along,
            self.path.jitter_across,
            self.path.falloff_distance,
            self.path.continuous_rate_hz,
            self.path.spacing_offset_px,
            self.rendering.edge_width,
            self.blender.rate,
            self.blender.character,
            self.blender.pressure_gain,
            self.blender.lift,
        ];
        let colors = self.color_dynamics.secondary_color_rgba_linear;
        let bounds = [
            self.bounds.minimum_size,
            self.bounds.maximum_size,
            self.bounds.minimum_opacity,
            self.bounds.maximum_opacity,
        ];
        let transport_invalid = self.transport.as_ref().is_some_and(|transport| {
            !transport.water_load.is_finite()
                || !(0.0..=1.0).contains(&transport.water_load)
                || !transport.capacity.is_finite()
                || !(0.01..=16.0).contains(&transport.capacity)
                || !transport.pull_scale.is_finite()
                || !(0.0..=4.0).contains(&transport.pull_scale)
        });
        if unit
            .iter()
            .any(|value| !value.is_finite() || !(0.0..=1.0).contains(value))
            || !self.stabilization.input_scale.is_finite()
            || self.stabilization.input_scale <= 0.
            || finite_nonnegative
                .iter()
                .any(|value| !value.is_finite() || *value < 0.0)
            || !self.taper.valid()
            || colors
                .iter()
                .any(|value| !value.is_finite())
            || !(0.0..=1.0).contains(&colors[3])
            || bounds.iter().any(|value| !value.is_finite())
            || !(-1.0..=1.0).contains(&self.wet_mix.over_paint)
            || !self.shape.follow_direction.is_finite()
            || !(-1.0..=1.0).contains(&self.shape.follow_direction)
            || !self.path.particle_bias.is_finite()
            || !(-1.0..=1.0).contains(&self.path.particle_bias)
            || self.path.fade_steps > 100_000
            || self.path.spacing_offset_px > 16.0
            || !self.path.shift.iter().all(|shift| shift.abs() <= MAX_BRUSH_SHIFT_DIAMETERS)
            || !self.tip_images.is_empty() && self.tip_images.len() != self.tip.assets().len()
            || !self.tip_images.iter().all(BrushTipImage::valid)
            || !self.tip_colors.is_empty() && self.tip_colors.len() != self.tip.assets().len()
            || self.has_colored_tip() && (!self.is_stamp() || self.stabilization.filter == InputFilter::Ordered)
            || self.grain.as_ref().is_some_and(|g| {
                g.color.is_some()
                    && (!self.is_stamp()
                        || self.stabilization.filter == InputFilter::Ordered
                        || self.has_colored_tip()
                        || g.texture.as_ref().is_none_or(|a| !is_file_texture_asset(a)))
            })
            || self.path.jitter_along > MAX_BRUSH_SCATTER_DIAMETERS
            || self.path.jitter_across > MAX_BRUSH_SCATTER_DIAMETERS
            || self.path.continuous_rate_hz > 1_000.0
            || self.shape.count == 0
            || self.shape.count > MAX_BRUSH_STAMP_COUNT
            || transport_invalid
            || self.contact.is_some_and(|c| c.dry.is_some())
                && (self.execution != BrushExecution::Dry || self.rendering.accumulation != BrushAccumulation::Flow)
            || self.bounds.minimum_size < 0.0
            || self.bounds.minimum_size > MAX_BRUSH_DIAMETER
            || self.bounds.maximum_size < 0.01
            || self.bounds.maximum_size > MAX_BRUSH_DIAMETER
            || !(0.0..=1.0).contains(&self.bounds.minimum_opacity)
            || !(0.0..=1.0).contains(&self.bounds.maximum_opacity)
            || !(self.blender.engagement > 0.0 && self.blender.engagement <= 1.0)
            || !(1.0..=BLENDER_CELL_SIZE_LIMIT as f32).contains(&self.blender.cell_size)
            || self.blender.cell_size.fract() != 0.0
        {
            return Err(BrushError::InvalidAdvanced);
        }
        if let Some(grain) = &self.grain {
            validate_grain(grain, self.maximum_grain_depth())?;
        }
        Ok(())
    }

    pub fn maximum_grain_depth(&self) -> f32 {
        let presses_on_paper = self.execution == BrushExecution::Smudge
            || self.contact.is_some_and(|contact| contact.dry.is_some() || self.execution == BrushExecution::Dry);
        if presses_on_paper { 2. } else { 1. }
    }

    /// Conservative document-space radius for validation, culling, and damage
    /// before exact dabs are available. Runtime evaluation applies the same
    /// hard safety limits, so a malformed preset cannot create unbounded work.
    fn max_diameter_with_tilt(&self, diameter_max: f32) -> f32 {
        let (lower, upper) = self.resolved_size_bounds();
        let mut diameter = diameter_max.clamp(lower, upper).clamp(0.01, MAX_BRUSH_DIAMETER);
        if let Some(opt) = self.options.as_deref().filter(|o| o.size_tilt > 0.0) {
            let ceiling = if opt.spacing_caps_size {
                spacing_ceiling_px(self.spacing, self.tip == BrushTip::AnalyticEllipse)
            } else { MAX_BRUSH_DIAMETER };
            let grown = diameter + opt.size_tilt * tip_size_unit_px(&self.tip);
            diameter = grown.min(diameter.max(ceiling)).clamp(0.01, MAX_BRUSH_DIAMETER);
        }
        diameter
    }

    fn placement_radius(&self, extent: f32, p: [(f32, f32, f32); 2]) -> f32 {
        let sh = p.map(|(_, _, s)| s.min(MAX_BRUSH_SHIFT_DIAMETERS) * extent);
        let sc = if self.is_stamp() && self.shape.amplitude_law == AmplitudeLaw::OneSided {
            let sq = if self.tip == BrushTip::AnalyticEllipse { extent / ANALYTIC_UNIT_SCALE } else { extent };
            p.map(|(path, _, _)| (0.5 * sq * std::f32::consts::SQRT_2 + 1.0) * path)
        } else {
            let mut s = p.map(|(_, v, _)| v.clamp(0.0, MAX_BRUSH_SCATTER_DIAMETERS));
            if self.path.scatter_radial { s = [s[0].max(s[1]); 2]; }
            s.map(|v| v * extent)
        };
        (sc[0] + sh[0]).hypot(sc[1] + sh[1])
    }
    pub fn conservative_radius(&self) -> f32 { self.conservative_radius_with(None) }
    fn conservative_radius_with(&self, placement: Option<[(f32, f32, f32); 2]>) -> f32 {
        let (_, diameter_max) = self.target_range(BrushTarget::Diameter);
        let (aspect_min, aspect_max) = self.target_range(BrushTarget::Aspect);
        let diameter = self.max_diameter_with_tilt(diameter_max);
        let aspect_min = aspect_min.clamp(0.02, 50.0);
        let aspect_max = aspect_max.clamp(0.02, 50.0);
        let extent = diameter * (1.0 / aspect_min).max(aspect_max).max(1.0);
        let shape_radius = extent * 0.5 * (1.0 + self.shape.size_jitter.abs());
        let scatter_radius = placement.map_or_else(|| {
        let scatter = [
            (BrushTarget::ScatterAlong, self.path.jitter_along),
            (BrushTarget::ScatterAcross, self.path.jitter_across),
        ]
        .map(|(target, jitter)| (jitter + self.target_range(target).1).clamp(0.0, MAX_BRUSH_SCATTER_DIAMETERS));
        let shift = [BrushTarget::ShiftAlong, BrushTarget::ShiftAcross].map(|target| {
            let (back, ahead) = self.target_range(target);
            back.abs().max(ahead.abs()).min(MAX_BRUSH_SHIFT_DIAMETERS)
        });
        (scatter[0] + shift[0]).hypot(scatter[1] + shift[1]) * extent
        }, |p| self.placement_radius(extent, p));
        let contact_extent = self.contact.and_then(|c| c.dry).map_or(1.5, |m|
            m.poses.iter().flat_map(|p| p.radii).fold(1_f32, f32::max) * 1.5);
        let second = self.active_second_brush()
            .filter(|second| second.join.paints_outside_main())
            .map_or(0.0, |second| second.resolved_brush(self).conservative_radius());
        (shape_radius * contact_extent + scatter_radius + 2.0).max(second)
    }

    pub fn conservative_minor_radius(&self) -> f32 {
        let (_, diameter_max) = self.target_range(BrushTarget::Diameter);
        let (aspect_min, _) = self.target_range(BrushTarget::Aspect);
        let diameter = self.max_diameter_with_tilt(diameter_max);
        let aspect = aspect_min.clamp(0.02, 50.0);
        let shape = self.contact.and_then(|c| c.dry)
            .map_or(1_f32.min(1.0 / aspect), |dry| dry.minor_extent(aspect));
        diameter * 0.5 * shape * (1.0 + self.shape.size_jitter.abs())
    }

    pub fn dab_color_varies(&self) -> bool {
        let dynamics = self.color_dynamics;
        [dynamics.stamp_hue_jitter, dynamics.stamp_saturation_jitter,
            dynamics.stamp_lightness_jitter, dynamics.stamp_secondary_jitter]
            .into_iter().any(|jitter| jitter != 0.0)
            || self.options.as_deref().is_some_and(|o| o.darkness_jitter[0] != 0.0)
            || [BrushTarget::Hue, BrushTarget::Saturation, BrushTarget::Lightness, BrushTarget::SecondaryColor].into_iter().any(|target| self.changes(target))
    }

    pub fn full_contacts_cover_end_pose(&self) -> bool {
        self.contact.is_some_and(|contact| self.aspect == 1. || contact.rectangular)
            && self.shape.amplitude_law != AmplitudeLaw::OneSided
            && ![BrushTarget::Flow, BrushTarget::Opacity, BrushTarget::Hardness, BrushTarget::Aspect].into_iter().any(|target| self.changes(target))
    }

    pub fn starting_value(&self, target: BrushTarget) -> Option<f32> {
        self.mappings.iter().find(|rule| rule.target == target).filter(|rule| rule.is_starting_value()).map(|rule| rule.output_bias)
    }

    pub fn target_range(&self, target: BrushTarget) -> (f32, f32) {
        self.target_range_impl(target, false, false, None, false)
    }

    pub fn mapped_target_range(&self, target: BrushTarget, tapered_diameter: bool) -> (f32, f32) {
        self.target_range_impl(target, true, tapered_diameter, None, false)
    }

    pub fn placement_range_max(&self, axis: usize, natural: bool, scatter: Option<(f32, f32)>, shift: Option<(f32, f32)>, include_down: bool) -> (f32, f32, f32) {
        let (sc_t, sh_t, base) = [(BrushTarget::ScatterAlong, BrushTarget::ShiftAlong, self.path.jitter_along), (BrushTarget::ScatterAcross, BrushTarget::ShiftAcross, self.path.jitter_across)][axis];
        let (sc_hi, base_s) = (|(lo, hi): (f32, f32)| if lo.is_finite() && hi.is_finite() { hi } else { MAX_BRUSH_SCATTER_DIAMETERS }, if base.is_finite() { base.max(0.0) } else { MAX_BRUSH_SCATTER_DIAMETERS });
        let unchanged = || sc_hi(self.target_range_impl(sc_t, natural, false, None, false));
        let (path, spread) = match scatter {
            None => (base_s, (base_s + unchanged()).clamp(0.0, MAX_BRUSH_SCATTER_DIAMETERS)),
            Some((_, hi)) if !self.scatter_by_rule(sc_t) => { let p = if include_down { base_s.max(hi) } else { hi }.clamp(0.0, MAX_BRUSH_SCATTER_DIAMETERS); (p, (p + unchanged()).clamp(0.0, MAX_BRUSH_SCATTER_DIAMETERS)) }
            Some(r) => { let rep = sc_hi(self.target_range_impl(sc_t, natural, false, Some(r), true)).clamp(0.0, MAX_BRUSH_SCATTER_DIAMETERS); (if include_down { base_s } else { 0.0 }, if include_down { (base_s + unchanged()).clamp(0.0, MAX_BRUSH_SCATTER_DIAMETERS).max(rep) } else { rep }) }
        };
        let (lo, hi) = self.target_range_impl(sh_t, natural, false, shift, false);
        (path, spread, if lo.is_finite() && hi.is_finite() { lo.abs().max(hi.abs()).min(MAX_BRUSH_SHIFT_DIAMETERS) } else { MAX_BRUSH_SHIFT_DIAMETERS })
    }

    fn target_range_impl(&self, target: BrushTarget, natural: bool, tapered_diameter: bool, initial: Option<(f32, f32)>, skip_main_start: bool) -> (f32, f32) {
        let base = match target {
            BrushTarget::Diameter => self.resolved_diameter(),
            BrushTarget::Opacity => self.opacity,
            BrushTarget::Flow => self.flow,
            BrushTarget::Hardness => self.hardness,
            BrushTarget::Spacing => self.spacing,
            BrushTarget::Aspect => self.aspect,
            BrushTarget::Rotation => self.angle_radians,
            BrushTarget::ScatterAlong
            | BrushTarget::ScatterAcross
            | BrushTarget::Hue
            | BrushTarget::Saturation
            | BrushTarget::Lightness
            | BrushTarget::SecondaryColor => 0.0,
            BrushTarget::GrainDepth => self.grain.as_ref().map_or(0.0, |grain| grain.depth),
            BrushTarget::Pull => self.wet_mix.pull,
            BrushTarget::Deposit => self.wet_mix.charge,
            BrushTarget::DeformStrength => self.deform.strength,
            BrushTarget::Count => f32::from(self.shape.count),
            BrushTarget::GrainFillGaps => self.grain.as_ref().map_or(1.0, |grain| grain.contact_fill),
            BrushTarget::GrainInteriorStreaks => self.grain.as_ref().map_or(0.0, |grain| grain.interior_streaks),
            BrushTarget::GrainEdgeSoftness => self.grain.as_ref().map_or(DEFAULT_EDGE_SOFTNESS, |grain| grain.edge_softness),
            BrushTarget::GrainTextureWidth => self.grain.as_ref().map_or(1.0, |grain| grain.texture_width),
            BrushTarget::Dilution => self.wet_mix.dilution,
            BrushTarget::ShiftAlong => self.path.shift[0],
            BrushTarget::ShiftAcross => self.path.shift[1],
        };
        let start = initial.unwrap_or((base, base));
        let natural_set = (natural && self.curve_evaluator == CurveEvaluator::NaturalTable)
            .then_some(self.natural_curves.as_deref())
            .flatten();
        let either = |a: (f32, f32), b: (f32, f32)| (a.0.min(b.0), a.1.max(b.1));
        let widened = |[range, extra]: [(f32, f32); 2], mapping: &BrushMapping| {
            let samples = if mapping.sensor == BrushSensor::Pressure
                && let Some(set) = natural_set
                && let Some(table) = ResponseChannel::for_pressure_target(target)
                    .and_then(|ch| set.table(ch))
                    .or_else(|| set.table(ResponseChannel::PressureOverall))
            {
                table.samples().to_vec()
            } else {
                mapping.heights()
            };
            let mut curve_min = f32::INFINITY;
            let mut curve_max = f32::NEG_INFINITY;
            for value in samples {
                if value.is_finite() {
                    curve_min = curve_min.min(value);
                    curve_max = curve_max.max(value);
                }
            }
            if !curve_min.is_finite() {
                return [range, extra];
            }
            let flat_taper = tapered_diameter
                && target == BrushTarget::Diameter
                && mapping.sensor == BrushSensor::Pressure
                && mapping.output_scale == 0.0
                && mapping.output_bias.is_finite()
                && mapping.output_bias > 0.0
                && mapping.combine != BrushCombine::Add;
            let contribution = if flat_taper {
                (0.0, mapping.output_bias)
            } else {
                if tapered_diameter && target == BrushTarget::Diameter && mapping.sensor == BrushSensor::Pressure {
                    curve_min = curve_min.min(0.0);
                    curve_max = curve_max.max(0.0);
                }
                let outputs = [
                    curve_min.mul_add(mapping.output_scale, mapping.output_bias),
                    curve_max.mul_add(mapping.output_scale, mapping.output_bias),
                ];
                (outputs[0].min(outputs[1]), outputs[0].max(outputs[1]))
            };
            let changed = match mapping.combine {
                BrushCombine::Replace => [contribution, (0.0, 0.0)],
                BrushCombine::Add => [range, (extra.0 + contribution.0, extra.1 + contribution.1)],
                BrushCombine::Multiply => {
                    let products = [
                        range.0 * contribution.0,
                        range.0 * contribution.1,
                        range.1 * contribution.0,
                        range.1 * contribution.1,
                    ];
                    let product = products
                        .into_iter()
                        .fold((f32::INFINITY, f32::NEG_INFINITY), |bounds, value| {
                            (bounds.0.min(value), bounds.1.max(value))
                        });
                    [product, extra]
                }
            };
            if mapping.when().is_empty() && mapping.scale().is_none() { return changed; }
            [either(changed[0], range), either(changed[1], extra)]
        };
        let over = |range, rules: &[BrushMapping], skip: bool| {
            let mut first = true;
            let [range, extra] = rules.iter().filter(|rule| rule.target == target).fold([range, (0.0, 0.0)], |acc, rule| {
                if skip && std::mem::take(&mut first) && rule.is_starting_value() { acc } else { widened(acc, rule) }
            });
            (range.0 + extra.0, range.1 + extra.1)
        };
        let every_image = over(start, &self.mappings, skip_main_start);
        self.tip_images.iter().map(|image| over(every_image, &image.rules, false)).fold(every_image, either)
    }
}

fn validate_grain(grain: &BrushGrain, maximum_depth: f32) -> Result<(), BrushError> {
    if !(0.0..=maximum_depth).contains(&grain.depth)
        || !(MIN_GRAIN_SCALE..=16.0).contains(&grain.scale)
        || !grain.rotation_radians.is_finite()
        || !(-1.0..=1.0).contains(&grain.brightness)
        || !(-1.0..=1.0).contains(&grain.contrast)
        || !(0.0..=1.0).contains(&grain.scale_with_size)
        || !(-1.0..=1.0).contains(&grain.rotate_with_stroke)
        || !(0.0..=4.0).contains(&grain.contact_fill)
        || !(0.0..=1.0).contains(&grain.interior_streaks)
        || !(0.005..=1.0).contains(&grain.edge_softness)
        || !(0.05..=16.0).contains(&grain.texture_width)
        || !(-1.0..=2.0).contains(&grain.spread_with_pressure)
        || !(0.25..=64.0).contains(&grain.repeat_length)
        || !(0.0..=4.0).contains(&grain.contact_gain)
        || !(0.0..=4.0).contains(&grain.contact_contrast)
        || !(0.0..=2.0).contains(&grain.contact_rim_relief)
        || !(0.01..=1.0).contains(&grain.contact_rim_fade)
        || !(0.0..=1.0).contains(&grain.paper_tooth)
    {
        return Err(BrushError::InvalidAdvanced);
    }
    Ok(())
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BrushError {
    InvalidBase,
    InvalidAdvanced,
    TooManyMappings,
    InvalidMapping(usize),
}

impl fmt::Display for BrushError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidBase => formatter.write_str("invalid brush base settings"),
            Self::InvalidAdvanced => formatter.write_str("invalid advanced brush settings"),
            Self::TooManyMappings => write!(
                formatter,
                "brush exceeds the limit of {MAX_BRUSH_MAPPINGS} dynamics mappings"
            ),
            Self::InvalidMapping(index) => {
                write!(formatter, "brush dynamics mapping {index} is invalid")
            }
        }
    }
}

impl std::error::Error for BrushError {}

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StrokeInkTip { pub mask: u8, pub hardness: f32, pub aspect: f32, pub angle: f32, pub scatter: [f32; 2], pub shift: [f32; 2] }

impl StrokeInkTip {
    pub const HARDNESS: u8 = 1; pub const ASPECT: u8 = 2; pub const ANGLE: u8 = 4;
    pub const SCATTER_ALONG: u8 = 8; pub const SCATTER_ACROSS: u8 = 16; pub const SHIFT_ALONG: u8 = 32; pub const SHIFT_ACROSS: u8 = 64;
    pub const PLACEMENT: u8 = Self::SCATTER_ALONG | Self::SCATTER_ACROSS | Self::SHIFT_ALONG | Self::SHIFT_ACROSS; pub const ALL: u8 = Self::HARDNESS | Self::ASPECT | Self::ANGLE | Self::PLACEMENT;
    pub const fn scatter_bit(axis: usize) -> u8 { Self::SCATTER_ALONG << axis } pub const fn shift_bit(axis: usize) -> u8 { Self::SHIFT_ALONG << axis }
    pub fn is_empty(self) -> bool { self.mask == 0 }
    pub fn has_placement(self) -> bool { self.mask & Self::PLACEMENT != 0 }
    pub fn with_hardness(hardness: f32) -> Self { Self { mask: Self::HARDNESS, hardness, ..Self::default() } }
    pub fn with_aspect(aspect: f32) -> Self { Self { mask: Self::ASPECT, aspect, ..Self::default() } }
    pub fn with_angle(angle: f32) -> Self { Self { mask: Self::ANGLE, angle, ..Self::default() } }
    pub fn with_scatter(axis: usize, v: f32) -> Self { let mut o = Self { mask: Self::scatter_bit(axis), ..Self::default() }; o.scatter[axis] = v; o }
    pub fn with_shift(axis: usize, v: f32) -> Self { let mut o = Self { mask: Self::shift_bit(axis), ..Self::default() }; o.shift[axis] = v; o }
    pub fn hardness(self) -> Option<f32> { (self.mask & Self::HARDNESS != 0).then_some(self.hardness) }
    pub fn aspect(self) -> Option<f32> { (self.mask & Self::ASPECT != 0).then_some(self.aspect) }
    pub fn angle(self) -> Option<f32> { (self.mask & Self::ANGLE != 0).then_some(self.angle) }
    pub fn scatter(self, axis: usize) -> Option<f32> { (self.mask & Self::scatter_bit(axis) != 0).then_some(self.scatter[axis]) }
    pub fn shift(self, axis: usize) -> Option<f32> { (self.mask & Self::shift_bit(axis) != 0).then_some(self.shift[axis]) }
    pub fn merge(self, o: Self) -> Self {
        let p = |b, a, c| if o.mask & b != 0 { c } else { a };
        Self { mask: self.mask | o.mask, hardness: p(Self::HARDNESS, self.hardness, o.hardness), aspect: p(Self::ASPECT, self.aspect, o.aspect), angle: p(Self::ANGLE, self.angle, o.angle),
            scatter: [0, 1].map(|i| p(Self::scatter_bit(i), self.scatter[i], o.scatter[i])), shift: [0, 1].map(|i| p(Self::shift_bit(i), self.shift[i], o.shift[i])) }
    }
    pub fn clear(self, bits: u8) -> Self {
        let (m, k) = (self.mask & !bits, |b, v| if self.mask & !bits & b != 0 { v } else { 0.0 });
        Self { mask: m, hardness: k(Self::HARDNESS, self.hardness), aspect: k(Self::ASPECT, self.aspect), angle: k(Self::ANGLE, self.angle),
            scatter: [0, 1].map(|i| k(Self::scatter_bit(i), self.scatter[i])), shift: [0, 1].map(|i| k(Self::shift_bit(i), self.shift[i])) }
    }
    pub fn normalize(self, brush: &BrushSnapshot) -> Self {
        if self.mask == 0 { return Self::default(); }
        let mut out = Self::default();
        if let Some(h) = self.hardness().filter(|h| brush.supports_live_hardness() && h.is_finite()) {
            let h = h.clamp(0.0, 1.0); if h != brush.hardness.clamp(0.0, 1.0) { out.mask |= Self::HARDNESS; out.hardness = h; }
        }
        if let Some(a) = self.aspect().filter(|a| brush.supports_live_aspect() && a.is_finite()) {
            let a = a.clamp(0.02, 50.0); if a != brush.aspect.clamp(0.02, 50.0) { out.mask |= Self::ASPECT; out.aspect = a; }
        }
        if let Some(g) = self.angle().filter(|g| brush.supports_live_angle() && g.is_finite() && *g != brush.angle_radians) { out.mask |= Self::ANGLE; out.angle = g; }
        if brush.is_stamp() {
            for i in 0..2 {
                if let Some(s) = self.scatter(i).filter(|v| v.is_finite()).map(|v| v.clamp(0.0, MAX_BRUSH_SCATTER_DIAMETERS))
                    && s != brush.displayed_scatter(i).clamp(0.0, MAX_BRUSH_SCATTER_DIAMETERS) { out.mask |= Self::scatter_bit(i); out.scatter[i] = s; }
                if let Some(s) = self.shift(i).filter(|v| v.is_finite()).map(|v| v.clamp(-MAX_BRUSH_SHIFT_DIAMETERS, MAX_BRUSH_SHIFT_DIAMETERS))
                    && s != brush.path.shift[i].clamp(-MAX_BRUSH_SHIFT_DIAMETERS, MAX_BRUSH_SHIFT_DIAMETERS) { out.mask |= Self::shift_bit(i); out.shift[i] = s; }
            }
        }
        out
    }
}

pub fn mix_angle_unwrapped(a: f32, b: f32, t: f32, period: f32) -> f32 {
    if a == b || t == 0.0 { return a; }
    a + ((b - a + period * 0.5).rem_euclid(period) - period * 0.5) * t
}

fn mix_aspect(a: f32, b: f32, t: f32) -> f32 {
    if a == b { return a; }
    let s = |x: f32| { let x = f64::from(x.clamp(0.02, 50.0)); if x < 1.0 { x - 1.0 } else { 1.0 - 1.0 / x } };
    let v = s(a) + (s(b) - s(a)) * f64::from(t);
    if v == 0.0 { 1.0 } else if v < 0.0 { (1.0 + v).clamp(0.02, 1.0) as f32 } else { (1.0 / (1.0 - v).clamp(0.02, 1.0)).clamp(1.0, 50.0) as f32 }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StrokeInk {
    pub diameter: f32, pub flow: f32, pub color: [f32; 4], pub secondary: [f32; 4],
    #[serde(skip)] pub tip: StrokeInkTip,
    #[serde(skip)] pub linked: StrokeInkTip,
}

fn mix_encoded_rgba(a: [f32; 4], b: [f32; 4], t: f32, space: color::RgbSpace) -> [f32; 4] {
    if a == b || t <= 0.0 { return a; }
    if t >= 1.0 { return b; }
    let t = f64::from(t);
    let rgb = [0, 1, 2].map(|c| {
        let (ea, eb) = (space.encode(f64::from(a[c])), space.encode(f64::from(b[c])));
        space.decode(ea + (eb - ea) * t) as f32
    });
    [rgb[0], rgb[1], rgb[2], (f64::from(a[3]) + (f64::from(b[3]) - f64::from(a[3])) * t) as f32]
}

impl StrokeInk {
    pub fn from_brush(brush: &BrushSnapshot) -> Self {
        let flow = match brush.execution {
            BrushExecution::Liquify => brush.deform.strength,
            BrushExecution::Watercolor => brush.wet_mix.amount_of_paint,
            _ => brush.flow,
        };
        Self {
            diameter: brush.resolved_diameter(), flow: flow.clamp(0.0, 1.0),
            color: brush.color_rgba_linear, secondary: brush.color_dynamics.secondary_color_rgba_linear,
            tip: StrokeInkTip::default(),
            linked: StrokeInkTip::default(),
        }
    }
    pub fn lerp_tip(a: StrokeInkTip, b: StrokeInkTip, t: f32, down_tip: [f32; 7]) -> StrokeInkTip {
        let (any, mut tip) = (a.mask | b.mask, StrokeInkTip::default());
        if any == 0 || t <= 0.0 { return a; }
        if t >= 1.0 { return b; }
        if any & StrokeInkTip::HARDNESS != 0 {
            let d = down_tip[0].clamp(0.0, 1.0);
            let (a, b) = (a.hardness().unwrap_or(d), b.hardness().unwrap_or(d));
            let h = if a == b { a } else { (a + (b - a) * t).clamp(0.0, 1.0) };
            if h != d { tip.mask |= StrokeInkTip::HARDNESS; tip.hardness = h; }
        }
        if any & StrokeInkTip::ASPECT != 0 {
            let d = down_tip[1].clamp(0.02, 50.0);
            let a = mix_aspect(a.aspect().unwrap_or(d), b.aspect().unwrap_or(d), t);
            if a != d { tip.mask |= StrokeInkTip::ASPECT; tip.aspect = a; }
        }
        if any & StrokeInkTip::ANGLE != 0 {
            let d = down_tip[2];
            let g = mix_angle_unwrapped(a.angle().unwrap_or(d), b.angle().unwrap_or(d), t, std::f32::consts::TAU);
            if g != d { tip.mask |= StrokeInkTip::ANGLE; tip.angle = g; }
        }
        if any & StrokeInkTip::PLACEMENT != 0 {
            let lin = |a: Option<f32>, b: Option<f32>, d: f32, lo: f32, hi: f32| {
                let d = d.clamp(lo, hi); let (a, b) = (a.unwrap_or(d), b.unwrap_or(d));
                let v = if a == b { a } else { (a + (b - a) * t).clamp(lo, hi) };
                (v != d).then_some(v)
            };
            for i in 0..2 {
                let (sb, hb) = (StrokeInkTip::scatter_bit(i), StrokeInkTip::shift_bit(i));
                if any & sb != 0 && let Some(v) = lin(a.scatter(i), b.scatter(i), down_tip[3 + i], 0.0, MAX_BRUSH_SCATTER_DIAMETERS) { tip.mask |= sb; tip.scatter[i] = v; }
                if any & hb != 0 && let Some(v) = lin(a.shift(i), b.shift(i), down_tip[5 + i], -MAX_BRUSH_SHIFT_DIAMETERS, MAX_BRUSH_SHIFT_DIAMETERS) { tip.mask |= hb; tip.shift[i] = v; }
            }
        }
        tip
    }
    pub fn lerp(self, other: Self, t: f32, space: color::RgbSpace, down_tip: [f32; 7]) -> Self {
        if self == other || t <= 0.0 { return self; }
        if t >= 1.0 { return other; }
        Self {
            diameter: self.diameter + (other.diameter - self.diameter) * t,
            flow: self.flow + (other.flow - self.flow) * t,
            color: mix_encoded_rgba(self.color, other.color, t, space),
            secondary: mix_encoded_rgba(self.secondary, other.secondary, t, space),
            tip: Self::lerp_tip(self.tip, other.tip, t, down_tip),
            linked: StrokeInkTip::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TimedInkChange {
    pub rest_sample: u32, pub point_count: u32, pub silence_micros: u32,
    pub ordinal: u32, pub elapsed_micros: u32, pub second: bool, pub ink: StrokeInk,
}

/// Bounded contact data for live dynamics, taper and late sensor corrections.
/// Never part of document persistence or undo history.
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub id: StrokeId,
    pub target: SourceTarget,
    pub tool: StrokeTool,
    pub brush: BrushSnapshot,
    pub points: Arc<[StrokePoint]>,
    pub pen_up: bool,
    pub taper_cuts: Arc<[u32]>,
    pub rests: Arc<[(u32, u32)]>,
    pub ink_changes: Option<Arc<[(u32, StrokeInk)]>>,
    pub timed_ink_changes: Option<Arc<[TimedInkChange]>>,
    pub bounds: Rect,
    /// Captured at contact start; replay must not use today's alpha lock.
    pub alpha_locked: bool,
    /// The pen measured barrel rotation; otherwise twist is only the view angle.
    pub barrel_twist: bool,
    /// Immutable layer-local coverage captured at stroke start, including for
    /// mask painting. Later selection edits must not change stroke replay.
    pub selection: Option<Arc<Selection>>,
    /// A retouching stroke's source, captured at stroke start.
    pub retouch: Option<Retouch>,
    /// How its dabs lay over paint, captured at contact start.
    pub blend_space: BlendSpace,
    pub paper: Option<paper::PaperBinding>,
    pub ordered_context: Option<OrderedStrokeContext>,
    pub symmetry: Option<Symmetry>,
}

impl Stroke {
    pub fn new(id: StrokeId, target: SourceTarget, tool: StrokeTool, brush: BrushSnapshot, points: impl Into<Arc<[StrokePoint]>>) -> Result<Self, DocumentError> {
        Self::new_with_ink(id, target, tool, brush, points, None)
    }

    pub fn new_with_ink(id: StrokeId, target: SourceTarget, tool: StrokeTool, brush: BrushSnapshot, points: impl Into<Arc<[StrokePoint]>>, ink_changes: Option<Arc<[(u32, StrokeInk)]>>) -> Result<Self, DocumentError> {
        Self::new_with_timed_ink(id, target, tool, brush, points, ink_changes, None)
    }

    pub fn new_with_timed_ink(
        id: StrokeId, target: SourceTarget, tool: StrokeTool, mut brush: BrushSnapshot,
        points: impl Into<Arc<[StrokePoint]>>, ink_changes: Option<Arc<[(u32, StrokeInk)]>>, timed_ink_changes: Option<Arc<[TimedInkChange]>>,
    ) -> Result<Self, DocumentError> {
        brush.validate().map_err(DocumentError::InvalidBrush)?;
        brush.prepare_motion_kernels(None);
        let mut points = points.into();
        if points.is_empty() {
            return Err(DocumentError::EmptyStroke);
        }
        if points.iter().any(|point| {
            !point.position.x.is_finite()
                || !point.position.y.is_finite()
                || !point.pressure.is_finite()
        }) {
            return Err(DocumentError::NonFiniteStroke);
        }
        if points
            .iter()
            .any(|point| !(0.0..=1.0).contains(&point.pressure))
        {
            let mut owned = points.to_vec();
            for point in &mut owned {
                point.pressure = point.pressure.clamp(0.0, 1.0);
            }
            points = owned.into();
        }
        let ink_changes = ink_changes.filter(|changes| !changes.is_empty());
        let timed_ink_changes = timed_ink_changes.filter(|changes| !changes.is_empty());
        let (real, timed) = (ink_changes.as_deref().unwrap_or(&[]), timed_ink_changes.as_deref().unwrap_or(&[]));
        let peak = real.iter().map(|&(_, i)| i.diameter).chain(timed.iter().map(|e| e.ink.diameter))
            .fold(brush.resolved_diameter(), f32::max);
        let tip_radius = |b: &BrushSnapshot, d: f32, tips: &mut dyn Iterator<Item = StrokeInkTip>| {
            let (base, base_a) = (b.resolved_diameter(), b.aspect);
            let (mut lo_a, mut hi_a, mut sc_p, mut sh_p) = (base_a, base_a, [None::<f32>; 2], [None::<f32>; 2]);
            for tip in tips {
                if let Some(a) = tip.aspect() { (lo_a, hi_a) = (lo_a.min(a), hi_a.max(a)); }
                if tip.has_placement() {
                    for k in 0..2 {
                        if let Some(s) = tip.scatter(k) { sc_p[k] = Some(sc_p[k].unwrap_or_else(|| b.displayed_scatter(k).max(0.0)).max(s)); }
                        if let Some(s) = tip.shift(k) { sh_p[k] = Some(sh_p[k].unwrap_or_else(|| b.path.shift[k].abs()).max(s.abs())); }
                    }
                }
            }
            let any_p = sc_p[0].is_some() || sc_p[1].is_some() || sh_p[0].is_some() || sh_p[1].is_some();
            if d > base || lo_a != base_a || hi_a != base_a || any_p {
                let place = any_p.then(|| [0, 1].map(|k| b.placement_range_max(k, false, sc_p[k].map(|p| (0.0, p)), sh_p[k].map(|p| (-p, p)), true)));
                let mut scratch = BrushSnapshot { diameter: d, ..b.clone() };
                let mut r = scratch.conservative_radius_with(place);
                for a in [lo_a, hi_a] { if a != base_a { scratch.aspect = a; r = r.max(scratch.conservative_radius_with(place)); } }
                r
            } else { b.conservative_radius() }
        };
        let mut radius = tip_radius(&brush, peak, &mut real.iter().map(|&(_, i)| i.tip).chain(timed.iter().filter(|e| !e.second).map(|e| e.ink.tip)));
        if let Some(second) = brush.active_second_brush().filter(|s| s.join.paints_outside_main())
            && (real.iter().any(|(_, i)| !i.linked.is_empty()) || timed.iter().any(|e| e.second && !e.ink.tip.is_empty()))
        {
            let child = if peak > brush.resolved_diameter() {
                second.resolved_brush(&BrushSnapshot { diameter: peak, ..brush.clone() })
            } else {
                second.resolved_brush(&brush)
            };
            radius = radius.max(tip_radius(&child, child.resolved_diameter(), &mut real.iter().map(|&(_, i)| i.linked).chain(timed.iter().filter(|e| e.second).map(|e| e.ink.tip))));
        }
        let mut bounds = Rect::EMPTY;
        for point in points.iter() {
            bounds.include_circle(point.position, radius);
        }
        Ok(Self {
            id,
            target,
            tool,
            brush,
            points,
            pen_up: true,
            taper_cuts: Arc::default(),
            rests: Arc::default(),
            ink_changes,
            timed_ink_changes,
            bounds,
            alpha_locked: false,
            barrel_twist: false,
            selection: None,
            retouch: None,
            blend_space: BlendSpace::Linear,
            paper: None,
            ordered_context: None,
            symmetry: None,
        })
    }

    pub fn has_ink_changes(&self) -> bool { self.ink_changes.is_some() || self.timed_ink_changes.is_some() }

    pub fn tip_variation_mask(&self) -> u16 {
        let real = self.ink_changes.as_deref().unwrap_or(&[]).iter().fold(0u16, |m, (_, i)| m | u16::from(i.tip.mask) | (u16::from(i.linked.mask) << 8));
        let timed = self.timed_ink_changes.as_deref().unwrap_or(&[]).iter().fold(0u16, |m, e| m | (u16::from(e.ink.tip.mask) << if e.second { 8 } else { 0 }));
        real | timed
    }

    pub fn last_ink(&self) -> Option<StrokeInk> {
        let real = self.ink_changes.as_deref().and_then(|c| c.last()).map(|&(idx, i)| (idx.saturating_add(1), i));
        let timed = self.timed_ink_changes.as_deref().and_then(|c| c.last()).map(|e| (e.point_count, e.ink));
        match (real, timed) {
            (Some((ri, r)), Some((ti, t))) => Some(if ti >= ri { t } else { r }),
            (Some((_, i)), None) | (None, Some((_, i))) => Some(i),
            (None, None) => None,
        }
    }

    pub fn last_ink_colors(&self) -> Option<[[f32; 4]; 2]> {
        self.last_ink().map(|i| [i.color, i.secondary])
    }
}

pub use authored::{
    Affine64, Affine64Error, Image, ImageInterpolation, ImageObject, ImageObjectHandle, VectorHandle, PaintBase, PaintBasePolicy, placed_bounds,
    MAX_NAME_BYTES, MAX_NAME_CHARS, bounded_name,
    Attachment, Artwork, ArtworkCapture, CaptureCheckpoint, Composition, CompositionHandle, CoverageHandle,
    CoverageSource, EffectApplication, EffectHandle,
    EvaluationContext, Guides, Handle, MaskUse, Occurrence, OccurrenceContent, OccurrenceDropPlan, OccurrenceDropPosition, OccurrenceHandle,
    Output, OutputHandle, PaintHandle, PaintSource, PortableId, RecordChange, SavedSelection,
    SceneIndex, SceneScope, SceneSnapshot, SceneView, SelectionHandle, SourceTarget, Stack,
    StackHandle, Store, VectorItemSelection, WorkingState,
};

enum OccurrenceValidation {
    UnchangedLayoutAndAttachments,
    Full,
}

#[derive(Clone, Debug)]
pub struct Document {
    pub artwork: Artwork,
    pub working: WorkingState,
    pub revision: Revision,
    pub owner: u64,
    pub(crate) scene_index: Arc<SceneIndex>,
    next_stroke_id: u64,
    pub(crate) memory: DocumentMemory,
}

impl PartialEq for Document {
    fn eq(&self, other: &Self) -> bool {
        self.artwork == other.artwork && self.working == other.working && self.revision == other.revision
            && self.owner == other.owner && self.scene_index == other.scene_index && self.next_stroke_id == other.next_stroke_id
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct DocumentNames {
    pub paint: Arc<str>,
    pub paper: Arc<str>,
}

impl Document {
    pub fn new(id: PortableId, width: u32, height: u32, names: DocumentNames) -> Self {
        let mut artwork = Artwork::new([width, height]).expect("valid composition extent");
        artwork.id = id;
        let paint = artwork
            .paint
            .insert(
                PortableId::random(),
                PaintSource {
                    domain: [width, height],
                    raster: Default::default(),
                    base: None,
                    operations: Default::default(),
                },
            )
            .expect("new paint store");
        let ink = artwork
            .occurrences
            .insert(
                PortableId::random(),
                Occurrence::new(OccurrenceContent::Paint(paint), names.paint),
            )
            .expect("new occurrence store");
        let fill = EffectInstance::new(bundled_effect_catalog().get(paper::PAPER_PROGRAM).unwrap().program());
        let effect = artwork.effects.insert(PortableId::random(), EffectApplication::new(fill.program, fill.values, [width, height])).expect("new effect store");
        let paper = artwork
            .occurrences
            .insert(
                PortableId::random(),
                Occurrence::new(
                    OccurrenceContent::Effect(effect),
                    names.paper,
                ),
            )
            .expect("new occurrence store");
        let stack = artwork.compositions.get(artwork.root).unwrap().result;
        artwork.stacks.get_mut(stack).unwrap().entries = vec![ink, paper];
        let mut document = Self::from_artwork(artwork).expect("new artwork is editable");
        document.working.occurrence = Some(ink);
        document.working.target = Some(SourceTarget::Paint(paint));
        document.working.layer_selection.insert(ink);
        document.working.layer_anchor = Some(ink);
        document
    }
    pub fn from_artwork(mut artwork: Artwork) -> Result<Self, DocumentError> {
        static OWNERS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let vec_handles: Vec<VectorHandle> = artwork.vectors.iter()
            .filter(|(_, _, v)| v.chunks().iter().any(|c| c.summary().newer_required))
            .map(|(h, _, _)| h)
            .collect();
        for h in vec_handles {
            let v = artwork.vectors.get(h).unwrap();
            let resolved = v.resolve_texts().map_err(|e| DocumentError::InvalidArtwork(e.into()))?;
            if !resolved.same_root(v) { *artwork.vectors.get_mut(h).unwrap() = resolved; }
        }
        let scene_index =
            Arc::new(SceneIndex::build(&artwork).map_err(DocumentError::InvalidArtwork)?);
        let owner = OWNERS
            .try_update(
                std::sync::atomic::Ordering::Relaxed,
                std::sync::atomic::Ordering::Relaxed,
                |n| n.checked_add(1),
            )
            .map_err(|_| DocumentError::InvalidLayerOperation("Document owner exhausted"))?;
        let document = Self {
            artwork,
            working: WorkingState::default(),
            revision: 0,
            owner,
            scene_index,
            next_stroke_id: 1,
            memory: DocumentMemory::default(),
        };
        document.validate_payloads()?;
        let mut roots=RootInventory::default();roots.document(&document);roots.validate_resources().map_err(DocumentError::InvalidArtwork)?;
        Ok(document)
    }
    pub fn memory(&self) -> &DocumentMemory { &self.memory }
    pub fn with_memory(mut self, memory: DocumentMemory) -> Self { self.memory = memory; self }
    pub fn composition(&self) -> &Composition {
        self.artwork
            .compositions
            .get(self.artwork.root)
            .expect("published composition")
    }
    pub fn output(&self) -> &Output { self.shared_output() }
    pub fn shared_output(&self) -> &Arc<Output> {
        self.artwork.outputs.shared(self.artwork.default_output).expect("published output")
    }
    pub fn scene(&self) -> SceneView<'_> {
        SceneView::new(&self.artwork, &self.scene_index).with_memory(Some(&self.memory)).with_owner(self.owner, self.revision)
    }
    pub fn snapshot(&self) -> Arc<SceneSnapshot> {
        self.snapshot_with_context(self.output().context.clone())
    }
    pub fn snapshot_with_context(&self, context: EvaluationContext) -> Arc<SceneSnapshot> {
        let mut snapshot = SceneSnapshot::new(
            self.artwork.clone(),
            self.scene_index.clone(),
            self.owner,
            self.revision,
            context,
        );
        snapshot.memory = Some(self.memory.capture_current());
        #[cfg_attr(target_arch="wasm32",expect(clippy::arc_with_non_send_sync,reason="Shared scene ownership includes single-threaded Wasm Liquify fields"))]
        Arc::new(snapshot)
    }
    pub fn has_animated_effects(&self) -> bool {
        self.scene().has_animated_effects()
    }
    pub fn allocate_stroke_id(&mut self) -> StrokeId {
        let id = StrokeId(self.next_stroke_id);
        self.next_stroke_id = self
            .next_stroke_id
            .checked_add(1)
            .expect("stroke identity exhausted");
        id
    }
    pub fn next_stroke_id(&self) -> StrokeId {
        StrokeId(self.next_stroke_id)
    }
    pub fn allocate_coverage_handle(&mut self) -> CoverageHandle {
        self.artwork
            .coverage
            .reserve(PortableId::random())
            .expect("coverage identity exhausted")
    }
    pub fn target_raster(&self, target: SourceTarget) -> Option<&raster::RasterRevision> {
        match target {
            SourceTarget::Paint(h) => self.artwork.paint.get(h).map(|s| &s.raster),
            SourceTarget::Coverage(h) => self.artwork.coverage.get(h).map(|s| &s.raster),
            SourceTarget::Selection(_) => None,
        }
    }
    pub fn target_raster_mut(
        &mut self,
        target: SourceTarget,
    ) -> Option<&mut raster::RasterRevision> {
        match target {
            SourceTarget::Paint(h) => self.artwork.paint.get_mut(h).map(|s| &mut s.raster),
            SourceTarget::Coverage(h) => self.artwork.coverage.get_mut(h).map(|s| &mut s.raster),
            SourceTarget::Selection(_) => None,
        }
    }
    fn added_tiles(&self, target: SourceTarget, data: &raster::RasterData) -> std::collections::HashSet<PortableId, authored::vector::IdBuild> {
        let current = self.target_raster(target).and_then(raster::RasterRevision::try_data).and_then(Result::ok);
        data.tiles.iter()
            .filter(|(key, tile)| current.as_ref().and_then(|current| current.tiles.get(key)).is_none_or(|current| !current.same_capture(tile)))
            .filter_map(|(_, tile)| tile.resource_id_if_backed()).collect()
    }
    pub(crate) fn swap_raster(&mut self, target: SourceTarget, revision: raster::RasterRevision) -> Result<Edit, DocumentError> {
        let next_revision = self.revision.checked_add(1).ok_or(DocumentError::InvalidLayerOperation("Document revision exhausted"))?;
        let raster = self.target_raster_mut(target).ok_or(DocumentError::MissingTarget(target))?;
        let inverse = Edit::SetRaster { target, revision: std::mem::replace(raster, revision) };
        self.revision = next_revision;
        Ok(inverse)
    }
    fn apply_set_raster(&mut self, target: SourceTarget, revision: raster::RasterRevision, validate_added: bool) -> Result<Edit, DocumentError> {
        let _ = self.revision.checked_add(1).ok_or(DocumentError::InvalidLayerOperation("Document revision exhausted"))?;
        if let Some(Ok(data)) = revision.try_data() {
            data.validate_index(
                self.scene().target_extent(target),
                matches!(target, SourceTarget::Coverage(_)),
                self.composition().color,
            )
            .map_err(DocumentError::InvalidArtwork)?;
            if validate_added {
                let added = self.added_tiles(target, &data);
                if !added.is_empty() {
                    let mut roots = RootInventory::default();
                    roots.document(self);
                    roots.rasters.push(&revision);
                    roots.validate_added(&added).map_err(DocumentError::InvalidArtwork)?;
                }
            }
        }
        self.swap_raster(target, revision)
    }
    pub fn apply(&mut self, edit: Edit) -> Result<Edit, DocumentError> { self.apply_inner(edit, true) }
    pub(crate) fn apply_history(&mut self, edit: Edit) -> Result<Edit, DocumentError> { self.apply_inner(edit, false) }
    fn apply_inner(&mut self, edit: Edit, protect: bool) -> Result<Edit, DocumentError> {
        let next_revision =
            self.revision
                .checked_add(1)
                .ok_or(DocumentError::InvalidLayerOperation(
                    "Document revision exhausted",
                ))?;
        if let Edit::SetRaster { target, revision } = edit {
            return self.apply_set_raster(target, revision, true);
        }
        if edit.keeps_layout_and_attachments(self) {
            edit.validate_occurrence_values(self)?;
            let inverse = self.apply_records(edit)?;
            self.revision = next_revision;
            return Ok(inverse);
        }
        if edit.presents_same_images(self) {
            edit.validate_changed_vectors(self, protect)?;
            let mut vector_handles = Vec::new();
            let mut object_handles = Vec::new();
            Self::collect_edit_handles(&edit, &mut vector_handles, &mut object_handles);
            let mut candidate = self.clone();
            let inverse = candidate.apply_records(edit)?;
            candidate.resolve_and_check_vectors(self, &vector_handles, protect)?;
            for handle in object_handles {
                candidate.artwork.objects.get(handle)
                    .ok_or(DocumentError::InvalidLayerOperation("Choose an image object"))?
                    .validate_presentation().map_err(DocumentError::InvalidArtwork)?;
            }
            if candidate.artwork.vectors.iter().any(|(_, _, v)| v.slots().iter().any(|s| matches!(s, authored::vector::Slot::TextStory(_) | authored::vector::Slot::TextResult(_)))) {
                authored::text::validate_drawing_text_budget(candidate.artwork.vectors.iter().map(|(_, _, v)| v))
                    .map_err(DocumentError::InvalidArtwork)?;
            }
            candidate.prune_vector_items(Some(self));
            candidate.revision = next_revision;
            *self = candidate;
            return Ok(inverse);
        }
        let resources=edit.requires_history_admission(self);
        edit.validate_changed_vectors(self, protect)?;
        let mut vector_handles = Vec::new();
        Self::collect_edit_handles(&edit, &mut vector_handles, &mut Vec::new());
        let mut candidate = self.clone();
        let relationships = edit.changes_relationships(self);
        let before_working = self.working.clone();
        let mut inverse = candidate.apply_records(edit)?;
        candidate.resolve_and_check_vectors(self, &vector_handles, protect)?;
        let previous_images=self.artwork.images().map_err(DocumentError::InvalidArtwork)?;
        for (id,image) in candidate.artwork.images().map_err(DocumentError::InvalidArtwork)? {
            if previous_images.get(&id).is_some_and(|previous|!previous.identity_matches(image)) {return Err(DocumentError::InvalidArtwork("Immutable image identity changed its descriptor".into()));}
        }
        if relationships {
            candidate.scene_index = Arc::new(
                SceneIndex::build(&candidate.artwork).map_err(DocumentError::InvalidArtwork)?,
            );
            candidate.validate_papers(self)?;
        }
        candidate.validate_payloads()?;
        if resources {let mut roots=RootInventory::default();roots.document(&candidate);roots.validate_resources().map_err(DocumentError::InvalidArtwork)?;}
        if inverse.contains_working()
            && let Some(h) = candidate.working.occurrence
            && candidate.scene().occurrence(h).is_none()
        {
            return Err(DocumentError::MissingOccurrence(h));
        }
        candidate.repair_working_after(Some(self))?;
        if candidate.working != before_working {
            candidate.working.generation = before_working.generation.checked_add(1).ok_or(
                DocumentError::InvalidLayerOperation("Working state generation exhausted"),
            )?;
            if !inverse.contains_working() {
                inverse = Edit::Batch(vec![inverse, Edit::Working(before_working)]);
            }
        }
        candidate.revision = next_revision;
        *self = candidate;
        Ok(inverse)
    }
    fn collect_edit_handles(edit: &Edit, vectors: &mut Vec<VectorHandle>, objects: &mut Vec<ImageObjectHandle>) {
        match edit {
            Edit::Vector(c) => if !vectors.contains(&c.handle) { vectors.push(c.handle); },
            Edit::ImageObject(c) => if !objects.contains(&c.handle) { objects.push(c.handle); },
            Edit::Batch(es) => for e in es { Self::collect_edit_handles(e, vectors, objects); },
            _ => {}
        }
    }
    fn resolve_and_check_vectors(&mut self, before: &Document, handles: &[VectorHandle], protect: bool) -> Result<(), DocumentError> {
        for &handle in handles {
            let Some(next) = self.artwork.vectors.get(handle).cloned() else { continue };
            let resolved = next.resolve_texts().map_err(|e| DocumentError::InvalidArtwork(e.into()))?;
            if protect && let Some(prev) = before.artwork.vectors.get(handle) {
                package::text_frame::validate_edited_texts(prev, &resolved)
                    .map_err(|e| DocumentError::InvalidArtwork(e.into()))?;
            }
            if !resolved.same_root(&next) {
                *self.artwork.vectors.get_mut(handle).unwrap() = resolved;
            }
        }
        Ok(())
    }
    fn apply_records(&mut self, edit: Edit) -> Result<Edit, DocumentError> {
        macro_rules! change {
            ($store:ident,$variant:ident,$change:expr) => {{
                let c = $change;
                let value = self
                    .artwork
                    .$store
                    .change(c.handle, c.id, c.value)
                    .map_err(DocumentError::InvalidLayerOperation)?;
                Edit::$variant(RecordChange {
                    handle: c.handle,
                    id: c.id,
                    value,
                })
            }};
        }
        Ok(match edit {
            Edit::Composition(c) => change!(compositions, Composition, c),
            Edit::Stack(c) => change!(stacks, Stack, c),
            Edit::Occurrence(c) => change!(occurrences, Occurrence, c),
            Edit::Paint(c) => change!(paint, Paint, c),
            Edit::ImageObject(c) => change!(objects, ImageObject, c),
            Edit::Vector(c) => change!(vectors, Vector, c),
            Edit::Coverage(c) => change!(coverage, Coverage, c),
            Edit::Effect(c) => change!(effects, Effect, c),
            Edit::SavedSelection(c) => change!(selections, SavedSelection, c),
            Edit::Guides(c) => change!(guides, Guides, c),
            Edit::Output(c) => change!(outputs, Output, c),
            Edit::ImportReport(c) => change!(import_reports, ImportReport, c),
            Edit::ImportNote(c) => change!(import_notes, ImportNote, c),
            Edit::Working(w) => Edit::Working(std::mem::replace(&mut self.working, w)),
            Edit::SetRaster { target, revision } => {
                let raster = self
                    .target_raster_mut(target)
                    .ok_or(DocumentError::MissingTarget(target))?;
                Edit::SetRaster {
                    target,
                    revision: std::mem::replace(raster, revision),
                }
            }
            Edit::Batch(edits) => {
                let mut inverses = Vec::with_capacity(edits.len());
                for edit in edits {
                    inverses.push(self.apply_records(edit)?);
                }
                inverses.reverse();
                Edit::Batch(inverses)
            }
        })
    }
    pub fn effective_visibility(&self,id:OccurrenceHandle)->bool {
        let Some(occurrence)=self.artwork.occurrences.get(id)else{return false;};
        if matches!(occurrence.content,OccurrenceContent::Selection(_)) {
            self.working.selection_overlays.visibility.get(&id).copied().unwrap_or(occurrence.visible)
        }else{occurrence.visible}
    }
    fn prune_vector_items(&mut self, before: Option<&Self>) {
        let Some(selection) = &self.working.vector_items else { return };
        let unchanged = before.is_some_and(|before| before.working.vector_items.as_ref().is_some_and(|previous| previous.layer == selection.layer && Arc::ptr_eq(&previous.items, &selection.items))
            && before.scene().vector_layer(selection.layer).zip(self.scene().vector_layer(selection.layer)).is_some_and(|(a, b)| a.same_root(b)));
        if unchanged { return; }
        let present = self.scene().vector_layer(selection.layer).map(|object| object.present(&selection.items));
        self.working.vector_items = match present {
            Some(items) if items.len() == selection.items.len() => return,
            Some(items) if !items.is_empty() => Some(authored::VectorItemSelection { layer: selection.layer, items: Arc::new(items) }),
            _ => None,
        };
    }
    fn repair_working(&mut self) -> Result<(), DocumentError> { self.repair_working_after(None) }
    fn repair_working_after(&mut self, before: Option<&Self>) -> Result<(), DocumentError> {
        if let Some(selection) = &self.working.selection {
            selection.validate()?;
        }
        let scene = self.scene();
        let occurrence = self
            .working
            .occurrence
            .filter(|h| scene.order().contains(h));
        let occurrence =
            if self.working.occurrence.is_none() {
                None
            } else {
                occurrence
                    .or_else(|| {
                        scene.order().iter().copied().find(|h| {
                            matches!(scene.source_target(*h), Some(SourceTarget::Paint(_)))
                        })
                    })
                    .or_else(|| scene.order().first().copied())
            };
        let target = match (occurrence, self.working.target) {
            (Some(h), Some(SourceTarget::Coverage(c)))
                if scene.mask(h).is_some_and(|(m, _)| m.source == c) =>
            {
                Some(SourceTarget::Coverage(c))
            }
            (Some(h), _) => scene.source_target(h),
            _ => None,
        };
        let inspect = self.working.inspect_mask.filter(|h| {
            Some(*h) == occurrence
                && scene.mask(*h).is_some()
                && matches!(target, Some(SourceTarget::Coverage(_)))
        });
        self.working.occurrence = occurrence;
        self.working.target = target;
        self.working.inspect_mask = inspect;
        self.working.layer_selection.retain(|h| self.artwork.occurrences.get(*h).is_some());
        self.prune_vector_items(before);
        self.working.layer_anchor = self.working.layer_anchor.filter(|h| self.artwork.occurrences.get(*h).is_some());
        if let Some(visibility) = &mut self.working.solo_visibility {
            visibility.retain(|h, _| self.artwork.occurrences.get(*h).is_some());
        }
        self.working.selection_overlays.visibility.retain(|h,_|self.artwork.occurrences.get(*h).is_some_and(|o|matches!(o.content,OccurrenceContent::Selection(_))));
        self.working.selection_overlays.properties.retain(|h,_|self.artwork.selections.get(*h).is_some());
        for properties in self.working.selection_overlays.properties.values() { properties.validate()?; }
        Ok(())
    }
    fn validate_occurrence(
        &self,
        h: OccurrenceHandle,
        o: &Occurrence,
        scope: OccurrenceValidation,
    ) -> Result<(), DocumentError> {
        let invalid = DocumentError::InvalidLayerOperation;
        if !o.opacity.is_finite() || !(0.0..=1.).contains(&o.opacity) || o.name.len() > MAX_NAME_BYTES {
            return Err(invalid("Invalid occurrence value"));
        }
        if o.alpha_locked && !matches!(o.content, OccurrenceContent::Paint(_)) {
            return Err(invalid("Only paint layers lock transparency"));
        }
        if o.pixels_locked && !matches!(o.content, OccurrenceContent::Paint(_)) {
            return Err(invalid("Only paint layers lock pixels"));
        }
        if o.position_locked && !o.positioned() {
            return Err(invalid("Only positioned layers lock position"));
        }
        if let Some(reduction) = o.color_reduction {
            if !matches!(o.content, OccurrenceContent::Paint(_)) { return Err(invalid("Only paint layers have a color mode")); }
            reduction.validate().map_err(invalid)?;
        }
        if o.blend == LayerBlend::PassThrough && !matches!(o.content, OccurrenceContent::Stack(_)) {
            return Err(invalid("Only groups can use Pass Through"));
        }
        if let OccurrenceContent::Selection(_) = o.content
            && (o.mask.is_some()
                || o.attachment != Attachment::None
                || o.alpha_locked
                || o.blend != LayerBlend::Normal
                || o.opacity != 1.
                || !o.visible
                || o.reference)
        {
            return Err(invalid("Selection Layers cannot contain artwork"));
        }
        let OccurrenceValidation::Full = scope else {
            return Ok(());
        };
        if !o.positioned() && o.offset != [0; 2] {
            return Err(invalid("Effects and selections have no layer offset"));
        }
        if !offsets::admitted(o.offset)
            || !offsets::admitted(self.scene().layer_origin(Some(h)))
            || o.mask.as_ref().is_some_and(|mask| {
                !offsets::admitted(mask.offset)
                    || !self.scene().mask_origin(h).is_some_and(offsets::admitted)
            })
        {
            return Err(invalid("A layer offset exceeds the editor's range"));
        }
        if o.attachment != Attachment::None && self.scene().attachment_target(h).is_none() {
            return Err(invalid("An attachment needs a target in its stack"));
        }
        if o.passes_through()
            && (o.attachment != Attachment::None
                || !self.scene().attached_effects(h).is_empty()
                || self
                    .scene()
                    .order()
                    .iter()
                    .any(|other| self.scene().clipping_base(*other) == Some(h)))
        {
            return Err(invalid("Release attachments before switching to Pass Through"));
        }
        if let Some(mask) = &o.mask {
            self.artwork
                .coverage
                .get(mask.source)
                .ok_or(DocumentError::MissingTarget(SourceTarget::Coverage(
                    mask.source,
                )))?;
        }
        Ok(())
    }
    fn validate_payloads(&self) -> Result<(), DocumentError> {
        let invalid = DocumentError::InvalidLayerOperation;
        let extent = |size: [u32; 2]| {
            if size.contains(&0) || size.iter().any(|n| *n > MAX_EXTENT) {
                Err(invalid("Invalid source extent"))
            } else {
                Ok(())
            }
        };
        for (_, _, c) in self.artwork.compositions.iter() {
            extent(c.size)?;
            if c.blend == BlendSpace::Perceptual
                && let Some(reason) = BlendSpace::unavailable_reason(c.color.depth)
            {
                return Err(invalid(reason));
            }
            if let Some(r) = c.resolution {
                r.validate().map_err(DocumentError::InvalidArtwork)?;
            }
        }
        self.artwork
            .metadata
            .validate()
            .map_err(DocumentError::InvalidArtwork)?;
        self.artwork.images().map_err(DocumentError::InvalidArtwork)?;
        let mut roots=RootInventory::default();roots.artwork(&self.artwork);
        if roots.resource_ids().into_iter().any(|id|self.scene_index.has_authored_id(id)) {return Err(DocumentError::InvalidArtwork("Object and resource identities overlap".into()));}
        let color = self.composition().color;
        for (_, _, s) in self.artwork.paint.iter() {
            extent(s.domain)?;
            if let Some(base) = &s.base {base.validate(s.domain,color).map_err(DocumentError::InvalidArtwork)?;}
            if let Some(Ok(data)) = s.raster.try_data() {
                data.validate_index(s.domain, false, color)
                    .map_err(DocumentError::InvalidArtwork)?;
            }
            for operation in s.operations.iter() {
                operation.validate(s.domain)?;
            }
        }
        for (_,_,object) in self.artwork.objects.iter() {object.validate().map_err(DocumentError::InvalidArtwork)?;}
        for (_,_,object) in self.artwork.vectors.iter() {object.validate().map_err(|e|DocumentError::InvalidArtwork(e.into()))?;}
        authored::text::validate_drawing_text_budget(self.artwork.vectors.iter().map(|(_, _, v)| v))
            .map_err(DocumentError::InvalidArtwork)?;
        for (_, _, s) in self.artwork.coverage.iter() {
            extent(s.domain)?;
            s.validate()?;
            if !s.default_coverage.is_finite() || !(0.0..=1.).contains(&s.default_coverage) {
                return Err(invalid("Invalid default coverage"));
            }
            if let Some(Ok(data)) = s.raster.try_data() {
                data.validate_index(s.domain, true, color)
                    .map_err(DocumentError::InvalidArtwork)?;
            }
            for operation in s.operations.iter() {
                operation.validate(s.domain)?;
            }
        }
        for (h, _, o) in self.artwork.occurrences.iter() {
            self.validate_occurrence(h, o, OccurrenceValidation::Full)?;
        }
        for (_, _, e) in self.artwork.effects.iter() {
            e.validate().map_err(invalid)?;
        }
        for (_, _, s) in self.artwork.selections.iter() {
            s.selection.validate()?;
        }
        crate::rulers::validate_rulers(self.artwork.guides.iter().flat_map(|(_, _, g)| &g.rulers))?;
        for (_, _, o) in self.artwork.outputs.iter() {
            o.sdr
                .validate()
                .map_err(|_| invalid("Invalid SDR rendition"))?;
            if !o.context.elapsed.is_finite()
                || o.context
                    .phases
                    .iter()
                    .any(|(h, p)| self.artwork.effects.get(*h).is_none() || !p.is_finite())
            {
                return Err(invalid("Invalid output context"));
            }
            if let Some(p) = &o.proof {
                p.validate().map_err(|_| invalid("Invalid proof recipe"))?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    Composition(RecordChange<Composition>),
    Stack(RecordChange<Stack>),
    Occurrence(RecordChange<Occurrence>),
    Paint(RecordChange<PaintSource>),
    ImageObject(RecordChange<ImageObject>),
    Vector(RecordChange<authored::vector::VectorObject>),
    Coverage(RecordChange<CoverageSource>),
    Effect(RecordChange<EffectApplication>),
    SavedSelection(RecordChange<SavedSelection>),
    Guides(RecordChange<Guides>),
    Output(RecordChange<Output>),
    ImportReport(RecordChange<authored::ImportReportRecord>),
    ImportNote(RecordChange<authored::ImportNoteRecord>),
    Working(WorkingState),
    Batch(Vec<Edit>),
    SetRaster {
        target: SourceTarget,
        revision: raster::RasterRevision,
    },
}
impl Edit {
    pub fn resulting_color(&self, current: color::DocumentColor) -> color::DocumentColor {
        match self {
            Self::Composition(c) => c.value.as_ref().map_or(current, |v| v.color),
            Self::Batch(es) => es.iter().fold(current, |c, e| e.resulting_color(c)),
            _ => current,
        }
    }
    pub fn view_origin_shift(&self, current: [i64; 2]) -> Option<[i64; 2]> {
        offsets::checked_sub(self.resulting_view_origin(current), current).filter(|shift| *shift != [0; 2])
    }
    fn resulting_view_origin(&self, current: [i64; 2]) -> [i64; 2] {
        match self {
            Self::Working(working) => working.view_origin,
            Self::Batch(es) => es.iter().fold(current, |origin, e| e.resulting_view_origin(origin)),
            _ => current,
        }
    }
    pub fn only_raster_updates(&self) -> bool {
        match self {
            Self::SetRaster { .. } => true,
            Self::Batch(es) => !es.is_empty() && es.iter().all(Self::only_raster_updates),
            _ => false,
        }
    }
    pub fn single_raster_target(&self) -> Option<SourceTarget> {
        match self {
            Self::SetRaster { target, .. } => Some(*target),
            Self::Batch(es) if es.len() == 1 => es[0].single_raster_target(),
            _ => None,
        }
    }
    fn changes_project(&self) -> bool {
        match self {
            Self::Working(_) => false,
            Self::Batch(es) => es.iter().any(Self::changes_project),
            _ => true,
        }
    }
    pub fn changes_image(&self,document:&Document)->bool {
        match self {
            Self::Guides(_)|Self::Output(_)|Self::SavedSelection(_)|Self::ImportReport(_)|Self::ImportNote(_)=>false,
            Self::Working(w)=>w.inspect_mask!=document.working.inspect_mask,
            Self::Composition(c)=>c.value.as_ref().zip(document.artwork.compositions.get(c.handle)).is_none_or(|(a,b)|a.size!=b.size||a.color!=b.color||a.blend!=b.blend||a.result!=b.result),
            Self::Occurrence(c)=>c.value.as_ref().zip(document.artwork.occurrences.get(c.handle)).is_none_or(|(a,b)|a.content!=b.content||a.visible!=b.visible||a.opacity!=b.opacity||a.blend!=b.blend||a.color_reduction!=b.color_reduction||a.attachment!=b.attachment||a.offset!=b.offset||a.mask!=b.mask),
            Self::Effect(c)=>c.value.as_ref().zip(document.artwork.effects.get(c.handle)).is_none_or(|(a,b)|!paper::same_composite(b,a)),
            Self::Batch(es)=>{
                let mut current=document.clone();
                for edit in es {
                    if edit.changes_image(&current) || current.apply_records(edit.clone()).is_err() {return true;}
                }
                false
            },
            _=>true,
        }
    }
    fn contains_working(&self) -> bool {
        match self {
            Self::Working(_) => true,
            Self::Batch(es) => es.iter().any(Self::contains_working),
            _ => false,
        }
    }
    fn navigation(&self, document: &Document) -> bool {
        match self {
            Self::Working(w) => w.selection == document.working.selection && w.solo_visibility == document.working.solo_visibility,
            Self::Batch(es) => !es.is_empty() && es.iter().all(|e| e.navigation(document)),
            _ => false,
        }
    }
    fn changes_relationships(&self, document: &Document) -> bool {
        match self {
            Self::Stack(_) => true,
            Self::Composition(c) => c
                .value
                .as_ref()
                .zip(document.artwork.compositions.get(c.handle))
                .is_none_or(|(a, b)| a.result != b.result),
            Self::Occurrence(c) => c
                .value
                .as_ref()
                .zip(document.artwork.occurrences.get(c.handle))
                .is_none_or(|(a, b)| {
                    a.content != b.content
                        || a.attachment != b.attachment
                        || a.passes_through() != b.passes_through()
                        || a.mask.as_ref().map(|m| m.source) != b.mask.as_ref().map(|m| m.source)
                }),
            Self::Paint(c) => c.value.is_none() || document.artwork.paint.get(c.handle).is_none() || c.value.as_ref().and_then(|s|s.base.as_ref().map(|b|b.image.id()))!=document.artwork.paint.get(c.handle).and_then(|s|s.base.as_ref().map(|b|b.image.id())),
            Self::ImageObject(c)=>c.value.as_ref().zip(document.artwork.objects.get(c.handle)).is_none_or(|(a,b)|a.image.id()!=b.image.id()),
            Self::Vector(c)=>c.value.is_none() || document.artwork.vectors.get(c.handle).is_none(),
            Self::Coverage(c) => {
                c.value.is_none() || document.artwork.coverage.get(c.handle).is_none()
            }
            Self::Effect(c) => c
                .value
                .as_ref()
                .zip(document.artwork.effects.get(c.handle))
                .is_none_or(|(a, b)| a.program.kind != b.program.kind || paper::is_paper(&a.program) != paper::is_paper(&b.program)),
            Self::SavedSelection(c) => {
                c.value.is_none() || document.artwork.selections.get(c.handle).is_none()
            }
            Self::Guides(c) => c.value.is_none() || document.artwork.guides.get(c.handle).is_none(),
            Self::ImportReport(c) => c.value.is_none() || document.artwork.import_reports.get(c.handle).is_none(),
            Self::ImportNote(c) => c.value.is_none() || document.artwork.import_notes.get(c.handle).is_none(),
            Self::Output(c) => c
                .value
                .as_ref()
                .zip(document.artwork.outputs.get(c.handle))
                .is_none_or(|(a, b)| a.composition != b.composition),
            Self::Batch(es) => es.iter().any(|e| e.changes_relationships(document)),
            _ => false,
        }
    }
    fn keeps_layout_and_attachments(&self, document: &Document) -> bool {
        match self {
            Self::Occurrence(c) => document.artwork.occurrences.id(c.handle) == Some(c.id)
                && c.value.as_ref().zip(document.artwork.occurrences.get(c.handle)).is_some_and(|(next, current)| {
                    next.content == current.content
                        && next.attachment == current.attachment
                        && next.passes_through() == current.passes_through()
                        && next.mask == current.mask
                        && next.offset == current.offset
                }),
            Self::Batch(edits) => !edits.is_empty() && edits.iter().all(|edit| edit.keeps_layout_and_attachments(document)),
            _ => false,
        }
    }
    fn validate_occurrence_values(&self, document: &Document) -> Result<(), DocumentError> {
        match self {
            Self::Occurrence(RecordChange { handle, value: Some(next), .. }) =>
                document.validate_occurrence(*handle, next, OccurrenceValidation::UnchangedLayoutAndAttachments),
            Self::Batch(edits) => edits.iter().try_for_each(|edit| edit.validate_occurrence_values(document)),
            _ => Ok(()),
        }
    }
    fn presents_same_images(&self, document: &Document) -> bool {
        match self {
            Self::ImageObject(c) => c.value.as_ref().zip(document.artwork.objects.get(c.handle)).is_some_and(|(next, current)| next.same_image(current)),
            Self::Vector(c) => c.value.as_ref().zip(document.artwork.vectors.get(c.handle))
                .is_some_and(|(next, current)| next.same_fallback_image(current) && (next.shares_slots(current) || (next.slots().is_empty() && current.slots().is_empty()))),
            Self::Batch(edits) => !edits.is_empty() && edits.iter().all(|edit| matches!(edit, Self::ImageObject(_) | Self::Vector(_)) && edit.presents_same_images(document)),
            _ => false,
        }
    }
    fn validate_changed_vectors(&self, before: &Document, protect: bool) -> Result<(), DocumentError> {
        match self {
            Self::Vector(c) => match (&c.value, before.artwork.vectors.get(c.handle)) {
                (Some(next), Some(current)) => next.validate_changed_with(current, protect).map_err(|e| DocumentError::InvalidArtwork(e.message().into())),
                (Some(next), None) => next.validate().map_err(|e| DocumentError::InvalidArtwork(e.into())),
                _ => Ok(()),
            },
            Self::Batch(edits) => edits.iter().try_for_each(|edit| edit.validate_changed_vectors(before, protect)),
            _ => Ok(()),
        }
    }
    fn requires_history_admission(&self, document: &Document) -> bool {
        if self.presents_same_images(document) { return false; }
        macro_rules! previous {
            ($store:ident,$variant:ident,$change:expr) => {{
                let c=$change;
                Edit::$variant(RecordChange {handle:c.handle,id:c.id,value:document.artwork.$store.get(c.handle).cloned()})
            }};
        }
        let previous=match self {
            Self::SetRaster {revision,..}=>return revision.try_data().is_some_and(|data|data.is_ok_and(|data|data.tiles.values().any(|tile|tile.try_backing().is_some_and(|tile|tile.is_ok())))),
            Self::Batch(edits)=>{
                let mut candidate=document.clone();
                for edit in edits {
                    if edit.requires_history_admission(&candidate){return true;}
                    if candidate.apply_records(edit.clone()).is_err(){return true;}
                }
                return false;
            },
            Self::Paint(c)=>previous!(paint,Paint,c),
            Self::ImageObject(c)=>previous!(objects,ImageObject,c),
            Self::Vector(c)=>previous!(vectors,Vector,c),
            Self::Coverage(c)=>previous!(coverage,Coverage,c),
            Self::Effect(c)=>previous!(effects,Effect,c),
            Self::Occurrence(c)=>previous!(occurrences,Occurrence,c),
            Self::SavedSelection(c)=>previous!(selections,SavedSelection,c),
            Self::Output(c)=>previous!(outputs,Output,c),
            Self::Working(_)=>Self::Working(document.working.clone()),
            Self::Composition(_)|Self::Stack(_)|Self::Guides(_)|Self::ImportReport(_)|Self::ImportNote(_)=>return false,
        };
        let mut before=RootInventory::default();previous.roots(&mut before);
        let mut after=RootInventory::default();self.roots(&mut after);
        !before.same_ownership(&after)
    }
    fn has_assets(&self) -> bool {
        match self {
            Self::Composition(_) | Self::Stack(_) | Self::Guides(_) | Self::Occurrence(_) | Self::ImportReport(_) | Self::ImportNote(_) => false,
            Self::Working(w) => w.selection.is_some(),
            Self::Batch(es) => es.iter().any(Self::has_assets),
            _ => true,
        }
    }
    pub(crate) fn roots<'a>(&'a self, out: &mut RootInventory<'a>) {
        match self {
            Self::Composition(c)=>out.record_ids.push(c.id),
            Self::Stack(c)=>out.record_ids.push(c.id),
            Self::Guides(c)=>out.record_ids.push(c.id),
            Self::ImportReport(c)=>out.record_ids.push(c.id),
            Self::ImportNote(c)=>out.record_ids.push(c.id),
            Self::Paint(c) => {
                out.record_ids.push(c.id);
                if let Some(s) = &c.value {
                    out.paint(s);
                }
            }
            Self::ImageObject(c)=> {out.record_ids.push(c.id);if let Some(object)=&c.value {out.image_object(object);}},
            Self::Vector(c)=> {out.record_ids.push(c.id);if let Some(object)=&c.value {out.vector_object(object);}},
            Self::Coverage(c) => {
                out.record_ids.push(c.id);
                if let Some(s) = &c.value {
                    out.coverage(s);
                }
            }
            Self::Effect(c) => {
                out.record_ids.push(c.id);
                if let Some(e) = &c.value {
                    out.values(&e.values);
                    out.program(&e.program);
                }
            }
            Self::Occurrence(c) => out.record_ids.push(c.id),
            Self::SavedSelection(c) => {
                out.record_ids.push(c.id);
                if let Some(s) = &c.value {
                    out.selections.push(&s.selection);
                }
            }
            Self::Working(w) => out.selections.extend(w.selection.iter()),
            Self::SetRaster { revision, .. } => out.rasters.push(revision),
            Self::Output(c) => {
                out.record_ids.push(c.id);
                if let Some(o) = &c.value {
                    out.proof(o.proof.as_ref());
                }
            }
            Self::Batch(es) => {
                for e in es {
                    e.roots(out);
                }
            }
        }
    }
    pub fn raster_roots<'a>(&'a self, out: &mut Vec<&'a raster::RasterRevision>) {
        let mut roots = RootInventory::default();
        self.roots(&mut roots);
        out.extend(roots.rasters);
    }


}

#[derive(Default)]
pub(crate) struct RootInventory<'a> {
    record_ids:Vec<PortableId>,
    indices:Vec<&'a SceneIndex>,
    pub rasters: Vec<&'a raster::RasterRevision>,
    pub images:Vec<&'a Image>,
    pub sources: Vec<&'a Arc<color::source::SourceImage>>,
    pub metadata:Vec<&'a PhotoMetadata>,
    pub selections: Vec<&'a Selection>,
    pub vectors: Vec<&'a authored::vector::VectorObject>,
    pub preserved_vectors: Vec<&'a authored::PreservedVector>,
    pub resources: Vec<&'a Arc<Lut3d>>,
    pub meshes: Vec<&'a Arc<MeshMap>>,
    pub profiles: Vec<&'a color::ColorProfile>,
    pub programs: Vec<&'a Arc<EffectProgram>>,
    pub extensions: Vec<&'a Arc<authored::Extensions>>,
    operations: Vec<&'a Arc<Vec<RasterOperation>>>,
    authored_only: bool,
}
pub(crate) struct CollectedResources<'a> {
    pub resources: package::resources::ResourceInventory,
    pub chunks: BTreeMap<PortableId, &'a authored::Resource<authored::vector::VectorChunk>>,
    pub opaque: BTreeMap<PortableId, &'a Arc<authored::OpaqueResource>>,
    pub images: BTreeMap<PortableId, &'a Image>,
}

impl<'a> RootInventory<'a> {
    fn has_authored_id(&self,id:PortableId)->bool {self.record_ids.contains(&id) || self.images.iter().any(|image|image.id()==id) || self.indices.iter().any(|index|index.has_authored_id(id))}
    fn resource_ids(&self)->std::collections::HashSet<PortableId, authored::vector::IdBuild> {
        let mut ids=std::collections::HashSet::<PortableId, authored::vector::IdBuild>::default();
        let mut profile=|profile:&color::ColorProfile| {if let color::ColorProfile::Icc(resource)=profile {ids.insert(resource.id());}};
        for source in &self.sources {profile(&source.interpretation.profile);}
        for value in &self.profiles {profile(value);}
        for metadata in &self.metadata {ids.extend(metadata.blocks().into_iter().flatten().map(authored::Resource::id));}
        for source in &self.sources {ids.extend(source.tiles.values().map(|tile|tile.resource_id()));}
        let mut seen_rasters = std::collections::HashSet::<u64, authored::vector::IdBuild>::default();
        let mut seen_tiles = std::collections::HashSet::<u64, authored::vector::IdBuild>::default();
        for raster in &self.rasters {
            if !seen_rasters.insert(raster.identity()) {continue;}
            if let Some(Ok(data))=raster.try_data() {
                for tile in data.tiles.values() {
                    if seen_tiles.insert(tile.identity()) && let Some(id) = tile.resource_id_if_backed() { ids.insert(id); }
                }
            }
        }
        ids.extend(self.resources.iter().filter_map(|lut|lut.resource().map(|resource|resource.id())));
        for program in &self.programs {
            if bundled_effect_catalog().get(&program.id).is_some_and(|builtin|*program==&builtin.program()) {continue;}
            for shader in std::iter::once(&program.wgsl).chain(program.lookups.iter().map(|lookup|&lookup.wgsl)) {
                if let Ok(sources)=shader.sources() {ids.extend(sources.iter().map(authored::Resource::id));}
            }
        }
        for selection in &self.selections {
            if let SelectionShape::Pixels(pixels)=&selection.shape {ids.extend(pixels.transfer_chunk_ids());}
        }
        for extension in &self.extensions {ids.extend(extension.resources.keys().copied());}
        for object in &self.vectors {
            if object.needs_fallback() && let Some(anchor) = object.anchor_resource() { ids.insert(anchor.id()); }
            ids.extend(object.chunks().iter().map(authored::Resource::id));
            for slot in object.slots().iter() {
                match slot {
                    authored::vector::Slot::Resource(resource) => { ids.insert(resource.id); }
                    authored::vector::Slot::TextStory(bytes) | authored::vector::Slot::TextResult(bytes) => { ids.insert(bytes.id()); }
                    authored::vector::Slot::Image(_) => {}
                }
            }
        }
        for preserved in &self.preserved_vectors {
            ids.extend(preserved.0.iter().map(|(_, bytes)| bytes.id()));
            for slot in preserved.1.iter() {
                match slot {
                    authored::vector::Slot::Resource(resource) => { ids.insert(resource.id); }
                    authored::vector::Slot::TextStory(bytes) | authored::vector::Slot::TextResult(bytes) => { ids.insert(bytes.id()); }
                    authored::vector::Slot::Image(_) => {}
                }
            }
        }
        ids
    }
    pub(crate) fn validate_resources(&self)->Result<(),String> {
        self.collect_resources_matching(None,true).map(|_| ())
    }
    fn validate_added(&self,added:&std::collections::HashSet<PortableId, authored::vector::IdBuild>)->Result<(),String> {
        self.collect_resources_matching(Some(added),false)?;
        if added.iter().any(|id|self.has_authored_id(*id)) {return Err("Object and resource identities overlap".into());}
        Ok(())
    }
    pub(crate) fn collect_resources(&self)->Result<CollectedResources<'a>,String> {
        self.collect_resources_matching(None,true)
    }
    pub(crate) fn collect_resources_matching(&self, filter: Option<&std::collections::HashSet<PortableId, authored::vector::IdBuild>>, describe_tiles: bool)->Result<CollectedResources<'a>,String> {
        use package::{effect_records::ResourceWriter, resources::ResourceEntry};
        let keep = |id: PortableId| filter.is_none_or(|w| w.contains(&id));
        let mut resources=package::resources::ResourceInventory::default();
        let mut tiles=Vec::new();
        let mut sources=BTreeSet::new();let mut rasters=BTreeSet::new();let mut programs=BTreeSet::new();
        let mut seen_tiles=std::collections::HashSet::<u64, authored::vector::IdBuild>::default();
        for source in &self.sources {
            if !sources.insert(Arc::as_ptr(source) as usize) {continue;}
            for tile in source.tiles.values() {if keep(tile.resource_id()) {tiles.push(tile.clone());}}
            if let color::ColorProfile::Icc(p) = &source.interpretation.profile && keep(p.id()) {resources.profile(&source.interpretation.profile)?;}
        }
        for raster in &self.rasters {
            if !rasters.insert(raster.identity()) {continue;}
            if let Some(Ok(data))=raster.try_data() {
                for tile in data.tiles.values() {
                    if !seen_tiles.insert(tile.identity()) {continue;}
                    if let Some(Ok(blob))=tile.try_backing_if(keep) {tiles.push(blob);}
                }
            }
        }
        for profile in &self.profiles {
            if let color::ColorProfile::Icc(p) = profile && keep(p.id()) {resources.profile(profile)?;}
        }
        for metadata in &self.metadata {
            for (kind,value) in ["exif","xmp","iptc"].into_iter().zip(metadata.blocks()) {
                if let Some(value)=value && keep(value.id()) {resources.bytes("capy.photo-metadata/1",value,serde_json::json!({"kind":kind}))?;}
            }
        }
        for lut in &self.resources {if lut.resource().is_some_and(|r| keep(r.id())) {resources.lut(lut)?;}}
        for program in &self.programs {
            if !programs.insert(Arc::as_ptr(program) as usize) {continue;}
            if bundled_effect_catalog().get(&program.id).is_some_and(|builtin|*program==&builtin.program()) {continue;}
            for shader in std::iter::once(&program.wgsl).chain(program.lookups.iter().map(|lookup|&lookup.wgsl)) {
                for source in shader.sources()? {if keep(source.id()) {resources.code(source)?;}}
            }
        }
        for selection in &self.selections {
            if let SelectionShape::Pixels(pixels)=&selection.shape
                && filter.is_none_or(|w| pixels.transfer_chunk_ids_if_ready().is_some_and(|ids| ids.iter().any(|id| w.contains(id))))
            {
                resources.selection_pixels(pixels)?;
            }
        }
        let mut chunks = BTreeMap::<PortableId, &authored::Resource<authored::vector::VectorChunk>>::new();
        for object in &self.vectors {
            if object.needs_fallback() && let Some(anchor) = object.anchor_resource() && keep(anchor.id()) {
                resources.vector_bytes(anchor, serde_json::json!({"records": 1}))?;
            }
            for chunk in object.chunks() {
                let id = chunk.id();
                if !keep(id) { continue; }
                if let Some(previous) = chunks.insert(id, chunk) && !previous.same_owner(chunk) {
                    if **previous != **chunk { return Err("Conflicting immutable vector chunk identity".into()); }
                    if previous.wire_bytes_if_ready(id).is_some() || chunk.wire_bytes_if_ready(id).is_some() {
                        package::resources::Payload::Bytes(previous.wire_bytes(id))
                            .reconcile(&package::resources::Payload::Bytes(chunk.wire_bytes(id)), false)?;
                    }
                }
            }
        }
        for preserved in &self.preserved_vectors {
            for (descriptor, bytes) in preserved.0.iter() {
                if keep(bytes.id()) { resources.vector_bytes(bytes, descriptor.clone())?; }
            }
        }
        for slot in self.vectors.iter().flat_map(|v| v.slots().iter()).chain(self.preserved_vectors.iter().flat_map(|p| p.1.iter())) {
            match slot {
                authored::vector::Slot::TextStory(bytes) if keep(bytes.id()) => resources.admit(ResourceEntry::raw("capy.text-story/1", bytes, serde_json::json!({})))?,
                authored::vector::Slot::TextResult(bytes) if keep(bytes.id()) => resources.admit(ResourceEntry::raw("capy.text-result/1", bytes, serde_json::json!({})))?,
                _ => {}
            }
        }
        let preserved=self.extensions.iter().flat_map(|e| e.resources.values())
            .chain(self.vectors.iter().flat_map(|v| v.slots().iter()).filter_map(|s| match s { authored::vector::Slot::Resource(r) => Some(r), _ => None }))
            .chain(self.preserved_vectors.iter().flat_map(|p| p.1.iter()).filter_map(|s| match s { authored::vector::Slot::Resource(r) => Some(r), _ => None }))
            .filter(|resource| keep(resource.id)).collect::<Vec<_>>();
        let mut shared=chunks.keys().copied().chain(preserved.iter().map(|resource| resource.id)).collect::<std::collections::HashSet<_, authored::vector::IdBuild>>();
        let mut owners=std::collections::HashMap::<PortableId, &Arc<raster::TileBlob>, authored::vector::IdBuild>::default();
        for tile in tiles.iter().filter(|_| !describe_tiles) {
            let id=tile.resource_id();
            if owners.insert(id,tile).is_some_and(|previous| !Arc::ptr_eq(previous,tile)) {shared.insert(id);}
        }
        for tile in &tiles {
            let id=tile.resource_id();
            if describe_tiles || shared.contains(&id) || resources.entries.contains_key(&id) || resources.selection_chunks.contains_key(&id) {resources.tile(tile.clone())?;}
            else {package::resources::descriptor_fields(tile.descriptor)?;}
        }
        for (id, chunk) in &chunks {
            if resources.selection_chunks.contains_key(id) {
                return Err("Conflicting immutable vector chunk identity".into());
            }
            if resources.entries.contains_key(id) {
                resources.vector_bytes(&chunk.wire_bytes(*id), serde_json::json!({"records": chunk.records().len()}))?;
            }
        }
        let mut opaque=BTreeMap::new();
        for resource in preserved {
            if let Some(chunk) = chunks.get(&resource.id) {
                resources.vector_bytes(&chunk.wire_bytes(resource.id), serde_json::json!({"records": chunk.records().len()}))?;
            }
            resources.validate_opaque_alias(resource)?;
            if let Some(previous)=opaque.insert(resource.id,resource) && !previous.same_content(resource) {return Err("Conflicting immutable preserved resource identity".into());}
        }
        if filter.is_none() && resources.entries.keys().chain(resources.selection_chunks.keys()).chain(chunks.keys()).chain(opaque.keys()).any(|id|self.has_authored_id(*id)) {return Err("Object and resource identities overlap".into());}
        let mut images=BTreeMap::new();
        for image in &self.images {
            if !keep(image.id()) { continue; }
            if images.insert(image.id(),*image).is_some_and(|previous|!previous.identity_matches(image)) {return Err("Conflicting immutable image identity".into());}
        }
        Ok(CollectedResources { resources, chunks, opaque, images })
    }
    fn ownership(&self)->std::collections::BTreeSet<(u8,u64)> {
        let mut owners=self.asset_ownership();
        owners.extend(self.rasters.iter().filter(|r|!r.is_empty()).map(|r|(0,r.identity())));
        owners.extend(self.extensions.iter().map(|e|(9,Arc::as_ptr(e) as usize as u64)));
        owners.extend(self.operations.iter().map(|ops|(8,Arc::as_ptr(ops) as usize as u64)));
        owners.extend(self.vectors.iter().flat_map(|o|o.chunks().iter().map(|c|(11,c.owner_identity() as u64))));
        owners.extend(self.meshes.iter().map(|m|(3,Arc::as_ptr(m) as usize as u64)));
        for selection in &self.selections {
            match &selection.shape {
                SelectionShape::Pixels(p)=>{p.history_owners(&mut |ptr, _| { owners.insert((6, ptr as u64)); });},
                SelectionShape::Contours(paths) | SelectionShape::Repeated(paths, _)=>owners.extend(paths.iter().map(|p|(7,p.as_ptr() as usize as u64))),
            }
        }
        owners
    }
    fn asset_ownership(&self)->std::collections::BTreeSet<(u8,u64)> {
        self.sources.iter().map(|s|(1,Arc::as_ptr(s) as usize as u64))
            .chain(self.images.iter().map(|image|(10,image.owner_identity() as u64)))
            .chain(self.resources.iter().filter_map(|r|r.storage().map(|s|(2,s.as_ptr() as usize as u64))))
            .chain(self.programs.iter().map(|p|(4,Arc::as_ptr(p) as usize as u64)))
            .chain(self.profiles.iter().filter_map(|p|if let color::ColorProfile::Icc(s)=p{Some((5,s.as_ptr() as usize as u64))}else{None})).collect()
    }
    fn retained_assets(&self, retained:&Self)->bool {
        let incoming=self.asset_ownership();
        if incoming.is_empty() {return true;}
        let mut owned=retained.asset_ownership();
        for program in &self.programs {
            if retained.programs.iter().any(|previous|Self::same_program_ownership(previous,program)) {owned.insert((4,Arc::as_ptr(program) as usize as u64));}
        }
        incoming.is_subset(&owned)
    }
    fn same_program_ownership(a:&Arc<EffectProgram>,b:&Arc<EffectProgram>)->bool {
        Arc::ptr_eq(a,b) || a==b && std::iter::once(&a.wgsl).chain(a.lookups.iter().map(|lookup|&lookup.wgsl))
            .zip(std::iter::once(&b.wgsl).chain(b.lookups.iter().map(|lookup|&lookup.wgsl)))
            .all(|(a,b)|match (a.sources(),b.sources()) {
                (Ok(a),Ok(b))=>a.len()==b.len() && a.iter().zip(b).all(|(a,b)|a.id()==b.id() && a.same_owner(b)),
                _=>false,
            })
    }
    fn same_ownership(&self, other:&Self)->bool {
        let mut a=self.ownership();let mut b=other.ownership();
        for program in &self.programs {
            if let Some(previous)=other.programs.iter().find(|previous|Self::same_program_ownership(previous,program)) {
                a.remove(&(4,Arc::as_ptr(program) as usize as u64));b.remove(&(4,Arc::as_ptr(previous) as usize as u64));
            }
        }
        a==b
    }

    pub fn document(&mut self, document: &'a Document) {
        self.indices.push(&document.scene_index);
        self.artwork(&document.artwork);
        self.selections.extend(document.working.selection.iter());
    }
    pub fn artwork(&mut self, artwork: &'a Artwork) {
        if !artwork.metadata.is_empty() {self.metadata.push(&artwork.metadata);}
        if !artwork.extensions.records.is_empty() || !artwork.extensions.resources.is_empty() { self.extensions.push(&artwork.extensions); }
        for (_, _, s) in artwork.paint.iter() {
            self.paint(s);
        }
        for (_,_,object) in artwork.objects.iter() {self.image_object(object);}
        for (_,_,object) in artwork.vectors.iter() {self.vector_object(object);}
        for (_, _, s) in artwork.coverage.iter() {
            self.coverage(s);
        }
        for (_, _, e) in artwork.effects.iter() {
            self.values(&e.values);
            self.program(&e.program);
        }
        for (_, _, s) in artwork.selections.iter() {
            self.selections.push(&s.selection);
        }
        for (_, _, o) in artwork.outputs.iter() {
            self.proof(o.proof.as_ref());
        }
    }
    fn image(&mut self,image: &'a Image) {self.images.push(image);self.sources.push(image.storage());}
    fn image_object(&mut self, object: &'a authored::ImageObject) {
        self.image(&object.image);
        if let Some(preserved) = &object.vector {
            self.preserved_vectors.push(preserved);
            for slot in preserved.1.iter() {
                if let authored::vector::Slot::Image(image) = slot { self.image(image); }
            }
        }
    }
    fn vector_object(&mut self, object: &'a authored::vector::VectorObject) {
        self.vectors.push(object);
        if let Some(image) = object.save_fallback_image() { self.image(image); }
        for slot in object.slots().iter() {
            if let authored::vector::Slot::Image(image) = slot { self.image(image); }
        }
    }
    fn paint(&mut self, s: &'a PaintSource) {
        self.rasters.push(&s.raster);
        if let Some(base)=&s.base {self.image(&base.image);}
        if !s.operations.is_empty() {self.operations.push(&s.operations);}
        for op in s.operations.iter() {
            self.operation(op);
        }
    }
    fn coverage(&mut self, s: &'a CoverageSource) {
        self.rasters.push(&s.raster);
        if !s.operations.is_empty() {self.operations.push(&s.operations);}
        for op in s.operations.iter() {
            self.operation(op);
        }
    }
    fn values(&mut self, values: &'a [EffectValue]) {
        for value in values {
            match value {
                EffectValue::Lut3d(Some(r)) => self.resources.push(r),
                EffectValue::Texture(Some(TextureSource::Image(image))) => self.image(image),
                _ => {}
            }
        }
    }
    fn program(&mut self, program: &'a Arc<EffectProgram>) {
        self.programs.push(program);
        for p in program.parameters.iter() {
            self.values(std::slice::from_ref(&p.default));
        }
    }
    fn proof(&mut self, proof: Option<&'a color::ProofRecipe>) {
        if let Some(p) = proof {
            self.profiles.push(&p.profile);
        }
    }
    fn operation(&mut self, operation: &'a RasterOperation) {
        if self.authored_only {return;}
        self.coverage(&operation.coverage.source);
        self.selections.extend(operation.coverage.selection.iter());
        if let RasterOperationKind::Fill { underfill, .. } = &operation.kind {self.selections.extend(underfill.iter());}
        match &operation.kind {
            RasterOperationKind::Fill { texture, .. } | RasterOperationKind::Gradient { texture, .. } => {
                if let Some(paper) = &texture.paper { match &paper.surface.texture {
                    TextureSource::Image(image) => self.image(image),
                    TextureSource::Program(instance) => { self.program(&instance.program); self.values(&instance.values); }
                } }
            }
            RasterOperationKind::Transform(t) => self.meshes.extend(t.placement.mesh.iter()),
            RasterOperationKind::Bake { scene, .. }
            | RasterOperationKind::FrequencyDetail { scene, .. } => {self.indices.push(&scene.index);self.artwork(&scene.artwork);},
            _ => (),
        }
    }
}

#[derive(Debug)]
pub struct Editor {
    document: Document,
    undo: Vec<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    checkpoint: u64,
    next_checkpoint: u64,
    ledger: std::sync::Mutex<history_budget::VectorLedger>,
    memory_dirty: bool,
    amends: Vec<Amend>,
    refreshes: Vec<Refresh>,
}
#[derive(Debug)]
struct Amend { inverse: Edit, from: u64, to: u64 }
#[derive(Debug)]
struct Refresh { stroke_boundary: bool, target: SourceTarget, pending: raster::RasterRevision, predecessor: raster::RasterRevision }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct JsonSize { pub(crate) bytes: usize, pub(crate) nodes: usize }
impl JsonSize {
    pub(crate) fn saturating_add(self, other: Self) -> Self {
        Self { bytes: self.bytes.saturating_add(other.bytes), nodes: self.nodes.saturating_add(other.nodes) }
    }
    pub(crate) fn add_item(&mut self, item: Self) {
        *self = self.saturating_add(item).saturating_add(Self { bytes: 1, nodes: 0 });
    }
}
pub(crate) fn json_metrics(value: &impl serde::Serialize) -> JsonSize {
    let mut scan = package::json::JsonScan::default();
    match serde_json::to_writer(&mut scan, value) {
        Ok(()) => JsonSize { bytes: scan.bytes, nodes: scan.values },
        Err(_) => JsonSize { bytes: usize::MAX, nodes: usize::MAX },
    }
}
pub(crate) fn json_bytes_metrics(bytes: &[u8]) -> JsonSize {
    let mut scan = package::json::JsonScan::default();
    scan.feed(bytes);
    JsonSize { bytes: scan.bytes, nodes: scan.values }
}
pub(crate) fn json_len(value: &impl serde::Serialize) -> usize {
    json_metrics(value).bytes
}
#[derive(Debug)]
struct HistoryEntry {
    edit: Edit,
    checkpoint: u64,
    metadata_bytes: usize,
    has_assets: bool,
    vectors: Vec<history_budget::VectorLink>,
}
impl HistoryEntry {
    fn new(edit: Edit, checkpoint: u64) -> Self {
        let metadata_bytes = edit_metadata(&edit);
        let has_assets = edit.has_assets();
        Self {
            edit,
            checkpoint,
            metadata_bytes,
            has_assets,
            vectors: Vec::new(),
        }
    }
    fn linked(self, document: &Document) -> Self {
        release_inactive_vector_caches(&self.edit, document);
        Self { vectors: history_budget::VectorLink::of(&self.edit, document), ..self }
    }
}
fn release_inactive_vector_caches(edit: &Edit, document: &Document) {
    match edit {
        Edit::Vector(change) => if let Some(object) = &change.value
            && !document.artwork.vectors.iter().any(|(_, _, live)| live.same_root(object))
        {
            object.release_caches();
        },
        Edit::Batch(edits) => for edit in edits { release_inactive_vector_caches(edit, document); },
        _ => {}
    }
}
fn edit_metadata(edit: &Edit) -> usize {
    let extra = match edit {
        Edit::Batch(es) => es
            .iter()
            .map(edit_metadata)
            .fold(0usize, usize::saturating_add),
        Edit::Working(w)=>w.selection_overlays.metadata_bytes().saturating_add(w.layer_selection.len().saturating_add(w.solo_visibility.as_ref().map_or(0, |v| v.len())).saturating_mul(64)),
        Edit::Stack(c) => c.value.as_ref().map_or(0, |s| {
            s.entries.len() * std::mem::size_of::<OccurrenceHandle>()
        }),
        Edit::Occurrence(c) => c.value.as_ref().map_or(0, |o| o.name.len()),
        Edit::Effect(c) => c
            .value
            .as_ref()
            .map_or(0, |e| json_len(&e.values).saturating_mul(4)),
        Edit::Guides(c) => c.value.as_ref().map_or(0, |g| {
            g.rulers
                .iter()
                .map(|r| json_len(&r.geometry).saturating_mul(4))
                .sum()
        }),
        Edit::ImportReport(c) => c.value.as_ref().map_or(0, authored::ImportReportRecord::metadata_bytes),
        Edit::ImportNote(c) => c.value.as_ref().map_or(0, authored::ImportNoteRecord::metadata_bytes),
        Edit::ImageObject(_)=>0,
        Edit::Vector(c)=>c.value.as_ref().map_or(0,|o|o.chunks().len().saturating_mul(64)),
        Edit::Output(c) => c.value.as_ref().map_or(0, |o| {
            o.name.len()
                + o.proof.as_ref().map_or(0, |p| p.name.len())
                + o.context.phases.len() * 16
        }),
        _ => 0,
    };
    std::mem::size_of::<Edit>().saturating_add(extra)
}
impl Editor {
    pub fn new(document: Document) -> Self {
        let mut editor = Self {
            document,
            undo: Vec::new(),
            redo: Vec::new(),
            checkpoint: 0,
            next_checkpoint: 1,
            ledger: Default::default(),
            memory_dirty: false,
            amends: Vec::new(),
            refreshes: Vec::new(),
        };
        if !editor.document.memory.initialized() { editor.report_memory(); }
        editor
    }
    pub(crate) fn report_memory(&mut self) {
        let tiles = self.retained_tiles();
        self.document.memory.report(tiles);
        self.memory_dirty = false;
    }
    pub fn memory_report_pending(&self) -> bool { self.memory_dirty }
    pub fn flush_memory(&mut self) {
        if self.memory_dirty { self.report_memory(); }
    }
    fn update_memory(&mut self) {
        if self.document.memory.requires_inventory_commit() { self.report_memory(); }
        else { self.memory_dirty = true; }
    }
    pub fn document(&self) -> &Document {
        &self.document
    }
    pub fn checkpoint(&self) -> u64 {
        self.checkpoint
    }
    pub fn next_checkpoint(&self) -> u64 {
        self.next_checkpoint
    }
    pub fn redo_checkpoint(&self) -> Option<u64> {
        self.redo.last().map(|entry| entry.checkpoint)
    }
    pub fn history_reaches(&self, checkpoint: u64) -> bool {
        self.checkpoint == checkpoint || self.undo.iter().any(|entry| entry.checkpoint == checkpoint)
    }
    pub fn history_contains(&self, checkpoint: u64) -> bool {
        self.history_reaches(checkpoint) || self.redo.iter().any(|entry| entry.checkpoint == checkpoint)
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }
    pub fn redo_len(&self) -> usize {
        self.redo.len()
    }
    pub fn history_checkpoints(&self) -> (Vec<u64>, Vec<u64>) {
        (
            self.undo.iter().map(|entry| entry.checkpoint).collect(),
            self.redo.iter().map(|entry| entry.checkpoint).collect(),
        )
    }
    pub fn has_unpublished_rasters(&self) -> bool {
        self.any_raster(|root| !root.try_data().is_some_and(|d| d.is_ok()))
    }
    pub fn has_arriving_rasters(&self) -> bool {
        self.any_raster(|root| root.try_data().is_none())
    }
    fn any_raster(&self, matches: impl Fn(&raster::RasterRevision) -> bool) -> bool {
        let mut roots = RootInventory::default();
        roots.document(&self.document);
        roots.rasters.iter().any(|root| matches(root)) || self.undo.iter().chain(self.redo.iter()).any(|entry| {
            let mut roots = Vec::new();
            entry.edit.raster_roots(&mut roots);
            roots.iter().any(|root| matches(root))
        })
    }
    pub fn next_history_edit(&self, redo: bool) -> Option<&Edit> {
        (if redo { &self.redo } else { &self.undo })
            .last()
            .map(|e| &e.edit)
    }
    pub fn allocate_stroke_id(&mut self) -> StrokeId {
        self.document.allocate_stroke_id()
    }
    pub fn allocate_coverage_handle(&mut self) -> CoverageHandle {
        self.document.allocate_coverage_handle()
    }
    pub fn capture(
        &self,
        session_generation: u64,
        context: EvaluationContext,
    ) -> Result<ArtworkCapture, DocumentError> {
        self.capture_from(session_generation, context, &self.document, self.checkpoint)
    }
    pub fn capture_from(
        &self,
        session_generation: u64,
        mut context: EvaluationContext,
        document: &Document,
        edit_checkpoint: u64,
    ) -> Result<ArtworkCapture, DocumentError> {
        let mut artwork = document.artwork.clone();
        context.retain_effects(&artwork);
        if !context.elapsed.is_finite()
            || context
                .phases
                .iter()
                .any(|(_, p)| !p.is_finite())
        {
            return Err(DocumentError::InvalidLayerOperation(
                "Invalid capture context",
            ));
        }
        artwork
            .outputs
            .get_mut(artwork.default_output)
            .expect("published output")
            .context = context;
        let mut capture = artwork
            .capture(CaptureCheckpoint {
                document: artwork.id,
                owner: document.owner,
                session_generation,
                artwork_generation: document.revision,
                working_generation: document.working.generation,
                edit_checkpoint,
            })
            .map_err(DocumentError::InvalidLayerOperation)?;
        capture.memory = Some(self.document.memory.capture(document));
        Ok(capture)
    }
    pub fn import_layers_edit(
        &self,
        source: &SceneSnapshot,
        roots: &[OccurrenceHandle],
        parent: Option<OccurrenceHandle>,
        index: usize,
        delta: [i64; 2],
    ) -> Result<(Edit, Vec<OccurrenceHandle>), DocumentError> {
        let history: Vec<&Edit> = self.undo.iter().chain(&self.redo).map(|e| &e.edit).collect();
        self.document.import_layers_edit_with_history(source, roots, parent, index, delta, &history)
    }
    pub fn paste_vector_items_edit(
        &self,
        source: &authored::vector::VectorObject,
        ids: &std::collections::BTreeSet<authored::vector::ItemId>,
        target: OccurrenceHandle,
        affine: Option<authored::Affine64>,
    ) -> Result<(Edit, std::collections::BTreeSet<authored::vector::ItemId>), DocumentError> {
        let history: Vec<&Edit> = self.undo.iter().chain(&self.redo).map(|e| &e.edit).collect();
        self.document.paste_vector_items_edit_with_history(source, ids, target, affine, &history)
    }
    pub fn perform(&mut self, edit: Edit) -> Result<(), DocumentError> {
        self.perform_with_history_budget(edit, self.document.memory.history_bytes())
    }
    pub fn perform_changed(&mut self, edit: Edit) -> Result<(), DocumentError> {
        self.perform_with_history_budget_inner(edit, self.document.memory.history_bytes(), true)
    }
    pub fn perform_reserved(&mut self, edit: Edit, reservation: MemoryReservation) -> Result<(), DocumentError> {
        if !reservation.active() { return self.perform(edit); }
        self.document.memory.reservation = Some(reservation);
        let result = self.perform(edit);
        self.document.memory.reservation.take();
        result
    }
    pub fn validate_edit(&self, edit: &Edit) -> Result<(), DocumentError> {
        self.prepare_history_edit_with_admission(edit.clone(), self.document.memory.history_bytes(), false, true)
            .map(|_| ())
    }
    fn prepare_history_edit(
        &self,
        edit: Edit,
        budget: usize,
    ) -> Result<(Document, HistoryEntry), DocumentError> {
        self.prepare_history_edit_with_admission(edit, budget, true, true)
    }
    fn prepare_history_edit_with_admission(
        &self,
        edit: Edit,
        budget: usize,
        admission: bool,
        protect: bool,
    ) -> Result<(Document, HistoryEntry), DocumentError> {
        let mut incoming=RootInventory::default();edit.roots(&mut incoming);
        let resources=match &edit {
            Edit::SetRaster {target,revision}=>revision.try_data().and_then(Result::ok).map(|data|self.document.added_tiles(*target,&data)).unwrap_or_default(),
            _=>incoming.resource_ids(),
        };
        let mut retained=RootInventory::default();
        if !resources.is_empty() || !incoming.images.is_empty() || incoming.record_ids.iter().any(|id|!self.document.scene_index.has_authored_id(*id)) {
            for entry in self.undo.iter().chain(&self.redo) {entry.edit.roots(&mut retained);}
            if resources.iter().any(|id|self.document.scene_index.has_authored_id(*id) || retained.has_authored_id(*id)) {return Err(DocumentError::InvalidArtwork("Object and resource identities overlap with retained history".into()));}
            if !incoming.record_ids.is_empty() || !incoming.images.is_empty() {
                let resources=retained.resource_ids();
                if incoming.record_ids.iter().any(|id|resources.contains(id)) || incoming.images.iter().any(|image|resources.contains(&image.id())) {return Err(DocumentError::InvalidArtwork("Object and resource identities overlap with retained history".into()));}
            }
        }
        if !incoming.images.is_empty() {
            let mut images=BTreeMap::new();
            for &image in &incoming.images {
                if images.insert(image.id(),image).is_some_and(|previous|!previous.identity_matches(image)) {return Err(DocumentError::InvalidArtwork("Conflicting immutable image identity".into()));}
            }
            retained.document(&self.document);
            for image in &retained.images {
                if images.get(&image.id()).is_some_and(|incoming|!incoming.identity_matches(image)) {return Err(DocumentError::InvalidArtwork("Immutable image identity conflicts with retained history".into()));}
            }
        }
        retained.document(&self.document);
        let added_assets=!incoming.retained_assets(&retained);
        edit.roots(&mut retained);
        if !resources.is_empty() || !matches!(edit,Edit::SetRaster {..}) {retained.validate_added(&resources).map_err(DocumentError::InvalidArtwork)?;}
        let already_stored = matches!(&edit, Edit::SetRaster { revision, .. } if revision.host_backed());
        let (mut candidate, inverse, forward) = if let Edit::SetRaster { target, revision } = edit {
            let mut candidate = self.document.clone();
            let inverse_edit = candidate.apply_set_raster(target, revision.clone(), false)?;
            candidate.admit_saved_tiles(self.document.saved_tiles())?;
            candidate.revision.checked_add(1).ok_or(DocumentError::InvalidLayerOperation("Document revision exhausted"))?;
            let inverse = HistoryEntry::new(inverse_edit, self.checkpoint);
            let forward = (!already_stored).then(|| HistoryEntry::new(Edit::SetRaster { target, revision }, self.checkpoint));
            (candidate, inverse, forward)
        } else {
            let mut candidate = self.document.clone();
            let inverse = HistoryEntry::new(candidate.apply_inner(edit, protect)?, self.checkpoint);
            candidate.admit_saved_tiles(self.document.saved_tiles())?;
            let mut restored = candidate.clone();
            let forward = HistoryEntry::new(restored.apply_history(inverse.edit.clone())?, self.checkpoint);
            (candidate, inverse, Some(forward))
        };
        let inventory=if added_assets && admission {
            let current = self.retained_tiles();
            let prospective = self.retained_tiles_for(&candidate, true);
            let bytes = prospective.total_bytes().saturating_sub(current.total_bytes());
            if !candidate.memory.reserve(bytes as u64) {
                return Err(DocumentError::MemoryBudgetExceeded);
            }
            Some(prospective)
        }else{None};
        if let Some(forward) = forward && (self.admission_charge(&self.document, &forward) > budget || self.admission_charge(&candidate, &inverse) > budget) {
            return Err(DocumentError::MemoryBudgetExceeded);
        }
        if let Some(inventory)=inventory {candidate.memory.cache_preview(inventory);}
        Ok((candidate, inverse))
    }
    fn perform_with_history_budget(
        &mut self,
        edit: Edit,
        budget: usize,
    ) -> Result<(), DocumentError> {
        self.perform_with_history_budget_inner(edit, budget, false)
    }
    fn perform_with_history_budget_inner(
        &mut self,
        edit: Edit,
        budget: usize,
        known_changed: bool,
    ) -> Result<(), DocumentError> {
        fn empty(e: &Edit) -> bool {
            matches!(e,Edit::Batch(es) if es.iter().all(empty))
        }
        if empty(&edit) {
            return Ok(());
        }
        if !known_changed && edit.navigation(&self.document) {
            self.document.apply(edit)?;
            return Ok(());
        }
        let changes = edit.changes_project();
        let next = if changes {
            Some(self.next_checkpoint.checked_add(1).ok_or(
                DocumentError::InvalidLayerOperation("Document history exhausted"),
            )?)
        } else {
            None
        };
        let inverse = if edit.requires_history_admission(&self.document) {
            let (candidate, inverse) = self.prepare_history_edit(edit, budget)?;
            self.document = candidate;
            inverse
        } else {
            HistoryEntry::new(self.document.apply(edit)?, self.checkpoint)
        };
        self.undo.push(inverse.linked(&self.document));
        match next {
            Some(next) => self.enter_checkpoint(next),
            None => self.redo.clear(),
        }
        self.trim_history(budget);
        self.update_memory();
        Ok(())
    }
    fn enter_checkpoint(&mut self, next: u64) {
        self.redo.clear();
        self.checkpoint = std::mem::replace(&mut self.next_checkpoint, next);
    }
    fn admission_charge(&self, document: &Document, entry: &HistoryEntry) -> usize {
        let mut ledger = self.ledger.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        ledger.sync(document);
        let mut accounting = history_budget::Accounting::with_ledger(document, &ledger, true);
        accounting.hold(self.refreshes.iter().map(|refresh| &refresh.predecessor));
        let bytes = accounting.charge(entry);
        let walked = accounting.walked;
        ledger.walked += walked;
        bytes
    }
    fn trim_history(&mut self, budget: usize) {
        if !self.undo.iter().chain(&self.redo).any(|entry| entry.has_assets) {
            let mut bytes = 0usize;
            for history in [&mut self.undo, &mut self.redo] {
                let mut keep = 0;
                for entry in history.iter().rev().take(history_budget::ENTRY_BUDGET) {
                    bytes = bytes.saturating_add(entry.metadata_bytes);
                    if bytes > budget {
                        break;
                    }
                    keep += 1;
                }
                history.drain(..history.len().saturating_sub(keep));
            }
            return;
        }
        let ledger = self.ledger.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner);
        ledger.sync(&self.document);
        let mut accounting = history_budget::Accounting::with_ledger(&self.document, ledger, false);
        accounting.hold(self.refreshes.iter().map(|refresh| &refresh.predecessor));
        let bytes = self.undo.iter().rev().chain(self.redo.iter().rev()).fold(0usize, |bytes, entry| bytes.saturating_add(accounting.charge(entry)));
        let mut walked = accounting.walked;
        if bytes <= budget {
            self.undo.drain(..self.undo.len().saturating_sub(history_budget::ENTRY_BUDGET));
            self.redo.drain(..self.redo.len().saturating_sub(history_budget::ENTRY_BUDGET));
            ledger.walked += walked;
            return;
        }
        let mut current = RootInventory::default(); current.document(&self.document);
        let current: std::collections::HashSet<_> = current.rasters.iter().map(|r| r.identity()).collect();
        for entry in self.undo.iter().chain(&self.redo) {
            let mut roots = Vec::new(); entry.edit.raster_roots(&mut roots);
            for revision in roots { if !current.contains(&revision.identity()) { revision.drop_liquify(); } }
        }
        let mut accounting = history_budget::Accounting::with_ledger(&self.document, ledger, false);
        accounting.hold(self.refreshes.iter().map(|refresh| &refresh.predecessor));
        let mut bytes = 0usize;
        for history in [&mut self.undo, &mut self.redo] {
            let mut keep = 0;
            for entry in history.iter().rev().take(history_budget::ENTRY_BUDGET) {
                bytes = bytes.saturating_add(accounting.charge(entry));
                if keep != 0 && bytes > budget {
                    break;
                }
                keep += 1;
            }
            history.drain(..history.len().saturating_sub(keep));
        }
        walked += accounting.walked;
        ledger.walked += walked;
    }
    pub fn undo(&mut self) -> Result<bool, DocumentError> {
        self.step(false)
    }
    pub fn redo(&mut self) -> Result<bool, DocumentError> {
        self.step(true)
    }
    fn step(&mut self, redo: bool) -> Result<bool, DocumentError> {
        let Some(edit) = self.next_history_edit(redo).cloned() else {
            return Ok(false);
        };
        let inverse = self.document.apply_history(edit)?;
        let (from, to) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        let entry = from.pop().unwrap();
        to.push(HistoryEntry::new(inverse, self.checkpoint).linked(&self.document));
        self.checkpoint = entry.checkpoint;
        self.update_memory();
        Ok(true)
    }
    pub fn refine_selection(
        &mut self,
        target: SelectionTarget,
        coverage: Selection,
        revision: u64,
    ) -> Result<(), DocumentError> {
        let previous = self.last_selection_operation(target, revision)?;
        let edit = self.document.selection_edit(target, coverage)?;
        let (candidate, _) = self.prepare_history_edit(edit, self.document.memory.history_bytes())?;
        if self.admission_charge(&candidate, previous) > self.document.memory.history_bytes()
        {
            return Err(DocumentError::MemoryBudgetExceeded);
        }
        let next = if matches!(target, SelectionTarget::Saved(_)) {
            Some(self.next_checkpoint.checked_add(1).ok_or(
                DocumentError::InvalidLayerOperation("Document history exhausted"),
            )?)
        } else {
            None
        };
        self.document = candidate;
        if let Some(next) = next { self.enter_checkpoint(next); }
        self.trim_history(self.document.memory.history_bytes());
        Ok(())
    }
    pub fn withdraw_selection(
        &mut self,
        target: SelectionTarget,
        revision: u64,
    ) -> Result<(), DocumentError> {
        let edit = self
            .last_selection_operation(target, revision)?
            .edit
            .clone();
        self.document.apply(edit)?;
        self.checkpoint = self.undo.pop().unwrap().checkpoint;
        Ok(())
    }
    fn last_selection_operation(
        &self,
        target: SelectionTarget,
        revision: u64,
    ) -> Result<&HistoryEntry, DocumentError> {
        let changed = DocumentError::InvalidLayerOperation("The selection operation has changed");
        let entry = self
            .undo
            .last()
            .filter(|e| match (&e.edit, target) {
                (Edit::Working(_), SelectionTarget::Current) => true,
                (Edit::SavedSelection(c), SelectionTarget::Saved(h)) => {
                    self.document.scene().source_target(h)
                        == Some(SourceTarget::Selection(c.handle))
                }
                _ => false,
            })
            .ok_or(changed.clone())?;
        if self.document.revision != revision || !self.redo.is_empty() {
            return Err(changed);
        }
        Ok(entry)
    }
    pub fn refresh_raster(&mut self, target: SourceTarget, expected: raster::RasterIdentity, revision: raster::RasterRevision) -> Result<(), DocumentError> {
        self.refresh_raster_after(target, expected, revision, false)
    }
    pub fn keep_wash_predecessor(&mut self, target: SourceTarget, mut revision: raster::RasterIdentity) {
        for refresh in self.refreshes.iter_mut().rev() {
            if refresh.target == target && refresh.pending.identity() == revision {
                refresh.stroke_boundary = true;
                revision = refresh.predecessor.identity();
            }
        }
    }
    pub fn refresh_submitted_wash(&mut self, target: SourceTarget, expected: raster::RasterIdentity, revision: raster::RasterRevision) -> Result<(), DocumentError> {
        self.refresh_raster_after(target, expected, revision, true)
    }
    fn refresh_raster_after(&mut self, target: SourceTarget, expected: raster::RasterIdentity, revision: raster::RasterRevision, submitted: bool) -> Result<(), DocumentError> {
        self.settle_refreshes()?;
        let current = self.document.target_raster(target).ok_or(DocumentError::MissingTarget(target))?;
        if current.identity() != expected {
            return Err(DocumentError::InvalidLayerOperation("The layer changed before it was refreshed"));
        }
        if !submitted && (!current.host_backed() || self.refreshes.iter().any(|refresh| refresh.target == target)) {
            return Err(DocumentError::InvalidLayerOperation("Wait for the layer's previous capture"));
        }
        let Edit::SetRaster { revision: predecessor, .. } = self.document.apply(Edit::SetRaster { target, revision: revision.clone() })? else {
            return Err(DocumentError::InvalidLayerOperation("A raster refresh must replace one raster"));
        };
        if submitted { self.keep_wash_predecessor(target, predecessor.identity()); }
        self.refreshes.push(Refresh { stroke_boundary: submitted, target, pending: revision, predecessor });
        self.update_memory();
        Ok(())
    }
    pub fn settle_refreshes(&mut self) -> Result<(), DocumentError> {
        if self.refreshes.is_empty() { return Ok(()); }
        let (mut settled, mut failure) = (false, None);
        let mut failed = BTreeMap::new();
        for mut refresh in std::mem::take(&mut self.refreshes) {
            if let Some(root) = failed.get(&refresh.predecessor.identity()) {
                refresh.predecessor = raster::RasterRevision::clone(root);
            }
            if refresh.pending.host_backed() { settled = true; continue; }
            if !refresh.pending.failed() { self.refreshes.push(refresh); continue; }
            settled = true;
            failed.insert(refresh.pending.identity(), refresh.predecessor.clone());
            if refresh.stroke_boundary {
                fn replace(edit: &mut Edit, refresh: &Refresh) {
                    match edit {
                        Edit::SetRaster { target, revision } if *target == refresh.target && *revision == refresh.pending => {
                            *revision = refresh.predecessor.clone();
                        }
                        Edit::Batch(edits) => edits.iter_mut().for_each(|edit| replace(edit, refresh)),
                        _ => {}
                    }
                }
                for entry in self.undo.iter_mut().chain(&mut self.redo) { replace(&mut entry.edit, &refresh); }
                for amend in &mut self.amends { replace(&mut amend.inverse, &refresh); }
            }
            if self.document.target_raster(refresh.target).is_some_and(|root| root.identity() == refresh.pending.identity())
                && let Err(error) = self.document.apply(Edit::SetRaster { target: refresh.target, revision: refresh.predecessor.clone() }) {
                failure.get_or_insert(error);
                self.refreshes.push(refresh);
            }
        }
        if settled {
            self.trim_history(self.document.memory.history_bytes());
            self.update_memory();
        }
        failure.map_or(Ok(()), Err)
    }
    pub fn recover_failed_rasters(&mut self) -> Result<usize, DocumentError> {
        fn failed(d: &Document) -> bool {
            let mut roots = RootInventory::default();
            roots.document(d);
            roots.rasters.iter().any(|r| r.failed())
        }
        self.settle_refreshes()?;
        if !failed(&self.document) {
            self.prune_failed_raster_history();
            return Ok(0);
        }
        if let Some(from) = self.amends.first().map(|amend| amend.from).filter(|_| self.amends.last().unwrap().to == self.checkpoint) {
            let mut candidate = self.document.clone();
            if self.amends.drain(..).rev().try_for_each(|amend| candidate.apply_history(amend.inverse).map(drop)).is_ok() && !failed(&candidate) {
                self.document = candidate;
                self.checkpoint = from;
                self.prune_failed_raster_history();
                return Ok(0);
            }
        }
        let mut candidate = self.document.clone();
        let mut count = 0;
        let mut checkpoint = self.checkpoint;
        for entry in self.undo.iter().rev() {
            candidate.apply_history(entry.edit.clone())?;
            count += 1;
            checkpoint = entry.checkpoint;
            if !failed(&candidate) {
                break;
            }
        }
        if failed(&candidate) {
            return Err(DocumentError::InvalidLayerOperation(
                "No intact raster checkpoint remains in history",
            ));
        }
        self.document = candidate;
        self.checkpoint = checkpoint;
        self.undo.truncate(self.undo.len() - count);
        self.redo.clear();
        self.prune_failed_raster_history();
        Ok(count)
    }
    fn prune_failed_raster_history(&mut self) {
        for history in [&mut self.undo, &mut self.redo] {
            if let Some(index) = history.iter().rposition(|e| {
                let mut roots = Vec::new();
                e.edit.raster_roots(&mut roots);
                roots.iter().any(|r| r.failed())
            }) {
                history.drain(..=index);
            }
        }
    }
    pub fn finish_raster_submission(&mut self) {
        self.amends.clear();
        let mut budget = false;
        for state in self.document.artwork.paint.iter().filter_map(|(_, _, s)| s.raster.liquify()) {
            budget |= state.needs_budget();
        }
        if budget { self.trim_history(self.document.memory.history_bytes()); }
        let paint: Vec<_> = self
            .document
            .artwork
            .paint
            .iter()
            .filter(|(_, _, s)| !s.operations.is_empty())
            .map(|(h, _, _)| h)
            .collect();
        for h in paint {
            self.document.artwork.paint.get_mut(h).unwrap().operations = Default::default();
        }
        let coverage: Vec<_> = self
            .document
            .artwork
            .coverage
            .iter()
            .filter(|(_, _, s)| !s.operations.is_empty())
            .map(|(h, _, _)| h)
            .collect();
        for h in coverage {
            self.document
                .artwork
                .coverage
                .get_mut(h)
                .unwrap()
                .operations = Default::default();
        }
    }
    pub fn amend(&mut self, edit: Edit) -> Result<(), DocumentError> {
        let next =
            self.next_checkpoint
                .checked_add(1)
                .ok_or(DocumentError::InvalidLayerOperation(
                    "Document history exhausted",
                ))?;
        let inverse = if edit.requires_history_admission(&self.document) {
            let (document, entry) = self.prepare_history_edit(edit,self.document.memory.history_bytes())?;
            self.document = document;
            entry.edit
        }else {self.document.apply(edit)?};
        if self.amends.last().is_some_and(|amend| amend.to != self.checkpoint) { self.amends.clear(); }
        release_inactive_vector_caches(&inverse, &self.document);
        self.amends.push(Amend { inverse, from: self.checkpoint, to: self.next_checkpoint });
        self.enter_checkpoint(next);
        Ok(())
    }
    pub fn amend_backed(
        &mut self,
        target: SourceTarget,
        revision: raster::RasterRevision,
    ) -> Result<(), DocumentError> {
        if !revision.host_backed() {
            return Err(DocumentError::InvalidLayerOperation(
                "Wait for the raster capture before amending",
            ));
        }
        let next = self
            .next_checkpoint
            .checked_add(1)
            .ok_or(DocumentError::InvalidLayerOperation(
                "Document history exhausted",
            ))?;
        let budget = self.document.memory.history_bytes();
        let edit = Edit::SetRaster { target, revision };
        let (document, _) = self.prepare_history_edit(edit, budget)?;
        self.document = document;
        self.amends.clear();
        self.enter_checkpoint(next);
        self.trim_history(budget);
        self.update_memory();
        Ok(())
    }
    pub fn preview_reserved(&mut self, edit: Edit, reservation: MemoryReservation) -> Result<(), DocumentError> {
        if !reservation.active() { return self.preview(edit); }
        let previous=self.document.memory.reservation.replace(reservation);
        let result = self.preview(edit);
        if result.is_err() { self.document.memory.reservation=previous; }
        result
    }
    pub fn preview(&mut self, edit: Edit) -> Result<(), DocumentError> {
        if edit.requires_history_admission(&self.document) {
            self.document=self.prepare_history_edit_with_admission(edit,self.document.memory.history_bytes(),true,false)?.0;
        } else { self.document.apply_history(edit)?; }
        Ok(())
    }
    pub fn cancel_preview(&mut self, edit: Edit) -> Result<(), DocumentError> {
        self.preview(edit)?;
        self.update_memory();
        Ok(())
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DocumentError {
    MemoryBudgetExceeded,
    InvalidRuler(&'static str),
    InvalidLayerOperation(&'static str),
    InvalidArtwork(String),
    MissingOccurrence(OccurrenceHandle),
    MissingTarget(SourceTarget),
    ProtectedOccurrence(OccurrenceHandle),
    NotDrawable(OccurrenceHandle),
    EmptyStroke,
    NonFiniteStroke,
    InvalidBrush(BrushError),
    WetLayer(SourceTarget),
    RendererStopped,
}
impl fmt::Display for DocumentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MemoryBudgetExceeded => f.write_str(MEMORY_BUDGET_EXCEEDED),
            Self::InvalidRuler(m) | Self::InvalidLayerOperation(m) => f.write_str(m),
            Self::InvalidArtwork(m) => f.write_str(m),
            Self::MissingOccurrence(h) => write!(f, "occurrence {} does not exist", h.index()),
            Self::MissingTarget(t) => write!(f, "source target {t:?} does not exist"),
            Self::ProtectedOccurrence(h) => write!(f, "occurrence {} is protected", h.index()),
            Self::NotDrawable(h) => write!(f, "occurrence {} cannot receive strokes", h.index()),
            Self::EmptyStroke => f.write_str("a stroke needs at least one point"),
            Self::NonFiniteStroke => f.write_str("stroke contains non-finite input"),
            Self::InvalidBrush(e) => write!(f, "invalid stroke brush: {e}"),
            Self::WetLayer(_) => f.write_str("The layer was still wet; try again"),
            Self::RendererStopped => f.write_str("Renderer stopped before raster submission"),
        }
    }
}
impl std::error::Error for DocumentError {}

impl From<&'static str> for DocumentError {
    fn from(value: &'static str) -> Self {
        Self::InvalidLayerOperation(value)
    }
}

fn artwork_metadata(artwork: &Artwork) -> usize {
    let fixed = std::mem::size_of::<Artwork>()
        .saturating_add(artwork.compositions.len() * std::mem::size_of::<Composition>())
        .saturating_add(artwork.paint.len() * std::mem::size_of::<PaintSource>())
        .saturating_add(artwork.coverage.len() * std::mem::size_of::<CoverageSource>())
        .saturating_add(artwork.selections.len() * std::mem::size_of::<SavedSelection>());
    let extra = artwork
        .stacks
        .iter()
        .map(|(_, _, v)| v.entries.len() * std::mem::size_of::<OccurrenceHandle>())
        .chain(
            artwork
                .occurrences
                .iter()
                .map(|(_, _, v)| std::mem::size_of::<Occurrence>() + v.name.len()),
        )
        .chain(
            artwork
                .effects
                .iter()
                .map(|(_, _, v)| json_len(&v.values).saturating_mul(4)),
        )
        .chain(artwork.guides.iter().map(|(_, _, v)| {
            v.rulers
                .iter()
                .map(|r| json_len(&r.geometry).saturating_mul(4))
                .sum()
        }))
        .chain(artwork.outputs.iter().map(|(_, _, v)| {
            std::mem::size_of::<Output>() + v.name.len() + v.context.phases.len() * 16
        }))
        .chain(artwork.import_reports.iter().map(|(_, _, v)| v.metadata_bytes()))
        .chain(artwork.import_notes.iter().map(|(_, _, v)| v.metadata_bytes()))
        .fold(0usize, usize::saturating_add);
    fixed.saturating_add(extra).saturating_add(extension_metadata(&artwork.extensions))
}
fn extension_record_metadata(extensions:&authored::Extensions)->usize {
    extensions.records.values().map(|record|json_len(record).saturating_mul(4)).fold(0usize,usize::saturating_add)
}
fn opaque_resource_metadata(resource:&authored::OpaqueResource)->usize {
    std::mem::size_of::<authored::OpaqueResource>().saturating_add(resource.kind.len()).saturating_add(resource.encoding.len())
        .saturating_add(json_len(&resource.data).saturating_mul(4)).saturating_add(json_len(&resource.extra_fields).saturating_mul(4))
}
fn extension_metadata(extensions:&authored::Extensions)->usize {
    extensions.resources.values().fold(extension_record_metadata(extensions),|bytes,resource|bytes.saturating_add(opaque_resource_metadata(resource)))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mask_inspection_changes_image_but_selection_does_not() {
        let document = document([64; 2]);
        let mut working = document.working.clone();
        working.selection = Some(Selection::full());
        assert!(!Edit::Working(working).changes_image(&document));
        let mut working = document.working.clone();
        working.inspect_mask = document.working.occurrence;
        assert!(Edit::Working(working).changes_image(&document));
    }

    fn document(size: [u32; 2]) -> Document {
        Document::new(
            PortableId::random(),
            size[0],
            size[1],
            DocumentNames {
                paint: "Current ink".into(),
                paper: "Paper".into(),
            },
        )
    }
    fn opacity(document: &Document, h: OccurrenceHandle, value: f32) -> Edit {
        let mut o = document.artwork.occurrences.get(h).unwrap().clone();
        o.opacity = value;
        Edit::Occurrence(RecordChange::replace(&document.artwork.occurrences, h, Some(o)).unwrap())
    }
    #[test]
    fn a_batch_of_layer_values_reads_only_the_layers_it_changes() {
        let mut document = document([64; 2]);
        let [first, second] = [document.scene().order()[0], document.scene().order()[1]];
        document.artwork.occurrences.get_mut(second).unwrap().opacity = 3.;
        let (before, revision) = (document.artwork.clone(), document.revision);
        assert!(document.apply(Edit::Batch(vec![opacity(&document, first, 0.5), opacity(&document, first, 2.)])).is_err());
        assert_eq!((&document.artwork, document.revision), (&before, revision));
        let inverse = document.apply(Edit::Batch(vec![opacity(&document, first, 0.5)])).unwrap();
        assert_eq!(document.artwork.occurrences.get(first).unwrap().opacity, 0.5);
        document.apply(inverse).unwrap();
        assert_eq!(document.artwork, before);
    }
    fn blend(document: &Document, value: BlendSpace) -> Edit {
        let mut c = document.composition().clone();
        c.blend = value;
        Edit::Composition(
            RecordChange::replace(
                &document.artwork.compositions,
                document.artwork.root,
                Some(c),
            )
            .unwrap(),
        )
    }
    #[test]
    fn changing_the_blend_space_is_one_undo_step_that_keeps_every_pixel() {
        let d = document([64; 2]);
        let mut editor = Editor::new(d.clone());
        let edit = blend(&d, BlendSpace::Perceptual);
        assert!(edit.changes_image(&d));
        editor.perform(edit).unwrap();
        assert_eq!(
            editor.document().composition().blend,
            BlendSpace::Perceptual
        );
        assert_eq!(editor.document().artwork.paint, d.artwork.paint);
        editor.undo().unwrap();
        assert_eq!(editor.document().artwork, d.artwork);
        assert!(!editor.can_undo());
        let mut float = document([64; 2]);
        float
            .artwork
            .compositions
            .get_mut(float.artwork.root)
            .unwrap()
            .color
            .depth = color::SampleDepth::F16;
        let edit = blend(&float, BlendSpace::Perceptual);
        assert!(Editor::new(float).perform(edit).is_err());
    }
    fn point(pressure: f32) -> StrokePoint {
        StrokePoint {
            position: Point { x: 12., y: 14. },
            pressure,
            tilt: [0.; 2],
            twist: 0.,
            elapsed_micros: 0,
        }
    }
    #[test]
    fn stroke_clamps_pressure_and_precomputes_bounds() {
        let stroke = Stroke::new(
            StrokeId(1),
            SourceTarget::Paint(Handle::from_index(0)),
            StrokeTool::Brush,
            BrushSnapshot::default(),
            vec![point(2.)],
        )
        .unwrap();
        assert_eq!(stroke.points[0].pressure, 1.);
        assert!(!stroke.bounds.is_empty());
    }
    #[test]
    fn edit_history_restores_exact_revision_identity() {
        let mut editor = Editor::new(document([1024, 1536]));
        let target = editor.document().working.target.unwrap();
        let before = editor.document().target_raster(target).unwrap().clone();
        let after = raster::RasterRevision::pending();
        editor
            .perform(Edit::SetRaster {
                target,
                revision: after.clone(),
            })
            .unwrap();
        editor.undo().unwrap();
        assert_eq!(editor.document().target_raster(target), Some(&before));
        editor.redo().unwrap();
        assert_eq!(editor.document().target_raster(target), Some(&after));
        let snapshot = editor.document().clone();
        editor
            .amend(Edit::SetRaster { target, revision: raster::RasterRevision::pending() })
            .unwrap();
        assert_eq!(snapshot.target_raster(target), Some(&after));
        editor.undo().unwrap();
        assert_eq!(editor.document().target_raster(target), Some(&before));
    }
    #[test]
    fn history_is_bounded_and_keeps_the_newest_exact_states() {
        let mut editor = Editor::new(document([256; 2]).with_memory(DocumentMemory::new(MemoryBudget::with_facts(Default::default()), None)));
        let h = editor.document().working.occurrence.unwrap();
        for i in 0..400 {
            editor
                .perform(opacity(editor.document(), h, i as f32 / 400.))
                .unwrap();
        }
        assert_eq!(editor.undo.len(), 256);
        assert_eq!(
            editor
                .document()
                .artwork
                .occurrences
                .get(h)
                .unwrap()
                .opacity,
            399. / 400.
        );
        for _ in 0..256 {
            assert!(editor.undo().unwrap());
        }
        assert!(!editor.undo().unwrap());
        assert_eq!(
            editor
                .document()
                .artwork
                .occurrences
                .get(h)
                .unwrap()
                .opacity,
            143. / 400.
        );
        for _ in 0..256 {
            assert!(editor.redo().unwrap());
        }
        assert_eq!(
            editor
                .document()
                .artwork
                .occurrences
                .get(h)
                .unwrap()
                .opacity,
            399. / 400.
        );
        let target = editor.document().working.target.unwrap();
        for _ in 0..8 {
            editor
                .perform(Edit::SetRaster {
                    target,
                    revision: raster::RasterRevision::pending(),
                })
                .unwrap();
        }
        assert!(editor.undo.len() <= 2);
    }
    #[test]
    fn project_checkpoint_tracks_undo_branches_not_navigation() {
        let mut editor = Editor::new(document([64; 2]));
        let initial = editor.checkpoint();
        let target = editor.document().working.target.unwrap();
        editor
            .perform(Edit::SetRaster {
                target,
                revision: raster::RasterRevision::pending(),
            })
            .unwrap();
        let saved = editor.checkpoint();
        assert_ne!(initial, saved);
        let mut working = editor.document().working.clone();
        working.occurrence = Some(editor.document().scene().order()[1]);
        working.target = None;
        editor.perform(Edit::Working(working)).unwrap();
        let mut working = editor.document().working.clone();
        working.selection = Some(Selection::full());
        editor.perform(Edit::Working(working)).unwrap();
        assert_eq!(editor.checkpoint(), saved);
        editor.undo().unwrap();
        assert_eq!(editor.checkpoint(), saved);
        editor.undo().unwrap();
        assert_eq!(editor.checkpoint(), initial);
        editor.redo().unwrap();
        assert_eq!(editor.checkpoint(), saved);
        editor.undo().unwrap();
        let h = editor.document().scene().order()[0];
        let mut occurrence = editor
            .document()
            .artwork
            .occurrences
            .get(h)
            .unwrap()
            .clone();
        occurrence.reference = true;
        editor
            .perform(Edit::Occurrence(
                RecordChange::replace(&editor.document().artwork.occurrences, h, Some(occurrence))
                    .unwrap(),
            ))
            .unwrap();
        assert_ne!(editor.checkpoint(), saved);
        assert_ne!(editor.checkpoint(), initial);
    }
    #[test]
    fn saved_selection_navigation_keeps_authored_visibility_and_restores_working_overrides() {
        let mut d=document([64;2]);let paint=d.working.occurrence.unwrap();
        let saved=RecordChange::insert(&d.artwork.selections,SavedSelection {selection:Selection::full(),});
        let value=Occurrence::new(OccurrenceContent::Selection(saved.handle),"Saved coverage");
        let occurrence=RecordChange::insert(&d.artwork.occurrences,value);let handle=occurrence.handle;
        let stack=d.composition().result;let mut membership=d.artwork.stacks.get(stack).unwrap().clone();membership.entries.insert(0,handle);
        let membership=RecordChange::replace(&d.artwork.stacks,stack,Some(membership)).unwrap();
        d.apply(Edit::Batch(vec![Edit::SavedSelection(saved),Edit::Occurrence(occurrence),Edit::Stack(membership)])).unwrap();
        let mut editor=Editor::new(d);editor.perform(opacity(editor.document(),paint,0.7)).unwrap();editor.undo().unwrap();
        let authored=editor.document().artwork.clone();let checkpoint=editor.checkpoint();
        editor.perform(editor.document().select_occurrence_edit(handle).unwrap()).unwrap();
        assert!(editor.document().effective_visibility(handle));
        assert!(editor.document().artwork.occurrences.get(handle).unwrap().visible);
        assert_eq!(editor.document().artwork,authored);assert_eq!(editor.checkpoint(),checkpoint);assert!(editor.can_redo());assert!(!editor.can_undo());
        assert_eq!(*editor.capture(0,EvaluationContext::default()).unwrap().artwork,authored);
        let mut working=editor.document().working.clone();working.selection_overlays.visibility.insert(paint,false);
        editor.perform(Edit::Working(working)).unwrap();assert!(!editor.document().working.selection_overlays.visibility.contains_key(&paint));
        editor.perform(editor.document().select_occurrence_edit(paint).unwrap()).unwrap();
        assert!(!editor.document().effective_visibility(handle));assert_eq!(editor.document().artwork,authored);assert_eq!(editor.checkpoint(),checkpoint);assert!(editor.can_redo());
        editor.perform(editor.document().delete_layers_edit(&[handle]).unwrap()).unwrap();
        assert!(!editor.document().working.selection_overlays.visibility.contains_key(&handle));
        editor.undo().unwrap();
        assert_eq!(editor.document().working.selection_overlays.visibility.get(&handle),Some(&false));
        assert_eq!(editor.document().artwork,authored);
    }
    #[test]
    fn every_occurrence_can_be_deleted_and_restored() {
        let mut d = document([800; 2]);
        let initial = d.artwork.clone();
        let active = d.working.clone();
        let occurrences = d.scene().order().to_vec();
        let paint = d.apply(d.delete_layers_edit(&[occurrences[0]]).unwrap()).unwrap();
        assert_eq!(d.working.occurrence,Some(occurrences[1]));
        let paper = d.apply(d.delete_layers_edit(&[occurrences[1]]).unwrap()).unwrap();
        assert!(d.scene().order().is_empty());
        assert_eq!(d.working.occurrence,None);
        assert_eq!(d.working.target,None);
        d.apply(paper).unwrap();
        d.apply(paint).unwrap();
        assert_eq!(d.artwork,initial);
        assert_eq!(d.working.occurrence,active.occurrence);
        assert_eq!(d.working.target,active.target);
    }
    #[test]
    fn batch_admission_is_atomic_and_rebuilds_scene_once() {
        let mut d = document([64; 2]);
        let before = d.clone();
        let h = d.scene().order()[0];
        let invalid = RecordChange {
            handle: h,
            id: PortableId::random(),
            value: None,
        };
        assert!(
            d.apply(Edit::Batch(vec![
                opacity(&d, h, 0.3),
                Edit::Occurrence(invalid)
            ]))
            .is_err()
        );
        assert_eq!(d, before);
        let index = d.scene_index.clone();
        d.apply(opacity(&d, h, 0.3)).unwrap();
        assert!(Arc::ptr_eq(&d.scene_index, &index));
    }
    #[test]
    fn foreign_same_identity_documents_have_distinct_runtime_owners_and_capture_roots() {
        let mut editor = Editor::new(document([64; 2]));
        let first = editor.capture(7, EvaluationContext::default()).unwrap();
        assert!(first.artwork.paint.same_root(&editor.document().artwork.paint));
        assert_eq!(first.checkpoint.owner,editor.document().owner);
        let other = Document::from_artwork(editor.document().artwork.clone()).unwrap();
        assert_eq!(editor.document().artwork.id, other.artwork.id);
        assert_ne!(editor.document().owner, other.owner);
        let target = editor.document().working.target.unwrap();
        editor
            .perform(Edit::SetRaster {
                target,
                revision: raster::RasterRevision::pending(),
            })
            .unwrap();
        let SourceTarget::Paint(h) = target else {
            panic!()
        };
        assert_ne!(
            first.artwork.paint.get(h).unwrap().raster,
            *editor.document().target_raster(target).unwrap()
        );
        assert_ne!(first.checkpoint.edit_checkpoint, editor.checkpoint());
        assert!(other.working.selection.is_none());
    }
    #[test]
    fn view_origin_history_uses_relative_signed_displacements() {
        let mut d=document([64;2]);
        for shift in [[11,-5],[7,3]] {
            let before=d.working.view_origin;
            let mut working=d.working.clone();
            working.view_origin=offsets::checked_add(before,shift).unwrap();
            let edit=Edit::Batch(vec![Edit::Working(working)]);
            assert_eq!(edit.view_origin_shift(before),Some(shift));
            let inverse=d.apply(edit).unwrap();
            assert_eq!(inverse.view_origin_shift(d.working.view_origin),Some(shift.map(|v|-v)));
        }
        assert_eq!(blend(&d,BlendSpace::Perceptual).view_origin_shift(d.working.view_origin),None);
    }
    #[test]
    fn brush_colors_preserve_finite_extended_rgb_and_validate_coverage_separately() {
        let mut brush = BrushSnapshot { color_rgba_linear: [-0.3, 1.4, 0.7, 0.37], ..Default::default() };
        brush.color_dynamics.secondary_color_rgba_linear = [1.2, -0.1, 0.8, 1. / 65535.];
        brush.validate().unwrap();
        for secondary in [false, true] {
            for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                let mut bad = brush.clone();
                if secondary {
                    bad.color_dynamics.secondary_color_rgba_linear[0] = invalid;
                } else {
                    bad.color_rgba_linear[0] = invalid;
                }
                assert!(bad.validate().is_err());
            }
            for invalid in [-0.01, 1.01, f32::NAN] {
                let mut bad = brush.clone();
                if secondary {
                    bad.color_dynamics.secondary_color_rgba_linear[3] = invalid;
                } else {
                    bad.color_rgba_linear[3] = invalid;
                }
                assert!(bad.validate().is_err());
            }
        }
    }

    #[test]
    fn stamp_settings_deserialize_legacy_defaults_and_validate() {
        let legacy_grain: BrushGrain = serde_json::from_str(r#"{"depth":0.6}"#).unwrap();
        assert_eq!(legacy_grain, BrushGrain::paper(0.6));
        let legacy_rendering: BrushRendering = serde_json::from_str(
            r#"{"blend_mode":"Normal","accumulation":"Flow","alpha_threshold":0.0,"wet_edge":0.0,"burnt_edge":0.0,"edge_width":0.0,"edge_after_stroke":false}"#,
        )
        .unwrap();
        assert!(legacy_rendering.anti_aliasing);
        let legacy_path: BrushPath = serde_json::from_str(
            r#"{"spacing_jitter":0.0,"jitter_along":0.0,"jitter_across":0.0,"falloff_distance":0.0,"continuous_rate_hz":0.0}"#,
        )
        .unwrap();
        assert!(!legacy_path.scatter_radial);
        assert_eq!(legacy_path.particle_bias, 0.0);
        assert_eq!(legacy_path.fade_steps, 0);
        assert_eq!(legacy_path.spacing_offset_px, 0.0);
        let legacy_shape: BrushShape = serde_json::from_str(
            r#"{"count":1,"count_jitter":0.0,"size_jitter":0.0,"rotation_jitter":0.0,"follow_direction":0.0,"follow_tilt":0.0,"follow_twist":0.0,"flip_x_probability":0.0,"flip_y_probability":0.0}"#,
        )
        .unwrap();
        assert!(!legacy_shape.initial_direction);
        assert_eq!(legacy_shape.tilt_gradation, 0.0);

        let mut stamp = default_brush(DefaultBrushPreset::Paintbrush);
        assert!(stamp.is_stamp());
        assert!(default_brush(DefaultBrushPreset::SoftEraser).is_stamp());
        assert!(default_brush(DefaultBrushPreset::Spray).is_stamp());
        assert!(default_brush(DefaultBrushPreset::MultiplyGlaze).is_stamp());
        assert!(!default_brush(DefaultBrushPreset::Pencil).is_stamp());
        stamp.rendering.accumulation = BrushAccumulation::Max;
        stamp.rendering.blend_mode = BrushBlendMode::Behind;
        stamp.rendering.anti_aliasing = false;
        stamp.grain = Some(BrushGrain {
            depth: 0.75,
            texture: Some(AssetId::from("grain:test")),
            placement: GrainPlacement::PerStroke,
            mode: GrainBlendMode::Height,
            scale: 2.0,
            rotation_radians: 0.5,
            brightness: -0.2,
            contrast: 0.3,
            invert: true,
            offset_jitter: true,
            scale_with_size: 0.5,
            rotate_with_stroke: -0.5,
            tilt_size_compression: true,
            ..BrushGrain::paper(0.75)
        });
        stamp.path.fade_steps = 40;
        stamp.path.spacing_offset_px = 0.5;
        stamp.shape.initial_direction = true;
        stamp.validate().unwrap();
        let mut invalid_offset = stamp.clone();
        invalid_offset.path.spacing_offset_px = -0.1;
        assert!(invalid_offset.validate().is_err());
        invalid_offset.path.spacing_offset_px = 16.5;
        assert!(invalid_offset.validate().is_err());
        let roundtrip: BrushSnapshot =
            serde_json::from_slice(&serde_json::to_vec(&stamp).unwrap()).unwrap();
        assert_eq!(roundtrip, stamp);

        let mut bad_grain = stamp.clone();
        bad_grain.grain.as_mut().unwrap().scale = 0.01;
        bad_grain.validate().unwrap();
        bad_grain.grain.as_mut().unwrap().scale = MIN_GRAIN_SCALE * 0.5;
        assert!(bad_grain.validate().is_err());
        let mut bad_bias = stamp.clone();
        bad_bias.path.particle_bias = 1.5;
        assert!(bad_bias.validate().is_err());
        let mut bad_fade = stamp.clone();
        bad_fade.path.fade_steps = 100_001;
        assert!(bad_fade.validate().is_err());
        let bad_mask_contact = BrushSnapshot {
            tip: BrushTip::Mask(AssetId::from("test:mask-tip")),
            contact: Some(BrushContact::default()),
            ..BrushSnapshot::default()
        };
        assert_eq!(bad_mask_contact.validate(), Err(BrushError::InvalidAdvanced));
        let mut even_pencil = default_brush(DefaultBrushPreset::Pencil);
        even_pencil.rendering.accumulation = BrushAccumulation::Uniform;
        assert_eq!(even_pencil.validate(), Err(BrushError::InvalidAdvanced));
        let ok_mask_stamp = BrushSnapshot {
            tip: BrushTip::Mask(AssetId::from("test:mask-tip")),
            ..BrushSnapshot::default()
        };
        ok_mask_stamp.validate().unwrap();
        default_brush(DefaultBrushPreset::WatercolorWash).normalized_for_mask().validate().unwrap();
    }

    #[test]
    fn a_mask_copy_keeps_hard_edges_and_the_overlap_of_ink() {
        use AntiAliasingStrength::{Strong, Weak};
        for (preset, anti_aliasing, anti_aliasing_strength, accumulation) in [
            (DefaultBrushPreset::GPen, true, Weak, BrushAccumulation::Uniform),
            (DefaultBrushPreset::GPen, true, Strong, BrushAccumulation::Uniform),
            (DefaultBrushPreset::GPen, false, Weak, BrushAccumulation::Uniform),
            (DefaultBrushPreset::Paintbrush, false, Weak, BrushAccumulation::Flow),
            (DefaultBrushPreset::Paintbrush, true, Strong, BrushAccumulation::Flow),
        ] {
            let mut brush = default_brush(preset);
            brush.rendering = BrushRendering { anti_aliasing, anti_aliasing_strength, accumulation: BrushAccumulation::Uniform, ..Default::default() };
            assert_eq!(brush.normalized_for_mask().rendering, BrushRendering { anti_aliasing, anti_aliasing_strength, accumulation, ..Default::default() }, "{preset:?}");
        }
    }

    #[test]
    fn a_contact_saved_with_removed_settings_opens_without_them() {
        let contact = default_brush(DefaultBrushPreset::Fude).contact.unwrap();
        let mut saved = serde_json::to_value(contact).unwrap();
        let bristles = serde_json::json!({ "texture_scale": 1.0, "splay": 0.65, "load": 0.8, "streak_rgba_linear": [0.02, 0.02, 0.018, 1.0] });
        for (key, value) in [("pooling", 0.8.into()), ("breakup", 0.6.into()), ("breakup_speed", 12.into()), ("bristles", bristles)] {
            assert!(saved.as_object_mut().unwrap().insert(key.into(), value).is_none(), "{key} is not written");
        }
        assert_eq!(serde_json::from_value::<BrushContact>(saved).unwrap(), contact);
    }

    #[test]
    fn amend_backed_updates_memory_inventory_on_grow_to_zero_idle() {
        let budget = MemoryBudget::with_facts(Default::default());
        let doc = document([512, 256]).with_memory(DocumentMemory::new(budget.clone(), None));
        let target = doc.drawing_target().unwrap();
        let before = doc.target_raster(target).unwrap().clone();
        let descriptor = raster::RasterPlane::Color.descriptor(doc.composition().color);
        let mut editor = Editor::new(doc);
        editor.flush_memory();
        assert!(!editor.memory_report_pending());
        let baseline_ram = budget.snapshot().ram_pinned_bytes;
        let baseline_retained = editor.retained_tiles().total_bytes();

        let mut grown_data = raster::RasterData::default();
        let pixels: Vec<u8> = (0..(256 * 256 * 4)).map(|i| (i * 31) as u8).collect();
        let blob = raster::TileBlob::encode(descriptor, &pixels).unwrap();
        let tile = raster::RasterTile::backed(blob);
        grown_data.tiles.insert(
            raster::TileKey { plane: raster::RasterPlane::Color, coordinate: [0, 0] },
            tile.clone(),
        );
        grown_data.tiles.insert(
            raster::TileKey { plane: raster::RasterPlane::Color, coordinate: [1, 0] },
            tile,
        );
        let grown = raster::RasterRevision::backed(grown_data);
        editor
            .perform(Edit::SetRaster { target, revision: grown })
            .unwrap();
        editor.flush_memory();
        let grown_ram = budget.snapshot().ram_pinned_bytes;
        let grown_retained = editor.retained_tiles().total_bytes();
        assert!(grown_ram > baseline_ram);
        assert!(grown_retained > baseline_retained);
        assert_eq!(editor.document().saved_tiles_replacing(target, &before), 0);

        editor.amend_backed(target, before.clone()).unwrap();
        assert!(editor.memory_report_pending() || budget.snapshot().ram_pinned_bytes < grown_ram);
        editor.flush_memory();
        assert!(editor.retained_tiles().total_bytes() < grown_retained);
        assert!(editor.retained_tiles().total_bytes() <= baseline_retained + 1024);
        assert!(budget.snapshot().ram_pinned_bytes < grown_ram);
        assert!(budget.snapshot().ram_pinned_bytes <= baseline_ram + 1024);
        assert_eq!(editor.document().target_raster(target), Some(&before));
        assert!(editor.undo().unwrap());
        assert_eq!(editor.document().target_raster(target), Some(&before));
    }

    #[test]
    fn stock_presets_default_to_color_panel_and_detect_second_color_uses() {
        for preset in DefaultBrushPreset::ALL {
            let brush = default_brush(preset);
            assert_eq!(brush.color_dynamics.secondary_color_source, SecondColorSource::ColorPanel, "{preset:?}");
        }
        assert!(default_brush(DefaultBrushPreset::DoubleLoadedAcrylicFlat).uses_second_color());
        assert!(!default_brush(DefaultBrushPreset::GPen).uses_second_color());
        assert!(!default_brush(DefaultBrushPreset::Paintbrush).uses_second_color());
        assert!(!default_brush(DefaultBrushPreset::Smudge).uses_second_color());
        assert!(!default_brush(DefaultBrushPreset::LiquifyPush).uses_second_color());

        let mut jittered = default_brush(DefaultBrushPreset::Paintbrush);
        jittered.color_dynamics.stamp_secondary_jitter = 0.25;
        assert!(jittered.uses_second_color());

        let mut mapped = default_brush(DefaultBrushPreset::Paintbrush);
        mapped.mappings = Arc::from([BrushMapping {
            sensor: BrushSensor::Pressure,
            target: BrushTarget::SecondaryColor,
            combine: BrushCombine::Add,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: 0.5,
            output_bias: 0.0,
            curve: BrushCurve::LINEAR, rule: None,
        }]);
        assert!(mapped.uses_second_color());

        let encoded = serde_json::to_value(BrushColorDynamics::default()).unwrap();
        assert!(encoded.get("secondary_color_source").is_none());
        let brush_mode = BrushColorDynamics {
            secondary_color_source: SecondColorSource::Brush,
            ..Default::default()
        };
        let encoded_brush = serde_json::to_value(brush_mode).unwrap();
        assert_eq!(encoded_brush["secondary_color_source"], "brush");
        assert_eq!(serde_json::from_value::<BrushColorDynamics>(encoded_brush).unwrap(), brush_mode);
    }

    #[test]
    fn stroke_aligned_texture_and_contact_saved_compat_and_validation() {
        assert_eq!(GrainPlacement::FollowsStroke as u8, 3);
        assert_eq!(GrainBlendMode::Contact as u8, 25);
        assert_eq!(GrainBlendMode::from_u8(25), Some(GrainBlendMode::Contact));
        assert_eq!(BrushSensor::StrokeDiameters.natural_range(), (0.0, 15.0));

        let new_keys = [
            "contact_fill",
            "interior_streaks",
            "edge_softness",
            "texture_width",
            "spread_with_pressure",
            "repeat_length",
            "start_at_stroke_start",
            "repeat_across",
            "gaps_stay_empty",
            "contact_gain",
            "contact_contrast",
            "contact_rim_relief",
            "contact_rim_fade",
            "paper_tooth",
        ];
        for grain in [BrushGrain::default(), BrushGrain::paper(0.6)] {
            let encoded = serde_json::to_value(&grain).unwrap();
            let obj = encoded.as_object().unwrap();
            for key in new_keys {
                assert!(!obj.contains_key(key), "default grain must omit {key}");
            }
        }

        let old_json = serde_json::json!({
            "depth": 0.5,
            "texture": null,
            "placement": "CanvasFixed",
            "mode": "Multiply",
            "scale": 1.0,
            "rotation_radians": 0.0,
            "brightness": 0.0,
            "contrast": 0.0,
            "invert": false,
            "offset_jitter": false,
            "scale_with_size": 0.0,
            "rotate_with_stroke": 0.0,
            "tilt_size_compression": false
        });
        let loaded: BrushGrain = serde_json::from_value(old_json).unwrap();
        assert_eq!(loaded.contact_fill, 1.0);
        assert_eq!(loaded.interior_streaks, 0.0);
        assert_eq!(loaded.edge_softness, DEFAULT_EDGE_SOFTNESS);
        assert_eq!(loaded.texture_width, 1.0);
        assert_eq!(loaded.spread_with_pressure, 0.0);
        assert_eq!(loaded.repeat_length, DEFAULT_REPEAT_LENGTH);
        assert!(!loaded.start_at_stroke_start && !loaded.repeat_across && !loaded.gaps_stay_empty);
        assert_eq!(loaded.contact_gain, 1.0);
        assert_eq!(loaded.contact_contrast, 1.0);
        assert_eq!(loaded.contact_rim_relief, DEFAULT_CONTACT_RIM_RELIEF);
        assert_eq!(loaded.contact_rim_fade, DEFAULT_CONTACT_RIM_FADE);
        assert_eq!(loaded.paper_tooth, 0.0);

        for bad_pt in [serde_json::json!("rough"), serde_json::json!(null), serde_json::json!(true), serde_json::json!(-0.5), serde_json::json!(1.5)] {
            let sibling_check = serde_json::json!({
                "depth": 0.7,
                "placement": "FollowsStroke",
                "mode": "Contact",
                "contact_contrast": 1.3,
                "interior_streaks": 0.06,
                "paper_tooth": bad_pt
            });
            let rec: BrushGrain = serde_json::from_value(sibling_check).unwrap();
            assert_eq!(rec.paper_tooth, 0.0);
            assert_eq!(rec.placement, GrainPlacement::FollowsStroke);
            assert_eq!(rec.mode, GrainBlendMode::Contact);
            assert_eq!(rec.contact_contrast, 1.3);
            assert_eq!(rec.interior_streaks, 0.06);
        }

        let corrupt = serde_json::json!({
            "depth": 0.4,
            "placement": "FuturePlacement",
            "mode": "FutureMode",
            "contact_fill": "wide",
            "interior_streaks": {},
            "edge_softness": false,
            "texture_width": [],
            "spread_with_pressure": "high",
            "repeat_length": "long",
            "start_at_stroke_start": 42,
            "repeat_across": "yes",
            "gaps_stay_empty": 9
        });
        let recovered: BrushGrain = serde_json::from_value(corrupt).unwrap();
        assert_eq!(recovered.placement, GrainPlacement::CanvasFixed);
        assert_eq!(recovered.mode, GrainBlendMode::Multiply);
        assert_eq!(recovered.contact_fill, 1.0);
        assert_eq!(recovered.edge_softness, DEFAULT_EDGE_SOFTNESS);
        assert_eq!(recovered.repeat_length, DEFAULT_REPEAT_LENGTH);
        assert!(!recovered.start_at_stroke_start && !recovered.repeat_across && !recovered.gaps_stay_empty);

        let custom = BrushGrain {
            placement: GrainPlacement::FollowsStroke,
            mode: GrainBlendMode::Contact,
            contact_fill: 1.4,
            interior_streaks: 0.12,
            edge_softness: 0.12,
            texture_width: 1.6,
            spread_with_pressure: 0.9,
            repeat_length: 14.0,
            start_at_stroke_start: true,
            repeat_across: true,
            gaps_stay_empty: true,
            contact_gain: 1.4,
            contact_contrast: 1.3,
            contact_rim_relief: 0.25,
            contact_rim_fade: 0.15,
            paper_tooth: 0.65,
            ..BrushGrain::paper(0.6)
        };
        let encoded = serde_json::to_value(&custom).unwrap();
        assert_eq!(serde_json::from_value::<BrushGrain>(encoded).unwrap(), custom);

        let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
        brush.grain = Some(custom.clone());
        brush.mappings = Arc::from([
            BrushMapping {
                sensor: BrushSensor::StrokeDiameters,
                target: BrushTarget::GrainFillGaps,
                combine: BrushCombine::Multiply,
                input_min: 0.0,
                input_max: 10.0,
                output_scale: -0.5,
                output_bias: 1.0,
                curve: BrushCurve::LINEAR, rule: None,
            },
            BrushMapping {
                sensor: BrushSensor::StrokeDiameters,
                target: BrushTarget::GrainInteriorStreaks,
                combine: BrushCombine::Add,
                input_min: 0.0,
                input_max: 1.0,
                output_scale: 0.12,
                output_bias: 0.0,
                curve: BrushCurve::LINEAR, rule: None,
            },
            BrushMapping {
                sensor: BrushSensor::Pressure,
                target: BrushTarget::GrainEdgeSoftness,
                combine: BrushCombine::Multiply,
                input_min: 0.0,
                input_max: 1.0,
                output_scale: 0.5,
                output_bias: 0.5,
                curve: BrushCurve::LINEAR, rule: None,
            },
            BrushMapping {
                sensor: BrushSensor::Pressure,
                target: BrushTarget::GrainTextureWidth,
                combine: BrushCombine::Multiply,
                input_min: 0.0,
                input_max: 1.0,
                output_scale: 0.5,
                output_bias: 0.8,
                curve: BrushCurve::LINEAR, rule: None,
            },
        ]);
        assert!(brush.validate().is_ok());

        for mutate in [
            |g: &mut BrushGrain| g.contact_fill = -0.1,
            |g: &mut BrushGrain| g.contact_fill = 4.5,
            |g: &mut BrushGrain| g.interior_streaks = 1.1,
            |g: &mut BrushGrain| g.edge_softness = 0.001,
            |g: &mut BrushGrain| g.texture_width = 0.01,
            |g: &mut BrushGrain| g.spread_with_pressure = 2.5,
            |g: &mut BrushGrain| g.repeat_length = 0.1,
            |g: &mut BrushGrain| g.contact_gain = 5.0,
            |g: &mut BrushGrain| g.contact_contrast = -0.1,
            |g: &mut BrushGrain| g.contact_rim_relief = 3.0,
            |g: &mut BrushGrain| g.contact_rim_fade = 0.001,
            |g: &mut BrushGrain| g.paper_tooth = -0.01,
            |g: &mut BrushGrain| g.paper_tooth = 1.01,
            |g: &mut BrushGrain| g.paper_tooth = f32::NAN,
            |g: &mut BrushGrain| g.paper_tooth = f32::INFINITY,
        ] {
            let mut bad = brush.clone();
            mutate(bad.grain.as_mut().unwrap());
            assert!(bad.validate().is_err());
        }

        for (native, placement, mode, has_source, pt, want) in [
            (true, GrainPlacement::CanvasFixed, GrainBlendMode::Contact, true, 0.65, true),
            (true, GrainPlacement::Moving, GrainBlendMode::Contact, true, 0.65, true),
            (true, GrainPlacement::FollowsStroke, GrainBlendMode::Contact, true, 0.65, true),
            (true, GrainPlacement::FollowsStroke, GrainBlendMode::Contact, true, 0.0, false),
            (true, GrainPlacement::PerStroke, GrainBlendMode::Contact, true, 0.65, false),
            (true, GrainPlacement::CanvasFixed, GrainBlendMode::Multiply, true, 0.65, false),
            (false, GrainPlacement::CanvasFixed, GrainBlendMode::Contact, true, 0.65, false),
            (true, GrainPlacement::CanvasFixed, GrainBlendMode::Contact, false, 0.65, false),
        ] {
            let g = BrushGrain { placement, mode, paper_tooth: pt, ..BrushGrain::paper(1.0) };
            let eg = StampGrainEligibility::resolve(native, Some(&g), has_source, false, BrushAccumulation::Flow, false);
            assert_eq!(eg.paper_tooth, want, "{native} {placement:?} {mode:?} {has_source} {pt}");
        }
    }

    #[test]
    fn follows_live_color_matches_brush_capabilities() {
        use DefaultBrushPreset::*;
        for preset in [Paintbrush, Airbrush, Pencil, GPen, DryScumble] {
            assert!(default_brush(preset).follows_live_color(), "{preset:?} follows color live");
        }
        assert!(default_brush(DryScumble).has_strength_scaled_cutoff());
        for excluded in [Smudge, LiquifyPush, CloneStamp, WatercolorWash, TexturedSmear] {
            assert!(!default_brush(excluded).follows_live_color(), "{excluded:?} does not follow color live");
        }
        let mut mul_stamp = default_brush(Paintbrush);
        mul_stamp.second_brush = Some(BrushSecond { join: SecondBrushJoin::Multiply, strength: 1., ..Default::default() });
        assert!(mul_stamp.follows_live_color());
        let mut normal_stamp = default_brush(Paintbrush);
        normal_stamp.second_brush = Some(BrushSecond { join: SecondBrushJoin::Normal, strength: 1., ..Default::default() });
        assert!(!normal_stamp.follows_live_color());
        let mut mul_pointwise = default_brush(Pencil);
        mul_pointwise.second_brush = Some(BrushSecond { join: SecondBrushJoin::Multiply, strength: 1., ..Default::default() });
        assert!(mul_pointwise.active_second_brush().is_none() && mul_pointwise.follows_live_color());
        let mut two_ink = default_brush(Paintbrush);
        two_ink.tip_colors = Arc::from([Some(PictureColor::SecondColor)]);
        assert!(two_ink.active_two_ink() && !two_ink.follows_live_color());
    }

    #[test]
    fn stroke_ink_tip_shape_angle_interpolation_and_bounds() {
        let mut brush = default_brush(DefaultBrushPreset::Airbrush);
        brush.tip = BrushTip::AnalyticEllipse;
        brush.diameter = 40.0;
        brush.hardness = 0.8;
        brush.aspect = 1.0;
        brush.angle_radians = 0.0;
        brush.mappings = Arc::from([]);

        let wash = default_brush(DefaultBrushPreset::WatercolorWash);
        assert_eq!(StrokeInkTip::with_aspect(2.0).normalize(&wash), StrokeInkTip::with_aspect(2.0));
        assert!(StrokeInkTip::with_angle(1.0).normalize(&wash).is_empty());
        assert_eq!(StrokeInkTip::with_hardness(0.2).normalize(&wash), StrokeInkTip::with_hardness(0.2));
        assert!(StrokeInkTip { mask: StrokeInkTip::PLACEMENT, scatter: [0.5, 0.5], shift: [0.2, -0.2], ..Default::default() }.normalize(&wash).is_empty());
        let mut chisel = default_brush(DefaultBrushPreset::WatercolorWash);
        chisel.aspect = 3.0;
        chisel.wet_mix.dilution = 1.0;
        let norm_round_dil = StrokeInkTip { mask: StrokeInkTip::ALL, hardness: 0.1, aspect: 2.0, angle: 0.5, scatter: [0.5, 0.5], shift: [0.2, -0.2] }.normalize(&chisel);
        assert_eq!(norm_round_dil.mask, StrokeInkTip::ASPECT | StrokeInkTip::HARDNESS);
        assert_eq!(norm_round_dil.aspect(), Some(2.0));
        assert_eq!(norm_round_dil.hardness(), Some(0.1));
        assert_eq!(norm_round_dil.angle(), None);
        for preset in [DefaultBrushPreset::FlatWash, DefaultBrushPreset::Filbert] {
            let b = default_brush(preset);
            assert!(b.shape.watercolor_tip.is_chisel());
            let n = StrokeInkTip { mask: StrokeInkTip::ALL, hardness: 0.1, aspect: 2.0, angle: 0.5, scatter: [0.5, 0.5], shift: [0.2, -0.2] }.normalize(&b);
            assert_eq!(n.mask, StrokeInkTip::ANGLE | StrokeInkTip::HARDNESS, "{preset:?}");
            assert_eq!(n.angle(), Some(0.5));
            assert_eq!(n.hardness(), Some(0.1));
        }
        for preset in [DefaultBrushPreset::Mop, DefaultBrushPreset::Rigger] {
            let b = default_brush(preset);
            assert!(!b.shape.watercolor_tip.is_chisel());
            let n = StrokeInkTip { mask: StrokeInkTip::ALL, hardness: 0.1, aspect: 2.0, angle: 0.5, scatter: [0.5, 0.5], shift: [0.2, -0.2] }.normalize(&b);
            assert_eq!(n.mask, StrokeInkTip::HARDNESS, "{preset:?}");
        }

        let pencil = default_brush(DefaultBrushPreset::Pencil);
        let norm_p = StrokeInkTip { mask: StrokeInkTip::ALL, hardness: 0.2, aspect: 2.5, angle: 0.4, scatter: [0.5, 0.5], shift: [0.2, -0.2] }.normalize(&pencil);
        assert_eq!(norm_p.mask, StrokeInkTip::ASPECT | StrokeInkTip::ANGLE);
        assert_eq!(norm_p.hardness(), None);
        assert_eq!(norm_p.aspect(), Some(2.5));
        assert_eq!(norm_p.angle(), Some(0.4));

        let down = StrokeInk::from_brush(&brush);
        let dtip = brush.down_tip();
        let a4 = StrokeInk { tip: StrokeInkTip::with_aspect(4.0), ..down };
        let mid_1_4 = down.lerp(a4, 0.5, color::RgbSpace::Srgb, dtip);
        assert!((mid_1_4.tip.aspect().unwrap() - 1.6).abs() < 1e-5);
        assert_eq!(down.lerp(a4, 0.0, color::RgbSpace::Srgb, dtip), down);
        assert_eq!(down.lerp(a4, 1.0, color::RgbSpace::Srgb, dtip), a4);
        assert_eq!(a4.lerp(a4, 0.5, color::RgbSpace::Srgb, dtip), a4);

        let a_opp = StrokeInk { tip: StrokeInkTip::with_aspect(0.25), ..down };
        let mid_opp = down.lerp(a_opp, 0.5, color::RgbSpace::Srgb, dtip);
        assert!((mid_opp.tip.aspect().unwrap() - 0.625).abs() < 1e-5);
        let back_to_circle = a_opp.lerp(down, 0.5, color::RgbSpace::Srgb, dtip);
        assert!((back_to_circle.tip.aspect().unwrap() - 0.625).abs() < 1e-5);
        let cross = a_opp.lerp(a4, 0.5, color::RgbSpace::Srgb, dtip);
        assert_eq!(cross.tip.aspect(), None);
        assert!((a_opp.lerp(a4, 0.25, color::RgbSpace::Srgb, dtip).tip.aspect().unwrap() - 0.625).abs() < 1e-5);
        assert!((a_opp.lerp(a4, 0.75, color::RgbSpace::Srgb, dtip).tip.aspect().unwrap() - 1.6).abs() < 1e-5);

        let g170 = StrokeInk { tip: StrokeInkTip::with_angle(170_f32.to_radians()), ..down };
        let gm170 = StrokeInk { tip: StrokeInkTip::with_angle((-170_f32).to_radians()), ..down };
        let mid_ang = g170.lerp(gm170, 0.5, color::RgbSpace::Srgb, dtip).tip.angle().unwrap();
        assert!((mid_ang - std::f32::consts::PI).abs() < 1e-4, "170->-170 midpoint crosses 180 deg: {mid_ang}");
        assert!((mix_angle_unwrapped(1.9, 0.1, 1.0, 1.0) - 2.1).abs() < 1e-5);
        assert_eq!(mix_angle_unwrapped(0.7, 0.7, 0.3, std::f32::consts::TAU), 0.7);

        let mut mapped = brush.clone();
        mapped.aspect = 1.0;
        mapped.mappings = Arc::from([BrushMapping {
            sensor: BrushSensor::Pressure,
            target: BrushTarget::Aspect,
            combine: BrushCombine::Multiply,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: 0.5,
            output_bias: 0.5,
            curve: BrushCurve::LINEAR,
            rule: None,
        }]);
        let pts = vec![
            StrokePoint { position: Point { x: 100.0, y: 100.0 }, pressure: 1.0, tilt: [0.0; 2], twist: 0.0, elapsed_micros: 0 },
            StrokePoint { position: Point { x: 200.0, y: 100.0 }, pressure: 1.0, tilt: [0.0; 2], twist: 0.0, elapsed_micros: 10_000 },
        ];
        let fixed = Stroke::new(StrokeId(1), SourceTarget::Paint(authored::PaintHandle::from_index(1)), StrokeTool::Brush, mapped.clone(), pts.clone()).unwrap();
        let wide_ink = StrokeInk { diameter: 60.0, tip: StrokeInkTip::with_aspect(0.25), ..StrokeInk::from_brush(&mapped) };
        let varied = Stroke::new_with_ink(
            StrokeId(2), SourceTarget::Paint(authored::PaintHandle::from_index(1)), StrokeTool::Brush, mapped.clone(), pts.clone(),
            Some(Arc::from([(0, StrokeInk::from_brush(&mapped)), (1, wide_ink)])),
        ).unwrap();
        let mut expected_brush = mapped.clone();
        expected_brush.diameter = 60.0;
        expected_brush.aspect = 0.25;
        let expected_r = expected_brush.conservative_radius();
        assert!((varied.bounds.max.y - 100.0 - expected_r).abs() < 1e-3);
        assert!(varied.bounds.max.y > fixed.bounds.max.y);
        let timed = Arc::from([TimedInkChange { rest_sample: 0, point_count: 1, silence_micros: 20_000, ordinal: 1, elapsed_micros: 10_000, second: false, ink: wide_ink }]);
        let timed_stroke = Stroke::new_with_timed_ink(
            StrokeId(3), SourceTarget::Paint(authored::PaintHandle::from_index(1)), StrokeTool::Brush, mapped, pts, None, Some(timed),
        ).unwrap();
        assert!((timed_stroke.bounds.max.y - 100.0 - expected_r).abs() < 1e-3);
    }

    #[test]
    fn stroke_ink_tip_placement_interpolation_and_bounds() {
        let mut brush = default_brush(DefaultBrushPreset::Airbrush);
        brush.tip = BrushTip::AnalyticEllipse;
        brush.diameter = 40.0;
        brush.aspect = 1.0;
        brush.path.jitter_along = 0.25;
        brush.path.jitter_across = 0.5;
        brush.path.shift = [0.25, -0.25];
        brush.mappings = Arc::from([]);

        let full = StrokeInkTip {
            mask: StrokeInkTip::ALL,
            hardness: 0.4,
            aspect: 2.0,
            angle: 0.5,
            scatter: [1.5, 2.5],
            shift: [-0.75, 0.85],
        };
        assert!(full.has_placement());
        let norm = full.normalize(&brush);
        assert_eq!(norm.mask, StrokeInkTip::ALL);
        assert_eq!(norm.scatter(0), Some(1.5));
        assert_eq!(norm.scatter(1), Some(2.5));
        assert_eq!(norm.shift(0), Some(-0.75));
        assert_eq!(norm.shift(1), Some(0.85));

        let clamped = StrokeInkTip::with_scatter(0, -1.0)
            .merge(StrokeInkTip::with_scatter(1, MAX_BRUSH_SCATTER_DIAMETERS + 5.0))
            .merge(StrokeInkTip::with_shift(0, -MAX_BRUSH_SHIFT_DIAMETERS - 3.0))
            .merge(StrokeInkTip::with_shift(1, MAX_BRUSH_SHIFT_DIAMETERS + 3.0))
            .normalize(&brush);
        assert_eq!(clamped.scatter(0), Some(0.0));
        assert_eq!(clamped.scatter(1), Some(MAX_BRUSH_SCATTER_DIAMETERS));
        assert_eq!(clamped.shift(0), Some(-MAX_BRUSH_SHIFT_DIAMETERS));
        assert_eq!(clamped.shift(1), Some(MAX_BRUSH_SHIFT_DIAMETERS));

        let same_as_down = StrokeInkTip::with_scatter(0, 0.25)
            .merge(StrokeInkTip::with_scatter(1, 0.8))
            .merge(StrokeInkTip::with_shift(0, 0.25))
            .merge(StrokeInkTip::with_shift(1, 0.5))
            .normalize(&brush);
        assert_eq!(same_as_down.mask, StrokeInkTip::SCATTER_ACROSS | StrokeInkTip::SHIFT_ACROSS);
        assert_eq!(same_as_down.clear(StrokeInkTip::SCATTER_ACROSS).mask, StrokeInkTip::SHIFT_ACROSS);
        assert!(StrokeInkTip::with_scatter(0, f32::NAN).merge(StrokeInkTip::with_shift(1, f32::INFINITY)).normalize(&brush).is_empty());

        let gpen = default_brush(DefaultBrushPreset::GPen);
        assert!(!gpen.is_stamp());
        let gpen_norm = full.normalize(&gpen);
        assert!(!gpen_norm.has_placement());
        assert_eq!(gpen_norm.mask & StrokeInkTip::PLACEMENT, 0);

        let down = StrokeInk::from_brush(&brush);
        let dtip = brush.down_tip();
        let p1 = StrokeInk { tip: StrokeInkTip::with_scatter(0, 1.25).merge(StrokeInkTip::with_shift(1, 0.75)), ..down };
        let mid = down.lerp(p1, 0.5, color::RgbSpace::Srgb, dtip);
        assert!((mid.tip.scatter(0).unwrap() - 0.75).abs() < 1e-5);
        assert!((mid.tip.shift(1).unwrap() - 0.25).abs() < 1e-5);
        assert_eq!(mid.tip.scatter(1), None);
        assert_eq!(mid.tip.shift(0), None);
        assert_eq!(down.lerp(p1, 0.0, color::RgbSpace::Srgb, dtip), down);
        assert_eq!(down.lerp(p1, 1.0, color::RgbSpace::Srgb, dtip), p1);
        assert_eq!(p1.lerp(p1, 0.5, color::RgbSpace::Srgb, dtip), p1);

        let neg_shift = StrokeInk { tip: StrokeInkTip::with_shift(1, -0.75), ..down };
        let pos_shift = StrokeInk { tip: StrokeInkTip::with_shift(1, 0.25), ..down };
        let hit_down = neg_shift.lerp(pos_shift, 0.5, color::RgbSpace::Srgb, dtip);
        assert_eq!(hit_down.tip.shift(1), None);

        let pts = vec![
            StrokePoint { position: Point { x: 100.0, y: 100.0 }, pressure: 1.0, tilt: [0.0; 2], twist: 0.0, elapsed_micros: 0 },
            StrokePoint { position: Point { x: 200.0, y: 100.0 }, pressure: 1.0, tilt: [0.0; 2], twist: 0.0, elapsed_micros: 10_000 },
        ];
        let fixed = Stroke::new(StrokeId(10), SourceTarget::Paint(authored::PaintHandle::from_index(1)), StrokeTool::Brush, brush.clone(), pts.clone()).unwrap();
        assert!((fixed.bounds.max.y - 100.0 - brush.conservative_radius()).abs() < 1e-3);

        let big_place = StrokeInk {
            diameter: 60.0,
            tip: StrokeInkTip::with_scatter(1, 2.0).merge(StrokeInkTip::with_shift(0, -1.5)).merge(StrokeInkTip::with_aspect(0.5)),
            ..down
        };
        let varied = Stroke::new_with_ink(
            StrokeId(11), SourceTarget::Paint(authored::PaintHandle::from_index(1)), StrokeTool::Brush, brush.clone(), pts.clone(),
            Some(Arc::from([(0, down), (1, big_place)])),
        ).unwrap();
        assert!(varied.bounds.max.y > fixed.bounds.max.y + 100.0);
        let timed = Arc::from([TimedInkChange { rest_sample: 0, point_count: 1, silence_micros: 20_000, ordinal: 1, elapsed_micros: 10_000, second: false, ink: big_place }]);
        let timed_s = Stroke::new_with_timed_ink(
            StrokeId(12), SourceTarget::Paint(authored::PaintHandle::from_index(1)), StrokeTool::Brush, brush.clone(), pts.clone(), None, Some(timed),
        ).unwrap();
        assert!((timed_s.bounds.max.y - varied.bounds.max.y).abs() < 1e-3);

        let mut radial_b = brush.clone();
        radial_b.path.jitter_along = 0.0;
        radial_b.path.jitter_across = 0.0;
        radial_b.path.shift = [0.0, 0.0];
        radial_b.path.scatter_radial = true;
        let rad_down = StrokeInk::from_brush(&radial_b);
        let rad_ink = StrokeInk { tip: StrokeInkTip::with_scatter(1, 1.5), ..rad_down };
        let rad_s = Stroke::new_with_ink(
            StrokeId(13), SourceTarget::Paint(authored::PaintHandle::from_index(1)), StrokeTool::Brush, radial_b.clone(), pts.clone(),
            Some(Arc::from([(0, rad_down), (1, rad_ink)])),
        ).unwrap();
        let rad_r = rad_s.bounds.max.y - 100.0;
        let mut nonrad_b = radial_b.clone();
        nonrad_b.path.scatter_radial = false;
        let nonrad_s = Stroke::new_with_ink(
            StrokeId(14), SourceTarget::Paint(authored::PaintHandle::from_index(1)), StrokeTool::Brush, nonrad_b, pts.clone(),
            Some(Arc::from([(0, rad_down), (1, rad_ink)])),
        ).unwrap();
        assert!(rad_r > nonrad_s.bounds.max.y - 100.0 + 15.0);

        let mut one_sided = default_brush(DefaultBrushPreset::Airbrush);
        one_sided.tip = BrushTip::AnalyticEllipse;
        one_sided.diameter = 10.0;
        one_sided.aspect = 1.0;
        one_sided.shape.amplitude_law = AmplitudeLaw::OneSided;
        one_sided.path.jitter_along = 0.0;
        one_sided.path.jitter_across = 0.0;
        one_sided.path.shift = [0.0, 0.0];
        one_sided.mappings = Arc::from([]);
        let os_down = StrokeInk::from_brush(&one_sided);
        let os_ink = StrokeInk { tip: StrokeInkTip::with_scatter(1, 4.0), ..os_down };
        let os_s = Stroke::new_with_ink(
            StrokeId(15), SourceTarget::Paint(authored::PaintHandle::from_index(1)), StrokeTool::Brush, one_sided.clone(), pts.clone(),
            Some(Arc::from([(0, os_down), (1, os_ink)])),
        ).unwrap();
        let sq = 10.0 / ANALYTIC_UNIT_SCALE;
        let want_sc = (0.5 * sq * std::f32::consts::SQRT_2 + 1.0) * 4.0;
        assert!(os_s.bounds.max.y - 100.0 >= 5.0 + want_sc - 1e-2);

        let mut ruled = brush.clone();
        ruled.path.jitter_across = 0.0;
        ruled.path.shift = [0.0, 0.0];
        ruled.mappings = Arc::from([
            BrushMapping::constant(BrushTarget::ScatterAcross, BrushCombine::Replace, 0.3),
            BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::ScatterAcross, combine: BrushCombine::Multiply, input_min: 0.0, input_max: 1.0, output_scale: 0.5, output_bias: 0.0, curve: BrushCurve::LINEAR, rule: None },
            BrushMapping::constant(BrushTarget::ScatterAcross, BrushCombine::Add, 0.1),
        ]);
        let r_down = StrokeInk::from_brush(&ruled);
        assert!((ruled.displayed_scatter(1) - 0.3).abs() < 1e-5);
        let (_, spread_at_06, _) = ruled.placement_range_max(1, false, Some((0.0, 0.6)), None, true);
        assert!((spread_at_06 - 0.4).abs() < 1e-4);
        let r_ink = StrokeInk { tip: StrokeInkTip::with_scatter(1, 2.0), ..r_down };
        let r_s = Stroke::new_with_ink(
            StrokeId(16), SourceTarget::Paint(authored::PaintHandle::from_index(1)), StrokeTool::Brush, ruled.clone(), pts,
            Some(Arc::from([(0, r_down), (1, r_ink)])),
        ).unwrap();
        assert!(r_s.bounds.max.y - 100.0 >= 20.0 + 40.0 * 1.1 - 1e-2);
    }

    #[test]
    fn linked_second_tip_lerp_and_stroke_bounds() {
        let mut child = default_brush(DefaultBrushPreset::Airbrush);
        child.tip = BrushTip::AnalyticEllipse;
        child.diameter = 16.0;
        child.hardness = 0.25;
        child.aspect = 1.0;
        child.angle_radians = -2.9;
        child.path.jitter_along = 0.0;
        child.path.jitter_across = 0.0;
        child.path.shift = [0.0, 0.0];
        child.mappings = Arc::from([
            BrushMapping::constant(BrushTarget::ScatterAcross, BrushCombine::Replace, 0.2),
            BrushMapping::constant(BrushTarget::ScatterAcross, BrushCombine::Add, 0.1),
        ]);

        let cdown = child.down_tip();
        let target = StrokeInkTip {
            mask: StrokeInkTip::HARDNESS | StrokeInkTip::ASPECT | StrokeInkTip::ANGLE | StrokeInkTip::SCATTER_ACROSS | StrokeInkTip::SHIFT_ACROSS,
            hardness: 0.85,
            aspect: 4.0,
            angle: 2.9,
            scatter: [0.0, 1.4],
            shift: [0.0, 0.6],
        };
        let mid = StrokeInk::lerp_tip(StrokeInkTip::default(), target, 0.5, cdown);
        assert!((mid.hardness().unwrap() - 0.55).abs() < 1e-4);
        assert!((mid.aspect().unwrap() - 1.6).abs() < 0.05);
        let pi_dist = (mid.angle().unwrap() - std::f32::consts::PI).sin().atan2((mid.angle().unwrap() - std::f32::consts::PI).cos()).abs();
        assert!(pi_dist < 0.05, "shortest turn across ±π: {}", mid.angle().unwrap());
        assert!((mid.scatter(1).unwrap() - 0.8).abs() < 1e-4);
        assert!((mid.shift(1).unwrap() - 0.3).abs() < 1e-4);
        assert!(StrokeInk::lerp_tip(target, StrokeInkTip::default(), 1.0, cdown).is_empty());

        let make_parent = |join: SecondBrushJoin| {
            let mut b = default_brush(DefaultBrushPreset::Airbrush);
            b.tip = BrushTip::AnalyticEllipse;
            b.diameter = 20.0;
            b.aspect = 1.0;
            b.path.jitter_along = 0.0;
            b.path.jitter_across = 0.0;
            b.path.shift = [0.0, 0.0];
            b.mappings = Arc::from([]);
            b.second_brush = Some(BrushSecond {
                brush: Box::new(child.clone()),
                join,
                strength: 1.0,
                size_ratio: 0.8,
                size_offset: 0.0,
                main_size: Some(20.0),
                main_flow: Some(b.flow),
            });
            b
        };
        let pts = vec![StrokePoint { position: Point { x: 100.0, y: 100.0 }, pressure: 1.0, tilt: [0.0; 2], twist: 0.0, elapsed_micros: 0 }];
        let tgt = SourceTarget::Paint(authored::PaintHandle::from_index(1));

        let normal = make_parent(SecondBrushJoin::Normal);
        let ndown = StrokeInk::from_brush(&normal);
        let fixed = Stroke::new(StrokeId(101), tgt, StrokeTool::Brush, normal.clone(), pts.clone()).unwrap();
        let fixed_r = fixed.bounds.max.y - 100.0;
        assert!((fixed_r - normal.conservative_radius()).abs() < 1e-4);

        let child_aspect = StrokeInk { linked: StrokeInkTip::with_aspect(4.0), ..ndown };
        let s_aspect = Stroke::new_with_ink(StrokeId(102), tgt, StrokeTool::Brush, normal.clone(), pts.clone(), Some(Arc::from([(0, child_aspect)]))).unwrap();
        assert!(s_aspect.bounds.max.y - 100.0 > fixed_r + 15.0, "Normal child aspect expands bounds");

        let peak_only = StrokeInk { diameter: 80.0, ..ndown };
        let s_peak_only = Stroke::new_with_ink(StrokeId(103), tgt, StrokeTool::Brush, normal.clone(), pts.clone(), Some(Arc::from([(0, peak_only)]))).unwrap();
        let peak_and_child = StrokeInk {
            diameter: 80.0,
            linked: StrokeInkTip::with_aspect(3.0).merge(StrokeInkTip::with_scatter(1, 1.5)).merge(StrokeInkTip::with_shift(1, 0.5)),
            ..ndown
        };
        let s_peak_child = Stroke::new_with_ink(StrokeId(104), tgt, StrokeTool::Brush, normal.clone(), pts.clone(), Some(Arc::from([(0, peak_and_child)]))).unwrap();
        assert!(s_peak_child.bounds.max.y - 100.0 > s_peak_only.bounds.max.y - 100.0 + 100.0, "Normal child at peak main Size with own placement expands bounds");

        let timed_child: Arc<[TimedInkChange]> = Arc::from([TimedInkChange {
            rest_sample: 0, point_count: 1, silence_micros: 20_000, ordinal: 0, elapsed_micros: 10_000,
            second: true, ink: StrokeInk { tip: StrokeInkTip::with_scatter(1, 2.5), ..ndown },
        }]);
        let s_timed = Stroke::new_with_timed_ink(StrokeId(105), tgt, StrokeTool::Brush, normal.clone(), pts.clone(), None, Some(timed_child.clone())).unwrap();
        assert!(s_timed.bounds.max.y - 100.0 > fixed_r + 25.0, "Normal child-only timed Spread expands bounds");

        let mult = make_parent(SecondBrushJoin::Multiply);
        let mdown = StrokeInk::from_brush(&mult);
        let m_fixed = Stroke::new(StrokeId(106), tgt, StrokeTool::Brush, mult.clone(), pts.clone()).unwrap();
        let m_child = Stroke::new_with_timed_ink(
            StrokeId(107), tgt, StrokeTool::Brush, mult.clone(), pts,
            Some(Arc::from([(0, StrokeInk { linked: StrokeInkTip::with_aspect(4.0).merge(StrokeInkTip::with_scatter(1, 2.5)), ..mdown })])),
            Some(timed_child),
        ).unwrap();
        assert!((m_child.bounds.max.y - m_fixed.bounds.max.y).abs() < 1e-4, "Multiply keeps child clipped to main bounds");
    }
}
#[cfg(test)]
mod layer_geometry_tests;
