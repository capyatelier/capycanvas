//! Minimal batched contract between the shared engine and a GPU canvas renderer.
//!
//! A production renderer owns GPU texture storage and any presentation surface.
//! The shared engine submits resolved dabs and document-space damage; it never
//! sees textures, tiles, queues, fences, or presentation objects. There is no
//! host-memory raster contract.

use layer_core::{
    AntiAliasingStrength, AssetId, BrushDeform, BrushExecution, BrushGrain, BrushRendering, BrushTip,
    BrushWetMix, Point, Rect, StrokeId,
    authored::{SourceTarget, OccurrenceHandle, SceneView, SceneSnapshot, SceneScope},
};
use std::fmt;
mod outline;
mod tip_bounds;
mod telemetry;
mod selection;
mod cursor_icons;
mod filter_preparation;
pub use filter_preparation::{FilterPreparation, PreparationKey};
mod corner_curve;
pub mod panel_geometry;
mod panel_mesh;
#[cfg(test)]
mod panel_profile;
pub use corner_curve::CAPY_CORNER_CURVE;
pub use display_geometry::{PointHitTest, SharedHitTest};
pub use panel_mesh::{panel_mesh, panel_mesh_with_coverage};
pub use cursor_icons::{TOOL_CURSOR_ICONS, TOOL_CURSOR_HOTSPOTS, tool_cursor_marker};
pub use selection::{PaintArea, PaintSettle, SelectionGradient, SelectionOverlay, SelectionPaint, SelectionPaintMode, SelectionPaintResult};
pub use outline::{TipOutline, mask_outline};
pub use tip_bounds::TipBounds;
pub use telemetry::{FrameRate, FrameRateSource, GlassLatency, PresentationRate, RendererTelemetry, TimingSamples,
    GpuAdapter, GpuMemory, GpuMemoryKind, MemoryPeak, MemoryPool, MemorySnapshot, MemoryBudgetSummary, ProcessMemory, ProcessMemoryKind};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushThumbShape {
    pub along: f32,
    pub across: f32,
    pub corner_radius: f32,
    pub exponent: f32,
}

impl BrushThumbShape {
    pub const fn half_extents(self) -> [f32; 2] {
        [self.across * 0.5, self.along * 0.5]
    }
}

pub const BRUSH_THUMB_SHAPE: BrushThumbShape = BrushThumbShape {
    along: 12.0,
    across: 28.0,
    corner_radius: 6.0,
    exponent: CAPY_CORNER_CURVE.exponent(),
};

#[derive(Debug, PartialEq, Eq)]
pub struct ReadySubmission { turn: u64, packet: u64 }
impl ReadySubmission {
    pub fn new(turn: u64, packet: FramePacket<'_>) -> Self { Self { turn, packet: packet.identity() } }
    pub fn admits(&self, turn: u64, packet: FramePacket<'_>) -> bool { self.turn == turn && self.packet == packet.identity() }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refusal { pub stroke: StrokeId, pub drawn: u64, pub hits: u64 }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrawnInk { stroke: StrokeId, dabs: u64, hits: u64, generation: u64 }
impl DrawnInk {
    pub fn record(&mut self, packet: FramePacket<'_>) {
        for batch in packet.dab_batches.iter().filter(|batch| batch.kind == DabBatchKind::Persistent) {
            if batch.stroke_start || batch.stroke_id != self.stroke { *self = Self { stroke: batch.stroke_id, dabs: 0, hits: 0, generation: self.generation + 1 }; }
            let primaries = batch.primary_count(packet.dabs);
            self.dabs += u64::from(primaries);
            self.hits += u64::from(batch.dab_count - primaries);
        }
    }
    pub fn prefix(&self) -> Option<(StrokeId, u64)> { (self.stroke.0 != 0 && self.dabs != 0).then_some((self.stroke, self.generation)) }
    pub fn refusal(&self, stroke: StrokeId) -> Refusal {
        let own = stroke == self.stroke && stroke.0 != 0;
        Refusal { stroke, drawn: if own { self.dabs } else { 0 }, hits: if own { self.hits } else { 0 } }
    }
}

#[must_use]
pub enum SubmissionTurn<E> { Ready(ReadySubmission), Held, Refused(Refusal, E) }

#[derive(Clone, Debug)]
pub enum SnapshotRequest {
    LevelsStatistics(layer_core::ArtworkQuery),
    ArtworkStatistics(layer_core::ArtworkStatisticsRequest),
    ArtworkSample(layer_core::ArtworkSampleRequest),
    Bounds(layer_core::ContentBoundsRequest),
    TransformPixels(layer_core::TransformPixelsPlan),
    Image(layer_core::ImageCapture),
    Remap(layer_core::RemapPlan),
}
#[derive(Clone, Debug)]
pub enum SnapshotResult {
    LevelsStatistics(layer_core::levels::LevelsStatistics),
    ArtworkStatistics(layer_core::color::histogram::Histogram),
    ArtworkSample(layer_core::ArtworkSample),
    Bounds(Rect),
    TransformPixels(layer_core::Edit),
    /// The captured pixels and their top-left position in the capture, or
    /// none when the capture holds no visible pixels.
    Image(Option<(std::sync::Arc<layer_core::color::source::SourceImage>, [i64; 2])>),
    Remap(Vec<layer_core::RemapResult>),
}

/// Immutable brush source shared across a render-worker boundary. Pixel storage
/// is reference-counted; cursor geometry and UI stamps use the same generation.
#[derive(Clone, Debug)]
pub struct BrushSource {
    pub image: layer_core::ProjectAsset,
    pub outline: std::sync::Arc<TipOutline>,
    pub bounds: TipBounds,
}

#[derive(Clone, Debug)]
pub enum BrushSourceDelta {
    Upsert(AssetId, BrushSource),
    Remove(AssetId),
}

/// Display-only overlay primitive in logical viewport pixels.
/// Kept separate from brush dabs: cursors never touch document textures.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct CursorSegment {
    pub from: [f32; 2],
    pub to: [f32; 2],
    pub distance: f32,
    /// 0: dashed line, 1: solid line, 2: filled rectangular handle (`from`/`to`
    /// are opposite corners), 3: filled triangle in the `from`/`to` bounds with
    /// its tip at `from`, 4: dark cross, 5: dark sight with a center dot,
    /// 6: red prohibited cursor, 7+: shared tool icon index, `BALL`: filled
    /// disc in the `from`/`to` bounds. Below 0: drawing
    /// guide this many logical pixels thick, with its color in `distance`.
    /// Below `-BAND`: square-ended band without a border, `-marker - BAND` thick.
    /// Cross/sight bounds describe their outer size; their light surround is
    /// composited around the whole shape, never between intersecting strokes.
    /// Filled shapes have a one-pixel contrasting border.
    pub marker: f32,
    pub scale: f32,
}

impl CursorSegment {
    pub const BAND: f32 = 4096.;
    pub const BALL: f32 = 2.25;
    pub fn ball([x, y]: [f32; 2], radius: f32) -> Self {
        Self { from: [x - radius, y - radius], to: [x + radius, y + radius], distance: 0., marker: Self::BALL, scale: 1. }
    }
    pub fn band(from: [f32; 2], to: [f32; 2], color: [u8; 3], opacity: f32, thickness: f32) -> Self {
        Self { marker: -thickness - Self::BAND, ..Self::guide(from, to, color, opacity, thickness) }
    }
    pub fn guide(from: [f32; 2], to: [f32; 2], color: [u8; 3], opacity: f32, thickness: f32) -> Self {
        let levels = color.map(|v| f32::from(v) / 255.).into_iter().chain([opacity]).map(|v| (v * 63.).round());
        Self { from, to, distance: levels.fold(0., |packed, level| packed * 64. + level), marker: -thickness, scale: 1. }
    }
}

/// The crop tool's shield, drawn by the renderer's presentation pass: the
/// canvas outside the crop is dimmed, and where the crop reaches past the
/// canvas the transparency checkerboard shows the area the crop adds. Pixels
/// hidden beyond the canvas are never shown. Guides and handles are
/// `CursorSegment`s.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CropOverlay {
    /// Maps document pixels onto the unit square the crop covers.
    pub to_crop: layer_core::Affine,
    /// Opacity of the black shield outside the crop, from 0 to 1. It darkens
    /// linear light, so every surface shows the same shield.
    pub dim: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PaperOverlay {
    pub paper: layer_core::paper::PaperBinding,
    pub opacity: f32,
    pub moving: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct DabLive {
    pub size_scale: f32,
    pub strength: f32,
    pub colors: [[f32; 4]; 2],
    pub run_start: bool,
    pub has_colors: bool,
    pub wash_tip: u8,
}

impl Default for DabLive {
    fn default() -> Self {
        Self { size_scale: 1.0, strength: -1.0, colors: [[0.0; 4]; 2], run_start: false, has_colors: false, wash_tip: 0 }
    }
}

impl DabLive {
    pub fn base_strength(self) -> Option<f32> {
        (self.strength >= 0.0).then_some(self.strength)
    }

    pub fn base_colors(self) -> Option<[[f32; 4]; 2]> {
        self.has_colors.then_some(self.colors)
    }

    pub fn with_base_colors(mut self, colors: Option<[[f32; 4]; 2]>) -> Self {
        match colors {
            Some(pair) => { self.colors = pair; self.has_colors = true; }
            None => { self.colors = [[0.0; 4]; 2]; self.has_colors = false; }
        }
        self
    }
}

/// Fully resolved brush contact consumed directly by a GPU renderer.
/// Pressure curves, filtering, spacing, and randomness have already been
/// evaluated by `layer-engine`.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Dab {
    pub center: Point,
    pub radii: [f32; 2],
    /// Precomputed `(cos(angle), sin(angle))` for direct vertex expansion.
    pub rotation: [f32; 2],
    /// Document-space movement since the preceding primary contact. A stamp that
    /// mixes paint instead carries `(cos, sin)` of its tip angle without random
    /// turns, the frame its picked-up paint is held in.
    pub motion: [f32; 2],
    /// Resolved straight linear document RGB; alpha includes contact modulation.
    /// RGB coordinates use `CanvasRenderer::document_color().space`.
    pub color_rgba_linear: [f32; 4],
    pub flow: f32,
    pub hardness: f32,
    /// Pre-resolved horizontal and vertical tip flips, each `-1` or `1`. Dry
    /// completion contacts carry code 2 and two outward directions in
    /// `previous_contact`. Weight sets completion exposure. Dry body codes -2 and -3 select LiftOnly and MainOnly.
    /// Changing Uniform contacts carry code 3. Second-tip hits carry code 4.
    pub texture_sign: [f32; 2],
    /// Resolved grain depth, pull, deposit, and deformation strength.
    pub material: [f32; 4],
    /// Previous contact's radii and rotation for the continuous GPU footprint.
    /// Zero radii select the legacy isolated-dab behavior.
    pub previous: [f32; 4],
    /// Pressure, tilt amount, distance in nominal diameters, and stroke seed.
    /// Analytic dry media carry Strength-scaled material pressure and relief.
    pub contact: [f32; 4],
    /// The preceding contact's sensor values, or dry completion's two directions.
    /// Ink with strands carries its incoming travel direction in place of tilt and seed.
    pub previous_contact: [f32; 4],
    pub dilution: f32,
    pub live: DabLive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DabPreview {
    Shared,
    LiftOnly,
    MainOnly,
}

impl Dab {
    pub fn wet_fold_count(&self) -> f32 {
        if self.material[3] > 1.5 { 2.0 } else { 1.0 }
    }

    pub fn placed(mut self, copy: layer_core::SymmetryCopy, style: &DabStyle) -> Self {
        let turned = |v: &mut [f32]| { let [x, y] = copy.vector([v[0], v[1]]); (v[0], v[1]) = (x, y); };
        self.center = copy.point(self.center);
        turned(&mut self.motion);
        turned(&mut self.rotation);
        if self.is_completion() {
            turned(&mut self.previous[2..]);
            turned(&mut self.previous_contact[..2]);
            turned(&mut self.previous_contact[2..]);
        } else if !self.is_second_tip() && let Some(contact) = style.contact.filter(|_| style.execution != BrushExecution::Watercolor) {
            turned(&mut self.previous[2..]);
            if contact.has_strands() || style.hard_contact() {
                let heading = copy.vector([self.previous_contact[1], self.previous_contact[3]]);
                [self.previous_contact[1], self.previous_contact[3]] = heading;
            }
        } else {
            if copy.mirrored() { self.texture_sign[1] = -self.texture_sign[1]; }
            if self.is_second_tip() {
                if style.second_brush.as_deref().is_some_and(|s| s.style.is_stamp() && !s.style.ordered_stamp) {
                    turned(&mut self.previous_contact[..2]);
                }
                return self;
            }
            if style.is_stamp() && !style.ordered_stamp { turned(&mut self.previous_contact[..2]); }
            if style.execution == BrushExecution::Liquify { turned(&mut self.previous_contact[2..]); }
        }
        self
    }

    pub fn preview_tag(self) -> DabPreview {
        match self.texture_sign[0] {
            -2. => DabPreview::LiftOnly,
            -3. => DabPreview::MainOnly,
            _ => DabPreview::Shared,
        }
    }

    pub fn with_preview_tag(mut self, tag: DabPreview) -> Self {
        if !self.is_completion() && !self.is_second_tip() {
            self.texture_sign[0] = match tag {
                DabPreview::Shared => 1.,
                DabPreview::LiftOnly => -2.,
                DabPreview::MainOnly => -3.,
            };
        }
        self
    }

    pub fn is_completion(self) -> bool { self.texture_sign[0] == 2. }

    pub fn mark_uniform_change(&mut self) { self.texture_sign[0] = 3.; }

    pub fn is_uniform_change(self) -> bool { self.texture_sign[0] == 3. }

    pub fn is_second_tip(self) -> bool { self.texture_sign[0].abs() == 4. }

    pub fn as_second_tip(mut self) -> Self {
        self.texture_sign[0] = if self.texture_sign[0] < 0. { -4. } else { 4. };
        self
    }

    pub fn second_tip(center: Point, radii: [f32; 2], rotation: [f32; 2], layer: u32, distance: f32) -> Self {
        Self {
            center,
            radii,
            rotation,
            motion: [0.; 2],
            color_rgba_linear: [0., 0., 0., 1.],
            flow: 1.,
            hardness: 1.,
            texture_sign: [4., 1.],
            material: [0.; 4],
            previous: [0., 0., 0., layer as f32],
            contact: [0., 0., distance, 0.],
            previous_contact: [0.; 4],
            dilution: 0.,
            live: Default::default(),
        }
    }

    pub fn completion(mut self, incoming: [f32; 2], outgoing: [f32; 2], weight: f32) -> Self {
        self.motion = [0.; 2];
        self.previous = [self.radii[0], self.radii[1], self.rotation[0], self.rotation[1]];
        self.previous_contact = [incoming[0], incoming[1], outgoing[0], outgoing[1]];
        self.texture_sign = [2., weight];
        self
    }

    /// Conservative footprint, including the swept previous pose and all
    /// bounded GPU edge expansion. Shared by allocation and raster scissoring.
    pub fn bounds(self) -> layer_core::Rect {
        let [cos, sin] = self.rotation;
        let mut x = (self.radii[0] * cos).hypot(self.radii[1] * sin) + 1.0;
        let mut y = (self.radii[0] * sin).hypot(self.radii[1] * cos) + 1.0;
        if self.is_second_tip() {
            x = (self.radii[0] * cos).abs() + (self.radii[1] * sin).abs() + 2.0;
            y = (self.radii[0] * sin).abs() + (self.radii[1] * cos).abs() + 2.0;
        }
        let swept = self.previous[0] > 0.0;
        if swept {
            let radius = self.radii[0]
                .max(self.radii[1])
                .max(self.previous[0])
                .max(self.previous[1])
                * 1.5
                + 1.0;
            x = radius;
            y = radius;
        }
        let previous = if swept {
            Point {
                x: self.center.x - self.motion[0],
                y: self.center.y - self.motion[1],
            }
        } else {
            self.center
        };
        layer_core::Rect {
            min: Point {
                x: self.center.x.min(previous.x) - x,
                y: self.center.y.min(previous.y) - y,
            },
            max: Point {
                x: self.center.x.max(previous.x) + x,
                y: self.center.y.max(previous.y) + y,
            },
        }
    }
}

pub use layer_core::ProjectAssetFormat as PixelFormat;

#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct ViewState {
    pub width_px: u32,
    pub height_px: u32,
    /// Affine document-to-surface transform `[a, b, c, d, tx, ty]`.
    pub document_to_surface: [f32; 6],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameDemand { Animate, Work, WaitUntil(web_time::Instant), Wait }
impl FrameDemand {
    pub fn sooner(self, other: Self) -> Self {
        match (self, other) {
            (Self::Animate, _) | (_, Self::Animate) => Self::Animate,
            (Self::Work, _) | (_, Self::Work) => Self::Work,
            (Self::WaitUntil(a), Self::WaitUntil(b)) => Self::WaitUntil(a.min(b)),
            (Self::Wait, demand) | (demand, Self::Wait) => demand,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum DabMode {
    Paint,
    Erase,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DabSymmetry {
    pub guide: layer_core::Symmetry,
    pub placed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeSoftening {
    pub stamp_pixels: f32,
    pub ink_pixels: f32,
    pub thin_stamp_paint: f32,
    pub picture_lod: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SecondBrushStyle {
    pub style: DabStyle,
    pub join: layer_core::SecondBrushJoin,
    pub strength: f32,
}

/// State shared by a contiguous dab batch. Per-dab geometry remains a compact
/// instance record; color and texture identity are submitted only once.
#[derive(Clone, Debug, PartialEq)]
pub struct DabStyle {
    pub diameter: f32,
    pub spacing: f32,
    /// Maximum contribution of this stroke over its starting paint.
    pub opacity: f32,
    pub alpha_locked: bool,
    pub selection: Option<std::sync::Arc<layer_core::Selection>>,
    pub tip: BrushTip,
    pub tip_colors: std::sync::Arc<[Option<layer_core::PictureColor>]>,
    pub tip_bounds: std::sync::Arc<[TipBounds]>,
    pub watercolor_tip: layer_core::WatercolorTip,
    pub follow_direction: f32,
    pub random_turn: f32,
    pub mode: DabMode,
    pub execution: BrushExecution,
    pub grain: Option<BrushGrain>,
    pub paper: Option<layer_core::paper::PaperBinding>,
    pub rendering: BrushRendering,
    pub wet_mix: BrushWetMix,
    pub transport: Option<layer_core::BrushTransport>,
    pub deform: BrushDeform,
    pub blender: layer_core::BrushBlender,
    pub liquify: Option<std::sync::Arc<layer_core::liquify::Context>>,
    pub contact: Option<layer_core::BrushContact>,
    pub full_contacts_cover_end_pose: bool,
    /// A retouching stroke's source. Renderers keep the target's stroke-start
    /// pixels for it before the stroke first writes each page.
    pub retouch: Option<layer_core::Retouch>,
    /// The space dabs lay over paint in and brush blend modes blend in: the
    /// document's Blending for artwork, Linear for masks and selections.
    pub blend_space: layer_core::BlendSpace,
    pub second_brush: Option<Box<SecondBrushStyle>>,
    pub second_color_tip: Option<layer_core::TipSecondColor>,
    pub stroke_color: Option<[f32; 3]>,
    pub recursive_opacity: f32,
    pub second_color: [f32; 3],
    pub grain_seed: Option<u64>,
    pub ordered_stamp: bool,
    pub classic_tip_lod: bool,
    pub sharp_grain: bool,
    pub recursive_mixing: bool,
    pub burnt_edge_blend: layer_core::BrushBlendMode,
    pub gamma_blend: bool,
    pub native_grain: bool,
    pub grain_ceiling_mapped: bool,
    pub wide_on_screen: bool,
    pub pooled_contact: bool,
    pub symmetry: Option<DabSymmetry>,
}
impl DabStyle {
    pub fn copies(&self) -> usize {
        self.symmetry.filter(|symmetry| symmetry.placed).map_or(1, |symmetry| usize::from(symmetry.guide.sections))
    }

    pub fn copy_dabs<'a>(&self, dabs: &'a [Dab], copy: usize) -> impl Iterator<Item = &'a Dab> + use<'a> {
        dabs.iter().skip(copy).step_by(self.copies())
    }

    pub fn mirrors(&self, index: usize) -> bool {
        self.symmetry.is_some_and(|symmetry| symmetry.placed && symmetry.guide.mode == layer_core::SymmetryMode::Mirror) && index % self.copies() % 2 == 1
    }

    pub fn placements(&self, dab: Dab) -> impl Iterator<Item = Dab> + '_ {
        let guide = self.symmetry.filter(|symmetry| !symmetry.placed).map(|symmetry| symmetry.guide);
        std::iter::once(dab).chain(guide.into_iter().flat_map(move |guide| guide.copies().skip(1).map(move |copy| dab.placed(copy, self))))
    }

    pub fn is_stamp(&self) -> bool {
        layer_core::is_stamp_config(self.execution, self.contact)
    }

    pub fn uses_stamp_storage(&self) -> bool {
        self.is_stamp() || self.pooled_contact
    }

    pub fn hard_contact(&self) -> bool {
        layer_core::is_hard_contact(self.execution, self.contact, self.rendering)
    }

    pub fn supports_pooled_contact(
        &self,
        color: layer_core::color::DocumentColor,
        brush: &layer_core::BrushSnapshot,
    ) -> bool {
        color.space == layer_core::color::RgbSpace::Srgb
            && color.depth == layer_core::color::SampleDepth::U8
            && matches!(
                self.blend_space,
                layer_core::BlendSpace::Linear | layer_core::BlendSpace::Perceptual
            )
            && self.execution == BrushExecution::Dry
            && self.rendering.accumulation == layer_core::BrushAccumulation::Uniform
            && self.rendering.blend_mode == layer_core::BrushBlendMode::Normal
            && matches!(self.mode, DabMode::Paint | DabMode::Erase)
            && !self.is_stamp()
            && self.contact.is_some_and(|c| c.dry.is_none())
            && self.transport.is_none()
            && self.retouch.is_none()
            && self.second_brush.is_none()
            && self.second_color_tip.is_none()
            && !self.wet_mix.is_active()
            && !brush.wet_mix.is_active()
            && self.rendering.wet_edge <= 0.0
            && self.rendering.burnt_edge <= 0.0
            && !self.recursive_mixing
            && !brush.is_recursive_mixing()
            && (self.mode == DabMode::Erase
                || (!brush.dab_color_varies()
                    && !brush.active_tip_colors()
                    && !self
                        .tip_colors
                        .iter()
                        .any(|c| c.is_some_and(layer_core::PictureColor::is_active))
                    && brush.active_ribbon_color().is_none()
                    && self
                        .grain
                        .as_ref()
                        .and_then(|g| g.color)
                        .is_none_or(|c| !c.is_active())))
    }

    pub fn edge_softening(&self) -> EdgeSoftening {
        match self.rendering.anti_aliasing_strength {
            AntiAliasingStrength::Weak => EdgeSoftening { stamp_pixels: 1.0, ink_pixels: 1.0, thin_stamp_paint: 2.0, picture_lod: 0.0 },
            AntiAliasingStrength::Medium => EdgeSoftening { stamp_pixels: 2.5, ink_pixels: 1.9, thin_stamp_paint: 1.0, picture_lod: 0.25 },
            AntiAliasingStrength::Strong => EdgeSoftening { stamp_pixels: 3.5, ink_pixels: 2.3, thin_stamp_paint: 1.0, picture_lod: 0.5 },
        }
    }

    pub fn needs_document_paper(&self) -> bool {
        self.grain.is_some()
            || self.execution == BrushExecution::Watercolor
            || self.second_brush.as_deref().is_some_and(|s| s.style.needs_document_paper())
    }

    pub fn second_brush_paints_outside_main(&self) -> bool {
        self.second_brush.as_deref().is_some_and(|s| s.join.paints_outside_main() && s.strength > 0.0)
    }

    pub fn grain_eligibility(&self) -> layer_core::StampGrainEligibility {
        let has_source = self.grain.as_ref().is_some_and(|g| g.texture.is_some() || self.paper.is_some());
        let mut eg = layer_core::StampGrainEligibility::resolve(
            self.is_stamp() && self.native_grain && !self.ordered_stamp,
            self.grain.as_ref(),
            has_source,
            self.sharp_grain,
            self.rendering.accumulation,
            self.grain_ceiling_mapped,
        );
        eg.paper_tooth &= self.paper.is_some();
        eg
    }

    pub fn stamp_wet_mix(&self) -> bool {
        self.is_stamp() && self.mode == DabMode::Paint && self.wet_mix.is_active()
    }

    pub fn simulates_watercolor(&self) -> bool {
        self.execution == BrushExecution::Watercolor && self.mode == DabMode::Paint
    }

    pub fn has_active_tip_colors(&self) -> bool {
        self.mode == DabMode::Paint
            && self.is_stamp()
            && !self.ordered_stamp
            && !self.stamp_wet_mix()
            && self.second_color_tip.is_none()
            && self.tip_colors.iter().any(|color| color.is_some_and(layer_core::PictureColor::is_active))
    }

    pub fn has_active_two_ink_tip(&self) -> bool {
        self.has_active_tip_colors()
            && self.tip_colors.contains(&Some(layer_core::PictureColor::SecondColor))
    }

    pub fn has_active_picture_tip(&self) -> bool {
        self.has_active_tip_colors()
            && self.tip_colors.contains(&Some(layer_core::PictureColor::Picture))
    }

    pub fn active_ribbon_color(&self) -> Option<layer_core::PictureColor> {
        if self.mode != DabMode::Paint
            || !self.is_stamp()
            || self.ordered_stamp
            || self.stamp_wet_mix()
            || self.second_color_tip.is_some()
            || self.has_active_tip_colors()
            || !self.grain_eligibility().follows_stroke()
        {
            return None;
        }
        self.grain
            .as_ref()
            .filter(|grain| grain.texture.as_ref().is_some_and(layer_core::is_file_texture_asset))
            .and_then(|grain| grain.color)
            .filter(|color| color.is_active())
    }

    pub fn has_active_picture_colors(&self) -> bool {
        self.has_active_tip_colors() || self.active_ribbon_color().is_some()
    }

    pub fn has_active_two_ink(&self) -> bool {
        self.has_active_two_ink_tip()
            || self.active_ribbon_color() == Some(layer_core::PictureColor::SecondColor)
    }

    pub fn has_active_picture(&self) -> bool {
        self.has_active_picture_tip()
            || self.active_ribbon_color() == Some(layer_core::PictureColor::Picture)
    }

    pub fn stamp_direct_feedback(&self, is_mask: bool) -> bool {
        !is_mask && self.is_stamp() && self.ordered_stamp && self.recursive_mixing
            && self.mode == DabMode::Paint && !self.stamp_wet_mix()
            && self.rendering.accumulation == layer_core::BrushAccumulation::Gradual
            && self.rendering.blend_mode == layer_core::BrushBlendMode::Normal
            && stamp_second_field(self, is_mask).is_none()
    }

    pub fn stamp_direct_separate(&self) -> bool {
        self.rendering.wet_edge > 0.0 || self.rendering.burnt_edge > 0.0
            || self.grain_eligibility().per_stroke()
    }

    pub fn stamp_starts_from_canvas(&self, is_mask: bool) -> bool {
        self.stamp_direct_feedback(is_mask) && !self.stamp_direct_separate()
    }

    pub fn wet_substeps(&self) -> usize {
        if self.wet_mix.mix_as_one { 1 } else { layer_core::BrushWetMix::substeps(self.spacing, self.wet_mix.pull) }
    }

    pub fn wet_microbatch_k(&self) -> usize {
        if self.wet_mix.mix_as_one { return 1; }
        let eff_spacing = self.spacing / self.wet_substeps() as f32;
        layer_core::BrushWetMix::stamps_at_once(eff_spacing).min(MAX_WET_STAMP_PLOTS / self.copies())
    }

    pub fn wet_strip_k(&self) -> usize {
        let base = self.wet_microbatch_k();
        if base <= 1 { return base; }
        let eff_spacing = (self.spacing / self.wet_substeps() as f32).max(f32::EPSILON);
        let span = f64::from(layer_core::BrushWetMix::SHARED_PICKUP_SPAN_DIAMETERS);
        ((span / f64::from(eff_spacing) + 1e-6).floor() as usize).clamp(base, MAX_WET_STAMP_PLOTS / self.copies())
    }

    pub fn tip_array_max_side(&self) -> u32 {
        if self.has_active_tip_colors() {
            layer_core::tip_masks::MAX_TIP_SIDE
        } else {
            layer_core::tip_masks::MAX_STORED_TIP_SIDE
        }
    }

    pub fn ink_bounds(&self, known: impl Fn(&AssetId) -> Option<TipBounds>) -> std::sync::Arc<[TipBounds]> {
        if stamp_wet_edge(self, true) {
            Default::default()
        } else {
            TipBounds::of_tip_within(&self.tip, self.tip_array_max_side(), known)
        }
    }

    fn tip_reach(&self, dab: &Dab, display_shift: u32) -> Option<[f32; 2]> {
        let layer = ((dab.previous[3].max(0.0) + 0.5) as usize).min(self.tip_bounds.len().saturating_sub(1));
        let Some(bounds) = self.tip_bounds.get(layer).filter(|_| !dab.is_second_tip()) else { return Some([1.0; 2]) };
        let [x0, y0, x1, y1] = bounds.local_rect(stamp_tip_lod(dab, self, bounds.side(), display_shift))?;
        Some([x1.max(-x0), y1.max(-y0)])
    }

    pub fn damage(&self, dabs: &[Dab]) -> Rect {
        let normal_second = self.second_brush.as_deref()
            .filter(|s| s.join.paints_outside_main() && s.strength > 0.0)
            .map(|s| stamp_second_style(self, s));
        dabs.iter().fold(Rect::EMPTY, |all, dab| {
            if dab.is_second_tip() {
                let Some(second_style) = normal_second.as_ref() else { return all; };
                let hit = stamp_second_hit(dab);
                if second_style.tip_bounds.is_empty() { return all.union(hit.bounds()); }
                let Some([x, y]) = second_style.tip_reach(&hit, 0).map(|reach| stamp_half_extent(&hit, second_style, 0, reach)) else { return all };
                let Point { x: cx, y: cy } = hit.center;
                return all.union(Rect { min: Point { x: cx - x, y: cy - y }, max: Point { x: cx + x, y: cy + y } });
            }
            if self.tip_bounds.is_empty() { return all.union(dab.bounds()); }
            let Some([x, y]) = self.tip_reach(dab, 0).map(|reach| stamp_half_extent(dab, self, 0, reach)) else { return all };
            let Point { x: cx, y: cy } = dab.center;
            all.union(Rect { min: Point { x: cx - x, y: cy - y }, max: Point { x: cx + x, y: cy + y } })
        })
    }

    pub fn for_brush(brush: &layer_core::BrushSnapshot, tool: layer_core::StrokeTool) -> Self {
        let watercolor_erase = brush.execution == BrushExecution::Watercolor
            && tool == layer_core::StrokeTool::Eraser;
        let execution = if watercolor_erase {
            BrushExecution::Dry
        } else {
            brush.execution
        };
        let diameter = brush.resolved_diameter();
        let contact = if watercolor_erase {
            None
        } else {
            brush.contact.map(|mut material| {
                if execution != BrushExecution::Watercolor {
                    material.fibers *= (diameter / 128.).max(1.);
                }
                material
            })
        };
        let paint_tool = tool == layer_core::StrokeTool::Brush;
        let tip_colors = if paint_tool && brush.active_tip_colors() {
            brush.tip_colors.clone()
        } else {
            Default::default()
        };
        let active_ribbon = paint_tool.then(|| brush.active_ribbon_color()).flatten();
        let grain = brush.grain.clone().map(|mut grain| {
            grain.color = active_ribbon;
            grain
        });
        Self {
            diameter,
            spacing: brush.spacing,
            opacity: if execution == BrushExecution::Dry {
                brush.dry_style_opacity()
            } else {
                brush.resolved_opacity()
            },
            alpha_locked: false,
            selection: None,
            tip: brush.tip.clone(),
            tip_colors,
            tip_bounds: Default::default(),
            watercolor_tip: brush.shape.watercolor_tip,
            follow_direction: brush.shape.follow_direction,
            random_turn: brush.random_tip_turn(),
            mode: match tool {
                layer_core::StrokeTool::Brush => DabMode::Paint,
                layer_core::StrokeTool::Eraser => DabMode::Erase,
            },
            execution,
            grain,
            paper: None,
            rendering: layer_core::BrushRendering { alpha_threshold: brush.strength_scaled_cutoff(), ..brush.rendering },
            wet_mix: layer_core::BrushWetMix {
                charge: brush.target_range(layer_core::BrushTarget::Deposit).1.clamp(0.0, 1.0),
                dilution: brush.target_range(layer_core::BrushTarget::Dilution).0.clamp(0.0, 1.0),
                pull: if brush.is_stamp() { brush.target_range(layer_core::BrushTarget::Pull).1.clamp(0.0, 1.0) } else { brush.wet_mix.pull },
                ..brush.wet_mix.in_effect()
            },
            transport: brush.transport.clone(),
            deform: brush.deform,
            blender: brush.blender,
            liquify: None,
            contact,
            full_contacts_cover_end_pose: brush.full_contacts_cover_end_pose(),
            retouch: None,
            blend_space: layer_core::BlendSpace::Linear,
            second_brush: brush.second_brush_for(tool, false).map(|sec| {
                let sub = sec.resolved_brush(brush);
                let mut st = Self::for_brush(&sub, layer_core::StrokeTool::Brush);
                st.blend_space = layer_core::BlendSpace::Linear;
                Box::new(SecondBrushStyle { style: st, join: sec.join, strength: sec.strength })
            }),
            second_color_tip: brush.second_color_for(tool, false).cloned(),
            stroke_color: Some([
                brush.color_rgba_linear[0],
                brush.color_rgba_linear[1],
                brush.color_rgba_linear[2],
            ]),
            recursive_opacity: if execution == BrushExecution::Dry && brush.is_recursive_mixing() {
                brush.resolved_opacity()
            } else {
                1.0
            },
            second_color: std::array::from_fn(|i| brush.color_dynamics.secondary_color_rgba_linear[i]),
            grain_seed: None,
            ordered_stamp: brush.stabilization.filter == layer_core::InputFilter::Ordered,
            classic_tip_lod: brush.options.as_deref().is_some_and(|o| o.classic_tip_lod),
            sharp_grain: brush.options.as_deref().is_some_and(|o| o.sharp_grain),
            recursive_mixing: brush.options.as_deref().is_some_and(|o| o.recursive_mixing),
            burnt_edge_blend: brush
                .options
                .as_deref()
                .and_then(|o| o.burnt_edge_blend)
                .unwrap_or(layer_core::BrushBlendMode::Multiply),
            gamma_blend: brush.options.as_deref().is_some_and(|o| o.gamma_blend),
            native_grain: brush.supports_native_stamp_grain(),
            grain_ceiling_mapped: brush.changes(layer_core::BrushTarget::GrainInteriorStreaks),
            wide_on_screen: false,
            pooled_contact: false,
            symmetry: None,
        }
    }
}

/// A retouching tool is ready to paint on `target`. Renderers prepare what its
/// strokes need before pen-down, and may cache reference pixels around
/// `points`, in document coordinates, while nothing is painting.
#[derive(Clone, Debug, PartialEq)]
pub struct RetouchPreparation {
    pub execution: BrushExecution,
    pub target: SourceTarget,
    pub retouch: layer_core::Retouch,
    pub points: Vec<Point>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DabBatchKind {
    /// Ordered fill / destructive mask application between committed strokes.
    RasterOperation(u32),
    /// Incrementally changes the persistent active-layer image.
    Persistent,
    /// Replaces renderer-owned predicted-input preview state for this frame.
    Preview,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DabBatch {
    /// Relative index of the end completion that owns this preview contact.
    pub preview_end: Option<u32>,
    /// Stable stroke identity. Stateful GPU resources use this to distinguish
    /// adjacent strokes that happen to share the same brush style.
    pub stroke_id: StrokeId,
    pub target: SourceTarget,
    pub kind: DabBatchKind,
    /// This batch contains the first committed or provisional contacts of the
    /// stroke. A batch may carry only a boundary and contain zero dabs.
    pub stroke_start: bool,
    /// The stroke ended after this batch. Renderers finalize stroke-scoped
    /// accumulation and edge work after its contacts.
    pub stroke_end: bool,
    pub held_preview: bool,
    pub first_dab: u32,
    pub dab_count: u32,
    pub first_stroke_dab: u64,
    pub style: DabStyle,
    pub damage: Rect,
}

impl DabBatch {
    pub fn primary_count(&self, dabs: &[Dab]) -> u32 {
        dabs.get(self.first_dab as usize..).and_then(|rest| rest.get(..self.dab_count as usize))
            .map_or(self.dab_count, |range| range.iter().filter(|dab| !dab.is_second_tip()).count() as u32)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WetContext {
    pub paper: Option<layer_core::paper::PaperBinding>,
    pub selection: Option<std::sync::Arc<layer_core::Selection>>,
    pub alpha_locked: bool,
}
impl WetContext {
    pub fn of(style: &DabStyle) -> Self {
        Self { paper: style.paper.clone(), selection: style.selection.clone(), alpha_locked: style.alpha_locked }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct WetRestore {
    pub target: SourceTarget,
    pub revision: layer_core::raster::RasterIdentity,
    pub wash: Result<Option<(StrokeId, WetContext)>, ()>,
}
pub fn refuse_wet_restores(renderer: &mut impl CanvasRenderer, roots: &[(SourceTarget, layer_core::raster::RasterRevision)]) -> Vec<WetRestore> {
    roots.iter().map(|(target, root)| {
        renderer.discard_wash(*target);
        WetRestore { target: *target, revision: root.identity(), wash: Err(()) }
    }).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WetLayerStatus {
    pub target: SourceTarget,
    pub stroke: StrokeId,
    pub current_capture: Option<layer_core::raster::RasterIdentity>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WetStatus {
    pub restores: Option<Vec<WetRestore>>,
    pub wet: Vec<WetLayerStatus>,
    pub dropped: Vec<(SourceTarget, StrokeId)>,
    pub quiet: Vec<(SourceTarget, u64)>,
    pub unowned: Vec<SourceTarget>,
}

impl WetStatus {
    pub fn record_restores(&mut self, restores: impl IntoIterator<Item = WetRestore>) {
        let accepted = self.restores.get_or_insert_with(Vec::new);
        for restore in restores {
            self.quiet.retain(|(target, _)| *target != restore.target);
            self.unowned.retain(|target| *target != restore.target);
            self.dropped.retain(|(target, _)| *target != restore.target);
            accepted.push(restore);
        }
    }
}

pub const MAX_WATERCOLOR_INTERVAL_DABS: usize = 1024;
pub const WATERCOLOR_TRANSPORT_MARGIN: f32 = 32.;

pub fn watercolor_footprint(dabs: &[Dab], margin: bool, tiles: [u32; 2]) -> impl Iterator<Item = [u32; 2]> + '_ {
    let side = layer_core::raster::TILE_SIZE as f32;
    dabs.iter().filter(|dab| dab.flow > 0.).flat_map(move |dab| {
        let r = dab.radii[0].max(dab.radii[1]);
        let reach = if margin { r * 2.5 + 12. + WATERCOLOR_TRANSPORT_MARGIN } else { r * 1.45 + 12. };
        let span = |center: f32, tiles: u32| {
            let [first, last] = [center - reach, center + reach].map(|v| (v / side).floor());
            first.max(0.) as u32..(last + 1.).clamp(0., tiles as f32) as u32
        };
        let [columns, rows] = [span(dab.center.x, tiles[0]), span(dab.center.y, tiles[1])];
        rows.flat_map(move |y| columns.clone().map(move |x| [x, y]))
    })
}

pub const MAX_SMUDGE_DABS_PER_BATCH: usize = 6;
pub const MATERIAL_TILE_CELLS: u64 = 8_192;
pub const STAMP_SLOT_SIDE: u32 = 64;
pub const MAX_WET_STAMP_PLOTS: usize = 32;
pub const MIX_ONE_BATCH_BUDGET: u64 = 2_048;
pub const POOLED_ABOVE_PX: f32 = 2048.0;

pub fn stamp_mix_as_one_batchable(style: &DabStyle) -> bool {
    style.wet_mix.mix_as_one && style.copies() == 1 && style.mode == DabMode::Paint
        && style.rendering.accumulation == layer_core::BrushAccumulation::Flow
        && style.rendering.blend_mode == layer_core::BrushBlendMode::Normal
        && style.grain.is_none() && style.paper.is_none()
        && style.second_brush.is_none() && style.second_color_tip.is_none()
        && !style.has_active_tip_colors()
}

pub fn mix_one_box_samples(b: PixelBox, s: u32) -> u64 {
    u64::from((b.2 - 1) / s - b.0 / s + 1).saturating_mul(u64::from((b.3 - 1) / s - b.1 / s + 1))
}

pub fn stamp_mix_as_one_box(style: &DabStyle, dab: &Dab, extent: [u32; 2]) -> Option<PixelBox> {
    stamp_dab_pixel_bounds_for_style(dab, style, extent, 0)
        .or_else(|| stamp_dab_full_pixel_bounds(dab, style, extent, 0))
}

pub fn stamp_mix_as_one_step(style: &DabStyle, dab: &Dab, extent: [u32; 2]) -> u32 {
    let step_for = |w: f32, h: f32, mut s: u32| {
        let (w, h) = (f64::from(w.max(1.0)), f64::from(h.max(1.0)));
        while ((w / f64::from(s)).ceil() as u64 + 1).saturating_mul((h / f64::from(s)).ceil() as u64 + 1) > 1_536 && s < (1 << 16) {
            s *= 2;
        }
        s
    };
    let max_r = style.tip_bounds.iter().fold([0.0f32; 2], |acc, b| {
        let Some([x0, y0, x1, y1]) = b.local_rect(stamp_tip_lod(dab, style, b.side(), 0)) else { return acc };
        [acc[0].max(x1.max(-x0)), acc[1].max(y1.max(-y0))]
    });
    let unturned = if max_r == [0.0, 0.0] { [1.0, 1.0] } else { max_r };
    let [uw, uh] = [0, 1].map(|a| 2.0 * (dab.radii[a].abs().max(1.0) * unturned[a] + 1.0));
    let [hx, hy] = stamp_half_extent(dab, style, 0, style.tip_reach(dab, 0).unwrap_or([1.0, 1.0]));
    let mut s = step_for(2.0 * hx, 2.0 * hy, step_for(uw, uh, 1));
    if let Some(b) = stamp_mix_as_one_box(style, dab, extent) {
        while mix_one_box_samples(b, s) > MIX_ONE_BATCH_BUDGET && s < (1 << 16) { s *= 2; }
    }
    s
}

pub fn stamp_wet_dispatch_len(len: usize, k: usize, exchanged: u32) -> usize {
    let opening = k.saturating_sub(exchanged as usize).min(len);
    opening + (len - opening) / k * k
}

pub fn stamp_wet_groups<'a>(
    style: &DabStyle, dabs: &'a [Dab], extent: [u32; 2], exchanged: u32,
) -> Vec<&'a [Dab]> {
    if !style.wet_mix.mix_as_one {
        let (contact, k) = (style.copies(), style.wet_microbatch_k());
        let (opening, rest) = dabs.split_at((k.saturating_sub(exchanged as usize) * contact).min(dabs.len()));
        return opening.chunks(contact).chain(rest.chunks(k * contact)).collect();
    }
    if !stamp_mix_as_one_batchable(style) { return dabs.chunks(style.copies()).collect(); }
    let (mut groups, mut i) = (Vec::new(), 0);
    while i < dabs.len() {
        let (mut end, mut plots, mut s_min, mut ubox) = (i, 0usize, u32::MAX, None::<PixelBox>);
        while end < dabs.len() {
            let dab = stamp_hairline(dabs[end], style, 0);
            let Some(b) = stamp_dab_is_fed(style.rendering.accumulation, &dab)
                .then(|| stamp_mix_as_one_box(style, &dab, extent)).flatten()
            else { end += 1; continue; };
            let next_box = ubox.map_or(b, |u| (u.0.min(b.0), u.1.min(b.1), u.2.max(b.2), u.3.max(b.3)));
            let next_s = s_min.min(stamp_mix_as_one_step(style, &dab, extent));
            if plots > 0 && (plots + 1 > MAX_WET_STAMP_PLOTS || mix_one_box_samples(next_box, next_s) > MIX_ONE_BATCH_BUDGET) {
                break;
            }
            (ubox, s_min, plots, end) = (Some(next_box), next_s, plots + 1, end + 1);
        }
        groups.push(&dabs[i..end]);
        i = end;
    }
    groups
}

pub fn stamp_wet_strip_groups<'a>(
    style: &DabStyle, dabs: &'a [Dab], extent: [u32; 2],
) -> Vec<&'a [Dab]> {
    if style.wet_mix.mix_as_one { return stamp_wet_groups(style, dabs, extent, 0); }
    let (contact, open, k) = (style.copies(), style.wet_microbatch_k(), style.wet_strip_k());
    let (opening, rest) = dabs.split_at((open * contact).min(dabs.len()));
    opening.chunks(contact).chain(rest.chunks(k * contact)).collect()
}

pub fn stamp_expand_wet_dabs(style: &DabStyle, slice: &[Dab], last_dab: &mut Option<Dab>) -> Vec<Dab> {
    let sub = style.wet_substeps();
    let primaries = slice.iter().copied().filter(|dab| !dab.is_second_tip());
    if sub <= 1 {
        let out: Vec<Dab> = primaries.collect();
        if let Some(&last) = out.last() {
            *last_dab = Some(last);
        }
        return out;
    }
    let scale_flow = matches!(
        style.rendering.accumulation,
        layer_core::BrushAccumulation::Flow | layer_core::BrushAccumulation::Gradual
    );
    let grain_elig = style.grain_eligibility();
    let interp_grain_frame = grain_elig.follows_stroke() || grain_elig.contact;
    let mut out = Vec::with_capacity(slice.len() * sub);
    for dab in primaries {
        if let Some(prev) = *last_dab {
            let dist = (dab.center.x - prev.center.x).hypot(dab.center.y - prev.center.y);
            let diam = (dab.radii[0].max(dab.radii[1]) * 2.0).max(1.0);
            if dist > 0.05 * diam && dist <= 1.2 * diam {
                let n = (dist / (0.05 * diam)).ceil().clamp(1.0, sub as f32) as usize;
                let scale_f = |f: f32| {
                    if scale_flow && f < 1.0 {
                        1.0 - (1.0 - f.clamp(0.0, 1.0)).powf(1.0 / n as f32)
                    } else {
                        f
                    }
                };
                let heading = |dab: &Dab| dab.motion[1].atan2(dab.motion[0]);
                let turned = layer_core::wrapped_angle_delta(heading(&prev), heading(&dab));
                for step in 1..=n {
                    let t = step as f32 / n as f32;
                    let lerp = |a: f32, b: f32| a + (b - a) * t;
                    let rx = lerp(prev.rotation[0], dab.rotation[0]);
                    let ry = lerp(prev.rotation[1], dab.rotation[1]);
                    let rl = rx.hypot(ry).max(1e-6);
                    let mut interp = dab;
                    interp.center = Point {
                        x: lerp(prev.center.x, dab.center.x),
                        y: lerp(prev.center.y, dab.center.y),
                    };
                    interp.radii = [lerp(prev.radii[0], dab.radii[0]), lerp(prev.radii[1], dab.radii[1])];
                    interp.rotation = [rx / rl, ry / rl];
                    let (sin, cos) = turned.mul_add(t, heading(&prev)).sin_cos();
                    interp.motion = [cos, sin];
                    interp.color_rgba_linear =
                        std::array::from_fn(|i| lerp(prev.color_rgba_linear[i], dab.color_rgba_linear[i]));
                    interp.flow = scale_f(lerp(prev.flow, dab.flow));
                    interp.hardness = lerp(prev.hardness, dab.hardness);
                    interp.dilution = lerp(prev.dilution, dab.dilution);
                    interp.material = std::array::from_fn(|i| lerp(prev.material[i], dab.material[i]));
                    interp.contact = std::array::from_fn(|i| lerp(prev.contact[i], dab.contact[i]));
                    if prev.live.size_scale != dab.live.size_scale {
                        interp.live.size_scale = if step == n { dab.live.size_scale } else { lerp(prev.live.size_scale, dab.live.size_scale) };
                    }
                    if step < n && style.second_color_tip.is_some() && (prev.live.has_colors || dab.live.has_colors) {
                        let sec_of = |d: Dab| d.live.base_colors().map_or(style.second_color, |c| [c[1][0], c[1][1], c[1][2]]);
                        let (a_sec, b_sec) = (sec_of(prev), sec_of(dab));
                        if a_sec != b_sec {
                            let mut pair = dab.live.base_colors().or_else(|| prev.live.base_colors()).unwrap();
                            for i in 0..3 { pair[1][i] = lerp(a_sec[i], b_sec[i]); }
                            interp.live = interp.live.with_base_colors(Some(pair));
                        }
                    }
                    if interp_grain_frame {
                        interp.previous[1] = lerp(prev.previous[1], dab.previous[1]);
                        interp.previous[2] = lerp(prev.previous[2], dab.previous[2]);
                        interp.previous_contact[0] = lerp(prev.previous_contact[0], dab.previous_contact[0]);
                        interp.previous_contact[1] = lerp(prev.previous_contact[1], dab.previous_contact[1]);
                        let delta = layer_core::wrapped_angle_delta(prev.previous_contact[2], dab.previous_contact[2]);
                        interp.previous_contact[2] = if grain_elig.follows_stroke()
                            && delta.abs() >= layer_core::STROKE_REVERSAL_TURN_RADIANS
                        {
                            dab.previous_contact[2]
                        } else {
                            prev.previous_contact[2] + delta * t
                        };
                        interp.previous_contact[3] = lerp(prev.previous_contact[3], dab.previous_contact[3]);
                    }
                    out.push(interp);
                }
                *last_dab = Some(dab);
                continue;
            }
        }
        out.push(dab);
        *last_dab = Some(dab);
    }
    out
}

pub const MIX_ONE_PAIR_MIN_SIZE_PX: f32 = 256.0;
pub const MIX_ONE_PAIR_MAX_SHIFT_FRACTION: f32 = 0.0125;

fn mix_one_pair_midpoint(a: Dab, b: Dab) -> Dab {
    let mid = |x: f32, y: f32| 0.5 * (x + y);
    let mid_dir = |u: [f32; 2], v: [f32; 2]| {
        let a0 = u[1].atan2(u[0]);
        let (s, c) = (a0 + 0.5 * layer_core::wrapped_angle_delta(a0, v[1].atan2(v[0]))).sin_cos();
        [c, s]
    };
    Dab {
        center: Point { x: mid(a.center.x, b.center.x), y: mid(a.center.y, b.center.y) },
        radii: [mid(a.radii[0], b.radii[0]), mid(a.radii[1], b.radii[1])],
        rotation: mid_dir(a.rotation, b.rotation),
        motion: mid_dir(a.motion, b.motion),
        color_rgba_linear: std::array::from_fn(|i| mid(a.color_rgba_linear[i], b.color_rgba_linear[i])),
        flow: mid(a.flow, b.flow),
        hardness: mid(a.hardness, b.hardness),
        dilution: mid(a.dilution, b.dilution),
        material: [mid(a.material[0], b.material[0]), mid(a.material[1], b.material[1]), mid(a.material[2], b.material[2]), 2.0],
        contact: [mid(a.contact[0], b.contact[0]), mid(a.contact[1], b.contact[1]), b.contact[2], a.contact[3]],
        ..a
    }
}

pub fn stamp_pair_wet_dabs(
    style: &DabStyle, down_flow: f32, down_colors: [[f32; 4]; 2], dabs: &[Dab],
    pending: &mut Option<Dab>, started: &mut bool, flush_tail: bool,
) -> Vec<Dab> {
    if !stamp_mix_as_one_batchable(style) || style.ordered_stamp { return dabs.to_vec(); }
    let same_bases = |a: &Dab, b: &Dab| {
        a.live.size_scale == b.live.size_scale
            && a.live.base_strength().unwrap_or(down_flow) == b.live.base_strength().unwrap_or(down_flow)
            && a.live.base_colors().unwrap_or(down_colors) == b.live.base_colors().unwrap_or(down_colors)
    };
    let mut out = Vec::with_capacity(dabs.len());
    for &dab in dabs {
        if !*started { *started = true; out.push(dab); continue; }
        let size_b = 2.0 * dab.radii[0].max(dab.radii[1]);
        if let Some(a) = pending.take() {
            let size_a = 2.0 * a.radii[0].max(a.radii[1]);
            let size = size_a.min(size_b);
            let gap = (dab.center.x - a.center.x).hypot(dab.center.y - a.center.y);
            let turn = layer_core::wrapped_angle_delta(a.rotation[1].atan2(a.rotation[0]), dab.rotation[1].atan2(dab.rotation[0])).abs();
            if size >= MIX_ONE_PAIR_MIN_SIZE_PX
                && gap + turn * (0.5 * size_a.max(size_b)) < MIX_ONE_PAIR_MAX_SHIFT_FRACTION * size
                && same_bases(&a, &dab)
            {
                out.push(mix_one_pair_midpoint(a, dab));
                continue;
            }
            out.push(a);
        }
        if size_b >= MIX_ONE_PAIR_MIN_SIZE_PX { *pending = Some(dab); } else { out.push(dab); }
    }
    if flush_tail && let Some(a) = pending.take() { out.push(a); }
    out
}

pub fn stamp_wet_valid_dab(style: &DabStyle, dab: Dab, extent: [u32; 2]) -> Option<Dab> {
    let dab = stamp_hairline(dab, style, 0);
    let analytic = matches!(style.tip, BrushTip::AnalyticEllipse);
    (stamp_dab_is_fed(style.rendering.accumulation, &dab)
        && stamp_dab_pixel_bounds_shifted(&dab, analytic, extent, 0).is_some())
    .then_some(dab)
}

pub fn stamp_wet_work(
    style: &DabStyle,
    slice: &[Dab],
    extent: [u32; 2],
    exchanged: u32,
    limit: Option<u64>,
) -> (usize, u64) {
    let analytic = matches!(style.tip, BrushTip::AnalyticEllipse);
    let (mut taken, mut cells) = (0usize, 0u64);
    for group in stamp_wet_groups(style, slice, extent, exchanged) {
        let (mut n, mut area) = (0u64, 0u64);
        for copy in 0..style.copies() {
            let laid = style.copy_dabs(group, copy).filter_map(|dab| stamp_dab_pixel_bounds_shifted(dab, analytic, extent, 0));
            let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
            for (a, b, c, d) in laid {
                (x0, y0, x1, y1) = (x0.min(a), y0.min(b), x1.max(c), y1.max(d));
                n += 1;
            }
            area += u64::from(x1.saturating_sub(x0)) * u64::from(y1.saturating_sub(y0));
        }
        let next_cells = if area > 0 {
            cells.saturating_add(stamp_wet_pickup_cells(style, n) + area + 16_384)
        } else {
            cells
        };
        if let Some(max_cells) = limit && taken > 0 && next_cells > max_cells {
            break;
        }
        cells = next_cells;
        taken += group.len();
    }
    (taken, cells)
}

pub const MAX_STAMP_PAIRS_PER_SUBMISSION: u64 = 1 << 20;
pub const LIVE_EDIT_PREVIEW_PAIRS: u64 = 1 << 19;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StampSubRange {
    pub tile_clip: [u32; 4],
    pub is_first: bool,
    pub is_last: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StampStepCost {
    pub pairs: u64,
    pub work: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StampCursor {
    pub tile: [u32; 2],
    pub dab: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StampStepPlan {
    pub dabs: [usize; 2],
    pub tile_size: Option<u32>,
    pub sub_range: Option<StampSubRange>,
    pub next_cursor: Option<StampCursor>,
    pub cost: StampStepCost,
}

pub fn stamp_second_style(style: &DabStyle, second: &SecondBrushStyle) -> DabStyle {
    let grain = second.style.grain.clone().map(|mut grain| {
        grain.color = None;
        grain
    });
    DabStyle {
        mode: DabMode::Paint,
        blend_space: layer_core::BlendSpace::Linear,
        alpha_locked: false,
        tip_colors: Default::default(),
        grain,
        wet_mix: BrushWetMix::default(),
        selection: None,
        second_brush: None,
        second_color_tip: None,
        symmetry: style.symmetry,
        paper: second.style.paper.clone().or_else(|| style.paper.clone()),
        grain_seed: second.style.grain_seed.or_else(|| style.grain_seed.map(|s| s ^ 0x5345_4332)),
        pooled_contact: false,
        ..second.style.clone()
    }
}

fn stamp_field_style(style: &DabStyle, tip: BrushTip, anti_aliasing: bool) -> DabStyle {
    DabStyle {
        mode: DabMode::Paint,
        blend_space: layer_core::BlendSpace::Linear,
        tip,
        tip_colors: Default::default(),
        opacity: 1.0,
        alpha_locked: false,
        grain: None,
        rendering: layer_core::BrushRendering {
            accumulation: layer_core::BrushAccumulation::Max,
            anti_aliasing,
            ..Default::default()
        },
        wet_mix: BrushWetMix::default(),
        selection: None,
        second_brush: None,
        second_color_tip: None,
        pooled_contact: false,
        ..style.clone()
    }
}

pub fn stamp_second_hit(hit: &Dab) -> Dab {
    let fx = if hit.texture_sign[0] < 0.0 { -1.0 } else { 1.0 };
    Dab { texture_sign: [fx, hit.texture_sign[1]], ..*hit }
}

pub fn stamp_wet_edge(style: &DabStyle, is_mask: bool) -> bool {
    style.rendering.wet_edge > 0.0
        && style.is_stamp()
        && !style.ordered_stamp
        && (is_mask || !style.stamp_wet_mix() || style.wet_mix.lays_paint())
}

pub fn stamp_depth_style(style: &DabStyle) -> DabStyle {
    stamp_field_style(style, style.tip.clone(), true)
}

pub fn stamp_depth_dab(style: &DabStyle, dab: &Dab, is_mask: bool) -> Option<Dab> {
    let dab = stamp_hairline(*dab, style, 0);
    let paint_left = if is_mask || !style.stamp_wet_mix() { 1.0 } else { (dab.material[2] / style.wet_mix.charge.max(f32::MIN_POSITIVE)).clamp(1e-6, 1.0) };
    (!dab.is_second_tip() && stamp_dab_is_fed(style.rendering.accumulation, &dab)).then(|| Dab {
        color_rgba_linear: [0.0, 0.0, 0.0, 1.0],
        flow: paint_left.powf(2.0 / 3.0),
        hardness: if style.tip == BrushTip::AnalyticEllipse { dab.hardness.min(0.75) } else { dab.hardness },
        ..dab
    })
}

pub type PixelBox = (u32, u32, u32, u32);

fn stamp_group_metrics(bounds: impl Iterator<Item = PixelBox>) -> (u32, u64, u64) {
    const SIZES: [u32; 3] = [16, 32, 64];
    let (mut scores, mut pairs, mut n) = ([0u64; 3], [0u64; 3], 0u64);
    for (x0, y0, x1, y1) in bounds {
        n += 1;
        for (slot, &s) in SIZES.iter().enumerate() {
            let tiles = u64::from(x1.div_ceil(s) - x0 / s) * u64::from(y1.div_ceil(s) - y0 / s);
            let area = u64::from(s) * u64::from(s);
            scores[slot] = scores[slot].saturating_add(tiles * (area + 512));
            pairs[slot] = pairs[slot].saturating_add(tiles * area);
        }
    }
    let best = (0..3).min_by_key(|&i| scores[i]).unwrap();
    (SIZES[best], pairs[best], n)
}

pub fn stamp_tile_size(style: &DabStyle, dabs: &[Dab], extent: [u32; 2], display_shift: u32) -> u32 {
    stamp_group_metrics(dabs.iter().filter_map(|dab| {
        let dab = stamp_hairline(*dab, style, display_shift);
        (dab.is_second_tip() || stamp_dab_is_fed(style.rendering.accumulation, &dab))
            .then(|| stamp_dab_pixel_bounds_for_style(&dab, style, extent, display_shift))?
    })).0
}

fn stamp_step_bounds(style: &DabStyle, second: Option<&DabStyle>, dab: &Dab, extent: [u32; 2]) -> Option<PixelBox> {
    let (style, dab) = if dab.is_second_tip() { (second?, stamp_second_hit(dab)) } else { (style, *dab) };
    let dab = stamp_hairline(dab, style, 0);
    stamp_dab_is_fed(style.rendering.accumulation, &dab).then(|| stamp_dab_pixel_bounds_for_style(&dab, style, extent, 0))?
}

fn wet_load_cells(style: &DabStyle) -> u64 {
    const LOAD_CELLS: u64 = 64 * 64;
    let mix = style.wet_mix;
    LOAD_CELLS * if mix.average > 0.0 { 4 } else if mix.blur > 0.0 || mix.mix_as_one { 3 } else { 1 }
}

pub fn stamp_wet_pickup_cells(style: &DabStyle, n: u64) -> u64 {
    if n == 0 { 0 } else if style.wet_mix.mix_as_one { MIX_ONE_BATCH_BUDGET * style.copies() as u64 } else { n * wet_load_cells(style) }
}

fn wet_overhead(style: &DabStyle, n: u64, with_pickup: bool) -> u64 {
    if n == 0 { return 0; }
    let pickup = if with_pickup { stamp_wet_pickup_cells(style, n) } else { 0 };
    pickup + 16_384
}

struct StampTiles {
    lo: [u32; 2],
    w: u32,
    h: u32,
    boxes: Vec<Option<[u32; 4]>>,
    counts: Vec<i64>,
}

impl StampTiles {
    fn new(bounds: &[Option<PixelBox>], ts: u32) -> Self {
        let boxes: Vec<_> = bounds.iter().map(|b| b.map(|(x0, y0, x1, y1)| [x0 / ts, y0 / ts, x1.div_ceil(ts), y1.div_ceil(ts)])).collect();
        let lo = boxes.iter().flatten().fold([u32::MAX; 2], |l, b| [l[0].min(b[0]), l[1].min(b[1])]);
        let hi = boxes.iter().flatten().fold([0; 2], |h, b| [h[0].max(b[2]), h[1].max(b[3])]);
        let (w, h, stride) = (hi[0].saturating_sub(lo[0]), hi[1].saturating_sub(lo[1]), hi[0].saturating_sub(lo[0]) as usize + 1);
        let mut counts = vec![0i64; stride * (h as usize + 1)];
        for [x0, y0, x1, y1] in boxes.iter().flatten().map(|b| [b[0] - lo[0], b[1] - lo[1], b[2] - lo[0], b[3] - lo[1]].map(|v| v as usize)) {
            for (i, d) in [(y0 * stride + x0, 1), (y0 * stride + x1, -1), (y1 * stride + x0, -1), (y1 * stride + x1, 1)] { counts[i] += d; }
        }
        for i in (1..counts.len()).filter(|i| i % stride != 0) { counts[i] += counts[i - 1]; }
        for i in stride..counts.len() { counts[i] += counts[i - stride]; }
        Self { lo, w, h, boxes, counts }
    }

    fn count(&self, x: u32, y: u32) -> u64 {
        self.counts[y as usize * (self.w as usize + 1) + x as usize] as u64
    }
}

fn stamp_tile_cost(entries: u64, ts: u32, wet_oh: Option<u64>) -> StampStepCost {
    let pairs = entries.saturating_mul(u64::from(ts * ts));
    StampStepCost { pairs, work: pairs.saturating_add(wet_oh.unwrap_or(entries.saturating_mul(256))) }
}

#[allow(clippy::too_many_arguments)]
fn stamp_tile_step(
    bounds: &[Option<PixelBox>], ts: u32, extent: [u32; 2], cursor: Option<StampCursor>,
    split_stack: bool, wet_oh: Option<u64>, max_work: u64, max_pairs: u64,
) -> StampStepPlan {
    let t = StampTiles::new(bounds, ts);
    let fits = |e: u64| { let c = stamp_tile_cost(e, ts, wet_oh); c.pairs <= max_pairs && c.work <= max_work };
    let (w, h, [lx, ly]) = (t.w, t.h, t.lo);
    if w == 0 || h == 0 {
        return StampStepPlan { dabs: [0, bounds.len()], tile_size: Some(ts), ..Default::default() };
    }
    let nonempty = |from: u32| (from..w * h).find(|&i| t.count(i % w, i / w) > 0).map(|i| ([i % w, i / w], 0));
    let ([cx, cy], dab) = cursor.map_or_else(|| nonempty(0).unwrap_or(([0, 0], 0)), |c| ([c.tile[0] - lx, c.tile[1] - ly], c.dab));
    let row = |y: u32| (0..w).map(|x| t.count(x, y)).sum::<u64>();
    let (rect, e, next, dabs) = if dab == 0 && (0..cx).all(|x| t.count(x, cy) == 0) && fits(row(cy)) {
        let (mut e, mut ey) = (row(cy), cy + 1);
        while ey < h && fits(e + row(ey)) { e += row(ey); ey += 1; }
        ([0, cy, w, ey], e, nonempty(ey * w), [0, bounds.len()])
    } else if dab == 0 && (fits(t.count(cx, cy)) || !split_stack) {
        let (mut e, mut ex) = (t.count(cx, cy), cx + 1);
        while ex < w && fits(e + t.count(ex, cy)) { e += t.count(ex, cy); ex += 1; }
        ([cx, cy, ex, cy + 1], e, nonempty(cy * w + ex), [0, bounds.len()])
    } else {
        let tile = [cx + lx, cy + ly];
        let touches = |b: &Option<[u32; 4]>| b.is_some_and(|[x0, y0, x1, y1]| x0 <= tile[0] && tile[0] < x1 && y0 <= tile[1] && tile[1] < y1);
        let (mut e, mut end) = (0u64, dab);
        while end < bounds.len() && !(touches(&t.boxes[end]) && e > 0 && !fits(e + 1)) {
            e += u64::from(touches(&t.boxes[end]));
            end += 1;
        }
        let next = if end < bounds.len() { Some(([cx, cy], end)) } else { nonempty(cy * w + cx + 1) };
        ([cx, cy, cx + 1, cy + 1], e, next, [dab, end])
    };
    let next_cursor = next.map(|([x, y], dab)| StampCursor { tile: [x + lx, y + ly], dab });
    let tile_clip = [(rect[0] + lx) * ts, (rect[1] + ly) * ts, ((rect[2] + lx) * ts).min(extent[0]), ((rect[3] + ly) * ts).min(extent[1])];
    StampStepPlan {
        dabs,
        tile_size: Some(ts),
        sub_range: Some(StampSubRange { tile_clip, is_first: cursor.is_none(), is_last: next_cursor.is_none() }),
        next_cursor,
        cost: stamp_tile_cost(e, ts, wet_oh),
    }
}

fn stamp_hot_tile_size(bounds: &[Option<PixelBox>], preferred: u32, fits: impl Fn(StampStepCost) -> bool, wet_oh: Option<u64>) -> u32 {
    let hottest = |ts| { let t = StampTiles::new(bounds, ts); (0..t.h).flat_map(|y| (0..t.w).map(move |x| (x, y))).map(|(x, y)| t.count(x, y)).max() };
    [64u32, 32].into_iter().filter(|&ts| ts <= preferred).find(|&ts| fits(stamp_tile_cost(hottest(ts).unwrap_or(0), ts, wet_oh))).unwrap_or(16)
}

pub fn stamp_step_plan(
    batch: &DabBatch, slice: &[Dab], extent: [u32; 2], exchanged: u32,
    resume: Option<(u32, StampCursor)>, max_work: u64, max_pairs: u64,
) -> StampStepPlan {
    let passes = 1 + u64::from(stamp_wet_edge(&batch.style, batch.target.is_coverage()));
    let mut plan = stamp_pass_plan(batch, slice, extent, exchanged, resume, max_work / passes, max_pairs / passes);
    plan.cost = StampStepCost { pairs: plan.cost.pairs * passes, work: plan.cost.work * passes };
    plan
}

fn stamp_pass_plan(
    batch: &DabBatch, slice: &[Dab], extent: [u32; 2], exchanged: u32,
    resume: Option<(u32, StampCursor)>, max_work: u64, max_pairs: u64,
) -> StampStepPlan {
    let (style, is_mask) = (&batch.style, batch.target.is_coverage());
    let second = stamp_second_field(style, is_mask).map(|s| stamp_second_style(style, s));
    let bounds_of = |dabs: &[Dab]| -> Vec<_> { dabs.iter().map(|d| stamp_step_bounds(style, second.as_ref(), d, extent)).collect() };
    let fits = |c: StampStepCost| c.pairs <= max_pairs && c.work <= max_work;
    if style.stamp_wet_mix() && !is_mask {
        let mut groups = stamp_wet_groups(style, slice, extent, exchanged).into_iter();
        if let Some((ts, cursor)) = resume {
            let bounds = bounds_of(groups.next().unwrap_or_default());
            let oh = wet_overhead(style, bounds.iter().flatten().count() as u64, false);
            return stamp_tile_step(&bounds, ts, extent, Some(cursor), false, Some(oh), max_work, max_pairs);
        }
        let (mut taken, mut cost) = (0usize, StampStepCost::default());
        for group in groups {
            let bounds = bounds_of(group);
            let (ts, gp, n) = stamp_group_metrics(bounds.iter().flatten().copied());
            let oh = wet_overhead(style, n, true);
            let next = StampStepCost { pairs: cost.pairs.saturating_add(gp), work: cost.work.saturating_add(gp).saturating_add(oh) };
            if !fits(next) {
                if taken > 0 { break; }
                let ts = stamp_hot_tile_size(&bounds, ts, fits, Some(oh));
                return stamp_tile_step(&bounds, ts, extent, None, false, Some(oh), max_work, max_pairs);
            }
            (cost, taken) = (next, taken + group.len());
        }
        return StampStepPlan { dabs: [0, taken], cost, ..Default::default() };
    }
    let bounds = bounds_of(slice);
    if let Some((ts, cursor)) = resume {
        return stamp_tile_step(&bounds, ts, extent, Some(cursor), true, None, max_work, max_pairs);
    }
    let (ts, pairs, _) = stamp_group_metrics(bounds.iter().flatten().copied());
    let total = stamp_tile_cost(pairs / u64::from(ts * ts), ts, None);
    if fits(total) {
        return StampStepPlan { dabs: [0, slice.len()], tile_size: Some(ts), cost: total, ..Default::default() };
    }
    let ts = stamp_hot_tile_size(&bounds, ts, fits, None);
    stamp_tile_step(&bounds, ts, extent, None, true, None, max_work, max_pairs)
}

pub fn covered_tiles(rect: Rect) -> u32 {
    if rect.is_empty() {
        return 0;
    }
    let tile = layer_core::raster::TILE_SIZE as f32;
    let span = |min: f32, max: f32| ((max / tile).ceil() - (min.max(0.) / tile).floor()).max(0.) as u32;
    span(rect.min.x, rect.max.x) * span(rect.min.y, rect.max.y)
}

pub fn paint_work(
    batches: &[DabBatch],
    dabs: &[Dab],
    mut extent_of: impl FnMut(SourceTarget) -> [u32; 2],
) -> u64 {
    let mut cells = 0u64;
    for batch in batches {
        if batch.kind != DabBatchKind::Persistent || batch.style.execution.retouches() {
            continue;
        }
        if batch.style.stamp_wet_mix() && !batch.target.is_coverage() {
            let start = batch.first_dab as usize;
            let Some(slice) = dabs.get(start..start.saturating_add(batch.dab_count as usize)) else { continue };
            let exchanged = if batch.stroke_start { 0 } else { batch.first_stroke_dab as u32 };
            let (_, c) = stamp_wet_work(&batch.style, slice, extent_of(batch.target), exchanged, None);
            cells = cells.saturating_add(c);
        } else if !matches!(batch.style.execution, BrushExecution::Dry | BrushExecution::Watercolor) {
            let tiles = covered_tiles(batch.damage);
            if tiles > 0 {
                let passes = if batch.style.execution == BrushExecution::Smudge
                    && batch.style.blender.kind == layer_core::BlenderKind::Dither
                {
                    batch.dab_count.div_ceil(MAX_SMUDGE_DABS_PER_BATCH as u32)
                } else {
                    1
                };
                cells = cells.saturating_add(u64::from(tiles) * MATERIAL_TILE_CELLS * u64::from(passes));
            }
        }
    }
    cells
}

pub fn stamp_dab_flow_cap(rule: layer_core::BrushAccumulation, dab: &Dab) -> (f32, f32) {
    if !dab.flow.is_finite() || !dab.color_rgba_linear.into_iter().all(f32::is_finite) { return (0.0, 0.0); }
    let (pa, flow) = (dab.color_rgba_linear[3].clamp(0.0, 1.0), dab.flow.clamp(0.0, 1.0));
    match rule {
        layer_core::BrushAccumulation::Uniform | layer_core::BrushAccumulation::Capped => (flow, pa),
        layer_core::BrushAccumulation::Flow
        | layer_core::BrushAccumulation::Max
        | layer_core::BrushAccumulation::Gradual => (flow * pa, 1.0),
    }
}

pub fn stamp_dab_is_fed(rule: layer_core::BrushAccumulation, dab: &Dab) -> bool {
    let (eff_flow, cap) = stamp_dab_flow_cap(rule, dab);
    eff_flow > 0.0 && cap > 0.0
}

pub fn watercolor_dab_load(style: &DabStyle, dab: &Dab) -> f32 {
    let amount = dab.live.base_strength().unwrap_or(style.wet_mix.amount_of_paint);
    (dab.color_rgba_linear[3] * style.opacity * amount * style.wet_mix.density * (1.0 - style.wet_mix.dilution)).max(0.0)
}

fn stamp_thinnest_drawn(style: &DabStyle, display_shift: u32) -> f32 {
    let pixel = (1u32 << display_shift) as f32;
    let analytic = matches!(style.tip, BrushTip::AnalyticEllipse);
    if analytic && style.rendering.anti_aliasing {
        pixel
    } else {
        0.5 * pixel
    }
}

pub fn stamp_is_hairline(dab: &Dab, style: &DabStyle, display_shift: u32) -> bool {
    if style.ordered_stamp {
        return false;
    }
    let thinnest = dab.radii[0].min(dab.radii[1]);
    let least = stamp_thinnest_drawn(style, display_shift);
    if style.rendering.anti_aliasing {
        thinnest < least
    } else {
        thinnest <= least
    }
}

pub fn stamp_hairline(mut dab: Dab, style: &DabStyle, display_shift: u32) -> Dab {
    if !stamp_is_hairline(&dab, style, display_shift) {
        return dab;
    }
    let pixel = (1u32 << display_shift) as f32;
    let least = stamp_thinnest_drawn(style, display_shift);
    if !style.rendering.anti_aliasing {
        let snap = |v: f32| ((v / pixel).floor() + 0.5) * pixel;
        dab.center = Point { x: snap(dab.center.x), y: snap(dab.center.y) };
    } else {
        let paint = if matches!(style.tip, BrushTip::AnalyticEllipse) { style.edge_softening().thin_stamp_paint } else { 2.0 };
        dab.color_rgba_linear[3] *= (paint * dab.radii[0].min(dab.radii[1]) / pixel).min(1.0);
    }
    dab.radii = dab.radii.map(|r| r.max(least));
    dab
}

pub fn ordered_analytic_radius(rx: f32, thinning: f32, hardness: f32, no_aa: bool) -> f32 {
    let r = rx.max(0.0);
    if r <= 0.0 || !r.is_finite() { return 0.0; }
    let h = if thinning.is_finite() { thinning.clamp(0.0, 1.0) } else { 1.0 };
    let b = if h > 0.0 { r / h } else { r };
    let t = if hardness.is_finite() { ((hardness - 0.75) / 0.2).clamp(0.0, 1.0) } else { 1.0 };
    let z = 1.0 - t * (0.45 - 0.14 * b).max(0.0);
    let f = if no_aa || !b.is_finite() { 0.0 } else {
        0.25 * (b - 1.0).clamp(0.0, 1.0) * (1.0 - 0.5 * ((b - 8.0) / 24.0).clamp(0.0, 1.0))
    };
    (r * (1.096 + (0.971 - 1.096) * t) + h * ((0.36 + (0.735 - 0.36) * t) * z - f)).max(0.0)
}

#[derive(Clone, Copy, Debug)]
pub struct OrderedDabGeom {
    pub r: f32, pub hx: f32, pub hy: f32, pub pad_x: f32, pub pad_y: f32, pub cos: f32, pub sin: f32, pub elliptic: bool,
}
impl OrderedDabGeom {
    pub fn half_extent(self) -> [f32; 2] {
        let (ex, ey) = (self.hx + self.pad_x, self.hy + self.pad_y);
        let (c, s) = (self.cos, self.sin);
        let n = c * c + s * s;
        if n < 1e-12 {
            return [f32::MAX; 2];
        }
        if self.elliptic {
            [(ex * c).hypot(ey * s) / n, (ex * s).hypot(ey * c) / n]
        } else {
            [((ex * c).abs() + (ey * s).abs()) / n, ((ex * s).abs() + (ey * c).abs()) / n]
        }
    }
    pub fn tip_lod(self, style: &DabStyle, tip_side: u32) -> f32 {
        let rim = std::f32::consts::FRAC_1_SQRT_2;
        let (fill_x, fill_y) = ((self.hx - rim) / self.hx, (self.hy - rim) / self.hy);
        let w = if fill_y < fill_x { self.hx.min(rim / (1.0 - fill_y).max(1e-6)) } else { self.hx };
        let side = tip_side.max(1) as f32;
        let cap = if style.classic_tip_lod { 4.0 } else { 5.0 } + (side / 256.0).log2();
        (0.5 * side / w).log2().clamp(0.0, cap.max(0.0))
    }
    pub fn world_bounds(self, center: Point) -> [f32; 4] {
        let [dx, dy] = self.half_extent();
        [center.x - dx, center.y - dy, center.x + dx, center.y + dy]
    }
}

pub fn ordered_analytic_reach(r: f32, no_aa: bool) -> f32 {
    if no_aa { return 1.0; }
    let q = 2.0 * (r / 0.797 + std::f32::consts::FRAC_1_SQRT_2);
    3.0 * (q / 1024.0).max(1.0) * 1.001
}

pub fn ordered_dab_geom(dab: &Dab, style: &DabStyle, display_shift: u32) -> OrderedDabGeom {
    let analytic = matches!(style.tip, BrushTip::AnalyticEllipse);
    let no_aa = !style.rendering.anti_aliasing;
    let inv_scale = 1.0 / (1u32 << display_shift) as f32;
    let [cos, sin] = if dab.rotation[0].is_finite() && dab.rotation[1].is_finite() { dab.rotation } else { [1.0, 0.0] };
    let aspect = if dab.radii[0] > 0.0 && dab.radii[1].is_finite() {
        (dab.radii[1] / dab.radii[0]).clamp(0.05, 20.0)
    } else { 1.0 };
    let rim = std::f32::consts::FRAC_1_SQRT_2;
    let direct = style.stamp_direct_feedback(false);
    if analytic {
        let s = if dab.previous_contact[1] >= 1.0 { (dab.previous_contact[1] - 1.0).clamp(0.0, 1.0) } else { 1.0 };
        let grown = ordered_analytic_radius(dab.radii[0], s, dab.hardness, no_aa);
        let r = ((grown + 0.5) * inv_scale - 0.5).max(if direct { 0.5 } else { 0.25 });
        let (hx, hy) = (r, (r * aspect).max(0.001));
        let reach = ordered_analytic_reach(r, no_aa) / r;
        OrderedDabGeom { r, hx, hy, pad_x: hx * reach, pad_y: hy * reach, cos, sin, elliptic: true }
    } else {
        let r = ((dab.radii[0].max(0.0) + rim) * inv_scale - rim).max(if direct { 0.5 } else { 0.01 });
        let (hx, hy) = (r + rim, (r * aspect).max(0.001) + rim);
        OrderedDabGeom { r, hx, hy, pad_x: 1.0, pad_y: 1.0, cos, sin, elliptic: false }
    }
}

pub const STAMP_TIP_THIN_LIMIT: f32 = 2.3;

pub fn stamp_squashed_tip_lod(thin_texels_per_px: f32, long_texels_per_px: f32) -> f32 {
    long_texels_per_px
        .log2()
        .max((thin_texels_per_px / STAMP_TIP_THIN_LIMIT).log2())
}

pub fn stamp_tip_lod(dab: &Dab, style: &DabStyle, tip_side: u32, display_shift: u32) -> f32 {
    if style.ordered_stamp { return ordered_dab_geom(dab, style, display_shift).tip_lod(style, tip_side); }
    if !style.is_stamp() { return 0.0; }
    let inv_scale = 1.0 / (1u32 << display_shift) as f32;
    let [rx, ry] = dab.radii.map(|r| (r * inv_scale).max(0.005));
    let (thinnest, longest) = (rx.min(ry), rx.max(ry));
    if thinnest <= 1.0 { return -1.0; }
    let side = tip_side.max(1) as f32;
    let softer = style.edge_softening().picture_lod;
    if !matches!(style.tip, BrushTip::AnalyticEllipse) && rx.is_finite() && ry.is_finite() && rx != ry {
        return (stamp_squashed_tip_lod(side / (thinnest * 2.0), side / (longest * 2.0)) + softer).max(0.0);
    }
    ((side / (thinnest * 2.0)).log2() + softer).max(0.0)
}

fn clamp_pixel_box(cx: f32, cy: f32, hx: f32, hy: f32, extent: [u32; 2]) -> Option<(u32, u32, u32, u32)> {
    let min_x = (cx - hx).floor().max(0.0) as u32;
    let min_y = (cy - hy).floor().max(0.0) as u32;
    let max_x = ((cx + hx).ceil().max(0.0) as u32).min(extent[0]);
    let max_y = ((cy + hy).ceil().max(0.0) as u32).min(extent[1]);
    (min_x < max_x && min_y < max_y).then_some((min_x, min_y, max_x, max_y))
}

fn square_half_extent(dab: &Dab, analytic: bool, display_shift: u32, reach: [f32; 2]) -> [f32; 2] {
    let inv_scale = 1.0 / (1u32 << display_shift) as f32;
    let [rx, ry] = [0, 1].map(|a| (dab.radii[a] * inv_scale).max(1.0) * reach[a]);
    let [cos, sin] = dab.rotation;
    if analytic {
        [(rx * cos).hypot(ry * sin) + 1.0, (rx * sin).hypot(ry * cos) + 1.0]
    } else {
        [(rx * cos).abs() + (ry * sin).abs() + 1.0, (rx * sin).abs() + (ry * cos).abs() + 1.0]
    }
}

fn stamp_half_extent(dab: &Dab, style: &DabStyle, display_shift: u32, reach: [f32; 2]) -> [f32; 2] {
    if !style.ordered_stamp {
        return square_half_extent(dab, matches!(style.tip, BrushTip::AnalyticEllipse), display_shift, reach);
    }
    let g = ordered_dab_geom(dab, style, display_shift);
    OrderedDabGeom { hx: g.hx * reach[0], hy: g.hy * reach[1], ..g }.half_extent().map(|half| half + 1.0)
}

fn stamp_reach_pixel_bounds(
    dab: &Dab, style: &DabStyle, extent: [u32; 2], display_shift: u32, reach: [f32; 2],
) -> Option<PixelBox> {
    let placed = [dab.center.x, dab.center.y, dab.radii[0], dab.radii[1]].into_iter().all(f32::is_finite);
    let drawn = !style.ordered_stamp || dab.flow.is_finite() && dab.color_rgba_linear[3].is_finite() && dab.radii.into_iter().all(|r| r > 0.0);
    if !placed || !drawn { return None; }
    let inv_scale = 1.0 / (1u32 << display_shift) as f32;
    let [hx, hy] = stamp_half_extent(dab, style, display_shift, reach);
    clamp_pixel_box(dab.center.x * inv_scale, dab.center.y * inv_scale, hx, hy, extent)
}

pub fn stamp_half_extent_full(dab: &Dab, style: &DabStyle, display_shift: u32) -> [f32; 2] {
    stamp_half_extent(dab, style, display_shift, [1.0; 2])
}

pub fn stamp_dab_full_pixel_bounds(dab: &Dab, style: &DabStyle, extent: [u32; 2], display_shift: u32) -> Option<PixelBox> {
    stamp_reach_pixel_bounds(dab, style, extent, display_shift, [1.0; 2])
}

pub fn stamp_dab_pixel_bounds_for_style(
    dab: &Dab,
    style: &DabStyle,
    extent: [u32; 2],
    display_shift: u32,
) -> Option<PixelBox> {
    stamp_reach_pixel_bounds(dab, style, extent, display_shift, style.tip_reach(dab, display_shift)?)
}

pub fn stamp_dab_pixel_bounds_shifted(
    dab: &Dab,
    analytic: bool,
    extent: [u32; 2],
    display_shift: u32,
) -> Option<(u32, u32, u32, u32)> {
    if ![dab.center.x, dab.center.y, dab.radii[0], dab.radii[1]].into_iter().all(f32::is_finite) {
        return None;
    }
    let inv_scale = 1.0 / (1u32 << display_shift) as f32;
    let [hx, hy] = square_half_extent(dab, analytic, display_shift, [1.0; 2]);
    clamp_pixel_box(dab.center.x * inv_scale, dab.center.y * inv_scale, hx, hy, extent)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StampReducedKind {
    Single,
    SinglePostGrain,
    Anchor4,
}

pub fn stamp_second_field(
    style: &DabStyle,
    is_mask: bool,
) -> Option<&SecondBrushStyle> {
    style.second_brush.as_deref().filter(|second| {
        !is_mask
            && style.is_stamp()
            && second.join.is_active()
            && second.strength > 0.0
    })
}

pub fn stamp_reduced_plan_kind(
    style: &DabStyle,
    is_mask: bool,
    grain_depth: f32,
) -> Option<StampReducedKind> {
    use layer_core::{BrushAccumulation, BrushBlendMode, GrainBlendMode};
    let rule = style.rendering.accumulation;
    let per_dab_blend = !is_mask
        && style.mode == DabMode::Paint
        && rule == BrushAccumulation::Flow
        && !matches!(
            style.rendering.blend_mode,
            BrushBlendMode::Normal | BrushBlendMode::Behind
        );
    if !matches!(
        rule,
        BrushAccumulation::Flow | BrushAccumulation::Uniform | BrushAccumulation::Max
    ) || !style.rendering.anti_aliasing
        || style.rendering.alpha_threshold > 0.0
        || stamp_wet_edge(style, is_mask)
        || per_dab_blend
        || style.ordered_stamp
        || stamp_second_field(style, is_mask).is_some()
        || (!is_mask && style.has_active_picture_colors())
    {
        return None;
    }
    let elig = style.grain_eligibility();
    if elig.contact {
        return None;
    }
    match elig.placement {
        layer_core::ResolvedGrainPlacement::None => Some(StampReducedKind::Single),
        layer_core::ResolvedGrainPlacement::Moving | layer_core::ResolvedGrainPlacement::FollowsStroke => None,
        layer_core::ResolvedGrainPlacement::PerStroke => {
            let g = style.grain.as_ref()?;
            if grain_depth <= 0.0
                || matches!(
                    g.mode,
                    GrainBlendMode::Multiply | GrainBlendMode::Subtract | GrainBlendMode::Darken
                )
            {
                Some(StampReducedKind::Single)
            } else {
                None
            }
        }
        layer_core::ResolvedGrainPlacement::CanvasFixed => {
            let g = style.grain.as_ref()?;
            if grain_depth <= 0.0 {
                Some(StampReducedKind::Single)
            } else if g.mode != GrainBlendMode::Multiply {
                None
            } else if rule == BrushAccumulation::Max {
                Some(StampReducedKind::SinglePostGrain)
            } else {
                Some(StampReducedKind::Anchor4)
            }
        }
    }
}

pub fn stamp_conservative_reduced_pad(style: &DabStyle, is_mask: bool) -> u32 {
    if !style.is_stamp()
        || (!is_mask && style.stamp_wet_mix())
        || !matches!(style.tip, BrushTip::Mask(_))
    {
        return 0;
    }
    let depth = style.grain.as_ref().map_or(0.0, |g| g.depth);
    if stamp_reduced_plan_kind(style, is_mask, depth).is_some() {
        4
    } else {
        0
    }
}

pub fn extend_stamp_touched_pages(
    pages: &mut std::collections::BTreeSet<[u32; 2]>,
    style: &DabStyle,
    dabs: &[Dab],
    extent: [u32; 2],
    pad: u32,
    is_mask: bool,
) {
    let tile = layer_core::raster::TILE_SIZE;
    let axis_pages = |min: u32, max: u32, limit: u32, dab_pad: u32| -> std::ops::Range<u32> {
        if dab_pad == 0 {
            return (min / tile)..max.div_ceil(tile);
        }
        let a = min.saturating_sub(dab_pad) / STAMP_SLOT_SIDE;
        let b = max.saturating_add(dab_pad).min(limit).div_ceil(STAMP_SLOT_SIDE);
        if a >= b {
            return 0..0;
        }
        let lo = a.saturating_mul(STAMP_SLOT_SIDE).saturating_sub(dab_pad);
        let hi = b.saturating_mul(STAMP_SLOT_SIDE).min(limit).saturating_add(dab_pad).min(limit);
        (lo / tile)..hi.div_ceil(tile)
    };
    let normal_second = stamp_second_field(style, is_mask)
        .filter(|s| s.join.paints_outside_main())
        .map(|s| stamp_second_style(style, s));
    let mut record = |dab_style: &DabStyle, raw_dab: Dab, dab_pad: u32| {
        let dab = stamp_hairline(raw_dab, dab_style, 0);
        if !stamp_dab_is_fed(dab_style.rendering.accumulation, &dab) {
            return;
        }
        if let Some((min_x, min_y, max_x, max_y)) = stamp_dab_pixel_bounds_for_style(&dab, dab_style, extent, 0) {
            let px_range = axis_pages(min_x, max_x, extent[0], dab_pad);
            for py in axis_pages(min_y, max_y, extent[1], dab_pad) {
                for px in px_range.clone() {
                    pages.insert([px, py]);
                }
            }
        }
    };
    for &raw_dab in dabs {
        if raw_dab.is_second_tip() {
            if let Some(second_style) = normal_second.as_ref() {
                record(second_style, stamp_second_hit(&raw_dab), 0);
            }
        } else {
            record(style, raw_dab, pad);
        }
    }
}

pub fn stamp_touched_pages(
    style: &DabStyle,
    dabs: &[Dab],
    extent: [u32; 2],
    pad: u32,
) -> std::collections::BTreeSet<[u32; 2]> {
    let mut pages = std::collections::BTreeSet::new();
    extend_stamp_touched_pages(&mut pages, style, dabs, extent, pad, false);
    pages
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LiveEditFrameMode {
    Preview,
    IntentionalEmpty,
    Settle,
    Restore,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LiveEditFrame {
    pub attempt: StrokeId,
    pub candidate: u64,
    pub scene: u64,
    pub ordinal: u32,
    pub carried_before: bool,
    pub target: SourceTarget,
    pub mode: LiveEditFrameMode,
    pub sub_range: Option<StampSubRange>,
    pub tile_size: Option<u32>,
    pub step_work: u64,
}

impl LiveEditFrame {
    pub fn new(attempt: StrokeId, candidate: u64, target: SourceTarget, mode: LiveEditFrameMode) -> Self {
        Self { attempt, candidate, scene: 0, ordinal: 0, carried_before: false, target, mode, sub_range: None, tile_size: None, step_work: 0 }
    }

    pub fn receipt(&self) -> LiveEditReceipt {
        LiveEditReceipt { scene: self.scene, attempt: self.attempt, candidate: self.candidate, ordinal: self.ordinal, carried_before: self.carried_before }
    }

    pub fn outcome(&self, kind: LiveEditOutcomeKind) -> LiveEditOutcome {
        LiveEditOutcome { receipt: self.receipt(), kind }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LiveEditReceipt {
    pub scene: u64,
    pub attempt: StrokeId,
    pub candidate: u64,
    pub ordinal: u32,
    pub carried_before: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LiveEditOutcomeKind {
    Rendered,
    IntentionalEmpty,
    Deferred,
    Refused,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LiveEditOutcome {
    pub receipt: LiveEditReceipt,
    pub kind: LiveEditOutcomeKind,
}

impl LiveEditOutcome {
    pub fn drawn(&self) -> bool {
        matches!(self.kind, LiveEditOutcomeKind::Rendered | LiveEditOutcomeKind::IntentionalEmpty)
    }
}

pub fn number_stroke_dabs<'a>(batches: impl IntoIterator<Item = &'a mut DabBatch>, mut next: std::collections::BTreeMap<(StrokeId, SourceTarget), u64>) {
    for batch in batches.into_iter().filter(|batch| batch.kind == DabBatchKind::Persistent) {
        let key = (batch.stroke_id, batch.target);
        batch.first_stroke_dab = if batch.stroke_start { 0 } else { next.get(&key).copied().unwrap_or(0) };
        next.insert(key, batch.first_stroke_dab + u64::from(batch.dab_count));
    }
}

pub fn withdraw_stroke(batches: &mut Vec<DabBatch>, dabs: &mut Vec<Dab>, stroke: StrokeId, drew: bool) -> bool {
    let closes = |batch: &DabBatch| {
        drew && !batch.stroke_id.is_transient()
            && batch.stroke_end
            && batch.kind == DabBatchKind::Persistent
    };
    if !batches.iter().any(|batch| batch.stroke_id == stroke && !(closes(batch) && batch.dab_count == 0)) { return false; }
    let mut next = std::collections::BTreeMap::new();
    for batch in batches.iter().filter(|batch| batch.stroke_id == stroke && batch.kind == DabBatchKind::Persistent) {
        next.entry((stroke, batch.target)).or_insert(if batch.stroke_start { 0 } else { batch.first_stroke_dab });
    }
    let mut kept = Vec::with_capacity(dabs.len());
    batches.retain_mut(|batch| {
        let own = batch.stroke_id == stroke;
        if own && !closes(batch) { return false; }
        let start = batch.first_dab as usize;
        let end = if own { start } else { start + batch.dab_count as usize };
        batch.first_dab = u32::try_from(kept.len()).unwrap_or(u32::MAX);
        kept.extend_from_slice(&dabs[start..end]);
        if own { (batch.dab_count, batch.damage, batch.preview_end) = (0, Rect::EMPTY, None); }
        true
    });
    *dabs = kept;
    number_stroke_dabs(batches.iter_mut().filter(|batch| batch.stroke_id == stroke), next);
    true
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StampDisplay {
    pub hidden: Option<StrokeId>,
}
impl StampDisplay {
    pub fn is_empty(&self) -> bool {
        self.hidden.is_none()
    }
    pub fn hides(&self, stroke_id: StrokeId) -> bool {
        self.hidden == Some(stroke_id)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InkMark {
    pub stroke: StrokeId,
    pub through_ns: u64,
}

impl InkMark {
    pub fn advanced(previous: Option<Self>, next: Option<Self>) -> Option<Self> {
        match (previous, next) {
            (Some(previous), Some(next)) if previous.stroke == next.stroke => {
                Some(Self { through_ns: previous.through_ns.max(next.through_ns), ..previous })
            }
            (previous, next) => next.or(previous),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InkFrame {
    pub mark: Option<InkMark>,
    pub canvas_update: bool,
    pub final_stroke: Option<StrokeId>,
}

impl InkFrame {
    pub fn composed(self, next: Self) -> Self {
        let mark = InkMark::advanced(self.mark, next.mark);
        let final_stroke = self.final_stroke.max(next.final_stroke);
        if mark.map(|mark| mark.stroke) != self.mark.map(|mark| mark.stroke) {
            return Self { mark, final_stroke, ..next };
        }
        Self { mark, canvas_update: self.canvas_update || next.canvas_update, final_stroke }
    }

    pub fn take_presented(&mut self) -> Self {
        let presented = *self;
        *self = Self { mark: self.mark, ..Self::default() };
        presented
    }
}

/// Borrowed for one synchronous renderer call. A deferred renderer must copy
/// the small records it needs after return; canvas pixels remain GPU-owned.
#[derive(Clone, Copy, Debug)]
pub struct FramePacket<'a> {
    /// Bounded rollback for cancellation or late correction of the latest
    /// contact. Committed undo/redo uses the revisions on the layer metadata.
    pub restore_rasters: &'a [(SourceTarget, layer_core::raster::RasterRevision)],
    pub stamp_publication: Option<(SourceTarget, &'a layer_core::raster::RasterRevision)>,
    /// Monotonic seconds since this editor session started; never wall time.
    pub time_seconds: f32,
    pub view: ViewState,
    /// Finite raster-canvas extent in document pixels. Renderers clip damage and
    /// storage allocation to this bound.
    pub document_extent: [u32; 2],
    /// Canonical front-to-back layer order and properties. This is borrowed
    /// directly from the document so empty and image-backed layers cannot be
    /// lost when a renderer is recreated.
    pub scene: SceneView<'a>,
    pub inspect_mask: Option<OccurrenceHandle>,
    pub selection_overlays: Option<&'a layer_core::authored::SelectionOverlays>,
    pub dabs: &'a [Dab],
    pub dab_batches: &'a [DabBatch],
    /// Clear renderer-owned paint storage before applying persistent batches.
    pub reset_layers: bool,
    /// Publish immutable raster roots and the display only after the last
    /// region of a document edit. Earlier regions retain their working pages.
    pub commit_rasters: bool,
    /// Re-composite the visible surface without re-rasterizing unchanged layers.
    pub composite_all: bool,
    /// How the layers combine. Changing it recomposes the composite.
    pub blend_space: layer_core::BlendSpace,
}
impl FramePacket<'_> {
    fn identity(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::hash::DefaultHasher::new();
        (self.operation(), self.scene.owner(), self.scene.revision(), self.dabs.len(), self.restore_rasters.len(), self.stamp_publication.map(|(t, r)| (t, r.identity())), self.commit_rasters, self.reset_layers, self.composite_all).hash(&mut hasher);
        for batch in self.dab_batches {
            let kind = match batch.kind { DabBatchKind::Persistent => 0, DabBatchKind::Preview => 1, DabBatchKind::RasterOperation(index) => 2 + u64::from(index) };
            (batch.stroke_id, batch.target, kind, batch.first_dab, batch.dab_count, batch.stroke_start, batch.stroke_end).hash(&mut hasher);
        }
        hasher.finish()
    }
    pub fn operation(&self) -> StrokeId {
        let stroke = |batch: &&DabBatch| batch.stroke_id.0 != 0 && !matches!(batch.kind, DabBatchKind::RasterOperation(_));
        let inking = |batch: &&DabBatch| stroke(batch) && (batch.dab_count != 0 || batch.stroke_start || batch.kind == DabBatchKind::Preview);
        let closing = |batch: &&DabBatch| self.restore_rasters.is_empty() && self.dab_batches.iter().all(|batch| stroke(&batch)) && stroke(batch);
        self.dab_batches.iter().find(inking).or_else(|| self.dab_batches.iter().find(closing)).map_or(StrokeId(0), |batch| batch.stroke_id)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct HostImage<'a> {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: PixelFormat,
    pub bytes: &'a [u8],
}

/// Completed whole-document RGBA8 readback for an explicit export request.
///
/// This owned allocation is a cold-path result and never participates in live
/// drawing or presentation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReadbackImage {
    pub request_id: u64,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub bytes: Vec<u8>,
}

pub const MAX_BRUSH_STAMP_CONTACTS: usize = 192;
pub const MAX_BRUSH_PAD_DABS: usize = 2048;
pub const MAX_PAD_STAMP_DABS: usize = 6000;
pub const MAX_BRUSH_STAMP_SIDE: u32 = 1024;

#[derive(Clone, Debug)]
pub struct BrushStampRequest {
    pub style: DabStyle,
    pub dabs: Vec<Dab>,
    pub bounds: layer_core::Rect,
    pub shape_strength: Option<f32>,
    pub size: [u32; 2],
    pub colored_ground: Option<[f32; 4]>,
    pub pad: bool,
}

impl BrushStampRequest {
    pub fn ordered_swatch_eligible(
        style: &DabStyle,
        bounds: layer_core::Rect,
        size: [u32; 2],
        shape_strength: Option<f32>,
    ) -> bool {
        let bw = (bounds.max.x - bounds.min.x).abs();
        let bh = (bounds.max.y - bounds.min.y).abs();
        style.is_stamp() && style.ordered_stamp && !style.stamp_wet_mix()
            && shape_strength.is_none() && stamp_second_field(style, false).is_none()
            && bounds.min.x == 0.0 && bounds.min.y == 0.0
            && bw >= size[0] as f32 && bh >= size[1] as f32 && bw <= 2048.0 && bh <= 1024.0
    }

    pub fn is_ordered_swatch_preview(&self) -> bool {
        !self.pad && Self::ordered_swatch_eligible(&self.style, self.bounds, self.size, self.shape_strength)
    }

    pub fn is_chunked_preview(&self) -> bool {
        self.max_dabs() != Some(MAX_BRUSH_PAD_DABS)
    }

    pub fn max_dabs_for(
        style: &DabStyle, bounds: layer_core::Rect, size: [u32; 2], shape_strength: Option<f32>, pad: bool,
    ) -> Option<usize> {
        if !pad && Self::ordered_swatch_eligible(style, bounds, size, shape_strength) { None }
        else if pad && style.is_stamp() && shape_strength.is_none() { Some(MAX_PAD_STAMP_DABS) }
        else { Some(MAX_BRUSH_PAD_DABS) }
    }

    pub fn max_dabs(&self) -> Option<usize> {
        Self::max_dabs_for(&self.style, self.bounds, self.size, self.shape_strength, self.pad)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct VectorPreview { pub owner: OccurrenceHandle, pub paths: std::sync::Arc<[layer_core::authored::vector::PathItem]>, pub revision: u64 }
/// Selected paths of a vector layer shown moved by `transform`, a document
/// affine applied to where the document places them, without re-deriving them.
#[derive(Clone, Debug, PartialEq)]
pub struct VectorMotion { pub owner: OccurrenceHandle, pub items: std::sync::Arc<std::collections::BTreeSet<layer_core::authored::vector::ItemId>>, pub transform: layer_core::authored::Affine64 }
#[derive(Clone, Debug)]
pub struct EditedLayer { pub owner: OccurrenceHandle, pub items: std::sync::Arc<std::collections::BTreeSet<layer_core::authored::vector::ItemId>>, pub layer: layer_core::authored::vector::VectorObject }
impl PartialEq for EditedLayer {
    fn eq(&self, other: &Self) -> bool { self.owner == other.owner && std::sync::Arc::ptr_eq(&self.items, &other.items) && self.layer.same_root(&other.layer) }
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ThumbnailTarget {Occurrence(OccurrenceHandle),Source(SourceTarget),QuickMask}
impl ThumbnailTarget {
    pub fn from_wire_id(id: u64) -> Option<Self> {
        Some(if id == 0 { Self::QuickMask } else if id >> 32 == 0 {
            Self::Occurrence(OccurrenceHandle::from_index(u32::try_from(id - 1).ok()?))
        } else { Self::Source(SourceTarget::from_wire_id(id)?) })
    }
}

pub const FILTER_PREVIEW_SIZE: [u32; 2] = [480, 80];
/// Small idle-time picker request, rendered on the renderer's own preview scene.
#[derive(Clone, Debug)]
pub struct FilterPreviewRequest {
    pub request_id:u64,
    pub filters:Vec<std::sync::Arc<layer_core::EffectInstance>>,
}

/// Rows of equal-sized previews packed vertically in a single small image.
#[derive(Clone, Debug)]
pub struct FilterPreviewImage {
    pub image: ReadbackImage,
    pub filters: Vec<std::sync::Arc<str>>,
}

/// Cold-path validation, separate from painting. `programs` are changed
/// definitions; `retained_programs` keeps their existing compiled pipelines alive.
#[derive(Clone, Debug)]
pub struct EffectValidationRequest {
    pub request_id: u64,
    pub programs: Vec<std::sync::Arc<layer_core::EffectProgram>>,
    pub retained_programs: Vec<std::sync::Arc<layer_core::EffectProgram>>,
}
#[derive(Clone, Debug)]
pub struct EffectValidationResult {
    pub request_id: u64,
    pub result: Result<(), String>,
}

/// Display-only picker geometry in physical surface pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorPickerOverlay {
    pub sample_color_only: bool,
    pub center: [f32; 2],
    pub sample: [f32; 2],
    pub scale: f32,
    pub radius: f32,
    pub classic: bool,
    pub layer: bool,
    pub original: [f32; 4],
    pub candidate: [f32; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorSampleSource {
    Composite,
    /// Raw paint color, before layer opacity, masks and clipping.
    Source(SourceTarget),
    TopLayer,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorSampleArea {
    #[default]
    Point,
    Average3,
    Average5,
    Circle3,
    Circle5,
    Circle15,
    Circle51,
    Circle101,
}
impl ColorSampleArea {
    /// Circular perceptual samples; legacy square samples retain linear averaging.
    pub fn perceptual(self) -> bool {
        matches!(self, Self::Circle3 | Self::Circle5 | Self::Circle15 | Self::Circle51 | Self::Circle101)
    }
    pub fn width(self) -> u32 {
        match self {
            Self::Point => 1,
            Self::Average3 | Self::Circle3 => 3,
            Self::Average5 | Self::Circle5 => 5,
            Self::Circle15 => 15,
            Self::Circle51 => 51,
            Self::Circle101 => 101,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorSampleRequest {
    pub request_id: u64,
    pub source: ColorSampleSource,
    /// Document coordinates for both sources.
    pub position: [u32; 2],
    /// Centered footprint clipped to the source extent. Circular samples average
    /// Oklab with alpha weights; legacy squares average premultiplied linear RGB.
    /// Point sampling is exact. Transparent RGB has no weight.
    pub area: ColorSampleArea,
}
pub const LAYER_PICK_ALPHA: f32 = 0.05;

#[derive(Clone, Copy, Debug)]
pub struct ColorSample {
    pub request_id: u64,
    /// Straight linear RGBA in `CanvasRenderer::document_color().space`.
    /// Alpha zero means no paint at the requested point. View/output transforms
    /// never enter this sample.
    pub rgba: [f32; 4],
    pub layer: Option<OccurrenceHandle>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RegionSource {
    Intersection(Vec<RegionSource>),
    Composite,
    Objects(OccurrenceHandle),
    /// An object layer's own content alpha, in document coordinates.
    ObjectCoverage(OccurrenceHandle),
    /// Placed raw paint, in document coordinates.
    Source(SourceTarget),
    /// Placed raw content alpha or mask coverage, in document coordinates.
    Coverage(SourceTarget),
    /// Composition snapshot with original indices and selected visibility.
    Scene { snapshot: std::sync::Arc<SceneSnapshot>, scope: SceneScope },
    /// Rasterize selection geometry without color classification.
    Selection(std::sync::Arc<layer_core::Selection>),
    /// Continuous luminance classification of a raw layer or artwork composite.
    Tonal(Box<TonalRequest>),
    /// Pixel coverage carried through a transform the selection's metadata
    /// cannot express, resampled into the target's local pixels. Inversion is
    /// the caller's: the result is the moved, uninverted coverage.
    TransformedSelection {
        target: SourceTarget,
        selection: std::sync::Arc<layer_core::Selection>,
        map: layer_core::LayerPlacement,
    },
    /// Select › Modify of a document selection, in document pixels.
    Modify(std::sync::Arc<SelectionModify>),
}
impl RegionSource {
    pub fn dependencies(scene: SceneView<'_>, members: &[OccurrenceHandle]) -> Vec<OccurrenceHandle> {
        fn include(scene: SceneView<'_>, id: OccurrenceHandle, required: &mut Vec<OccurrenceHandle>) {
            if !required.contains(&id) { required.push(id); }
            for &child in scene.children(Some(id)) { include(scene, child, required); }
        }
        let mut required = Vec::new();
        for &id in members { include(scene, id, &mut required); }
        let mut index = 0;
        while index < required.len() {
            let id = required[index];
            index += 1;
            if let Some(parent) = scene.parent(id) && !required.contains(&parent) { required.push(parent); }
            if let Some(base) = scene.clipping_base(id) { include(scene, base, &mut required); }
        }
        required
    }
    pub fn same_content(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Scene { snapshot: a, scope: x }, Self::Scene { snapshot: b, scope: y }) if x == y => {
                if std::sync::Arc::ptr_eq(a, b) { return true; }
                let (a, b) = (a.view(), b.view());
                if a.owner() != b.owner() || !a.same_composition(b) { return false; }
                match x {
                    SceneScope::Members(members) => {
                        let required = Self::dependencies(a, members);
                        required == Self::dependencies(b, members)
                            && required.iter().all(|&id| a.children(Some(id)) == b.children(Some(id)) && a.same_occurrence(b, id, true))
                    }
                    SceneScope::Reference(leaf) => {
                        let required = Self::dependencies(a, std::slice::from_ref(leaf));
                        required == Self::dependencies(b, std::slice::from_ref(leaf))
                            && required.iter().all(|&id| a.children(Some(id)) == b.children(Some(id)) && a.same_occurrence(b, id, true))
                    }
                    SceneScope::Raw(target) => a.target_offset(*target) == b.target_offset(*target)
                        && a.source_owner(*target).is_some_and(|id| a.same_occurrence(b, id, true)),
                    SceneScope::RawObjects(id) => a.occurrence_offset64(*id) == b.occurrence_offset64(*id) && a.same_occurrence(b, *id, true),
                    _ => a.same_artwork(b),
                }
            }
            _ => self == other && !matches!(self, Self::Composite | Self::Source(_) | Self::Objects(_)),
        }
    }
    pub fn valid_parameters(&self, reference_count: Option<usize>, tolerance: f32) -> bool {
        tolerance.is_finite() && (0.0..=1.0).contains(&tolerance)
            && reference_count.is_none_or(|count| count > 0 && count <= self.sources().len())
            && !matches!(self, Self::Intersection(sources) if sources.is_empty()
                || sources.iter().any(|source| !matches!(source, Self::Scene { .. })))
    }
    pub fn reference(mut snapshot: std::sync::Arc<SceneSnapshot>, leaf: OccurrenceHandle) -> Option<Self> {
        if !snapshot.view().visible(leaf) { return None; }
        let occurrence = std::sync::Arc::make_mut(&mut snapshot).artwork.occurrences.get_mut(leaf)?;
        occurrence.opacity = 1.;
        occurrence.blend = layer_core::LayerBlend::Normal;
        Some(Self::Scene { snapshot, scope: SceneScope::Reference(leaf) })
    }
    pub fn visible_without_paper(mut snapshot: std::sync::Arc<SceneSnapshot>) -> Self {
        let paper = snapshot.view().order().iter().copied()
            .filter(|&id| layer_core::paper::is_paper_layer(snapshot.view(), id)).collect::<Vec<_>>();
        for id in paper {
            std::sync::Arc::make_mut(&mut snapshot).artwork.occurrences.get_mut(id).unwrap().visible = false;
        }
        Self::Scene { snapshot, scope: SceneScope::All }
    }
    pub fn sources(&self) -> &[Self] {
        match self { Self::Intersection(sources) => sources, _ => std::slice::from_ref(self) }
    }
    pub fn raw_source(&self) -> &Self {
        if let Self::Tonal(t) = self { &t.source } else { self }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct TonalRequest {
    pub source: RegionSource,
    pub bands: Vec<layer_core::tonal::TonalBand>,
    pub invert: bool,
    pub probe: Option<TonalProbe>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TonalProbe {
    /// Half-open rectangle in source pixels. Point probes are at most 5×5.
    pub bounds: [u32; 4],
    pub point: bool,
    /// Optional convex sampling footprint, in perimeter order in source pixels.
    /// Only limits probe statistics, never the generated mask.
    pub quad: Option<[Point; 4]>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TonalSample {
    /// Point: alpha-weighted linear average in stops. Area: central 90% range.
    pub stops: [f32; 2],
    pub count: u32,
}
impl TonalRequest {
    pub fn valid(&self, extent: [u32; 2]) -> bool {
        matches!(self.source, RegionSource::Composite | RegionSource::Source(_) | RegionSource::Objects(_) | RegionSource::Scene { .. })
            && self.bands.len() <= layer_core::tonal::MAX_BANDS
            && self.bands.iter().all(|b| b.validate().is_ok())
            && self.probe.is_none_or(|p| {
                let [x,y,r,b] = p.bounds;
                x < r && y < b && r <= extent[0] && b <= extent[1]
                    && (!p.point || (r-x <= 5 && b-y <= 5 && p.quad.is_none()))
                    && p.quad.is_none_or(|q| q.iter().all(|v| v.x.is_finite() && v.y.is_finite()))
            })
    }
}
pub use layer_core::SelectionMode;
#[derive(Clone, Debug)]
pub struct SelectionRefinement {
    /// Circular dilation (positive) or erosion (negative), in document pixels.
    pub resize: i32,
    pub mode: SelectionMode,
    pub antialias: bool,
    pub feather: f32,
    pub previous: Option<std::sync::Arc<layer_core::Selection>>,
    /// Maps the sampled layer's mask into document coordinates before feathering.
    pub source_to_document: layer_core::Affine,
    /// Erosion treats pixels beyond the canvas as selected, so the selection
    /// keeps the canvas edges it touches.
    pub keep_canvas_edges: bool,
}
impl SelectionRefinement {
    pub const MAX_FEATHER: f32 = 100.;
    pub const MAX_RESIZE: u32 = 128;
    pub fn is_valid(&self) -> bool {
        self.resize.unsigned_abs() <= Self::MAX_RESIZE && (self.resize == 0 || self.feather == 0.)
            && self.feather.is_finite() && (0.0..=Self::MAX_FEATHER).contains(&self.feather)
            && self.source_to_document.inverse().is_some()
    }
}
/// Select › Modify as one GPU job: circular grows and shrinks and Gaussian
/// feathers of one selection, in order. Each step refines the selection or,
/// when chained, the previous step's result; a subtracting step removes itself
/// from the previous step's result.
#[derive(Clone, Debug, PartialEq)]
pub struct SelectionModify {
    pub selection: std::sync::Arc<layer_core::Selection>,
    pub steps: Vec<ModifyStep>,
    /// For a preview, the document pixels per display pixel. The renderer
    /// may then compute only around the selection, on cells up to that wide
    /// or as wide as half of each step's radius, to finish within a fraction
    /// of a frame; the result's placement puts its pixels on the document.
    /// None computes the exact result over the whole document.
    pub preview: Option<f32>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ModifyStep {
    pub chained: bool,
    /// Circular dilation (positive) or erosion (negative), in document pixels.
    pub resize: i32,
    /// Gaussian radius, in document pixels.
    pub feather: f32,
    /// Erosion treats pixels beyond the canvas as selected.
    pub keep_canvas_edges: bool,
    pub subtract: bool,
}
impl SelectionModify {
    pub const MAX_STEPS: usize = 4;
    pub fn is_valid(&self) -> bool {
        (1..=Self::MAX_STEPS).contains(&self.steps.len())
            && !self.steps[0].chained
            && !self.steps[0].subtract
            && self.steps.iter().all(|s| {
                s.resize.unsigned_abs() <= SelectionRefinement::MAX_RESIZE
                    && s.feather.is_finite()
                    && (0.0..=SelectionRefinement::MAX_FEATHER).contains(&s.feather)
                    && (s.resize == 0 || s.feather == 0.)
            })
            && self.selection.affine.inverse().is_some()
            && self.preview.is_none_or(|detail| detail.is_finite() && detail >= 0.)
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct RegionPreparation {
    pub source:RegionSource,
    pub reference_count:Option<usize>,
    pub paper:Option<layer_core::paper::PaperBinding>,
    pub tolerance:f32,
    pub refinement:RegionRefinement,
    pub enclosed:bool,
}
impl RegionPreparation {
    pub fn is_valid(&self) -> bool {
        self.source.valid_parameters(self.reference_count, self.tolerance)
            && self.refinement.is_valid()
            && matches!(self.source, RegionSource::Composite | RegionSource::Source(_)
                | RegionSource::Objects(_) | RegionSource::Scene { .. } | RegionSource::Intersection(_))
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RegionColourMode {
    #[default]
    AlphaBorder,
    ColourOnSolid,
    Target(SourceTarget),
}
#[derive(Clone, Debug)]
pub struct RegionRequest {
    pub fill_areas: Option<layer_core::FillAreas>,
    pub colour_mode: RegionColourMode,
    pub fill: Option<RegionFillQuery>,
    pub reference_count: Option<usize>,
    pub paper: Option<layer_core::paper::PaperBinding>,
    pub enclosure: Option<std::sync::Arc<layer_core::Selection>>,
    /// Join neighboring eligible pixels; without an enclosure, keep the seed component.
    pub contiguous: bool,
    /// Optional edge processing and combination, returning document-space byte coverage.
    pub selection: Option<SelectionRefinement>,
    pub request_id: u64,
    pub source: RegionSource,
    pub position: [u32; 2],
    pub tolerance: f32,
    pub refinement: RegionRefinement,
    /// Optional limit, expressed in the source's coordinates.
    pub limit: Option<std::sync::Arc<layer_core::Selection>>,
    pub trail: Option<RegionTrail>,
}
impl RegionRequest {
    pub fn continue_at(&mut self, next: [u32; 2]) {
        self.position = next;
        if let Some(trail) = &mut self.trail { trail.continued = true; }
    }
    pub fn restart(&mut self) {
        if let Some(trail) = &mut self.trail {
            trail.continued = false;
            if let Some([start, _]) = trail.segments.first() { self.position = start.map(|v| v as u32); }
        }
    }
}
pub use layer_core::RegionEdges;
#[derive(Clone, Debug, Default)]
pub struct RegionFillQuery {
    pub reach: Option<u32>,
    pub excluded_seals: std::sync::Arc<[u32]>,
}
#[derive(Clone,Debug)]
pub struct RegionTrail {pub segments:std::sync::Arc<[[[f32;2];2]]>,pub continued:bool,pub joined:bool}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegionSeal {
    pub id: u32,
    pub start: [u32; 2],
    pub bend: Option<[u32; 2]>,
    pub end: [u32; 2],
}
#[derive(Clone, Debug)]
pub struct RegionGapMasks {
    pub active: usize,
    pub line_bounded: bool,
    pub seals: std::sync::Arc<[RegionSeal]>,
}
#[derive(Clone, Debug)]
pub struct FillPreview {
    pub transaction: u64,
    pub revision: u64,
    pub target: SourceTarget,
    pub operations: Vec<layer_core::RasterOperation>,
}
impl FillPreview {
    pub fn key(&self)->(u64,u64,SourceTarget) {(self.transaction,self.revision,self.target)}
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FillReveal {
    pub transaction: u64,
    pub center: [f32; 2],
    pub radius: f32,
}
impl RegionGapMasks {
    pub const STOPS: [u32; 5] = [0, 16, 32, 48, 64];
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RegionRefinement {
    pub close_gaps: bool,
    pub edges: RegionEdges,
    pub smooth_edges: bool,
}
impl Default for RegionRefinement {
    fn default() -> Self { Self { close_gaps: true, edges: RegionEdges::LineMiddle, smooth_edges: false } }
}
impl RegionRefinement {
    pub const MAX_EDGE_OFFSET: u32 = 32;
    pub fn is_valid(self) -> bool {
        !matches!(self.edges, RegionEdges::GrowShrink(value) if value.unsigned_abs() > Self::MAX_EDGE_OFFSET)
    }
}
#[derive(Clone, Debug)]
pub struct RegionResult {
    pub translucent_seed: bool,
    pub colour_on_solid: bool,
    pub gaps: Option<RegionGapMasks>,
    pub next: Option<[u32; 2]>,
    pub request_id: u64,
    pub tonal_sample: Option<TonalSample>,
    /// Immutable, GPU-generated mask in the source's coordinates.
    pub pixels: std::sync::Arc<layer_core::SelectionPixels>,
    pub underfill: Option<std::sync::Arc<layer_core::SelectionPixels>>,
    /// Maps a coarse preview's pixels onto the source's; identity for every
    /// exact result.
    pub placement: layer_core::Affine,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapPoint {
    pub x: f32,
    pub y: f32,
    pub adding: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct EdgeStrip {
    pub rows: std::sync::Arc<[[f32; 4]]>,
    pub spacing: f32,
    pub side: u32,
}
impl EdgeStrip {
    pub fn columns(&self) -> u32 { 2 * self.side + 1 }
}
pub const OUTLINE_MAP_SIDE: u32 = 768;
pub fn small_shape(w: u32, h: u32, target: u32) -> [u32; 2] {
    let side = w.max(h);
    if side == 0 { return [1, 1]; }
    let k = f64::from(target) / f64::from(side);
    let ww = (f64::from(w) * k).round_ties_even().max(1.0) as u32;
    let hh = (f64::from(h) * k).round_ties_even().max(1.0) as u32;
    [ww.min(target), hh.min(target)]
}
pub fn look_cells(w: u32, h: u32, side: u32) -> [u32; 2] { small_shape(w, h, side).map(|n| n.div_ceil(16) * 4) }
#[derive(Clone, Debug, PartialEq)]
pub struct EdgeMap {
    cells: std::sync::Arc<[u8]>,
    width: u32,
    height: u32,
    origin: [f32; 2],
    scale: [f32; 2],
}
impl EdgeMap {
    pub fn new(
        cells: impl Into<std::sync::Arc<[u8]>>,
        width: u32,
        height: u32,
        origin: [f32; 2],
        scale: [f32; 2],
    ) -> Option<Self> {
        let cells: std::sync::Arc<[u8]> = cells.into();
        let valid = width > 0
            && height > 0
            && (width as usize).checked_mul(height as usize) == Some(cells.len())
            && origin.iter().all(|v| v.is_finite())
            && scale.iter().all(|v| v.is_finite() && *v > 0.)
            && cells.iter().any(|&v| v != 0);
        valid.then_some(Self { cells, width, height, origin, scale })
    }
    pub fn cell_size(&self) -> [f32; 2] { [1. / self.scale[0], 1. / self.scale[1]] }
    pub fn fits_distance(&self, distance: f32) -> bool {
        let [cw, ch] = self.cell_size();
        cw <= distance && ch <= distance
    }
    pub fn covers_region(&self, region: [u32; 4]) -> bool {
        let [rx, ry, rw, rh] = region;
        if rw == 0 || rh == 0 { return false; }
        let covered_w = self.width as f32 / self.scale[0];
        let covered_h = self.height as f32 / self.scale[1];
        self.origin[0] <= rx as f32 + 1e-3
            && self.origin[1] <= ry as f32 + 1e-3
            && self.origin[0] + covered_w + 1e-3 >= (rx + rw) as f32
            && self.origin[1] + covered_h + 1e-3 >= (ry + rh) as f32
    }
    pub fn sample(&self, x: f32, y: f32) -> Option<f32> {
        if !x.is_finite() || !y.is_finite() { return None; }
        let ux = (x - self.origin[0] + 0.5) * self.scale[0];
        let uy = (y - self.origin[1] + 0.5) * self.scale[1];
        if ux < -1e-4 || ux > self.width as f32 + 1e-4 || uy < -1e-4 || uy > self.height as f32 + 1e-4 {
            return None;
        }
        let u = (ux - 0.5).clamp(0., (self.width - 1) as f32);
        let v = (uy - 0.5).clamp(0., (self.height - 1) as f32);
        let (x0, y0) = (u.floor() as usize, v.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(self.width as usize - 1), (y0 + 1).min(self.height as usize - 1));
        let (fx, fy) = (u - x0 as f32, v - y0 as f32);
        let w = self.width as usize;
        let at = |cx: usize, cy: usize| f32::from(self.cells[cy * w + cx]) / 255.;
        let top = at(x0, y0) * (1. - fx) + at(x1, y0) * fx;
        let bottom = at(x0, y1) * (1. - fx) + at(x1, y1) * fx;
        Some(top * (1. - fy) + bottom * fy)
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct OutlineMapWish {
    pub source: RegionSource,
    pub region: [u32; 4],
    pub paused: bool,
}
impl OutlineMapWish {
    pub fn same_target(&self, other: &Self) -> bool {
        self.region == other.region && self.source.same_content(&other.source)
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct OutlineMap {
    pub source: RegionSource,
    pub map: std::sync::Arc<EdgeMap>,
}
#[derive(Clone, Debug)]
pub struct LookRequest {
    pub id: u64,
    pub stroke: u64,
    pub source: RegionSource,
    pub region: [u32; 4],
    pub side: u32,
    pub points: std::sync::Arc<[SnapPoint]>,
    pub marks: std::sync::Arc<[[f32; 2]]>,
    pub previous: Option<std::sync::Arc<layer_core::Selection>>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub id: u64,
    pub region: [u32; 4],
    pub side: u32,
    pub valid: [u32; 2],
    pub guesses: Option<std::sync::Arc<[f32]>>,
    pub ratings: [f32; 4],
    pub previous: Option<std::sync::Arc<[f32]>>,
}
impl Look {
    pub fn refused(req: &LookRequest) -> Self {
        Self { id: req.id, region: req.region, side: req.side, valid: small_shape(req.region[2], req.region[3], (req.side / 4).max(1)), guesses: None, ratings: [0.0; 4], previous: None }
    }
    pub fn guess(&self, index: usize) -> Option<&[f32]> {
        let guesses = self.guesses.as_deref()?;
        let plane = (self.valid[0] as usize).checked_mul(self.valid[1] as usize)?;
        (index < 4).then(|| &guesses[index * plane..(index + 1) * plane])
    }
}
#[derive(Clone, Debug)]
pub struct EdgeStripRequest {
    pub request_id: u64,
    pub source: RegionSource,
    pub strip: EdgeStrip,
}
/// Pixels with any coverage in `open` get a new coverage; everywhere else the
/// result equals `opening`. All coverage is in document pixels.
#[derive(Clone, Debug)]
pub struct RefineEdgeRequest {
    pub request_id: u64,
    pub source: RegionSource,
    pub opening: std::sync::Arc<layer_core::Selection>,
    pub open: std::sync::Arc<layer_core::Selection>,
    pub colors: bool,
}
/// `colors` holds the subject's own straight color, opaque where the request
/// was open and transparent elsewhere. A result that isn't `finished` is
/// followed by a finer one under the same `request_id`; the first can lack the
/// colors a request asked for.
#[derive(Clone, Debug)]
pub struct RefineEdgeResult {
    pub request_id: u64,
    pub pixels: std::sync::Arc<layer_core::SelectionPixels>,
    pub colors: Option<layer_core::raster::RasterRevision>,
    pub finished: bool,
}
#[derive(Clone,Debug)]
pub enum RegionTask {Mask(RegionRequest),Fill {request:RegionRequest,target:SourceTarget,position:layer_core::Point},FlatAreas(RegionRequest),EdgeStrip(EdgeStripRequest),RefineEdge(Box<RefineEdgeRequest>)}
impl From<RegionRequest> for RegionTask {fn from(request:RegionRequest)->Self {Self::Mask(request)}}
#[derive(Clone,Debug)]
pub enum RegionOutput {Mask(RegionResult),FlatAreas {request_id:u64,raster:layer_core::raster::RasterRevision},EdgeStrip {request_id:u64,colors:Vec<[f32;4]>},RefineEdge(RefineEdgeResult)}
impl RegionOutput {
    pub fn request_id(&self)->u64 {match self {Self::Mask(result)=>result.request_id,Self::FlatAreas {request_id,..}|Self::EdgeStrip {request_id,..}=>*request_id,Self::RefineEdge(result)=>result.request_id}}
}

#[derive(Clone, Debug, PartialEq)]
pub struct TransformTarget {
    pub target: SourceTarget,
    pub selection: Option<layer_core::Selection>,
    pub transform: layer_core::ImageTransform,
}
impl TransformTarget {
    /// The transform the renderer draws for this preview.
    pub fn drawn(&self, moving: bool) -> std::borrow::Cow<'_, layer_core::ImageTransform> {
        if moving
            && matches!(self.transform.placement.interpolation, layer_core::Interpolation::Bicubic | layer_core::Interpolation::Lanczos)
        {
            std::borrow::Cow::Owned(layer_core::ImageTransform {
                placement: layer_core::LayerPlacement { interpolation: layer_core::Interpolation::Linear, ..self.transform.placement.clone() },
                ..self.transform.clone()
            })
        } else {
            std::borrow::Cow::Borrowed(&self.transform)
        }
    }
    pub fn conjugated(&self, scene: SceneView<'_>, target: SourceTarget) -> Option<Self> {
        let [from, into] = [self.target, target].map(|t| scene.target_offset(t));
        let to = layer_core::Affine::translation(layer_core::offsets::point([from[0] - into[0], from[1] - into[1]]));
        Some(Self {
            target,
            selection: self.selection.as_ref().map(|s| s.transformed(to)).transpose().ok()?,
            transform: self.transform.conjugate(to)?,
        })
    }
}

/// Absolute, disposable transform of immutable layer-local sources. Keep the
/// transaction id and selection fixed while dragging; a new id captures anew.
#[derive(Clone, Debug, PartialEq)]
pub struct TransformPreview {
    pub transaction: u64,
    /// A handle is still being dragged. The renderer may draw a bicubic or
    /// Lanczos transform bilinearly until the preview stops moving; Apply then
    /// resamples at the requested filter unless a still preview was drawn.
    pub moving: bool,
    pub targets: Vec<TransformTarget>,
}
impl TransformPreview {
    pub fn single(
        transaction: u64,
        moving: bool,
        target: SourceTarget,
        selection: Option<layer_core::Selection>,
        transform: layer_core::ImageTransform,
    ) -> Self {
        Self { transaction, moving, targets: vec![TransformTarget { target, selection, transform }] }
    }
    pub fn with_targets(
        scene: SceneView<'_>,
        transaction: u64,
        moving: bool,
        primary: TransformTarget,
        others: impl IntoIterator<Item = SourceTarget>,
    ) -> Option<Self> {
        let mut targets = vec![primary];
        for target in others {
            if targets.iter().any(|existing| existing.target == target) {
                continue;
            }
            targets.push(targets[0].conjugated(scene, target)?);
        }
        Some(Self { transaction, moving, targets })
    }
    pub fn primary(&self) -> Option<&TransformTarget> { self.targets.first() }
    pub fn target(&self, target: SourceTarget) -> Option<&TransformTarget> { self.targets.iter().find(|entry| entry.target == target) }
    pub fn contains(&self, target: SourceTarget) -> bool { self.target(target).is_some() }
    pub fn has_mesh(&self) -> bool { self.targets.iter().any(|entry| entry.transform.placement.mesh.is_some()) }
    pub fn is_identity(&self) -> bool { self.targets.iter().all(|entry| entry.transform.is_identity()) }
    pub fn has_unique_targets(&self) -> bool {
        !self.targets.is_empty()
            && self.targets.iter().enumerate().all(|(i, entry)| !self.targets[..i].iter().any(|other| other.target == entry.target))
    }
}

/// Preserve tool color appearance when the document RGB coordinates
/// change. Candidate preparation and the eventual history commit use this same
/// mapping; alpha and retained image interpretations are unchanged.
pub fn remap_document_colors(
    source: layer_core::color::RgbSpace,
    destination: layer_core::color::RgbSpace,
    brush: &mut layer_core::BrushSnapshot,
) {
    let matrix = source.linear_transform(destination);
    for color in [
        &mut brush.color_rgba_linear,
        &mut brush.color_dynamics.secondary_color_rgba_linear,
    ] {
        let rgb = layer_core::color::rgb::apply(matrix, [color[0], color[1], color[2]].map(f64::from));
        color[..3].copy_from_slice(&rgb.map(|v| v as f32));
    }
}

pub const CANVAS_FADE_NS: u64 = 150_000_000;

pub fn canvas_fade_alpha(started_ns: u64, now_ns: u64) -> Option<f32> {
    let elapsed = now_ns.saturating_sub(started_ns);
    if elapsed >= CANVAS_FADE_NS {
        return None;
    }
    let progress = elapsed as f32 / CANVAS_FADE_NS as f32;
    Some((1. - progress).powi(3))
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CanvasFade {
    pub drawing: Option<f32>,
    pub navigator: Option<f32>,
}
impl CanvasFade {
    pub const WAITING: Self = Self {drawing:Some(1.),navigator:Some(1.)};
    pub const WAITING_NAVIGATOR: Self = Self {drawing:None,navigator:Some(1.)};
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationUse { Gradient, Figure }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PreparationUses {
    pub selection_strokes: bool,
    pub selection_paint: bool,
    pub fill: bool,
    pub transform: bool,
    pub operation: Option<OperationUse>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PreparationContext {
    pub next: PreparationUses,
    pub brushes: Vec<layer_core::BrushSnapshot>,
    pub regions: RegionRefinement,
    pub filters: Vec<FilterPreparation>,
}

/// GPU command boundary implemented by the renderer owned by each platform.
///
/// `submit` consumes the borrowed frame without retaining it and enqueues GPU
/// work without waiting. Committed raster boundaries capture affected pages;
/// ordinary live ink does not need new backing capacity. Implementations compose
/// into GPU resources; the trait intentionally exposes no host pixel target.
pub trait CanvasRenderer {
    type Error: std::error::Error + 'static;
    fn discard_wash(&mut self, _target: SourceTarget) {}
    fn wet_status(&mut self) -> WetStatus;
    fn end_wash(&mut self, target: SourceTarget, pending: layer_core::raster::RasterIdentity);
    fn set_display_rate(&mut self, hertz: u32);
    fn set_watercolor_evaporation(&mut self, _evaporation: f32) {}
    /// Classifies internal preparation state for the shared submission invariant.
    fn is_preparation_pending(_error: &Self::Error) -> bool { false }
    fn is_memory_refusal(_error: &Self::Error) -> bool { false }
    fn is_renderer_unavailable(_error: &Self::Error) -> bool { false }
    fn adopt_committed_pages(&mut self, _previous: &mut Self) where Self:Sized {}
    fn resume_retained(&mut self, _document: &layer_core::Document) -> bool { false }
    /// Input postpones optional shader work. Shared editor state separately
    /// holds admission during a stroke/gesture or unfinished document edit.
    fn shader_input(&mut self) {}
    fn yield_idle_work(&mut self) {}
    fn shader_idle(&self, _idle: bool, _speculative_idle: bool) {}
    fn preparation_key(&self, _document: &layer_core::Document) -> Option<std::sync::Arc<dyn PreparationKey>> { None }
    /// Declare optional pipeline needs for the current tool context.
    fn prepare_context(&mut self, _document: &layer_core::Document, _brush: &layer_core::BrushSnapshot, _context: PreparationContext) {}
    /// UI-only tool changes may still need a first-use preparation callback.
    fn shaders_need_update(&self, _document: &layer_core::Document, _brush: &layer_core::BrushSnapshot, _transform: bool) -> bool { false }
    /// Native interpretation configured on this renderer. Adoption/recovery
    /// rejects a document with different coordinates or depth before resize or
    /// input consumption. Hosts explicitly prepare a qualified mode to change it.
    fn document_color(&self) -> layer_core::color::DocumentColor {
        Default::default()
    }
    /// Adopt an already prepared color configuration without blocking or
    /// compiling. Return false if it is unavailable. False/error must leave the
    /// live configuration intact; success sets document_color to this mode.
    /// Host-specific asynchronous preparation owns the candidate resources.
    fn adopt_prepared_color(&mut self, color: layer_core::color::DocumentColor) -> Result<bool, Self::Error> {
        Ok(color == self.document_color())
    }
    /// Expose source-backed documents only when the renderer can interpret and
    /// compose their retained samples. Unsupported hosts must reject adoption.
    fn supports_tiled_sources(&self) -> bool {
        false
    }
    /// Restored immutable raster roots identify their own damaged tiles. A
    /// renderer with this capability does not need a full composition request
    /// for a history entry containing only raster replacements.
    fn supports_raster_damage(&self) -> bool {
        false
    }
    /// Whether a connected region (Fill, Magic Wand, Select Color) of
    /// `extent` fits this renderer's buffers.
    fn region_fits(&self, _extent: [u32; 2]) -> bool {
        true
    }
    fn snap_selection_available(&self, _extent: [u32; 2]) -> bool {
        false
    }
    fn object_weights_loaded(&self) -> bool {
        false
    }
    fn snap_loading_progress(&self) -> Option<(u16, u16)> {
        None
    }
    fn load_object_weights(&mut self, _bytes: std::sync::Arc<[u8]>) -> Result<(), Self::Error> {
        Ok(())
    }
    fn take_object_weights_failure(&mut self) -> bool {
        false
    }
    /// Device memory still free for this drawing's layers, when the driver
    /// reports it.
    fn memory_headroom(&self) -> Option<u64> {
        None
    }
    fn take_paint_timing(&self) -> Option<(u64, f64, bool)> {
        None
    }
    fn new_drawing_working_bytes(&self, _viewport: [u32; 2]) -> Option<u64> { None }
    fn preflight_image_object_affine(
        &self, _scene:SceneView<'_>, _object:layer_core::authored::ImageObjectHandle,
        _affine:layer_core::authored::Affine64, _view:ViewState,
    )->Result<(),Self::Error> {Ok(())}
    fn poll_pending(&mut self, _view: ViewState) -> Result<(), Self::Error> { Ok(()) }
    fn has_pending_submission(&self) -> bool { false }
    fn set_stamp_display(&mut self, _display: StampDisplay) {}
    fn set_live_edit_frame(&mut self, _frame: Option<LiveEditFrame>) {}
    fn set_scene_preview_active(&mut self, _active: bool) {}
    fn set_shared_dabs(&mut self, _dabs: Option<std::sync::Arc<[Dab]>>) {}
    fn set_ink(&mut self, _ink: InkFrame) {}
    fn take_live_edit_outcome(&mut self) -> Option<LiveEditOutcome> { None }
    fn has_live_edit_outcomes(&self) -> bool { false }
    fn cancel_active_stamp(&mut self, _target: SourceTarget, _stroke_id: StrokeId) {}
    fn next_frame(&self) -> FrameDemand { FrameDemand::Wait }
    fn waits_for_frame_slot(&self) -> bool { false }
    fn skipped_filter_previews(&self) -> u64 { 0 }
    fn refused_filter_bakes(&self) -> u64 { 0 }
    /// Host frame-mailbox backpressure before consuming input.
    fn can_submit(&self) -> bool {
        true
    }
    /// Capacity for a new immutable raster boundary. Existing queue-ordered
    /// copies do not prevent drawing the next contact into mutable GPU pages.
    fn can_capture_raster(&self) -> bool {
        true
    }
    fn submission_turn(&mut self, packet: FramePacket<'_>, _preview: Option<&TransformPreview>) -> SubmissionTurn<Self::Error> {
        SubmissionTurn::Ready(ReadySubmission::new(0, packet))
    }
    fn paint_ready(&self, _document: &layer_core::Document, _brush: &layer_core::BrushSnapshot, _transform: bool) -> bool {
        true
    }
    fn live_colors_ready(&mut self) -> bool {
        true
    }
    fn brush_unavailable(&self, _document: &layer_core::Document, _brush: &layer_core::BrushSnapshot, _transform: bool) -> bool {
        false
    }
    fn brush_loading_progress(&self, _document: &layer_core::Document, _brush: &layer_core::BrushSnapshot, _transform: bool) -> Option<(u16, u16)> {
        None
    }
    /// The layer a placement or transform that just began may move. The
    /// renderer may prepare what drawing its drag needs while idle. None
    /// when the transaction ends.
    fn prepare_moving_layer(&mut self, _layer: Option<OccurrenceHandle>) {}
    /// The layer and the selection of it, in its own pixels, whose pixels a
    /// Move drag may move next. The renderer may prepare that drag while
    /// idle. None when no such drag is expected.
    fn prepare_moving_pixels(&mut self, _pixels: Vec<(SourceTarget, layer_core::Selection)>) {}
    /// A retouching tool's target, source and focus points, or None when no
    /// retouching tool is selected. Never blocks.
    fn prepare_retouch(&mut self, _retouch: Option<&RetouchPreparation>) {}
    fn prepare_liquify(&mut self, _targets: Vec<SourceTarget>) {}
    fn prepare_regions(&mut self, _regions: Option<&RegionPreparation>) {}
    fn prepare_outline_map(&mut self, _wish: Option<&OutlineMapWish>) {}
    fn take_outline_map(&mut self) -> Option<OutlineMap> { None }
    fn warm_looks(&mut self) {}
    fn prepare_look(&mut self, _request: Option<&LookRequest>) {}
    fn take_look(&mut self) -> Option<Look> { None }
    fn set_fill_preview(&mut self, _preview: Option<FillPreview>) {}
    fn fill_preview_ready(&self)->Option<(u64,u64)> {None}
    fn set_fill_reveal(&mut self, _reveal: Option<FillReveal>) {}
    fn showing_drawing(&self) -> bool { false }
    fn showing_navigator(&self) -> bool { false }
    fn set_navigator_visible(&mut self, _visible: bool) {}
    fn follows_contact(&self) -> bool { false }
    fn set_canvas_transition(&mut self, _fade: CanvasFade) {}
    fn flush_canvas_transition(&mut self) {}
    fn set_reduced_motion(&mut self, _reduced: bool) {}
    /// A retouching stroke whose source was not ready while the pen was down.
    /// It must be replayed once, after contact ends. Each stroke is reported
    /// once; renderers without retouch sources report none.
    fn take_retouch_miss(&mut self) -> Option<StrokeId> {
        None
    }
    /// The latest stroke can no longer be replayed, so its stroke-start
    /// pixels may be released.
    fn retire_stroke_sources(&mut self) {}
    fn take_refused_stroke(&mut self) -> Option<Refusal> { None }
    /// Applied by the next submit. None restores the captured original before
    /// subsequent paint/operations. This performs no readback or blocking wait.
    fn set_transform_preview(
        &mut self,
        _preview: Option<&TransformPreview>,
    ) -> Result<(), Self::Error> {
        Ok(())
    }
    /// Display-only selection. It never changes paint, export or sampling input.
    fn set_selection_outline(
        &mut self,
        _selection: Option<&layer_core::Selection>,
    ) -> Result<(), Self::Error> {
        Ok(())
    }
    /// Incremental scalar coverage. False requests a retry while pipelines or
    /// the prior completed capture are pending; no submitted update is dropped.
    fn paint_selection(&mut self, _update: &SelectionPaint) -> Result<bool, Self::Error> { Ok(false) }
    fn take_selection_paint(&mut self) -> Option<Result<SelectionPaintResult, Self::Error>> { None }
    fn cancel_selection_paint(&mut self) {}
    fn set_quick_mask_thumbnail(&mut self, _selection: Option<&layer_core::Selection>) {}
    fn set_selection_overlay(&mut self, _overlay: Option<SelectionOverlay>) {}
    fn set_crop_overlay(&mut self, _overlay: Option<CropOverlay>) {}
    fn set_paper_overlay(&mut self, _overlay: Option<PaperOverlay>) {}
    fn paper_overlay_ready(&self, _paper: &layer_core::paper::PaperBinding) -> bool { true }
    fn set_vector_preview(&mut self, _preview: Option<VectorPreview>) {}
    fn set_vector_motion(&mut self, _motion: Option<VectorMotion>) {}
    /// Paths the motion's moving image draws instead of the selected paths: the
    /// selection after an unapplied style or geometry edit, in layer order, in
    /// the layer's coordinates. The layer keeps its own paths until the edit is
    /// applied; None draws the selected paths themselves.
    fn set_vector_motion_paths(&mut self, _paths: Option<std::sync::Arc<[layer_core::authored::vector::PathItem]>>) {}
    fn set_edited_layer(&mut self, _edited: Option<EditedLayer>) {}
    /// The paths a drag can move next. The renderer prepares their motion while
    /// they stay selected and releases it when the selection clears.
    fn set_vector_selection(&mut self, _selection: Option<&layer_core::authored::VectorItemSelection>) {}
    fn set_working_layer(&mut self, _layer: Option<OccurrenceHandle>) {}
    fn set_clipping_preview(&mut self, _shadows: bool, _highlights: bool) {}
    fn set_telemetry_enabled(&mut self, _enabled: bool) {}
    fn telemetry(&self) -> RendererTelemetry {
        RendererTelemetry::default()
    }
    fn request_effect_validation(
        &mut self,
        _request: EffectValidationRequest,
    ) -> Result<bool, Self::Error> {
        Ok(false)
    }
    fn take_effect_validation(&mut self) -> Option<EffectValidationResult> {
        None
    }

    /// Cached source-asset geometry for UI cursors; no GPU work or readback.
    fn tip_outline(&self, _asset: &AssetId) -> Option<&TipOutline> {
        None
    }
    fn tip_bounds(&self, _asset: &AssetId) -> Option<TipBounds> {
        None
    }

    fn resize_surface(&mut self, width: u32, height: u32) -> Result<(), Self::Error>;
    fn prepare_asset(&mut self, asset: &AssetId, image: HostImage<'_>) -> Result<(), Self::Error>;
    fn prepare_project_asset(
        &mut self,
        asset: &AssetId,
        source: layer_core::ProjectAsset,
    ) -> Result<(), Self::Error> {
        let [width, height] = source.extent;
        self.prepare_asset(
            asset,
            HostImage {
                width,
                height,
                stride: width.saturating_mul(source.format.channels()),
                format: source.format,
                bytes: &source.bytes,
            },
        )
    }
    fn release_asset(&mut self, asset: &AssetId);
    fn submit(&mut self, packet: FramePacket<'_>) -> Result<(), Self::Error>;
    fn submit_ready(&mut self, _ready: ReadySubmission, packet: FramePacket<'_>) -> Result<(), Self::Error> {
        let result = self.submit(packet);
        debug_assert!(!result.as_ref().is_err_and(Self::is_preparation_pending),
            "a ready frame must not defer preparation during submission");
        result
    }
    fn submit_when_ready(&mut self, packet: FramePacket<'_>, preview: Option<&TransformPreview>)
        -> std::task::Poll<Result<(), Self::Error>> {
        match self.submission_turn(packet, preview) {
            SubmissionTurn::Ready(ready) => std::task::Poll::Ready(self.submit_ready(ready, packet)),
            SubmissionTurn::Held => std::task::Poll::Pending,
            SubmissionTurn::Refused(_, error) => std::task::Poll::Ready(Err(error)),
        }
    }

    /// Small asynchronous UI previews, never full-resolution paint readback.
    fn request_thumbnail(&mut self, _request_id: u64, _target: ThumbnailTarget) -> Result<(), Self::Error> {
        Ok(())
    }
    fn take_thumbnail(&mut self) -> Option<Result<ReadbackImage, Self::Error>> {
        None
    }
    fn request_brush_stamp(&mut self, _id: u64, _request: &BrushStampRequest) -> Result<bool, Self::Error> { Ok(false) }
    fn take_brush_stamp(&mut self) -> Option<Result<ReadbackImage, Self::Error>> { None }
    fn cancel_brush_stamp(&mut self) {}
    fn set_brush_stamp_moving(&mut self, _moving: bool) {}
    fn request_effect_analysis(&mut self, _query: layer_core::ArtworkQuery) -> Result<bool, Self::Error> { Ok(false) }
    fn take_effect_analysis(&mut self) -> Option<Result<(), Self::Error>> { None }
    fn accept_effect_analysis(&mut self) -> Result<(), Self::Error> { Ok(()) }
    fn cancel_effect_analysis(&mut self) {}
    fn retain_effect_analyses(&mut self, _layers: &[OccurrenceHandle]) -> Result<(), Self::Error> { Ok(()) }
    fn request_snapshot(&mut self, _request: SnapshotRequest) -> Result<bool, Self::Error> { Ok(false) }
    fn take_snapshot(&mut self) -> Option<Result<SnapshotResult, Self::Error>> { None }
    fn cancel_snapshot(&mut self) {}
    fn request_content_bounds(&mut self, request: layer_core::ContentBoundsRequest) -> Result<bool, Self::Error> {
        self.request_snapshot(SnapshotRequest::Bounds(request))
    }
    fn take_content_bounds(&mut self) -> Option<Result<layer_core::Rect, Self::Error>> {
        self.take_snapshot().map(|result| result.map(|result| match result {
            SnapshotResult::Bounds(bounds) => bounds,
            SnapshotResult::LevelsStatistics(_) | SnapshotResult::TransformPixels(_) | SnapshotResult::ArtworkSample(_) | SnapshotResult::ArtworkStatistics(_) | SnapshotResult::Image(_) | SnapshotResult::Remap(_) => unreachable!(),
        }))
    }
    fn cancel_content_bounds(&mut self) { self.cancel_snapshot(); }
    /// One texel, asynchronous and single-flight. Does not recomposite the scene.
    fn request_color_sample(&mut self, _request: ColorSampleRequest) -> Result<bool, Self::Error> {
        Ok(false)
    }
    fn take_color_sample(&mut self) -> Option<Result<ColorSample, Self::Error>> {
        None
    }
    /// Single-flight connected region. GPU work is asynchronous; the result is
    /// retained once in host memory for history/recovery, not rasterized there.
    fn request_region(&mut self, _request: RegionTask) -> Result<bool, Self::Error> {
        Ok(false)
    }
    fn take_region(&mut self) -> Option<Result<RegionOutput, Self::Error>> {
        None
    }
    /// Abandon the requested region: no result follows, and the next request
    /// may start at once.
    fn cancel_region(&mut self) {}
    fn request_filter_previews(
        &mut self,
        _request: FilterPreviewRequest,
    ) -> Result<bool, Self::Error> {
        Ok(false)
    }
    fn take_filter_previews(&mut self) -> Option<Result<FilterPreviewImage, Self::Error>> {
        None
    }
    /// Abandon optional work and its completion channel without waiting for the
    /// GPU. Later completions must not be delivered as a replacement request.
    fn cancel_filter_previews(&mut self) {}
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BackendError(pub &'static str);

impl fmt::Display for BackendError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.0)
    }
}

impl std::error::Error for BackendError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_strength_fades_a_brush_without_cutting_it_off() {
        for preset in layer_core::DefaultBrushPreset::ALL {
            let mut brush = layer_core::default_brush(preset);
            if brush.rendering.alpha_threshold == 0.0
                || !matches!(brush.rendering.accumulation, layer_core::BrushAccumulation::Max | layer_core::BrushAccumulation::Uniform)
            {
                continue;
            }
            let share_cut = |brush: &layer_core::BrushSnapshot| {
                DabStyle::for_brush(brush, layer_core::StrokeTool::Brush).rendering.alpha_threshold / brush.flow
            };
            let designed = share_cut(&brush);
            brush.flow *= 0.1;
            assert!((share_cut(&brush) - designed).abs() < 1e-5, "{preset:?} loses more of its tip at low Strength");
        }
    }

    #[test]
    fn a_composed_present_keeps_a_stroke_s_final_under_the_next_stroke_s_mark() {
        let mark = |stroke, through_ns| Some(InkMark { stroke: StrokeId(stroke), through_ns });
        let last = InkFrame { mark: mark(1, 40), canvas_update: true, final_stroke: Some(StrokeId(1)) };
        let next = InkFrame { mark: mark(2, 60), canvas_update: true, final_stroke: None };
        assert_eq!(last.composed(next), InkFrame { mark: mark(2, 60), canvas_update: true, final_stroke: Some(StrokeId(1)) });
        let mut presented = last.composed(next);
        presented.take_presented();
        assert_eq!(presented, InkFrame { mark: mark(2, 60), ..Default::default() }, "a present hands its final on once");
    }

    #[test]
    fn a_turned_second_tip_hit_reaches_its_image_corners() {
        let turn = std::f32::consts::FRAC_PI_4;
        let hit = Dab::second_tip(layer_core::Point { x: 100.0, y: 100.0 }, [20.0, 20.0], [turn.cos(), turn.sin()], 0, 0.0);
        let bounds = hit.bounds();
        let corner = 20.0 * std::f32::consts::SQRT_2;
        assert!(bounds.min.x <= 100.0 - corner && bounds.max.x >= 100.0 + corner, "{bounds:?} misses the corners at ±{corner}");
    }

    #[test]
    fn a_restore_retires_only_earlier_notifications_for_its_layer() {
        let [a, b] = [0, 1].map(|i| SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(i)));
        let mut status = WetStatus { quiet: vec![(a, 1), (b, 2)], dropped: vec![(a, StrokeId(1))], unowned: vec![a, b], ..Default::default() };
        status.record_restores([WetRestore { target: a, revision: 3, wash: Ok(None) }]);
        status.quiet.push((a, 4));
        assert_eq!(status.quiet, [(b, 2), (a, 4)]);
        assert!(status.dropped.is_empty());
        assert_eq!(status.unowned, [b]);
    }

    #[test]
    fn region_preparation_admits_only_valid_cacheable_sources() {
        let document = layer_core::Document::new(layer_core::authored::PortableId::random(), 16, 16,
            layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
        let scene = RegionSource::Scene { snapshot: document.snapshot(), scope: SceneScope::All };
        let target = SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(0));
        let object = OccurrenceHandle::from_index(0);
        let mut preparation = RegionPreparation { source: RegionSource::Composite, reference_count: None,
            paper: None, tolerance: 0.05, refinement:Default::default(),enclosed: false };
        for source in [RegionSource::Composite, RegionSource::Source(target), RegionSource::Objects(object),
            scene.clone(), RegionSource::Intersection(vec![scene.clone(), scene.clone()])] {
            preparation.source = source;
            for count in [None, Some(1), Some(preparation.source.sources().len())] {
                preparation.reference_count = count;
                assert!(preparation.is_valid());
            }
            for count in [0, preparation.source.sources().len() + 1] {
                preparation.reference_count = Some(count);
                assert!(!preparation.is_valid());
                assert!(!preparation.source.valid_parameters(Some(count), preparation.tolerance));
            }
        }
        preparation.reference_count = None;
        for tolerance in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.01, 1.01] {
            preparation.tolerance = tolerance;
            assert!(!preparation.is_valid());
            assert!(!preparation.source.valid_parameters(None, tolerance));
        }
        preparation.tolerance = 0.05;
        for (offset,valid) in [(-32,true),(0,true),(32,true),(33,false),(i32::MIN,false)] {
            preparation.refinement.edges=RegionEdges::GrowShrink(offset);assert_eq!(preparation.is_valid(),valid);
        }
        preparation.refinement=Default::default();
        let selection = std::sync::Arc::new(layer_core::Selection::empty());
        for source in [RegionSource::Coverage(target), RegionSource::ObjectCoverage(object),
            RegionSource::Selection(selection.clone()),
            RegionSource::TransformedSelection { target, selection: selection.clone(), map: Default::default() },
            RegionSource::Tonal(Box::new(TonalRequest { source: RegionSource::Composite, bands: vec![], invert: false, probe: None })),
            RegionSource::Modify(std::sync::Arc::new(SelectionModify { selection, steps: vec![], preview: None }))] {
            assert!(source.valid_parameters(None, preparation.tolerance));
            preparation.source = source;
            assert!(!preparation.is_valid());
        }
        for source in [RegionSource::Intersection(vec![]), RegionSource::Intersection(vec![RegionSource::Composite]),
            RegionSource::Intersection(vec![RegionSource::Intersection(vec![scene])])] {
            assert!(!source.valid_parameters(None, preparation.tolerance));
            preparation.source = source;
            assert!(!preparation.is_valid());
        }
    }

    #[test]
    fn thumbnail_wire_ids_distinguish_occurrences_and_mask_sources() {
        assert_eq!(ThumbnailTarget::from_wire_id(0), Some(ThumbnailTarget::QuickMask));
        assert_eq!(ThumbnailTarget::from_wire_id(2), Some(ThumbnailTarget::Occurrence(OccurrenceHandle::from_index(1))));
        let source = SourceTarget::Coverage(layer_core::authored::CoverageHandle::from_index(3));
        assert_eq!(ThumbnailTarget::from_wire_id(source.wire_id()), Some(ThumbnailTarget::Source(source)));
        let object = layer_core::authored::ImageObjectHandle::from_index(4);
        assert_eq!(ThumbnailTarget::from_wire_id(object.wire_id()), None);
        assert_eq!(ThumbnailTarget::from_wire_id(3u64 << 32), None);
        assert_eq!(ThumbnailTarget::from_wire_id(4u64 << 32 | 1), None);
    }

    #[test]
    fn linked_transform_maps_both_origins_into_the_same_world_motion() {
        use layer_core::{Affine, ImageTransform, Point, Selection, CoverageSnapshot, authored::*};
        let mut document=layer_core::Document::new(PortableId::random(),128,96,layer_core::DocumentNames{paint:"paint".into(),paper:"Paper".into()});
        let paint=document.scene().order()[0];let pigment=document.scene().source_target(paint).unwrap();
        document.artwork.occurrences.get_mut(paint).unwrap().offset=[12,8];
        let coverage=CoverageSnapshot::reveal_all(document.artwork.coverage.next_handle(),[128,96],[-19,15]);let mask=document.artwork.coverage.insert(PortableId::random(),coverage.source).unwrap();document.artwork.occurrences.get_mut(paint).unwrap().mask=Some(coverage.use_);
        let stack=document.artwork.stacks.insert(PortableId::random(),Stack{entries:vec![paint]}).unwrap();let mut parent=Occurrence::new(OccurrenceContent::Stack(stack),"parent");parent.offset=[19,-11];let parent=document.artwork.occurrences.insert(PortableId::random(),parent).unwrap();let root=document.composition().result;document.artwork.stacks.get_mut(root).unwrap().entries[0]=parent;
        document.apply(layer_core::Edit::Stack(RecordChange::replace(&document.artwork.stacks,root,document.artwork.stacks.get(root).cloned()).unwrap())).unwrap();
        let selection = Selection::polygon(vec![
            Point { x: 0., y: 0. },
            Point { x: 12., y: 0. },
            Point { x: 6., y: 8. },
        ])
        .unwrap();
        for (primary, secondary) in [(pigment, SourceTarget::Coverage(mask)), (SourceTarget::Coverage(mask), pigment)] {
            let base = TransformTarget {
                target: primary,
                selection: Some(selection.clone()),
                transform: ImageTransform::affine(Affine::around(
                    Point { x: 44., y: 12. },
                    [-1.3, 0.7],
                    0.6,
                    Point { x: 2., y: -6. },
                )),
            };
            let request = TransformPreview::with_targets(document.scene(), 7, false, base.clone(), [secondary]).unwrap();
            assert_eq!(request.targets.len(), 2);
            let other = &request.targets[1];
            assert_eq!(other.target, secondary);
            let a = layer_core::offsets::point(document.scene().target_offset(primary));
            let b = layer_core::offsets::point(document.scene().target_offset(other.target));
            let delta = Point {
                x: a.x - b.x,
                y: a.y - b.y,
            };
            assert_eq!(other.selection, Some(selection.translated(delta)));
            for point in [Point::default(), Point { x: 50., y: 90. }] {
                let p = base.transform.as_affine().unwrap().map(point);
                let q = other.transform.as_affine().unwrap().map(Point {
                    x: point.x + delta.x,
                    y: point.y + delta.y,
                });
                assert!((p.x + a.x - q.x - b.x).abs() < 0.0001);
                assert!((p.y + a.y - q.y - b.y).abs() < 0.0001);
            }
        }
        let single = TransformPreview::single(1, false, pigment, None, Default::default());
        assert_eq!(single.targets.len(), 1);
        assert!(single.has_unique_targets());
    }

    #[test]
    fn brush_contact_layout_includes_swept_pose_and_sensor_values() {
        assert_eq!(std::mem::size_of::<DabLive>(), 44);
        assert_eq!(std::mem::size_of::<Dab>(), 176);
        assert_eq!(std::mem::align_of::<Dab>(), 4);
        assert_eq!(std::mem::offset_of!(Dab, previous), 80);
        assert_eq!(std::mem::offset_of!(Dab, contact), 96);
        assert_eq!(std::mem::offset_of!(Dab, previous_contact), 112);
        assert_eq!(std::mem::offset_of!(Dab, dilution), 128);
        assert_eq!(std::mem::offset_of!(Dab, live), 132);
    }
    mod submission_contract {
        use super::*;
        use std::task::Poll;

        #[derive(Default)]
        struct Renderer { ready: bool, submissions: usize, fail: Option<&'static str> }
        impl CanvasRenderer for Renderer {
            fn wet_status(&mut self) -> crate::WetStatus { Default::default() }
            fn end_wash(&mut self, _: SourceTarget, _: layer_core::raster::RasterIdentity) {}
            fn set_display_rate(&mut self, _: u32) {}
            type Error = BackendError;
            fn is_preparation_pending(error: &Self::Error) -> bool { error.0 == "preparation pending" }
            fn submission_turn(&mut self, packet: FramePacket<'_>, _: Option<&TransformPreview>) -> SubmissionTurn<Self::Error> {
                if self.ready { SubmissionTurn::Ready(ReadySubmission::new(0, packet)) } else { SubmissionTurn::Held }
            }
            fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
            fn prepare_asset(&mut self, _: &AssetId, _: HostImage<'_>) -> Result<(), Self::Error> { Ok(()) }
            fn release_asset(&mut self, _: &AssetId) {}
            fn submit(&mut self, _: FramePacket<'_>) -> Result<(), Self::Error> {
                self.submissions += 1;
                self.fail.map_or(Ok(()), |error| Err(BackendError(error)))
            }
        }
        fn document() -> layer_core::Document {
            layer_core::Document::new(layer_core::authored::PortableId::random(), 32, 24,
                layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() })
        }
        fn packet(document: &layer_core::Document) -> FramePacket<'_> {
            FramePacket { restore_rasters: &[], stamp_publication: None, time_seconds: 0.,
                view: ViewState { width_px: 32, height_px: 24, document_to_surface: [1., 0., 0., 1., 0., 0.] },
                document_extent: [32, 24], scene: document.scene(), inspect_mask: None, selection_overlays: None,
                dabs: &[], dab_batches: &[], reset_layers: false, commit_rasters: true, composite_all: false,
                blend_space: document.composition().blend }
        }
        #[test]
        fn a_pending_frame_is_not_submitted_until_its_preparation_is_ready() {
            let document = document();let packet = packet(&document);let mut renderer = Renderer::default();
            assert_eq!(renderer.submit_when_ready(packet, None), Poll::Pending);
            assert_eq!(renderer.submissions, 0);
            renderer.ready = true;
            assert_eq!(renderer.submit_when_ready(packet, None), Poll::Ready(Ok(())));
            assert_eq!(renderer.submissions, 1);
        }
        #[test]
        fn a_ready_submission_error_is_preserved() {
            let document = document();let mut renderer = Renderer { ready: true, fail: Some("device lost"), ..Default::default() };
            assert_eq!(renderer.submit_when_ready(packet(&document), None), Poll::Ready(Err(BackendError("device lost"))));
            assert_eq!(renderer.submissions, 1);
        }
        #[test]
        #[cfg(debug_assertions)]
        #[should_panic(expected = "a ready frame must not defer preparation during submission")]
        fn a_ready_frame_cannot_report_preparation_pending() {
            let document = document();let mut renderer = Renderer { ready: true, fail: Some("preparation pending"), ..Default::default() };
            let _ = renderer.submit_when_ready(packet(&document), None);
        }
        #[test]
        fn brush_thumb_shape_follows_capy_corner_curve_superellipse_profile() {
            assert_eq!(BRUSH_THUMB_SHAPE.along, 12.0);
            assert_eq!(BRUSH_THUMB_SHAPE.across, 28.0);
            assert_eq!(BRUSH_THUMB_SHAPE.corner_radius, BRUSH_THUMB_SHAPE.along * 0.5);
            assert_eq!(BRUSH_THUMB_SHAPE.exponent, 3.0);
            assert_eq!(BRUSH_THUMB_SHAPE.half_extents(), [14.0, 6.0]);
        }

        #[test]
        fn numeric_panel_profile_table_matches_closed_form_fourth_power() {
            fn arc4(u: f32, radius: f32) -> [f32; 2] {
                let u2 = u * u;
                let inner = (8.0 * u2 * u2 + 2.0 * radius.powi(4)).sqrt();
                let value = (inner - 3.0 * u2).max(1e-12).sqrt();
                [value, (-3.0 * u + 8.0 * u * u2 / inner) / value]
            }
            fn base4(u: f32, delta: f32) -> [f32; 2] {
                let root = std::f32::consts::SQRT_2;
                let radius = 1.0 / 3.0;
                if delta == 0.0 { return [u, 1.0]; }
                let mut center = [-radius, delta - radius];
                let mut touch = [0.0, delta - radius];
                if delta < 1.0 + radius {
                    let sum = 1.0 + radius;
                    let width = (sum.powi(4) - (sum - delta).powi(4)).max(0.0).sqrt().sqrt();
                    center[0] = 1.0 - width;
                    touch = [1.0 - width / sum, delta / sum];
                }
                if u <= (center[0] - delta) / root { return [u + root * delta, 1.0]; }
                if u <= (touch[0] - touch[1]) / root {
                    let a = arc4(u - (center[0] - center[1]) / root, radius);
                    return [(center[0] + center[1]) / root + a[0], a[1]];
                }
                if delta >= 1.0 + radius && u < -1.0 / root { return [-u, -1.0]; }
                if u < 1.0 / root { let a = arc4(u, 1.0); return [root - a[0], -a[1]]; }
                [u, 1.0]
            }
            let numeric = crate::panel_profile::generate(display_geometry::CornerCurve::SQUIRCLE);
            assert_eq!(numeric.len(), 257 * 512);
            let mut max_err = 0.0_f32;
            for y in 0..257 {
                let delta = y as f32 / 64.0;
                for x in 0..512 {
                    let u = -5.0 + 8.0 * x as f32 / 511.0;
                    let mut sum = [0.0; 2];
                    let mut weight = 0.0;
                    for i in 0..32 {
                        let offset = -1.0 + 2.0 * (i as f32 + 0.5) / 32.0;
                        let k = (1.0 - offset * offset).powi(2);
                        let a = base4(u + offset / 12.0, delta);
                        sum[0] += k * a[0];
                        sum[1] += k * a[1];
                        weight += k;
                    }
                    let closed = [sum[0] / weight, sum[1] / weight];
                    let got = numeric[y * 512 + x];
                    max_err = max_err.max((got[0] - closed[0]).abs()).max((got[1] - closed[1]).abs());
                }
            }
            assert!(max_err <= 1e-6, "numeric panel profile diverged from closed-form n=4 by {max_err}");
            assert_eq!(
                crate::panel_geometry::panel_profiles(),
                crate::panel_profile::generate(crate::CAPY_CORNER_CURVE).as_slice(),
            );
        }

        #[test]
        fn squashed_tip_lod_and_bounds_follow_long_and_capped_thin_axis() {
            let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
            brush.tip = BrushTip::Mask(AssetId::from("test:squashed-tip"));
            let mut style = DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
            let corner = TipBounds { extent: [256, 256], min: [180, 16], max: [232, 64] };
            let empty = TipBounds { extent: [256, 256], min: [0, 0], max: [0, 0] };
            style.tip_bounds = [corner].into();
            let make = |radii: [f32; 2]| Dab {
                center: Point { x: 200.0, y: 200.0 },
                radii,
                rotation: [1.0, 0.0],
                motion: [1.0, 0.0],
                texture_sign: [1.0, 1.0],
                hardness: 1.0,
                flow: 1.0,
                dilution: 0.0,
                color_rgba_linear: [1.0; 4],
                previous: [0.0; 4],
                contact: [1.0, 0.0, 0.0, 1.0],
                previous_contact: [0.0; 4],
                material: [0.0; 4],
                live: Default::default(),
            };
            let round = make([32.0, 32.0]);
            let round_small = make([8.0, 8.0]);
            let wide = make([32.0, 8.0]);
            let tall = make([8.0, 32.0]);
            let mild_oval = make([32.0, 16.0]);
            let past_crossing = make([512.0, 55.0]);
            let at_crossing = make([512.0, 56.0]);
            let near_round_plain = make([96.0, 56.0]);
            let both_over = make([512.0, 150.0]);
            let thin = make([4.0, 1.0]);
            let shifted_thin = make([8.0, 2.0]);

            assert_eq!(stamp_tip_lod(&round, &style, 256, 0), 2.0);
            assert_eq!(stamp_tip_lod(&round_small, &style, 256, 0), 4.0);
            for t in [1.0f32, 2.3, 4.0, 10.0, 16.0] {
                assert_eq!(stamp_squashed_tip_lod(t, t), t.log2().max(0.0));
            }
            assert_eq!(stamp_tip_lod(&wide, &style, 256, 0), (16.0f32 / STAMP_TIP_THIN_LIMIT).log2());
            assert_eq!(stamp_tip_lod(&tall, &style, 256, 0), (16.0f32 / STAMP_TIP_THIN_LIMIT).log2());
            assert_eq!(stamp_tip_lod(&mild_oval, &style, 256, 0), 2.0);
            assert_eq!(stamp_tip_lod(&past_crossing, &style, 256, 0), ((256.0f32 / 110.0) / STAMP_TIP_THIN_LIMIT).log2());
            assert_eq!(stamp_tip_lod(&at_crossing, &style, 256, 0), 0.0);
            assert_eq!(stamp_tip_lod(&near_round_plain, &style, 256, 0), (256.0f32 / 192.0).log2());
            assert_eq!(stamp_tip_lod(&both_over, &style, 256, 0), 0.0);
            assert_eq!(stamp_tip_lod(&both_over, &style, 256, 1), 0.0);
            assert_eq!(stamp_tip_lod(&both_over, &style, 256, 2), ((256.0f32 / 75.0) / STAMP_TIP_THIN_LIMIT).log2());
            assert_eq!(stamp_tip_lod(&thin, &style, 256, 0), -1.0);
            assert_eq!(stamp_tip_lod(&shifted_thin, &style, 256, 1), -1.0);
            for (strength, softer) in [(AntiAliasingStrength::Medium, 0.25), (AntiAliasingStrength::Strong, 0.5)] {
                let style = DabStyle { rendering: BrushRendering { anti_aliasing_strength: strength, ..style.rendering }, ..style.clone() };
                assert_eq!([&round, &mild_oval, &thin].map(|dab| stamp_tip_lod(dab, &style, 256, 0)), [2.0 + softer, 2.0 + softer, -1.0]);
                assert_eq!(stamp_tip_lod(&make([512.0, 512.0]), &style, 256, 0), 0.0, "an enlarged picture stays as sharp as it is");
            }

            assert_eq!(empty.local_rect(2.0), None);
            for dab in [&wide, &tall, &past_crossing, &at_crossing, &round, &both_over] {
                let reach = style.tip_reach(dab, 0).unwrap();
                assert!(reach[0] < 1.0 || reach[1] < 1.0);
            }

            let ordered = DabStyle { ordered_stamp: true, ..style.clone() };
            assert_eq!(stamp_tip_lod(&wide, &ordered, 256, 0), ordered_dab_geom(&wide, &ordered, 0).tip_lod(&ordered, 256));
            let analytic = DabStyle { tip: BrushTip::AnalyticEllipse, ..style.clone() };
            assert_eq!(stamp_tip_lod(&wide, &analytic, 256, 0), 4.0);
        }

        #[test]
        fn stamp_pair_wet_dabs_respects_size_gap_turn_and_frame_cuts() {
            let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::HogFlat);
            brush.grain = None;
            brush.second_brush = None;
            brush.rendering.accumulation = layer_core::BrushAccumulation::Flow;
            brush.rendering.blend_mode = layer_core::BrushBlendMode::Normal;
            brush.wet_mix = layer_core::BrushWetMix {
                charge: 0.09, dilution: 0.67, pull: 0.8333, mix_space: layer_core::ColorMixSpace::Classic, mix_as_one: true, ..Default::default()
            };
            let style = DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
            let mk = |x: f32, size: f32, angle: f32| {
                let (s, c) = angle.sin_cos();
                Dab {
                    center: Point { x, y: 512.0 },
                    radii: [size * 0.5, size * 0.5],
                    rotation: [c, s],
                    motion: [c, s],
                    texture_sign: [1.0, 1.0],
                    hardness: 1.0,
                    flow: 0.8,
                    dilution: 0.67,
                    color_rgba_linear: [0.1, 0.3, 0.8, 1.0],
                    previous: [0.0; 4],
                    contact: [1.0, 0.0, x / size, 1.0],
                    previous_contact: [0.0; 4],
                    material: [0.0, 0.8333, 0.09, 0.0],
                    live: Default::default(),
                }
            };
            let down_colors = [[0.1, 0.3, 0.8, 1.0], [0.0; 4]];
            let run_all = |dabs: &[Dab]| {
                let (mut pend, mut started) = (None, false);
                stamp_pair_wet_dabs(&style, 0.8, down_colors, dabs, &mut pend, &mut started, true)
            };

            let small: Vec<Dab> = (0..6).map(|i| mk(200.0 + i as f32 * 1.0, 250.0, 0.0)).collect();
            assert_eq!(run_all(&small), small);

            let exact_edge: Vec<Dab> = (0..6).map(|i| mk(200.0 + i as f32 * 4.0, 320.0, 0.0)).collect();
            assert_eq!(run_all(&exact_edge), exact_edge);

            for size in [300.0f32, 512.0] {
                let wide_gap: Vec<Dab> = (0..6).map(|i| mk(200.0 + i as f32 * (0.013 * size), size, 0.0)).collect();
                assert_eq!(run_all(&wide_gap), wide_gap);

                let step = 0.005 * size;
                let gentle = vec![mk(200.0, size, 0.0), mk(200.0 + step, size, 0.0), mk(200.0 + 2.0 * step, size, 0.012)];
                let gentle_out = run_all(&gentle);
                assert_eq!(gentle_out.len(), 2);
                assert_eq!(gentle_out[1].wet_fold_count(), 2.0);

                let sharp = vec![mk(200.0, size, 0.0), mk(200.0 + step, size, 0.0), mk(200.0 + 2.0 * step, size, 0.018)];
                let sharp_out = run_all(&sharp);
                assert_eq!(sharp_out.len(), 3);
                assert!(sharp_out.iter().all(|d| d.wet_fold_count() == 1.0));
            }

            let straight: Vec<Dab> = (0..9).map(|i| mk(200.0 + i as f32 * 2.5, 512.0, 0.0)).collect();
            let whole = run_all(&straight);
            assert_eq!(whole.len(), 5);
            assert_eq!(whole[0].wet_fold_count(), 1.0);
            assert!(whole[1..].iter().all(|d| d.wet_fold_count() == 2.0));
            assert!((whole[1].center.x - 203.75).abs() < 1e-5);

            for cuts in [&[1usize, 2, 1, 3, 2][..], &[2, 1, 1, 2, 1, 2][..], &[4, 5][..]] {
                let (mut pend, mut started, mut off, mut sliced) = (None, false, 0, Vec::new());
                for (ci, &len) in cuts.iter().enumerate() {
                    sliced.extend(stamp_pair_wet_dabs(&style, 0.8, down_colors, &straight[off..off + len], &mut pend, &mut started, ci + 1 == cuts.len()));
                    off += len;
                }
                assert_eq!(sliced, whole);
            }
        }

        #[test]
        fn stamp_expand_wet_dabs_interpolates_changed_size_scale_with_exact_endpoints() {
            let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
            brush.diameter = 40.0;
            brush.spacing = 0.2;
            brush.wet_mix = layer_core::BrushWetMix { pull: 0.6, charge: 0.8, dilution: 0.2, attack: 1.0, ..Default::default() };
            let style = DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
            assert_eq!(style.wet_substeps(), 4);
            let mk = |x: f32, size_scale: f32| Dab {
                center: Point { x, y: 64.0 },
                radii: [20.0 * size_scale, 20.0 * size_scale],
                rotation: [1.0, 0.0],
                motion: [1.0, 0.0],
                texture_sign: [1.0, 1.0],
                hardness: 1.0,
                flow: 0.8,
                dilution: 0.2,
                color_rgba_linear: [0.8, 0.2, 0.1, 1.0],
                previous: [0.0; 4],
                contact: [1.0, 0.0, x / 40.0, 1.0],
                previous_contact: [0.0; 4],
                material: [0.0, 0.6, 0.8, 0.0],
                live: DabLive { size_scale, ..Default::default() },
            };
            let a = mk(100.0, 1.0);
            let b = mk(108.0, 0.33);
            let out = stamp_expand_wet_dabs(&style, &[a, b], &mut None);
            assert_eq!(out.len(), 5);
            assert_eq!(out[0].live.size_scale.to_bits(), 1.0_f32.to_bits());
            assert_eq!(out[4].live.size_scale.to_bits(), 0.33_f32.to_bits());
            for (step, dab) in out.iter().enumerate().take(4).skip(1) {
                let t = step as f32 / 4.0;
                let expected = 1.0 + (0.33 - 1.0) * t;
                assert!((dab.live.size_scale - expected).abs() < 1e-6);
            }
            let same = stamp_expand_wet_dabs(&style, &[mk(100.0, 1.0), mk(108.0, 1.0)], &mut None);
            assert!(same.iter().all(|d| d.live.size_scale.to_bits() == 1.0_f32.to_bits()));

            let sec_down = [0.1, 0.7, 0.2, 1.0];
            let sec_y = [0.95, 0.85, 0.05, 1.0];
            let prim_0 = [0.8, 0.2, 0.1, 1.0];
            let prim_b = [0.1, 0.2, 0.9, 1.0];
            let mut masked = style.clone();
            masked.second_color = [sec_down[0], sec_down[1], sec_down[2]];
            masked.second_color_tip = Some(layer_core::TipSecondColor {
                strength: 0.8,
                tip: BrushTip::Mask(layer_core::AssetId::from("test:sec-interp")),
            });
            let mut b_sec = mk(108.0, 1.0);
            b_sec.live = b_sec.live.with_base_colors(Some([prim_0, sec_y]));
            let c_ret = mk(116.0, 1.0);
            let whole = stamp_expand_wet_dabs(&masked, &[a, b_sec, c_ret], &mut None);
            assert_eq!(whole.len(), 9);
            assert_eq!(whole[0].live.base_colors(), None);
            assert_eq!(whole[4].live.base_colors(), Some([prim_0, sec_y]));
            assert_eq!(whole[8].live.base_colors(), None);
            for step in 1..4 {
                let t = step as f32 / 4.0;
                let got = whole[step].live.base_colors().unwrap();
                for ch in 0..3 {
                    assert!((got[1][ch] - (sec_down[ch] + (sec_y[ch] - sec_down[ch]) * t)).abs() < 1e-6);
                }
                let ret = whole[4 + step].live.base_colors().unwrap();
                for ch in 0..3 {
                    assert!((ret[1][ch] - (sec_y[ch] + (sec_down[ch] - sec_y[ch]) * t)).abs() < 1e-6);
                }
            }
            let mut last = None;
            let mut split = stamp_expand_wet_dabs(&masked, &[a, b_sec], &mut last);
            split.extend(stamp_expand_wet_dabs(&masked, &[c_ret], &mut last));
            assert_eq!(split, whole);

            let mut fg_only = mk(108.0, 1.0);
            fg_only.live = fg_only.live.with_base_colors(Some([prim_b, sec_down]));
            let fg_out = stamp_expand_wet_dabs(&masked, &[a, fg_only], &mut None);
            assert!(fg_out[1..].iter().all(|d| d.live.base_colors() == Some([prim_b, sec_down])));

            let unmasked = stamp_expand_wet_dabs(&style, &[a, b_sec], &mut None);
            assert!(unmasked[1..].iter().all(|d| d.live.base_colors() == Some([prim_0, sec_y])));
        }

        #[test]
        fn stamp_pair_wet_dabs_prevents_folds_across_live_bases_while_keeping_pressure_and_jitter() {
            let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::HogFlat);
            brush.grain = None;
            brush.second_brush = None;
            brush.rendering.accumulation = layer_core::BrushAccumulation::Flow;
            brush.rendering.blend_mode = layer_core::BrushBlendMode::Normal;
            brush.wet_mix = layer_core::BrushWetMix {
                charge: 0.09, dilution: 0.67, pull: 0.8333, mix_space: layer_core::ColorMixSpace::Classic, mix_as_one: true, ..Default::default()
            };
            let style = DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
            let red = [0.9, 0.1, 0.1, 1.0];
            let blue = [0.1, 0.2, 0.9, 1.0];
            let sec = [0.2, 0.7, 0.3, 1.0];
            let down_flow = 0.6;
            let down_colors = [red, sec];
            let mk = |x: f32, size: f32, flow: f32, color: [f32; 4], live: DabLive| Dab {
                center: Point { x, y: 512.0 },
                radii: [size * 0.5, size * 0.5],
                rotation: [1.0, 0.0],
                motion: [1.0, 0.0],
                texture_sign: [1.0, 1.0],
                hardness: 1.0,
                flow,
                dilution: 0.67,
                color_rgba_linear: color,
                previous: [0.0; 4],
                contact: [1.0, 0.0, x / size, 1.0],
                previous_contact: [0.0; 4],
                material: [0.0, 0.8333, 0.09, 0.0],
                live,
            };
            let pair_split = |a: Dab, b: Dab, c: Dab| {
                let (mut pend, mut started) = (None, false);
                let mut whole = stamp_pair_wet_dabs(&style, down_flow, down_colors, &[a, b, c], &mut pend, &mut started, true);
                let (mut p2, mut s2) = (None, false);
                let mut split = stamp_pair_wet_dabs(&style, down_flow, down_colors, &[a, b], &mut p2, &mut s2, false);
                split.extend(stamp_pair_wet_dabs(&style, down_flow, down_colors, &[c], &mut p2, &mut s2, true));
                assert_eq!(split, whole);
                whole.split_off(0)
            };

            let d0 = mk(200.0, 512.0, 0.6, red, Default::default());
            let d1 = mk(202.0, 512.0, 0.6, red, Default::default());

            let diff_size = mk(204.0, 512.0, 0.6, red, DabLive { size_scale: 1.25, ..Default::default() });
            assert_eq!(pair_split(d0, d1, diff_size).len(), 3);
            let ret_size = mk(204.0, 512.0, 0.6, red, Default::default());
            assert_eq!(pair_split(d0, mk(202.0, 512.0, 0.6, red, DabLive { size_scale: 1.25, ..Default::default() }), ret_size).len(), 3);

            let diff_str = mk(204.0, 512.0, 0.6, red, DabLive { strength: 0.9, ..Default::default() });
            assert_eq!(pair_split(d0, d1, diff_str).len(), 3);
            let ret_str = mk(204.0, 512.0, 0.6, red, Default::default());
            assert_eq!(pair_split(d0, mk(202.0, 512.0, 0.6, red, DabLive { strength: 0.9, ..Default::default() }), ret_str).len(), 3);
            let zero_str = mk(204.0, 512.0, 0.6, red, DabLive { strength: 0.0, ..Default::default() });
            assert_eq!(pair_split(d0, d1, zero_str).len(), 3);

            let diff_col_same_rgb = mk(204.0, 512.0, 0.6, red, DabLive::default().with_base_colors(Some([blue, sec])));
            assert_eq!(pair_split(d0, d1, diff_col_same_rgb).len(), 3);
            let diff_sec_same_rgb = mk(204.0, 512.0, 0.6, red, DabLive::default().with_base_colors(Some([red, blue])));
            assert_eq!(pair_split(d0, d1, diff_sec_same_rgb).len(), 3);
            let ret_col = mk(204.0, 512.0, 0.6, red, Default::default());
            assert_eq!(pair_split(d0, mk(202.0, 512.0, 0.6, blue, DabLive::default().with_base_colors(Some([blue, sec]))), ret_col).len(), 3);
            assert_eq!(pair_split(d0, mk(202.0, 512.0, 0.6, red, DabLive::default().with_base_colors(Some([red, blue]))), ret_col).len(), 3);

            let pressure_and_jitter = mk(204.0, 510.0, 0.35, blue, Default::default());
            let folded = pair_split(d0, d1, pressure_and_jitter);
            assert_eq!(folded.len(), 2);
            assert_eq!(folded[1].wet_fold_count(), 2.0);

            let explicit_down = mk(204.0, 512.0, 0.45, blue, DabLive { strength: down_flow, ..Default::default() }.with_base_colors(Some(down_colors)));
            let folded_down = pair_split(d0, d1, explicit_down);
            assert_eq!(folded_down.len(), 2);
            assert_eq!(folded_down[1].wet_fold_count(), 2.0);
        }

        #[test]
        fn only_a_brush_that_picks_up_color_gets_stamps_between_its_own() {
            use layer_core::{BrushCombine, BrushMapping, BrushTarget, BrushWetMix, DefaultBrushPreset};
            let steps = |brush: &layer_core::BrushSnapshot| DabStyle::for_brush(brush, layer_core::StrokeTool::Brush).wet_substeps();
            let mut spatter = layer_core::default_brush(DefaultBrushPreset::Spatter);
            assert!(spatter.wet_mix.pull == 0.0 && BrushWetMix::substeps(spatter.spacing, 1.0) > 1);
            for wet_mix in [
                BrushWetMix { dilution: 0.01, ..spatter.wet_mix }, BrushWetMix { charge: 0.99, ..spatter.wet_mix },
                BrushWetMix { attack: 0.99, ..spatter.wet_mix }, BrushWetMix { blur: 0.01, ..spatter.wet_mix },
                BrushWetMix { charge_depletion: 0.01, ..spatter.wet_mix }, BrushWetMix { wetness_jitter: 0.01, ..spatter.wet_mix },
            ] {
                let thinned = layer_core::BrushSnapshot { wet_mix, ..spatter.clone() };
                assert!(thinned.mixes_stamp_paint());
                assert_eq!(steps(&thinned), 1, "{wet_mix:?}");
            }
            spatter.mappings = [BrushMapping {
                target: BrushTarget::Pull, combine: BrushCombine::Add, ..BrushMapping::pressure_size()
            }].into();
            assert!(steps(&spatter) > 1);
            let knife = layer_core::default_brush(DefaultBrushPreset::PaletteKnife);
            assert_eq!(steps(&knife), BrushWetMix::substeps(knife.spacing, 1.0));
        }

        #[test]
        fn wet_strip_groups_size_by_travel_and_preserve_single_and_mix_as_one() {
            let brush_style = |preset, spacing: Option<f32>, copies: u8, mix_as_one: bool| {
                let mut brush = layer_core::default_brush(preset);
                if let Some(s) = spacing { brush.spacing = s; }
                brush.wet_mix.mix_as_one = mix_as_one;
                let mut style = DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
                if copies > 1 {
                    style.symmetry = Some(DabSymmetry {
                        guide: layer_core::Symmetry {
                            center: Point { x: 0.0, y: 0.0 }, axis: Point { x: 1.0, y: 0.0 },
                            mode: layer_core::SymmetryMode::Mirror, sections: copies,
                        },
                        placed: true,
                    });
                }
                style
            };
            let knife = brush_style(layer_core::DefaultBrushPreset::PaintingKnife, None, 1, false);
            assert_eq!((knife.wet_microbatch_k(), knife.wet_strip_k()), (3, 6));
            let oil2 = brush_style(layer_core::DefaultBrushPreset::HogFlat, Some(0.02), 1, false);
            assert_eq!((oil2.wet_microbatch_k(), oil2.wet_strip_k()), (3, 4));
            let oil5 = brush_style(layer_core::DefaultBrushPreset::HogFlat, Some(0.05), 1, false);
            assert_eq!((oil5.wet_microbatch_k(), oil5.wet_strip_k()), (3, 3));
            let wide = brush_style(layer_core::DefaultBrushPreset::HogFlat, Some(0.4), 1, false);
            assert_eq!((wide.wet_microbatch_k(), wide.wet_strip_k()), (1, 1));
            let ultra = brush_style(layer_core::DefaultBrushPreset::HogFlat, Some(0.002), 4, false);
            assert_eq!(ultra.wet_strip_k(), MAX_WET_STAMP_PLOTS / 4);

            let dab = Dab {
                center: Point { x: 64.0, y: 32.0 }, radii: [16.0, 16.0], rotation: [1.0, 0.0],
                motion: [1.0, 0.0], texture_sign: [1.0, 1.0], hardness: 1.0, flow: 1.0, dilution: 0.2,
                color_rgba_linear: [0.2, 0.3, 0.4, 1.0], previous: [0.0; 4], contact: [1.0; 4],
                previous_contact: [0.0; 4], material: [0.0, 0.5, 1.0, 0.0], live: Default::default(),
            };
            let dabs = vec![dab; 20];
            let groups = stamp_wet_strip_groups(&knife, &dabs, [512, 64]);
            let lens: Vec<usize> = groups.iter().map(|g| g.len()).collect();
            assert_eq!(lens, vec![1, 1, 1, 6, 6, 5]);

            let wide_groups = stamp_wet_strip_groups(&wide, &dabs[..5], [512, 64]);
            assert!(wide_groups.iter().all(|g| g.len() == 1));

            let mut mix_one = brush_style(layer_core::DefaultBrushPreset::HogFlat, Some(0.01), 1, true);
            mix_one.grain = None;
            mix_one.second_brush = None;
            assert_eq!(
                stamp_wet_strip_groups(&mix_one, &dabs, [512, 64]).len(),
                stamp_wet_groups(&mix_one, &dabs, [512, 64], 0).len(),
            );
        }

        #[test]
        fn mix_as_one_wet_groups_cap_empty_ink_plots_and_fallback_box_budget() {
            let mut mask = vec![0u8; 64 * 64];
            for y in 28..36 {
                for x in 28..36 {
                    mask[y * 64 + x] = 255;
                }
            }
            let bounds = [TipBounds::of_bytes(&mask, 64, 64)];
            let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
            brush.tip = BrushTip::Mask(layer_core::AssetId::from("test:central-8x8"));
            brush.diameter = 64.0;
            brush.flow = 0.8;
            brush.opacity = 1.0;
            brush.hardness = 1.0;
            brush.grain = None;
            brush.second_brush = None;
            brush.rendering.accumulation = layer_core::BrushAccumulation::Flow;
            brush.rendering.blend_mode = layer_core::BrushBlendMode::Normal;
            brush.rendering.anti_aliasing = true;
            brush.rendering.wet_edge = 0.0;
            brush.wet_mix = layer_core::BrushWetMix {
                charge: 0.25,
                dilution: 0.5,
                pull: 0.9,
                mix_as_one: true,
                ..Default::default()
            };
            let mut style = DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
            style.paper = None;
            style.tip_bounds = std::sync::Arc::from(bounds.as_slice());
            assert!(stamp_mix_as_one_batchable(&style));

            let make = |x: f32, y: f32, radius: f32, dist: f32| Dab {
                center: Point { x, y },
                radii: [radius, radius],
                rotation: [1.0, 0.0],
                motion: [0.0, 1.0],
                texture_sign: [1.0, 1.0],
                hardness: 1.0,
                flow: 0.8,
                dilution: 0.5,
                color_rgba_linear: [0.05, 0.2, 0.9, 1.0],
                previous: [0.0; 4],
                contact: [1.0, 0.0, dist, 1.0],
                previous_contact: [0.0; 4],
                material: [0.0, 0.9, 0.25, 0.0],
                live: Default::default(),
            };
            let dabs_33: Vec<Dab> = (-8..=24).enumerate().map(|(i, y)| make(64.0, y as f32, 32.0, i as f32 / 64.0)).collect();
            assert!(stamp_dab_pixel_bounds_for_style(&dabs_33[0], &style, [128, 128], 0).is_none());
            assert!(stamp_dab_pixel_bounds_for_style(&dabs_33[1], &style, [128, 128], 0).is_none());
            assert!(stamp_dab_pixel_bounds_for_style(&dabs_33[2], &style, [128, 128], 0).is_some());

            let dabs_2 = [make(64.0, -8.0, 32.0, 0.0), make(64.0, 56.0, 32.0, 1.0)];
            let huge_single = [make(64.0, -14.0, 64.0, 0.0)];
            assert!(stamp_dab_pixel_bounds_for_style(&huge_single[0], &style, [256, 256], 0).is_none());

            let mut errs = Vec::new();
            let mut verify = |label: &str, dabs: &[Dab], extent: [u32; 2]| -> Vec<usize> {
                let groups = stamp_wet_groups(&style, dabs, extent, 0);
                let total: usize = groups.iter().map(|g| g.len()).sum();
                assert_eq!(total, dabs.len(), "{label}: groups must cover every dab");
                for (gi, g) in groups.iter().enumerate() {
                    let admitted: Vec<Dab> = g.iter().copied().filter_map(|d| stamp_wet_valid_dab(&style, d, extent)).collect();
                    if admitted.len() > MAX_WET_STAMP_PLOTS {
                        errs.push(format!("{label}: group {gi} admitted {} plots (> {MAX_WET_STAMP_PLOTS})", admitted.len()));
                    }
                    let mut ubox: Option<PixelBox> = None;
                    let mut s_min = u32::MAX;
                    for d in &admitted {
                        let b = stamp_dab_pixel_bounds_for_style(d, &style, extent, 0)
                            .or_else(|| stamp_dab_full_pixel_bounds(d, &style, extent, 0))
                            .unwrap();
                        ubox = Some(ubox.map_or(b, |u| (u.0.min(b.0), u.1.min(b.1), u.2.max(b.2), u.3.max(b.3))));
                        s_min = s_min.min(stamp_mix_as_one_step(&style, d, extent));
                    }
                    if let Some(u) = ubox {
                        let sites = mix_one_box_samples(u, s_min);
                        if sites > MIX_ONE_BATCH_BUDGET {
                            errs.push(format!("{label}: group {gi} walk sites {sites} exceed {MIX_ONE_BATCH_BUDGET} (box={u:?}, s_min={s_min})"));
                        }
                    }
                }
                groups.iter().map(|g| g.len()).collect()
            };
            let lens_33 = verify("33_dabs_y_-8_to_24", &dabs_33, [128, 128]);
            let lens_2 = verify("2_dabs_y_-8_and_56", &dabs_2, [128, 128]);
            let lens_single = verify("single_large_fallback_box", &huge_single, [256, 256]);
            assert!(errs.is_empty(), "wet group invariant failures:\n{}", errs.join("\n"));
            assert!(lens_33.len() >= 2, "33 valid plots must split before plot 33: {lens_33:?}");
            assert_eq!(lens_2, vec![1, 1], "fallback box union 66x63=4158 must split: {lens_2:?}");
            assert_eq!(lens_single, vec![1], "single large fallback dab must stay intact with larger step");
        }

        #[test]
        fn stamp_touched_pages_box_matches_slot_union_across_edges_pads_second_and_offsets() {
            fn old_extend(
                pages: &mut std::collections::BTreeSet<[u32; 2]>,
                style: &DabStyle,
                dabs: &[Dab],
                extent: [u32; 2],
                pad: u32,
                is_mask: bool,
            ) {
                let sx_max = extent[0].div_ceil(STAMP_SLOT_SIDE);
                let sy_max = extent[1].div_ceil(STAMP_SLOT_SIDE);
                let tile = layer_core::raster::TILE_SIZE;
                let normal_second = stamp_second_field(style, is_mask)
                    .filter(|s| s.join.paints_outside_main())
                    .map(|s| stamp_second_style(style, s));
                let mut record = |dab_style: &DabStyle, raw_dab: Dab, dab_pad: u32| {
                    let dab = stamp_hairline(raw_dab, dab_style, 0);
                    if !stamp_dab_is_fed(dab_style.rendering.accumulation, &dab) {
                        return;
                    }
                    if let Some((min_x, min_y, max_x, max_y)) = stamp_dab_pixel_bounds_for_style(&dab, dab_style, extent, 0) {
                        let sx0 = min_x.saturating_sub(dab_pad) / STAMP_SLOT_SIDE;
                        let sy0 = min_y.saturating_sub(dab_pad) / STAMP_SLOT_SIDE;
                        let sx1 = max_x.saturating_add(dab_pad).min(extent[0]).div_ceil(STAMP_SLOT_SIDE).min(sx_max);
                        let sy1 = max_y.saturating_add(dab_pad).min(extent[1]).div_ceil(STAMP_SLOT_SIDE).min(sy_max);
                        for sy in sy0..sy1 {
                            for sx in sx0..sx1 {
                                let smin_x = sx * STAMP_SLOT_SIDE;
                                let smin_y = sy * STAMP_SLOT_SIDE;
                                if smin_x >= extent[0] || smin_y >= extent[1] {
                                    continue;
                                }
                                let smax_x = (smin_x + STAMP_SLOT_SIDE).min(extent[0]);
                                let smax_y = (smin_y + STAMP_SLOT_SIDE).min(extent[1]);
                                let ex0 = smin_x.saturating_sub(dab_pad);
                                let ey0 = smin_y.saturating_sub(dab_pad);
                                let ex1 = smax_x.saturating_add(dab_pad).min(extent[0]);
                                let ey1 = smax_y.saturating_add(dab_pad).min(extent[1]);
                                for py in (ey0 / tile)..ey1.div_ceil(tile) {
                                    for px in (ex0 / tile)..ex1.div_ceil(tile) {
                                        pages.insert([px, py]);
                                    }
                                }
                            }
                        }
                    }
                };
                for &raw_dab in dabs {
                    if raw_dab.is_second_tip() {
                        if let Some(second_style) = normal_second.as_ref() {
                            record(second_style, stamp_second_hit(&raw_dab), 0);
                        }
                    } else {
                        record(style, raw_dab, pad);
                    }
                }
            }

            let make_dab = |x: f32, y: f32, r: f32, flow: f32, second: bool| Dab {
                center: Point { x, y },
                radii: [r, r],
                rotation: [1.0, 0.0],
                motion: [1.0, 0.0],
                texture_sign: [1.0, 1.0],
                hardness: 0.8,
                flow,
                dilution: 0.0,
                color_rgba_linear: [0.3, 0.5, 0.7, 1.0],
                previous: [0.0; 4],
                contact: [if second { -1.0 } else { 1.0 }, 0.0, 0.0, 0.0],
                previous_contact: [0.0; 4],
                material: [0.0, 0.5, 1.0, 0.0],
                live: Default::default(),
            };

            let base_brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
            let base_style = DabStyle::for_brush(&base_brush, layer_core::StrokeTool::Brush);
            let mut off_center_style = base_style.clone();
            off_center_style.tip_bounds = std::sync::Arc::from([TipBounds::of_bytes(&{
                let mut m = vec![0u8; 64 * 64];
                for y in 40..60 {
                    for x in 40..60 {
                        m[y * 64 + x] = 255;
                    }
                }
                m
            }, 64, 64)]);
            let mut second_brush = base_brush.clone();
            second_brush.second_brush = Some(layer_core::BrushSecond {
                strength: 1.0,
                join: layer_core::SecondBrushJoin::Normal,
                ..Default::default()
            });
            let second_style = DabStyle::for_brush(&second_brush, layer_core::StrokeTool::Brush);

            let cases = [
                (&base_style, [63, 63], 0, false, vec![make_dab(0.0, 0.0, 1.0, 1.0, false), make_dab(62.5, 62.5, 2.0, 1.0, false)]),
                (&base_style, [64, 64], 4, false, vec![make_dab(63.0, 63.0, 1.0, 1.0, false)]),
                (&base_style, [255, 255], 4, false, vec![make_dab(190.0, 250.0, 10.0, 1.0, false)]),
                (&base_style, [256, 256], 0, false, vec![make_dab(255.0, 255.0, 2.0, 1.0, false)]),
                (&base_style, [257, 259], 0, false, vec![make_dab(255.5, 256.5, 2.0, 1.0, false), make_dab(10.0, 10.0, 5.0, 0.0, false)]),
                (&base_style, [257, 259], 4, false, vec![make_dab(256.0, 258.0, 1.0, 1.0, false), make_dab(64.0, 64.0, 1.0, 1.0, false)]),
                (&base_style, [1024, 512], 4, false, vec![make_dab(260.0, 260.0, 1.0, 1.0, false), make_dab(760.0, 10.0, 20.0, 1.0, false), make_dab(765.0, 25.0, 20.0, 1.0, false)]),
                (&off_center_style, [1024, 512], 4, false, vec![make_dab(256.0, 256.0, 30.0, 1.0, false), make_dab(500.0, 128.0, 80.0, 1.0, false)]),
                (&second_style, [1024, 512], 4, false, vec![make_dab(200.0, 200.0, 30.0, 1.0, true), make_dab(600.0, 300.0, 50.0, 1.0, false)]),
                (&second_style, [1024, 512], 4, true, vec![make_dab(200.0, 200.0, 30.0, 1.0, true)]),
                (&base_style, [8192, 8192], 0, false, vec![make_dab(4096.0, 4096.0, 4000.0, 1.0, false)]),
            ];
            for (idx, (style, extent, pad, is_mask, dabs)) in cases.iter().enumerate() {
                let mut expected = std::collections::BTreeSet::new();
                let mut actual = std::collections::BTreeSet::new();
                old_extend(&mut expected, style, dabs, *extent, *pad, *is_mask);
                extend_stamp_touched_pages(&mut actual, style, dabs, *extent, *pad, *is_mask);
                assert_eq!(actual, expected, "case {idx} extent={extent:?} pad={pad} is_mask={is_mask}");
            }
        }
    }

}
