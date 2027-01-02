//! Deterministic brush dynamics compiled into renderer-ready dabs.
//!
//! The sequential, low-volume work stays here on the CPU: input-derived
//! sensors, curve evaluation, swept-path simplification, stamp resampling, and
//! deterministic variation. Render backends receive only resolved, fixed-size dab geometry.

use layer_core::color::RgbSpace;
use layer_core::{
    BrushMapping, BrushRule, BrushSensor, BrushSnapshot, BrushTarget, BrushTipOrder, MAX_BRUSH_DIAMETER,
    MAX_BRUSH_MAPPINGS, MAX_BRUSH_SCATTER_DIAMETERS, Point, Rect, RuleSum, Stroke, StrokeId, StrokeInk, StrokePoint,
};
use layer_render::{Dab, DabPreview};
use std::{
    collections::VecDeque,
    sync::Arc,
};

mod smoothing;
pub mod ordered_filter;
mod ordered_taper;
mod completion;
mod corners;
mod taper;
#[cfg(test)]
mod corners_tests;
#[cfg(test)]
mod rest_tests;
#[cfg(test)]
mod taper_tests;
pub(crate) use smoothing::{CurveModel, FieldTime, PositionField, CurvePreview};
#[cfg(test)]
pub(crate) use smoothing::pen_up_settlement_micros;
pub use corners::can_sharpen;
pub(crate) use corners::is_corner_dab;
pub(crate) use corners::sharpens;
pub use taper::{can_taper, shows_stroke_tail};
pub(crate) use taper::{landing_preview, scatters_clear_for_tip, scatters_clear_of_line, tapers, HeldStroke, Release};
use taper::{ContactRecord, TaperPlan, Transfer};

const WEAKEST_CONTACT_LIFT: f32 = 0.25;
const SPEED_FILTER_SECONDS: f32 = 0.015;
const HOVER_NOISE_RADIUS_PX: f32 = 3.5;
const HOVER_HEADING_SMOOTH_PX: f32 = 8.0;
const HOVER_HEADING_JUMP_PX: f32 = 160.0;
const MIN_DAB_DISTANCE: f32 = 0.25;
const MIX_AS_ONE_MIN_DAB_DISTANCE: f32 = 1.0;
const REST_DISTANCE_PX: f32 = 3.;
const LANDING_TIP_FRACTION: f32 = 0.125;
const REST_WINDOW_MICROS: u32 = 100_000;
const REST_PRESSURE_STEP: f32 = 0.05;
const MAX_DABS_PER_SEGMENT: usize = 65_536;
/// Power applied to the smooth endpoint-correction envelope.
const CORRECTION_EASING: f32 = 1.5;

#[derive(Clone, Copy, Debug)]
struct Rest {
    pose: DynamicPoint,
    tap_pressure: Option<f32>,
}

#[derive(Clone, Copy, Debug)]
struct SprayRest {
    anchor: Point, start_sample: u32, start_micros: u32, latest: StrokePoint, emitted: u32,
    ink: Option<StrokeInk>,
}

#[derive(Clone, Debug)]
struct Anchor {
    pose: DynamicPoint,
    variant: u32,
    landing: Option<Arc<CurveModel>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct DynamicPoint {
    point: StrokePoint,
    response_lanes: [f32; 5],
    speed: f32,
    direction_turns: f32,
    direction_unwrapped: f32,
    stroke_distance: f32,
    stroke_diameters: f32,
    base_ink: Option<StrokeInk>,
}

fn project_ink(ink: StrokeInk, second: bool) -> StrokeInk {
    StrokeInk { tip: if second { ink.linked } else { ink.tip }, linked: Default::default(), ..ink }
}

#[derive(Clone, Copy, Debug, Default)]
struct InkCursor { next: usize, current: Option<StrokeInk>, moved: bool }
impl InkCursor {
    fn advance(&mut self, index: usize, changes: &[(u32, StrokeInk)], (down, down_tip): (StrokeInk, [f32; 7]), space: RgbSpace, second: bool) {
        if changes.is_empty() { return; }
        let target = index.min(u32::MAX as usize) as u32;
        while self.next < changes.len() && changes[self.next].0 <= target { self.next += 1; }
        if self.next == 0 { return; }
        let end = if changes[self.next - 1].0 == target { self.next - 1 } else { self.next };
        if let Some(&(_, end_raw)) = changes.get(end) {
            self.moved |= end_raw != end.checked_sub(1).map_or(down, |i| changes[i].1);
        }
        let next = if self.next >= changes.len() { project_ink(changes[changes.len() - 1].1, second) }
            else {
                let ((a_idx, a_raw), (b_idx, b_raw)) = (changes[self.next - 1], changes[self.next]);
                let (a_ink, b_ink) = (project_ink(a_raw, second), project_ink(b_raw, second));
                if target == a_idx || a_ink == b_ink { a_ink }
                else { a_ink.lerp(b_ink, (target - a_idx) as f32 / (b_idx - a_idx) as f32, space, down_tip) }
            };
        if self.current.is_some() || next != down {
            self.current = Some(next);
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct ChildInk {
    join: layer_core::SecondBrushJoin, own_flow: f32, main_flow: Option<f32>, main_down: StrokeInk,
    size_ratio: f64, size_offset: f64, main_size: Option<f64>, own_bounds: (f32, f32),
}

#[derive(Clone, Copy, Debug, Default)]
struct Registers {
    diameter: f32,
    opacity: f32,
    flow: f32,
    hardness: f32,
    spacing: f32,
    aspect: f32,
    rotation: f32,
    steady_rotation: f32,
    scatter_along: f32,
    scatter_across: f32,
    hue: f32,
    saturation: f32,
    lightness: f32,
    secondary_color: f32,
    grain_depth: f32,
    grain_fill_gaps: f32,
    grain_interior_streaks: f32,
    grain_edge_softness: f32,
    grain_texture_width: f32,
    pull: f32,
    deposit: f32,
    dilution: f32,
    deform_strength: f32,
    count: f32,
    shift: [f32; 2],
    scatter_path: [f32; 2],
}

#[derive(Clone, Copy, Debug)]
struct EvaluatedGrain {
    follows_stroke: bool, contact: bool, moving_contact: bool,
    path_direction: f32, stroke_width: f32, load: f32, interior_streaks: f32, edge_softness: f32,
}

#[derive(Clone, Copy, Debug)]
struct EvaluatedDab {
    dab: Dab,
    pose: DynamicPoint,
    variant: u32,
    index: u32,
    spacing: f32,
    direction_radians: f32,
    base_angle: f32,
    grain_meta: [f32; 2],
    grain_frame: Option<EvaluatedGrain>,
    roundness: f32,
    tilt_fade: [f32; 2],
    taper: Option<ordered_taper::TaperHit>,
    values: Registers,
}

#[derive(Clone, Copy, Debug, Default)]
struct Evaluation {
    last: Option<DynamicPoint>,
    edge_normal: [f32; 2],
    first_roll: Option<f32>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TipGeometry {
    pub(crate) diameter: f32,
    pub(crate) roundness: f32,
    pub(crate) radii: [f32; 2],
    pub(crate) offset: [f32; 2],
    taper: Option<ordered_taper::TaperHit>,
}

#[derive(Clone, Debug)]
enum InputPipeline { Causal(smoothing::PositionSmoother), Ordered(Arc<ordered_filter::OrderedInputPipeline>) }
impl Default for InputPipeline { fn default() -> Self { Self::Causal(smoothing::PositionSmoother::default()) } }
impl InputPipeline {
    fn causal(&self) -> Option<&smoothing::PositionSmoother> { match self { Self::Causal(s) => Some(s), Self::Ordered(_) => None } }
    fn causal_mut(&mut self) -> Option<&mut smoothing::PositionSmoother> { match self { Self::Causal(s) => Some(s), Self::Ordered(_) => None } }
}

#[derive(Clone, Debug)]
struct FirstGroup {
    dabs: Arc<[Dab]>,
    rest: f32,
    eff: f32,
}

#[derive(Clone, Debug, Default)]
struct OrderedPath {
    ctx: Option<layer_core::OrderedStrokeContext>,
    prev: Option<DynamicPoint>,
    next: Option<DynamicPoint>,
    heading_vec: [f32; 2],
    heading_rad: Option<f32>,
    chord: [f32; 2],
    pending_gap: Option<f32>,
    gap_index: u32,
    credit: Option<f64>, gap_mult: Option<f32>, last_gap: f32,
    first_group: Option<FirstGroup>,
    moved: bool,
    emitted_copies: usize,
    grain_read: [f32; 2],
    grain_prev: [f32; 2],
    taper: Option<Box<ordered_taper::OrderedTaper>>,
    ink: Vec<(u32, StrokeInk)>, source_index: usize, last_source: f32,
    rest_depart_ink: Option<Option<StrokeInk>>, rest_depart_silent: bool, chord_depart_silent: bool,
}

impl OrderedPath {
    fn ink_at(&self, source: f32, (down, down_tip): (StrokeInk, [f32; 7]), space: RgbSpace) -> Option<StrokeInk> {
        let &(first_i, first_v) = self.ink.first()?;
        if source <= first_i as f32 { return (first_v != down).then_some(first_v); }
        let pos = self.ink.partition_point(|&(idx, _)| (idx as f32) <= source);
        let (ai, av) = self.ink[pos - 1];
        Some(match self.ink.get(pos) {
            Some(&(bi, bv)) if ai as f32 != source && av != bv => av.lerp(bv, ((source - ai as f32) / (bi - ai) as f32).clamp(0.0, 1.0), space, down_tip),
            _ => av,
        })
    }
    fn has_silent_in(&self, after: f32, through: f32, check: impl Fn(StrokeInk) -> bool) -> bool {
        if self.ink.is_empty() || through <= after { return false; }
        let start = self.ink.partition_point(|&(idx, _)| (idx as f32) <= after);
        self.ink[start..].iter().take_while(|&&(idx, _)| (idx as f32) < through).any(|&(_, ink)| check(ink))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct HoverHeading {
    anchor: Option<Point>,
    heading: Option<[f32; 2]>,
    fresh: bool,
    epoch: u64,
}

impl HoverHeading {
    fn advance(&mut self, surface_position: Point) -> Option<[f32; 2]> {
        let Some(anchor) = self.anchor else {
            self.anchor = Some(surface_position);
            self.fresh = true;
            return self.heading;
        };
        let (dx, dy) = (surface_position.x - anchor.x, surface_position.y - anchor.y);
        let dist = dx.hypot(dy);
        if !dist.is_finite() || dist >= HOVER_HEADING_JUMP_PX {
            self.anchor = Some(surface_position);
            self.fresh = true;
            return self.heading;
        }
        if dist <= HOVER_NOISE_RADIUS_PX {
            return self.heading;
        }
        self.anchor = Some(surface_position);
        let target = dy.atan2(dx);
        let angle = if self.fresh {
            self.fresh = false;
            target
        } else if let Some([hx, hy]) = self.heading {
            let current = hy.atan2(hx);
            let delta = (target - current + std::f32::consts::PI)
                .rem_euclid(std::f32::consts::TAU)
                - std::f32::consts::PI;
            let alpha = 1.0 - (-dist / HOVER_HEADING_SMOOTH_PX).exp();
            current + delta * alpha
        } else {
            target
        };
        let vec = [angle.cos(), angle.sin()];
        self.heading = Some(vec);
        Some(vec)
    }
}

#[derive(Clone, Copy, Debug)]
struct LiquifyTerminal {
    pose: DynamicPoint,
    dab: Dab,
    variant: u32,
    index: u32,
}

#[derive(Clone, Debug)]
struct SecondGenerator {
    brush: BrushSnapshot,
    join: layer_core::SecondBrushJoin,
    generator: Box<DabGenerator>,
    parent_pigment: Option<Arc<StrokePigment>>,
    staged_taper: Vec<Dab>,
    scratch: Vec<Dab>,
}

/// Stateful emitter for one stroke. Reset it with the committed stroke ID so
/// live rendering and transient stroke correction produce the same variation.
/// Colors are straight linear document RGB; HSL dynamics use its encoded RGB.
#[derive(Clone, Debug)]
pub struct DabGenerator {
    space: RgbSpace,
    last: Option<DynamicPoint>,
    stabilized_input: Option<StrokePoint>,
    stabilized_ink: Option<StrokeInk>,
    sample_ink: Option<StrokeInk>,
    ink_cursor: InkCursor,
    uniform_changing: bool,
    liquify_edited: bool,
    liquify_terminal: Option<LiquifyTerminal>,
    color_shift: Option<[Option<ColorSlotShift>; 2]>, child_ink: Option<ChildInk>, pending_run_start: bool, size_changed: bool, consumed_wide_placement: bool, down_tip: [f32; 7],
    last_spacing_gap: f32, last_spacing_factor: f32, last_size_scale: f32, spacing_credit: Option<f64>,
    input: InputPipeline,
    path: OrderedPath,
    barrel_twist: bool,
    hover_heading: HoverHeading,
    dry_completion: Option<completion::Path>,
    corners: Option<corners::Corners>,
    corner_points: Vec<corners::CornerPoint>,
    preview_flat: Option<(usize, Vec<bool>)>,
    rest: Option<Rest>,
    anchor: Option<Anchor>,
    rest_history: Arc<VecDeque<StrokePoint>>,
    distance_until_next: f32,
    filtered_speed: f32,
    speed_known: bool,
    caches_ready: bool,
    contact_link: ContactLink,
    rng: u32,
    stroke_seed: u32,
    dab_index: u32,
    initial_direction: Option<f32>,
    held_imprint: Option<DynamicPoint>,
    landing: Option<(Point, f32)>,
    landing_radius: Option<f32>,
    last_image: Option<u32>,
    images_turned: bool,
    second: Option<Box<SecondGenerator>>,
    second_hits: Vec<Dab>,
    evaluation: Evaluation,
    last_contact: Option<Dab>,
    spray_rest: Option<SprayRest>,
    spray_sample: u32,
    timed_entries: Option<Arc<[layer_core::TimedInkChange]>>,
    timed_cursor: usize,
    pending_held_ink: Option<StrokeInk>,
    recorded_timed: Vec<layer_core::TimedInkChange>,
    taper: Option<TaperPlan>,
    records: Vec<ContactRecord>,
    interval_peak: f32,
    prefix_peak: f32,
    dab_budget: Option<usize>,
    budget_emitted: usize,
    budget_exceeded: bool,
    allow_tip_colors: bool,
    steady: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct LiftPreview {
    generator: DabGenerator,
    dabs: Vec<Dab>,
    accepted: usize,
}

impl LiftPreview {
    pub(crate) fn frozen(&self) -> bool {
        self.generator.frozen()
    }
}

pub(crate) fn has_completions(brush: &BrushSnapshot) -> bool {
    brush.contact.is_some_and(|c| c.dry.is_some())
}

fn freezes_end(previous: Option<u32>, now: u32, brush: &BrushSnapshot) -> bool {
    has_completions(brush)
        && previous.is_some_and(|previous| now.saturating_sub(previous) >= REST_WINDOW_MICROS)
}

pub(crate) fn can_paint(brush: &BrushSnapshot) -> bool {
    match brush.execution {
        layer_core::BrushExecution::Liquify => brush.deform.strength > 0.,
        layer_core::BrushExecution::Dry if brush.shape.amplitude_law == layer_core::AmplitudeLaw::OneSided => {
            brush.dry_style_opacity() > 0.
        }
        _ if brush.shape.amplitude_law == layer_core::AmplitudeLaw::OneSided => brush.resolved_opacity() > 0.,
        _ => brush.flow > 0. && brush.resolved_opacity() > 0.,
    }
}

pub(crate) fn can_paint_dry_live(brush: &BrushSnapshot) -> bool {
    can_paint(brush)
        || brush.execution == layer_core::BrushExecution::Liquify
        || (brush.execution == layer_core::BrushExecution::Dry
            && (brush.contact.is_some() && brush.resolved_opacity() > 0.
                || brush.is_stamp() && brush.transport.is_none() && brush.dry_style_opacity() > 0.))
        || (brush.execution.retouches() && brush.contact.is_some() && brush.resolved_opacity() > 0.)
        || (brush.execution == layer_core::BrushExecution::Smudge && brush.resolved_opacity() > 0.)
}
fn is_uniform_dry(brush: &BrushSnapshot) -> bool {
    (brush.execution == layer_core::BrushExecution::Dry || brush.execution.retouches())
        && brush.contact.is_some_and(|c| c.dry.is_none())
        && brush.rendering.accumulation == layer_core::BrushAccumulation::Uniform
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct ColorSlotShift { orig_last: [f32; 3], requested: [f32; 3], delta: [f64; 3] }

fn to_oklab(space: RgbSpace, rgba: [f32; 4]) -> [f64; 3] {
    layer_core::color::oklab::to_lab(layer_core::color::rgb::apply(
        space.linear_transform(RgbSpace::Srgb), [rgba[0], rgba[1], rgba[2]].map(f64::from),
    ))
}

impl ColorSlotShift {
    pub(crate) fn new(space: RgbSpace, orig_last: [f32; 4], requested: [f32; 4]) -> Self {
        let (a, b) = (to_oklab(space, orig_last), to_oklab(space, requested));
        Self {
            orig_last: [orig_last[0], orig_last[1], orig_last[2]],
            requested: [requested[0], requested[1], requested[2]],
            delta: [b[0] - a[0], b[1] - a[1], b[2] - a[2]],
        }
    }
    pub(crate) fn apply(self, space: RgbSpace, rgba: [f32; 4]) -> [f32; 4] {
        if rgba[..3] == self.orig_last { return [self.requested[0], self.requested[1], self.requested[2], rgba[3]]; }
        let lab = to_oklab(space, rgba);
        let lin = layer_core::color::rgb::apply(
            RgbSpace::Srgb.linear_transform(space),
            layer_core::color::oklab::from_lab([lab[0] + self.delta[0], lab[1] + self.delta[1], lab[2] + self.delta[2]]),
        );
        [lin[0] as f32, lin[1] as f32, lin[2] as f32, rgba[3]]
    }
}

fn pose_ink(pose: DynamicPoint, brush: &BrushSnapshot) -> StrokeInk { pose.base_ink.unwrap_or_else(|| StrokeInk::from_brush(brush)) }
fn pose_flow(pose: DynamicPoint, brush: &BrushSnapshot) -> f32 { pose.base_ink.map_or(brush.flow, |ink| ink.flow).clamp(0., 1.) }
fn liquify_deform_base(pose: DynamicPoint, brush: &BrushSnapshot) -> f32 { pose.base_ink.map_or(brush.deform.strength, |ink| ink.flow).clamp(0., 1.) }
fn pose_diameter(pose: DynamicPoint, brush: &BrushSnapshot) -> f32 { pose.base_ink.map_or_else(|| brush.resolved_diameter(), |ink| ink.diameter) }
fn colors_equal(a: StrokeInk, b: StrokeInk, brush: &BrushSnapshot) -> bool {
    a.color == b.color && (!brush.follows_live_secondary() || a.secondary == b.secondary)
}
fn rgba_delta_255(space: RgbSpace, a: [f32; 4], b: [f32; 4]) -> f64 {
    if a == b { return 0.0; }
    let rgb = (0..3).fold((f64::from(b[3]) - f64::from(a[3])).abs(), |m, c| {
        m.max((space.encode(f64::from(b[c])) - space.encode(f64::from(a[c]))).abs())
    });
    rgb * 255.0
}
fn ink_color_delta_255(space: RgbSpace, a: StrokeInk, b: StrokeInk, brush: &BrushSnapshot) -> f64 {
    let p = rgba_delta_255(space, a.color, b.color);
    if brush.follows_live_secondary() { p.max(rgba_delta_255(space, a.secondary, b.secondary)) } else { p }
}

pub(crate) fn is_swept_contact(brush: &BrushSnapshot) -> bool {
    brush.contact.is_some() && brush.execution != layer_core::BrushExecution::Watercolor
}

pub fn supports_timed_emission(brush: &BrushSnapshot) -> bool {
    brush.is_stamp()
        || (brush.execution == layer_core::BrushExecution::Liquify
            && brush.deform.mode != layer_core::LiquifyMode::Push)
}

pub fn supports_tip_variation(brush: &BrushSnapshot) -> bool {
    matches!(
        brush.execution,
        layer_core::BrushExecution::Dry | layer_core::BrushExecution::Watercolor
    ) && brush.contact.is_none_or(|c| c.dry.is_none())
}

fn liquify_skipped(dab: Dab, brush: &BrushSnapshot) -> bool {
    brush.execution == layer_core::BrushExecution::Liquify && (dab.material[3] <= 0. || match brush.deform.mode {
        layer_core::LiquifyMode::Push => dab.motion == [0.; 2],
        layer_core::LiquifyMode::Edge => dab.previous_contact[2..] == [0.; 2],
        layer_core::LiquifyMode::Crystals => 12. * brush.deform.distortion * dab.material[3] < 0.5,
        _ => false,
    })
}

impl Default for DabGenerator {
    fn default() -> Self {
        Self {
            space: RgbSpace::Srgb,
            last: None,
            stabilized_input: None,
            stabilized_ink: None,
            sample_ink: None,
            ink_cursor: InkCursor::default(), uniform_changing: false, liquify_edited: false, liquify_terminal: None, color_shift: None, child_ink: None,
            pending_run_start: false, size_changed: false, consumed_wide_placement: false, down_tip: [0.0; 7],
            last_spacing_gap: 0.0, last_spacing_factor: 0.0, last_size_scale: 1.0, spacing_credit: None,
            input: InputPipeline::default(),
            path: OrderedPath::default(),
            barrel_twist: false,
            hover_heading: HoverHeading::default(),
            dry_completion: Some(Default::default()),
            corners: None,
            corner_points: Vec::new(),
            preview_flat: None,
            rest: None,
            anchor: None,
            rest_history: Arc::default(),
            distance_until_next: 0.0,
            filtered_speed: 0.0,
            speed_known: false,
            caches_ready: false,
            contact_link: ContactLink::Pose,
            rng: 1,
            stroke_seed: 1,
            dab_index: 0,
            initial_direction: None,
            held_imprint: None,
            landing: None,
            landing_radius: None,
            last_image: None,
            images_turned: false,
            second: None,
            second_hits: Vec::new(),
            evaluation: Evaluation::default(),
            last_contact: None,
            spray_rest: None,
            spray_sample: 0,
            timed_entries: None,
            timed_cursor: 0,
            pending_held_ink: None,
            recorded_timed: Vec::new(),
            taper: None,
            records: Vec::new(),
            interval_peak: 0.,
            prefix_peak: 0.,
            dab_budget: None,
            budget_emitted: 0,
            budget_exceeded: false,
            allow_tip_colors: true,
            steady: false,
        }
    }
}

impl DabGenerator {
    pub fn new(space: RgbSpace) -> Self {
        Self {
            space,
            ..Self::default()
        }
    }

    pub(crate) fn set_space(&mut self, space: RgbSpace) {
        if self.space != space {
            *self = Self::new(space);
        }
    }
    pub(crate) fn set_dab_budget(&mut self, limit: Option<usize>) {
        self.dab_budget = limit;
        self.budget_emitted = 0;
        self.budget_exceeded = false;
        if let Some(second) = &mut self.second {
            second.generator.set_dab_budget(limit);
        }
    }

    pub(crate) fn budget_exceeded(&self) -> bool {
        self.budget_exceeded || self.second.as_ref().is_some_and(|s| s.generator.budget_exceeded())
    }

    pub(crate) fn cursor_seed(&mut self, id: StrokeId, brush: &BrushSnapshot) {
        self.rng = mix_seed(brush.seed, id.0);
        self.stroke_seed = self.rng;
    }
    fn init_contact_caches(&mut self, brush: &BrushSnapshot) {
        self.contact_link = ContactLink::of(brush);
        self.caches_ready = true;
        self.down_tip = brush.down_tip();
        self.corners = sharpens(brush).then(corners::Corners::default);
        self.preview_flat = None;
    }

    #[cold]
    #[inline(never)]
    fn flush_pending_before_rest(&mut self, last: DynamicPoint, brush: &BrushSnapshot, output: &mut Vec<Dab>, damage: &mut Rect) {
        if self.evaluation.last.is_none_or(|s| last.stroke_distance > s.stroke_distance) {
            self.place_stamp(last, brush, output, damage);
        }
    }

    /// Resolve a cursor contact through the painting dynamics without advancing
    /// spacing, random state or committed input, with every draw per stamp at the
    /// middle of its range. Hover updates sensors only.
    pub fn cursor_contacts(&mut self, point: StrokePoint, brush: &BrushSnapshot) -> Vec<Dab> {
        self.cursor_contacts_with_heading(point, brush, None, None)
    }

    pub(crate) fn cursor_contacts_with_ink(&mut self, point: StrokePoint, brush: &BrushSnapshot, ink: Option<StrokeInk>) -> Vec<Dab> {
        self.cursor_contacts_with_heading(point, brush, None, ink)
    }

    pub(crate) fn sync_hover_epoch(&mut self, epoch: u64) {
        if self.hover_heading.epoch != epoch {
            self.reset();
            self.hover_heading.epoch = epoch;
        }
    }

    pub(crate) fn hover_cursor_contacts(
        &mut self,
        point: StrokePoint,
        brush: &BrushSnapshot,
        surface_position: Point,
        surface_to_document: [f32; 6],
    ) -> Vec<Dab> {
        let doc_heading = self.hover_heading.advance(surface_position).and_then(|[hx, hy]| {
            let [a, b, c, d, _, _] = surface_to_document;
            let dx = a.mul_add(hx, c * hy);
            let dy = b.mul_add(hx, d * hy);
            (dx.hypot(dy) > f32::EPSILON).then_some([dx, dy])
        });
        self.cursor_contacts_with_heading(point, brush, Some(doc_heading), None)
    }

    fn cursor_contacts_with_heading(
        &mut self,
        point: StrokePoint,
        brush: &BrushSnapshot,
        hover_heading: Option<Option<[f32; 2]>>,
        ink: Option<StrokeInk>,
    ) -> Vec<Dab> {
        self.init_contact_caches(brush);
        let lanes = if brush.curve_evaluator == layer_core::CurveEvaluator::NaturalTable {
            ordered_filter::eval_response_lanes(brush.natural_curves.as_deref(), point.pressure)
        } else { [point.pressure; 5] };
        let prev_initial = self.initial_direction;
        let mut current = self.characterize_lanes(point, lanes, ink, brush);
        if let Some(heading) = hover_heading {
            self.initial_direction = prev_initial;
            let (turns, unwrapped) = if let Some([hdx, hdy]) = heading {
                let turns = (hdy.atan2(hdx) / std::f32::consts::TAU).rem_euclid(1.0);
                let unwrapped = self.last.map_or(turns, |last| mix_angle_unwrapped(last.direction_unwrapped, turns, 1.0, 1.0));
                if self.initial_direction.is_none() {
                    self.initial_direction = Some(unwrapped);
                }
                (turns, unwrapped)
            } else if let Some(last) = self.last {
                (last.direction_turns, last.direction_unwrapped)
            } else {
                (0.0, 0.0)
            };
            current.direction_turns = turns;
            current.direction_unwrapped = unwrapped;
        }
        let mut preview = Self { steady: true, ..self.preview() };
        let evaluated = preview.evaluate(current, brush);
        let mut output = Vec::new();
        let mut damage = Rect::EMPTY;
        if brush.execution == layer_core::BrushExecution::Liquify || has_completions(brush) {
            output.push(evaluated.dab);
        } else {
            preview.emit_contacts(evaluated, None, brush, &mut output, &mut damage);
        }
        self.last = Some(current);
        output
    }
    pub fn reset(&mut self) {
        *self = Self::new(self.space);
    }

    pub fn reset_for_stroke(&mut self, stroke_id: StrokeId, brush: &BrushSnapshot) {
        self.reset_for_stroke_with_context(stroke_id, brush, layer_core::OrderedStrokeContext::for_view(true, brush.stabilization.input_scale, 1.0));
    }
    pub fn reset_for_stroke_with_context(&mut self, stroke_id: StrokeId, brush: &BrushSnapshot, ctx: layer_core::OrderedStrokeContext) {
        self.reset_for_stroke_part(stroke_id, brush, ctx, 0);
        let landing_radius = (brush.is_stamp() && holds_first_imprint(brush))
            .then(|| rest_radius(brush).min(brush.resolved_diameter() * LANDING_TIP_FRACTION));
        self.landing_radius = landing_radius;
        self.second = brush.active_second_brush().map(|second| {
            let resolved = second.resolved_brush(brush);
            let mut generator = Box::new(Self::new(self.space));
            let salt = if resolved.seed == brush.seed { SECOND_TIP_SEED } else { 0 };
            generator.reset_for_stroke_part(stroke_id, &resolved, ctx, salt);
            generator.child_ink = Some(ChildInk {
                join: second.join, own_flow: second.brush.flow, main_flow: second.main_flow,
                main_down: StrokeInk::from_brush(brush),
                size_ratio: second.size_ratio, size_offset: second.size_offset,
                main_size: second.main_size, own_bounds: second.brush.authored_size_range(),
            });
            generator.landing_radius = landing_radius;
            let parent_pigment = second.join.paints_outside_main()
                .then(|| Arc::new(prepare_stroke_pigment(self.space, self.stroke_seed, brush)));
            Box::new(SecondGenerator {
                brush: resolved, join: second.join, generator, parent_pigment,
                staged_taper: Vec::new(), scratch: Vec::new(),
            })
        });
    }

    fn reset_for_stroke_part(
        &mut self, stroke_id: StrokeId, brush: &BrushSnapshot, ctx: layer_core::OrderedStrokeContext, seed_salt: u32,
    ) {
        self.reset();
        self.rng = mix_seed(brush.seed ^ seed_salt, stroke_id.0);
        self.stroke_seed = self.rng;
        self.init_contact_caches(brush);
        if brush.stabilization.filter == layer_core::InputFilter::Ordered {
            self.path.ctx = Some(ctx);
            self.path.taper = ordered_taper::OrderedTaperPlan::from_brush(brush, ctx)
                .map(|p| Box::new(ordered_taper::OrderedTaper::new(p)));
            if brush.grain.as_ref().is_some_and(|g| g.offset_jitter
                && g.placement == layer_core::GrainPlacement::Moving) {
                self.path.grain_read = [0x2c1b_3c6d, 0x297a_2d39].map(|s| half_open_unit(hash32(self.stroke_seed ^ s)));
            }
            self.input = InputPipeline::Ordered(Arc::new(ordered_filter::OrderedInputPipeline::from_brush(brush, ctx)));
        }
    }

    pub fn stroke_color(&self, brush: &BrushSnapshot) -> [f32; 3] {
        self.second.as_ref().and_then(|s| s.parent_pigment.as_ref()).map_or_else(
            || stroke_color_from_seed(self.space, self.stroke_seed, brush),
            |p| p.color([brush.color_rgba_linear, brush.color_dynamics.secondary_color_rgba_linear]),
        )
    }

    pub fn stroke_color_for(space: RgbSpace, stroke_id: StrokeId, brush: &BrushSnapshot) -> [f32; 3] {
        stroke_color_from_seed(space, mix_seed(brush.seed, stroke_id.0), brush)
    }

    pub(crate) fn set_ordered_destep_until(&mut self, cut: u32) {
        if let Some(ctx) = &mut self.path.ctx { ctx.destep_until = cut; }
        if let InputPipeline::Ordered(o) = &mut self.input { Arc::make_mut(o).set_destep_until(cut); }
        if let Some(second) = &mut self.second { second.generator.set_ordered_destep_until(cut); }
    }
    pub(crate) fn is_ordered(&self) -> bool { self.path.ctx.is_some() }
    pub(crate) fn staged_from_micros(&self) -> Option<u32> {
        self.path.taper.as_ref()?.poses.front().map(|pending| pending.pose.point.elapsed_micros)
    }
    pub(crate) fn pen_up_settlement_micros(&self, brush: &BrushSnapshot, awaiting_sensor: bool) -> u32 {
        match self.input {
            InputPipeline::Causal(_) => smoothing::pen_up_settlement_micros(&brush.stabilization, awaiting_sensor),
            InputPipeline::Ordered(_) => if awaiting_sensor { 32_000 } else { 0 },
        }
    }
    fn preview_second_ordered(&mut self, pending: &[StrokePoint], pending_start: usize, ink_changes: &[(u32, StrokeInk)], predicted: &[StrokePoint]) {
        if let Some(second) = self.second.as_mut() {
            let (mut raw, mut scratch2) = (std::mem::take(&mut second.scratch), None);
            raw.clear();
            second.generator.preview_ordered(&mut scratch2, pending, pending_start, ink_changes, predicted, &second.brush, &mut raw);
            push_second_raw(self.space, self.color_shift, second, &mut raw, &mut self.second_hits);
            second.scratch = raw;
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn preview_ordered(
        &mut self,
        scratch: &mut Option<Box<ordered_filter::OrderedInputPipeline>>,
        pending: &[StrokePoint],
        pending_start: usize,
        ink_changes: &[(u32, StrokeInk)],
        predicted: &[StrokePoint],
        brush: &BrushSnapshot,
        output: &mut Vec<Dab>,
    ) {
        if !can_paint_dry_live(brush) {
            if self.has_live_second() { self.preview_second_ordered(pending, pending_start, ink_changes, predicted); }
            return;
        }
        let InputPipeline::Ordered(src) = std::mem::take(&mut self.input) else { return };
        let pipe = match scratch {
            Some(existing) => { existing.copy_from(&src); existing }
            None => scratch.insert(Box::new((*src).clone())),
        };
        drop(src);
        for (offset, &pt) in pending.iter().enumerate() {
            let index = pending_start + offset;
            self.advance_ink_self(index, ink_changes, brush);
            self.step_ordered(pipe, Some((pt, index as f32)), true, brush, output);
            self.track_spray_rest(pt, brush, Some(&[]), output);
        }
        let held_source = self.path.source_index as f32;
        for &pt in predicted {
            self.step_ordered(pipe, Some((pt, held_source)), true, brush, output);
            self.track_spray_rest(pt, brush, Some(&[]), output);
        }
        self.step_ordered(pipe, None, true, brush, output);
        if let Some(show_end) = self.path.taper.as_ref().map(|t| t.plan.animate_tip) {
            self.drain_ordered_taper(brush, show_end, false, false, output);
        }
        if let Some(fg) = self.path.first_group.take() {
            output.extend_from_slice(&fg.dabs);
        }
        self.flush_contact_self(brush, output);
        self.preview_second_ordered(pending, pending_start, ink_changes, predicted);
    }
    fn step_ordered(
        &mut self,
        pipe: &mut ordered_filter::OrderedInputPipeline,
        point: Option<(StrokePoint, f32)>,
        defer_first: bool,
        brush: &BrushSnapshot,
        output: &mut Vec<Dab>,
    ) -> Rect {
        if let Some((pt, _)) = point && let Some(taper) = self.path.taper.as_mut() {
            taper.raw.push(pt, taper.plan);
        }
        let mut damage = Rect::EMPTY;
        let destep = pipe.destep_active();
        let down = self.base_down_ink(brush);
        let split_rest = !self.path.ink.is_empty();
        pipe.step_with_source(point, split_rest, |s| {
            let pt = s.to_stroke_point();
            let src = s.source();
            let ink = self.path.ink_at(src, down, self.space);
            self.stabilized_input = Some(pt);
            let d = if brush.is_stamp() {
                self.feed_ordered(pt, s.response_lanes, s.dt_ms, destep, defer_first, src, ink, brush, output)
            } else {
                self.sample_ink = ink;
                let res = self.append_modeled_lanes(pt, s.response_lanes, brush, output);
                self.sample_ink = None;
                res
            };
            damage = damage.union(d);
        });
        if point.is_none() && brush.is_stamp() && let Some((c, end)) = self.last.zip(self.path.next.take()) {
            damage = damage.union(self.step_ordered_with_departure(c, end, None, false, brush, output));
        }
        damage
    }
    fn run_ordered(
        &mut self, point: Option<StrokePoint>, defer_first: bool, brush: &BrushSnapshot, output: &mut Vec<Dab>,
    ) -> Rect {
        let InputPipeline::Ordered(mut o) = std::mem::take(&mut self.input) else { unreachable!() };
        let src = self.path.source_index as f32;
        let mut damage = self.step_ordered(Arc::make_mut(&mut o), point.map(|pt| (pt, src)), defer_first, brush, output);
        self.input = InputPipeline::Ordered(o);
        if point.is_some() && self.path.taper.is_some() {
            damage = damage.union(self.drain_ordered_taper(brush, false, false, true, output));
        }
        damage
    }
    fn tip_geometry(
        &self, pose: DynamicPoint, v: &Registers, brush: &BrushSnapshot, chord: [f32; 2],
        taper: Option<ordered_taper::TaperQuery<'_>>,
    ) -> TipGeometry {
        query_tip_geometry(
            brush, self.ordered_context(), self.local_size_bounds(pose.base_ink, brush),
            self.local_diameter(pose.base_ink, brush), self.pose_aspect(pose, brush), (v.diameter, v.aspect), pose, chord, taper,
        )
    }
    fn ordered_step(
        &self, pose: DynamicPoint, brush: &BrushSnapshot, taper: Option<ordered_taper::TaperQuery<'_>>,
    ) -> f32 {
        let v = self.mapped_values(&self.rule_inputs(pose, brush, 0, self.dab_index), brush, None);
        let q = taper.filter(|t| t.plan.needs_rewalk());
        let g = self.tip_geometry(pose, &v, brush, self.path.chord, q);
        let (round, thin) = g.taper.map_or((g.roundness, 1.0), |t| (t.round_out, t.d));
        let legacy = brush.options.as_deref().is_some_and(|o| o.legacy_spacing_stride);
        layer_core::spacing_step_raw_px(
            brush.spacing, legacy, g.diameter, brush.tip == layer_core::BrushTip::AnalyticEllipse, round, thin,
        )
    }
    fn place_ordered_first(
        &mut self, curr: DynamicPoint, defer_first: bool, taper: Option<ordered_taper::TaperQuery<'_>>,
        brush: &BrushSnapshot, output: &mut Vec<Dab>,
    ) -> Rect {
        if self.landing_radius.is_some() { self.held_imprint = Some(curr); return Rect::EMPTY; }
        let mut damage = Rect::EMPTY;
        let eff = if brush.shape.follow_tilt > 0.5 && self.ordered_context().is_pen { 0.0 } else { brush.shape.follow_direction };
        if !defer_first {
            self.place_stamp_taper(curr, taper, brush, output, &mut damage);
            return damage;
        }
        let mut first = Vec::new();
        self.place_stamp_taper(curr, taper, brush, &mut first, &mut damage);
        if first.is_empty() { return damage; }
        if eff != 0.0 || first.len() > 1 {
            self.path.first_group = Some(FirstGroup { dabs: Arc::from(first), rest: resting_heading(eff, self.stroke_turn(brush)), eff });
            return Rect::EMPTY;
        }
        output.extend(first);
        damage
    }
    #[allow(clippy::too_many_arguments)]
    fn feed_ordered(
        &mut self, pt: StrokePoint, lanes: [f32; 5], dt_ms: Option<f64>, destep: bool,
        defer_first: bool, source: f32, ink: Option<StrokeInk>, brush: &BrushSnapshot, output: &mut Vec<Dab>,
    ) -> Rect {
        let ctx = self.ordered_context();
        let prev_source = self.path.last_source;
        self.path.last_source = source;
        let Some(c) = self.last else {
            if ink.is_some() && self.local_diameter(ink, brush) != brush.resolved_diameter() { self.size_changed = true; }
            let curr = dyn_pt(pt, lanes, 0.0, 0.0, 0.0, ink);
            self.last = Some(curr);
            if self.is_live_silent(curr.base_ink, brush) { self.pending_run_start = true; }
            if let Some(taper) = &mut self.path.taper {
                taper.poses.push_back(ordered_taper::PendingPose {
                    pose: curr, chord: [0.0; 2], heading_rad: None, initial_direction: None, first: true, run_start: false,
                });
                return Rect::EMPTY;
            }
            return self.place_ordered_first(curr, defer_first, None, brush, output);
        };
        let dipped = self.path.has_silent_in(prev_source, source, |v| self.is_live_silent(Some(v), brush));
        let q = layer_core::OrderedStrokeContext::positive_or_one(ctx.zoom / ctx.display_scale);
        let tail = self.path.next.unwrap_or(c);
        let px = (pt.position.x - tail.position().x).hypot(pt.position.y - tail.position().y);
        let speed = if ctx.steady { 0.0 } else {
            let f = dt_ms.filter(|&d| d > 0.0).map_or((60.0 / ctx.rate()) as f32, |d| (0.06 * d) as f32);
            let v = ((q * px / f - 25.0) / 100.0).clamp(0.0, 1.0).sqrt();
            let w = if self.speed_known { 3.0 / f } else { if px > 0.0 { self.speed_known = true; } 0.0 };
            self.filtered_speed = ((v + w * self.filtered_speed) / (1.0 + w)).clamp(0.0, 1.0);
            self.filtered_speed
        };
        if px <= 1e-4 {
            let silent = dipped || self.is_live_silent(ink, brush);
            if let Some(slot) = self.path.next.as_mut() {
                slot.point = StrokePoint { position: slot.position(), ..pt };
                (slot.response_lanes, slot.speed) = (lanes, speed);
                self.path.rest_depart_ink = Some(ink);
                self.path.rest_depart_silent |= silent;
            } else if let Some(slot) = self.last.as_mut() {
                slot.point = StrokePoint { position: slot.position(), ..pt };
                (slot.response_lanes, slot.speed, slot.base_ink) = (lanes, speed, ink);
                if silent { (self.pending_run_start, self.path.chord_depart_silent) = (true, true); }
            }
            return Rect::EMPTY;
        }
        let curr = dyn_pt(pt, lanes, speed, tail.stroke_distance + px, 0.0, ink);
        if ctx.plain_chords() {
            if dipped { (self.pending_run_start, self.path.chord_depart_silent) = (true, true); }
            return self.step_ordered_chord(c, curr, None, brush, output);
        }
        let Some(mut mid) = self.path.next.replace(curr) else {
            if dipped { (self.pending_run_start, self.path.chord_depart_silent) = (true, true); }
            return Rect::EMPTY;
        };
        if !destep {
            let d0 = (mid.position().x - c.position().x).hypot(mid.position().y - c.position().y);
            let w = ((4.0 - q * d0.max(px)) * 0.5).clamp(0.0, 1.0);
            mid.point.position.x += ((c.position().x + curr.position().x) * 0.25 - mid.position().x * 0.5) * w;
            mid.point.position.y += ((c.position().y + curr.position().y) * 0.25 - mid.position().y * 0.5) * w;
        }
        self.step_ordered_with_departure(c, mid, Some(curr), dipped, brush, output)
    }
    fn step_ordered_with_departure(
        &mut self, p1: DynamicPoint, p2: DynamicPoint, p3: Option<DynamicPoint>,
        dipped: bool, brush: &BrushSnapshot, output: &mut Vec<Dab>,
    ) -> Rect {
        let depart_ink = self.path.rest_depart_ink.take();
        let depart_silent = std::mem::take(&mut self.path.rest_depart_silent);
        let damage = self.step_ordered_chord(p1, p2, p3, brush, output);
        if let Some(depart) = depart_ink && let Some(last) = self.last.as_mut() { last.base_ink = depart; }
        if depart_silent || dipped { (self.pending_run_start, self.path.chord_depart_silent) = (true, true); }
        damage
    }
    fn step_ordered_chord(
        &mut self, mut p1: DynamicPoint, p2: DynamicPoint, p3: Option<DynamicPoint>,
        brush: &BrushSnapshot, output: &mut Vec<Dab>,
    ) -> Rect {
        let d_ref = brush.resolved_diameter();
        if self.local_diameter(p1.base_ink, brush) != d_ref || self.local_diameter(p2.base_ink, brush) != d_ref { self.size_changed = true; }
        if self.size_changed && p1.stroke_distance > 0.0 && p1.stroke_diameters == 0.0 { p1.stroke_diameters = p1.stroke_distance / d_ref; }
        let p0 = if p3.is_some() || !self.ordered_context().plain_chords() { self.path.prev } else { None };
        let depart_silent = std::mem::take(&mut self.path.chord_depart_silent);
        let Some(mut taper) = self.path.taper.take() else {
            let (end_pt, damage) = self.walk_ordered_chord(p0, p1, p2, p3, None, None, brush, output);
            (self.path.prev, self.last) = (Some(p1), Some(end_pt));
            return damage;
        };
        let cp = self.walk_checkpoint(taper.pose_end());
        let (end_distance, end_diameters) = if taper.raw.start_settled(taper.plan) && taper.start_walked {
            let mut poses = std::mem::take(&mut taper.poses);
            let query = taper.query(p2.stroke_distance, false);
            let (end_pt, _) = self.walk_ordered_chord(p0, p1, p2, p3, Some(query), Some(&mut poses), brush, output);
            taper.poses = poses;
            let d = end_pt.stroke_distance;
            if taper.plan.end_rewalks() {
                taper.push_chord(ordered_taper::RecordedChord { p0, p1, p2, p3, end_distance: d, cp, depart_silent });
            } else { taper.push_knot(d); }
            (d, end_pt.stroke_diameters)
        } else {
            let (d, sd) = chord_arc_length(self, p0, p1, p2, p3, brush);
            taper.push_chord(ordered_taper::RecordedChord { p0, p1, p2, p3, end_distance: d, cp, depart_silent });
            self.settle_taper_start(&mut taper, d, brush);
            (d, sd)
        };
        self.path.taper = Some(taper);
        (self.path.prev, self.last) = (Some(p1), Some(DynamicPoint { stroke_distance: end_distance, stroke_diameters: end_diameters, ..p2 }));
        Rect::EMPTY
    }
    fn walk_checkpoint(&self, pose_ordinal: usize) -> ordered_taper::WalkCheckpoint {
        ordered_taper::WalkCheckpoint {
            heading_vec: self.path.heading_vec, heading_rad: self.path.heading_rad,
            initial_direction: self.initial_direction, pending_gap: self.path.pending_gap,
            gap_index: self.path.gap_index, moved: self.path.moved, pose_ordinal,
            pending_start: self.pending_run_start,
            credit: self.path.credit, gap_mult: self.path.gap_mult, last_gap: self.path.last_gap,
        }
    }
    fn settle_taper_start(&mut self, taper: &mut ordered_taper::OrderedTaper, walked: f32, brush: &BrushSnapshot) {
        if !taper.start_walked && taper.raw.start_settled(taper.plan) {
            taper.start_walked = true;
            self.rewalk_taper_from(taper, 0, walked, false, brush);
            if !taper.plan.end_rewalks() { taper.chords.clear(); }
        }
    }
    fn flush_first_group(&mut self, dir: f32, brush: &BrushSnapshot, output: &mut Vec<Dab>, damage: &mut Rect) {
        let Some(fg) = self.path.first_group.take() else { return; };
        let (ds, dc) = (fg.eff * (dir - fg.rest)).sin_cos();
        let q = std::f32::consts::FRAC_PI_4 + self.stroke_turn(brush);
        let dg = brush.grain.as_ref().filter(|g| g.placement == layer_core::GrainPlacement::Moving)
            .map_or(0.0, |g| g.rotate_with_stroke * (wrap_pi(q + fg.eff * dir) - wrap_pi(q + fg.eff * fg.rest)));
        for mut d in fg.dabs.iter().copied() {
            if fg.eff != 0.0 {
                let turned = |[c, s]: [f32; 2]| [c * dc - s * ds, s * dc + c * ds];
                (d.rotation, d.motion) = (turned(d.rotation), turned(d.motion));
                if d.previous_contact[3] > 0.0 { d.previous_contact[2] += dg; }
            }
            include_dab(damage, d);
            output.push(d);
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn walk_ordered_chord(
        &mut self, p0: Option<DynamicPoint>, p1: DynamicPoint, p2: DynamicPoint, p3: Option<DynamicPoint>,
        taper: Option<ordered_taper::TaperQuery<'_>>, mut poses: Option<&mut VecDeque<ordered_taper::PendingPose>>,
        brush: &BrushSnapshot, output: &mut Vec<Dab>,
    ) -> (DynamicPoint, Rect) {
        let (cdx, cdy) = (p2.position().x - p1.position().x, p2.position().y - p1.position().y);
        let clen = cdx.hypot(cdy);
        self.path.chord = [cdy.atan2(cdx), clen];
        let pieces = if clen.is_finite() { ((clen / 4.0).ceil() as usize).clamp(1, 64) } else { 1 };
        let d_ref = brush.resolved_diameter();
        let down = self.base_down_ink(brush);
        let sp_speed = brush.options.as_deref().map_or(0.0, |o| o.spacing_speed);
        let max_poses = self.dab_budget.map_or(400_000, |b| b.min(400_000));
        let (mut from, mut arc, mut damage, mut phased) = (p1, p1.stroke_distance, Rect::EMPTY, self.path.credit.is_some());
        for i in 1..=pieces {
            let t = i as f32 / pieces as f32;
            let mut to = ordered_interpolate(p1, p2, t, down, self.space);
            to.point.position = if i < pieces {
                catmull_rom(
                    p0.map(DynamicPoint::position), p1.position(), p2.position(), p3.map(DynamicPoint::position), t,
                )
            } else { p2.position() };
            let (dx, dy) = (to.position().x - from.position().x, to.position().y - from.position().y);
            let l = dx.hypot(dy);
            arc += l;
            to.stroke_distance = arc;
            let (d_from, d_to) = (self.local_diameter(from.base_ink, brush), self.local_diameter(to.base_ink, brush));
            let changed = phased || d_from != d_ref || d_to != d_ref;
            to.stroke_diameters = if changed {
                if !phased { (from.stroke_diameters, phased) = (from.stroke_distance / d_ref, true); }
                from.stroke_diameters + self.phase_credit(from.base_ink, to.base_ink, l, brush)
            } else { 0.0 };
            if l <= 1e-4 {
                if self.is_live_silent(from.base_ink, brush) || self.is_live_silent(to.base_ink, brush) { self.pending_run_start = true; }
                from = to;
                continue;
            }
            self.path.moved = true;
            let k = (l / (0.25 * d_ref).max(1.5)).min(1.0);
            let hv = &mut self.path.heading_vec;
            *hv = [hv[0] * (1.0 - k) + dx * (k / l), hv[1] * (1.0 - k) + dy * (k / l)];
            if hv[0].hypot(hv[1]) > 1e-6 {
                let dir = hv[1].atan2(hv[0]);
                let turns = dir / std::f32::consts::TAU;
                self.initial_direction.get_or_insert(turns);
                if self.path.heading_rad.replace(dir).is_none() {
                    if let Some(buf) = poses.as_deref_mut() {
                        if let Some(fp) = buf.front_mut().filter(|p| p.first) {
                            fp.heading_rad = Some(dir);
                            fp.initial_direction = self.initial_direction;
                        }
                    } else {
                        self.flush_first_group(dir, brush, output, &mut damage);
                        let m = DynamicPoint {
                            direction_turns: turns.rem_euclid(1.0), direction_unwrapped: turns, speed: to.speed, ..from
                        };
                        self.release_imprint(Some(m), brush, output, &mut damage);
                    }
                }
            }
            if self.is_live_silent(from.base_ink, brush) { self.pending_run_start = true; }
            let draw_mult = |this: &mut Self, at: DynamicPoint| -> f32 {
                let j = if brush.path.spacing_jitter > 0.0 {
                    let c = brush.natural_curve_sample(layer_core::ResponseChannel::PlotSpacingJitter, at.response_lanes[4].clamp(0.0, 1.0));
                    c * brush.path.spacing_jitter * 10.0 * half_open_unit(stamp_dab_seed(this.stroke_seed, this.path.gap_index, 0x7f4a_7c15))
                } else { 0.0 };
                this.path.gap_index = this.path.gap_index.wrapping_add(1);
                1.0 + (at.speed.clamp(0.0, 1.0) * sp_speed * 10.0 + j).max(0.0)
            };
            if changed {
                self.size_changed = true;
                let mut credit = self.path.credit.unwrap_or_else(|| self.path.pending_gap.take().map_or(0.0, |rem|
                    if self.path.last_gap > 0.0 { (1.0 - f64::from(rem) / f64::from(self.path.last_gap)).clamp(0.0, 1.0) } else { 0.0 }
                ));
                let len = f64::from(l);
                let (_, _, _, _, ks, kn) = self.diameter_knots_for(from.base_ink, to.base_ink, len, brush);
                let pose_at = |this: &Self, u: f64| {
                    let mut p = ordered_interpolate(from, to, (u / len).clamp(0.0, 1.0) as f32, down, this.space);
                    p.stroke_diameters = from.stroke_diameters + this.phase_credit(from.base_ink, p.base_ink, u as f32, brush);
                    p
                };
                let mut u = 0.0_f64;
                while u < len && !self.budget_exceeded && self.path.emitted_copies + poses.as_ref().map_or(0, |b| b.len()) < max_poses {
                    let mult = f64::from(self.path.gap_mult.unwrap_or_else(|| { let m = draw_mult(self, pose_at(self, u)); self.path.gap_mult = Some(m); m }));
                    let Some(hit) = ks[..kn].windows(2).find_map(|w| {
                        let (q0, q1) = (w[0].max(u), w[1]);
                        (q1 > q0).then(|| advance_floored_credit(
                            &mut credit, mult * f64::from(self.ordered_step(pose_at(self, q0), brush, taper)),
                            mult * f64::from(self.ordered_step(pose_at(self, q1), brush, taper)), 0.25 * mult, q0, q1,
                        )).flatten()
                    }) else { break; };
                    (u, self.path.gap_mult) = (hit.min(len), None);
                    self.emit_ordered_pose(pose_at(self, u), taper, poses.as_deref_mut(), brush, output, &mut damage);
                }
                self.path.credit = Some(credit.clamp(0.0, 1.0));
            } else {
                let (mut last, mut done) = (self.ordered_step(from, brush, taper).max(0.25), 0.0_f32);
                while !self.budget_exceeded && self.path.emitted_copies + poses.as_ref().map_or(0, |b| b.len()) < max_poses {
                    let rem = self.path.pending_gap.take().unwrap_or_else(|| {
                        let at = ordered_interpolate(from, to, (done / l).clamp(0.0, 1.0), down, self.space);
                        let mult = draw_mult(self, at);
                        self.path.gap_mult = Some(mult);
                        last = (mult * 0.5 * (last + self.ordered_step(at, brush, taper).max(0.25))).max(0.25);
                        self.path.last_gap = last;
                        last
                    });
                    if done + rem > l { self.path.pending_gap = Some(done + rem - l); break; }
                    (done, self.path.gap_mult) = (done + rem, None);
                    let mut at = ordered_interpolate(from, to, (done / l).clamp(0.0, 1.0), down, self.space);
                    if poses.is_some() || self.size_changed { at.stroke_diameters = at.stroke_distance / d_ref; }
                    self.emit_ordered_pose(at, taper, poses.as_deref_mut(), brush, output, &mut damage);
                }
            }
            if self.is_live_silent(to.base_ink, brush) { self.pending_run_start = true; }
            from = to;
        }
        self.path.chord = [0.0; 2];
        (from, damage)
    }
    fn emit_ordered_pose(
        &mut self, at: DynamicPoint, taper: Option<ordered_taper::TaperQuery<'_>>,
        poses: Option<&mut VecDeque<ordered_taper::PendingPose>>, brush: &BrushSnapshot, output: &mut Vec<Dab>, damage: &mut Rect,
    ) {
        let Some(buf) = poses else { self.place_stamp_taper(at, taper, brush, output, damage); return; };
        if self.is_live_silent(at.base_ink, brush) { self.pending_run_start = true; } else {
            let run_start = std::mem::take(&mut self.pending_run_start);
            buf.push_back(ordered_taper::PendingPose {
                pose: at, chord: self.path.chord, heading_rad: self.path.heading_rad,
                initial_direction: self.initial_direction, first: false, run_start,
            });
        }
    }
    fn rewalk_taper_from(
        &mut self, taper: &mut ordered_taper::OrderedTaper, idx: usize, walked: f32, end_active: bool,
        brush: &BrushSnapshot,
    ) {
        let Some(first) = taper.chords.get(idx) else { return; };
        let cp = first.cp;
        (self.path.heading_vec, self.path.heading_rad, self.initial_direction) =
            (cp.heading_vec, cp.heading_rad, cp.initial_direction);
        (self.path.pending_gap, self.path.gap_index, self.path.moved, self.pending_run_start) =
            (cp.pending_gap, cp.gap_index, cp.moved, cp.pending_start);
        (self.path.credit, self.path.gap_mult, self.path.last_gap) = (cp.credit, cp.gap_mult, cp.last_gap);
        let keep = cp.pose_ordinal.saturating_sub(taper.emitted_poses);
        taper.poses.truncate(keep);
        if keep == 1 && let Some(fp) = taper.poses.front_mut().filter(|p| p.first) && cp.heading_rad.is_none() {
            (fp.heading_rad, fp.initial_direction) = (None, None);
        }
        let (mut poses, mut chords, query, mut dummy) = (
            std::mem::take(&mut taper.poses), std::mem::take(&mut taper.chords),
            taper.query(walked, end_active), Vec::new(),
        );
        for c in &mut chords.range_mut(idx..) {
            if c.depart_silent { self.pending_run_start = true; }
            c.cp = self.walk_checkpoint(taper.emitted_poses + poses.len());
            self.walk_ordered_chord(c.p0, c.p1, c.p2, c.p3, Some(query), Some(&mut poses), brush, &mut dummy);
        }
        (taper.poses, taper.chords) = (poses, chords);
    }
    #[allow(clippy::too_many_arguments)]
    fn emit_pending_pose(
        &mut self, p: ordered_taper::PendingPose, query: ordered_taper::TaperQuery<'_>,
        tap_lift: bool, emit_start: &mut bool, brush: &BrushSnapshot, output: &mut Vec<Dab>, damage: &mut Rect,
    ) {
        let saved = (self.path.chord, self.path.heading_rad, self.initial_direction, self.pending_run_start);
        self.pending_run_start = *emit_start || p.run_start;
        if p.first {
            (self.path.chord, self.path.heading_rad, self.initial_direction) = ([0.0; 2], None, None);
            if tap_lift {
                let (mut first, mut tmp) = (Vec::new(), Rect::EMPTY);
                self.place_stamp_taper(p.pose, Some(query), brush, &mut first, &mut tmp);
                if let Some(&d) = first.first() {
                    include_dab(damage, d);
                    output.push(d);
                }
            } else {
                *damage = damage.union(self.place_ordered_first(p.pose, true, Some(query), brush, output));
                if let Some(dir) = p.heading_rad { self.flush_first_group(dir, brush, output, damage); }
            }
        } else {
            (self.path.chord, self.path.heading_rad, self.initial_direction) =
                (p.chord, p.heading_rad, p.initial_direction);
            self.place_stamp_taper(p.pose, Some(query), brush, output, damage);
        }
        *emit_start = self.pending_run_start;
        (self.path.chord, self.path.heading_rad, self.initial_direction, self.pending_run_start) = saved;
    }
    fn finish_ordered_taper(&mut self, brush: &BrushSnapshot, output: &mut Vec<Dab>) -> Rect {
        let nonmirrored = matches!(&self.input, InputPipeline::Ordered(p) if p.has_nonmirrored_endpoint());
        let ext = nonmirrored.then(|| self.path.taper.as_ref().and_then(|t| t.raw.classic_extension(t.plan))).flatten();
        if let Some((mut h, mut theta, mut delta, steps)) = ext && let Some(mut cur) = self.last {
            let pre = cur.stroke_distance;
            for _ in 0..steps {
                (h, delta) = (h * 0.66, delta * 1.125);
                theta += delta;
                let pos = Point { x: cur.position().x + h * theta.cos(), y: cur.position().y + h * theta.sin() };
                let next = DynamicPoint {
                    point: StrokePoint { position: pos, ..cur.point }, stroke_distance: cur.stroke_distance + h,
                    stroke_diameters: 0.0, ..cur
                };
                self.step_ordered_chord(cur, next, None, brush, output);
                cur = self.last.unwrap();
            }
            if let Some(t) = self.path.taper.as_mut() { t.extension_len = (cur.stroke_distance - pre).max(0.0); }
        }
        self.drain_ordered_taper(brush, true, true, false, output)
    }
    fn drain_ordered_taper(
        &mut self, brush: &BrushSnapshot, end_active: bool, lift: bool, safe_only: bool, output: &mut Vec<Dab>,
    ) -> Rect {
        let Some(mut taper) = self.path.taper.take() else { return Rect::EMPTY; };
        let walked = self.last.map_or(0.0, |p| p.stroke_distance);
        let (batch, drop_chords) = if safe_only {
            self.settle_taper_start(&mut taper, walked, brush);
            let (emit, drop_c) = taper.safe_emit_plan(walked);
            taper.emitted_poses += emit;
            (taper.poses.drain(..emit).collect::<Vec<_>>(), drop_c)
        } else {
            if !taper.start_walked {
                self.rewalk_taper_from(&mut taper, 0, walked, end_active, brush);
            } else if end_active && taper.plan.end_rewalks() && !taper.chords.is_empty() {
                let idx = taper.rewalk_index(walked);
                self.rewalk_taper_from(&mut taper, idx, walked, true, brush);
            }
            let batch = if lift {
                taper.chords.clear();
                taper.emitted_poses += taper.poses.len();
                taper.poses.drain(..).collect()
            } else { taper.poses.iter().copied().collect() };
            (batch, 0)
        };
        let mut damage = Rect::EMPTY;
        if !batch.is_empty() {
            let mut emit_start = taper.emit_pending_start;
            let query = taper.query(walked, end_active);
            for p in batch {
                self.emit_pending_pose(p, query, lift && walked <= 0.0, &mut emit_start, brush, output, &mut damage);
            }
            taper.emit_pending_start = emit_start;
            if drop_chords > 0 { taper.chords.drain(..drop_chords); }
            if safe_only { taper.prune(walked); }
        }
        self.path.taper = Some(taper);
        damage
    }

    pub(crate) fn preview(&self) -> Self {
        let mut preview = self.clone();
        preview.second_hits.clear();
        preview.dry_completion = None;
        preview.corners = None;
        preview.corner_points.clear();
        preview.preview_flat = self.corners.is_some().then(|| (0, Vec::new()));
        preview
    }

    pub(crate) fn preview_corners(&self, tip: &mut Self, dabs: &[Dab], brush: &BrushSnapshot) {
        let Some(committed) = &self.corners else { return; };
        let (mut corners, slider) = (committed.clone(), f64::from(brush.corner_sharpness));
        for (i, &dab) in dabs.iter().enumerate() {
            let live_flat = tip.preview_flat.as_ref().and_then(|(_, f)| f.get(i).copied()).unwrap_or(false);
            corners.append(dab, tip.records.get(i).copied(), live_flat, slider, &mut tip.corner_points);
        }
        corners.finish(slider, &mut tip.corner_points);
    }

    pub(crate) fn drain_preview_corners(&mut self, output: &mut Vec<Dab>) {
        for point in self.corner_points.drain(..) {
            point.push_dabs(1.0, None, |dab| { output.push(dab); true });
        }
    }

    pub(crate) fn frozen(&self) -> bool {
        self.anchor.is_some() && self.rest.is_some()
    }

    fn opening(&self) -> bool {
        self.last.is_some_and(|last| last.stroke_distance == 0.)
    }

    pub(crate) fn freeze_at(&mut self, now: u32, brush: &BrushSnapshot) -> bool {
        if self.anchor.is_none()
            || !freezes_end(
                self.stabilized_input.map(|point| point.elapsed_micros),
                now,
                brush,
            )
        {
            return false;
        }
        if self.rest.is_some() {
            return true;
        }
        self.rest = self.last.map(|pose| Rest { pose, tap_pressure: None });
        true
    }

    pub(crate) fn append_end(
        &mut self,
        point: StrokePoint,
        brush: &BrushSnapshot,
        output: &mut Vec<Dab>,
    ) -> Rect {
        if self.freeze_at(point.elapsed_micros, brush) {
            Rect::EMPTY
        } else {
            let lifted = self.input.causal().map_or(point, |s| s.lift(point));
            self.append_committed(lifted, brush, output)
        }
    }

    pub(crate) fn set_color_shift(&mut self, shift: Option<[Option<ColorSlotShift>; 2]>) {
        self.color_shift = shift;
    }

    fn pose_colors(&self, pose: DynamicPoint, brush: &BrushSnapshot) -> [[f32; 4]; 2] {
        let down = [brush.color_rgba_linear, brush.color_dynamics.secondary_color_rgba_linear];
        if self.child_ink.is_some() { return down; }
        shift_color_pair(self.space, self.color_shift, pose.base_ink.map_or(down, |ink| [ink.color, ink.secondary]))
    }

    pub(super) fn base_down_ink(&self, brush: &BrushSnapshot) -> (StrokeInk, [f32; 7]) {
        (self.child_ink.map_or_else(|| StrokeInk::from_brush(brush), |c| c.main_down), self.down_tip)
    }
    fn live_tip(&self, point: DynamicPoint) -> Option<layer_core::StrokeInkTip> {
        point.base_ink.map(|i| i.tip)
    }
    fn pose_hardness(&self, p: DynamicPoint, b: &BrushSnapshot) -> f32 { self.live_tip(p).filter(|_| b.supports_live_hardness()).and_then(layer_core::StrokeInkTip::hardness).unwrap_or(b.hardness) }
    fn pose_aspect(&self, p: DynamicPoint, b: &BrushSnapshot) -> f32 { self.live_tip(p).and_then(layer_core::StrokeInkTip::aspect).unwrap_or(b.aspect) }
    fn pose_angle(&self, p: DynamicPoint, b: &BrushSnapshot) -> f32 { self.live_tip(p).and_then(layer_core::StrokeInkTip::angle).unwrap_or(b.angle_radians) }
    fn raw_diameter(&self, ink: Option<StrokeInk>, brush: &BrushSnapshot) -> f64 {
        match (self.child_ink, ink) {
            (Some(c), v) => { let d = v.unwrap_or(c.main_down).diameter; c.size_offset + c.size_ratio * c.main_size.filter(|&s| s as f32 == d).unwrap_or(f64::from(d)) }
            (None, Some(v)) => f64::from(v.diameter),
            (None, None) => f64::from(brush.resolved_diameter()),
        }
    }
    fn diameter_clamp_bounds(&self, brush: &BrushSnapshot) -> (f64, f64) {
        let (lo, hi) = match self.child_ink {
            Some(_) if brush.options.as_deref().is_none_or(|o| !o.spacing_caps_size) => (0.01, MAX_BRUSH_DIAMETER),
            Some(c) => c.own_bounds,
            None if brush.options.as_ref().is_some_and(|o| !o.spacing_caps_size) => (0.01, MAX_BRUSH_DIAMETER),
            None => brush.authored_size_range(),
        };
        (f64::from(lo.max(0.01)), f64::from(hi.min(MAX_BRUSH_DIAMETER)))
    }
    pub(super) fn local_size_bounds(&self, ink: Option<StrokeInk>, brush: &BrushSnapshot) -> (f32, f32) {
        let Some(v) = ink else { return brush.resolved_size_bounds(); };
        let Some(c) = self.child_ink else { return brush.size_bounds_for(v.diameter); };
        let d = self.raw_diameter(ink, brush).clamp(0.01, f64::from(MAX_BRUSH_DIAMETER)) as f32;
        if brush.options.as_deref().is_none_or(|o| !o.spacing_caps_size) { (c.own_bounds.0.min(d), c.own_bounds.1.max(d)) } else { c.own_bounds }
    }
    pub(super) fn local_diameter(&self, ink: Option<StrokeInk>, brush: &BrushSnapshot) -> f32 {
        if ink.is_none() { return brush.resolved_diameter(); }
        let (lo, hi) = self.diameter_clamp_bounds(brush);
        self.raw_diameter(ink, brush).clamp(lo, hi) as f32
    }
    fn diameter_knots_for(&self, a: Option<StrokeInk>, b: Option<StrokeInk>, len: f64, brush: &BrushSnapshot) -> (f64, f64, f64, f64, [f64; 5], usize) {
        let (r0, r1, (lo, hi)) = (self.raw_diameter(a, brush), self.raw_diameter(b, brush), self.diameter_clamp_bounds(brush));
        let extra = (brush.shape.amplitude_law == layer_core::AmplitudeLaw::OneSided && lo < 0.5).then_some(0.5);
        let (mut ks, mut n) = ([0.0_f64; 5], 1);
        if (r1 - r0).abs() > 1e-12 && len > 0.0 {
            for cut in [Some(lo), Some(hi), extra].into_iter().flatten() {
                let t = (cut - r0) / (r1 - r0);
                if t > 1e-12 && t < 1.0 - 1e-12 { ks[n] = t * len; n += 1; }
            }
        }
        (ks[n], n) = (len, n + 1);
        ks[..n].sort_by(f64::total_cmp);
        (r0, r1, lo, hi, ks, n)
    }
    fn phase_credit(&self, a: Option<StrokeInk>, b: Option<StrokeInk>, ds: f32, brush: &BrushSnapshot) -> f32 {
        if ds <= 0.0 { return 0.0; }
        let len = f64::from(ds);
        let (r0, r1, lo, hi, ks, n) = self.diameter_knots_for(a, b, len, brush);
        let d = |u: f64| (r0 + (r1 - r0) * (u / len)).clamp(lo, hi);
        ks[..n].windows(2).map(|w| spacing_credit(d(w[0]), d(w[1]), w[1] - w[0])).sum::<f64>() as f32
    }
    fn local_flow(&self, ink: Option<StrokeInk>, brush: &BrushSnapshot) -> f32 {
        match (self.child_ink, ink) {
            (Some(c), Some(v)) => layer_core::BrushSecond::flow_for(c.join, c.own_flow, c.main_flow, v.flow).clamp(0., 1.),
            (_, Some(v)) => v.flow.clamp(0., 1.),
            (_, None) => brush.flow.clamp(0., 1.),
        }
    }
    fn follows_live_flow(&self) -> bool {
        self.child_ink.is_none_or(|c| layer_core::BrushSecond::follows_main_flow(c.join, c.main_flow))
    }
    fn is_live_silent(&self, ink: Option<StrokeInk>, brush: &BrushSnapshot) -> bool {
        self.local_flow(ink, brush) <= 0.0
            && (brush.shape.amplitude_law != layer_core::AmplitudeLaw::OneSided
                || (ink.is_some() && self.local_flow(None, brush) > 0.0 && self.follows_live_flow()))
    }
    fn has_live_second(&self) -> bool {
        self.second.as_ref().is_some_and(|s| s.join.paints_outside_main() && can_paint_dry_live(&s.brush))
    }
    fn advance_ink_self(&mut self, index: usize, changes: &[(u32, StrokeInk)], brush: &BrushSnapshot) {
        if !changes.is_empty() && !self.caches_ready { self.init_contact_caches(brush); }
        let second = self.child_ink.is_some();
        self.ink_cursor.advance(index, changes, self.base_down_ink(brush), self.space, second);
        if self.ink_cursor.current.is_some() { self.liquify_edited = true; }
        if self.is_ordered() {
            self.path.source_index = index;
            if self.path.ink.len() < changes.len() {
                self.path.ink.extend(changes[self.path.ink.len()..].iter().map(|&(i, v)| (i, project_ink(v, second))));
            }
        }
    }
    pub(crate) fn advance_ink(&mut self, index: usize, changes: &[(u32, StrokeInk)], brush: &BrushSnapshot) {
        self.advance_ink_self(index, changes, brush);
        if let Some(second) = &mut self.second { second.generator.advance_ink(index, changes, &second.brush); }
    }
    pub(crate) fn apply_admitted_records(&mut self, admitted: Option<&[bool]>, starts: &[usize]) {
        let (mut raw, mut kept_off, mut s_cur) = (0usize, 0usize, 0usize);
        self.records.retain_mut(|record| {
            let n = usize::from(record.copies);
            if n == 0 { return true; }
            let kept = admitted.map_or(n, |m| m.get(raw..raw + n).map_or(0, |s| s.iter().filter(|&&ok| ok).count()));
            (raw, record.copies) = (raw + n, kept as u8);
            if kept == 0 { return false; }
            let end = kept_off + kept;
            while starts.get(s_cur).is_some_and(|&off| off < end) { (record.run_start, s_cur) = (true, s_cur + 1); }
            kept_off = end;
            true
        });
        if s_cur < starts.len() && let Some(first) = self.records.iter_mut().find(|r| r.copies > 0) { first.run_start = true; }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn append_points_with_ink_checked(
        &mut self, points: &[StrokePoint], start_index: usize, ink_changes: &[(u32, StrokeInk)],
        mut rests: &[(u32, u32)], brush: &BrushSnapshot, ending: bool, output: &mut Vec<Dab>,
        mut after: impl FnMut(&mut Self, &mut Vec<Dab>) -> bool,
    ) -> Rect {
        if ink_changes.is_empty() { return self.append_points_checked(points, rests, brush, ending, output, after); }
        let mut damage = Rect::EMPTY;
        for (offset, &point) in points.iter().enumerate() {
            let index = start_index + offset;
            self.advance_ink(index, ink_changes, brush);
            let step = if ending && offset + 1 == points.len() { self.append_end(point, brush, output) } else { self.append_committed(point, brush, output) };
            damage = damage.union(step).union(self.append_rests_after(index as u32 + 1, &mut rests, brush, output));
            if !after(self, output) { break; }
        }
        damage
    }

    pub(crate) fn append_points_checked(
        &mut self, points: &[StrokePoint], mut rests: &[(u32, u32)], brush: &BrushSnapshot,
        ending: bool, output: &mut Vec<Dab>, mut after: impl FnMut(&mut Self, &mut Vec<Dab>) -> bool,
    ) -> Rect {
        let mut damage = Rect::EMPTY;
        for (index, &point) in points.iter().enumerate() {
            damage = damage.union(if ending && index + 1 == points.len() {
                self.append_end(point, brush, output)
            } else {
                self.append_committed(point, brush, output)
            });
            damage = damage.union(self.append_rests_after(index as u32 + 1, &mut rests, brush, output));
            if !after(self, output) { break; }
        }
        damage
    }

    pub(crate) fn append_rests_after(&mut self, count: u32, rests: &mut &[(u32, u32)], brush: &BrushSnapshot, output: &mut Vec<Dab>) -> Rect {
        let mut damage = Rect::EMPTY;
        while let Some(&(_, silence)) = rests.first().filter(|&&(n, _)| n == count) {
            *rests = &rests[1..];
            if let Some(rest_damage) = self.append_rest(silence, brush, output) { damage = damage.union(rest_damage); }
            if self.budget_exceeded { break; }
        }
        damage
    }

    pub(crate) fn prepare_lift(
        &self,
        brush: &BrushSnapshot,
        pending: &[StrokePoint],
        pending_start: usize,
        ink_changes: &[(u32, StrokeInk)],
        ending: bool,
        now: u32,
    ) -> LiftPreview {
        let mut generator = self.clone();
        let mut dabs = Vec::new();
        generator.append_points_with_ink_checked(pending, pending_start, ink_changes, &[], brush, ending, &mut dabs, |_, _| true);
        generator.freeze_at(now, brush);
        LiftPreview {
            generator,
            dabs,
            accepted: pending.len(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn preview_lift<R: Default>(
        &self,
        brush: &BrushSnapshot,
        pending: &[StrokePoint],
        pending_start: usize,
        ink_changes: &[(u32, StrokeInk)],
        ending: bool,
        now: u32,
        prepared: Option<LiftPreview>,
        start: usize,
        output: &mut Vec<Dab>,
        main: impl FnOnce(&mut Self, bool, &mut Vec<Dab>) -> R,
    ) -> R {
        if !has_completions(brush) {
            return main(&mut self.preview(), false, output);
        }
        let LiftPreview {
            generator: mut tip,
            dabs: mut lift,
            accepted,
        } = prepared.unwrap_or_else(|| self.prepare_lift(brush, pending, pending_start, ink_changes, ending, now));
        if accepted < pending.len() {
            tip.append_points_with_ink_checked(&pending[accepted..], pending_start + accepted, ink_changes, &[], brush, ending, &mut lift, |_, _| true);
            tip.freeze_at(now, brush);
        }
        let frozen = tip.frozen();
        if self.taper.is_some() {
            if frozen {
                tip.finish_lift(brush, &mut lift);
                output.truncate(start);
                output.extend(lift);
                return main(&mut tip, true, output);
            }
            let mut main_tip = self.preview();
            if self.opening()
                && let Some(rest) = self.rest
                && pose_flow(rest.pose, brush) > 0.0
            {
                let opening = main_tip.imprint(rest.pose, brush);
                main_tip.last_contact = Some(opening.dab);
                main_tip.evaluation.last = Some(rest.pose);
                output.push(opening.dab);
                main_tip.record_contact(opening.pose, opening.variant, opening.index, 0, 1, true);
            }
            return main(&mut main_tip, false, output);
        }
        if ending {
            tip.finish_contact(brush, &mut lift);
        } else {
            tip.finish_lift(brush, &mut lift);
        }
        if frozen {
            output.truncate(start);
            output.extend(lift);
            return R::default();
        }
        let mut main_tip = self.preview();
        if self.opening()
            && let Some(rest) = self.rest
            && pose_flow(rest.pose, brush) > 0.0
        {
            main_tip.last_contact = Some(main_tip.imprint(rest.pose, brush).dab);
            main_tip.evaluation.last = Some(rest.pose);
        }
        let source = main(&mut main_tip, false, output);
        Self::compose_preview(lift, output, start);
        source
    }

    fn compose_preview(dabs: Vec<Dab>, main: &mut Vec<Dab>, start: usize) {
        let drawn: Vec<_> = main.drain(start..).collect();
        let mut matched = vec![false; drawn.len()];
        for dab in dabs {
            if dab.is_completion() {
                main.push(dab);
            } else if let Some(index) = drawn
                .iter()
                .enumerate()
                .position(|(index, main)| !matched[index] && *main == dab)
            {
                matched[index] = true;
                main.push(dab);
            } else {
                main.push(dab.with_preview_tag(DabPreview::LiftOnly));
            }
        }
        main.extend(
            drawn
                .into_iter()
                .enumerate()
                .filter(|(index, _)| !matched[*index])
                .map(|(_, dab)| dab.with_preview_tag(DabPreview::MainOnly)),
        );
    }

    /// Whether this stroke's twist is a measured barrel angle rather than a
    /// constant from a pen without a rotation sensor.
    pub fn set_barrel_twist(&mut self, measured: bool) {
        self.barrel_twist = measured;
        if let Some(second) = &mut self.second {
            second.generator.set_barrel_twist(measured);
        }
    }

    pub fn reset_for_replay(&mut self, stroke: &Stroke) {
        let ctx = stroke.ordered_context.unwrap_or_else(|| layer_core::OrderedStrokeContext::for_view(true, stroke.brush.stabilization.input_scale, 1.0));
        self.reset_for_stroke_with_context(stroke.id, &stroke.brush, ctx);
        self.allow_tip_colors = stroke.tool == layer_core::StrokeTool::Brush;
        self.set_barrel_twist(stroke.barrel_twist);
        self.set_timed_schedule(stroke.timed_ink_changes.clone());
        self.begin_taper(&stroke.brush);
    }

    pub(crate) fn timed_schedule(&self) -> Option<&Arc<[layer_core::TimedInkChange]>> {
        self.timed_entries.as_ref()
    }

    pub(crate) fn set_timed_schedule(&mut self, entries: Option<Arc<[layer_core::TimedInkChange]>>) {
        self.timed_entries = entries.filter(|e| !e.is_empty());
        self.timed_cursor = 0;
        if let Some(second) = &mut self.second { second.generator.timed_cursor = 0; }
    }

    pub(crate) fn extend_timed_schedule(&mut self, entries: Arc<[layer_core::TimedInkChange]>) {
        if entries.is_empty() { return; }
        if let Some(existing) = self.timed_entries.as_ref() {
            self.timed_entries = Some(existing.iter().chain(entries.iter()).copied().collect());
        } else {
            self.set_timed_schedule(Some(entries));
        }
    }

    pub(crate) fn set_pending_held_ink(&mut self, ink: Option<StrokeInk>) {
        self.pending_held_ink = ink.map(|i| project_ink(i, self.child_ink.is_some()));
        if let Some(second) = &mut self.second { second.generator.set_pending_held_ink(ink); }
    }

    pub(crate) fn drain_recorded_timed(&mut self, out: &mut Vec<layer_core::TimedInkChange>) {
        out.append(&mut self.recorded_timed);
        if let Some(second) = &mut self.second { second.generator.drain_recorded_timed(out); }
    }

    fn consume_scheduled_timed_ink(&mut self, entries: &[layer_core::TimedInkChange], rest_sample: u32, ordinal: u32) -> Option<StrokeInk> {
        let (is_second, mut found) = (self.child_ink.is_some(), None);
        while let Some(&e) = entries.get(self.timed_cursor) {
            if e.second != is_second { self.timed_cursor += 1; continue; }
            if e.rest_sample > rest_sample || (e.rest_sample == rest_sample && e.ordinal > ordinal) { break; }
            if e.rest_sample == rest_sample { found = Some(e.ink); }
            self.timed_cursor += 1;
        }
        found
    }

    fn ordered_rest_deferred(&self) -> bool {
        self.is_ordered() && (self.path.next.is_some()
            || self.spray_rest.zip(self.last).is_some_and(|(r, l)| (l.position().x - r.anchor.x).hypot(l.position().y - r.anchor.y) > 1e-4))
    }

    pub(crate) fn has_wide_placement(&self, brush: &BrushSnapshot) -> bool {
        self.consumed_wide_placement
            || [self.last.and_then(|l| l.base_ink), self.path.rest_depart_ink.flatten()].into_iter().flatten().any(|i| i.tip.has_placement() && taper::scatters_clear_for_tip(brush, i.tip))
            || self.second.as_ref().is_some_and(|s| s.join.paints_outside_main() && s.generator.has_wide_placement(&s.brush))
    }
    fn apply_timed_ink(&mut self, ink: StrokeInk, brush: &BrushSnapshot) {
        self.liquify_edited = true;
        self.consumed_wide_placement |= ink.tip.has_placement() && taper::scatters_clear_for_tip(brush, ink.tip);
        let d_ref = brush.resolved_diameter();
        if self.local_diameter(Some(ink), brush) != d_ref && !self.size_changed {
            self.size_changed = true;
            if let Some(last) = self.last.as_mut() { last.stroke_diameters = last.stroke_distance / d_ref; }
        }
        if self.ordered_rest_deferred() { self.path.rest_depart_ink = Some(Some(ink)); }
        else if let Some(last) = self.last.as_mut() { last.base_ink = Some(ink); }
        if !self.is_ordered() { self.stabilized_ink = Some(ink); }
    }

    fn take_timed_ink(
        &mut self, entries: &[layer_core::TimedInkChange], rest_sample: u32, ordinal: u32,
        silence_micros: u32, current: Option<StrokeInk>, brush: &BrushSnapshot,
    ) -> Option<StrokeInk> {
        let new_ink = self.consume_scheduled_timed_ink(entries, rest_sample, ordinal).or_else(|| {
            let cand = self.pending_held_ink.take()?;
            let changed = if let Some(child) = self.child_ink {
                let prev = current.unwrap_or(child.main_down);
                self.local_diameter(Some(cand), brush) != self.local_diameter(current, brush)
                    || self.local_flow(Some(cand), brush) != self.local_flow(current, brush)
                    || cand.tip != prev.tip
                    || (child.join.paints_outside_main() && (cand.color != prev.color || cand.secondary != prev.secondary))
            } else {
                cand != current.unwrap_or_else(|| self.base_down_ink(brush).0)
            };
            if !changed { return None; }
            let elapsed_micros = if brush.path.continuous_rate_hz > 0.0 {
                ((f64::from(ordinal) + 1.0) * 1_000_000.0 / f64::from(brush.path.continuous_rate_hz))
                    .ceil().min(f64::from(u32::MAX)) as u32
            } else { 0 };
            self.recorded_timed.push(layer_core::TimedInkChange {
                rest_sample, point_count: self.spray_sample, silence_micros, ordinal, elapsed_micros,
                second: self.child_ink.is_some(), ink: cand,
            });
            Some(cand)
        })?;
        if let Some(rest) = self.spray_rest.as_mut() { rest.ink = Some(new_ink); }
        self.apply_timed_ink(new_ink, brush);
        Some(new_ink)
    }

    pub fn append(&mut self, point: StrokePoint, brush: &BrushSnapshot, output: &mut Vec<Dab>) -> Rect {
        self.append_scheduled(point, brush, None, output)
    }

    fn append_scheduled(&mut self, point: StrokePoint, brush: &BrushSnapshot, schedule: Option<&[layer_core::TimedInkChange]>, output: &mut Vec<Dab>) -> Rect {
        if self.is_ordered() {
            let main = if can_paint_dry_live(brush) {
                self.run_ordered(Some(point), false, brush, output).union(self.track_spray_rest(point, brush, schedule, output))
            } else if self.has_live_second() { Rect::EMPTY } else { return Rect::EMPTY };
            let sec = self.forward_second(|s, sched, out| s.generator.append_scheduled(point, &s.brush, Some(sched), out));
            return main.union(sec);
        }
        self.append_with_field_scheduled(point, brush, None, schedule, output)
    }

    pub(crate) fn append_committed(
        &mut self, point: StrokePoint, brush: &BrushSnapshot, output: &mut Vec<Dab>,
    ) -> Rect {
        self.append_with_field(point, brush, None, output)
    }

    pub(crate) fn preview_model(&self, brush: &BrushSnapshot, real: &[StrokePoint], ending: bool) -> Option<CurveModel> {
        let landing = self.landing.or_else(|| self.last.is_none().then(|| real.first().zip(self.landing_radius).map(|(p, r)| (p.position, r))).flatten());
        self.input.causal()?.preview_model(&brush.stabilization, real, ending, landing)
    }

    fn release_left_landing(&mut self, [dx, dy]: [f32; 2], elapsed_micros: u32, brush: &BrushSnapshot, output: &mut Vec<Dab>, damage: &mut Rect) {
        let (Some(_), Some(last)) = (self.held_imprint, self.last) else { return; };
        let turns = (dy.atan2(dx) / std::f32::consts::TAU).rem_euclid(1.0);
        let unwrapped = mix_angle_unwrapped(last.direction_unwrapped, turns, 1.0, 1.0);
        self.initial_direction.get_or_insert(unwrapped);
        let seconds = elapsed_micros.saturating_sub(last.point.elapsed_micros).max(1) as f32 * 1e-6;
        let moving = DynamicPoint { direction_turns: turns, direction_unwrapped: unwrapped, speed: dx.hypot(dy) / seconds, ..last };
        self.release_imprint(Some(moving), brush, output, damage);
    }

    pub(crate) fn append_with_field(
        &mut self,
        point: StrokePoint,
        brush: &BrushSnapshot,
        field: Option<&dyn PositionField>,
        output: &mut Vec<Dab>,
    ) -> Rect {
        self.append_with_field_scheduled(point, brush, field, None, output)
    }

    fn append_with_field_scheduled(
        &mut self,
        point: StrokePoint,
        brush: &BrushSnapshot,
        field: Option<&dyn PositionField>,
        schedule: Option<&[layer_core::TimedInkChange]>,
        output: &mut Vec<Dab>,
    ) -> Rect {
        if !can_paint_dry_live(brush) {
            return if self.has_live_second() {
                self.forward_second(|s, sched, out| s.generator.append_with_field_scheduled(point, &s.brush, field, Some(sched), out))
            } else { Rect::EMPTY };
        }
        if self.is_ordered() {
            let main = self.run_ordered(Some(point), true, brush, output)
                .union(self.track_spray_rest(point, brush, schedule, output));
            let sec = self.forward_second(|s, sched, out| s.generator.append_with_field_scheduled(point, &s.brush, field, Some(sched), out));
            return main.union(sec);
        }
        let raw_point = point;
        let left_landing = self.leave_landing(point);
        let point = self.landed(point);
        let previous = self.stabilized_input;
        let stabilized = self.stabilize(point, brush, field);
        let end = f64::from(point.elapsed_micros) * 1e-6;
        let mut curved = self.append_curve_to(
            previous, stabilized, end, brush.stabilization.strength > 0., field, brush, output, Self::append_modeled,
        );
        if let Some(delta) = left_landing {
            self.release_left_landing(delta, raw_point.elapsed_micros, brush, output, &mut curved);
        }
        let damage = curved.union(self.track_spray_rest(raw_point, brush, schedule, output));
        if let Some(s) = self.input.causal_mut() { s.retain_from(point.elapsed_micros); }
        let sec = self.forward_second(|s, sched, out| s.generator.append_with_field_scheduled(raw_point, &s.brush, field, Some(sched), out));
        damage.union(sec)
    }

    pub(crate) fn append_rest(&mut self, silence_micros: u32, brush: &BrushSnapshot, output: &mut Vec<Dab>) -> Option<Rect> {
        self.append_rest_with(silence_micros, brush, None, output)
    }

    fn append_rest_with(&mut self, silence_micros: u32, brush: &BrushSnapshot, schedule: Option<&[layer_core::TimedInkChange]>, output: &mut Vec<Dab>) -> Option<Rect> {
        let main_live = can_paint_dry_live(brush);
        if !main_live && !self.has_live_second() { return None; }
        let main = if main_live && supports_timed_emission(brush) && brush.path.continuous_rate_hz > 0.0 && self.taper.is_none() {
            self.spray_for(silence_micros, brush, schedule, output)
        } else {
            None
        };
        let sec = self.forward_second_rest(silence_micros);
        match (main, sec) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(Rect::EMPTY).union(b.unwrap_or(Rect::EMPTY))),
        }
    }

    fn track_spray_rest(&mut self, point: StrokePoint, brush: &BrushSnapshot, schedule: Option<&[layer_core::TimedInkChange]>, output: &mut Vec<Dab>) -> Rect {
        if !supports_timed_emission(brush) || brush.path.continuous_rate_hz <= 0.0 || self.taper.is_some() { return Rect::EMPTY; }
        let (sample_index, real_ink, moved) = (self.spray_sample, self.ink_cursor.current, std::mem::take(&mut self.ink_cursor.moved));
        self.spray_sample = self.spray_sample.saturating_add(1);
        let epsilon = rest_radius(brush);
        match &mut self.spray_rest {
            Some(rest) if (point.position.x - rest.anchor.x).hypot(point.position.y - rest.anchor.y) < epsilon => {
                rest.latest = point;
                if moved { rest.ink = real_ink; }
            }
            slot => {
                *slot = Some(SprayRest { anchor: point.position, start_sample: sample_index, start_micros: point.elapsed_micros, latest: point, emitted: 0, ink: real_ink });
                return Rect::EMPTY;
            }
        }
        self.spray_for(0, brush, schedule, output).unwrap_or(Rect::EMPTY)
    }

    fn spray_for(&mut self, silence_micros: u32, brush: &BrushSnapshot, schedule: Option<&[layer_core::TimedInkChange]>, output: &mut Vec<Dab>) -> Option<Rect> {
        let (start_sample, start_ordinal, count, latest, mut tick_ink) = {
            let rest = self.spray_rest.as_mut()?;
            let duration = u64::from(rest.latest.elapsed_micros.saturating_sub(rest.start_micros)) + u64::from(silence_micros);
            let spray_micros = duration.checked_sub(u64::from(REST_WINDOW_MICROS))?;
            let target = (spray_micros as f64 * f64::from(brush.path.continuous_rate_hz) / 1_000_000.0).floor().min(f64::from(u32::MAX)) as u32;
            let count = (target.saturating_sub(rest.emitted) as usize).min(MAX_DABS_PER_SEGMENT);
            if count == 0 { return None; }
            let start = rest.emitted;
            rest.emitted = rest.emitted.saturating_add(count as u32);
            (rest.start_sample, start, count, rest.latest, rest.ink)
        };
        let owned = if schedule.is_none() { self.timed_entries.take() } else { None };
        let entries = schedule.unwrap_or_else(|| owned.as_deref().unwrap_or(&[]));
        let mut damage = Rect::EMPTY;
        self.release_imprint(None, brush, output, &mut damage);
        let build_pose = |this: &Self, ink: Option<StrokeInk>| {
            this.last.map_or_else(
                || dyn_pt(latest, [latest.pressure; 5], 0., 0., 0., ink),
                |last| DynamicPoint { point: latest, speed: 0., base_ink: ink, ..last },
            )
        };
        let mut pose = build_pose(self, tick_ink);
        let mut silent = brush.is_stamp() && self.is_live_silent(pose.base_ink, brush);
        let has_input = self.pending_held_ink.is_some() || self.timed_cursor < entries.len();
        for offset in 0..count as u32 {
            if has_input {
                let ordinal = start_ordinal.saturating_add(offset);
                if let Some(new_ink) = self.take_timed_ink(entries, start_sample, ordinal, silence_micros, tick_ink, brush) {
                    tick_ink = Some(new_ink);
                    pose = build_pose(self, tick_ink);
                    silent = brush.is_stamp() && self.is_live_silent(pose.base_ink, brush);
                }
            }
            if silent {
                self.pending_run_start = true;
                if self.is_ordered() {
                    if self.ordered_rest_deferred() { self.path.rest_depart_silent = true; } else { self.path.chord_depart_silent = true; }
                }
                continue;
            }
            if self.budget_exceeded { break; }
            let evaluated = self.eval_dab(pose, brush, false);
            self.note_liquify_terminal(&evaluated, brush);
            if !liquify_skipped(evaluated.dab, brush) {
                let marked = self.pending_run_start;
                if self.emit_copies(&evaluated, brush, false, marked && brush.is_stamp(), output, &mut damage).1 > 0 && marked {
                    self.pending_run_start = false;
                    if self.is_ordered() {
                        if self.ordered_rest_deferred() { self.path.rest_depart_silent = false; } else { self.path.chord_depart_silent = false; }
                    }
                }
            }
        }
        if schedule.is_none() { self.timed_entries = owned; }
        Some(damage)
    }

    pub(crate) fn append_preview(
        &mut self,
        point: StrokePoint,
        brush: &BrushSnapshot,
        field: Option<&dyn PositionField>,
        output: &mut Vec<Dab>,
    ) -> Rect {
        let Some(field) = field.filter(|_| has_completions(brush)) else {
            return self.append_with_field(point, brush, field, output);
        };
        if !can_paint_dry_live(brush) {
            return Rect::EMPTY;
        }
        let previous = self.stabilized_input;
        let time = f64::from(point.elapsed_micros) * 1e-6;
        let (position, pressure) = field.sample(time);
        let current = self.stabilize_pose(StrokePoint { pressure, ..point }, brush, position);
        self.append_curve_to(previous, current, time, true, Some(field), brush, output, Self::feed_point)
    }

    #[allow(clippy::too_many_arguments)]
    fn append_curve_to(
        &mut self, previous: Option<StrokePoint>, target: StrokePoint, end_time: f64, subdivide: bool,
        field: Option<&dyn PositionField>, brush: &BrushSnapshot, output: &mut Vec<Dab>,
        feed: fn(&mut Self, StrokePoint, &BrushSnapshot, &mut Vec<Dab>) -> Rect,
    ) -> Rect {
        let (prev_ink, curr_ink) = if let Some(curr) = self.ink_cursor.current {
            (Some(self.stabilized_ink.replace(curr).unwrap_or_else(|| self.base_down_ink(brush).0)), Some(curr))
        } else {
            (None, None)
        };
        let mut damage = Rect::EMPTY;
        if subdivide && let Some(prev) = previous && f64::from(prev.elapsed_micros) * 1e-6 < end_time {
            let begin = self.field_time(field, f64::from(prev.elapsed_micros) * 1e-6);
            let end = self.field_time(field, end_time);
            let tol = 0.05 / f64::from(brush.stabilization.input_scale).max(1e-6);
            damage = self.append_curve_interval(prev, target, prev_ink, curr_ink, begin, end, field, tol, brush, output, feed);
        }
        self.sample_ink = curr_ink;
        damage = damage.union(feed(self, target, brush, output));
        self.sample_ink = None;
        damage
    }

    fn field_time(&self, field: Option<&dyn PositionField>, time: f64) -> FieldTime {
        field.map_or_else(|| self.input.causal().map_or(FieldTime { time, clock: 0., rate: 0. }, |s| s.at(time)), |field| field.at(time))
    }

    #[allow(clippy::too_many_arguments)]
    fn append_curve_interval(&mut self, previous: StrokePoint, current: StrokePoint, prev_ink: Option<StrokeInk>, curr_ink: Option<StrokeInk>, begin: FieldTime, end: FieldTime,
        field: Option<&dyn PositionField>,
        tolerance: f64,
        brush: &BrushSnapshot,
        output: &mut Vec<Dab>,
        feed: fn(&mut Self, StrokePoint, &BrushSnapshot, &mut Vec<Dab>) -> Rect,
    ) -> Rect {
        let bound = field.map_or_else(|| self.input.causal().map_or(0., |s| s.acceleration_bound(begin, end)),
            |field| field.acceleration_bound(begin, end));
        if (end.time - begin.time) <= 1e-6 || bound * (end.time - begin.time).powi(2) <= 8. * tolerance { return Rect::EMPTY; }
        let middle = self.field_time(field, (begin.time + end.time) * 0.5);
        let mut damage = self.append_curve_interval(
            previous, current, prev_ink, curr_ink, begin, middle, field, tolerance, brush, output, feed,
        );
        let duration = current.elapsed_micros.saturating_sub(previous.elapsed_micros);
        let fraction = if duration == 0 { 0. } else { ((middle.time * 1e6 - f64::from(previous.elapsed_micros)) / f64::from(duration)) as f32 };
        let mut sample = interpolate_point(previous, current, fraction);
        (sample.position, sample.pressure) = field.map_or_else(|| self.input.causal().and_then(|s| s.curve_sample(middle.time)).unwrap(), |field| field.sample(middle.time));
        self.sample_ink = prev_ink.zip(curr_ink).map(|(a, b)| if a == b { b } else { a.lerp(b, fraction, self.space, self.base_down_ink(brush).1) });
        damage = damage.union(feed(self, sample, brush, output));
        damage.union(self.append_curve_interval(
            previous, current, prev_ink, curr_ink, middle, end, field, tolerance, brush, output, feed,
        ))
    }

    pub(crate) fn append_continuation(&mut self, endpoint: StrokePoint, brush: &BrushSnapshot, field: &dyn PositionField, output: &mut Vec<Dab>) -> Rect {
        let damage = self.append_continuation_self(endpoint, brush, field, output);
        let sec = self.forward_second(|s, _, out| s.generator.append_continuation(endpoint, &s.brush, field, out));
        damage.union(sec)
    }

    fn append_continuation_self(&mut self, endpoint: StrokePoint, brush: &BrushSnapshot, field: &dyn PositionField, output: &mut Vec<Dab>) -> Rect {
        let prev = if has_completions(brush) { self.last.map(|l| l.point) } else { self.stabilized_input };
        let Some(previous) = prev else { return Rect::EMPTY; };
        let end_micros = endpoint.elapsed_micros;
        let end = f64::from(end_micros) * 1e-6;
        if end <= f64::from(previous.elapsed_micros) * 1e-6 { return Rect::EMPTY; }
        let left_landing = self.leave_landing(endpoint);
        if left_landing.is_none() && self.landing.is_some() { return Rect::EMPTY; }
        let endpoint = StrokePoint { position: endpoint.position, pressure: field.sample(end).1, ..previous };
        let feed = if has_completions(brush) { Self::feed_point } else { Self::append_modeled };
        self.stabilized_input = Some(endpoint);
        let mut damage = self.append_curve_to(Some(previous), endpoint, end, true, Some(field), brush, output, feed);
        if let Some(delta) = left_landing {
            self.release_left_landing(delta, end_micros, brush, output, &mut damage);
        }
        damage
    }

    fn append_modeled(&mut self, point: StrokePoint, brush: &BrushSnapshot, output: &mut Vec<Dab>) -> Rect {
        self.append_modeled_lanes(point, [point.pressure; 5], brush, output)
    }

    fn leave_landing(&mut self, point: StrokePoint) -> Option<[f32; 2]> {
        let (origin, radius) = self.landing?;
        let delta = [point.position.x - origin.x, point.position.y - origin.y];
        (delta[0].hypot(delta[1]) >= radius).then(|| { self.landing = None; delta })
    }

    fn landed(&self, point: StrokePoint) -> StrokePoint {
        self.landing.map_or(point, |(position, _)| StrokePoint { position, ..point })
    }

    fn append_modeled_lanes(
        &mut self, point: StrokePoint, lanes: [f32; 5], brush: &BrushSnapshot, output: &mut Vec<Dab>,
    ) -> Rect {
        if !has_completions(brush) {
            return self.feed_point_lanes(self.landed(point), lanes, brush, output);
        }
        let epsilon = rest_radius(brush);
        let history = Arc::make_mut(&mut self.rest_history);
        history.push_back(point);
        while history.len() > 1
            && history[1].elapsed_micros <= point.elapsed_micros.saturating_sub(REST_WINDOW_MICROS)
        {
            history.pop_front();
        }
        if let Some(mut rest) = self.rest {
            let center = rest.pose.position();
            if (point.position.x - center.x).hypot(point.position.y - center.y) < epsilon {
                if self.opening() && point.pressure - rest.pose.point.pressure > REST_PRESSURE_STEP
                {
                    rest.pose.point.pressure = point.pressure;
                    self.rest = Some(rest);
                }
                if let Some(last) = self.last && self.swept_rest_change(last, self.incoming_ink(), brush).is_some() {
                    let at_rest = StrokePoint { position: last.point.position, ..point };
                    return self.feed_modeled_lanes(at_rest, lanes, brush, output);
                }
                return Rect::EMPTY;
            }
            self.rest = None;
            if self.opening() && pose_flow(rest.pose, brush) > 0.0 {
                let opening = self.imprint(rest.pose, brush);
                self.last_contact = Some(opening.dab);
                self.evaluation.last = Some(rest.pose);
                if self.taper.is_some() {
                    output.push(opening.dab);
                    self.record_contact(opening.pose, opening.variant, opening.index, 0, 1, true);
                } else if let Some(path) = &mut self.dry_completion {
                    path.replace_opening(opening.dab);
                }
            }
        } else if self.last.is_none() {
            let damage = self.feed_modeled_lanes(point, lanes, brush, output);
            self.rest = self.last.map(|pose| Rest {
                pose,
                tap_pressure: Some(pose.point.pressure),
            });
            return damage;
        }
        let damage = self.feed_modeled_lanes(point, lanes, brush, output);
        if self.rest_history.front().is_some_and(|first| {
            point.elapsed_micros.saturating_sub(first.elapsed_micros) >= REST_WINDOW_MICROS * 3 / 5
        }) && self
            .rest_history
            .iter()
            .filter(|sample| {
                sample.elapsed_micros > point.elapsed_micros.saturating_sub(REST_WINDOW_MICROS)
            })
            .all(|sample| {
                (sample.position.x - point.position.x).hypot(sample.position.y - point.position.y)
                    < epsilon
            })
        {
            self.rest = self.last.map(|pose| Rest { pose, tap_pressure: None });
        }
        damage
    }

    fn feed_modeled_lanes(
        &mut self, point: StrokePoint, lanes: [f32; 5], brush: &BrushSnapshot, output: &mut Vec<Dab>,
    ) -> Rect {
        let damage = self.feed_point_lanes(point, lanes, brush, output);
        self.update_anchor(brush);
        damage
    }

    fn update_anchor(&mut self, brush: &BrushSnapshot) {
        if !has_completions(brush) {
            return;
        }
        let Some(mut pose) = self.last else {
            return;
        };
        if let Some(emitted) = self.evaluation.last
            && self
                .anchor
                .as_ref()
                .is_none_or(|anchor| emitted.stroke_distance > anchor.pose.stroke_distance)
        {
            self.anchor = Some(Anchor {
                pose: emitted,
                variant: self.rng,
                landing: None,
            });
        }
        pose.point.position = self
            .input
            .causal()
            .and_then(smoothing::PositionSmoother::settled_position)
            .unwrap_or(pose.position());
        if self.anchor.as_ref().is_none_or(|anchor| {
            let distance = (pose.position().x - anchor.pose.position().x)
                .hypot(pose.position().y - anchor.pose.position().y);
            distance >= 1.5 / brush.stabilization.input_scale
                || distance >= 0.25 * self.anchor_radius(anchor, brush)
        }) {
            let variant = if self
                .last_contact
                .is_some_and(|dab| dab.center == pose.position())
            {
                self.rng
            } else {
                random_variant(self.rng)
            };
            self.anchor = Some(Anchor {
                pose,
                variant,
                landing: self.input.causal().and_then(smoothing::PositionSmoother::completion_model).map(Arc::new),
            });
        }
    }

    fn incoming_ink(&self) -> Option<StrokeInk> {
        if self.is_ordered() { self.sample_ink } else { self.sample_ink.or(self.ink_cursor.current) }
    }

    fn swept_rest_change(&self, prev: DynamicPoint, next_ink: Option<StrokeInk>, brush: &BrushSnapshot) -> Option<bool> {
        if !is_swept_contact(brush) { return None; }
        if prev.base_ink.is_none() && next_ink.is_none() { return None; }
        let (a, b) = (pose_ink(prev, brush), next_ink.unwrap_or_else(|| StrokeInk::from_brush(brush)));
        let anchor = a.diameter != b.diameter || (brush.execution != layer_core::BrushExecution::Watercolor && a.tip != b.tip);
        let changed = anchor
            || a.flow.clamp(0.0, 1.0) != b.flow.clamp(0.0, 1.0)
            || (self.allow_tip_colors && brush.follows_live_color() && !colors_equal(a, b, brush));
        changed.then_some(anchor)
    }

    fn feed_point(&mut self, point: StrokePoint, brush: &BrushSnapshot, output: &mut Vec<Dab>) -> Rect {
        self.feed_point_lanes(point, [point.pressure; 5], brush, output)
    }
    fn feed_point_lanes(
        &mut self, point: StrokePoint, lanes: [f32; 5], brush: &BrushSnapshot, output: &mut Vec<Dab>,
    ) -> Rect {
        let ink = self.incoming_ink();
        let current = self.characterize_lanes(point, lanes, ink, brush);
        if self.taper.is_some() && let Some(last) = self.last {
            self.interval_peak = self.interval_peak.max(last.point.pressure);
        }

        let mut damage = Rect::EMPTY;
        let Some(mut last) = self.last else {
            if !self.caches_ready {
                self.init_contact_caches(brush);
            }
            self.last = Some(current);
            if is_swept_contact(brush) && pose_flow(current, brush) <= 0.0 {
                return damage;
            }
            if brush.is_stamp() && self.is_live_silent(current.base_ink, brush) { self.pending_run_start = true; }
            if let Some(radius) = self.landing_radius {
                self.held_imprint = Some(current);
                self.landing = Some((current.position(), radius));
                return damage;
            }
            let gap = self.place_stamp(current, brush, output, &mut damage);
            if !is_swept_contact(brush) { self.distance_until_next = gap; }
            return damage;
        };

        let dx = current.point.position.x - last.point.position.x;
        let dy = current.point.position.y - last.point.position.y;
        let distance = dx.hypot(dy);
        let watercolor_due = brush.execution == layer_core::BrushExecution::Watercolor
            && current.point.pressure > 0.0
            && self.evaluation.last.is_none_or(|emitted| {
                current.point.elapsed_micros.saturating_sub(emitted.point.elapsed_micros) >= 4_000
            });
        if distance <= f32::EPSILON {
            if self.landing.is_some()
                && let Some(held) = &mut self.held_imprint
                && current.point.pressure > held.point.pressure
            {
                *held = current;
            }
            if brush.is_stamp() && self.landing.is_none() && self.is_live_silent(current.base_ink, brush) { self.pending_run_start = true; }
            if watercolor_due {
                self.spacing_credit = None;
                self.distance_until_next = self.place_stamp(current, brush, output, &mut damage);
            } else if brush.plain_dry_ink_contact() {
                if pose_flow(last, brush) > 0.0 {
                    self.flush_pending_before_rest(last, brush, output, &mut damage);
                }
                if pose_flow(current, brush) > 0.0
                    && self.speed_known
                    && self.evaluation.last.is_none_or(|emitted| current.point.pressure > emitted.point.pressure + 0.02)
                {
                    if is_uniform_dry(brush) && !self.uniform_changing && current.base_ink.is_some()
                        && (pose_flow(current, brush) != brush.flow.clamp(0., 1.)
                            || !colors_equal(pose_ink(current, brush), StrokeInk::from_brush(brush), brush)
                            || (brush.execution != layer_core::BrushExecution::Watercolor && !pose_ink(current, brush).tip.is_empty()))
                    {
                        self.uniform_changing = true;
                    }
                    self.place_stamp(current, brush, output, &mut damage);
                }
            } else if self.swept_rest_change(last, current.base_ink, brush).is_some()
                && pose_flow(last, brush) > 0.0
            {
                self.flush_pending_before_rest(last, brush, output, &mut damage);
            }
            self.note_silent_push(current, brush);
            self.last = Some(current);
            return damage;
        }

        if is_swept_contact(brush) {
            self.append_swept(last, current, brush, output, &mut damage);
            self.last = Some(current);
            return damage;
        }

        if last.stroke_distance == 0.0 && brush.is_stamp() {
            last.direction_turns = current.direction_turns;
            last.direction_unwrapped = current.direction_unwrapped;
            last.speed = current.speed;
        }
        self.release_imprint(Some(last), brush, output, &mut damage);
        let mut seg_start = last;
        if brush.stamp_grain_eligibility().follows_stroke()
            && last.stroke_distance > 0.0
            && layer_core::is_stroke_reversal(
                last.direction_unwrapped * std::f32::consts::TAU,
                current.direction_unwrapped * std::f32::consts::TAU,
            )
        {
            seg_start.direction_turns = current.direction_turns;
            seg_start.direction_unwrapped = current.direction_unwrapped;
        }
        let (down, mut emitted) = (self.base_down_ink(brush), 0);
        if brush.is_stamp() && self.is_live_silent(seg_start.base_ink, brush) { self.pending_run_start = true; }
        let d_down = brush.resolved_diameter();
        let (d_from, d_to) = (self.local_diameter(seg_start.base_ink, brush), self.local_diameter(current.base_ink, brush));
        let variable_size = brush.is_stamp() || brush.execution == layer_core::BrushExecution::Watercolor;
        if variable_size && (self.spacing_credit.is_some() || self.size_changed || d_from != d_to || d_from != d_down) {
            self.size_changed = true;
            let mut credit = self.spacing_credit.unwrap_or_else(|| {
                if self.last_spacing_gap > 0.0 { (1.0 - f64::from(self.distance_until_next) / f64::from(self.last_spacing_gap)).clamp(0.0, 1.0) } else { 0.0 }
            });
            let len = f64::from(distance);
            let (r0, r1, d_lo, d_hi, ks, kn) = self.diameter_knots_for(seg_start.base_ink, current.base_ink, len, brush);
            let offset = f64::from(brush.path.spacing_offset_px.max(0.0));
            let floor = f64::from(if brush.wet_mix.mix_as_one { MIX_AS_ONE_MIN_DAB_DISTANCE } else { MIN_DAB_DISTANCE });
            let mut u = 0.0_f64;
            while u < len && !self.budget_exceeded {
                let scale = f64::from(self.last_size_scale) * f64::from(self.last_spacing_factor.max(0.005));
                let raw_g = |x: f64| (r0 + (r1 - r0) * (x / len)).clamp(d_lo, d_hi) * scale + offset;
                let Some(hit) = ks[..kn].windows(2).find_map(|w| {
                    let (p0, p1) = (w[0].max(u), w[1]);
                    (p1 > p0).then(|| advance_floored_credit(&mut credit, raw_g(p0), raw_g(p1), floor, p0, p1)).flatten()
                }) else { break; };
                if emitted >= MAX_DABS_PER_SEGMENT { credit = 1.0; break; }
                u = hit.min(len);
                let mut pose = interpolate(seg_start, current, (u / len) as f32, down, self.space);
                pose.stroke_diameters = seg_start.stroke_diameters + self.phase_credit(seg_start.base_ink, pose.base_ink, u as f32, brush);
                self.place_stamp(pose, brush, output, &mut damage);
                emitted += 1;
            }
            self.spacing_credit = Some(credit.clamp(0.0, 1.0));
            self.distance_until_next = ((1.0 - credit).max(0.0) * f64::from(self.last_spacing_gap)) as f32;
        } else {
            let mut traveled = self.distance_until_next;
            while traveled <= distance && emitted < MAX_DABS_PER_SEGMENT && !self.budget_exceeded {
                traveled += self.place_stamp(interpolate(seg_start, current, traveled / distance, down, self.space), brush, output, &mut damage);
                emitted += 1;
            }
            self.distance_until_next = (traveled - distance).max(0.0);
        }
        if emitted == 0 && !self.budget_exceeded && watercolor_due {
            self.spacing_credit = None;
            self.distance_until_next = self.place_stamp(current, brush, output, &mut damage);
        }
        if brush.is_stamp() && self.is_live_silent(current.base_ink, brush) { self.pending_run_start = true; }
        self.note_silent_push(current, brush);
        self.last = Some(current);
        damage
    }

    fn note_silent_push(&mut self, current: DynamicPoint, brush: &BrushSnapshot) {
        if brush.execution == layer_core::BrushExecution::Liquify
            && brush.deform.mode == layer_core::LiquifyMode::Push
            && liquify_deform_base(current, brush) <= 0.0
        {
            self.evaluation.last = Some(current);
        }
    }

    fn note_liquify_terminal(&mut self, evaluated: &EvaluatedDab, brush: &BrushSnapshot) {
        if brush.execution == layer_core::BrushExecution::Liquify {
            self.liquify_terminal = Some(LiquifyTerminal {
                pose: evaluated.pose, dab: evaluated.dab, variant: evaluated.variant, index: evaluated.index,
            });
        }
    }

    fn break_silent_link(&mut self, output: &mut Vec<Dab>, damage: &mut Rect) {
        if let Some(path) = &mut self.dry_completion {
            for dab in path.finish() {
                if !self.consume_dab_budget() { break; }
                include_dab(damage, dab);
                output.push(dab);
            }
        }
        (self.last_contact, self.evaluation.last) = (None, None);
    }

    fn anchor_run_start(&mut self, pose: DynamicPoint, brush: &BrushSnapshot) {
        let saved = (self.rng, self.dab_index);
        let evaluated = self.eval_dab(pose, brush, true);
        (self.rng, self.dab_index) = saved;
        let mut dab = evaluated.dab;
        connect_contact(None, &mut dab, if has_completions(brush) { ContactLink::Pose } else { self.contact_link });
        self.last_contact = Some(dab);
        if has_completions(brush)
            && let Some(path) = &mut self.dry_completion
        {
            let _ = path.append(dab);
        }
        self.record_contact(evaluated.pose, evaluated.variant, evaluated.index, 0, 0, true);
    }

    /// Swept contacts already cover the space between poses. Keep modeled input
    /// vertices only when their path or pose matters, instead of inserting stamps
    /// at a pressure-dependent distance. Decisions depend on input, not frames.
    fn append_swept(
        &mut self,
        last: DynamicPoint,
        current: DynamicPoint,
        brush: &BrushSnapshot,
        output: &mut Vec<Dab>,
        damage: &mut Rect,
    ) {
        let start = self.evaluation.last.unwrap_or(last);
        let any_live_ink = start.base_ink.is_some() || last.base_ink.is_some() || current.base_ink.is_some();
        let (start_flow, last_flow, current_flow) = (pose_flow(start, brush), pose_flow(last, brush), pose_flow(current, brush));
        let depart_flow = if last.stroke_distance <= start.stroke_distance { last_flow } else { start_flow };
        if depart_flow <= 0.0 && last_flow <= 0.0 && current_flow <= 0.0 {
            self.break_silent_link(output, damage);
            return;
        }
        let base = brush.resolved_diameter();
        let (current_base, start_base) = (pose_diameter(current, brush), pose_diameter(start, brush));
        let reference = if current_base != base || start_base != base { current_base.max(start_base) } else { brush.reference_diameter() };
        let radius = self.last_contact.map_or(reference * 0.5, |dab| {
            if brush.contact.is_some_and(|c| c.rectangular) {
                0.0
            } else {
                dab.radii[0].min(dab.radii[1])
            }
        });
        let tolerance = (radius * 0.01).max(0.25);
        let traveled = f64::from((current.stroke_distance - start.stroke_distance).max(0.));
        let path_tolerance = if brush.stabilization.strength > 0. {
            f64::from(tolerance).min((0.05 / f64::from(brush.stabilization.input_scale).max(1e-6)).max(f64::from(radius) * 0.01))
        } else { f64::from(tolerance) };
        let dx = f64::from(current.position().x) - f64::from(start.position().x);
        let dy = f64::from(current.position().y) - f64::from(start.position().y);
        let error2 = (traveled * traveled - dx * dx - dy * dy).max(0.) * 0.25;
        let pressure_change = (current.point.pressure - start.point.pressure).abs()
            * reference * 0.5;
        let size_change = (current_base - start_base).abs() * 0.5;
        let flow_changed = current_flow != start_flow || current_flow != depart_flow;
        let color_changed = any_live_ink && {
            let (si, li, ci) = (pose_ink(start, brush), pose_ink(last, brush), pose_ink(current, brush));
            let di = if last.stroke_distance <= start.stroke_distance { li } else { si };
            !colors_equal(ci, si, brush) || !colors_equal(ci, di, brush)
        };
        let tip_changed = any_live_ink && brush.execution != layer_core::BrushExecution::Watercolor && {
            let (st, lt, ct) = (pose_ink(start, brush).tip, pose_ink(last, brush).tip, pose_ink(current, brush).tip);
            ct != st || ct != lt
        };
        let tilt_change = (current.point.tilt[0] - start.point.tilt[0])
            .hypot(current.point.tilt[1] - start.point.tilt[1]);
        let twist_change = (current.point.twist - start.point.twist + std::f32::consts::PI)
            .rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        let pose_changed = pressure_change > tolerance
            || size_change > tolerance
            || flow_changed
            || color_changed
            || tip_changed
            || tilt_change > 0.04
            || twist_change.abs() > 0.04;
        if (error2 > path_tolerance.powi(2) || pose_changed)
            && last.stroke_distance > start.stroke_distance
        {
            if start_flow <= 0.0 && last_flow <= 0.0 {
                self.break_silent_link(output, damage);
            } else if last_flow > 0.0 {
                self.place_stamp(last, brush, output, damage);
            }
        }

        let mut start = self.evaluation.last.unwrap_or(last);
        if self.evaluation.last.is_some_and(|e| e.stroke_distance == last.stroke_distance)
            && self.swept_rest_change(start, last.base_ink, brush) == Some(true)
            && pose_flow(last, brush) > 0.0
        {
            self.anchor_run_start(last, brush);
            start = self.evaluation.last.unwrap_or(last);
        }
        let depart_ink = any_live_ink.then(|| {
            if last.stroke_distance <= start.stroke_distance { pose_ink(last, brush) } else { pose_ink(start, brush) }
        });
        let depart_flow = depart_ink.map_or(brush.flow.clamp(0.0, 1.0), |ink| ink.flow.clamp(0.0, 1.0));
        if depart_flow <= 0.0 && current_flow <= 0.0 {
            self.break_silent_link(output, damage);
            return;
        }
        let span_len = (current.stroke_distance - start.stroke_distance).max(0.0);
        let delta_flow = (current_flow - depart_flow).abs();
        let delta_color = depart_ink.map_or(0.0, |di| ink_color_delta_255(self.space, di, pose_ink(current, brush), brush));
        let uniform = is_uniform_dry(brush);
        let pieces = if uniform && (delta_flow > 0.0 || delta_color > 0.0) && span_len >= 1.0 {
            let by_flow = if delta_flow > 0.0 { ((100.0 * f64::from(delta_flow) - 1e-4).ceil().max(1.0) as usize).max(1) } else { 1 };
            let by_color = if delta_color > 0.0 { ((delta_color * 0.5 - 1e-4).ceil().max(1.0) as usize).max(1) } else { 1 };
            16usize.min(((f64::from(span_len) + 1e-6).floor() as usize).max(1)).min(by_flow.max(by_color))
        } else { 1 };
        if span_len >= (reference * 0.5).max(4.)
            || pose_changed
            || self.last_contact.is_none()
        {
            if pieces == 1 && current_flow <= 0.0 {
                self.break_silent_link(output, damage);
                return;
            }
            if uniform && !self.uniform_changing && any_live_ink
                && (flow_changed || color_changed || tip_changed
                    || current_flow != brush.flow.clamp(0., 1.)
                    || !colors_equal(pose_ink(current, brush), StrokeInk::from_brush(brush), brush)
                    || (brush.execution != layer_core::BrushExecution::Watercolor && !pose_ink(current, brush).tip.is_empty()))
            {
                self.uniform_changing = true;
            }
            let from = DynamicPoint { base_ink: depart_ink.or(start.base_ink), ..start };
            if self.last_contact.is_none() {
                if depart_flow <= 0.0 || has_completions(brush) { self.anchor_run_start(from, brush); }
                else { self.place_stamp(from, brush, output, damage); }
            }
            if pieces > 1 {
                let (saved, mut advanced) = ((self.rng, self.dab_index), (self.rng, self.dab_index));
                for piece in 1..=pieces {
                    if self.budget_exceeded { break; }
                    let pose = if piece == pieces { current } else { interpolate(from, current, piece as f32 / pieces as f32, self.base_down_ink(brush), self.space) };
                    if pose_flow(pose, brush) <= 0.0 {
                        self.break_silent_link(output, damage);
                    } else {
                        (self.rng, self.dab_index) = saved;
                        self.place_stamp(pose, brush, output, damage);
                        advanced = (self.rng, self.dab_index);
                    }
                }
                (self.rng, self.dab_index) = advanced;
            } else {
                self.place_stamp(current, brush, output, damage);
            }
        } else if has_completions(brush)
            && let Some(path) = &mut self.dry_completion
        {
            for dab in path.advance(current.position()) {
                include_dab(damage, dab);
                output.push(dab);
            }
        }
    }

    pub fn generate(stroke: &Stroke, space: RgbSpace, output: &mut Vec<Dab>) -> Rect {
        Self::generate_bounded(stroke, space, output, None).0
    }

    pub fn generate_bounded(
        stroke: &Stroke, space: RgbSpace, output: &mut Vec<Dab>, max_dabs: Option<usize>,
    ) -> (Rect, Option<f32>) {
        let mut generator = Self::new(space);
        generator.reset_for_replay(stroke);
        generator.set_dab_budget(max_dabs);
        let start = output.len();
        let (mut done_pts, mut exceeded) = (0usize, false);
        let damage = generator.append_points_with_ink_checked(
            &stroke.points, 0, stroke.ink_changes.as_deref().unwrap_or(&[]), &stroke.rests, &stroke.brush, stroke.pen_up, output, |g, out| {
                let total = (out.len() - start) + g.pending_second_dabs();
                if g.budget_exceeded() || max_dabs.is_some_and(|cap| total > cap) {
                    exceeded = true;
                    return false;
                }
                done_pts += 1;
                true
            },
        );
        if exceeded {
            generator.drain_second_preview(output);
            let share = ((done_pts as f32 - 0.5).max(0.5) / stroke.points.len().max(1) as f32).clamp(1e-4, 1.0);
            return (damage, Some(share));
        }
        let damage = damage.union(generator.finish(&stroke.brush, output));
        let damage = if generator.shape_final(&stroke.brush, output, start) { damage.union(damage_for_dabs(&output[start..])) } else { damage };
        let damage = damage.union(generator.drain_second(output));
        let share = max_dabs.filter(|&cap| output.len() - start > cap).map(|_| 1.0);
        (damage, share)
    }

    /// Close the last sub-spacing segment using the final pressure/pose. This
    /// matters for a pointed lift: copying the preceding large dab rounds it off.
    pub(crate) fn finish(&mut self, brush: &BrushSnapshot, output: &mut Vec<Dab>) -> Rect {
        let damage = self.finish_contact(brush, output);
        let tail = self.momentum(brush);
        let damage = damage.union(damage_for_dabs(&tail));
        output.extend(tail);
        damage
    }

    pub(crate) fn momentum(&self, brush: &BrushSnapshot) -> Vec<Dab> {
        if brush.execution != layer_core::BrushExecution::Liquify || brush.deform.momentum <= 0.
            || brush.deform.mode == layer_core::LiquifyMode::Reconstruct { return Vec::new(); }
        let (last, contact, nominal_diameter) = if self.liquify_edited {
            let Some(mut last) = self.last else { return Vec::new(); };
            if let Some(ink) = self.spray_rest.and_then(|r| r.ink) {
                last.base_ink = Some(ink);
            }
            let contact = match self.liquify_terminal {
                Some(term) if term.pose == last => term.dab,
                term => {
                    let (variant, index) = term.map_or((self.rng, self.dab_index), |t| (t.variant, t.index));
                    let mut evaluation = self.evaluation;
                    self.evaluate_variant(&mut evaluation, last, brush, variant, index, None).dab
                }
            };
            if contact.material[3] <= 0.0
                || (brush.deform.mode == layer_core::LiquifyMode::Edge && contact.previous_contact[2..] == [0.; 2])
                || (brush.deform.mode == layer_core::LiquifyMode::Crystals && 12. * brush.deform.distortion * contact.material[3] < 0.5)
            {
                return Vec::new();
            }
            (last, contact, self.local_diameter(last.base_ink, brush))
        } else {
            let (Some(last), Some(contact)) = (self.last, self.last_contact) else { return Vec::new(); };
            (last, contact, brush.resolved_diameter())
        };
        let count = (36. * brush.deform.momentum).ceil() as u32;
        let duration = count as f32 / 60.;
        let travel = (last.speed * duration * 0.5).min(nominal_diameter * brush.deform.momentum);
        let angle = last.direction_turns * std::f32::consts::TAU;
        let motion = [angle.cos() * travel / count as f32, angle.sin() * travel / count as f32];
        if brush.deform.mode == layer_core::LiquifyMode::Push && travel < 0.001 { return Vec::new(); }
        (0..count).map(|i| {
            let mut dab = contact;
            dab.center = Point { x: last.point.position.x + motion[0] * (i + 1) as f32,
                y: last.point.position.y + motion[1] * (i + 1) as f32 };
            dab.motion = motion;
            dab.material[3] *= (1. - (i as f32 + 0.5) / count as f32).powi(2)
                * 36. * brush.deform.momentum / count as f32;
            dab.previous_contact[0] = layer_core::liquify::substeps(brush.deform.mode, dab.radii,
                dab.hardness, dab.material[3], dab.motion) as f32;
            dab.previous_contact[1] = (self.dab_index.wrapping_add(i) & 0x00ff_ffff) as f32;
            dab
        }).collect()
    }

    pub(crate) fn finish_contact(&mut self, brush: &BrushSnapshot, output: &mut Vec<Dab>) -> Rect {
        let mut damage = self.finish_contact_self(brush, output);
        if let Some(second) = self.second.as_mut() {
            let mut raw = std::mem::take(&mut second.scratch);
            raw.clear();
            second.generator.finish_contact(&second.brush, &mut raw);
            push_second_raw(self.space, self.color_shift, second, &mut raw, &mut self.second_hits);
            second.scratch = raw;
            let (tapered, expands) = (second.generator.taper.is_some(), second.join.paints_outside_main());
            if tapered { damage = damage.union(self.flush_staged_second()); }
            else if expands { damage = damage.union(damage_for_dabs(&self.second_hits)); }
        }
        damage
    }

    fn flush_staged_second(&mut self) -> Rect {
        let Some(second) = self.second.as_mut().filter(|s| s.generator.taper.is_some() && !s.staged_taper.is_empty()) else { return Rect::EMPTY; };
        let mut staged = std::mem::take(&mut second.staged_taper);
        second.generator.shape_final(&second.brush, &mut staged, 0);
        let base = self.second_hits.len();
        let (space, shift, pigment) = (self.space, self.color_shift, second.parent_pigment.as_deref());
        self.second_hits.extend(staged.into_iter().map(|dab| second_hit_from(space, shift, pigment, dab)));
        if second.join.paints_outside_main() { damage_for_dabs(&self.second_hits[base..]) } else { Rect::EMPTY }
    }

    fn finish_contact_self(&mut self, brush: &BrushSnapshot, output: &mut Vec<Dab>) -> Rect {
        let mut damage = if self.is_ordered() { self.run_ordered(None, true, brush, output) } else { Rect::EMPTY };
        if self.path.taper.is_some() {
            damage = damage.union(self.finish_ordered_taper(brush, output));
        }
        if let Some(fg) = self.path.first_group.take() {
            let slice = if self.path.moved { &fg.dabs[..] } else { &fg.dabs[..1.min(fg.dabs.len())] };
            for &d in slice { include_dab(&mut damage, d); output.push(d); }
        }
        if has_completions(brush) && self.rest.is_some() {
            return damage.union(self.finish_lift(brush, output));
        }
        if let Some(m) = self.input.causal_mut().and_then(smoothing::PositionSmoother::take_completion_model) {
            damage = damage.union(self.append_continuation_self(m.endpoint(), brush, &m, output));
        }
        damage = damage.union(self.flush_contact_self(brush, output));
        if let Some(path) = &mut self.dry_completion {
            for dab in path.finish() {
                include_dab(&mut damage, dab);
                output.push(dab);
            }
        }
        if let Some(corners) = &mut self.corners {
            corners.finish(f64::from(brush.corner_sharpness), &mut self.corner_points);
            self.flush_corner_points(output, &mut damage);
        }
        if brush.execution == layer_core::BrushExecution::Liquify
            && brush.deform.momentum > 0.
            && brush.deform.mode != layer_core::LiquifyMode::Reconstruct
            && let Some(rest) = self.spray_rest
        {
            let owned = self.timed_entries.take();
            let entries = owned.as_deref().unwrap_or(&[]);
            let _ = self.take_timed_ink(entries, rest.start_sample, rest.emitted, 0, rest.ink, brush);
            self.timed_entries = owned;
        }
        damage
    }

    fn place_stamp(
        &mut self, pose: DynamicPoint, brush: &BrushSnapshot, output: &mut Vec<Dab>, damage: &mut Rect,
    ) -> f32 {
        self.place_stamp_taper(pose, None, brush, output, damage)
    }
    fn place_stamp_taper(
        &mut self, pose: DynamicPoint, taper: Option<ordered_taper::TaperQuery<'_>>,
        brush: &BrushSnapshot, output: &mut Vec<Dab>, damage: &mut Rect,
    ) -> f32 {
        let silent = (brush.is_stamp() || brush.execution == layer_core::BrushExecution::Smudge)
            && self.is_live_silent(pose.base_ink, brush);
        if silent && brush.is_stamp() && self.is_ordered() { self.pending_run_start = true; return 0.0; }
        let prev_pose = self.evaluation.last;
        let evaluated = self.eval_dab_taper(pose, brush, true, taper);
        self.note_liquify_terminal(&evaluated, brush);
        let gap = spacing_for(evaluated.dab, evaluated.spacing, brush.path.spacing_offset_px, brush.wet_mix.mix_as_one);
        if !is_swept_contact(brush) {
            self.last_spacing_gap = gap;
            self.last_spacing_factor = evaluated.spacing;
            self.last_size_scale = (evaluated.dab.radii[0] * 2.0) / self.local_diameter(pose.base_ink, brush).max(0.01);
        }
        if silent {
            if brush.is_stamp() { self.pending_run_start = true; }
            return gap;
        }
        self.emit_contacts(evaluated, prev_pose, brush, output, damage);
        gap
    }

    fn release_imprint(&mut self, moving: Option<DynamicPoint>, brush: &BrushSnapshot, output: &mut Vec<Dab>, damage: &mut Rect) {
        self.landing = None;
        if let Some(held) = self.held_imprint.take() {
            let pose = moving.map_or(held, |m| DynamicPoint {
                direction_turns: m.direction_turns, direction_unwrapped: m.direction_unwrapped, speed: m.speed, ..held
            });
            self.spacing_credit = None;
            self.distance_until_next = self.place_stamp(pose, brush, output, damage);
        }
    }

    pub(super) fn begin_second_taper(&mut self) {
        if let Some(second) = self.second.as_mut() {
            second.generator.begin_taper(&second.brush);
        }
    }

    pub(crate) fn pending_second_dabs(&self) -> usize {
        self.second_hits.len() + self.second.as_ref().map_or(0, |s| s.staged_taper.len())
    }

    fn reserve_second_budget(&mut self) -> bool {
        if self.budget_exceeded { return false; }
        let pending = self.pending_second_dabs();
        let Some(second) = self.second.as_mut() else { return false; };
        if let Some(limit) = self.dab_budget {
            if self.budget_emitted.saturating_add(pending) >= limit { self.budget_exceeded = true; return false; }
            second.generator.dab_budget = Some(limit.saturating_sub(self.budget_emitted));
        }
        true
    }

    fn forward_second(&mut self, f: impl FnOnce(&mut SecondGenerator, &[layer_core::TimedInkChange], &mut Vec<Dab>) -> Rect) -> Rect {
        if !self.reserve_second_budget() { return Rect::EMPTY; }
        let Some(second) = self.second.as_mut() else { return Rect::EMPTY; };
        let schedule = self.timed_entries.as_deref().unwrap_or(&[]);
        let mut raw = std::mem::take(&mut second.scratch);
        raw.clear();
        f(second, schedule, &mut raw);
        let before = self.second_hits.len();
        push_second_raw(self.space, self.color_shift, second, &mut raw, &mut self.second_hits);
        second.scratch = raw;
        if second.join.paints_outside_main() {
            damage_for_dabs(&self.second_hits[before..])
        } else {
            Rect::EMPTY
        }
    }

    fn forward_second_rest(&mut self, silence_micros: u32) -> Option<Rect> {
        if !self.reserve_second_budget() { return None; }
        let second = self.second.as_mut()?;
        let schedule = self.timed_entries.as_deref().unwrap_or(&[]);
        let mut raw = std::mem::take(&mut second.scratch);
        raw.clear();
        let emitted = second.generator.append_rest_with(silence_micros, &second.brush, Some(schedule), &mut raw);
        let before = self.second_hits.len();
        if emitted.is_some() {
            push_second_raw(self.space, self.color_shift, second, &mut raw, &mut self.second_hits);
        }
        second.scratch = raw;
        emitted?;
        Some(if second.join.paints_outside_main() {
            damage_for_dabs(&self.second_hits[before..])
        } else {
            Rect::EMPTY
        })
    }

    pub(crate) fn path_diameters(&self, brush: &BrushSnapshot) -> f32 {
        self.last.map_or(0., |last| if self.size_changed { last.stroke_diameters } else { last.stroke_distance / brush.diameter.max(0.01) })
    }

    pub(crate) fn drain_second(&mut self, output: &mut Vec<Dab>) -> Rect {
        let expands = self.second.as_ref().is_some_and(|s| s.join.paints_outside_main());
        let damage = if expands { damage_for_dabs(&self.second_hits) } else { Rect::EMPTY };
        output.append(&mut self.second_hits);
        damage
    }

    pub(crate) fn drain_second_preview(&mut self, output: &mut Vec<Dab>) {
        self.flush_staged_second();
        self.drain_second(output);
    }

    pub(crate) fn flush_contact(&mut self, brush: &BrushSnapshot, output: &mut Vec<Dab>) -> Rect {
        let damage = self.flush_contact_self(brush, output);
        let sec = self.forward_second(|s, _, out| s.generator.flush_contact(&s.brush, out));
        damage.union(sec)
    }

    fn flush_contact_self(&mut self, brush: &BrushSnapshot, output: &mut Vec<Dab>) -> Rect {
        let mut damage = Rect::EMPTY;
        self.release_imprint(None, brush, output, &mut damage);
        if !is_swept_contact(brush) {
            return damage;
        }
        let (Some(last), Some(dab)) = (self.last, self.last_contact) else {
            return damage;
        };
        if (last.position().x - dab.center.x).hypot(last.position().y - dab.center.y) > 0.0001
            && pose_flow(last, brush) > 0.0
        {
            self.place_stamp(last, brush, output, &mut damage);
        }
        damage
    }

    pub(crate) fn modeled_position(&self) -> Option<Point> {
        self.last.map(|point| point.point.position)
    }

    /// Unless the preview from `start` already reaches the endpoint, add one
    /// preview-only contact centered exactly there without advancing the
    /// committed generator or its random sequence.
    pub(crate) fn reach_endpoint(&self, endpoint: Point, start: usize, exact: bool, brush: &BrushSnapshot, output: &mut Vec<Dab>) {
        if !(exact && output.last().is_none_or(|dab| dab.center != endpoint)) && dabs_cover_point(&output[start..], endpoint) {
            return;
        }
        let Some(mut dab) = self.last_contact else {
            return;
        };
        let incoming = incoming_heading(&dab, self.contact_link);
        let linked = dab.previous[0] > 0.0;
        let modeled = if linked {
            dab.previous = [dab.radii[0], dab.radii[1], dab.rotation[0], dab.rotation[1]];
            dab.previous_contact = dab.contact;
            dab.center
        } else {
            self.modeled_position().unwrap_or(endpoint)
        };
        dab.center = endpoint;
        dab.motion = [endpoint.x - modeled.x, endpoint.y - modeled.y];
        if dab.motion == [0.; 2] { return; }
        if linked && self.contact_link != ContactLink::Pose {
            extend_link(incoming, &mut dab, brush.resolved_diameter(), self.contact_link);
        }
        output.push(dab);
    }

    #[cfg(test)]
    fn characterize(&mut self, point: StrokePoint) -> DynamicPoint {
        self.characterize_lanes(point, [point.pressure; 5], None, &BrushSnapshot::default())
    }

    fn characterize_lanes(&mut self, point: StrokePoint, response_lanes: [f32; 5], base_ink: Option<StrokeInk>, brush: &BrushSnapshot) -> DynamicPoint {
        let (d_ref, was_changed) = (brush.resolved_diameter(), self.size_changed);
        if base_ink.is_some() && self.local_diameter(base_ink, brush) != d_ref { self.size_changed = true; }
        if !was_changed && self.size_changed && let Some(last) = self.last.as_mut() { last.stroke_diameters = last.stroke_distance / d_ref; }
        let Some(last) = self.last else { return dyn_pt(point, response_lanes, 0.0, 0.0, 0.0, base_ink); };
        let dx = point.position.x - last.point.position.x;
        let dy = point.position.y - last.point.position.y;
        let distance = dx.hypot(dy);
        let micros = point
            .elapsed_micros
            .saturating_sub(last.point.elapsed_micros);
        let seconds = micros as f32 / 1_000_000.0;
        if seconds > 0.0 {
            let instantaneous = distance / seconds;
            self.filtered_speed = if self.speed_known {
                let retained = (-seconds / SPEED_FILTER_SECONDS).exp();
                retained.mul_add(self.filtered_speed, (1.0 - retained) * instantaneous)
            } else {
                self.speed_known = true;
                instantaneous
            };
        }
        let (direction_turns, direction_unwrapped) = if distance > f32::EPSILON {
            let turns = (dy.atan2(dx) / std::f32::consts::TAU).rem_euclid(1.0);
            let unwrapped = mix_angle_unwrapped(last.direction_unwrapped, turns, 1.0, 1.0);
            if self.initial_direction.is_none() {
                self.initial_direction = Some(unwrapped);
            }
            (turns, unwrapped)
        } else {
            (last.direction_turns, last.direction_unwrapped)
        };
        let stroke_diameters = if self.size_changed { last.stroke_diameters + self.phase_credit(last.base_ink, base_ink, distance, brush) } else { 0.0 };
        DynamicPoint {
            point,
            response_lanes,
            speed: self.filtered_speed,
            direction_turns,
            direction_unwrapped,
            stroke_distance: last.stroke_distance + distance,
            stroke_diameters,
            base_ink,
        }
    }

    fn stabilize(&mut self, point: StrokePoint, brush: &BrushSnapshot, field: Option<&dyn PositionField>) -> StrokePoint {
        if has_completions(brush)
            && self.opening()
            && let Some(rest) = &mut self.rest
            && let Some(peak) = rest.tap_pressure
        {
            let center = rest.pose.position();
            if (point.position.x - center.x).hypot(point.position.y - center.y)
                < rest_radius(brush)
            {
                if point.pressure - peak > REST_PRESSURE_STEP {
                    rest.tap_pressure = Some(point.pressure);
                }
            } else {
                rest.tap_pressure = None;
            }
        }
        let (mut position, mut pressure) = if let Some(field) = field {
            if let Some(s) = self.input.causal_mut() { s.observe(point); }
            let time = f64::from(point.elapsed_micros) * 1e-6;
            field.sample(time)
        } else if let Some(s) = self.input.causal_mut() {
            s.append(point, &brush.stabilization)
        } else {
            (point.position, point.pressure)
        };
        if let Some((origin, _)) = self.landing {
            (position, pressure) = (origin, point.pressure);
        }
        self.stabilize_pose(StrokePoint { pressure, ..point }, brush, position)
    }

    fn stabilize_pose(
        &mut self,
        point: StrokePoint,
        brush: &BrushSnapshot,
        position: Point,
    ) -> StrokePoint {
        let Some(last) = self.stabilized_input else {
            let point = StrokePoint { position, ..point };
            self.stabilized_input = Some(point);
            return point;
        };
        let pressure_response =
            (1.0 - brush.stabilization.pressure_smoothing * 0.92).clamp(0.04, 1.0);
        let pressure = last.pressure + (point.pressure - last.pressure) * pressure_response;
        let stabilized = StrokePoint {
            position,
            pressure,
            tilt: [
                point.tilt[0],
                point.tilt[1],
            ],
            twist: point.twist.rem_euclid(std::f32::consts::TAU),
            elapsed_micros: point.elapsed_micros,
        };
        self.stabilized_input = Some(stabilized);
        stabilized
    }

    fn evaluate(&mut self, point: DynamicPoint, brush: &BrushSnapshot) -> EvaluatedDab {
        self.eval_dab(point, brush, true)
    }

    fn eval_dab(&mut self, point: DynamicPoint, brush: &BrushSnapshot, commit: bool) -> EvaluatedDab {
        self.eval_dab_taper(point, brush, commit, None)
    }

    fn eval_dab_taper(
        &mut self, point: DynamicPoint, brush: &BrushSnapshot, commit: bool,
        taper: Option<ordered_taper::TaperQuery<'_>>,
    ) -> EvaluatedDab {
        let dab_index = self.dab_index;
        let variant = if brush.is_stamp() {
            stamp_dab_seed(self.stroke_seed, dab_index, 0)
        } else {
            self.next_random()
        };
        self.dab_index = self.dab_index.wrapping_add(1);
        let mut evaluation = if commit { self.evaluation } else { Evaluation { last: Some(point), ..self.evaluation } };
        let evaluated = self.evaluate_variant_taper(&mut evaluation, point, brush, variant, dab_index, None, taper);
        if commit { self.evaluation = evaluation; }
        evaluated
    }

    fn rule_inputs(&self, point: DynamicPoint, brush: &BrushSnapshot, variant: u32, dab_index: u32) -> RuleInputs<'_> {
        let lean = point.point.tilt[0].hypot(point.point.tilt[1]);
        let diameter = self.local_diameter(point.base_ink, brush);
        RuleInputs { stroke: self, point, lean, variant, dab_index, diameter, steady: self.steady }
    }

    fn mapped_values(&self, inputs: &RuleInputs<'_>, brush: &BrushSnapshot, transfer: Option<Transfer>) -> Registers {
        let tip = self.live_tip(inputs.point);
        let (mut scatter_path, mut scatter_reg, mut skip_scatter, mut shift) =
            ([brush.path.jitter_along, brush.path.jitter_across], [0.0; 2], 0u8, brush.path.shift);
        if let Some(tip) = tip.filter(|t| brush.is_stamp() && t.has_placement()) {
            for (i, t) in [BrushTarget::ScatterAlong, BrushTarget::ScatterAcross].into_iter().enumerate() {
                if let Some(v) = tip.scatter(i) {
                    if brush.scatter_by_rule(t) { (scatter_path[i], scatter_reg[i], skip_scatter) = (0.0, v, skip_scatter | (1 << i)); } else { scatter_path[i] = v; }
                }
                if let Some(v) = tip.shift(i) { shift[i] = v; }
            }
        }
        let angle = tip.and_then(layer_core::StrokeInkTip::angle).unwrap_or(brush.angle_radians);
        let mut values = Registers {
            diameter: inputs.diameter,
            opacity: 1.,
            flow: 1.,
            hardness: tip.filter(|_| brush.supports_live_hardness()).and_then(layer_core::StrokeInkTip::hardness).unwrap_or(brush.hardness),
            spacing: brush.spacing,
            aspect: tip.and_then(layer_core::StrokeInkTip::aspect).unwrap_or(brush.aspect),
            rotation: angle,
            steady_rotation: angle,
            scatter_along: scatter_reg[0],
            scatter_across: scatter_reg[1],
            hue: 0.0,
            saturation: 0.0,
            lightness: 0.0,
            secondary_color: 0.0,
            grain_depth: brush.grain.as_ref().map_or(0.0, |grain| grain.depth),
            grain_fill_gaps: brush.grain.as_ref().map_or(1.0, |grain| grain.contact_fill),
            grain_interior_streaks: brush.grain.as_ref().map_or(0.0, |grain| grain.interior_streaks),
            grain_edge_softness: brush.grain.as_ref().map_or(layer_core::DEFAULT_EDGE_SOFTNESS, |grain| grain.edge_softness),
            grain_texture_width: brush.grain.as_ref().map_or(1.0, |grain| grain.texture_width),
            pull: brush.wet_mix.pull,
            deposit: brush.wet_mix.charge,
            dilution: brush.wet_mix.dilution,
            deform_strength: (if brush.execution == layer_core::BrushExecution::Liquify {
                liquify_deform_base(inputs.point, brush)
            } else { brush.deform.strength })
                * (1.0 - brush.deform.pressure + brush.deform.pressure * inputs.point.point.pressure),
            count: f32::from(brush.shape.count),
            shift,
            scatter_path,
        };
        if skip_scatter == 0 { inputs.apply(brush, &brush.mappings, &mut values, transfer); }
        else { inputs.apply_rules::<true>(brush, &brush.mappings, &mut values, transfer, skip_scatter); }
        values
    }

    fn ordered_context(&self) -> layer_core::OrderedStrokeContext { self.path.ctx.unwrap_or_default() }
    fn stroke_turn(&self, brush: &BrushSnapshot) -> f32 {
        if self.ordered_context().steady { return 0.0; }
        brush.mappings.iter().take(MAX_BRUSH_MAPPINGS)
            .find(|m| m.target == BrushTarget::Rotation && m.sensor == BrushSensor::StrokeRandom)
            .map_or(0.0, |m| m.output_scale.max(0.0) * half_open_unit(hash32(self.stroke_seed ^ 0x517c_c1b7)))
    }

    fn evaluate_variant(
        &self,
        evaluation: &mut Evaluation,
        point: DynamicPoint,
        brush: &BrushSnapshot,
        variant: u32,
        dab_index: u32,
        transfer: Option<Transfer>,
    ) -> EvaluatedDab {
        self.evaluate_variant_taper(evaluation, point, brush, variant, dab_index, transfer, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn evaluate_variant_taper(
        &self,
        evaluation: &mut Evaluation,
        point: DynamicPoint,
        brush: &BrushSnapshot,
        variant: u32,
        dab_index: u32,
        transfer: Option<Transfer>,
        taper: Option<ordered_taper::TaperQuery<'_>>,
    ) -> EvaluatedDab {
        let inputs = self.rule_inputs(point, brush, variant, dab_index);
        let values = self.mapped_values(&inputs, brush, transfer);
        self.resolved(evaluation, inputs, brush, &values, transfer, taper)
    }

    #[inline(always)]
    fn resolved(
        &self,
        evaluation: &mut Evaluation,
        RuleInputs { point, lean, variant, dab_index, .. }: RuleInputs<'_>,
        brush: &BrushSnapshot,
        values: &Registers,
        transfer: Option<Transfer>,
        taper: Option<ordered_taper::TaperQuery<'_>>,
    ) -> EvaluatedDab {
        let brush_diameter = brush.resolved_diameter();
        let ctx = self.ordered_context();
        let path_direction = if self.is_ordered() && brush.is_stamp() {
            self.path.heading_rad.unwrap_or(0.0)
        } else {
            point.direction_unwrapped * std::f32::consts::TAU
        };
        let direction = if self.is_ordered() && brush.is_stamp() {
            path_direction
        } else if brush.shape.initial_direction {
            self.initial_direction.unwrap_or(point.direction_unwrapped) * std::f32::consts::TAU
        } else {
            path_direction
        };
        let (tilt_direction, tilt) = (point.point.tilt[1].atan2(point.point.tilt[0]), (lean / 1.2).clamp(0.0, 1.0));
        let chord = [if self.path.chord[1] > 0.0 { self.path.chord[0] } else { direction }, self.path.chord[1]];
        let geom = self.tip_geometry(point, values, brush, chord, taper);
        let mut taper_hit = geom.taper;
        let (diameter, mut radii) = (geom.diameter, geom.radii);
        let center = Point { x: point.position().x + geom.offset[0], y: point.position().y + geom.offset[1] };
        let base_angle = self.pose_angle(point, brush);
        let mut grain_turn = 0.0;
        let mut random_turn = 0.0;
        let mut rotation = if brush.shape.angle_law == layer_core::AngleLaw::Simultaneous {
            let pen_rot = brush.shape.follow_tilt > 0.5 && ctx.is_pen;
            let eff_follow = if pen_rot { 0.0 } else { brush.shape.follow_direction };
            let st = self.stroke_turn(brush);
            let heading = if self.initial_direction.is_some() { direction } else { resting_heading(eff_follow, st) };
            let roll = if brush.shape.follow_twist > 0.5 && ctx.is_pen && self.barrel_twist {
                let first = *evaluation.first_roll.get_or_insert(point.point.twist);
                let rel = brush.options.as_deref().is_some_and(|o| o.roll_relative);
                if rel { point.point.twist - first } else { point.point.twist }
            } else { 0.0 };
            let az = if pen_rot {
                (if lean > 0.0 { tilt_direction } else { 0.0 }) - std::f32::consts::FRAC_PI_2
            } else { 0.0 };
            let (turned, own) = (st + eff_follow * heading, base_angle + az + roll);
            grain_turn = wrap_pi(std::f32::consts::FRAC_PI_4 + turned) + own
                - if pen_rot { std::f32::consts::PI } else { 0.0 };
            turned + own
        } else {
            random_turn = finite_or(values.rotation - values.steady_rotation, 0.0);
            finite_or(values.rotation, base_angle)
                + direction * brush.shape.follow_direction
                + tilt_direction * brush.shape.follow_tilt
                + point.point.twist * brush.shape.follow_twist
        };
        let mut contact_tilt = tilt;
        let mut dry_relief = None;
        if let Some(dry) = brush.contact.and_then(|contact| contact.dry) {
            contact_tilt = (lean / std::f32::consts::FRAC_PI_2).clamp(0., 1.);
            let pose = dry.pose(lean);
            radii = dry_radii(radii, pose);
            dry_relief = Some(pose.relief);
            if contact_tilt > 0.02 {
                rotation += tilt_direction * (1.-brush.shape.follow_tilt);
            }
        }
        let (rotation_sin, rotation_cos) = rotation.sin_cos();
        let liquify = brush.execution == layer_core::BrushExecution::Liquify;
        if liquify { radii = radii.map(|radius| radius.max(1.)); }
        let travel = evaluation.last.map_or([0.0; 2], |last| {
            [point.position().x - last.position().x, point.position().y - last.position().y]
        });
        let motion = if brush.mixes_stamp_paint() {
            let (sin, cos) = (rotation - random_turn).sin_cos();
            [cos, sin]
        } else { travel };
        let elapsed_dt = evaluation.last.map_or(0.0, |last| {
            point.point.elapsed_micros.saturating_sub(last.point.elapsed_micros) as f32 * 1e-6
        });
        let prev_pressure = evaluation.last.map_or(point.point.pressure, |last| last.point.pressure);
        if travel[0].hypot(travel[1]) > 0. {
            let length = travel[0].hypot(travel[1]);
            evaluation.edge_normal = [-travel[1] / length, travel[0] / length];
        }
        evaluation.last = Some(point);
        let (stroke_diameters, paint_left) = if self.size_changed {
            (point.stroke_diameters, (-brush.wet_mix.charge_depletion * point.stroke_diameters).exp())
        } else {
            (point.stroke_distance / brush_diameter, (-brush.wet_mix.charge_depletion * point.stroke_distance / brush_diameter).exp())
        };
        let one_sided = brush.shape.amplitude_law == layer_core::AmplitudeLaw::OneSided;
        let one_sided_stamp = one_sided && brush.is_stamp();
        let grain_eligibility = brush.grain.as_ref().map(|grain| layer_core::StampGrainEligibility::resolve(
            brush.supports_native_stamp_grain(), Some(grain), true, false, brush.rendering.accumulation, false,
        ));
        let contact_grain = !one_sided && grain_eligibility.is_some_and(|eg| eg.contact);
        let watercolor = brush.execution == layer_core::BrushExecution::Watercolor;
        let base_flow = if liquify || watercolor { brush.flow.clamp(0.0, 1.0) } else { self.local_flow(point.base_ink, brush) };
        let live_silent = brush.is_stamp() && self.is_live_silent(point.base_ink, brush);
        let (strength, opacity, grad_tilt, grain_tilt, bleed) =
            if one_sided {
                use layer_core::TiltGateChannel as Tc;
                let def = layer_core::BrushOptions::default();
                let o = brush.options.as_deref().unwrap_or(&def);
                let reach = |ch| {
                    if ctx.has_tilt() { layer_core::tilt_reach(lean, o.effective_tilt_angle(ch)) } else { 0.0 }
                };
                let op_tilt = mapping_amount(brush, BrushTarget::Opacity, BrushSensor::TiltMagnitude).max(0.0);
                let t_op = 1.0 - reach(Tc::Opacity).sqrt() * op_tilt;
                let op_sp = mapping_amount(brush, BrushTarget::Opacity, BrushSensor::Speed);
                let b_op = signed_speed_factor(op_sp, point.speed).clamp(0.0, 1.0);
                let f_raw = if o.recursive_mixing {
                    base_flow * brush.opacity.clamp(0.0, 1.0).powf(2.5)
                } else { base_flow };
                let rest = f_raw.clamp(0.0, 1.0).powf(0.4) * t_op * b_op;
                let op_p = mapping_amount(brush, BrushTarget::Opacity, BrushSensor::Pressure);
                let a_op = if ctx.pressure_active() {
                    signed_pressure_factor(op_p, point.response_lanes[1])
                } else { 1.0 };
                let (min_o, max_o) = (brush.bounds.minimum_opacity, brush.bounds.maximum_opacity);
                let mut alpha = (min_o + (max_o - min_o) * rest * a_op).clamp(0.01, 1.0).powf(2.5);
                if let Some(hit) = &mut taper_hit && hit.fading && a_op > 0.0 {
                    let a1 = signed_pressure_factor(op_p, point.response_lanes[1] * hit.k);
                    let h = (max_o - min_o) * rest;
                    let q = (1.0 - min_o) / h;
                    let u = if h > 0.0 && q.is_finite() { q.max(1.0) } else { f32::INFINITY };
                    hit.o_mult *= (a1.min(u) / a_op.min(u)).max(0.0).powf(2.5);
                }
                let through = brush.natural_curve_sample(
                    layer_core::ResponseChannel::TransferModulation, point.response_lanes[4].clamp(0.0, 1.0),
                );
                let flow_p = mapping_amount(brush, BrushTarget::Flow, BrushSensor::Pressure);
                let cap = (1.0 - flow_p * (1.0 - through)).clamp(0.0, 1.0);
                let capped = brush.rendering.accumulation == layer_core::BrushAccumulation::Capped;
                if !capped { alpha *= cap; }
                if o.run_out > 0.0 {
                    alpha *= 1.0 - (o.run_out * (point.stroke_distance.max(0.0) / 33.0).cbrt()).clamp(0.0, 1.0);
                }
                let opacity = if capped { cap } else { 1.0 };
                let (b0, b1) = (o.bleed[0], (o.bleed[1] * reach(Tc::Bleed)).clamp(0.0, 1.0));
                let bp = taper_hit.filter(|h| h.fading)
                    .map_or(point.response_lanes[2], |h| point.response_lanes[2] * h.k).clamp(0.0, 1.0);
                let bleed = if brush.is_stamp() && b0 + b1 > 0.0 { Some((b0 + b1, (b0 * bp + b1) / (b0 + b1))) } else { None };
                let gt = if o.tilt_enabled(Tc::GrainDepth) { reach(Tc::GrainDepth) } else { 0.0 };
                (if live_silent { 0.0 } else { alpha.clamp(0.0, 1.0) }, opacity, reach(Tc::Gradation), gt, bleed)
            } else {
                let falloff = if brush.path.falloff_distance > 0.0 {
                    (1.0 - point.stroke_distance / (brush.path.falloff_distance * diameter).max(0.01)).clamp(0.0, 1.0)
                } else { 1.0 };
                let opacity = values.opacity.clamp(0.0, 1.0) * brush.stamp_opacity * falloff;
                let applied = if contact_grain { f32::from(base_flow > 0.0) } else { base_flow };
                (applied * finite_or(values.flow, 1.).clamp(0.0, 1.0), opacity, tilt, 0.0, None)
            };
        let shaped_pressure = transfer
            .map_or(point.point.pressure, |transfer| transfer.apply(point.point.pressure, |p| p));
        let tilt_fade = if brush.is_stamp() && brush.shape.amplitude_law == layer_core::AmplitudeLaw::OneSided {
            [(brush.shape.tilt_gradation * grad_tilt).max(0.0), 0.0]
        } else if brush.is_stamp() && lean > 0.0 && brush.shape.tilt_gradation * grad_tilt > 0.0 {
            let fade = (brush.shape.tilt_gradation * grad_tilt).clamp(0.0, 1.0) / lean;
            [-point.point.tilt[0] * fade, -point.point.tilt[1] * fade]
        } else { [0.0; 2] };
        let (flow, pressure) = if let Some(contact) = brush.contact.filter(|c| c.dry.is_some()) {
            (1., (shaped_pressure * contact.pressure_gain).clamp(0., 1.) * strength)
        } else {
            (strength, point.point.pressure)
        };
        let hardness = finite_or(values.hardness, self.pose_hardness(point, brush))
            .clamp(0., if liquify { layer_core::liquify::MAX_HARDNESS } else { 1. });
        let deformation = values.deform_strength.clamp(0., 1.);
        let [held_tilt, held_seed] = if self.contact_link == ContactLink::Motion { [0.; 2] }
            else { [contact_tilt, bleed.map_or((self.stroke_seed & 65535) as f32, |b| b.1)] };
        let colors = self.pose_colors(point, brush);
        let down_colors = [brush.color_rgba_linear, brush.color_dynamics.secondary_color_rgba_linear];
        let keep_shifted = self.color_shift.is_some_and(|s| s[1].is_some())
            && (brush.active_second_color().is_some() || brush.active_two_ink());
        let live_colors = match self.child_ink {
            None if keep_shifted || colors != down_colors => Some(colors),
            Some(c) if c.join.paints_outside_main() => point.base_ink
                .map(|i| [i.color, i.secondary])
                .filter(|&p| p != [c.main_down.color, c.main_down.secondary]),
            _ => None,
        };
        let mut live = layer_render::DabLive::default().with_base_colors(live_colors);
        if self.child_ink.is_none() {
            if brush.mixes_stamp_paint() && base_flow != brush.flow.clamp(0.0, 1.0) {
                live.strength = base_flow;
            } else if watercolor && let Some(ink) = point.base_ink {
                if ink.flow != brush.wet_mix.amount_of_paint.clamp(0.0, 1.0) { live.strength = ink.flow; }
                live.wash_tip = ink.tip.mask;
            }
        }
        let dab = Dab {
            center,
            radii,
            rotation: [rotation_cos, rotation_sin],
            motion,
            color_rgba_linear: if has_completions(brush) || liquify {
                resolve_color(self.space, colors, values, opacity, brush, variant, self.stroke_seed)
            } else { colors[0] },
            flow,
            hardness,
            texture_sign: [1.0, 1.0],
            material: [
                values.grain_depth.clamp(0.0, if brush.contact.is_some_and(|c| c.dry.is_some()) { 2. } else { 1. }),
                values.pull.clamp(0.0, 1.0),
                values.deposit.clamp(0.0, 1.0) * paint_left,
                dry_relief.map_or(bleed.map_or(if one_sided_stamp { 0.0 } else { values.deform_strength.clamp(0., 1.) }, |b| b.0), |_| {
                    let t = (contact_tilt * std::f32::consts::FRAC_PI_2
                        / layer_core::BrushDryMedia::WRITING_TILT_RADIANS).clamp(0., 1.);
                    t * t * (3. - 2. * t)
                }),
            ],
            previous: [0.0; 4],
            contact: dry_relief.map_or([
                shaped_pressure,
                held_tilt,
                stroke_diameters,
                held_seed,
            ], |r| [pressure, r[0], r[1], r[2]]),
            dilution: values.dilution.clamp(0.0, 1.0),
            previous_contact: if liquify {
                [layer_core::liquify::substeps(brush.deform.mode, radii, hardness, deformation, motion) as f32,
                    (dab_index & 0xffffff) as f32, evaluation.edge_normal[0], evaluation.edge_normal[1]]
            } else if brush.execution == layer_core::BrushExecution::Watercolor {
                [elapsed_dt, prev_pressure, tilt_direction, lean.sin()]
            } else { [0.; 4] },
            live,
        };
        let grain_frame = brush.grain.as_ref().zip(grain_eligibility).and_then(|(grain, eg)| {
            (eg.follows_stroke() || eg.contact).then(|| {
                let p = point.point.pressure.clamp(0.0, 1.0);
                let w = finite_or(values.grain_texture_width, grain.texture_width).clamp(0.05, 16.0);
                let fill = finite_or(values.grain_fill_gaps, grain.contact_fill).clamp(0.0, 4.0);
                let strength = if contact_grain { base_flow.clamp(0.0, 1.0) } else { 1.0 };
                let raw_load = (grain.contact_gain * p).min(1.0) * fill;
                let load_cap = if eg.paper_tooth {
                    let pt = grain.paper_tooth.clamp(0.0, 1.0).min(grain.contact_contrast);
                    (grain.contact_contrast - pt).clamp(0.0, 1.0)
                } else {
                    grain.contact_contrast
                };
                let full_load = if grain.gaps_stay_empty { raw_load.min(load_cap) } else { raw_load }.max(0.0);
                EvaluatedGrain {
                    follows_stroke: eg.follows_stroke(), contact: eg.contact,
                    moving_contact: eg.placement == layer_core::ResolvedGrainPlacement::Moving,
                    path_direction, stroke_width: (diameter * w * grain.spread_scale(p)).max(0.01),
                    load: if contact_grain && live_silent { 0.0 } else { strength * full_load - (1.0 - strength) * WEAKEST_CONTACT_LIFT * full_load.min(grain.contact_contrast) },
                    interior_streaks: finite_or(values.grain_interior_streaks, grain.interior_streaks).clamp(0.0, 1.0),
                    edge_softness: finite_or(values.grain_edge_softness, grain.edge_softness).clamp(0.005, 1.0),
                }
            })
        });
        EvaluatedDab {
            dab,
            spacing: if is_swept_contact(brush) {
                0.
            } else if brush.is_stamp() {
                (finite_or(values.spacing, brush.spacing).min(layer_core::MAX_BRUSH_SPACING)
                    * (1.0 + signed_unit(hash32(variant ^ 0x7f4a_7c15)) * brush.path.spacing_jitter))
                    .max(0.005)
            } else {
                finite_or(values.spacing, brush.spacing).clamp(0.005, layer_core::MAX_BRUSH_SPACING)
            },
            direction_radians: direction,
            base_angle: rotation,
            grain_meta: [grain_turn, grain_tilt],
            grain_frame,
            roundness: geom.roundness,
            tilt_fade,
            taper: taper_hit,
            values: Registers { opacity, ..*values },
            pose: DynamicPoint { stroke_diameters, ..point },
            variant,
            index: dab_index,
        }
    }

    fn dry_end_contact(
        &self,
        prev_pose: DynamicPoint,
        curr_pose: DynamicPoint,
        brush: &BrushSnapshot,
        variant: u32,
        index: u32,
        transfer: Option<Transfer>,
    ) -> Option<f32> {
        let curr_flow = self.local_flow(curr_pose.base_ink, brush);
        if self.local_flow(prev_pose.base_ink, brush) == curr_flow {
            return None;
        }
        let mut ink = pose_ink(prev_pose, brush);
        ink.flow = curr_flow;
        let rebased = DynamicPoint { base_ink: Some(ink), ..prev_pose };
        Some(self.evaluate_variant(&mut Evaluation::default(), rebased, brush, variant, index, transfer).dab.contact[0])
    }

    fn emit_contacts(
        &mut self,
        evaluated: EvaluatedDab,
        prev_pose: Option<DynamicPoint>,
        brush: &BrushSnapshot,
        output: &mut Vec<Dab>,
        damage: &mut Rect,
    ) {
        if liquify_skipped(evaluated.dab, brush) {
            return;
        }
        if has_completions(brush) {
            self.emit_dry(evaluated, prev_pose, brush, output, damage);
            return;
        }
        let marked = self.pending_run_start;
        let opening = self.last_contact.is_none() || marked;
        let (copy_seed, count) = self.emit_copies(&evaluated, brush, true, marked && brush.is_stamp(), output, damage);
        if count == 0 { return; }
        self.pending_run_start = false;
        self.record_contact(evaluated.pose, evaluated.variant, evaluated.index, copy_seed, count, opening);
        let live_flat = self.live_tip(evaluated.pose).and_then(layer_core::StrokeInkTip::aspect).is_some();
        if let Some(corners) = &mut self.corners && let Some(&dab) = output.last() {
            corners.append(dab, self.records.last().copied(), live_flat, f64::from(brush.corner_sharpness), &mut self.corner_points);
            self.flush_corner_points(output, damage);
        } else if let Some((seen, flags)) = &mut self.preview_flat {
            *seen += usize::from(count);
            if live_flat {
                flags.resize(*seen - usize::from(count), false);
                flags.resize(*seen, true);
            }
        }
    }

    fn flush_corner_points(&mut self, output: &mut Vec<Dab>, damage: &mut Rect) {
        if self.taper.is_some() || self.corner_points.is_empty() { return; }
        for point in std::mem::take(&mut self.corner_points) {
            point.push_dabs(1.0, None, |dab| {
                if !self.consume_dab_budget() { return false; }
                include_dab(damage, dab);
                output.push(dab);
                true
            });
        }
    }

    fn consume_dab_budget(&mut self) -> bool {
        if let Some(limit) = self.dab_budget {
            if self.budget_emitted >= limit {
                self.budget_exceeded = true;
                return false;
            }
            self.budget_emitted += 1;
        }
        true
    }

    fn emit_copies(&mut self, evaluated: &EvaluatedDab, brush: &BrushSnapshot, connect: bool, run_start: bool, output: &mut Vec<Dab>, damage: &mut Rect) -> (u32, u8) {
        let stamp = brush.is_stamp();
        let count = if !stamp || self.steady { 1 } else if brush.shape.count_law == layer_core::CountLaw::GatedExcess {
            let n = brush.shape.count.clamp(1, 16);
            if n <= 1 { 1 } else {
                use layer_core::{ResponseChannel as Rc, TiltGateChannel::StampCount as Sc};
                let p = evaluated.pose.response_lanes[4].clamp(0.0, 1.0);
                let lean = evaluated.pose.point.tilt[0].hypot(evaluated.pose.point.tilt[1]);
                let tilt_m = tilt_gate(brush, self.ordered_context().has_tilt(), lean, Sc);
                let c_curve = brush.natural_curve_sample(Rc::StampCount, p);
                let j = brush.shape.count_jitter.clamp(0.0, 1.0) * brush.natural_curve_sample(Rc::StampCountJitter, p);
                let seed = stamp_dab_seed(self.stroke_seed, evaluated.index, u32::MAX);
                let u = if j > 0.0 { half_open_unit(seed) } else { 0.0 };
                1 + (f32::from(n - 1) * tilt_m * c_curve * (1.0 - u * j)).clamp(0.0, 15.0).floor() as u8
            }
        } else {
            let maximum = (finite_or(evaluated.values.count, f32::from(brush.shape.count))
                .round().clamp(1.0, f32::from(layer_core::MAX_BRUSH_STAMP_COUNT)) as u8).max(1);
            let minimum = ((maximum as f32 * (1.0 - brush.shape.count_jitter)).ceil() as u8).clamp(1, maximum);
            let roll = stamp_dab_seed(self.stroke_seed, evaluated.index, u32::MAX);
            if minimum == maximum { maximum } else { minimum + (roll % u32::from(maximum - minimum + 1)) as u8 }
        };
        let copy_seed = self.rng;
        let several = brush.tip.assets().len() > 1 || !brush.tip_images.is_empty();
        for particle in 0..count {
            let variant = if stamp {
                stamp_dab_seed(self.stroke_seed, evaluated.index, u32::from(particle) + 1)
            } else {
                self.next_random()
            };
            let Some(image) = (if several { self.next_image(evaluated, brush, variant) } else { Some(0) }) else { return (copy_seed, particle) };
            if (self.is_ordered() && self.path.emitted_copies >= 400_000) || !self.consume_dab_budget() {
                return (copy_seed, particle);
            }
            let own = self.printed(evaluated, brush, image, variant, None);
            let evaluated = own.as_ref().unwrap_or(evaluated);
            let (mut dab, size_s, spread, unthinned_center) = self.copy_contact(evaluated, brush, image, variant);
            if stamp {
                pack_native_stamp_grain(evaluated, image, brush.diameter, &mut dab);
                if brush.shape.amplitude_law == layer_core::AmplitudeLaw::OneSided {
                    if let Some(t) = evaluated.taper { dab.previous_contact[1] = 1.0 + t.s; }
                    self.apply_ordered_grain(evaluated, brush, variant, size_s, spread, unthinned_center, &mut dab);
                }
            } else if is_swept_contact(brush) {
                connect_contact(connect.then_some(self.last_contact).flatten(), &mut dab, self.contact_link);
            }
            if particle == 0 && run_start { dab.live.run_start = true; }
            if (stamp || brush.execution == layer_core::BrushExecution::Watercolor) && self.size_changed {
                let local_d = self.local_diameter(evaluated.pose.base_ink, brush);
                let down_d = brush.resolved_diameter();
                if local_d != down_d { dab.live.size_scale = local_d / down_d.max(0.01); }
            }
            include_dab(damage, dab);
            if connect { self.last_contact = Some(dab); }
            self.path.emitted_copies = self.path.emitted_copies.saturating_add(1);
            output.push(dab);
        }
        (copy_seed, count)
    }

    fn next_image(&mut self, evaluated: &EvaluatedDab, brush: &BrushSnapshot, variant: u32) -> Option<u32> {
        let count = brush.tip.assets().len();
        let inputs = self.rule_inputs(evaluated.pose, brush, variant, evaluated.index);
        let fits = |i: &usize| brush.tip_images.get(*i).is_none_or(|image| inputs.hold(brush, &image.when));
        let fitting = (0..count).filter(fits).fold(0_u32, |set, i| set | 1 << i);
        let (lowest, highest) = (|set: u32| (set != 0).then(|| set.trailing_zeros()), |set: u32| set.checked_ilog2());
        let first = lowest(fitting)?;
        if self.steady { return Some(first); }
        let (earlier, later) = self.last_image.map_or((0, fitting), |last| (fitting & ((1 << last) - 1), fitting & !((2 << last) - 1)));
        let image = match brush.tip.order() {
            BrushTipOrder::Repeat => lowest(later).unwrap_or(first),
            BrushTipOrder::Once => lowest(later).or(highest(fitting)).unwrap_or(first),
            BrushTipOrder::Reverse => {
                let ahead = |back| if back { highest(earlier) } else { lowest(later) };
                ahead(self.images_turned).unwrap_or_else(|| {
                    self.images_turned = !self.images_turned;
                    ahead(self.images_turned).or(self.last_image).unwrap_or(first)
                })
            }
            BrushTipOrder::Random => {
                let draw = hash32(variant ^ 0x5f37_59df);
                let weight = |i: u32| brush.tip_images.get(i as usize).map_or(1.0, |image| image.weight);
                let mut fitting = (0..count as u32).filter(|i| fitting & 1 << i != 0);
                if fitting.clone().all(|i| weight(i) == weight(first)) {
                    fitting.nth((draw % fitting.clone().count() as u32) as usize).unwrap_or(first)
                } else {
                    let mut share = half_open_unit(draw) * fitting.clone().map(weight).sum::<f32>();
                    fitting.clone().find(|i| { share -= weight(*i); share < 0.0 }).or_else(|| fitting.next_back()).unwrap_or(first)
                }
            }
        };
        self.last_image = Some(image);
        Some(image)
    }

    fn printed(&self, evaluated: &EvaluatedDab, brush: &BrushSnapshot, image: u32, variant: u32, transfer: Option<Transfer>) -> Option<EvaluatedDab> {
        let rules = brush.tip_images.get(image as usize).map(|image| &image.rules).filter(|rules| !rules.is_empty())?;
        let (inputs, mut values) = (self.rule_inputs(evaluated.pose, brush, variant, evaluated.index), evaluated.values);
        inputs.apply(brush, rules, &mut values, None);
        let mut printed = self.resolved(&mut Evaluation::default(), RuleInputs { variant: evaluated.variant, ..inputs }, brush, &values, transfer, None);
        printed.values.opacity = evaluated.values.opacity;
        if !brush.mixes_stamp_paint() { printed.dab.motion = evaluated.dab.motion; }
        Some(printed)
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_ordered_grain(
        &mut self, eval: &EvaluatedDab, brush: &BrushSnapshot, variant: u32, size_s: f32, spread: f32,
        unthinned_center: Point, dab: &mut Dab,
    ) {
        let Some(grain) = &brush.grain else { return; };
        use layer_core::ResponseChannel as Rc;
        let def = layer_core::BrushOptions::default();
        let (o, p) = (brush.options.as_deref().unwrap_or(&def), eval.pose.response_lanes[4].clamp(0.0, 1.0));
        let curve = |ch| brush.natural_curve_sample(ch, p);
        let (b, m) = (grain.depth.max(0.001), o.grain_depth_min.clamp(0.0, 1.0));
        let dj = if o.grain_depth_jitter > 0.0 {
            o.grain_depth_jitter * curve(Rc::GrainDepthJitter) * half_open_unit(hash32(variant ^ 0x45d9_f3b1))
        } else { 0.0 };
        let r = (m + (b - m) * (1.0 - dj) * curve(Rc::GrainDepth) * (1.0 - eval.grain_meta[1])).clamp(0.0, 1.0) / b;
        dab.material[0] = (grain.depth * r).clamp(0.0, 1.0);
        if grain.placement != layer_core::GrainPlacement::Moving { return; }
        let (a_px, f) = layer_core::ordered_grain_base(grain.scale);
        let sq = eval.dab.radii[0] * 2.0
            / if brush.tip == layer_core::BrushTip::AnalyticEllipse { layer_core::ANALYTIC_UNIT_SCALE } else { 1.0 };
        let (z, fc) = ((o.grain_zoom * curve(Rc::GrainZoom)).clamp(0.0, 1.0), f * curve(Rc::GrainScale));
        let ck = 256.0 * std::f32::consts::SQRT_2;
        let tile = |width: f32| {
            let q = width.max(0.001);
            (q / ((std::f32::consts::FRAC_1_SQRT_2 / fc.max(1.0 / 32.0)) * (1.0 - z)
                + (q / (ck * fc).max(ck / 4096.0)) * z)).max(1.0)
        };
        let t_orig = tile(sq * size_s);
        let t_out = eval.taper.map_or(t_orig, |t| tile(sq * t.d * size_s));
        let step = (o.grain_movement * curve(Rc::GrainMovement)) / t_orig;
        let (dx, dy) = (unthinned_center.x - self.path.grain_prev[0], unthinned_center.y - self.path.grain_prev[1]);
        self.path.grain_prev = [unthinned_center.x, unthinned_center.y];
        let angle = if o.oriented { self.ordered_context().view_rotation } else { 0.0 };
        let (sin, cos) = if angle != 0.0 && angle.is_finite() { angle.sin_cos() } else { (0.0, 1.0) };
        let rot = [cos * dx - sin * dy, sin * dx + cos * dy];
        for i in 0..2 {
            self.path.grain_read[i] += rot[i] * step;
            dab.previous[i + 1] = self.path.grain_read[i] * t_out;
        }
        dab.previous_contact[2] = grain.rotate_with_stroke * (eval.grain_meta[0] + spread);
        dab.previous_contact[3] = (t_out / a_px.max(1.0)).max(0.001);
    }

    fn record_contact(&mut self, pose: DynamicPoint, variant: u32, index: u32, copy_seed: u32, copies: u8, run_start: bool) {
        if self.taper.is_none() {
            return;
        }
        let interval = self.interval_peak.max(pose.point.pressure);
        self.prefix_peak = self.prefix_peak.max(interval);
        self.records.push(ContactRecord {
            pose,
            variant,
            index,
            copy_seed,
            copies,
            run_start,
            interval,
            peak: self.prefix_peak,
            reach: 0.,
        });
        self.interval_peak = 0.;
    }

    fn copy_contact(&self, evaluated: &EvaluatedDab, brush: &BrushSnapshot, image: u32, variant: u32) -> (Dab, f32, f32, Point) {
        let mut dab = evaluated.dab;
        let (mut size_s, mut spread) = (1.0_f32, 0.0_f32);
        let unit = |salt: u32| if self.steady { 0.5 } else { hash_to_unit(hash32(variant ^ salt)) };
        let half_open = |salt: u32| if self.steady { 0.5 } else { half_open_unit(hash32(variant ^ salt)) };
        let stamp = brush.is_stamp();
        let diameter = dab.radii[0] * 2.0;
        let distortion = if brush.execution == layer_core::BrushExecution::Liquify
            && !matches!(brush.deform.mode, layer_core::LiquifyMode::Crystals | layer_core::LiquifyMode::Reconstruct)
            { brush.deform.distortion * 0.1 } else { 0. };
        let mut scatter_reach = 1.0_f32;
        let (max_along, max_across) = if self.steady { (0.0, 0.0) } else if stamp && brush.shape.amplitude_law == layer_core::AmplitudeLaw::OneSided {
            use layer_core::{ResponseChannel as Rc, TiltGateChannel as Tc};
            let p = evaluated.pose.response_lanes[4].clamp(0.0, 1.0);
            let lean = evaluated.pose.point.tilt[0].hypot(evaluated.pose.point.tilt[1]);
            let analytic = brush.tip == layer_core::BrushTip::AnalyticEllipse;
            let sq = if analytic { diameter / layer_core::ANALYTIC_UNIT_SCALE } else { diameter };
            let reach = 0.5 * sq * (1.0 + evaluated.roundness * evaluated.roundness).sqrt() + 1.0;
            scatter_reach = reach;
            let axis = |base: f32, tch, rch| {
                reach * base.max(0.0) * tilt_gate(brush, self.ordered_context().has_tilt(), lean, tch)
                    * brush.natural_curve_sample(rch, p)
            };
            (
                axis(evaluated.values.scatter_path[0], Tc::ScatterAlong, Rc::PlotJitterLongitudinal),
                axis(evaluated.values.scatter_path[1], Tc::ScatterAcross, Rc::PlotJitter),
            )
        } else {
            let spread = |j: f32, m: f32| if stamp { (j + finite_or(m, 0.0)).max(0.0) } else { 0.0 };
            let (mut a, mut b) = (spread(evaluated.values.scatter_path[0], evaluated.values.scatter_along),
                spread(evaluated.values.scatter_path[1], evaluated.values.scatter_across));
            if stamp && brush.path.scatter_radial {
                let tip = self.live_tip(evaluated.pose).filter(|t| t.has_placement());
                let set = |i: usize, t: layer_core::BrushTarget| match tip.and_then(|k| k.scatter(i)) {
                    Some(v) if brush.scatter_by_rule(t) => { let mut m = brush.mappings.iter().filter(|r| r.target == t); v > 0.0 || m.next().is_some_and(|f| !f.is_starting_value() || m.next().is_some()) || brush.tip_images.iter().any(|g| g.rules.iter().any(|r| r.target == t)) }
                    _ => evaluated.values.scatter_path[i] > 0.0 || brush.changes(t),
                };
                let (sa, sb) = (set(0, layer_core::BrushTarget::ScatterAlong), set(1, layer_core::BrushTarget::ScatterAcross));
                if !sa && sb { a = b; } else if !sb && sa { b = a; }
            }
            ((a + distortion).min(MAX_BRUSH_SCATTER_DIAMETERS) * diameter,
             (b + distortion).min(MAX_BRUSH_SCATTER_DIAMETERS) * diameter)
        };
        let bias = if stamp { brush.path.particle_bias.clamp(-1.0, 1.0) } else { 0.0 };
        let (h0, h1) = (hash32(variant ^ 0x68bc_21eb), hash32(variant ^ 0x02e5_be93));
        let (along, across) = if stamp && brush.path.scatter_radial {
            let (a_sin, a_cos) = (hash_to_unit(h0) * std::f32::consts::TAU).sin_cos();
            let radius = hash_to_unit(h1).powf(0.5 * 4.0_f32.powf(bias));
            (radius * a_cos * max_along, radius * a_sin * max_across)
        } else if bias == 0.0 {
            (signed_unit(h0) * max_along, signed_unit(h1) * max_across)
        } else {
            let exp = 2.0_f32.powf(bias);
            let shape = |h| { let s = signed_unit(h); s.signum() * s.abs().powf(exp) };
            (shape(h0) * max_along, shape(h1) * max_across)
        };
        let most = layer_core::MAX_BRUSH_SHIFT_DIAMETERS;
        let [ahead, right] = evaluated.values.shift.map(|shift| shift.clamp(-most, most) * diameter);
        let (along, across) = (along + ahead, across + right);
        let (sin, cos) = evaluated.direction_radians.sin_cos();
        let (sx, sy) = (cos.mul_add(along, -sin * across), sin.mul_add(along, cos * across));
        let unthinned_center = Point { x: dab.center.x + sx, y: dab.center.y + sy };
        let scale = evaluated.taper.map_or(1.0, |t| ((scatter_reach - 1.0) * t.d + 1.0) / scatter_reach.max(1.0));
        dab.center.x += sx * scale;
        dab.center.y += sy * scale;

        if supports_tip_variation(brush) {
            let p = evaluated.pose.response_lanes[4].clamp(0.0, 1.0);
            if brush.shape.amplitude_law == layer_core::AmplitudeLaw::OneSided {
                let draw = |amt: f32, ch, salt: u32| {
                    let e = amt.clamp(0.0, 1.0) * brush.natural_curve_sample(ch, p);
                    if e > 0.0 { 1.0 - e * half_open(salt) } else { 1.0 }
                };
                size_s = draw(brush.shape.size_jitter, layer_core::ResponseChannel::SizeJitter, 0x31e7_9db5);
                let [jv, jh] = brush.options.as_deref().map_or([0.0; 2], |o| o.axis_jitter);
                let yr = draw(jv, layer_core::ResponseChannel::ShapeRoundnessVerticalJitter, 0x4c95_7f2d);
                let xr = draw(jh, layer_core::ResponseChannel::ShapeRoundnessHorizontalJitter, 0x1b87_3593);
                let m = xr.max(yr).max(0.001);
                let (xs, ys) = ((xr / m).max(0.05), yr / m);
                let floor = if brush.tip == layer_core::BrushTip::AnalyticEllipse { 0.25 } else { 0.01 };
                let (d_mult, round_out) = evaluated.taper.map_or((1.0, evaluated.roundness), |t| (t.d, t.round_out));
                let rx = (dab.radii[0] * d_mult * size_s * xs).max(floor);
                dab.radii = [rx, rx * (round_out * ys / xs).clamp(0.05, 20.0)];
                let op_j = mapping_amount(brush, BrushTarget::Opacity, BrushSensor::Random).max(0.0);
                let j_op = draw(op_j, layer_core::ResponseChannel::OpacityJitter, 0x5c3a_19e7);
                let base_flow = (dab.flow * j_op).clamp(0.0, 1.0);
                dab.flow = evaluated.taper.map_or(base_flow, |t| (base_flow * t.o_mult).clamp(0.0, 1.0));
            } else {
                let size = if self.steady { 1.0 } else { size_jitter(brush, variant) };
                dab.radii = [dab.radii[0] * size, dab.radii[1] * size];
            }
            let angle = if brush.shape.angle_law == layer_core::AngleLaw::Simultaneous {
                let sc = brush.shape.rotation_jitter.clamp(0.0, 1.0)
                    * brush.natural_curve_sample(layer_core::ResponseChannel::ShapeScatter, p);
                spread = if sc > 0.0 {
                    (2.0 * half_open(0x967a_889b) - 1.0) * sc * std::f32::consts::TAU
                } else { 0.0 };
                evaluated.base_angle + spread
            } else {
                let delta = unit(0x967a_889b).mul_add(2.0, -1.0)
                    * brush.shape.rotation_jitter * std::f32::consts::TAU;
                dab.rotation[1].atan2(dab.rotation[0]) + delta
            };
            let (rotation_sin, rotation_cos) = angle.sin_cos();
            dab.rotation = [rotation_cos, rotation_sin];
        }
        dab.texture_sign = if stamp {
            [
                if unit(0xa511_e9b3) < brush.shape.flip_x_probability {
                    -1.0
                } else {
                    1.0
                },
                if unit(0x63d8_35d9) < brush.shape.flip_y_probability {
                    -1.0
                } else {
                    1.0
                },
            ]
        } else {
            [1.0, 1.0]
        };
        if !stamp && self.uniform_changing {
            dab.mark_uniform_change();
        }
        let active_tip_color = if self.allow_tip_colors && brush.active_tip_colors() {
            brush.tip_color(image as usize).filter(|color| color.is_active())
        } else {
            None
        };
        let active_ribbon_color = if self.allow_tip_colors && active_tip_color.is_none() {
            brush.active_ribbon_color()
        } else {
            None
        };
        let colors = self.pose_colors(evaluated.pose, brush);
        dab.color_rgba_linear = match (active_tip_color, active_ribbon_color) {
            (Some(layer_core::PictureColor::Picture), _) => {
                [1.0, 1.0, 1.0, evaluated.values.opacity.clamp(0.0, 1.0)]
            }
            (Some(layer_core::PictureColor::SecondColor), _)
            | (None, Some(layer_core::PictureColor::SecondColor)) => {
                let mut color = resolve_color(
                    self.space, colors, &evaluated.values, evaluated.values.opacity,
                    brush, variant, self.stroke_seed,
                );
                color[3] = colors[0][3] * evaluated.values.opacity.clamp(0.0, 1.0);
                color
            }
            (None, Some(layer_core::PictureColor::Picture)) => {
                let mut color = resolve_color(
                    self.space, colors, &evaluated.values, evaluated.values.opacity,
                    brush, variant, self.stroke_seed,
                );
                color[3] = evaluated.values.opacity.clamp(0.0, 1.0);
                color
            }
            _ if stamp && brush.shape.amplitude_law == layer_core::AmplitudeLaw::OneSided => {
                resolve_one_sided_color(
                    self.space, colors, brush, evaluated.pose, self.ordered_context().has_tilt(),
                    colors[0][3] * evaluated.values.opacity.clamp(0.0, 1.0), variant, self.stroke_seed,
                )
            }
            _ => resolve_color(
                self.space, colors, &evaluated.values, evaluated.values.opacity,
                brush, variant, self.stroke_seed,
            ),
        };
        (dab, size_s, spread, unthinned_center)
    }

    fn emit_dry(
        &mut self,
        evaluated: EvaluatedDab,
        prev_pose: Option<DynamicPoint>,
        brush: &BrushSnapshot,
        output: &mut Vec<Dab>,
        damage: &mut Rect,
    ) {
        let mut dab = evaluated.dab;
        let opening = self.last_contact.is_none();
        connect_contact(self.last_contact, &mut dab, ContactLink::Pose);
        if !opening
            && let Some(prev) = prev_pose
            && let Some(contact) = self.dry_end_contact(prev, evaluated.pose, brush, evaluated.variant, evaluated.index, None)
        {
            dab.previous_contact[0] = contact;
        }
        self.last_contact = Some(dab);
        if dab.motion != [0.; 2] || opening {
            let ending = self.dry_completion
                .as_mut()
                .map(|path| path.append(dab))
                .unwrap_or_default();
            if !opening {
                if !self.consume_dab_budget() {
                    return;
                }
                include_dab(damage, dab);
                output.push(dab);
                self.record_contact(evaluated.pose, evaluated.variant, evaluated.index, 0, 1, false);
            }
            for dab in ending {
                if !self.consume_dab_budget() {
                    return;
                }
                include_dab(damage, dab);
                output.push(dab);
            }
        }
    }

    fn anchor_radius(&self, anchor: &Anchor, brush: &BrushSnapshot) -> f32 {
        let values = self.mapped_values(&self.rule_inputs(anchor.pose, brush, anchor.variant, self.dab_index), brush, None);
        let geom = self.tip_geometry(anchor.pose, &values, brush, [0.0; 2], None);
        let pose = brush.contact.unwrap().dry.unwrap()
            .pose(anchor.pose.point.tilt[0].hypot(anchor.pose.point.tilt[1]));
        let radii = dry_radii(geom.radii, pose);
        radii[0].min(radii[1])
    }

    fn anchor_contact(&self, anchor: &Anchor, brush: &BrushSnapshot) -> EvaluatedDab {
        let mut evaluation = self.evaluation;
        self.evaluate_variant(&mut evaluation, anchor.pose, brush, anchor.variant, self.dab_index, None)
    }

    fn imprint(&self, pose: DynamicPoint, brush: &BrushSnapshot) -> EvaluatedDab {
        let mut evaluated = self.anchor_contact(
            &Anchor {
                pose,
                variant: random_variant(self.rng),
                landing: None,
            },
            brush,
        );
        evaluated.dab.motion = [0.; 2];
        evaluated.dab.previous = [evaluated.dab.radii[0], evaluated.dab.radii[1], evaluated.dab.rotation[0], evaluated.dab.rotation[1]];
        evaluated.dab.previous_contact = evaluated.dab.contact;
        evaluated
    }

    pub(crate) fn finish_lift(&mut self, brush: &BrushSnapshot, output: &mut Vec<Dab>) -> Rect {
        let mut damage = Rect::EMPTY;
        let rest = self.rest.take();
        if self.opening() {
            if let Some(mut rest) = rest && pose_flow(rest.pose, brush) > 0.0 {
                if let Some(peak) = rest.tap_pressure {
                    rest.pose.point.pressure = rest.pose.point.pressure.max(peak);
                }
                let tap = self.imprint(rest.pose, brush);
                include_dab(&mut damage, tap.dab);
                output.push(tap.dab);
                self.record_contact(tap.pose, tap.variant, tap.index, 0, 1, true);
            }
            if self.taper.is_none() {
                self.dry_completion = Some(Default::default());
            }
            return damage;
        }
        let Some(mut anchor) = self.anchor.clone() else {
            return damage;
        };
        if let Some(model) = &anchor.landing {
            damage = damage.union(self.append_continuation(
                model.endpoint(),
                brush,
                model.as_ref(),
                output,
            ));
            if let Some(last) = self.last {
                anchor.pose = DynamicPoint {
                    point: StrokePoint {
                        elapsed_micros: last.point.elapsed_micros,
                        ..anchor.pose.point
                    },
                    ..last
                };
            }
        }
        let end = self.anchor_contact(&anchor, brush);
        let end_dab = end.dab;
        self.emit_dry(end, self.evaluation.last, brush, output, &mut damage);
        if self.taper.is_some() {
            self.last = Some(anchor.pose);
        }
        if let Some(path) = &mut self.dry_completion {
            for dab in path.finish_with(end_dab) {
                include_dab(&mut damage, dab);
                output.push(dab);
            }
        }
        damage
    }

    fn next_random(&mut self) -> u32 {
        self.rng = random_variant(self.rng);
        self.rng
    }
}

fn size_jitter(brush: &BrushSnapshot, variant: u32) -> f32 {
    if supports_tip_variation(brush) {
        1.0 + signed_unit(hash32(variant ^ 0x31e7_9db5)) * brush.shape.size_jitter
    } else { 1.0 }
}

fn random_variant(mut value: u32) -> u32 {
    value ^= value << 13;
    value ^= value >> 17;
    value ^= value << 5;
    value
}

pub(crate) fn wrap_pi(a: f32) -> f32 {
    (a + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}
pub(crate) fn resting_heading(f: f32, turn: f32) -> f32 { -wrap_pi(std::f32::consts::FRAC_PI_4 * (1.0 + f) + turn) }
pub(crate) fn half_open_unit(value: u32) -> f32 { ((value >> 8) as f32) * (1.0 / 16_777_216.0) }

#[allow(clippy::too_many_arguments)]
pub(crate) fn mapping_amount(brush: &BrushSnapshot, target: BrushTarget, sensor: BrushSensor) -> f32 {
    brush.mappings.iter().take(MAX_BRUSH_MAPPINGS)
        .find(|m| m.target == target && m.sensor == sensor)
        .map_or(0.0, |m| {
            let peak = if m.output_scale >= 0.0 { m.output_bias + m.output_scale } else { m.output_bias };
            if m.combine == layer_core::BrushCombine::Multiply && peak > 0.0 {
                (m.output_scale / peak).clamp(-1.0, 1.0)
            } else { m.output_scale.clamp(-1.0, 1.0) }
        })
}

fn signed_pressure_factor(a: f32, p: f32) -> f32 {
    if a >= 0.0 { 1.0 - a * (1.0 - p) } else { 1.0 + a * p }
}

fn signed_speed_factor(a: f32, speed: f32) -> f32 {
    let v = speed.clamp(0.0, 1.0);
    if a >= 0.0 { 1.0 - a * v } else { 1.0 + a * (1.0 - v) }
}

fn chord_arc_length(
    stroke: &DabGenerator, p0: Option<DynamicPoint>, p1: DynamicPoint, p2: DynamicPoint, p3: Option<DynamicPoint>, brush: &BrushSnapshot,
) -> (f32, f32) {
    let clen = (p2.position().x - p1.position().x).hypot(p2.position().y - p1.position().y);
    let pieces = if clen.is_finite() { ((clen / 4.0).ceil() as usize).clamp(1, 64) } else { 1 };
    let ((down, dh), mut prev, mut prev_ink, mut arc, mut phase) =
        (stroke.base_down_ink(brush), p1.position(), p1.base_ink, p1.stroke_distance, p1.stroke_diameters);
    for i in 1..=pieces {
        let t = i as f32 / pieces as f32;
        let to = if i < pieces {
            catmull_rom(
                p0.map(DynamicPoint::position), p1.position(), p2.position(), p3.map(DynamicPoint::position), t,
            )
        } else { p2.position() };
        let l = (to.x - prev.x).hypot(to.y - prev.y);
        arc += l;
        if stroke.size_changed {
            let to_ink = (p1.base_ink.is_some() || p2.base_ink.is_some())
                .then(|| p1.base_ink.unwrap_or(down).lerp(p2.base_ink.unwrap_or(down), t, stroke.space, dh));
            phase += stroke.phase_credit(prev_ink, to_ink, l, brush);
            prev_ink = to_ink;
        }
        prev = to;
    }
    (arc, if stroke.size_changed { phase } else { 0.0 })
}

#[allow(clippy::too_many_arguments)]
fn query_tip_geometry(
    brush: &BrushSnapshot, ctx: layer_core::OrderedStrokeContext,
    size_bounds: (f32, f32), base_d: f32, base_aspect: f32,
    (diameter_reg, aspect_reg): (f32, f32), pose: DynamicPoint, [heading, chord_len]: [f32; 2],
    taper: Option<ordered_taper::TaperQuery<'_>>,
) -> TipGeometry {
    if brush.shape.amplitude_law == layer_core::AmplitudeLaw::Symmetric {
        let d = tip_diameter_in(size_bounds, base_d, diameter_reg);
        let a = finite_or(aspect_reg, base_aspect).clamp(0.02, 50.0);
        return TipGeometry {
            diameter: d, roundness: 1.0 / a, radii: [d * 0.5, d * 0.5 / a], offset: [0.0; 2], taper: None,
        };
    }
    let def = layer_core::BrushOptions::default();
    let (o, (lower_raw, upper_raw)) = (brush.options.as_deref().unwrap_or(&def), size_bounds);
    let d0 = if base_d.is_finite() { base_d.max(0.5) } else { 1.0 };
    let (l, u) = (d0.min(lower_raw), d0.max(upper_raw));
    let h_cap = if o.spacing_caps_size {
        layer_core::spacing_ceiling_px(brush.spacing, brush.tip == layer_core::BrushTip::AnalyticEllipse)
    } else { MAX_BRUSH_DIAMETER };
    let width_at = |x: f32| (l + (d0 - l) * x.max(0.0)).min(u);
    let sz_p = mapping_amount(brush, BrushTarget::Diameter, BrushSensor::Pressure);
    let sz_s = mapping_amount(brush, BrushTarget::Diameter, BrushSensor::Speed);
    let a = if ctx.pressure_active() { signed_pressure_factor(sz_p, pose.response_lanes[0]) } else { 1.0 };
    let x = (a * signed_speed_factor(sz_s, pose.speed).max(0.0)).max(0.0);
    let (point, lanes) = (pose.point, pose.response_lanes);
    let (drawn, lean) = (width_at(x), point.tilt[0].hypot(point.tilt[1]));
    let alpha = (if lean > 0.0 { point.tilt[1].atan2(point.tilt[0]) } else { 0.0 }) - std::f32::consts::FRAC_PI_2;
    let reach = |ch| layer_core::tilt_reach(lean, o.effective_tilt_angle(ch));
    let r_size = if ctx.has_tilt() && o.size_tilt > 0.0 { reach(layer_core::TiltGateChannel::Size) } else { 0.0 };
    let comp_f = layer_core::tilt_compression_factor(o.tilt_compression, heading, alpha, chord_len);
    let g = (o.size_tilt * r_size * comp_f * layer_core::tip_size_unit_px(&brush.tip)).max(0.0);
    let d = (drawn + g).min(drawn.max(h_cap));
    let w = (d - g).max(0.001);
    let base_r = (if base_aspect > 1.0 { 1.0 / base_aspect } else { base_aspect }).clamp(0.05, 1.0);
    let r0 = base_r * (1.0 - o.pressure_roundness_amount * (1.0 - lanes[3].clamp(0.0, 1.0)));
    let old_r_ratio = (w / (w + g)) * width_at(x * r0) / drawn.max(0.001) + (g / (w + g));
    let mut r = old_r_ratio;
    if ctx.has_tilt() && (!ctx.in_pad || o.preview.is_some_and(|p| p.tilt_enabled)) {
        let rt = reach(layer_core::TiltGateChannel::Roundness);
        r *= o.tilt_roundness_max * (1.0 - rt) + (1.0 - o.tilt_roundness_amount) * rt;
    }
    let taper_hit = taper.map(|tq| {
        let [mut s, o_base, k] = tq.eased_triple(pose.stroke_distance);
        let fading = tq.plan.fading();
        let x1 = if fading {
            (signed_pressure_factor(sz_p, lanes[0] * k) * signed_speed_factor(sz_s, pose.speed).max(0.0)).max(0.0)
        } else { x };
        if fading && drawn > 0.0 { s *= width_at(x1) / drawn; }
        let j = w / (w + g);
        let d_factor = j * s + (1.0 - j);
        let round_out = if (fading || j < 1.0) && old_r_ratio > 0.0 {
            let j_new = if d_factor > 0.0 { j * s / d_factor } else { j };
            let r_new = if fading { (lanes[3] * k).clamp(0.0, 1.0) } else { lanes[3].clamp(0.0, 1.0) };
            let r0_new = base_r * (1.0 - o.pressure_roundness_amount * (1.0 - r_new));
            let new_r_ratio = 1.0 - j_new + j_new * width_at(x1 * r0_new) / width_at(x1).max(0.001);
            (r * (new_r_ratio / old_r_ratio)).clamp(0.05, 20.0)
        } else { r };
        ordered_taper::TaperHit { d: d_factor, s: s.clamp(0.0, 1.0), o_mult: o_base, k, fading, round_out }
    });
    let rg = if ctx.has_tilt() && !ctx.in_pad { layer_core::tilt_reach(lean, o.global_tilt_angle) } else { 0.0 };
    let offset = if rg > 1.0 / 1024.0 {
        let off = d * 0.5 * rg * std::f32::consts::FRAC_1_SQRT_2;
        [alpha.cos() * off, alpha.sin() * off]
    } else { [0.0; 2] };
    TipGeometry { diameter: d, roundness: r, radii: [d * 0.5, d * 0.5 * r], offset, taper: taper_hit }
}

pub(super) fn tip_diameter_in((lower, upper): (f32, f32), fallback: f32, diameter: f32) -> f32 {
    finite_or(diameter, fallback).clamp(lower, upper).clamp(0.01, MAX_BRUSH_DIAMETER)
}

fn tip_diameter(brush: &BrushSnapshot, diameter: f32) -> f32 {
    tip_diameter_in(brush.resolved_size_bounds(), brush.diameter, diameter)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ContactLink { Pose, Heading, Motion }

impl ContactLink {
    pub(super) fn of(brush: &BrushSnapshot) -> Self {
        if has_strands(brush) { Self::Heading }
        else if layer_core::is_hard_contact(brush.execution, brush.contact, brush.rendering)
            && brush.contact.is_some_and(|contact| contact.fiber_strength == 0.) { Self::Motion }
        else { Self::Pose }
    }
}

fn connect_contact(previous: Option<Dab>, dab: &mut Dab, link: ContactLink) {
    let previous = previous.unwrap_or(*dab);
    dab.previous = [previous.radii[0], previous.radii[1], previous.rotation[0], previous.rotation[1]];
    dab.previous_contact = previous.contact;
    dab.motion = [dab.center.x - previous.center.x, dab.center.y - previous.center.y];
    if link != ContactLink::Pose { carry_heading(incoming_heading(&previous, link), dab, link); }
}

pub(super) fn incoming_heading(dab: &Dab, link: ContactLink) -> [f32; 2] {
    if dab.motion != [0.; 2] || link == ContactLink::Motion { dab.motion } else { [dab.previous_contact[1], dab.previous_contact[3]] }
}

pub(super) fn has_strands(brush: &BrushSnapshot) -> bool {
    is_swept_contact(brush) && brush.contact.is_some_and(|c| c.has_strands())
}

fn carry_heading(incoming: [f32; 2], dab: &mut Dab, link: ContactLink) {
    let length = if link == ContactLink::Motion { 1. } else { incoming[0].hypot(incoming[1]) };
    let heading = if length > 0. { incoming.map(|v| v / length) } else { [0.; 2] };
    [dab.previous_contact[1], dab.previous_contact[3]] = heading;
}

pub(super) fn extend_link(incoming: [f32; 2], dab: &mut Dab, diameter: f32, link: ContactLink) {
    carry_heading(incoming, dab, link);
    if link == ContactLink::Heading { dab.contact[2] = dab.previous_contact[2] + dab.motion[0].hypot(dab.motion[1]) / diameter; }
}

fn dry_radii(radii: [f32; 2], pose: layer_core::BrushDryPose) -> [f32; 2] {
    [radii[0] * pose.radii[0], radii[1] * pose.radii[1]]
}

/// Smoothly distributes an endpoint correction over a replaceable contact
/// tail. The first contact remains attached to the stable frontier and the last
/// contact receives the full correction.
pub(crate) fn lock_dab_tail(dabs: &mut [Dab], modeled_endpoint: Point, target: Point) {
    if dabs.is_empty() {
        return;
    }
    let correction = Point {
        x: target.x - modeled_endpoint.x,
        y: target.y - modeled_endpoint.y,
    };
    let count = dabs.len();
    let last = count.saturating_sub(1).max(1) as f32;
    let mut previous_weight = 0.0;
    for (index, dab) in dabs.iter_mut().enumerate() {
        let linear = if count == 1 { 1.0 } else { index as f32 / last };
        let smooth = linear * linear * (3.0 - 2.0 * linear);
        let weight = smooth.powf(CORRECTION_EASING);
        dab.center.x += correction.x * weight;
        dab.center.y += correction.y * weight;
        dab.motion[0] += correction.x * (weight - previous_weight);
        dab.motion[1] += correction.y * (weight - previous_weight);
        previous_weight = weight;
    }
}

pub(crate) fn taper_prediction(dabs: &mut [Dab], origin: Point, amount: f32) {
    if amount <= 0. { return; }
    let Some(first) = dabs.iter().find(|dab| dab.motion != [0.; 2]) else {
        return;
    };
    let length: f32 = dabs.iter().map(|d| d.motion[0].hypot(d.motion[1])).sum();
    let first_length = first.motion[0].hypot(first.motion[1]);
    let start = ((origin.x-first.center.x+first.motion[0])*first.motion[0]
        +(origin.y-first.center.y+first.motion[1])*first.motion[1])
        / first_length.max(0.000001);
    let start = start.clamp(0., first_length);
    if length <= start { return; }
    let scale = |distance: f32| {
        let t = ((distance - start) / (length - start)).clamp(0., 1.);
        1. - 0.25 * amount * t * t * (3. - 2. * t)
    };
    let mut distance = 0.;
    for dab in dabs {
        let previous_size = scale(distance);
        distance += dab.motion[0].hypot(dab.motion[1]);
        let size = scale(distance);

        dab.radii[0] *= size;
        dab.radii[1] *= size;
        dab.previous[0] *= previous_size;
        dab.previous[1] *= previous_size;
    }
}

pub(crate) fn dabs_cover_point(dabs: &[Dab], point: Point) -> bool {
    dabs.iter().any(|dab| {
        let dx = point.x - dab.center.x;
        let dy = point.y - dab.center.y;
        let local_x = dab.rotation[0].mul_add(dx, dab.rotation[1] * dy);
        let local_y = (-dab.rotation[1]).mul_add(dx, dab.rotation[0] * dy);
        let normalized = (local_x / dab.radii[0].max(0.005)).powi(2)
            + (local_y / dab.radii[1].max(0.005)).powi(2);
        normalized <= 0.04
    })
}

pub(crate) fn damage_for_dabs(dabs: &[Dab]) -> Rect {
    let mut damage = Rect::EMPTY;
    for dab in dabs {
        include_dab(&mut damage, *dab);
    }
    damage
}

impl DynamicPoint {
    fn position(self) -> Point {
        self.point.position
    }
}

impl Registers {
    fn at(&mut self, target: BrushTarget) -> &mut f32 {
        match target {
            BrushTarget::Diameter => &mut self.diameter,
            BrushTarget::Opacity => &mut self.opacity,
            BrushTarget::Flow => &mut self.flow,
            BrushTarget::Hardness => &mut self.hardness,
            BrushTarget::Spacing => &mut self.spacing,
            BrushTarget::Aspect => &mut self.aspect,
            BrushTarget::Rotation => &mut self.rotation,
            BrushTarget::ScatterAlong => &mut self.scatter_along,
            BrushTarget::ScatterAcross => &mut self.scatter_across,
            BrushTarget::Hue => &mut self.hue,
            BrushTarget::Saturation => &mut self.saturation,
            BrushTarget::Lightness => &mut self.lightness,
            BrushTarget::SecondaryColor => &mut self.secondary_color,
            BrushTarget::GrainDepth => &mut self.grain_depth,
            BrushTarget::GrainFillGaps => &mut self.grain_fill_gaps,
            BrushTarget::GrainInteriorStreaks => &mut self.grain_interior_streaks,
            BrushTarget::GrainEdgeSoftness => &mut self.grain_edge_softness,
            BrushTarget::GrainTextureWidth => &mut self.grain_texture_width,
            BrushTarget::Pull => &mut self.pull,
            BrushTarget::Deposit => &mut self.deposit,
            BrushTarget::Dilution => &mut self.dilution,
            BrushTarget::DeformStrength => &mut self.deform_strength,
            BrushTarget::Count => &mut self.count,
            BrushTarget::ShiftAlong => &mut self.shift[0],
            BrushTarget::ShiftAcross => &mut self.shift[1],
        }
    }
}

struct RuleInputs<'a> {
    stroke: &'a DabGenerator,
    point: DynamicPoint,
    lean: f32,
    variant: u32,
    dab_index: u32,
    diameter: f32,
    steady: bool,
}

impl RuleInputs<'_> {
    fn apply(&self, brush: &BrushSnapshot, rules: &[BrushMapping], values: &mut Registers, transfer: Option<Transfer>) { self.apply_rules::<false>(brush, rules, values, transfer, 0); }
    fn apply_rules<const SKIP: bool>(&self, brush: &BrushSnapshot, rules: &[BrushMapping], values: &mut Registers, transfer: Option<Transfer>, skip_scatter: u8) {
        let rules = &rules[..rules.len().min(MAX_BRUSH_MAPPINGS)];
        let mut done = 0u32;
        for (start, first) in rules.iter().enumerate() {
            let target = first.target;
            if done & (1 << target as u32) != 0 { continue; }
            done |= 1 << target as u32;
            if target == BrushTarget::Rotation && brush.mixes_stamp_paint() {
                RuleInputs { steady: true, ..*self }.total::<false>(brush, rules, start, target, &mut values.steady_rotation, transfer);
            }
            if SKIP && ((target == BrushTarget::ScatterAlong && skip_scatter & 1 != 0) || (target == BrushTarget::ScatterAcross && skip_scatter & 2 != 0)) {
                self.total::<true>(brush, rules, start, target, values.at(target), transfer);
            } else { self.total::<false>(brush, rules, start, target, values.at(target), transfer); }
        }
    }

    #[inline(always)]
    fn total<const SKIP: bool>(&self, brush: &BrushSnapshot, rules: &[BrushMapping], start: usize, target: BrushTarget, slot: &mut f32, transfer: Option<Transfer>) {
        let mut sum = RuleSum::new(target, *slot);
        for (index, mapping) in rules.iter().enumerate().skip(start).filter(|(_, mapping)| mapping.target == target) {
            if SKIP && index == start && mapping.is_starting_value() { continue; }
            self.take(&mut sum, brush, index, mapping, transfer);
        }
        *slot = sum.total();
    }

    #[inline(always)]
    fn take(&self, sum: &mut RuleSum, brush: &BrushSnapshot, index: usize, mapping: &BrushMapping, transfer: Option<Transfer>) {
        if !self.feels(mapping.sensor) { return; }
        let (key, scale) = match mapping.rule.as_deref() {
            None => (index as u32, None),
            Some(rule) if (!rule.when.is_empty() || rule.scale.is_some()) && !self.counts(brush, rule) => return,
            Some(rule) => (rule.key, rule.scale.as_ref()),
        };
        let input = self.sense(brush, mapping.sensor, key);
        let change = taper::mapping_output(brush, mapping, input, transfer.filter(|transfer| transfer.mapping == index));
        match scale {
            None => sum.take(mapping.combine, change),
            Some(scale) => sum.take_share(mapping.combine, change, scale.height(self.sense(brush, scale.sensor, 0))),
        }
    }

    fn feels(&self, sensor: BrushSensor) -> bool { sensor != BrushSensor::Twist || self.stroke.barrel_twist }

    #[inline(never)]
    fn counts(&self, brush: &BrushSnapshot, rule: &BrushRule) -> bool {
        self.hold(brush, &rule.when) && rule.scale.as_ref().is_none_or(|scale| self.feels(scale.sensor))
    }

    fn hold(&self, brush: &BrushSnapshot, when: &[layer_core::BrushCondition]) -> bool {
        when.iter().all(|when| when.holds(self.sense(brush, when.sensor, 0)))
    }

    #[inline]
    fn sense(&self, brush: &BrushSnapshot, sensor: BrushSensor, key: u32) -> f32 {
        let point = self.point;
        let salt = key.wrapping_mul(0x9e37_79b9);
        match sensor {
            BrushSensor::Pressure => point.point.pressure,
            BrushSensor::Speed => point.speed,
            BrushSensor::Direction => point.direction_turns,
            BrushSensor::TiltMagnitude => self.lean,
            BrushSensor::TiltDirection => {
                (point.point.tilt[1].atan2(point.point.tilt[0]) / std::f32::consts::TAU).rem_euclid(1.0)
            }
            BrushSensor::Twist if !self.stroke.barrel_twist => 0.0,
            BrushSensor::Twist => (point.point.twist / std::f32::consts::TAU).rem_euclid(1.0),
            BrushSensor::StrokeDistance => point.stroke_distance,
            BrushSensor::StrokeTime => point.point.elapsed_micros as f32 / 1_000_000.0,
            BrushSensor::Random if self.steady => 0.5,
            BrushSensor::Random => hash_to_unit(self.variant ^ salt),
            BrushSensor::FadeSteps if brush.path.fade_steps == 0 => 0.0,
            BrushSensor::FadeSteps => self.dab_index as f32 / brush.path.fade_steps as f32,
            BrushSensor::StrokeRandom => hash_to_unit(hash32(self.stroke.stroke_seed ^ salt ^ 0x517c_c1b7)),
            BrushSensor::StrokeDiameters => if self.stroke.size_changed { point.stroke_diameters } else { point.stroke_distance / self.diameter },
        }
    }
}

pub(super) fn pack_stamp_dab_metadata(tilt_fade: [f32; 2], grain_direction_radians: f32, diameter: f32) -> [f32; 4] {
    [tilt_fade[0], tilt_fade[1], grain_direction_radians, diameter.max(0.01)]
}

fn pack_native_stamp_grain(
    evaluated: &EvaluatedDab,
    image: u32,
    legacy_diameter: f32,
    dab: &mut Dab,
) {
    dab.previous_contact = pack_stamp_dab_metadata(
        evaluated.tilt_fade,
        evaluated.direction_radians,
        legacy_diameter,
    );
    dab.previous[3] = image as f32;
    let Some(frame) = evaluated.grain_frame else {
        return;
    };
    if frame.follows_stroke {
        let path_point = evaluated.pose.position();
        dab.previous[0] = 0.0;
        dab.previous[1] = dab.center.x - path_point.x;
        dab.previous[2] = dab.center.y - path_point.y;
        dab.previous_contact = [
            evaluated.tilt_fade[0],
            evaluated.tilt_fade[1],
            frame.path_direction,
            frame.stroke_width,
        ];
    }
    if frame.contact {
        dab.material[0] = frame.load;
        dab.material[3] = frame.interior_streaks;
        if frame.moving_contact {
            dab.previous[1] = frame.edge_softness;
        } else {
            dab.contact[1] = frame.edge_softness;
        }
    }
}

const SECOND_TIP_SEED: u32 = 0x5345_4332;

fn shift_color_pair(space: RgbSpace, shift: Option<[Option<ColorSlotShift>; 2]>, raw: [[f32; 4]; 2]) -> [[f32; 4]; 2] {
    let Some(shifts) = shift else { return raw; };
    [0, 1].map(|slot| shifts[slot].map_or(raw[slot], |shift| shift.apply(space, raw[slot])))
}

fn second_hit_from(
    space: RgbSpace, color_shift: Option<[Option<ColorSlotShift>; 2]>, pigment: Option<&StrokePigment>, mut dab: Dab,
) -> Dab {
    if let (Some(pigment), Some(pair)) = (pigment, dab.live.base_colors()) {
        let shifted = shift_color_pair(space, color_shift, pair);
        let rgb = pigment.color(shifted);
        dab.color_rgba_linear[..3].copy_from_slice(&rgb);
        dab.live = dab.live.with_base_colors(Some(shifted));
    }
    dab.as_second_tip()
}

fn push_second_raw(
    space: RgbSpace, color_shift: Option<[Option<ColorSlotShift>; 2]>, second: &mut SecondGenerator, raw: &mut Vec<Dab>, hits: &mut Vec<Dab>,
) {
    if second.generator.taper.is_some() {
        second.staged_taper.append(raw);
    } else {
        let pigment = second.parent_pigment.as_deref();
        hits.extend(raw.drain(..).map(|dab| second_hit_from(space, color_shift, pigment, dab)));
    }
}

#[derive(Clone, Debug)]
struct StrokePigment {
    space: RgbSpace, stroke_seed: u32, stroke_only: BrushSnapshot, zero: DynamicPoint, values: Registers,
}

impl StrokePigment {
    fn color(&self, pair: [[f32; 4]; 2]) -> [f32; 3] {
        let rgba = if self.stroke_only.shape.amplitude_law == layer_core::AmplitudeLaw::OneSided {
            resolve_one_sided_color(self.space, pair, &self.stroke_only, self.zero, false, 1.0, 0, self.stroke_seed)
        } else {
            resolve_color(self.space, pair, &self.values, 1.0, &self.stroke_only, 0, self.stroke_seed)
        };
        [rgba[0], rgba[1], rgba[2]]
    }
}

fn prepare_stroke_pigment(space: RgbSpace, stroke_seed: u32, brush: &BrushSnapshot) -> StrokePigment {
    let mut stroke_only = brush.clone();
    stroke_only.second_brush = None;
    stroke_only.color_dynamics.stamp_hue_jitter = 0.0;
    stroke_only.color_dynamics.stamp_saturation_jitter = 0.0;
    stroke_only.color_dynamics.stamp_lightness_jitter = 0.0;
    stroke_only.color_dynamics.stamp_secondary_jitter = 0.0;
    let color_rules: Vec<_> = brush.mappings.iter().filter(|m| {
        matches!(m.target, BrushTarget::Hue | BrushTarget::Saturation | BrushTarget::Lightness | BrushTarget::SecondaryColor)
            && m.when().is_empty()
            && m.scale().is_none()
            && (m.output_scale == 0.0 || m.sensor == BrushSensor::StrokeRandom)
    }).cloned().collect();
    stroke_only.mappings = Arc::from([]);
    if let Some(opts) = stroke_only.options.as_deref().filter(|o| o.darkness_jitter[0] != 0.0) {
        let mut o = opts.clone();
        o.darkness_jitter[0] = 0.0;
        stroke_only.options = Some(Arc::new(o));
    }
    let zero = DynamicPoint {
        point: StrokePoint {
            position: Point::default(),
            pressure: 0.0,
            tilt: [0.0; 2],
            twist: 0.0,
            elapsed_micros: 0,
        },
        response_lanes: [0.0; 5],
        speed: 0.0,
        direction_turns: 0.0,
        direction_unwrapped: 0.0,
        stroke_distance: 0.0,
        stroke_diameters: 0.0,
        base_ink: None,
    };
    let mut values = Registers::default();
    if brush.shape.amplitude_law != layer_core::AmplitudeLaw::OneSided && !color_rules.is_empty() {
        let stroke = DabGenerator { stroke_seed, ..DabGenerator::new(space) };
        let inputs = stroke.rule_inputs(zero, brush, 0, 0);
        inputs.apply(brush, &color_rules, &mut values, None);
    }
    StrokePigment { space, stroke_seed, stroke_only, zero, values }
}

fn stroke_color_from_seed(space: RgbSpace, stroke_seed: u32, brush: &BrushSnapshot) -> [f32; 3] {
    prepare_stroke_pigment(space, stroke_seed, brush)
        .color([brush.color_rgba_linear, brush.color_dynamics.secondary_color_rgba_linear])
}

fn stamp_dab_seed(stroke_seed: u32, dab_index: u32, particle_index: u32) -> u32 {
    hash32(
        stroke_seed
            ^ dab_index.wrapping_mul(0x9e37_79b9)
            ^ particle_index.wrapping_mul(0x85eb_ca6b),
    )
}

fn lerp_stroke_point(a: StrokePoint, b: StrokePoint, t: f32, elapsed_micros: u32, twist: f32) -> StrokePoint {
    StrokePoint {
        position: Point { x: mix(a.position.x, b.position.x, t), y: mix(a.position.y, b.position.y, t) },
        pressure: mix(a.pressure, b.pressure, t),
        tilt: [mix(a.tilt[0], b.tilt[0], t), mix(a.tilt[1], b.tilt[1], t)],
        twist, elapsed_micros,
    }
}

fn lerp_dynamic(a: DynamicPoint, b: DynamicPoint, t: f32, elapsed: u32, twist: f32, dir: f32, ((down, down_tip), space): ((StrokeInk, [f32; 7]), RgbSpace)) -> DynamicPoint {
    DynamicPoint {
        point: lerp_stroke_point(a.point, b.point, t, elapsed, twist),
        response_lanes: std::array::from_fn(|i| mix(a.response_lanes[i], b.response_lanes[i], t)),
        speed: mix(a.speed, b.speed, t),
        direction_turns: dir,
        direction_unwrapped: mix(a.direction_unwrapped, b.direction_unwrapped, t),
        stroke_distance: mix(a.stroke_distance, b.stroke_distance, t),
        stroke_diameters: mix(a.stroke_diameters, b.stroke_diameters, t),
        base_ink: if a.base_ink.is_none() && b.base_ink.is_none() { None } else { Some(a.base_ink.unwrap_or(down).lerp(b.base_ink.unwrap_or(down), t, space, down_tip)) },
    }
}

pub(crate) fn interpolate_point(a: StrokePoint, b: StrokePoint, t: f32) -> StrokePoint {
    let elapsed = (f64::from(a.elapsed_micros)
        + f64::from(b.elapsed_micros.saturating_sub(a.elapsed_micros)) * f64::from(t)).round() as u32;
    lerp_stroke_point(a, b, t, elapsed, mix_angle(a.twist, b.twist, t, std::f32::consts::TAU))
}

fn interpolate(a: DynamicPoint, b: DynamicPoint, t: f32, down: (StrokeInk, [f32; 7]), space: RgbSpace) -> DynamicPoint {
    let elapsed = mix(a.point.elapsed_micros as f32, b.point.elapsed_micros as f32, t) as u32;
    lerp_dynamic(a, b, t, elapsed, mix_angle(a.point.twist, b.point.twist, t, std::f32::consts::TAU),
        mix_angle(a.direction_turns, b.direction_turns, t, 1.0), (down, space))
}

fn ordered_interpolate(a: DynamicPoint, b: DynamicPoint, t: f32, down: (StrokeInk, [f32; 7]), space: RgbSpace) -> DynamicPoint {
    if t <= 0.0 { return a; }
    let (la, lb) = (a.point.tilt[0].hypot(a.point.tilt[1]), b.point.tilt[0].hypot(b.point.tilt[1]));
    let lean = mix(la, lb, t);
    let elapsed = (f64::from(a.point.elapsed_micros)
        + (f64::from(b.point.elapsed_micros) - f64::from(a.point.elapsed_micros)) * f64::from(t)).round() as u32;
    let mut out = lerp_dynamic(a, b, t, elapsed, b.point.twist, b.direction_turns, (down, space));
    out.point.tilt = if lb > 0.0 {
        [b.point.tilt[0] * (lean / lb), b.point.tilt[1] * (lean / lb)]
    } else { [lean, 0.0] };
    out
}

fn dyn_pt(point: StrokePoint, response_lanes: [f32; 5], speed: f32, stroke_distance: f32, stroke_diameters: f32, base_ink: Option<StrokeInk>) -> DynamicPoint {
    DynamicPoint {
        point,
        response_lanes,
        speed,
        direction_turns: 0.0,
        direction_unwrapped: 0.0,
        stroke_distance,
        stroke_diameters,
        base_ink,
    }
}

fn spacing_credit(a: f64, b: f64, len: f64) -> f64 {
    if len <= 0.0 { 0.0 }
    else if (b - a).abs() <= 1e-12 * a.max(b) { len / (0.5 * (a + b)) }
    else { ((b - a) / a).ln_1p() / ((b - a) / len) }
}

fn spacing_invert(a: f64, b: f64, len: f64, need: f64) -> f64 {
    if need <= 0.0 || len <= 0.0 { 0.0 }
    else if (b - a).abs() <= 1e-12 * a.max(b) { (0.5 * (a + b) * need).min(len) }
    else { let k = (b - a) / len; (a * (k * need).exp_m1() / k).clamp(0.0, len) }
}

fn advance_credit(credit: &mut f64, ga: f64, gb: f64, q0: f64, q1: f64) -> Option<f64> {
    let (earned, need) = (spacing_credit(ga, gb, q1 - q0), (1.0 - *credit).max(0.0));
    if earned >= need { *credit = 0.0; Some((q0 + spacing_invert(ga, gb, q1 - q0, need)).min(q1)) }
    else { *credit += earned; None }
}

fn advance_floored_credit(credit: &mut f64, sa: f64, sb: f64, floor: f64, p0: f64, p1: f64) -> Option<f64> {
    if (sa < floor) != (sb < floor) && (sb - sa).abs() > 1e-12 {
        let mid = p0 + (p1 - p0) * (floor - sa) / (sb - sa);
        advance_credit(credit, sa.max(floor), floor, p0, mid)
            .or_else(|| advance_credit(credit, floor, sb.max(floor), mid, p1))
    } else {
        advance_credit(credit, sa.max(floor), sb.max(floor), p0, p1)
    }
}

fn tilt_gate(brush: &BrushSnapshot, has_tilt: bool, lean: f32, ch: layer_core::TiltGateChannel) -> f32 {
    let Some(o) = brush.options.as_deref().filter(|o| has_tilt && o.tilt_enabled(ch)) else { return 1.0; };
    layer_core::tilt_reach(lean, o.effective_tilt_angle(ch))
}

fn rest_radius(brush: &BrushSnapshot) -> f32 { REST_DISTANCE_PX / brush.stabilization.input_scale }

fn holds_first_imprint_part(brush: &BrushSnapshot) -> bool {
    if brush.shape.angle_law == layer_core::AngleLaw::Simultaneous { return false; }
    let heading_or_shift = brush.shape.follow_direction != 0.0
        || brush.stamp_grain_eligibility().follows_stroke()
        || brush.path.shift != [0.0; 2]
        || [BrushTarget::ShiftAlong, BrushTarget::ShiftAcross].into_iter().any(|target| brush.changes(target))
        || [BrushSensor::Speed, BrushSensor::Direction].into_iter().any(|sensor| brush.senses(sensor));
    heading_or_shift || (brush.stabilization.filter != layer_core::InputFilter::Ordered && (
        brush.stamp_grain_eligibility().contact
            || (brush.mixes_stamp_paint() && brush.wet_mix.attack > 0.0 && brush.wet_mix.attack < 1.0)
            || brush.all_rules().any(|m| (m.sensor == BrushSensor::Pressure && m.output_scale != 0.0)
                || m.when().iter().any(|w| w.sensor == BrushSensor::Pressure)
                || m.scale().is_some_and(|s| s.sensor == BrushSensor::Pressure))
            || brush.tip_images.iter().any(|img| img.when.iter().any(|w| w.sensor == BrushSensor::Pressure))
            || brush.natural_curves.as_deref().is_some_and(layer_core::CompiledCurveSet::any)
    ))
}

fn holds_first_imprint(brush: &BrushSnapshot) -> bool {
    holds_first_imprint_part(brush)
        || brush.active_second_brush().is_some_and(|second| holds_first_imprint_part(&second.brush))
}

fn catmull_rom(p0: Option<Point>, p1: Point, p2: Point, p3: Option<Point>, t: f32) -> Point {
    let k = |a: Point, b: Point| (b.x - a.x).hypot(b.y - a.y).sqrt().max(1e-4);
    let mix_u = |a: Point, b: Point, l: f32, r: f32, u: f32| {
        let s = (u - l) / (r - l);
        Point { x: a.x + (b.x - a.x) * s, y: a.y + (b.y - a.y) * s }
    };
    let (d12, d01) = (k(p1, p2), p0.map_or(0.0, |a| k(a, p1)));
    let (t1, t2) = (d01, d01 + d12);
    let (u, a2) = (t1 + d12 * t, mix_u(p1, p2, t1, t2, t1 + d12 * t));
    let b1 = p0.map(|a| mix_u(mix_u(a, p1, 0.0, t1, u), a2, 0.0, t2, u));
    let b2 = p3.map(|d| mix_u(a2, mix_u(p2, d, t2, t2 + k(p2, d), u), t1, t2 + k(p2, d), u));
    match (b1, b2) { (Some(x), Some(y)) => mix_u(x, y, t1, t2, u), (Some(x), None) | (None, Some(x)) => x, _ => a2 }
}

fn mix(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }

use layer_core::mix_angle_unwrapped;
fn mix_angle(a: f32, b: f32, t: f32, period: f32) -> f32 { mix_angle_unwrapped(a, b, t, period).rem_euclid(period) }

fn spacing_for(dab: Dab, spacing: f32, offset_px: f32, mix_as_one: bool) -> f32 {
    let floor = if mix_as_one { MIX_AS_ONE_MIN_DAB_DISTANCE } else { MIN_DAB_DISTANCE };
    (dab.radii[0] * 2.0 * spacing.max(0.005) + offset_px.max(0.0)).max(floor)
}

fn include_dab(damage: &mut Rect, dab: Dab) {
    *damage = damage.union(dab.bounds());
}

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

fn hsv_tint_block(a: [f32; 4], seed: u32, salts: [u32; 4]) -> (f32, [f32; 2], [f32; 2]) {
    let u: [f32; 4] = std::array::from_fn(|i| if a[i] > 0.0 { half_open_unit(hash32(seed ^ salts[i])) } else { 0.0 });
    let (l, b) = (u[2] * a[2], u[3] * a[3]);
    ((u[0] - 0.5) * a[0], [1.0 - a[1], u[1] * a[1]], [1.0 - l - b, l])
}

#[allow(clippy::too_many_arguments)]
fn resolve_one_sided_color(
    space: RgbSpace, [primary, sec]: [[f32; 4]; 2], brush: &BrushSnapshot, pose: DynamicPoint, has_tilt: bool,
    alpha: f32, variant: u32, stroke_seed: u32,
) -> [f32; 4] {
    use layer_core::{ResponseChannel as Rc, TiltGateChannel as Tc};
    let (dyn_, def) = (brush.color_dynamics, layer_core::BrushOptions::default());
    let o = brush.options.as_deref().unwrap_or(&def);
    let (p, lean) = (pose.response_lanes[4].clamp(0.0, 1.0), pose.point.tilt[0].hypot(pose.point.tilt[1]));
    let reach = |ch| if has_tilt { layer_core::tilt_reach(lean, o.effective_tilt_angle(ch)) } else { 0.0 };
    let copy_a = |amt: f32, tch, rch| {
        let (a, c) = (amt.max(0.0), brush.natural_curve_sample(rch, p));
        if has_tilt && o.tilt_enabled(tch) {
            let has_c = brush.natural_curves.as_deref().is_some_and(|n| n.table(rch).is_some());
            (a * reach(tch), if has_c { a * c } else { 0.0 })
        } else { (a * c, 0.0) }
    };
    let pairs = [
        copy_a(dyn_.stamp_hue_jitter, Tc::HueJitter, Rc::HueJitter),
        copy_a(dyn_.stamp_saturation_jitter, Tc::SaturationJitter, Rc::SaturationJitter),
        copy_a(dyn_.stamp_lightness_jitter, Tc::LightnessJitter, Rc::LightnessJitter),
        copy_a(o.darkness_jitter[0], Tc::DarknessJitter, Rc::DarknessJitter),
    ];
    let (mut hc, mut sc, mut vc) =
        hsv_tint_block(pairs.map(|x| x.0), variant, [0xa341_316c, 0xc801_3ea4, 0xad90_777d, 0x7e95_761e]);
    let a2 = pairs.map(|x| x.1);
    if a2.iter().any(|&v| v > 0.0) {
        let (h2, s2, v2) = hsv_tint_block(a2, variant, [0x517c_c1b7, 0x2722_0a95, 0x94d0_49bb, 0xbf58_476d]);
        (hc, sc, vc) = (hc + h2, [sc[0] + s2[0] - 1.0, sc[1] + s2[1]], [vc[0] + v2[0] - 1.0, vc[1] + v2[1]]);
    }
    let st = [
        dyn_.stroke_hue_jitter, dyn_.stroke_saturation_jitter, dyn_.stroke_lightness_jitter, o.darkness_jitter[1],
    ];
    let (hs, ss, vs) =
        hsv_tint_block(st.map(|v| v.max(0.0)), stroke_seed, [0x9e37_79b9, 0x243f_6a88, 0xb7e1_5163, 0x85a3_08d3]);
    let off = |t, rch, tch| {
        mapping_amount(brush, t, BrushSensor::Pressure) * brush.natural_curve_sample(rch, p)
            + mapping_amount(brush, t, BrushSensor::TiltMagnitude) * reach(tch)
    };
    let fin = |v: f32, d: f32| if v.is_finite() { v.clamp(-4.0, 4.0) } else { d };
    let comp = |s: [f32; 2], c: [f32; 2], o: f32| (fin(s[0] * c[0], 1.0), fin(s[1] * c[0] + c[1] + o, 0.0));
    let dh = fin(hs + hc + off(BrushTarget::Hue, Rc::Hue, Tc::Hue), 0.0);
    let (sk, sb) = comp(ss, sc, off(BrushTarget::Saturation, Rc::Saturation, Tc::Saturation));
    let (vk, vb) = comp(vs, vc, off(BrushTarget::Lightness, Rc::Brightness, Tc::Brightness));
    let (c1, c2) = copy_a(dyn_.stamp_secondary_jitter, Tc::SecondaryColorJitter, Rc::SecondaryColorJitter);
    let ss_amt = dyn_.stroke_secondary_jitter.max(0.0);
    let draw = |a: f32, seed: u32, salt: u32| if a > 0.0 { a * half_open_unit(hash32(seed ^ salt)) } else { 0.0 };
    let mix = (draw(c1, variant, 0x62b8_2175) + draw(c2, variant, 0xd1b5_4a32)
        + draw(ss_amt, stroke_seed, 0x1319_8a2e)
        + off(BrushTarget::SecondaryColor, Rc::SecondaryColor, Tc::SecondaryColor)).clamp(0.0, 1.0);
    let id = dh == 0.0 && sk == 1.0 && sb == 0.0 && vk == 1.0 && vb == 0.0;
    if id && mix == 0.0 { return [primary[0], primary[1], primary[2], alpha]; }
    let mut enc = encoded_rgb(space, primary);
    if !id {
        let val = enc[0].max(enc[1]).max(enc[2]);
        let delta = val - enc[0].min(enc[1]).min(enc[2]);
        let (h0, s0) = if delta <= 1e-5 { (0.0, 0.0) } else {
            (hue_turns(enc.map(f64::from), f64::from(val), f64::from(delta)) as f32, delta / val)
        };
        let s = if s0 == 0.0 { 0.0 } else { (sk * s0 + sb).clamp(0.0, 1.0) };
        let (h, v) = ((h0 + dh).rem_euclid(1.0), (vk * val + vb).clamp(0.0, 1.0));
        enc = [5.0, 3.0, 1.0].map(|n| {
            let k = 6.0 * (h + n / 6.0).rem_euclid(1.0);
            v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
        });
    }
    let lin = mixed_as_encoded(space, enc, sec, mix);
    [lin[0], lin[1], lin[2], alpha]
}

fn encoded_rgb(space: RgbSpace, color: [f32; 4]) -> [f32; 3] {
    [0, 1, 2].map(|i| space.encode(f64::from(color[i])) as f32)
}

fn mixed_as_encoded(space: RgbSpace, mut enc: [f32; 3], second: [f32; 4], share: f32) -> [f32; 3] {
    if share > 0.0 {
        let second = encoded_rgb(space, second);
        for i in 0..3 { enc[i] += (second[i] - enc[i]) * share; }
    }
    enc.map(|c| space.decode(f64::from(c)) as f32)
}

fn resolve_color(
    space: RgbSpace, [primary, sec]: [[f32; 4]; 2], values: &Registers, opacity: f32,
    brush: &BrushSnapshot, stamp_variant: u32, stroke_seed: u32,
) -> [f32; 4] {
    let d = brush.color_dynamics;
    let shifted = |value: f32, unit: fn(u32) -> f32, by_stamp: (u32, f32), by_stroke: (u32, f32)| {
        [(stamp_variant, by_stamp), (stroke_seed, by_stroke)].into_iter().fold(value, |sum, (seed, (salt, jitter))| {
            if jitter == 0.0 { sum } else { sum + unit(hash32(seed ^ salt)) * jitter }
        })
    };
    let secondary_mix = shifted(values.secondary_color.clamp(0.0, 1.0), hash_to_unit,
        (0x7e95_761e, d.stamp_secondary_jitter), (0x85a3_08d3, d.stroke_secondary_jitter)).clamp(0.0, 1.0);
    let mut linear = if d.classic_second_color_mix && secondary_mix > 0.0 && secondary_mix < 1.0 {
        mixed_as_encoded(space, encoded_rgb(space, primary), sec, secondary_mix)
    } else {
        [0, 1, 2].map(|i| mix_color(primary[i], sec[i], secondary_mix))
    };
    let hue = shifted(values.hue.clamp(-1.0, 1.0), signed_unit, (0xa341_316c, d.stamp_hue_jitter), (0x9e37_79b9, d.stroke_hue_jitter));
    let sat = shifted(values.saturation.clamp(-1.0, 1.0), signed_unit, (0xc801_3ea4, d.stamp_saturation_jitter), (0x243f_6a88, d.stroke_saturation_jitter));
    let lit = shifted(values.lightness.clamp(-1.0, 1.0), signed_unit, (0xad90_777d, d.stamp_lightness_jitter), (0xb7e1_5163, d.stroke_lightness_jitter));
    if hue != 0.0 || sat != 0.0 || lit != 0.0 {
        let encoded = linear.map(|v| space.encode(f64::from(v)));
        let (low, high) = (encoded.into_iter().fold(0.0_f64, f64::min), encoded.into_iter().fold(1.0_f64, f64::max));
        let span = high - low;
        let (h, s, l) = rgb_to_hsl(encoded.map(|v| (v - low) / span));
        let s = if s == 0.0 { 0.0 } else { (s + f64::from(sat)).clamp(0.0, 1.0) };
        let rgb = hsl_to_rgb((h + f64::from(hue)).rem_euclid(1.0), s, (l + f64::from(lit)).clamp(0.0, 1.0));
        linear = rgb.map(|v| space.decode(v * span + low) as f32);
    }
    [linear[0], linear[1], linear[2], mix_color(primary[3], sec[3], secondary_mix) * opacity.clamp(0.0, 1.0)]
}

fn hue_turns(rgb: [f64; 3], max: f64, delta: f64) -> f64 {
    let sec = if max == rgb[0] { (rgb[1] - rgb[2]) / delta }
        else if max == rgb[1] { (rgb[2] - rgb[0]) / delta + 2.0 }
        else { (rgb[0] - rgb[1]) / delta + 4.0 };
    (sec / 6.0).rem_euclid(1.0)
}

fn rgb_to_hsl(rgb: [f64; 3]) -> (f64, f64, f64) {
    let (maximum, minimum) = (rgb[0].max(rgb[1]).max(rgb[2]), rgb[0].min(rgb[1]).min(rgb[2]));
    let (lightness, delta) = ((maximum + minimum) * 0.5, maximum - minimum);
    if delta == 0.0 { return (0.0, 0.0, lightness); }
    (hue_turns(rgb, maximum, delta), delta / (2.0 * lightness.min(1.0 - lightness)), lightness)
}

fn hsl_to_rgb(hue: f64, saturation: f64, lightness: f64) -> [f64; 3] {
    let chroma = 2.0 * lightness.min(1.0 - lightness) * saturation;
    let sector = hue.rem_euclid(1.0) * 6.0;
    let second = chroma * (1.0 - (sector.rem_euclid(2.0) - 1.0).abs());
    let rgb = match sector.floor() as u32 {
        0 => [chroma, second, 0.0],
        1 => [second, chroma, 0.0],
        2 => [0.0, chroma, second],
        3 => [0.0, second, chroma],
        4 => [second, 0.0, chroma],
        _ => [chroma, 0.0, second],
    };
    let match_value = lightness - chroma * 0.5;
    rgb.map(|value| value + match_value)
}

fn mix_color(a: f32, b: f32, amount: f32) -> f32 {
    if amount == 0.0 {
        return a;
    }
    if amount == 1.0 {
        return b;
    }
    (f64::from(a) + (f64::from(b) - f64::from(a)) * f64::from(amount)) as f32
}

fn signed_unit(value: u32) -> f32 {
    hash_to_unit(value).mul_add(2.0, -1.0)
}

fn hash32(mut value: u32) -> u32 {
    value ^= value >> 16;
    value = value.wrapping_mul(0x7feb_352d);
    value ^= value >> 15;
    value = value.wrapping_mul(0x846c_a68b);
    value ^ (value >> 16)
}

fn mix_seed(seed: u32, stroke: u64) -> u32 {
    let mut value = seed ^ stroke as u32 ^ (stroke >> 32) as u32;
    value ^= value >> 16;
    value = value.wrapping_mul(0x7feb_352d);
    value ^= value >> 15;
    value = value.wrapping_mul(0x846c_a68b);
    value ^= value >> 16;
    value.max(1)
}

fn hash_to_unit(mut value: u32) -> f32 {
    value ^= value >> 16;
    value = value.wrapping_mul(0x7feb_352d);
    value ^= value >> 15;
    ((value as f64 / u32::MAX as f64) as f32).min(1.0 - f32::EPSILON / 2.0)
}

#[cfg(test)]
#[path = "brush/color_tests.rs"]
mod color_tests;

#[cfg(test)]
#[path = "brush/rule_tests.rs"]
mod rule_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use layer_core::{BrushCombine, BrushCurve};

    fn point(x: f32, pressure: f32, micros: u32) -> StrokePoint {
        crate::test_support::point(x, 0., pressure, micros)
    }

    #[test]
    fn a_long_straight_gap_does_not_tessellate_at_the_short_bend_rate() {
        use std::cell::Cell;
        struct Field { evaluations: Cell<usize> }
        impl PositionField for Field {
            fn sample(&self, time: f64) -> (Point, f32) {
                self.evaluations.set(self.evaluations.get() + 1);
                let u = (time / 0.004).clamp(0., 1.);
                (Point { x: (u.powi(3) * (10. + u * (-15. + u * 6.))) as f32, y: 0. }, 1.)
            }
            fn at(&self, time: f64) -> FieldTime { FieldTime { time, clock: 0., rate: 0. } }
            fn acceleration_bound(&self, begin: FieldTime, _: FieldTime) -> f64 { if begin.time < 0.004 { 1e6 } else { 0. } }
        }
        let field = Field { evaluations: Cell::new(0) };
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);

        brush.stabilization.strength = 1.;
        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        let mut output = Vec::new();
        generator.append_with_field(point(0., 1., 0), &brush, Some(&field), &mut output);
        generator.append_with_field(point(1., 1., 1_000_000), &brush, Some(&field), &mut output);
        assert!(field.evaluations.get() < 40, "{} field evaluations", field.evaluations.get());
        assert_eq!(generator.modeled_position(), Some(Point { x: 1., y: 0. }));
    }

    #[test]
    fn contact_lift_closes_the_spacing_gap_and_replays_the_same_point() {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        brush.stabilization.strength = 0.;
        let stroke = Stroke::new(
            StrokeId(17),
            layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
            layer_core::StrokeTool::Brush,
            brush.clone(),
            vec![
                point(0., 0.8, 0),
                point(17., 0.4, 8_000),
                point(31.123, 0., 16_000),
                point(31.123, 0.4, 20_000),
            ],
        )
        .unwrap();
        let mut live = DabGenerator::default();
        live.reset_for_stroke(stroke.id, &brush);
        let mut dabs = Vec::new();
        live.append_points_checked(&stroke.points, &[], &brush, true, &mut dabs, |_, _| true);
        live.finish(&brush, &mut dabs);
        let end = dabs.last().unwrap();
        assert_eq!(end.center.x, 31.123);
        assert!(end.radii[0] < 0.1, "the tip should resolve to a point");
        assert!(end.previous[0] > 0.);
        let mut replay = Vec::new();
        DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut replay);
        assert_eq!(dabs, replay);
    }

    #[test]
    fn retouching_keeps_its_size_through_a_release_without_motion() {
        for preset in [
            layer_core::DefaultBrushPreset::CloneStamp,
            layer_core::DefaultBrushPreset::HealingBrush,
            layer_core::DefaultBrushPreset::SpotHealingBrush,
        ] {
            let mut brush = layer_core::default_brush(preset);
            brush.stabilization.strength = 0.;
            let points = vec![point(0., 0.5, 0), point(5., 0.5, 16_000), point(10., 0.5, 32_000), point(10., 0., 40_000)];
            let stroke =
                Stroke::new(StrokeId(3), layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)), layer_core::StrokeTool::Brush, brush, points).unwrap();
            let mut dabs = Vec::new();
            DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
            let end = dabs.last().unwrap();
            assert_eq!(end.center.x, 10., "{preset:?}");
            assert_eq!(end.radii, dabs[0].radii, "{preset:?}: the stroke ends at its width");
        }
    }

    #[test]
    fn retouching_endpoint_already_emitted_and_residual_span_handle_release_and_size() {
        let target = layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1));
        for preset in [
            layer_core::DefaultBrushPreset::CloneStamp,
            layer_core::DefaultBrushPreset::HealingBrush,
            layer_core::DefaultBrushPreset::SpotHealingBrush,
        ] {
            for with_pressure_size in [false, true] {
                let mut brush = layer_core::default_brush(preset);
                brush.diameter = 120.;
                brush.flow = 0.8;
                brush.stabilization.strength = 0.;
                if !with_pressure_size {
                    brush.mappings = Arc::from([]);
                }
                let down = StrokeInk::from_brush(&brush);
                let narrow = StrokeInk { diameter: 36., ..down };
                let silent = StrokeInk { flow: 0., ..down };

                let emitted_pts = vec![point(0., 0.5, 0), point(100., 0.5, 16_000), point(100., 0., 24_000)];
                let emitted_plain = Stroke::new(StrokeId(10), target, layer_core::StrokeTool::Brush, brush.clone(), emitted_pts.clone()).unwrap();
                let mut plain_dabs = Vec::new();
                DabGenerator::generate(&emitted_plain, RgbSpace::Srgb, &mut plain_dabs);
                assert_eq!(plain_dabs.len(), 2, "{preset:?} pressure={with_pressure_size}: already-emitted stationary release stamps nothing extra");
                assert_eq!(plain_dabs.last().unwrap().center.x, 100.);
                assert_eq!(plain_dabs.last().unwrap().radii, plain_dabs[0].radii, "{preset:?} pressure={with_pressure_size}: stationary release cannot shrink an emitted repair");
                assert!(plain_dabs.iter().all(|d| d.texture_sign == [1., 1.]), "fixed retouch stroke keeps texture_sign untouched");

                let emitted_resize = Stroke::new_with_ink(
                    StrokeId(11), target, layer_core::StrokeTool::Brush, brush.clone(), emitted_pts,
                    Some(Arc::from([(1, down), (2, narrow)])),
                ).unwrap();
                let mut resize_dabs = Vec::new();
                DabGenerator::generate(&emitted_resize, RgbSpace::Srgb, &mut resize_dabs);
                assert_eq!(resize_dabs.len(), 2, "{preset:?} pressure={with_pressure_size}: final Size change on already-emitted lift stamps nothing extra");
                assert_eq!(resize_dabs.last().unwrap().radii, plain_dabs.last().unwrap().radii);

                let residual_pts = vec![point(0., 0.5, 0), point(5., 0.5, 16_000), point(10., 0.5, 32_000), point(10., 0., 40_000)];
                let residual_plain = Stroke::new(StrokeId(12), target, layer_core::StrokeTool::Brush, brush.clone(), residual_pts.clone()).unwrap();
                let mut res_plain_dabs = Vec::new();
                DabGenerator::generate(&residual_plain, RgbSpace::Srgb, &mut res_plain_dabs);
                assert_eq!(res_plain_dabs.len(), 2, "{preset:?} pressure={with_pressure_size}: residual span flushes once");
                assert_eq!(res_plain_dabs.last().unwrap().center.x, 10.);
                assert_eq!(res_plain_dabs.last().unwrap().radii, res_plain_dabs[0].radii, "{preset:?} pressure={with_pressure_size}: residual release keeps width");

                let residual_resize = Stroke::new_with_ink(
                    StrokeId(13), target, layer_core::StrokeTool::Brush, brush.clone(), residual_pts.clone(),
                    Some(Arc::from([(2, down), (3, narrow)])),
                ).unwrap();
                let mut res_resize_dabs = Vec::new();
                DabGenerator::generate(&residual_resize, RgbSpace::Srgb, &mut res_resize_dabs);
                assert_eq!(res_resize_dabs.len(), 2, "{preset:?} pressure={with_pressure_size}: residual span with final Size change keeps old width");
                assert_eq!(res_resize_dabs.last().unwrap().center.x, 10.);
                assert_eq!(res_resize_dabs.last().unwrap().radii, res_plain_dabs.last().unwrap().radii,
                    "{preset:?} pressure={with_pressure_size}: residual resize keeps last radius of residual_plain");

                let residual_zero = Stroke::new_with_ink(
                    StrokeId(14), target, layer_core::StrokeTool::Brush, brush.clone(), residual_pts,
                    Some(Arc::from([(2, down), (3, silent)])),
                ).unwrap();
                let mut res_zero_dabs = Vec::new();
                DabGenerator::generate(&residual_zero, RgbSpace::Srgb, &mut res_zero_dabs);
                assert_eq!(res_zero_dabs.len(), 2, "{preset:?} pressure={with_pressure_size}: residual zero keeps both contacts up to stop");
                assert_eq!(res_zero_dabs.last().unwrap().center.x, 10.);
                assert_eq!(res_zero_dabs.last().unwrap().radii, res_plain_dabs.last().unwrap().radii);
                assert!((res_zero_dabs.last().unwrap().flow - res_plain_dabs.last().unwrap().flow).abs() < 1e-6);
            }

            let mut zero_opacity = layer_core::default_brush(preset);
            zero_opacity.opacity = 0.;
            zero_opacity.flow = 0.;
            zero_opacity.stabilization.strength = 0.;
            assert!(!can_paint_dry_live(&zero_opacity), "{preset:?}: zero opacity stays inactive");

            let mut zero_start = layer_core::default_brush(preset);
            zero_start.diameter = 40.;
            zero_start.flow = 0.;
            zero_start.opacity = 1.;
            zero_start.stabilization.strength = 0.;
            assert!(can_paint_dry_live(&zero_start), "{preset:?}: zero flow with positive opacity tracks input");
            let z0 = StrokeInk::from_brush(&zero_start);
            let hi = StrokeInk { flow: 0.8, ..z0 };
            let lo = StrokeInk { flow: 0.2, ..z0 };
            let gap_pts = vec![
                point(0., 1., 0), point(30., 1., 8_000), point(60., 1., 16_000),
                point(90., 1., 24_000), point(120., 1., 32_000), point(150., 1., 40_000),
                point(180., 1., 48_000),
            ];
            let gap_stroke = Stroke::new_with_ink(
                StrokeId(15), target, layer_core::StrokeTool::Brush, zero_start, gap_pts,
                Some(Arc::from([(1, z0), (2, hi), (3, lo), (4, z0), (5, z0), (6, hi)])),
            ).unwrap();
            let mut gap_dabs = Vec::new();
            DabGenerator::generate(&gap_stroke, RgbSpace::Srgb, &mut gap_dabs);
            assert!(gap_dabs.iter().all(|d| d.flow > 0.), "{preset:?}: no zero-flow dabs emitted");
            assert!(gap_dabs.iter().all(|d| d.center.x >= 30.), "{preset:?}: silent prefix emits nothing");
            assert!(gap_dabs.iter().any(|d| d.texture_sign[0] == 3.), "{preset:?}: uniform retouch marks changing flow");
            assert!(!gap_dabs.iter().any(|d| d.center.x > 120.5 && d.center.x < 150.5), "{preset:?}: zero gap emits nothing inside silent span");
            let resumed = gap_dabs.iter().find(|d| d.center.x > 150.5).expect("resumes after gap");
            assert!(((resumed.center.x - resumed.motion[0]) - 150.).abs() < 1e-3, "{preset:?}: resumed run anchors at gap end without bridging: center={:?}, motion={:?}", resumed.center, resumed.motion);
        }
    }

    #[test]
    fn swept_input_does_not_expand_a_fast_light_stroke_into_stamps() {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        brush.stabilization.strength = 0.;
        let mut generator = DabGenerator::default();
        let mut dabs = Vec::new();
        for (i, x) in [0., 200., 400., 600., 800.].into_iter().enumerate() {
            generator.append(point(x, 0.1, i as u32 * 4_000), &brush, &mut dabs);
        }
        generator.finish(&brush, &mut dabs);
        assert_eq!(dabs.len(), 5);
        for pair in dabs.windows(2) {
            assert_eq!(pair[1].center.x - pair[1].motion[0], pair[0].center.x);
        }
    }

    fn flick(release: &[(f32, f32)], strength: f32) -> (Vec<StrokePoint>, Vec<Dab>) {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        brush.diameter = 18.;
        brush.stabilization.strength = strength;
        let mut points: Vec<_> = (0..60).map(|i| point(i as f32 * 7., 1., i * 4_000)).collect();
        for &(x, pressure) in release {
            points.push(point(x, pressure, points.len() as u32 * 4_000));
        }
        let stroke = Stroke::new(
            StrokeId(23),
            layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
            layer_core::StrokeTool::Brush,
            brush,
            points.clone(),
        )
        .unwrap();
        let mut dabs = Vec::new();
        DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
        (points, dabs)
    }

    fn easing_off(up: f32) -> Vec<(f32, f32)> {
        let mut samples: Vec<_> = (1..=8).map(|i| (413. + i as f32 * 7., 1. - i as f32 * 0.118)).collect();
        samples.push((469., up));
        samples
    }

    #[test]
    fn smoothed_width_changes_where_the_pen_eased_off_and_narrows_to_the_end() {
        for strength in [0.06, 0.19, 1.] {
            let (points, dabs) = flick(&easing_off(0.056), strength);
            let width = |x: f32| dabs.iter().filter(|dab| (dab.center.x - x).abs() < 3.5).map(|dab| dab.radii[0] * 2.).fold(f32::NAN, f32::max);
            let half = points.iter().find(|point| point.pressure < 0.55).unwrap();
            let expected = 18. * (0.01 + 0.99 * half.pressure.powf(1.2));
            assert!(strength > 0.19 || (width(half.position.x) - expected).abs() < 2., "strength {strength}: {} px where the pen drew {expected} px", width(half.position.x));
            let tail: Vec<_> = dabs.iter().filter(|dab| dab.center.x > 455.).map(|dab| dab.radii[0] * 2.).collect();
            assert!(tail.windows(2).all(|pair| pair[1] <= pair[0] + 1e-4), "strength {strength}: {tail:?}");
            assert!(*tail.last().unwrap() < 0.1 * 18., "strength {strength}: {tail:?}");
        }
    }

    #[test]
    fn lift_keeps_the_last_measured_pressure_whatever_the_host_reports() {
        for strength in [0., 0.06, 0.38] {
            let (_, repeated) = flick(&easing_off(0.056), strength);
            for up in [0., 1.] {
                assert_eq!(flick(&easing_off(up), strength).1, repeated, "strength {strength}, up {up}");
            }
            let (_, steady) = flick(&[(413., 1.), (413., 0.)], strength);
            assert_eq!(steady.last().unwrap().radii[0] * 2., 18., "strength {strength}");
        }
    }

    #[test]
    fn swept_simplification_retains_corners_pressure_extrema_and_large_brush_spacing() {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        brush.stabilization.strength = 0.;
        let mut generator = DabGenerator::default();
        let mut dabs = Vec::new();
        generator.append(point(0., 0.1, 0), &brush, &mut dabs);
        generator.append(point(3., 0.1, 4_000), &brush, &mut dabs);
        let mut corner = point(3., 0.1, 8_000);
        corner.position.y = 3.;
        generator.append(corner, &brush, &mut dabs);
        generator.finish(&brush, &mut dabs);
        assert!(dabs.iter().any(|dab| dab.center == Point { x: 3., y: 0. }));
        assert_eq!(dabs.last().unwrap().center, corner.position);

        generator.reset();
        dabs.clear();
        for (i, pressure) in [0.1, 0.9, 0.1].into_iter().enumerate() {
            generator.append(point(i as f32, pressure, i as u32 * 4_000), &brush, &mut dabs);
        }
        assert!(dabs.iter().any(|dab| dab.contact[0] == 0.9));

        generator.reset();
        dabs.clear();
        for (i, (x, pressure)) in [(0., 1.), (2., 1.), (4., 1.), (6., 0.5)]
            .into_iter().enumerate()
        {
            generator.append(point(x, pressure, i as u32 * 4_000), &brush, &mut dabs);
        }
        assert!(dabs.iter().any(|dab| dab.center.x == 4. && dab.contact[0] == 1.),
            "keep the last full-pressure pose before narrowing");

        let mut large = brush;
        large.diameter = 1024.;
        generator.reset();
        dabs.clear();
        for i in 0..=1000 {
            generator.append(point(i as f32, 1., i * 4_000), &large, &mut dabs);
        }
        generator.finish(&large, &mut dabs);
        assert!(dabs.len() <= 4, "large straight brushes retain coarse sampling: {}", dabs.len());
        assert_eq!(dabs.last().unwrap().center.x, 1000.);
    }

    #[test]
    fn curve_fit_retains_broad_contacts_at_their_radius_tolerance() {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        brush.diameter = 1024.;
        assert!(brush.stabilization.strength > 0.);
        let mut generator = DabGenerator::default();
        let mut dabs = Vec::new();
        for i in 0..=500u32 {
            let angle = i as f32 * 0.002;
            let sample = crate::test_support::point(1000. * angle.sin(), 1000. * (1. - angle.cos()), 1., i * 4_000);
            generator.append(sample, &brush, &mut dabs);
        }
        generator.finish(&brush, &mut dabs);
        assert!(dabs.len() <= 12, "a broad arc keeps vertices at 1% of its radius: {}", dabs.len());
    }

    #[test]
    fn dry_completion_keeps_segments_and_bounds_work_on_squiggles() {
        let mut brush=layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
        brush.diameter=1024.;brush.stabilization.strength=0.;
        let samples=(0..=2000).map(|i| {
            let angle=i as f32*0.01;
            let sample=crate::test_support::point(175.*angle.cos(),30.*angle.sin(),1.,i*4_000);
            StrokePoint {tilt:[std::f32::consts::FRAC_PI_4,0.],..sample}
        }).collect::<Vec<_>>();
        let mut generator=DabGenerator::default();
        let mut dabs=Vec::new();
        for &sample in &samples {generator.append(sample,&brush,&mut dabs);}
        generator.finish(&brush,&mut dabs);
        let (completions,ordinary):(Vec<Dab>,Vec<Dab>)=dabs.iter().partition(|d|d.is_completion());
        assert!(completions.len()>2 && completions.len()<=24,
            "{} corrections for {} ordinary segments",completions.len(),ordinary.len());
        assert!(ordinary.len()<=samples.len());
        assert_eq!(ordinary.last().unwrap().center,samples.last().unwrap().position);
    }

    #[test]
    fn prediction_taper_ignores_zero_motion_completion_prefix() {
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
        let mut generator = DabGenerator::default();
        let mut output = Vec::new();
        generator.append(point(0., 1., 0), &brush, &mut output);
        generator.append(point(20., 1., 4_000), &brush, &mut output);
        generator.finish(&brush, &mut output);
        let dab = Dab {
            center: Point { x: 20., y: 0. },
            motion: [20., 0.],
            ..output[0]
        };
        let mut ordinary = vec![
            dab,
            Dab {
                center: Point { x: 40., y: 0. },
                ..dab
            },
        ];
        let mut prefixed = vec![dab.completion([0.; 2], [1., 0.], 1.)];
        prefixed.extend_from_slice(&ordinary);
        let origin = Point { x: 10., y: 0. };
        taper_prediction(&mut ordinary, origin, 1.);
        taper_prediction(&mut prefixed, origin, 1.);
        assert_eq!(&prefixed[1..], ordinary);
    }

    #[test]
    fn prediction_width_uses_geometry_independently_of_material_payload() {
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
        let mut generator = DabGenerator::default();
        let mut dabs = Vec::new();
        for i in 0..4 { generator.append(point(i as f32*20., 1., i*4000), &brush, &mut dabs); }
        generator.finish(&brush, &mut dabs);
        let mut alternate = dabs.clone();
        for d in &mut alternate { d.contact[2] = 19.; d.previous_contact[2] = 37.; }
        taper_prediction(&mut dabs, Point::default(), 1.);
        taper_prediction(&mut alternate, Point::default(), 1.);
        for (a, b) in dabs.iter().zip(&alternate) {
            assert_eq!(a.radii, b.radii);
            assert_eq!(a.previous, b.previous);
        }
        assert!(dabs.first().unwrap().radii[0] > dabs.last().unwrap().radii[0]);
        for pair in dabs.windows(2) { assert_eq!(pair[0].radii, [pair[1].previous[0], pair[1].previous[1]]); }
    }

    #[test]
    fn dry_hover_outlines_the_evaluated_contact_without_advancing_paint() {
        for preset in [
            layer_core::DefaultBrushPreset::Pencil,
            layer_core::DefaultBrushPreset::Charcoal,
        ] {
            let brush = layer_core::default_brush(preset);
            let mut generator = DabGenerator::default();
            generator.reset_for_stroke(StrokeId(29), &brush);
            let control = generator.clone();
            let mut hover = point(20., 1., 0);
            hover.tilt = [0.7, 0.7];
            let mut expected = generator.clone();
            let current = expected.characterize(hover);
            let dab = expected.evaluate(current, &brush).dab;
            assert!(dab.radii.iter().all(|r| *r > 0.));
            assert_eq!(
                generator.cursor_contacts(hover, &brush),
                vec![dab],
                "{preset:?}"
            );
            assert_eq!(
                generator.cursor_contacts(hover, &brush),
                vec![dab],
                "{preset:?}"
            );
            assert_eq!(generator.rng, control.rng, "{preset:?}");
            assert_eq!(generator.last_contact, control.last_contact, "{preset:?}");
        }
    }

    #[test]
    fn the_cursor_shows_one_stamp_at_the_middle_of_every_draw() {
        let mut brush = BrushSnapshot { aspect: 2.5, angle_radians: 0.4, ..Default::default() };
        brush.path.shift = [0.3, -0.2];
        let mut paint = DabGenerator::default();
        paint.reset_for_stroke(StrokeId(29), &brush);
        let sample = point(20.0, 0.4, 0);
        let mut expected = Vec::new();
        let mut stroke = paint.clone();
        stroke.append(sample, &brush, &mut expected);
        stroke.finish(&brush, &mut expected);
        assert_eq!(expected.len(), 1);

        let mut varied = brush;
        varied.shape = layer_core::BrushShape { rotation_jitter: 0.7, size_jitter: 0.3, count: 3, count_jitter: 0.5,
            flip_x_probability: 0.5, flip_y_probability: 0.4, ..varied.shape };
        (varied.path.jitter_along, varied.path.jitter_across) = (0.5, 0.8);
        let random = BrushMapping { sensor: BrushSensor::Random, target: BrushTarget::Rotation, combine: BrushCombine::Add,
            input_min: 0., input_max: 1., output_scale: 2., output_bias: -1., curve: BrushCurve::LINEAR, rule: None };
        varied.mappings = varied.mappings.iter().cloned().chain([random]).collect();
        for scatter_radial in [false, true] {
            varied.path.scatter_radial = scatter_radial;
            for stamps_laid in 0..8 {
                paint.dab_index = stamps_laid;
                let shown = paint.clone().cursor_contacts(sample, &varied);
                let [shown] = shown[..] else { panic!("{} outlines", shown.len()) };
                assert_eq!(
                    (shown.center, shown.radii, shown.rotation, shown.texture_sign),
                    (expected[0].center, expected[0].radii, expected[0].rotation, expected[0].texture_sign),
                );
            }
        }
        varied.shape.flip_x_probability = 1.0;
        assert_eq!(paint.cursor_contacts(sample, &varied)[0].texture_sign, [-1., 1.], "a mirrored tip stays mirrored");
    }

    #[test]
    fn rotated_dab_damage_uses_oriented_extents() {
        let mut damage = Rect::EMPTY;
        include_dab(
            &mut damage,
            Dab {
                center: Point { x: 20.0, y: 30.0 },
                radii: [10.0, 1.0],
                rotation: [0.0, 1.0],
                dilution: 0.0, motion: [0.0; 2],
                color_rgba_linear: [0.0, 0.0, 0.0, 1.0],
                flow: 1.0,
                hardness: 1.0,
                texture_sign: [1.0; 2],
                material: [0.0; 4],
                previous: [0.0; 4],
                contact: [0.0; 4],
                previous_contact: [0.0; 4],
                live: Default::default(),
            },
        );
        assert_eq!(damage.min, Point { x: 18.0, y: 19.0 });
        assert_eq!(damage.max, Point { x: 22.0, y: 41.0 });
    }

    #[test]
    fn hover_heading_rejects_jitter_tracks_short_turns_and_sparse_steps_and_resets_on_jump() {
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::AllaPrima);
        assert!(brush.shape.follow_direction > 0.5);
        let identity = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        let sample = |x: f32, y: f32, elapsed_micros: u32| StrokePoint {
            position: Point { x, y },
            pressure: 1.0,
            tilt: [0.0, 0.0],
            twist: 0.0,
            elapsed_micros,
        };
        let hover_angle = |g: &mut DabGenerator, x: f32, y: f32, elapsed_micros: u32| {
            let p = sample(x, y, elapsed_micros);
            let dab = g.hover_cursor_contacts(p, &brush, Point { x, y }, identity)[0];
            dab.rotation[1].atan2(dab.rotation[0])
        };
        let angle_diff = |a: f32, b: f32| (a - b).sin().atan2((a - b).cos()).abs();

        let mut generator = DabGenerator::default();
        generator.cursor_seed(StrokeId(11), &brush);
        let initial = hover_angle(&mut generator, 100.0, 100.0, 0);
        let mut t = 4_000;
        for (dx, dy) in [
            (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0),
            (-2.0, 2.0), (3.0, -1.0), (-1.0, -3.0), (0.0, 0.0),
        ] {
            let got = hover_angle(&mut generator, 100.0 + dx, 100.0 + dy, t);
            assert!(angle_diff(got, initial) < 1e-5, "jitter ({dx}, {dy}) rotated hover: {got} vs {initial}");
            t += 4_000;
        }

        let mut short_up = initial;
        for step in 1..=8 {
            short_up = hover_angle(&mut generator, 100.0, 100.0 - step as f32, t);
            t += 4_000;
        }
        let expected_up = brush.angle_radians - std::f32::consts::FRAC_PI_2;
        assert!(angle_diff(short_up, expected_up) < 0.05, "8 px start upward failed: {short_up} vs {expected_up}");

        let mut short_right = short_up;
        for step in 1..=10 {
            short_right = hover_angle(&mut generator, 100.0 + step as f32, 92.0, t);
            t += 4_000;
        }
        assert!(angle_diff(short_right, short_up) > 0.8, "10 px turn did not show: {short_right} vs {short_up}");
        assert!(angle_diff(short_right, brush.angle_radians) < 0.75, "10 px turn trailed too far: {short_right} vs {}", brush.angle_radians);

        let mut right = short_right;
        for step in 1..=10 {
            right = hover_angle(&mut generator, 110.0 + 4.0 * step as f32, 92.0, t);
            t += 4_000;
        }
        assert!(angle_diff(right, brush.angle_radians) < 0.05, "rightward glide heading {right}");

        let mut reversed = right;
        for step in 1..=12 {
            reversed = hover_angle(&mut generator, 150.0 - step as f32, 92.0, t);
            t += 4_000;
        }
        assert!(angle_diff(reversed, right) > 1.5, "12 px reversal failed to turn: {reversed} vs {right}");

        let mut sparse = DabGenerator::default();
        sparse.cursor_seed(StrokeId(12), &brush);
        let sparse_init = hover_angle(&mut sparse, 100.0, 100.0, 0);
        let mut st = 400_000;
        let mut sparse_down = sparse_init;
        for step in 1..=6 {
            sparse_down = hover_angle(&mut sparse, 100.0, 100.0 + 6.0 * step as f32, st);
            st += 400_000;
        }
        let expected_down = brush.angle_radians + std::f32::consts::FRAC_PI_2;
        assert!(angle_diff(sparse_down, expected_down) < 0.1, "sparse 400 ms steps failed to rotate: {sparse_down} vs {expected_down}");

        let after_jump = hover_angle(&mut sparse, 500.0, 500.0, st + 8_000);
        assert!(angle_diff(after_jump, sparse_down) < 1e-5, "fast jump snapped heading: {after_jump} vs {sparse_down}");
        let jump_jitter = hover_angle(&mut sparse, 501.0, 499.0, st + 16_000);
        assert!(angle_diff(jump_jitter, sparse_down) < 1e-5, "jitter after jump rotated: {jump_jitter} vs {sparse_down}");
        let after_jump_move = hover_angle(&mut sparse, 500.0, 494.0, st + 24_000);
        assert!(angle_diff(after_jump_move, expected_up) < 0.05, "move after jump dragged old heading: {after_jump_move} vs {expected_up}");
    }

    fn arc_dabs(brush: BrushSnapshot) -> Vec<Dab> {
        let points: Vec<_> = (0..=60u32).map(|i| {
            let t = i as f32 / 60.;
            let mut sample = point(t * 200., 0.8, i * 4_000);
            sample.position.y = 30. * (t * std::f32::consts::PI).sin();
            sample
        }).collect();
        let stroke = Stroke::new(StrokeId(5), layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
            layer_core::StrokeTool::Brush, brush, points).unwrap();
        let mut dabs = Vec::new();
        DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
        assert!(dabs.len() > 8);
        dabs
    }

    #[test]
    fn strand_ink_carries_the_incoming_travel_and_plain_ink_keeps_its_sensors() {
        for (preset, strands) in [(layer_core::DefaultBrushPreset::BrushedInk, true), (layer_core::DefaultBrushPreset::GPen, false)] {
            let dabs = arc_dabs(layer_core::default_brush(preset));
            for pair in dabs.windows(2) {
                let [x, y] = pair[0].motion;
                let length = x.hypot(y);
                let heading = if length > 0. { [x / length, y / length] } else { [0.; 2] };
                let expected = if strands { [pair[0].contact[0], heading[0], pair[0].contact[2], heading[1]] } else { pair[0].contact };
                assert_eq!(pair[1].previous_contact, expected, "{preset:?}");
            }
        }
    }

    #[test]
    fn a_strand_ink_endpoint_extension_runs_its_strands_on() {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::BrushedInk);
        brush.stabilization.strength = 0.;
        brush.diameter = 64.;
        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(7), &brush);
        let mut dabs = Vec::new();
        for i in 0..=20u32 {
            generator.append(point(i as f32 * 10., 0.8, i * 8_000), &brush, &mut dabs);
        }
        let last = *dabs.last().unwrap();
        let start = dabs.len();
        generator.reach_endpoint(Point { x: last.center.x + 8., y: last.center.y }, start, true, &brush, &mut dabs);
        let [extension] = dabs[start..] else { panic!("one extension: {}", dabs.len() - start) };
        let length = last.motion[0].hypot(last.motion[1]);
        assert_eq!(extension.previous_contact, [last.contact[0], last.motion[0] / length, last.contact[2], last.motion[1] / length]);
        assert!((extension.contact[2] - last.contact[2] - 0.125).abs() < 1e-5, "{} after {}", extension.contact[2], last.contact[2]);
    }

    fn scatter_mapping(sensor: BrushSensor, target: BrushTarget) -> BrushMapping {
        BrushMapping {
            sensor,
            target,
            combine: BrushCombine::Add,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: layer_core::SCATTER_DYNAMIC_DIAMETERS,
            output_bias: 0.0,
            curve: BrushCurve::LINEAR,
            rule: None,
        }
    }

    fn scattered_dabs(brush: &BrushSnapshot, pressure: f32, tilt: f32) -> Vec<Dab> {
        let mut generator = DabGenerator::default();
        generator.reset_for_stroke(StrokeId(19), brush);
        let mut dabs = Vec::new();
        for (x, micros) in [(0.0, 0), (400.0, 40_000)] {
            let mut sample = point(x, pressure, micros);
            sample.tilt = [tilt, 0.0];
            generator.append(sample, brush, &mut dabs);
        }
        generator.finish(brush, &mut dabs);
        dabs
    }

    #[test]
    fn a_pressure_mapping_on_scatter_spreads_dabs_both_ways_within_the_stroke_bounds() {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        brush.diameter = 10.0;
        brush.spacing = 0.2;
        brush.path.jitter_across = 0.0;
        brush.mappings = std::sync::Arc::from([scatter_mapping(BrushSensor::Pressure, BrushTarget::ScatterAcross)]);
        let offsets = |brush: &BrushSnapshot, pressure: f32| scattered_dabs(brush, pressure, 0.0).iter().map(|dab| dab.center.y).collect::<Vec<_>>();
        let light = offsets(&brush, 0.1);
        let firm = offsets(&brush, 1.0);
        let spread = |offsets: &[f32]| offsets.iter().map(|y| y.abs()).sum::<f32>() / offsets.len() as f32;
        assert!(firm.iter().any(|&y| y > 2.0) && firm.iter().any(|&y| y < -2.0), "firm pressure must scatter to both sides: {firm:?}");
        assert!(spread(&firm) > 4.0 * spread(&light), "pressure must widen the scatter: light {} firm {}", spread(&light), spread(&firm));
        brush.bounds.minimum_size = 30.0;
        brush.shape.size_jitter = 1.0;
        let reach = brush.conservative_radius();
        let dabs = scattered_dabs(&brush, 1.0, 0.0);
        assert!(dabs.iter().any(|dab| dab.center.y.abs() > 30.0), "dabs held to the minimum size must scatter by it");
        assert!(
            dabs.iter().all(|dab| dab.center.y.abs() + dab.radii[0].max(dab.radii[1]) <= reach),
            "scattered dabs must stay inside the stroke's bounds ({reach})"
        );
    }

    #[test]
    fn a_mapped_radial_spray_grows_smoothly_from_zero() {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        brush.diameter = 100.0;
        brush.spacing = 0.2;
        brush.path.scatter_radial = true;
        brush.path.particle_bias = 0.0;
        brush.path.jitter_along = 1.0;
        brush.path.jitter_across = 0.0;
        brush.mappings = std::sync::Arc::from([scatter_mapping(BrushSensor::TiltMagnitude, BrushTarget::ScatterAcross)]);
        let upright = scattered_dabs(&brush, 1.0, 0.0);
        let leaning = scattered_dabs(&brush, 1.0, 0.01);
        assert_eq!(upright.len(), leaning.len());
        let jump = upright.iter().zip(&leaning).map(|(a, b)| (a.center.y - b.center.y).abs()).fold(0.0, f32::max);
        assert!(jump < 3.0, "a 0.01 tilt must move a radial spray's dabs by at most 0.02 diameters, moved {jump} px");
        assert!(upright.iter().any(|dab| (dab.center.x - upright[0].center.x).abs() > 0.0), "the spray still scatters along the stroke");
    }

    #[test]
    fn identical_stroke_ids_replay_deterministically() {
        let brush = BrushSnapshot {
            mappings: std::sync::Arc::from([
                BrushMapping::pressure_size(),
                BrushMapping {
                    sensor: BrushSensor::Random,
                    target: BrushTarget::ScatterAcross,
                    combine: BrushCombine::Replace,
                    input_min: 0.0,
                    input_max: 1.0,
                    output_scale: 0.5,
                    output_bias: -0.25,
                    curve: BrushCurve::LINEAR, rule: None,
                },
            ]),
            ..BrushSnapshot::default()
        };
        let points = [point(0.0, 1.0, 0), point(20.0, 1.0, 10_000)];
        let render = || {
            let mut generator = DabGenerator::default();
            generator.reset_for_stroke(StrokeId(42), &brush);
            let mut dabs = Vec::new();
            for point in points {
                generator.append(point, &brush, &mut dabs);
            }
            dabs
        };
        assert_eq!(render(), render());
    }

    #[test]
    fn stabilization_filters_position_and_pressure_before_spacing() {
        let brush = BrushSnapshot {
            stabilization: layer_core::BrushStabilization {
                strength: 1.0,
                pressure_smoothing: 1.0,
                ..Default::default()
            },
            ..BrushSnapshot::default()
        };
        let mut generator = DabGenerator::default();
        generator.reset_for_stroke(StrokeId(9), &brush);
        let first = generator.stabilize(point(0.0, 0.0, 0), &brush, None);
        let second = generator.stabilize(point(100.0, 1.0, 10_000), &brush, None);
        assert_eq!(first.position.x, 0.0);
        assert!(second.position.x > 0.0 && second.position.x < 40.0);
        assert!(second.pressure > 0.0 && second.pressure < 0.1);
    }

    #[test]
    fn stationary_spray_is_time_based_and_replayable() {
        let brush = BrushSnapshot {
            path: layer_core::BrushPath {
                continuous_rate_hz: 100.0,
                ..layer_core::BrushPath::default()
            },
            ..BrushSnapshot::default()
        };
        let render = |elapsed: u32| {
            let mut generator = DabGenerator::default();
            generator.reset_for_stroke(StrokeId(13), &brush);
            let mut dabs = Vec::new();
            generator.append(point(20.0, 0.7, 0), &brush, &mut dabs);
            generator.append(point(20.0, 0.7, elapsed), &brush, &mut dabs);
            generator.finish(&brush, &mut dabs);
            dabs
        };
        assert_eq!(render(REST_WINDOW_MICROS).len(), 1);
        let first = render(REST_WINDOW_MICROS + 100_000);
        assert_eq!(first.len(), 11);
        assert_eq!(first, render(REST_WINDOW_MICROS + 100_000));
    }

    #[test]
    fn curve_completion_adds_no_spray_time_and_lands_on_the_held_sample() {
        let mut brush = BrushSnapshot {
            path: layer_core::BrushPath { continuous_rate_hz: 100., ..Default::default() },
            ..Default::default()
        };

        brush.stabilization.strength = 1.;
        let mut generator = DabGenerator::default();
        let mut dabs = Vec::new();
        generator.reset_for_stroke(StrokeId(13), &brush);
        generator.append(point(20., 0.7, 0), &brush, &mut dabs);
        generator.append(point(20., 0.7, REST_WINDOW_MICROS + 100_000), &brush, &mut dabs);
        generator.finish(&brush, &mut dabs);
        assert_eq!(dabs.len(), 11);
        assert_eq!(generator.last.unwrap().point.elapsed_micros, REST_WINDOW_MICROS + 100_000);

        brush.path.continuous_rate_hz = 0.;
        generator.reset_for_stroke(StrokeId(14), &brush);
        dabs.clear();
        generator.append(point(0., 0.7, 0), &brush, &mut dabs);
        generator.append(point(100., 0.7, 4000), &brush, &mut dabs);
        generator.append(point(100., 0., 5000), &brush, &mut dabs);
        let previous = generator.stabilized_input.unwrap();
        let speed = generator.filtered_speed;
        generator.finish(&brush, &mut dabs);
        let last = generator.last.unwrap().point;
        assert_eq!(last.position.x, 100.);
        assert_eq!(last.elapsed_micros, previous.elapsed_micros);
        assert!(previous.pressure > 0.1 && last.pressure < 1e-6);
        assert_eq!(last.tilt, previous.tilt);
        assert_eq!(last.twist, previous.twist);
        assert_eq!(generator.filtered_speed, speed);
        let completed = dabs.clone();
        generator.finish(&brush, &mut dabs);
        assert_eq!(dabs, completed);
    }

    #[test]
    fn paint_charge_depletes_deterministically_with_distance() {
        let brush = BrushSnapshot {
            diameter: 100.0,
            spacing: 0.1,
            wet_mix: layer_core::BrushWetMix {
                charge: 1.0,
                charge_depletion: 1.0,
                ..layer_core::BrushWetMix::default()
            },
            ..BrushSnapshot::default()
        };
        let mut generator = DabGenerator::default();
        generator.reset_for_stroke(StrokeId(17), &brush);
        let mut dabs = Vec::new();
        generator.append(point(0.0, 1.0, 0), &brush, &mut dabs);
        generator.append(point(220.0, 1.0, 20_000), &brush, &mut dabs);
        assert!(dabs.last().unwrap().material[2] < dabs.first().unwrap().material[2] * 0.2);
    }

    #[test]
    fn paint_charge_never_refills_when_a_mapping_widens_the_tip() {
        let brush = BrushSnapshot {
            diameter: 100.0,
            spacing: 0.1,
            wet_mix: layer_core::BrushWetMix { charge: 1.0, charge_depletion: 1.0, ..layer_core::BrushWetMix::default() },
            mappings: std::sync::Arc::from([layer_core::BrushMapping {
                sensor: layer_core::BrushSensor::StrokeDistance,
                input_min: 99.0,
                input_max: 101.0,
                output_scale: 0.8,
                output_bias: 0.2,
                ..layer_core::BrushMapping::pressure_size()
            }]),
            ..BrushSnapshot::default()
        };
        let mut generator = DabGenerator::default();
        generator.reset_for_stroke(StrokeId(18), &brush);
        let mut dabs = Vec::new();
        generator.append(point(0.0, 1.0, 0), &brush, &mut dabs);
        generator.append(point(200.0, 1.0, 20_000), &brush, &mut dabs);
        generator.finish(&brush, &mut dabs);
        assert!(dabs.iter().any(|d| d.radii[0] < 15.0) && dabs.iter().any(|d| d.radii[0] > 45.0));
        for pair in dabs.windows(2) {
            assert!(pair[1].material[2] <= pair[0].material[2] + 1e-6, "charge rose from {} to {} as the tip widened", pair[0].material[2], pair[1].material[2]);
        }
    }

    #[test]
    fn dry_pose_keys_use_physical_inclination_independent_of_azimuth() {
        use layer_core::DefaultBrushPreset as P;
        use crate::input::{to_stroke_point, PressureCurve, ViewTransform};
        for preset in [P::Pencil, P::PointyPencil, P::ShadingPencil, P::Charcoal,
            P::Chalk, P::PastelBlock, P::Crayon] {
            let brush = layer_core::default_brush(preset);
            let dry = brush.contact.unwrap().dry.unwrap();
            for (key, degrees) in [0f32, 40., 60.].into_iter().enumerate() {
                let inclination = degrees.to_radians();
                for azimuth in [-135f32, -45., 0., 30., 45., 90.] {
                    let (sin, cos) = azimuth.to_radians().sin_cos();
                    let mut event = crate::test_support::event(1, crate::PenPhase::Hover, 20.);
                    event.pressure = 1.;
                    event.tilt_radians = [(inclination.sin()*cos).atan2(inclination.cos()),
                        (inclination.sin()*sin).atan2(inclination.cos())];
                    let point = to_stroke_point(event, ViewTransform::IDENTITY, PressureCurve::default(), 0);
                    let mut generator = DabGenerator::default();
                    let pose = generator.characterize(point);
                    let dab = generator.evaluate(pose, &brush).dab;
                    for (actual, expected) in dab.radii.into_iter().zip(dry.poses[key].radii) {
                        assert!((actual - expected*brush.diameter*0.5).abs() < 1e-5,
                            "{preset:?}: {degrees}° at azimuth {azimuth} uses pose {key}: {dab:?}");
                    }
                    for (actual, expected) in dab.contact[1..].iter().zip(dry.poses[key].relief) {
                        assert!((actual - expected).abs() < 1e-6, "{preset:?}: pose relief");
                    }
                    if key > 0 {
                        assert!((dab.rotation[0]-cos).abs() < 1e-6 && (dab.rotation[1]-sin).abs() < 1e-6,
                            "{preset:?}: pose azimuth {azimuth}");
                        assert_eq!(dab.material[3], 1.);
                    }
                }
            }
        }
    }

    fn tip_rotation(brush: &BrushSnapshot, heading: f32, lean: Option<f32>, roll: f32) -> [f32; 2] {
        let mut generator = DabGenerator::default();
        generator.set_barrel_twist(true);
        let (sin, cos) = heading.to_radians().sin_cos();
        let mut rotation = [0.; 2];
        for step in 0..3 {
            let mut sample = point(20., 0.5, step * 8_000);
            sample.position = Point { x: 200. + 40. * step as f32 * cos, y: 200. + 40. * step as f32 * sin };
            sample.tilt = lean.map_or([0.; 2], |degrees| { let (sin, cos) = degrees.to_radians().sin_cos(); [0.5 * cos, 0.5 * sin] });
            sample.twist = roll.to_radians();
            let pose = generator.characterize(sample);
            rotation = generator.evaluate(pose, brush).dab.rotation;
            generator.last = Some(pose);
        }
        rotation
    }

    fn turned([a, b]: [[f32; 2]; 2]) -> f32 {
        (a[0] * b[1] - a[1] * b[0]).atan2(a[0] * b[0] + a[1] * b[1]).to_degrees()
    }

    #[test]
    fn built_in_tips_turn_with_what_their_stroke_is_for() {
        use layer_core::DefaultBrushPreset as P;
        let calm = |preset| {
            let mut brush = layer_core::default_brush(preset);
            brush.shape.rotation_jitter = 0.;
            brush.mappings = brush.mappings.iter().filter(|rule| rule.sensor != BrushSensor::StrokeRandom).cloned().collect();
            brush
        };
        let turns = |preset| {
            let brush = calm(preset);
            let by = |a: (f32, Option<f32>, f32), b: (f32, Option<f32>, f32)| turned([a, b].map(|(heading, lean, roll)| tip_rotation(&brush, heading, lean, roll))).round();
            [by((0., Some(30.), 0.), (40., Some(30.), 0.)), by((0., Some(30.), 0.), (0., Some(70.), 0.)), by((0., Some(30.), 0.), (0., Some(30.), 40.)), by((0., None, 0.), (40., None, 0.))]
        };
        for preset in [P::Sketcher, P::BroadCharcoal, P::CharcoalVeil, P::WetSumi, P::SplitEdgeSumi, P::GrainySumi, P::SplinterSumi, P::SplayedSumi] {
            assert_eq!(turns(preset), [0., 40., 0., if preset == P::Sketcher { 0. } else { 40. }], "{preset:?}");
        }
        assert_eq!(turns(P::PaintingKnife), [0., 40., 40., 40.]);
        for preset in [P::Chisel, P::DryChiselMarker, P::PaintMarkerChisel] {
            assert_eq!(turns(preset), [0., 40., 40., 0.], "{preset:?}");
        }
        for preset in [P::CalligraphyPen, P::FountainPen, P::FloodedReedPen, P::AntiquePen] {
            assert_eq!(turns(preset), [0., 0., 40., 0.], "{preset:?}");
        }
        for preset in [P::BandedInk, P::LeanOilWash, P::PavementChalk, P::OilStick] {
            assert_eq!(turns(preset), [40., 0., 0., 40.], "{preset:?}");
        }
    }

    #[test]
    fn built_in_tips_turn_evenly_as_the_pen_passes_a_half_or_full_turn() {
        for preset in layer_core::DefaultBrushPreset::ALL {
            let brush = layer_core::default_brush(preset);
            let rotation = |lean, roll| tip_rotation(&brush, 0., Some(lean), roll);
            let (lean, roll) = (turned([179., -179.].map(|lean| rotation(lean, 0.))).abs(), turned([359., 1.].map(|roll| rotation(30., roll))).abs());
            assert!(lean < 3. && roll < 3., "{preset:?} jumps {lean}° with the lean and {roll}° with the roll");
        }
    }

    #[test]
    fn dry_strength_scales_calibrated_material_pressure_without_changing_geometry() {
        use layer_core::{DefaultBrushPreset, StrokeTool};
        for preset in [DefaultBrushPreset::Pencil, DefaultBrushPreset::PointyPencil,
            DefaultBrushPreset::ShadingPencil, DefaultBrushPreset::Charcoal,
            DefaultBrushPreset::Chalk, DefaultBrushPreset::PastelBlock, DefaultBrushPreset::Crayon] {
            for (pressure, gain, strength, expected) in [(1., 1., 0.25, 0.25),
                (0.4, 0.75, 0.5, 0.15), (0.8, 1., 1., 0.8), (0., 1., 0.5, 0.)] {
                let mut brush = layer_core::default_brush(preset);
                brush.flow = strength;
                brush.contact.as_mut().unwrap().pressure_gain = gain;
                let mut input = point(20., pressure, 0);
                input.tilt = [std::f32::consts::FRAC_PI_4, 0.];
                let mut generator = DabGenerator::default();
                let current = generator.characterize(input);
                let actual = generator.evaluate(current, &brush).dab;
                brush.flow = 1.;
                let full = DabGenerator::default().evaluate(current, &brush).dab;
                assert!((actual.contact[0] - expected).abs() < 0.000001, "{preset:?}: {actual:?}");
                assert_eq!(actual.flow, 1., "{preset:?}: material pressure is the only Strength path");
                assert_eq!(actual.radii, full.radii, "{preset:?}: size uses physical pressure");
                assert_eq!(actual.rotation, full.rotation);
                assert_eq!(actual.contact[1..], full.contact[1..]);
                assert_eq!(layer_render::DabStyle::for_brush(&brush, StrokeTool::Brush)
                    .contact.unwrap().pressure_gain, gain);
                brush.flow = strength;
                let mut mappings = brush.mappings.to_vec();
                mappings.push(BrushMapping { target: BrushTarget::Flow, output_scale: 0.,
                    output_bias: 0.25, ..BrushMapping::pressure_size() });
                brush.mappings = mappings.into();
                let mapped = DabGenerator::default().evaluate(current, &brush).dab;
                assert!((mapped.contact[0] - expected * 0.25).abs() < 0.000001);
                assert_eq!(mapped.flow, 1.);
                assert_eq!(mapped.radii, actual.radii);
            }
        }
    }

    fn straight_stroke(brush: &BrushSnapshot, pressure: impl Fn(f32) -> f32) -> Vec<Dab> {
        let mut generator = DabGenerator::default();
        generator.reset_for_stroke(StrokeId(77), brush);
        let mut dabs = Vec::new();
        for i in 0..=120_u32 {
            let seconds = i as f32 / 240.;
            generator.append(crate::test_support::point(700. * seconds, 0., pressure(seconds), i * 4_167), brush, &mut dabs);
        }
        generator.finish(brush, &mut dabs);
        dabs
    }

    #[test]
    fn contact_strength_sets_the_paint_that_reaches_the_texture() {
        use layer_core::DefaultBrushPreset as P;
        for preset in [
            P::Sumi, P::FlyingWhite, P::HogFlat, P::GouacheFlat, P::AcrylicRound, P::PaperTowel,
            P::AcrylicFan, P::BristleDab, P::ScatteredGouache, P::OilFineRound,
            P::WetSumi, P::SplitEdgeSumi, P::GrainySumi, P::SplinterSumi, P::SplayedSumi, P::FadingWash, P::SplitLiner, P::BandedInk,
            P::Halftone, P::Crosshatch, P::PaintRoller, P::Inkpen, P::BlackboardChalk, P::PavementChalk, P::ParallelLines,
            P::Worstead, P::Leafield, P::Rake, P::BroadCharcoal, P::PorousGouache, P::GranulatingWash, P::DraggedCharcoal,
            P::WaterMarker, P::DryScript, P::WornHalftone, P::DryFlat, P::CharcoalVeil,
        ] {
            let mut brush = layer_core::default_brush(preset);
            let contrast = brush.grain.as_ref().unwrap().contact_contrast;
            brush.flow = 1.;
            let full = straight_stroke(&brush, |_| 0.6);
            brush.flow = 0.25;
            let light = straight_stroke(&brush, |_| 0.6);
            assert_eq!(full.len(), light.len(), "{preset:?}");
            for (full, light) in full.iter().zip(&light) {
                assert_eq!((light.center, light.radii, light.flow), (full.center, full.radii, full.flow), "{preset:?}");
                let lifted = 0.25 * full.material[0] - 0.75 * WEAKEST_CONTACT_LIFT * full.material[0].min(contrast);
                assert!((light.material[0] - lifted).abs() < 1e-5, "{preset:?}: {}, not {lifted}", light.material[0]);
            }
            brush.flow = 0.;
            assert!(straight_stroke(&brush, |_| 0.6).iter().all(|dab| dab.flow == 0.), "{preset:?} paints at no strength");
        }
    }

    #[test]
    fn sumi_landing_stamps_overlap_however_gently_the_stroke_starts() {
        use layer_core::DefaultBrushPreset as P;
        const INKED_SHARE: f32 = 0.7;
        const TOUCH_AND_SPLATTER: [usize; 3] = [0, 3, 4];
        for (preset, apart) in [
            (P::Sumi, &TOUCH_AND_SPLATTER[..]), (P::WetSumi, &[]), (P::SplitEdgeSumi, &[]), (P::GrainySumi, &[]), (P::SplinterSumi, &[]),
            (P::SplayedSumi, &[]), (P::FadingWash, &[]), (P::SplitLiner, &[]), (P::BandedInk, &[]),
        ] {
            let mut brush = layer_core::default_brush(preset);
            brush.stabilization.strength = 0.;
            let along = |dab: &Dab| (dab.radii[0] * dab.rotation[0]).hypot(dab.radii[1] * dab.rotation[1]) * INKED_SHARE;
            for ramp in [0., 0.04, 0.12] {
                for pressure in [0.03, 0.1, 0.15, 0.2, 0.3, 0.6, 0.9] {
                    let dabs = straight_stroke(&brush, |t| if ramp > 0. { 0.01 + (pressure - 0.01) * (t / ramp).min(1.) } else { pressure });
                    let contacts: Vec<_> = dabs.iter().enumerate().filter(|(i, _)| !apart.contains(i)).map(|(_, dab)| dab).take(20).collect();
                    for pair in contacts.windows(2) {
                        let gap = pair[1].center.x - pair[0].center.x - along(pair[0]) - along(pair[1]);
                        assert!(gap < 0., "{preset:?}: pressure {pressure} over {ramp} s leaves {gap} px of bare paper at {}", pair[0].center.x);
                    }
                }
            }
        }
    }

    #[test]
    fn ragged_landings_stay_inside_the_stroke_and_turn_with_each_stroke() {
        use layer_core::DefaultBrushPreset as P;
        for preset in [P::SplinterSumi, P::BandedInk] {
            let mut brush = layer_core::default_brush(preset);
            for pressure in [0.2, 0.6, 1.] {
                let strokes = [1, 2].map(|seed| {
                    brush.seed = seed;
                    straight_stroke(&brush, |_| pressure)
                });
                for dabs in &strokes {
                    let settled = dabs.last().unwrap().radii[0];
                    assert!(dabs[0].radii[0] <= settled * 1.1, "{preset:?} at {pressure}: lands {} px wide in a {settled} px stroke", dabs[0].radii[0]);
                }
                assert_ne!(strokes[0][0].rotation, strokes[1][0].rotation, "{preset:?} at {pressure}: every landing has the same angle");
            }
        }
    }

    #[test]
    fn dry_default_strength_matches_prior_gain_and_identical_dabs() {
        use layer_core::{DefaultBrushPreset as P,StrokeTool};
        for (preset,prior_gain) in [(P::Pencil,0.7),(P::PointyPencil,0.7),(P::ShadingPencil,0.63),
            (P::Charcoal,0.85),(P::Chalk,0.75),(P::PastelBlock,0.85),(P::Crayon,0.7)] {
            let current=layer_core::default_brush(preset);
            assert!(current.contact.unwrap().dry.unwrap().loading<=1.);
            assert_eq!((current.flow,current.contact.unwrap().pressure_gain),(prior_gain,1.),"{preset:?}: authored defaults");
            let mut prior=current.clone();prior.flow=1.;prior.contact.as_mut().unwrap().pressure_gain=prior_gain;
            for pressure in [0.,0.15,0.4,0.75,1.] {for tilt in [0.,0.25,0.5,0.85,1.] {for azimuth in [0,1] {
                let mut input=point(20.,pressure,0);input.tilt=[0.;2];input.tilt[azimuth]=tilt*std::f32::consts::FRAC_PI_2;
                let mut a=DabGenerator::default();let pose=a.characterize(input);let actual=a.evaluate(pose,&current).dab;
                let expected=DabGenerator::default().evaluate(pose,&prior).dab;
                assert_eq!(actual.contact[0],expected.contact[0],"{preset:?} p={pressure} tilt={tilt}: material pressure");
                assert_eq!(actual.flow,1.);assert_eq!(expected.flow,1.);
                assert_eq!(actual,expected,"{preset:?}: physical geometry and all contact fields");
                assert_eq!(layer_render::DabStyle::for_brush(&current,StrokeTool::Brush).contact.unwrap().pressure_gain,current.contact.unwrap().pressure_gain);
                assert_eq!(layer_render::DabStyle::for_brush(&prior,StrokeTool::Brush).contact.unwrap().pressure_gain,prior_gain);
            }}}
        }
    }

    #[test]
    fn stamp_seeding_is_deterministic_per_dab_and_supports_new_sensors() {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Spray);
        brush.tip = layer_core::BrushTip::AnalyticEllipse;
        brush.stabilization.strength = 0.0;
        brush.path.fade_steps = 4;
        brush.shape.initial_direction = true;
        brush.shape.follow_direction = 1.0;
        brush.shape.rotation_jitter = 0.0;
        brush.mappings = Arc::from([
            BrushMapping {
                sensor: BrushSensor::FadeSteps,
                target: BrushTarget::Flow,
                combine: BrushCombine::Multiply,
                input_min: 0.0,
                input_max: 1.0,
                output_scale: -1.0,
                output_bias: 1.0,
                curve: BrushCurve::LINEAR, rule: None,
            },
            BrushMapping {
                sensor: BrushSensor::StrokeRandom,
                target: BrushTarget::Opacity,
                combine: BrushCombine::Replace,
                input_min: 0.0,
                input_max: 1.0,
                output_scale: 0.5,
                output_bias: 0.5,
                curve: BrushCurve::LINEAR, rule: None,
            },
        ]);
        let stroke_points = [
            crate::test_support::point(0.0, 0.0, 0.8, 0),
            crate::test_support::point(80.0, 0.0, 0.8, 10_000),
            crate::test_support::point(80.0, 80.0, 0.8, 20_000),
        ];
        let run = |split: usize| {
            let mut generator = DabGenerator::new(RgbSpace::Srgb);
            generator.reset_for_stroke(StrokeId(77), &brush);
            let mut out = Vec::new();
            for chunk in stroke_points.chunks(split) {
                for &pt in chunk {
                    generator.append(pt, &brush, &mut out);
                }
            }
            out
        };
        let a = run(1);
        let b = run(3);
        assert_eq!(a, b);
        assert!(a.len() > 4);
        let first_opacity = a[0].color_rgba_linear[3];
        assert!(a.iter().all(|d| (d.color_rgba_linear[3] - first_opacity).abs() < 1e-6));
        assert!(a.first().unwrap().flow > a.last().unwrap().flow);
        assert_eq!(a[0].previous_contact[0].to_bits(), 0);
        assert_eq!(a[0].previous_contact[1].to_bits(), 0);
        assert!(a.iter().all(|d| d.previous == [0.0; 4]));
        assert!(a.iter().skip(1).all(|d| (d.rotation[0] - 1.0).abs() < 1e-4 && d.rotation[1].abs() < 1e-4));
    }

    #[test]
    fn stamp_radial_scatter_bias_tilt_gradation_and_count_100_are_deterministic() {
        let mut base = BrushSnapshot {
            diameter: 20.0,
            hardness: 0.8,
            flow: 0.9,
            spacing: 1.0,
            seed: 0x51a0_0001,
            path: layer_core::BrushPath {
                jitter_along: 2.0,
                jitter_across: 2.0,
                scatter_radial: true,
                particle_bias: 0.0,
                ..layer_core::BrushPath::default()
            },
            shape: layer_core::BrushShape {
                count: layer_core::MAX_BRUSH_STAMP_COUNT,
                tilt_gradation: 0.75,
                ..layer_core::BrushShape::default()
            },
            color_dynamics: layer_core::BrushColorDynamics {
                stamp_hue_jitter: 0.4,
                stamp_saturation_jitter: 0.3,
                stamp_lightness_jitter: 0.25,
                ..layer_core::BrushColorDynamics::default()
            },
            stabilization: layer_core::BrushStabilization {
                strength: 0.0,
                input_scale: 1.0,
                pressure_smoothing: 0.0,
                ..Default::default()
            },
            mappings: Arc::from([]),
            ..BrushSnapshot::default()
        };
        let eval_mean_radius = |brush: &BrushSnapshot, tilt: [f32; 2]| {
            let mut generator = DabGenerator::new(RgbSpace::Srgb);
            generator.reset_for_stroke(StrokeId(99), brush);
            let mut out = Vec::new();
            let pt = StrokePoint {
                position: Point { x: 100.0, y: 100.0 },
                pressure: 1.0,
                tilt,
                twist: 0.0,
                elapsed_micros: 0,
            };
            generator.append(pt, brush, &mut out);
            let mean = out
                .iter()
                .map(|d| (d.center.x - 100.0).hypot(d.center.y - 100.0))
                .sum::<f32>()
                / out.len().max(1) as f32;
            (out, mean)
        };
        assert_eq!(layer_core::MAX_BRUSH_STAMP_COUNT, 100);
        let (dabs_zero, mean_zero) = eval_mean_radius(&base, [0.0, 0.0]);
        assert_eq!(dabs_zero.len(), 100);
        assert_eq!(dabs_zero[0].previous_contact[3], 20.0);
        let max_r = 2.0 * base.diameter + 1e-3;
        assert!(dabs_zero.iter().all(|d| (d.center.x - 100.0).hypot(d.center.y - 100.0) <= max_r));
        let (dabs_again, _) = eval_mean_radius(&base, [0.0, 0.0]);
        assert_eq!(dabs_zero, dabs_again);
        assert!(dabs_zero.iter().filter(|d| d.color_rgba_linear != dabs_zero[0].color_rgba_linear).count() > 50);

        base.path.particle_bias = 0.8;
        let (_, mean_center) = eval_mean_radius(&base, [0.0, 0.0]);
        base.path.particle_bias = -0.8;
        let (_, mean_edge) = eval_mean_radius(&base, [0.0, 0.0]);
        assert!(mean_center < mean_zero * 0.7 && mean_edge > mean_zero * 1.15);

        base.path.scatter_radial = false;
        base.path.particle_bias = 0.8;
        let (_, rect_center) = eval_mean_radius(&base, [0.0, 0.0]);
        base.path.particle_bias = -0.8;
        let (_, rect_edge) = eval_mean_radius(&base, [0.0, 0.0]);
        assert!(rect_center < rect_edge * 0.7);

        let (tilted, _) = eval_mean_radius(&base, [0.9, 0.0]);
        assert_eq!((tilted[0].hardness, tilted[0].flow), (dabs_zero[0].hardness, dabs_zero[0].flow));
        assert_eq!(dabs_zero[0].previous_contact[..2], [0.0; 2]);
        assert!((tilted[0].previous_contact[0] + 0.5625).abs() < 1e-5 && tilted[0].previous_contact[1] == 0.0, "the tilted tip fades away from the pen by 0.75 of a 0.75 lean");

        let mut mapped_count = base.clone();
        mapped_count.mappings = Arc::from([BrushMapping {
            sensor: BrushSensor::Pressure,
            target: BrushTarget::Count,
            output_scale: 1.0,
            output_bias: 0.0,
            ..BrushMapping::pressure_size()
        }]);
        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(100), &mapped_count);
        let mut half = Vec::new();
        generator.append(
            StrokePoint {
                position: Point { x: 100.0, y: 100.0 },
                pressure: 0.25,
                tilt: [0.0; 2],
                twist: 0.0,
                elapsed_micros: 0,
            },
            &mapped_count,
            &mut half,
        );
        generator.finish(&mapped_count, &mut half);
        assert!(half.len() > 15 && half.len() < 35, "mapped count={}", half.len());
    }

    #[test]
    fn stamp_moving_grain_heading_is_continuous_across_wrap() {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Spray);
        brush.stabilization.strength = 0.0;
        brush.diameter = 20.0;
        brush.spacing = 0.25;
        brush.shape.count = 1;
        brush.shape.count_jitter = 0.0;
        brush.path.jitter_along = 0.0;
        brush.path.jitter_across = 0.0;
        brush.shape.initial_direction = false;
        brush.shape.follow_direction = 0.5;
        brush.shape.rotation_jitter = 0.0;

        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(77), &brush);
        let mut dabs = Vec::new();
        let mut x = 100.0_f32;
        let mut y = 100.0_f32;
        generator.append(crate::test_support::point(x, y, 0.8, 0), &brush, &mut dabs);
        let angles_deg = [-2.0_f32, -1.0, -0.1, 0.1, 1.0, 2.0, 10.0, 90.0, 179.0, 181.0, 270.0, 359.0, 359.9, 360.1, 361.0];
        for (i, &deg) in angles_deg.iter().enumerate() {
            let rad = deg.to_radians();
            x += rad.cos() * 20.0;
            y += rad.sin() * 20.0;
            generator.append(
                crate::test_support::point(x, y, 0.8, (i as u32 + 1) * 10_000),
                &brush,
                &mut dabs,
            );
        }
        assert!(dabs.len() > 20);
        let mut crossed_wrap = false;
        for pair in dabs.windows(2) {
            let h0 = pair[0].previous_contact[2];
            let h1 = pair[1].previous_contact[2];
            if h0 < std::f32::consts::TAU && h1 >= std::f32::consts::TAU {
                crossed_wrap = true;
            }
            let diff = (h1 - h0).abs();
            assert!(
                diff < 0.7,
                "heading jumped across wrap: {h0} -> {h1} (diff={diff})"
            );
            let (s0, c0) = (h0 * 0.5).sin_cos();
            let (s1, c1) = (h1 * 0.5).sin_cos();
            let dot = c0 * c1 + s0 * s1;
            assert!(
                dot > 0.9,
                "half-follow grain rotation jumped across wrap: {h0} -> {h1} (dot={dot})"
            );
        }
        assert!(crossed_wrap, "path must cross a full turn wrap");
    }

    #[test]
    fn initial_direction_follow_preserves_replay_tip_rotation() {
        for initial_direction in [true, false] {
            let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
            brush.grain = None;
            brush.aspect = 0.4;
            brush.angle_radians = 0.0;
            brush.spacing = 0.25;
            brush.mappings = std::sync::Arc::from([]);
            brush.shape.initial_direction = initial_direction;
            brush.shape.follow_direction = 0.25;
            brush.shape.rotation_jitter = 0.0;
            brush.path.jitter_along = 0.0;
            brush.path.jitter_across = 0.0;

            let mut generator = DabGenerator::new(RgbSpace::Srgb);
            generator.reset_for_stroke(StrokeId(88), &brush);
            let mut dabs = Vec::new();
            generator.append(crate::test_support::point(100.0, 200.0, 0.8, 0), &brush, &mut dabs);
            generator.append(crate::test_support::point(100.0, 120.0, 0.8, 10_000), &brush, &mut dabs);
            generator.append(crate::test_support::point(100.0, 40.0, 0.8, 20_000), &brush, &mut dabs);
            let last = dabs.last().expect("emitted upward dabs");
            let expected = (-0.25 * std::f32::consts::TAU * 0.25_f32).sin_cos();
            assert!(
                (last.rotation[0] - expected.1).abs() < 1e-4
                    && (last.rotation[1] - expected.0).abs() < 1e-4,
                "initial_direction={initial_direction}: expected -22.5 deg {:?}, got {:?}",
                [expected.1, expected.0],
                last.rotation
            );
        }
    }

    fn heading_brush(follow_direction: f32) -> BrushSnapshot {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        brush.grain = None;
        brush.aspect = 0.4;
        brush.angle_radians = 0.0;
        brush.spacing = 0.1;
        brush.mappings = std::sync::Arc::from([]);
        brush.shape.follow_direction = follow_direction;
        brush.shape.rotation_jitter = 0.0;
        brush.path.jitter_along = 0.0;
        brush.path.jitter_across = 0.0;
        brush
    }

    fn rotation_degrees(dab: &Dab) -> f32 {
        dab.rotation[1].atan2(dab.rotation[0]).to_degrees()
    }

    #[test]
    fn a_wobble_as_the_pen_lands_marks_at_once_and_turns_no_later_dab() {
        let stroke = |brush: &BrushSnapshot, wobble: &[[f32; 2]]| {
            let mut generator = DabGenerator::new(RgbSpace::Srgb);
            generator.reset_for_stroke(StrokeId(94), brush);
            let (mut dabs, mut first) = (Vec::new(), None);
            let path = wobble.iter().copied().chain((0..=40).map(|i| [6.0 * i as f32, 0.0]));
            for (i, [x, y]) in path.enumerate() {
                generator.append(crate::test_support::point(200.0 + x, 200.0 + y, 0.8, i as u32 * 4_000), brush, &mut dabs);
                if first.is_none() {
                    let mut preview = Vec::new();
                    generator.preview().flush_contact(brush, &mut preview);
                    if !dabs.is_empty() || !preview.is_empty() { first = Some(i); }
                }
            }
            (dabs, first.unwrap())
        };
        let apart = |a: &Dab, b: &Dab| (rotation_degrees(a) - rotation_degrees(b) + 540.0).rem_euclid(360.0) - 180.0;
        let mut turning = 0;
        for preset in layer_core::DefaultBrushPreset::ALL {
            let brush = layer_core::default_brush(preset);
            if !brush.is_stamp() || !holds_first_imprint(&brush) || brush.shape.follow_direction != 1.0 { continue; }
            turning += 1;
            let (steady, on_time) = stroke(&brush, &[[0.0, 0.0]]);
            assert_eq!(on_time, 0, "{preset:?}: the preview marks at touch-down");
            for wobble in [[[0.0, 0.0], [-1.0, 0.0], [-2.0, 0.0]], [[0.0, 0.0], [0.0, 1.0], [0.0, 2.0]]] {
                let (dabs, first) = stroke(&brush, &wobble);
                assert_eq!(first, 0, "{preset:?}: the first mark waits for sample {first} after {wobble:?}");
                for (dab, steady) in dabs.iter().zip(&steady) {
                    let turn = apart(dab, steady);
                    assert!(turn.abs() < 15.0, "{preset:?} is turned {turn} degrees after {wobble:?}");
                }
            }
        }
        assert!(turning > 0);
    }

    #[test]
    fn a_mixing_stamp_carries_its_angle_without_the_random_turns() {
        use layer_core::{AngleLaw, BrushMapping, BrushTipImage, DefaultBrushPreset::{AcrylicRound, BristleDab, Scrub}, InputFilter};
        let stroke = |brush: &BrushSnapshot| {
            let points: Vec<_> = (0..=60u32).map(|i| {
                let t = i as f32 / 60.0;
                crate::test_support::point(100.0 + 200.0 * t, 100.0 + 60.0 * (t * 5.0_f32).sin(), 0.8, i * 4_000)
            }).collect();
            let mut stroke = layer_core::Stroke::new(StrokeId(97), layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
                layer_core::StrokeTool::Brush, brush.clone(), points).unwrap();
            stroke.pen_up = true;
            let mut dabs = Vec::new();
            DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
            dabs
        };
        let random = |output_scale: f32, output_bias: f32| BrushMapping {
            sensor: BrushSensor::Random, target: BrushTarget::Rotation, combine: layer_core::BrushCombine::Add, output_scale, output_bias,
            ..BrushMapping::pressure_size()
        };
        let mut mapped = layer_core::default_brush(Scrub);
        (mapped.shape.rotation_jitter, mapped.mappings) = (0.0, std::sync::Arc::from([random(4.0, 0.3)]));
        let mut simultaneous = layer_core::default_brush(BristleDab);
        (simultaneous.shape.angle_law, simultaneous.shape.follow_direction) = (AngleLaw::Simultaneous, 1.0);
        simultaneous.stabilization.filter = InputFilter::Ordered;
        let mut imaged = layer_core::default_brush(AcrylicRound);
        (imaged.shape.rotation_jitter, imaged.mappings) = (0.0, std::sync::Arc::from([random(4.0, 0.3)]));
        imaged.tip_images = imaged.tip.assets().iter().map(|_| BrushTipImage { when: Vec::new(), weight: 1.0, rules: imaged.mappings.clone() }).collect();
        for varied in [layer_core::default_brush(Scrub), layer_core::default_brush(BristleDab), mapped, simultaneous, imaged] {
            let mut steady = varied.clone();
            (steady.shape.rotation_jitter, steady.shape.flip_x_probability, steady.shape.flip_y_probability) = (0.0, 0.0, 0.0);
            if !steady.mappings.is_empty() && varied.shape.rotation_jitter == 0.0 { steady.mappings = std::sync::Arc::from([random(0.0, 2.3)]); }
            steady.tip_images = steady.tip_images.iter().map(|image| BrushTipImage { rules: std::sync::Arc::from([random(0.0, 2.3)]), ..image.clone() }).collect();
            let (varied, steady) = (stroke(&varied), stroke(&steady));
            assert_eq!(varied.len(), steady.len());
            assert!(varied.iter().any(|dab| dab.rotation[0] * dab.motion[0] + dab.rotation[1] * dab.motion[1] < 0.9), "the tip itself still turns at random");
            for (dab, steady) in varied.iter().zip(&steady) {
                assert!((0..2).all(|axis| (dab.motion[axis] - steady.rotation[axis]).abs() < 1e-3), "{:?} against {:?}", dab.motion, steady.rotation);
            }
        }
    }

    #[test]
    fn partial_direction_following_turns_smoothly_through_a_rightward_heading() {
        let brush = heading_brush(0.3);
        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(91), &brush);
        let mut dabs = Vec::new();
        for (i, (x, y)) in [(0.0, 40.0), (40.0, 30.0), (80.0, 25.0), (120.0, 25.0), (160.0, 30.0), (200.0, 40.0)].into_iter().enumerate() {
            generator.append(crate::test_support::point(100.0 + x, 100.0 + y, 0.8, i as u32 * 10_000), &brush, &mut dabs);
        }
        assert!(dabs.len() > 8, "expected a run of dabs, got {}", dabs.len());
        for pair in dabs[1..].windows(2) {
            let turn = (rotation_degrees(&pair[1]) - rotation_degrees(&pair[0]) + 540.0).rem_euclid(360.0) - 180.0;
            assert!(turn.abs() < 10.0, "tip jumped {turn} degrees between neighbouring dabs");
        }
    }

    #[test]
    fn oil_paint_turns_its_tip_through_a_quarter_turn_stroke() {
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::HogFlat);
        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(93), &brush);
        let mut dabs = Vec::new();
        let across = (0..=10).map(|i| (100.0 + 20.0 * i as f32, 100.0));
        let down = (1..=10).map(|i| (300.0, 100.0 + 20.0 * i as f32));
        for (i, (x, y)) in across.chain(down).enumerate() {
            generator.append(crate::test_support::point(x, y, 0.8, i as u32 * 10_000), &brush, &mut dabs);
        }
        let (first, last) = (dabs.first().expect("dabs along the stroke"), dabs.last().unwrap());
        let turn = (rotation_degrees(last) - rotation_degrees(first) + 540.0).rem_euclid(360.0) - 180.0;
        assert!((turn - 90.0).abs() < 5.0, "the tip turned {turn} degrees on a quarter-turn stroke");
    }

    #[test]
    fn a_direction_following_stamp_shows_its_pen_down_imprint_and_lays_it_along_its_first_movement() {
        let brush = heading_brush(1.0);
        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(92), &brush);
        let mut dabs = Vec::new();
        for held in 0..4u32 {
            generator.append(crate::test_support::point(100.0, 100.0, 0.8, held * 50_000), &brush, &mut dabs);
        }
        assert!(dabs.is_empty(), "the imprint waits for a heading while the pen rests");
        let mut shown = Vec::new();
        generator.preview().flush_contact(&brush, &mut shown);
        assert_eq!(shown.len(), 1, "the waiting imprint still shows at pen-down");
        for step in 1..6u32 {
            let along = 20.0 * step as f32;
            generator.append(crate::test_support::point(100.0 + along, 100.0 + along, 0.8, 150_000 + step * 10_000), &brush, &mut dabs);
        }
        assert!(dabs.len() > 4, "expected a run of dabs, got {}", dabs.len());
        assert_eq!((dabs[0].center.x, dabs[0].center.y), (100.0, 100.0), "the first dab is the pen-down imprint");
        for dab in &dabs {
            assert!((rotation_degrees(dab) - 45.0).abs() < 0.5, "dab rotated {} degrees on a 45 degree stroke", rotation_degrees(dab));
        }
    }

    fn dual_brush(join: Option<layer_core::SecondBrushJoin>, follow: f32) -> BrushSnapshot {
        BrushSnapshot {
            diameter: 20.0,
            mappings: std::sync::Arc::from([]),
            second_brush: join.map(|join| {
                let mut second = layer_core::BrushSecond {
                    join,
                    size_ratio: 0.5,
                    ..Default::default()
                };
                second.brush.spacing = 0.5;
                second.brush.shape.follow_direction = follow;
                second.brush.tip = layer_core::BrushTip::Mask(layer_core::AssetId::from("test:second"));
                second
            }),
            ..Default::default()
        }
    }

    fn dual_stroke(brush: &BrushSnapshot, step: f32) -> (Vec<Dab>, Vec<Dab>) {
        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(7), brush);
        let (mut dabs, mut hits) = (Vec::new(), Vec::new());
        let steps = (100.0 / step).round() as u32;
        for i in 0..=steps {
            generator.append(crate::test_support::point(10.0 + i as f32 * step, 50.0, 0.8, i * 4_000), brush, &mut dabs);
            generator.drain_second(&mut hits);
        }
        generator.finish(brush, &mut dabs);
        generator.drain_second(&mut hits);
        (dabs, hits)
    }

    #[test]
    fn a_second_tip_lays_its_own_hits_along_the_path_and_leaves_the_first_tip_unchanged() {
        let (plain, none) = dual_stroke(&dual_brush(None, 0.0), 10.0);
        assert!(none.is_empty());
        let (off_dabs, off_hits) = dual_stroke(&dual_brush(Some(layer_core::SecondBrushJoin::Off), 0.0), 10.0);
        assert_eq!(off_dabs, plain);
        assert!(off_hits.is_empty());
        let (dabs, hits) = dual_stroke(&dual_brush(Some(layer_core::SecondBrushJoin::Multiply), 0.0), 10.0);
        assert_eq!(dabs, plain, "the second tip never touches the first tip's dabs or random sequence");
        assert!(dabs.iter().all(|dab| !dab.is_second_tip()));
        assert_eq!(hits.len(), 21, "a hit every 5 px over 100 px, starting at pen-down");
        for (i, hit) in hits.iter().enumerate() {
            assert!(hit.is_second_tip());
            assert!((hit.center.x - (10.0 + 5.0 * i as f32)).abs() < 1e-3 && hit.center.y == 50.0, "hit {i} at {:?}", hit.center);
            assert_eq!(hit.radii, [5.0, 5.0]);
            assert!((hit.contact[2] - 5.0 * i as f32 / 10.0).abs() < 1e-4, "hit {i} distance {}", hit.contact[2]);
        }
    }

    #[test]
    fn second_tip_hits_do_not_depend_on_how_densely_the_pen_is_sampled() {
        let brush = dual_brush(Some(layer_core::SecondBrushJoin::Multiply), 0.0);
        let (_, coarse) = dual_stroke(&brush, 10.0);
        let (_, fine) = dual_stroke(&brush, 2.5);
        assert_eq!(coarse.len(), fine.len());
        for (a, b) in coarse.iter().zip(&fine) {
            assert!((a.center.x - b.center.x).abs() < 1e-3 && (a.contact[2] - b.contact[2]).abs() < 1e-4, "{:?} != {:?}", a.center, b.center);
        }
    }

    #[test]
    fn a_direction_following_second_tip_waits_for_a_heading_like_the_first_tip() {
        let brush = dual_brush(Some(layer_core::SecondBrushJoin::Multiply), 1.0);
        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(8), &brush);
        let (mut dabs, mut hits) = (Vec::new(), Vec::new());
        for held in 0..3u32 {
            generator.append(crate::test_support::point(100.0, 100.0, 0.8, held * 50_000), &brush, &mut dabs);
            generator.drain_second(&mut hits);
        }
        assert!(hits.is_empty(), "second brush waits for a heading while resting");
        for step in 1..4u32 {
            let along = 10.0 * step as f32;
            generator.append(crate::test_support::point(100.0, 100.0 + along, 0.8, 150_000 + step * 10_000), &brush, &mut dabs);
            generator.drain_second(&mut hits);
        }
        assert_eq!((hits[0].center.x, hits[0].center.y), (100.0, 100.0), "the first hit is at pen-down");
        for hit in &hits {
            let degrees = hit.rotation[1].atan2(hit.rotation[0]).to_degrees();
            assert!((degrees - 90.0).abs() < 0.5, "hit turned {degrees} degrees on a downward stroke");
        }
    }

    #[test]
    fn a_tap_with_a_direction_following_stamp_still_leaves_one_dab() {
        let brush = heading_brush(1.0);
        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(93), &brush);
        let mut dabs = Vec::new();
        generator.append(crate::test_support::point(100.0, 100.0, 0.8, 0), &brush, &mut dabs);
        generator.append_end(crate::test_support::point(100.0, 100.0, 0.8, 30_000), &brush, &mut dabs);
        generator.finish(&brush, &mut dabs);
        assert_eq!(dabs.len(), 1);
        assert!(rotation_degrees(&dabs[0]).abs() < 0.5, "a tap keeps the tip's own angle");
    }

    #[test]
    fn a_resting_pen_lays_its_first_dab_with_its_firmest_pose_whether_it_lifts_or_moves() {
        let mut brush = heading_brush(1.0);
        brush.mappings = std::sync::Arc::from([BrushMapping {
            sensor: BrushSensor::Pressure,
            target: BrushTarget::Diameter,
            combine: BrushCombine::Multiply,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: 1.0,
            output_bias: 0.0,
            curve: BrushCurve::LINEAR, rule: None,
        }]);
        let tap = |pressures: &[f32]| {
            let mut generator = DabGenerator::new(RgbSpace::Srgb);
            generator.reset_for_stroke(StrokeId(94), &brush);
            let mut dabs = Vec::new();
            for (i, pressure) in pressures.iter().enumerate() {
                generator.append(crate::test_support::point(100.0, 100.0, *pressure, i as u32 * 20_000), &brush, &mut dabs);
            }
            generator.append_end(crate::test_support::point(100.0, 100.0, 0.0, 200_000), &brush, &mut dabs);
            generator.finish(&brush, &mut dabs);
            assert_eq!(dabs.len(), 1);
            dabs[0].radii[0]
        };
        let firm = tap(&[0.9]);
        assert!((tap(&[0.9, 0.05]) - firm).abs() < 1e-3, "a softening lift keeps the tap's firmest size");
        assert!(tap(&[0.3, 0.9, 0.2]) > tap(&[0.3]) + 1.0, "pressing harder while resting lays a firmer dab");
        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(95), &brush);
        let mut dabs = Vec::new();
        for (i, pressure) in [0.9, 0.2].into_iter().enumerate() {
            generator.append(crate::test_support::point(100.0, 100.0, pressure, i as u32 * 20_000), &brush, &mut dabs);
        }
        generator.append(crate::test_support::point(140.0, 100.0, 0.2, 60_000), &brush, &mut dabs);
        assert!((dabs[0].radii[0] - firm).abs() < 1e-3, "moving off a softened rest lays the firmest size");
        assert!(dabs[0].rotation[1].abs() < 1e-3, "and turns it with the first movement");
    }

    #[test]
    fn a_drifting_tap_keeps_its_still_paint_for_turning_plain_and_two_tip_stamps() {
        let pressure_flow = || BrushMapping {
            sensor: BrushSensor::Pressure,
            target: BrushTarget::Flow,
            combine: BrushCombine::Multiply,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: 1.0,
            output_bias: 0.0,
            curve: BrushCurve::LINEAR,
            rule: None,
        };
        let pressure_size = || BrushMapping {
            target: BrushTarget::Diameter,
            output_scale: 0.75,
            output_bias: 0.25,
            ..pressure_flow()
        };
        let make_stamp = |follow: f32, rules: &[BrushMapping]| {
            let mut b = heading_brush(follow);
            b.diameter = 40.0;
            b.spacing = 0.25;
            b.flow = 0.8;
            b.mappings = std::sync::Arc::from(rules);
            b
        };
        let turning = make_stamp(1.0, &[pressure_flow(), pressure_size()]);
        let plain = make_stamp(0.0, &[pressure_flow(), pressure_size()]);
        let mut two_tip = make_stamp(1.0, &[pressure_flow(), pressure_size()]);
        let mut second_inner = make_stamp(0.0, &[pressure_flow()]);
        second_inner.spacing = 0.3;
        second_inner.tip = layer_core::BrushTip::Masks {
            assets: std::sync::Arc::from([
                layer_core::AssetId::from("test:a"),
                layer_core::AssetId::from("test:b"),
            ]),
            order: BrushTipOrder::Random,
        };
        second_inner.shape.rotation_jitter = 0.5;
        two_tip.second_brush = Some(layer_core::BrushSecond {
            brush: Box::new(second_inner),
            join: layer_core::SecondBrushJoin::Normal,
            strength: 1.0,
            size_ratio: 0.25,
            size_offset: 0.0,
            main_size: None,
            main_flow: None,
        });
        let mut second_only_pressure = make_stamp(0.0, &[]);
        second_only_pressure.second_brush = Some(layer_core::BrushSecond {
            brush: Box::new(make_stamp(0.0, &[pressure_flow()])),
            join: layer_core::SecondBrushJoin::Multiply,
            strength: 1.0,
            size_ratio: 2.0,
            size_offset: 0.0,
            main_size: None,
            main_flow: None,
        });

        let bell = [0.05_f32, 0.2, 0.5, 0.8, 1.0, 1.0, 0.85, 0.6, 0.3, 0.08];
        let paint = |dabs: &[Dab], second: bool| -> f32 {
            dabs.iter()
                .filter(|d| d.is_second_tip() == second)
                .map(|d| d.flow * std::f32::consts::PI * d.radii[0] * d.radii[1])
                .sum()
        };
        let run_tap = |brush: &BrushSnapshot, drift: f32, curve: &[f32]| -> (Vec<Dab>, Option<usize>, Option<usize>) {
            let mut generator = DabGenerator::new(RgbSpace::Srgb);
            generator.reset_for_stroke(StrokeId(301), brush);
            let mut dabs = Vec::new();
            let (mut first_main, mut first_second) = (None, None);
            let denom = (curve.len().saturating_sub(1)).max(1) as f32;
            for (i, &p) in curve.iter().enumerate() {
                let x = 200.0 + drift * (i as f32 / denom);
                let before = dabs.len();
                generator.append(crate::test_support::point(x, 200.0, p, i as u32 * 8_000), brush, &mut dabs);
                generator.drain_second(&mut dabs);
                if first_main.is_none() && dabs[before..].iter().any(|d| !d.is_second_tip()) {
                    first_main = Some(i);
                }
                if first_second.is_none() && dabs[before..].iter().any(|d| d.is_second_tip()) {
                    first_second = Some(i);
                }
            }
            generator.finish(brush, &mut dabs);
            generator.drain_second(&mut dabs);
            (dabs, first_main, first_second)
        };

        for (name, brush, has_second) in [
            ("turning", &turning, false),
            ("plain", &plain, false),
            ("two_tip", &two_tip, true),
            ("second_only_pressure", &second_only_pressure, true),
        ] {
            let (full_dabs, _, _) = run_tap(brush, 0.0, &[1.0]);
            let full_main = paint(&full_dabs, false);
            let full_second = paint(&full_dabs, true);
            let (still_dabs, _, _) = run_tap(brush, 0.0, &bell);
            let still_main = paint(&still_dabs, false);
            assert!(still_main >= 0.8 * full_main, "{name} still tap main {still_main} < 0.8 * {full_main}");
            if has_second {
                let still_second = paint(&still_dabs, true);
                assert!(still_second >= 0.8 * full_second, "{name} still tap second {still_second} < 0.8 * {full_second}");
            }
            for drift in [0.0_f32, 1.0, 2.0, 4.0] {
                let (dabs, first_main, first_second) = run_tap(brush, drift, &bell);
                let main_paint = paint(&dabs, false);
                assert!(main_paint >= 0.9 * still_main, "{name} drift {drift}px main {main_paint} < 0.9 * {still_main}");
                if has_second {
                    let second_paint = paint(&dabs, true);
                    let still_second = paint(&still_dabs, true);
                    assert!(second_paint >= 0.9 * still_second, "{name} drift {drift}px second {second_paint} < 0.9 * {still_second}");
                    assert_eq!(first_main, first_second, "{name} drift {drift}px main/second release mismatch");
                }
            }
        }

        let mut unsmoothed_two_tip = two_tip.clone();
        unsmoothed_two_tip.stabilization.strength = 0.0;
        let mut preview_gen = DabGenerator::new(RgbSpace::Srgb);
        preview_gen.reset_for_stroke(StrokeId(302), &unsmoothed_two_tip);
        let mut committed = Vec::new();
        for (i, &p) in bell[..6].iter().enumerate() {
            preview_gen.append(crate::test_support::point(200.0 + 2.0 * (i as f32 / 9.0), 200.0, p, i as u32 * 8_000), &unsmoothed_two_tip, &mut committed);
            preview_gen.drain_second(&mut committed);
        }
        assert!(committed.is_empty(), "still inside landing at 1.1px drift");
        let mut preview_dabs = Vec::new();
        let mut preview = preview_gen.preview();
        preview.flush_contact(&unsmoothed_two_tip, &mut preview_dabs);
        preview.drain_second_preview(&mut preview_dabs);
        assert!(preview_dabs.iter().any(|d| !d.is_second_tip()) && preview_dabs.iter().any(|d| d.is_second_tip()));
        let mut lifted = Vec::new();
        preview_gen.finish(&unsmoothed_two_tip, &mut lifted);
        preview_gen.drain_second(&mut lifted);
        assert_eq!(preview_dabs, lifted, "preview and laid print must match bit for bit");

        let mut flick_gen = DabGenerator::new(RgbSpace::Srgb);
        flick_gen.reset_for_stroke(StrokeId(303), &turning);
        let mut flick = Vec::new();
        flick_gen.append(crate::test_support::point(100.0, 100.0, 0.08, 0), &turning, &mut flick);
        flick_gen.append(crate::test_support::point(116.0, 100.0, 0.25, 8_000), &turning, &mut flick);
        flick_gen.append(crate::test_support::point(140.0, 100.0, 0.9, 16_000), &turning, &mut flick);
        flick_gen.finish(&turning, &mut flick);
        assert!(flick[0].flow < 0.2, "fast flick starts light, got flow {}", flick[0].flow);
    }

    #[test]
    fn every_exposed_editor_control_changes_generated_dabs() {
        let stroke = |brush: &BrushSnapshot, seed: u64| {
            let mut generator = DabGenerator::new(RgbSpace::Srgb);
            generator.reset_for_stroke(StrokeId(seed), brush);
            let mut dabs = Vec::new();
            for i in 0..10 {
                let angle = i as f32 * 0.25;
                let p = StrokePoint {
                    position: Point { x: 40.0 + i as f32 * 22.0, y: 80.0 + angle.sin() * 35.0 },
                    pressure: 0.75,
                    tilt: [0.5 * angle.cos(), 0.5 * angle.sin()],
                    twist: 0.3 + i as f32 * 0.2,
                    elapsed_micros: i * 15_000,
                };
                generator.append(p, brush, &mut dabs);
            }
            dabs
        };

        let mut base = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        base.color_rgba_linear = [0.6, 0.25, 0.15, 1.0];
        base.color_dynamics.secondary_color_rgba_linear = [0.1, 0.5, 0.85, 1.0];
        base.diameter = 24.0;
        base.spacing = 0.25;
        base.aspect = 1.0;
        base.angle_radians = 0.0;
        base.stabilization.strength = 0.0;
        base.mappings = Arc::from([]);
        base.shape = Default::default();
        base.path = Default::default();
        let ref_dabs = stroke(&base, 1);
        assert!(ref_dabs.len() > 15);

        let mut squashed = base.clone();
        squashed.aspect = 2.5;
        let squashed_dabs = stroke(&squashed, 1);
        assert_ne!(squashed_dabs[0].radii, ref_dabs[0].radii, "roundness");

        let mut flipped_axis = squashed.clone();
        flipped_axis.aspect = 1.0 / squashed.aspect;
        assert_ne!(stroke(&flipped_axis, 1)[0].radii, squashed_dabs[0].radii, "squash_direction");

        let mut follow_dir = base.clone();
        follow_dir.shape.follow_direction = 1.0;
        assert_ne!(stroke(&follow_dir, 1)[5].rotation, ref_dabs[5].rotation, "follow_direction");

        let mut follow_tilt = base.clone();
        follow_tilt.shape.follow_tilt = 1.0;
        assert_ne!(stroke(&follow_tilt, 1)[5].rotation, ref_dabs[5].rotation, "follow_tilt");

        let mut follow_twist = base.clone();
        follow_twist.shape.follow_twist = 1.0;
        assert_ne!(stroke(&follow_twist, 1)[5].rotation, ref_dabs[5].rotation, "follow_twist");

        let mut flip_x = base.clone();
        flip_x.shape.flip_x_probability = 1.0;
        assert!(stroke(&flip_x, 1).iter().all(|d| d.texture_sign[0] < 0.0), "flip_x");

        let mut flip_y = base.clone();
        flip_y.shape.flip_y_probability = 1.0;
        assert!(stroke(&flip_y, 1).iter().all(|d| d.texture_sign[1] < 0.0), "flip_y");

        let mut multi = base.clone();
        multi.shape.count = 4;
        let multi_dabs = stroke(&multi, 1);
        assert_eq!(multi_dabs.len(), ref_dabs.len() * 4, "count");

        let mut count_jitter = multi.clone();
        count_jitter.shape.count_jitter = 0.9;
        assert!(stroke(&count_jitter, 1).len() < multi_dabs.len(), "count_jitter");

        let mut scatter_along = base.clone();
        scatter_along.path.jitter_along = 2.0;
        let along_dabs = stroke(&scatter_along, 1);
        assert_ne!(along_dabs[5].center, ref_dabs[5].center, "scatter_along");

        let mut scatter_across = base.clone();
        scatter_across.path.jitter_across = 2.0;
        let across_dabs = stroke(&scatter_across, 1);
        assert_ne!(across_dabs[5].center, ref_dabs[5].center, "scatter_across");

        let mut radial = scatter_along.clone();
        radial.path.jitter_across = 2.0;
        let rect_dabs = stroke(&radial, 1);
        radial.path.scatter_radial = true;
        let radial_dabs = stroke(&radial, 1);
        assert_ne!(radial_dabs[5].center, rect_dabs[5].center, "scatter_radial");

        let mut biased = radial.clone();
        biased.path.particle_bias = 0.85;
        assert_ne!(stroke(&biased, 1)[5].center, radial_dabs[5].center, "scatter_bias");

        let mut spacing_jitter = base.clone();
        spacing_jitter.path.spacing_jitter = 0.8;
        assert_ne!(stroke(&spacing_jitter, 1)[5].center, ref_dabs[5].center, "spacing_jitter");

        let mut timed = base.clone();
        timed.path.continuous_rate_hz = 60.0;
        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(2), &timed);
        let mut timed_dabs = Vec::new();
        generator.append(crate::test_support::point(50.0, 50.0, 0.8, 0), &timed, &mut timed_dabs);
        let before_rest = timed_dabs.len();
        generator.append_rest(300_000, &timed, &mut timed_dabs);
        assert!(timed_dabs.len() > before_rest, "timed_emission");

        let mut fade = base.clone();
        fade.path.fade_steps = 8;
        fade.mappings = Arc::from([BrushMapping {
            sensor: BrushSensor::FadeSteps,
            target: BrushTarget::Diameter,
            combine: BrushCombine::Multiply,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: 0.8,
            output_bias: 0.2,
            curve: BrushCurve::LINEAR, rule: None,
        }]);
        let fade_dabs = stroke(&fade, 1);
        assert!(fade_dabs.last().unwrap().radii[0] > fade_dabs[0].radii[0] * 2.0, "fade_steps");

        for (name, edit) in [
            ("stamp_hue_jitter", (|b: &mut BrushSnapshot| b.color_dynamics.stamp_hue_jitter = 0.5) as fn(&mut BrushSnapshot)),
            ("stamp_saturation_jitter", |b| b.color_dynamics.stamp_saturation_jitter = 0.5),
            ("stamp_lightness_jitter", |b| b.color_dynamics.stamp_lightness_jitter = 0.5),
            ("stamp_secondary_jitter", |b| b.color_dynamics.stamp_secondary_jitter = 0.8),
            ("stroke_hue_jitter", |b| b.color_dynamics.stroke_hue_jitter = 0.5),
            ("stroke_saturation_jitter", |b| b.color_dynamics.stroke_saturation_jitter = 0.5),
            ("stroke_lightness_jitter", |b| b.color_dynamics.stroke_lightness_jitter = 0.5),
            ("stroke_secondary_jitter", |b| b.color_dynamics.stroke_secondary_jitter = 0.8),
        ] {
            let mut colored = base.clone();
            edit(&mut colored);
            let dabs = stroke(&colored, 1);
            assert!(
                dabs.iter().zip(&ref_dabs).any(|(a, b)| a.color_rgba_linear != b.color_rgba_linear),
                "{name} must change dab colors"
            );
        }

        let mut sec_a = base.clone();
        sec_a.color_dynamics.stamp_secondary_jitter = 1.0;
        let mut sec_b = sec_a.clone();
        sec_b.color_dynamics.secondary_color_rgba_linear = [0.95, 0.9, 0.05, 1.0];
        assert_ne!(stroke(&sec_a, 1)[3].color_rgba_linear, stroke(&sec_b, 1)[3].color_rgba_linear, "secondary_color");

        let mut pencil = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
        pencil.color_rgba_linear = [0.5, 0.2, 0.1, 1.0];
        pencil.color_dynamics.secondary_color_rgba_linear = [0.1, 0.6, 0.8, 1.0];
        let pencil_ref = stroke(&pencil, 5);
        let mut pencil_flat = pencil.clone();
        pencil_flat.aspect = 2.0;
        assert_ne!(stroke(&pencil_flat, 5)[2].radii, pencil_ref[2].radii, "contact dry roundness");
        let mut pencil_hue = pencil.clone();
        pencil_hue.color_dynamics.stamp_hue_jitter = 0.6;
        assert!(stroke(&pencil_hue, 5).iter().zip(&pencil_ref).any(|(a, b)| a.color_rgba_linear != b.color_rgba_linear), "contact dry color");
    }

    #[test]
    fn multi_tip_stamp_brush_emits_expected_tip_indices_for_all_orders() {
        let assets: Arc<[layer_core::AssetId]> = Arc::from([
            layer_core::AssetId::from(layer_core::ROUGH_BLOB_TIP_ASSET),
            layer_core::AssetId::from(layer_core::SPLATTER_TIP_ASSET),
            layer_core::AssetId::from(layer_core::LEAF_TIP_ASSET),
        ]);
        let run = |order| {
            let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
            brush.diameter = 20.0;
            brush.spacing = 0.5;
            brush.tip = layer_core::BrushTip::Masks { assets: assets.clone(), order };
            let mut generator = DabGenerator::new(RgbSpace::Srgb);
            generator.reset_for_stroke(StrokeId(9), &brush);
            let mut dabs = Vec::new();
            for i in 0..8 {
                generator.append(
                    crate::test_support::point(20.0 + i as f32 * 10.0, 40.0, 0.8, i * 16_000),
                    &brush,
                    &mut dabs,
                );
            }
            dabs.into_iter().map(|d| d.previous[3] as u32).collect::<Vec<_>>()
        };

        let repeat = run(layer_core::BrushTipOrder::Repeat);
        assert!(repeat.len() >= 7);
        assert_eq!(&repeat[..7], &[0, 1, 2, 0, 1, 2, 0]);

        let reverse = run(layer_core::BrushTipOrder::Reverse);
        assert_eq!(&reverse[..7], &[0, 1, 2, 1, 0, 1, 2]);

        let once = run(layer_core::BrushTipOrder::Once);
        assert_eq!(&once[..7], &[0, 1, 2, 2, 2, 2, 2]);

        let random = run(layer_core::BrushTipOrder::Random);
        assert!(random.iter().all(|&i| i < 3));
        assert!(random.iter().copied().collect::<std::collections::BTreeSet<_>>().len() >= 2);
        assert_eq!(random, run(layer_core::BrushTipOrder::Random));
    }

    #[test]
    fn watercolor_dabs_carry_sample_elapsed_dt_in_previous_contact() {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::WatercolorWash);
        brush.diameter = 32.0;
        brush.spacing = 0.25;
        brush.stabilization = layer_core::BrushStabilization { strength: 0.0, ..Default::default() };
        brush.mappings = Arc::from([]);
        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(42), &brush);
        let mut dabs = Vec::new();
        for i in 0..10u32 {
            generator.append(
                crate::test_support::point(40.0 + i as f32 * 8.0, 40.0, 0.8, i * 4_167),
                &brush,
                &mut dabs,
            );
        }
        assert!(dabs.len() >= 6, "got {} dabs", dabs.len());
        assert_eq!(dabs[0].previous_contact[0], 0.0);
        for dab in &dabs[1..] {
            assert!(dab.previous_contact[0] > 0.001, "expected positive elapsed_dt, got {}", dab.previous_contact[0]);
            let px_per_sample = dab.motion[0] / (dab.previous_contact[0] * 240.0);
            assert!(
                (px_per_sample - 8.0).abs() < 0.5,
                "expected ~8 px per 240 Hz sample, got {px_per_sample} (motion={:?} dt={})",
                dab.motion,
                dab.previous_contact[0]
            );
        }
    }

    #[test]
    fn a_watercolor_chisel_with_mouse_input_keeps_its_authored_angle() {
        for preset in [layer_core::DefaultBrushPreset::FlatWash, layer_core::DefaultBrushPreset::Filbert] {
            let mut brush = layer_core::default_brush(preset);
            brush.angle_radians = 0.73;
            let mut event = crate::test_support::event(1, crate::PenPhase::Down, 20.);
            event.tool = crate::ToolKind::Mouse;
            event.tilt_radians = [0.; 2];
            let point = crate::input::to_stroke_point(event, crate::ViewTransform::IDENTITY, Default::default(), 0);
            let mut generator = DabGenerator::new(RgbSpace::Srgb);
            generator.reset_for_stroke(StrokeId(1), &brush);
            let mut dabs = Vec::new();
            generator.append(point, &brush, &mut dabs);
            assert_eq!(dabs[0].previous_contact[3], 0.);
            assert!((dabs[0].rotation[1].atan2(dabs[0].rotation[0]) - brush.angle_radians).abs() < 1e-5);
        }
    }

    #[test]
    fn watercolor_stationary_and_slow_contacts_emit_at_sample_interval_with_tilt() {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::ClearWater);
        brush.diameter = 80.0;
        brush.spacing = 0.25;
        brush.stabilization = layer_core::BrushStabilization { strength: 0.0, ..Default::default() };
        brush.mappings = Arc::from([]);
        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(77), &brush);
        let alt = 25.0f32.to_radians();
        let az = 30.0f32.to_radians();
        let mut event = crate::test_support::event(1, crate::PenPhase::Down, 200.);
        event.tilt_radians = [
            (alt.cos() * az.cos()).atan2(alt.sin()),
            (alt.cos() * az.sin()).atan2(alt.sin()),
        ];
        let tilt = crate::input::to_stroke_point(event, crate::input::ViewTransform::IDENTITY, Default::default(), 0).tilt;
        let mut dabs = Vec::new();
        for (i, p) in [0.7f32, 0.7, 0.48, 0.25, 0.03, 0.0].into_iter().enumerate() {
            let mut pt = crate::test_support::point(200.0, 200.0, p, i as u32 * 4_166);
            pt.tilt = tilt;
            generator.append(pt, &brush, &mut dabs);
        }
        assert_eq!(dabs.len(), 5, "each positive-pressure stationary 240 Hz sample must emit one contact");
        assert!(dabs[1..].iter().all(|d| d.motion == [0.0, 0.0] && d.previous_contact[0] > 0.004));
        assert!((dabs[0].previous_contact[2] - az).abs() < 1e-4);
        assert!((dabs[0].previous_contact[3] - alt.cos()).abs() < 1e-4);

        let mut slow_dabs = Vec::new();
        let mut slow = DabGenerator::new(RgbSpace::Srgb);
        slow.reset_for_stroke(StrokeId(78), &brush);
        for i in 0..5u32 {
            slow.append(crate::test_support::point(100.0 + i as f32 * 0.2, 100.0, 0.8, i * 4_166), &brush, &mut slow_dabs);
        }
        assert_eq!(slow_dabs.len(), 5, "sub-spacing slow movement must emit at the 240 Hz interval");
    }

    #[test]
    fn spacing_offset_px_adds_pixel_step_offset_without_affecting_zero_offset() {
        let mut base = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        base.diameter = 10.0;
        base.spacing = 0.01;
        base.stabilization.strength = 0.0;
        base.mappings = Arc::from([]);

        let mut offset = base.clone();
        offset.path.spacing_offset_px = 0.5;

        let points = Arc::from([
            crate::test_support::point(0.0, 0.0, 1.0, 0),
            crate::test_support::point(60.0, 0.0, 1.0, 20_000),
        ]);
        let run = |brush: BrushSnapshot| {
            let stroke = layer_core::Stroke::new(
                StrokeId(1),
                layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::INVALID),
                layer_core::StrokeTool::Brush,
                brush,
                Arc::clone(&points),
            )
            .unwrap();
            let mut dabs = Vec::new();
            DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
            dabs
        };
        let base_dabs = run(base);
        let offset_dabs = run(offset);
        assert!(base_dabs.len() > 200, "tight spacing emits dense dabs: {}", base_dabs.len());
        assert!((offset_dabs.len() as isize - 101).abs() <= 2, "0.5 px offset steps ~0.6 px: {}", offset_dabs.len());
    }

    #[test]
    fn speed_mapped_stamp_uses_first_segment_speed_and_still_emits_taps() {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        brush.diameter = 40.0;
        brush.spacing = 0.2;
        brush.stabilization.strength = 0.0;
        brush.mappings = Arc::from([layer_core::BrushMapping {
            sensor: BrushSensor::Speed,
            target: layer_core::BrushTarget::Diameter,
            combine: layer_core::BrushCombine::Multiply,
            input_min: 0.0,
            input_max: 6000.0,
            output_scale: -0.75,
            output_bias: 1.0,
            curve: layer_core::BrushCurve::LINEAR, rule: None,
        }]);

        let fast_points: Arc<[StrokePoint]> = Arc::from([
            crate::test_support::point(0.0, 0.0, 1.0, 0),
            crate::test_support::point(25.0, 0.0, 1.0, 4_167),
            crate::test_support::point(50.0, 0.0, 1.0, 8_333),
        ]);
        let fast = layer_core::Stroke::new(
            StrokeId(2),
            layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::INVALID),
            layer_core::StrokeTool::Brush,
            brush.clone(),
            fast_points,
        )
        .unwrap();
        let mut dabs = Vec::new();
        DabGenerator::generate(&fast, RgbSpace::Srgb, &mut dabs);
        assert!(dabs.len() >= 2);
        assert!((dabs[0].radii[0] * 2.0 - 10.0).abs() < 1.0, "first dab should not bulb at speed 0: {}", dabs[0].radii[0] * 2.0);

        let tap = layer_core::Stroke::new(
            StrokeId(3),
            layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::INVALID),
            layer_core::StrokeTool::Brush,
            brush,
            Arc::from([crate::test_support::point(10.0, 10.0, 1.0, 0)]),
        )
        .unwrap();
        let mut tap_dabs = Vec::new();
        DabGenerator::generate(&tap, RgbSpace::Srgb, &mut tap_dabs);
        assert_eq!(tap_dabs.len(), 1);
        assert!((tap_dabs[0].radii[0] * 2.0 - 40.0).abs() < 0.5);
    }

    #[test]
    fn ordered_filter_zero_delay_and_causal_regression_invariant() {
        let mut ordered = BrushSnapshot::default();
        ordered.stabilization.filter = layer_core::InputFilter::Ordered;
        ordered.stabilization.strength = 0.0;
        ordered.stabilization.pressure_smoothing = 0.0;
        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(701), &ordered);
        let mut dabs = Vec::new();
        generator.append(crate::test_support::point(10.0, 10.0, 0.8, 0), &ordered, &mut dabs);
        assert!(!dabs.is_empty());
        let after_down = dabs.len();
        generator.append(crate::test_support::point(60.0, 10.0, 0.8, 4_167), &ordered, &mut dabs);
        let mut tip = generator.preview();
        let (mut preview, mut scratch) = (Vec::new(), None);
        tip.preview_ordered(&mut scratch, &[], 0, &[], &[], &ordered, &mut preview);
        assert!(!preview.is_empty());
        generator.append(crate::test_support::point(110.0, 10.0, 0.8, 8_334), &ordered, &mut dabs);
        assert!(dabs.len() > after_down);
        assert!(generator.preview_model(&ordered, &[], false).is_none());
        assert_eq!(generator.pen_up_settlement_micros(&ordered, false), 0);
        assert_eq!(generator.pen_up_settlement_micros(&ordered, true), 32_000);

        let mut active = ordered.clone();
        active.stabilization.strength = 0.4;
        active.options = Some(Arc::new(layer_core::BrushOptions {
            motion: [0.3, 0.2, 0.25],
            ..Default::default()
        }));
        active.prepare_motion_kernels(None);
        let mut perm_gen = DabGenerator::new(RgbSpace::Srgb);
        perm_gen.reset_for_stroke(StrokeId(702), &active);
        let mut perm_dabs = Vec::new();
        for i in 0..16 {
            perm_gen.append(crate::test_support::point(i as f32 * 5.0, 10.0, 0.7, i * 4_167), &active, &mut perm_dabs);
        }
        let mut tip_x = perm_gen.preview();
        let mut preview_x = Vec::new();
        let mut scratch = None;
        tip_x.preview_ordered(&mut scratch, &[], 0, &[], &[crate::test_support::point(120.0, 40.0, 0.9, 17 * 4_167)], &active, &mut preview_x);
        assert!(!preview_x.is_empty());

        let mut perm_after = perm_dabs.clone();
        perm_gen.finish(&active, &mut perm_after);

        let mut clean = DabGenerator::new(RgbSpace::Srgb);
        clean.reset_for_stroke(StrokeId(702), &active);
        let mut clean_dabs = Vec::new();
        for i in 0..16 {
            clean.append(crate::test_support::point(i as f32 * 5.0, 10.0, 0.7, i * 4_167), &active, &mut clean_dabs);
        }
        assert_eq!(perm_dabs, clean_dabs);
        clean.finish(&active, &mut clean_dabs);
        assert_eq!(perm_after, clean_dabs);
    }

    #[test]
    fn replay_keeps_a_stroke_without_a_pen() {
        let mut brush = BrushSnapshot::default();
        brush.stabilization.filter = layer_core::InputFilter::Ordered;
        brush.stabilization.strength = 0.6;
        let points: Vec<_> = (0..20).map(|i| crate::test_support::point(i as f32 * 5., 30. + 20. * (i as f32).sin(), 1., i * 8_333)).collect();
        let mut stroke = Stroke::new(StrokeId(175), layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)), layer_core::StrokeTool::Brush, brush, points).unwrap();
        let ctx = layer_core::OrderedStrokeContext::for_view(false, 1., 1.);
        stroke.ordered_context = Some(ctx);
        let produce = |live: bool| {
            let mut g = DabGenerator::new(RgbSpace::Srgb);
            if live {
                g.reset_for_stroke_with_context(stroke.id, &stroke.brush, ctx);
                g.set_barrel_twist(stroke.barrel_twist);
                g.begin_taper(&stroke.brush);
            } else {
                g.reset_for_replay(&stroke);
            }
            let mut d = Vec::new();
            g.append_points_checked(&stroke.points, &[], &stroke.brush, stroke.pen_up, &mut d, |_, _| true);
            g.finish(&stroke.brush, &mut d);
            d
        };
        let (a, b) = (produce(true), produce(false));
        assert_eq!(a, b);
    }

    #[test]
    fn screen_size_scales_the_filter() {
        let mut brush = BrushSnapshot::default();
        brush.stabilization.filter = layer_core::InputFilter::Ordered;
        brush.stabilization.strength = 0.;
        brush.options = Some(Arc::new(layer_core::BrushOptions { screen_size: true, ..Default::default() }));
        let radius = |ctx: layer_core::OrderedStrokeContext| {
            let brush = ctx.sized(&brush).unwrap_or_else(|| brush.clone());
            let mut g = DabGenerator::new(RgbSpace::Srgb);
            g.reset_for_stroke_with_context(StrokeId(100), &brush, ctx);
            let mut d = Vec::new();
            g.append(crate::test_support::point(8., 8., 1., 0), &brush, &mut d);
            d[0].radii[0]
        };
        let r1 = radius(layer_core::OrderedStrokeContext::for_view(true, 1., 1.));
        let r2 = radius(layer_core::OrderedStrokeContext::for_view(true, 2., 1.));
        let r_pad = radius(layer_core::OrderedStrokeContext { in_pad: true, ..layer_core::OrderedStrokeContext::for_view(true, 2., 1.) });
        assert_eq!(r2, 0.5 * r1);
        assert_eq!(r_pad, r1);
    }

    #[test]
    fn stroke_diameters_sensor_and_follows_stroke_contact_packing() {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        brush.diameter = 40.0;
        brush.spacing = 0.25;
        brush.stabilization.strength = 0.0;
        brush.taper.mode = layer_core::TaperMode::Off;
        brush.shape.follow_direction = 0.0;
        brush.shape.initial_direction = true;
        brush.shape.size_jitter = 0.35;
        brush.path.jitter_across = 0.4;
        brush.grain = Some(layer_core::BrushGrain {
            placement: layer_core::GrainPlacement::FollowsStroke,
            mode: layer_core::GrainBlendMode::Contact,
            contact_fill: 1.5,
            interior_streaks: 0.2,
            edge_softness: 0.11,
            texture_width: 1.5,
            spread_with_pressure: 0.8,
            repeat_length: 8.0,
            contact_gain: 1.4,
            contact_contrast: 1.2,
            gaps_stay_empty: false,
            ..layer_core::BrushGrain::paper(0.5)
        });
        brush.mappings = std::sync::Arc::from([layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::StrokeDiameters,
            target: layer_core::BrushTarget::GrainFillGaps,
            combine: layer_core::BrushCombine::Multiply,
            input_min: 0.0,
            input_max: 10.0,
            output_scale: -0.5,
            output_bias: 1.0,
            curve: layer_core::BrushCurve::LINEAR, rule: None,
        }]);

        let run = |b: &BrushSnapshot, len: f32, angle: f32| {
            let mut generator = DabGenerator::default();
            generator.reset_for_stroke(StrokeId(77), b);
            let mut dabs = Vec::new();
            let (s, c) = angle.sin_cos();
            for i in 0..=20 {
                let d = len * i as f32 / 20.0;
                generator.append(crate::test_support::point(d * c, d * s, 0.8, i * 4_000), b, &mut dabs);
            }
            generator.finish(b, &mut dabs);
            dabs
        };

        let dabs_40 = run(&brush, 200.0, 0.6);
        let mut brush_80 = brush.clone();
        brush_80.diameter = 80.0;
        let dabs_80 = run(&brush_80, 400.0, 0.6);
        assert_eq!(dabs_40.len(), dabs_80.len());
        let last_40 = dabs_40.last().unwrap();
        let last_80 = dabs_80.last().unwrap();
        assert!((last_40.contact[2] - 5.0).abs() < 0.2);
        assert!((last_40.contact[2] - last_80.contact[2]).abs() < 1e-4);
        assert!((last_40.material[0] - last_80.material[0]).abs() < 1e-4);
        assert!((last_40.material[3] - 0.2).abs() < 1e-5);
        assert!((last_40.contact[1] - 0.11).abs() < 1e-5);
        assert_eq!(last_40.previous[0], 0.0);
        assert!((last_40.previous_contact[2] - 0.6).abs() < 1e-3);
        let expected_w = 40.0 * 1.5 * brush.grain.as_ref().unwrap().spread_scale(0.8);
        assert!((last_40.previous_contact[3] - expected_w).abs() < 1e-3);
        assert!(dabs_40.iter().any(|d| d.previous[1].hypot(d.previous[2]) > 0.5));

        let mut tap_gen = DabGenerator::default();
        tap_gen.reset_for_stroke(StrokeId(88), &brush);
        let mut tap_dabs = Vec::new();
        tap_gen.append(crate::test_support::point(10.0, 20.0, 0.9, 0), &brush, &mut tap_dabs);
        assert!(tap_dabs.is_empty());
        tap_gen.finish(&brush, &mut tap_dabs);
        assert_eq!(tap_dabs.len(), 1);
        assert_eq!(tap_dabs[0].previous_contact[2], 0.0);

        let mut clamped = brush.clone();
        clamped.grain.as_mut().unwrap().gaps_stay_empty = true;
        let clamped_dabs = run(&clamped, 200.0, 0.0);
        assert!(clamped_dabs.iter().all(|d| d.material[0] <= 1.2 + 1e-6));
        assert!(dabs_40.first().unwrap().material[0] > 1.2);

        for (c, p, expected_cap) in [
            (0.8_f32, 0.2_f32, 0.6_f32),
            (0.65, 0.65, 0.0),
            (0.4, 0.8, 0.0),
            (2.0, 0.25, 1.0),
            (1.3, 0.0, 1.3),
        ] {
            let mut b = clamped.clone();
            b.mappings = std::sync::Arc::from([]);
            let g = b.grain.as_mut().unwrap();
            g.contact_fill = 2.0;
            g.contact_gain = 1.0;
            g.contact_contrast = c;
            g.paper_tooth = p;
            g.gaps_stay_empty = true;
            let ds = run(&b, 80.0, 0.0);
            assert!(!ds.is_empty());
            for d in &ds {
                assert!((d.material[0] - expected_cap).abs() < 1e-5, "C={c} P={p} got {} want {expected_cap}", d.material[0]);
            }
            b.grain.as_mut().unwrap().gaps_stay_empty = false;
            let uncapped = run(&b, 80.0, 0.0);
            assert!((uncapped[0].material[0] - 1.6).abs() < 1e-4, "C={c} P={p} uncapped");
        }

        let mut moving = brush.clone();
        moving.grain.as_mut().unwrap().placement = layer_core::GrainPlacement::Moving;
        let moving_dabs = run(&moving, 200.0, 0.0);
        assert!((moving_dabs.last().unwrap().previous[1] - 0.11).abs() < 1e-5);

        let mut wet = layer_core::default_brush(layer_core::DefaultBrushPreset::Spotter);
        wet.diameter = 40.0;
        wet.spacing = 0.25;
        wet.stabilization.strength = 0.0;
        wet.taper.mode = layer_core::TaperMode::Off;
        wet.grain = brush.grain.clone();
        wet.grain.as_mut().unwrap().texture = Some(layer_core::AssetId::from("mask:test-grain"));
        let wet_style = layer_render::DabStyle::for_brush(&wet, layer_core::StrokeTool::Brush);
        assert_eq!(wet_style.wet_substeps(), 4);
        assert!(wet_style.grain_eligibility().follows_stroke());

        for dense in [false, true] {
            let mut cusp = DabGenerator::default();
            cusp.reset_for_stroke(StrokeId(101), &wet);
            let mut cdabs = Vec::new();
            let mut pts = vec![
                crate::test_support::point(0.0, 0.0, 0.8, 0),
                crate::test_support::point(60.0, 0.0, 0.8, 10_000),
            ];
            if dense {
                for i in 1..=6 {
                    pts.push(crate::test_support::point(60.0 - 10.0 * i as f32, 0.0, 0.8, 10_000 + i * 4_000));
                }
            } else {
                pts.push(crate::test_support::point(0.0, 0.0, 0.8, 20_000));
            }
            let mut after_turn = 0usize;
            for (idx, p) in pts.into_iter().enumerate() {
                if idx == 2 {
                    after_turn = cdabs.len();
                }
                cusp.append(p, &wet, &mut cdabs);
            }
            cusp.finish(&wet, &mut cdabs);
            assert!(cdabs.len() > after_turn + 2);
            let check_pi = |heading: f32, ctx: &str| {
                let d_pi = (heading - std::f32::consts::PI).rem_euclid(std::f32::consts::TAU);
                let err = d_pi.min(std::f32::consts::TAU - d_pi);
                assert!(err < 0.05, "{ctx}: reversal must take outgoing tangent pi, got {heading}");
            };
            for dab in &cdabs[after_turn..] {
                check_pi(dab.previous_contact[2], &format!("emitted dense={dense}"));
            }

            let whole_exp = layer_render::stamp_expand_wet_dabs(&wet_style, &cdabs, &mut None);
            let mut last = None;
            let split_a = layer_render::stamp_expand_wet_dabs(&wet_style, &cdabs[..after_turn], &mut last);
            let split_b = layer_render::stamp_expand_wet_dabs(&wet_style, &cdabs[after_turn..], &mut last);
            let mut split_exp = split_a.clone();
            split_exp.extend_from_slice(&split_b);
            assert_eq!(whole_exp.len(), split_exp.len());
            assert!(split_b.len() > (cdabs.len() - after_turn));
            for (w, s) in whole_exp[split_a.len()..].iter().zip(&split_b) {
                check_pi(w.previous_contact[2], &format!("whole wet-expanded dense={dense}"));
                check_pi(s.previous_contact[2], &format!("split wet-expanded dense={dense}"));
                assert!((w.previous_contact[2] - s.previous_contact[2]).abs() < 1e-5);
            }
        }

        let mut smooth_gen = DabGenerator::default();
        smooth_gen.reset_for_stroke(StrokeId(102), &brush);
        let mut sdabs = Vec::new();
        smooth_gen.append(crate::test_support::point(0.0, 0.0, 0.8, 0), &brush, &mut sdabs);
        smooth_gen.append(crate::test_support::point(40.0, 0.0, 0.8, 10_000), &brush, &mut sdabs);
        let mid_idx = sdabs.len();
        smooth_gen.append(crate::test_support::point(80.0, 40.0, 0.8, 20_000), &brush, &mut sdabs);
        smooth_gen.finish(&brush, &mut sdabs);
        let mid_headings: Vec<f32> = sdabs[mid_idx..].iter().map(|d| d.previous_contact[2]).collect();
        assert!(
            mid_headings.iter().any(|&h| h > 0.1 && h < std::f32::consts::FRAC_PI_4 - 0.1),
            "smooth 45 deg turn must still interpolate heading: {mid_headings:?}"
        );

        let mut moving_taper = moving.clone();
        moving_taper.grain.as_mut().unwrap().mode = layer_core::GrainBlendMode::Multiply;
        moving_taper.diameter = 100.0;
        moving_taper.bounds.maximum_size = 50.0;
        moving_taper.mappings = std::sync::Arc::from([layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::Pressure,
            target: layer_core::BrushTarget::Diameter,
            combine: layer_core::BrushCombine::Multiply,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: 0.8,
            output_bias: 0.2,
            curve: layer_core::BrushCurve::LINEAR, rule: None,
        }]);
        moving_taper.taper = layer_core::BrushTaper {
            mode: layer_core::TaperMode::Fixed,
            fixed_widths: [20.0, 20.0],
            ..Default::default()
        };
        let resolved_d = moving_taper.resolved_diameter();
        assert!((resolved_d - 50.0).abs() < 1e-4);
        let taper_pts: Vec<_> = (0..=20)
            .map(|i| crate::test_support::point(200.0 * i as f32 / 20.0, 0.0, 0.8, i * 4_000))
            .collect();
        let taper_stroke = layer_core::Stroke::new(
            StrokeId(103),
            layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
            layer_core::StrokeTool::Brush,
            moving_taper,
            taper_pts,
        ).unwrap();
        let mut moving_taper_dabs = Vec::new();
        DabGenerator::generate(&taper_stroke, RgbSpace::Srgb, &mut moving_taper_dabs);
        assert!(moving_taper_dabs.len() >= 4);
        assert!(
            (moving_taper_dabs[0].previous_contact[3] - resolved_d).abs() < 1e-3
                && (moving_taper_dabs.last().unwrap().previous_contact[3] - resolved_d).abs() < 1e-3,
            "legacy Moving taper re-evaluation must preserve resolved diameter {resolved_d}, got first={} last={}",
            moving_taper_dabs[0].previous_contact[3],
            moving_taper_dabs.last().unwrap().previous_contact[3],
        );

        let mut a = dabs_40[0];
        let mut b = dabs_40[0];
        a.center = Point { x: 0.0, y: 0.0 };
        b.center = Point { x: 20.0, y: 0.0 };
        a.radii = [20.0, 20.0];
        b.radii = [20.0, 20.0];
        a.previous = [0.0, -2.0, 4.0, 0.0];
        b.previous = [0.0, 6.0, -4.0, 0.0];
        a.previous_contact = [0.0, 0.0, 3.0, 40.0];
        b.previous_contact = [0.0, 0.0, -3.0, 80.0];
        let expanded = layer_render::stamp_expand_wet_dabs(&wet_style, &[a, b], &mut None);
        assert!(expanded.len() > 2);
        let mid = expanded[expanded.len() / 2];
        assert!(mid.previous_contact[2].abs() > 2.9, "shortest arc across +-pi: {}", mid.previous_contact[2]);
        assert!(mid.previous_contact[3] > 40.0 && mid.previous_contact[3] < 80.0);

        let mut wet_moving = wet.clone();
        wet_moving.grain.as_mut().unwrap().placement = layer_core::GrainPlacement::Moving;
        wet_moving.grain.as_mut().unwrap().mode = layer_core::GrainBlendMode::Multiply;
        let moving_style = layer_render::DabStyle::for_brush(&wet_moving, layer_core::StrokeTool::Brush);
        assert_eq!(moving_style.grain_eligibility().placement, layer_core::ResolvedGrainPlacement::Moving);
        let moving_exp = layer_render::stamp_expand_wet_dabs(&moving_style, &[a, b], &mut None);
        assert!(moving_exp.len() > 2);
        assert_eq!(moving_exp[1].previous_contact, b.previous_contact);
    }

    #[test]
    fn per_print_image_order_advances_across_prints_on_main_and_second_brush() {
        let images = vec![
            layer_core::AssetId::from("test:img-0"),
            layer_core::AssetId::from("test:img-1"),
            layer_core::AssetId::from("test:img-2"),
        ];
        for (order, expected) in [
            (layer_core::BrushTipOrder::Repeat, [0u32, 1, 2, 0, 1, 2]),
            (layer_core::BrushTipOrder::Reverse, [0, 1, 2, 1, 0, 1]),
            (layer_core::BrushTipOrder::Once, [0, 1, 2, 2, 2, 2]),
        ] {
            let mut main = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
            main.diameter = 20.0;
            main.spacing = 1.0;
            main.tip = layer_core::BrushTip::Masks { assets: images.clone().into(), order };
            main.shape.count = 2;
            main.shape.follow_direction = 0.0;
            main.stabilization.strength = 0.0;
            main.taper = layer_core::BrushTaper::default();
            main.mappings = std::sync::Arc::from([]);
            let mut second_inner = main.clone();
            second_inner.second_brush = None;
            second_inner.second_color = None;
            main.second_brush = Some(layer_core::BrushSecond {
                brush: Box::new(second_inner),
                join: layer_core::SecondBrushJoin::Normal,
                strength: 1.0,
                size_ratio: 1.0,
                size_offset: 0.0,
                main_size: None,
                main_flow: None,
            });
            let stroke = layer_core::Stroke::new(
                StrokeId(201),
                layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
                layer_core::StrokeTool::Brush,
                main,
                vec![
                    crate::test_support::point(20.0, 20.0, 0.8, 0),
                    crate::test_support::point(120.0, 20.0, 0.8, 20_000),
                ],
            )
            .unwrap();
            let mut dabs = Vec::new();
            DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
            let main_slices: Vec<u32> = dabs.iter().filter(|d| !d.is_second_tip()).take(6).map(|d| d.previous[3] as u32).collect();
            let second_slices: Vec<u32> = dabs.iter().filter(|d| d.is_second_tip()).take(6).map(|d| d.previous[3] as u32).collect();
            assert_eq!(main_slices, expected, "main {order:?}");
            assert_eq!(second_slices, expected, "second {order:?}");
        }
    }

    #[test]
    fn second_brush_size_map_heading_hold_timed_rest_and_damage() {
        let mut base = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        base.diameter = 40.0;
        base.spacing = 0.25;
        base.shape.follow_direction = 1.0;
        base.stabilization.strength = 0.0;
        base.taper = layer_core::BrushTaper::default();
        base.mappings = std::sync::Arc::from([]);
        let mut sec_inner = base.clone();
        sec_inner.shape.follow_direction = 0.0;
        sec_inner.spacing = 0.5;
        sec_inner.second_brush = None;
        sec_inner.second_color = None;

        for (ratio, offset, d40, d80) in [(0.5_f64, 4.0_f64, 24.0_f32, 44.0_f32), (0.0, 16.0, 16.0, 16.0)] {
            let mut b40 = base.clone();
            b40.diameter = 40.0;
            b40.second_brush = Some(layer_core::BrushSecond {
                brush: Box::new(sec_inner.clone()),
                join: layer_core::SecondBrushJoin::Normal,
                strength: 1.0,
                size_ratio: ratio,
                size_offset: offset,
                main_size: None,
                main_flow: None,
            });
            let mut b80 = b40.clone();
            b80.diameter = 80.0;
            assert!((b40.second_brush.as_ref().unwrap().resolved_diameter(b40.resolved_diameter()) - d40).abs() < 1e-4);
            assert!((b80.second_brush.as_ref().unwrap().resolved_diameter(b80.resolved_diameter()) - d80).abs() < 1e-4);
        }

        for (join, expands) in [
            (layer_core::SecondBrushJoin::Normal, true),
            (layer_core::SecondBrushJoin::Multiply, false),
            (layer_core::SecondBrushJoin::Difference, false),
        ] {
            let mut brush = base.clone();
            let mut timed_sec = sec_inner.clone();
            timed_sec.path.continuous_rate_hz = 8.0;
            brush.second_brush = Some(layer_core::BrushSecond {
                brush: Box::new(timed_sec),
                join,
                strength: 1.0,
                size_ratio: 0.0,
                size_offset: 16.0,
                main_size: None,
                main_flow: None,
            });
            let mut generator = DabGenerator::new(RgbSpace::Srgb);
            generator.reset_for_stroke(StrokeId(202), &brush);
            let mut out = Vec::new();
            let tap = crate::test_support::point(60.0, 60.0, 0.8, 0);
            generator.append(tap, &brush, &mut out);
            let main_on_tap = out.iter().filter(|d| !d.is_second_tip()).count();
            let sec_on_tap = out.iter().filter(|d| d.is_second_tip()).count();
            let _ = generator.drain_second(&mut out);
            assert_eq!(main_on_tap, 0, "main waits for heading on tap");
            assert_eq!(sec_on_tap, 0, "second waits with main on tap");
            let mut preview = Vec::new();
            let mut preview_gen = generator.preview();
            preview_gen.flush_contact(&brush, &mut preview);
            preview_gen.drain_second_preview(&mut preview);
            assert!(preview.iter().any(|d| !d.is_second_tip()) && preview.iter().any(|d| d.is_second_tip()), "preview shows both tips on tap");

            out.clear();
            let moved = crate::test_support::point(120.0, 60.0, 0.8, 50_000);
            generator.append(moved, &brush, &mut out);
            let sec_damage = generator.drain_second(&mut out);
            assert_eq!(!sec_damage.is_empty(), expands, "{join:?} damage expansion");
            out.clear();
            generator.append_rest(500_000, &brush, &mut out);
            generator.drain_second(&mut out);
            assert!(out.iter().all(|d| d.is_second_tip()), "timed hold emits only second brush");
            assert!(!out.is_empty(), "timed hold emits second hits");
        }

        let red = [0.9, 0.1, 0.1, 1.0];
        let blue = [0.1, 0.2, 0.9, 1.0];
        let cyan = [0.1, 0.85, 0.9, 1.0];
        let green = [0.1, 0.8, 0.2, 1.0];
        let yellow = [0.9, 0.85, 0.1, 1.0];

        let mut spray_child = sec_inner.clone();
        spray_child.color_rgba_linear = green;
        spray_child.path.continuous_rate_hz = 50.0;
        let mut spray_parent = base.clone();
        spray_parent.shape.follow_direction = 0.0;
        spray_parent.path.continuous_rate_hz = 0.0;
        spray_parent.color_rgba_linear = red;
        spray_parent.color_dynamics.secondary_color_rgba_linear = yellow;
        spray_parent.color_dynamics.stroke_hue_jitter = 0.2;
        spray_parent.color_dynamics.stroke_secondary_jitter = 0.35;
        spray_parent.color_dynamics.stamp_hue_jitter = 0.3;
        spray_parent.second_brush = Some(layer_core::BrushSecond {
            brush: Box::new(spray_child.clone()),
            join: layer_core::SecondBrushJoin::Normal,
            strength: 1.0,
            size_ratio: 0.5,
            size_offset: 0.0,
            main_size: None,
            main_flow: Some(spray_parent.flow),
        });
        let down = StrokeInk::from_brush(&spray_parent);
        let blue_ink = StrokeInk { color: blue, ..down };
        let cyan_ink = StrokeInk { color: cyan, ..down };
        let silent_blue = StrokeInk { flow: 0.0, color: blue, ..down };
        let tip_only = StrokeInk { tip: layer_core::StrokeInkTip::with_hardness(0.2), ..down };

        let const_rgb = |id: u64, pair: [[f32; 4]; 2]| {
            let mut b = spray_parent.clone();
            (b.color_rgba_linear, b.color_dynamics.secondary_color_rgba_linear) = (pair[0], pair[1]);
            DabGenerator::stroke_color_for(RgbSpace::Srgb, StrokeId(id), &b)
        };
        let blue_rgb = const_rgb(310, [blue, yellow]);
        let cyan_rgb = const_rgb(310, [cyan, yellow]);

        let mut g = DabGenerator::new(RgbSpace::Srgb);
        g.reset_for_stroke(StrokeId(310), &spray_parent);
        let mut out = Vec::new();
        g.append(crate::test_support::point(60.0, 60.0, 0.8, 0), &spray_parent, &mut out);
        g.drain_second(&mut out);
        out.clear();
        g.append_rest(160_000, &spray_parent, &mut out);
        g.drain_second(&mut out);
        assert!(out.iter().all(|d| d.is_second_tip() && d.live.base_colors().is_none()), "initial 50 Hz child spray stays unmarked");

        g.set_pending_held_ink(Some(blue_ink));
        out.clear();
        g.append_rest(185_000, &spray_parent, &mut out);
        g.drain_second(&mut out);
        assert!(!out.is_empty() && out.iter().all(|d| d.is_second_tip()));
        for d in &out {
            assert_eq!(d.live.base_colors(), Some([blue, yellow]));
            assert_eq!(&d.color_rgba_linear[..3], &blue_rgb[..]);
        }

        g.set_pending_held_ink(Some(down));
        out.clear();
        g.append_rest(210_000, &spray_parent, &mut out);
        g.drain_second(&mut out);
        assert!(!out.is_empty() && out.iter().all(|d| d.is_second_tip() && d.live.base_colors().is_none()), "return to red clears live mark");

        let mut recorded_before = Vec::new();
        g.drain_recorded_timed(&mut recorded_before);
        assert_eq!(recorded_before.len(), 2, "blue then red spent 2 child timed entries");
        assert!(recorded_before.iter().all(|e| e.second));

        g.set_pending_held_ink(Some(blue_ink));
        g.set_pending_held_ink(Some(down));
        out.clear();
        g.append_rest(230_000, &spray_parent, &mut out);
        g.drain_second(&mut out);
        let mut between_noop = Vec::new();
        g.drain_recorded_timed(&mut between_noop);
        assert!(between_noop.is_empty(), "changes returning before next tick spend no child entry");

        g.set_pending_held_ink(Some(blue_ink));
        g.set_pending_held_ink(Some(cyan_ink));
        out.clear();
        g.append_rest(255_000, &spray_parent, &mut out);
        g.drain_second(&mut out);
        assert!(!out.is_empty());
        assert!(out.iter().all(|d| d.live.base_colors() == Some([cyan, yellow]) && d.color_rgba_linear[..3] == cyan_rgb));
        let mut between_one = Vec::new();
        g.drain_recorded_timed(&mut between_one);
        assert_eq!(between_one.len(), 1, "two changes between ticks spend only the final color entry");

        g.set_pending_held_ink(Some(StrokeInk { tip: tip_only.tip, ..cyan_ink }));
        out.clear();
        g.append_rest(280_000, &spray_parent, &mut out);
        g.drain_second(&mut out);
        let mut tip_entries = Vec::new();
        g.drain_recorded_timed(&mut tip_entries);
        assert!(tip_entries.is_empty(), "tip-only edit spends no child entry");

        g.set_pending_held_ink(Some(silent_blue));
        out.clear();
        g.append_rest(305_000, &spray_parent, &mut out);
        g.drain_second(&mut out);
        assert!(out.is_empty(), "silent tick emits no child hit");

        g.set_pending_held_ink(Some(blue_ink));
        out.clear();
        g.append_rest(330_000, &spray_parent, &mut out);
        g.drain_second(&mut out);
        assert!(!out.is_empty() && out[0].live.run_start && out[0].live.base_colors() == Some([blue, yellow]) && out[0].color_rgba_linear[..3] == blue_rgb);

        let mut mir_style = layer_render::DabStyle::for_brush(&spray_parent, layer_core::StrokeTool::Brush);
        mir_style.symmetry = Some(layer_render::DabSymmetry {
            guide: layer_core::Symmetry {
                center: Point { x: 120.0, y: 60.0 },
                axis: Point { x: 0.0, y: 1.0 },
                mode: layer_core::SymmetryMode::Mirror,
                sections: 2,
            },
            placed: false,
        });
        let mir_hits: Vec<Dab> = mir_style.placements(out[0]).collect();
        assert_eq!(mir_hits.len(), 2);
        assert!(mir_hits.iter().all(|d| d.is_second_tip() && d.live.base_colors() == Some([blue, yellow]) && d.color_rgba_linear[..3] == blue_rgb));

        let mut ord_parent = spray_parent.clone();
        ord_parent.stabilization.filter = layer_core::InputFilter::Ordered;
        let ord_ctx = layer_core::OrderedStrokeContext::for_view(true, 1.0, 1.0);
        let mut ord_g = DabGenerator::new(RgbSpace::Srgb);
        ord_g.reset_for_stroke_with_context(StrokeId(311), &ord_parent, ord_ctx);
        let ord_pts = [
            crate::test_support::point(60.0, 60.0, 0.8, 0),
            crate::test_support::point(120.0, 60.0, 0.8, 30_000),
            crate::test_support::point(180.0, 60.0, 0.8, 60_000),
        ];
        let mut ord_prev = ord_g.preview();
        let mut ord_out = Vec::new();
        let mut ord_scratch = None;
        ord_prev.preview_ordered(&mut ord_scratch, &ord_pts, 0, &[(0, down), (1, blue_ink), (2, blue_ink)], &[], &ord_parent, &mut ord_out);
        ord_prev.drain_second(&mut ord_out);
        let ord_sec: Vec<Dab> = ord_out.into_iter().filter(|d| d.is_second_tip()).collect();
        let ord_blue = const_rgb(311, [blue, yellow]);
        assert!(ord_sec.iter().any(|d| d.live.base_colors() == Some([blue, yellow]) && d.color_rgba_linear[..3] == ord_blue), "ordered preview converts Normal child pigment");

        let mut tapered_parent = spray_parent.clone();
        tapered_parent.taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [0.4, 0.4], ..Default::default() };
        let mut tg = DabGenerator::new(RgbSpace::Srgb);
        tg.reset_for_stroke(StrokeId(312), &tapered_parent);
        tg.begin_taper(&tapered_parent);
        let t_pts = [
            crate::test_support::point(60.0, 60.0, 0.8, 0),
            crate::test_support::point(120.0, 60.0, 0.8, 30_000),
            crate::test_support::point(180.0, 60.0, 0.8, 60_000),
        ];
        let t_sched = [layer_core::TimedInkChange { rest_sample: 1, point_count: 2, silence_micros: 0, ordinal: 0, elapsed_micros: 20_000, second: true, ink: blue_ink }];
        tg.set_timed_schedule(Some(Arc::from(t_sched)));
        let mut replica = crate::live_edit::stage_tapered_stroke(&t_pts, &[], &[(0, down), (2, down)], &[(2, 200_000)], true, &tapered_parent, &mut tg, None).unwrap();
        let mut t_dabs = Vec::new();
        replica.release(&tg, &tapered_parent, crate::brush::taper::Release::All, |s| t_dabs.extend_from_slice(s));
        tg.drain_second(&mut t_dabs);
        let late_sec: Vec<Dab> = t_dabs.into_iter().filter(|d| d.is_second_tip()).collect();
        let t_blue = const_rgb(312, [blue, yellow]);
        assert!(late_sec.iter().any(|d| d.live.base_colors() == Some([blue, yellow]) && d.color_rgba_linear[..3] == t_blue), "late taper drain converts Normal child pigment");
    }

    #[test]
    fn stroke_color_matches_main_dab_for_both_amplitude_laws() {
        use layer_core::AmplitudeLaw::{OneSided, Symmetric};
        for (law, classic_second_color_mix) in [(Symmetric, false), (Symmetric, true), (OneSided, false)] {
            let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
            brush.diameter = 24.0;
            brush.spacing = 0.5;
            brush.shape.amplitude_law = law;
            brush.shape.follow_direction = 0.0;
            brush.stabilization.strength = 0.0;
            brush.taper = layer_core::BrushTaper::default();
            brush.mappings = std::sync::Arc::from([]);
            brush.color_rgba_linear = [0.65, 0.22, 0.12, 1.0];
            brush.color_dynamics = layer_core::BrushColorDynamics {
                stroke_hue_jitter: 0.35,
                stroke_saturation_jitter: 0.4,
                stroke_lightness_jitter: 0.3,
                stroke_secondary_jitter: 0.45,
                secondary_color_rgba_linear: [0.1, 0.55, 0.8, 1.0],
                classic_second_color_mix,
                ..Default::default()
            };
            if law == OneSided {
                brush.options = Some(std::sync::Arc::new(layer_core::BrushOptions {
                    darkness_jitter: [0.0, 0.35],
                    ..Default::default()
                }));
            }
            for id in 1u64..=12 {
                let stroke = layer_core::Stroke::new(
                    StrokeId(id),
                    layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
                    layer_core::StrokeTool::Brush,
                    brush.clone(),
                    vec![
                        crate::test_support::point(40.0, 40.0, 0.75, 0),
                        crate::test_support::point(80.0, 40.0, 0.75, 16_000),
                    ],
                )
                .unwrap();
                let mut dabs = Vec::new();
                DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
                let main_dab = dabs.iter().find(|d| !d.is_second_tip()).unwrap();
                let main_rgb = [
                    main_dab.color_rgba_linear[0].to_bits(),
                    main_dab.color_rgba_linear[1].to_bits(),
                    main_dab.color_rgba_linear[2].to_bits(),
                ];
                let second_rgb = DabGenerator::stroke_color_for(RgbSpace::Srgb, StrokeId(id), &brush).map(f32::to_bits);
                assert_eq!(second_rgb, main_rgb, "{law:?} {classic_second_color_mix} stroke {id}");
            }

            let red = [0.85, 0.14, 0.12, 1.0];
            let green = [0.12, 0.78, 0.22, 1.0];
            let blue = [0.12, 0.25, 0.88, 1.0];
            let mut parent = brush.clone();
            parent.color_rgba_linear = red;
            parent.color_dynamics.stamp_hue_jitter = 0.25;
            parent.color_dynamics.stamp_secondary_jitter = 0.35;
            if law == Symmetric {
                parent.mappings = std::sync::Arc::from([layer_core::BrushMapping {
                    sensor: BrushSensor::StrokeRandom,
                    target: BrushTarget::Hue,
                    combine: layer_core::BrushCombine::Add,
                    input_min: 0.0,
                    input_max: 1.0,
                    output_scale: 0.15,
                    output_bias: -0.05,
                    curve: layer_core::BrushCurve::LINEAR,
                    rule: None,
                }]);
            }
            let mut child_preset = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
            child_preset.diameter = 18.0;
            child_preset.spacing = 0.5;
            child_preset.color_rgba_linear = green;
            child_preset.stabilization.strength = 0.0;
            child_preset.taper = layer_core::BrushTaper::default();
            child_preset.mappings = std::sync::Arc::from([]);
            parent.second_brush = Some(layer_core::BrushSecond {
                brush: Box::new(child_preset),
                join: layer_core::SecondBrushJoin::Normal,
                strength: 1.0,
                size_ratio: 0.75,
                size_offset: 0.0,
                main_size: None,
                main_flow: None,
            });
            let down = StrokeInk::from_brush(&parent);
            let blue_ink = StrokeInk { color: blue, ..down };
            let pts = [
                crate::test_support::point(40.0, 40.0, 0.8, 0),
                crate::test_support::point(80.0, 40.0, 0.8, 10_000),
                crate::test_support::point(120.0, 40.0, 0.8, 20_000),
                crate::test_support::point(160.0, 40.0, 0.8, 30_000),
                crate::test_support::point(200.0, 40.0, 0.8, 40_000),
            ];
            let mut g_live = DabGenerator::new(RgbSpace::Srgb);
            g_live.reset_for_stroke(StrokeId(44), &parent);
            assert_eq!(
                g_live.stroke_color(&parent).map(f32::to_bits),
                DabGenerator::stroke_color_for(RgbSpace::Srgb, StrokeId(44), &parent).map(f32::to_bits),
                "{law:?}: reused parent_pigment matches stroke_color_for"
            );
            let mut live_dabs = Vec::new();
            g_live.append_points_with_ink_checked(&pts, 0, &[(0, down), (1, blue_ink), (2, blue_ink), (3, down), (4, down)], &[], &parent, true, &mut live_dabs, |_, _| true);
            g_live.finish(&parent, &mut live_dabs);
            g_live.drain_second(&mut live_dabs);

            let mut g_fixed = DabGenerator::new(RgbSpace::Srgb);
            g_fixed.reset_for_stroke(StrokeId(44), &parent);
            let mut fixed_dabs = Vec::new();
            g_fixed.append_points_with_ink_checked(&pts, 0, &[], &[], &parent, true, &mut fixed_dabs, |_, _| true);
            g_fixed.finish(&parent, &mut fixed_dabs);
            g_fixed.drain_second(&mut fixed_dabs);

            let live_sec: Vec<Dab> = live_dabs.into_iter().filter(|d| d.is_second_tip()).collect();
            let fixed_sec: Vec<Dab> = fixed_dabs.into_iter().filter(|d| d.is_second_tip()).collect();
            assert_eq!(live_sec.len(), fixed_sec.len());
            assert!(live_sec.iter().any(|d| d.live.base_colors().is_some()));
            assert!(live_sec.first().unwrap().live.base_colors().is_none() && live_sec.last().unwrap().live.base_colors().is_none());
            for (l, f) in live_sec.iter().zip(&fixed_sec) {
                assert_eq!(l.center, f.center);
                assert_eq!(l.color_rgba_linear[3].to_bits(), f.color_rgba_linear[3].to_bits());
                if let Some(pair) = l.live.base_colors() {
                    let mut const_p = parent.clone();
                    (const_p.color_rgba_linear, const_p.color_dynamics.secondary_color_rgba_linear) = (pair[0], pair[1]);
                    let want = DabGenerator::stroke_color_for(RgbSpace::Srgb, StrokeId(44), &const_p).map(f32::to_bits);
                    assert_eq!([l.color_rgba_linear[0].to_bits(), l.color_rgba_linear[1].to_bits(), l.color_rgba_linear[2].to_bits()], want, "{law:?} {classic_second_color_mix}: marked child RGB matches constant parent");
                } else {
                    assert_eq!(l.color_rgba_linear.map(f32::to_bits), f.color_rgba_linear.map(f32::to_bits), "{law:?}: unmarked child hit matches fixed byte-for-byte");
                }
            }
        }
    }

    #[test]
    fn mix_as_one_uses_one_pixel_spacing_floor() {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        brush.diameter = 50.0;
        brush.spacing = 0.005;
        brush.stabilization.strength = 0.0;
        brush.taper = layer_core::BrushTaper::default();
        brush.mappings = std::sync::Arc::from([]);
        let step_of = |b: &BrushSnapshot| {
            let stroke = layer_core::Stroke::new(
                StrokeId(1),
                layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
                layer_core::StrokeTool::Brush,
                b.clone(),
                vec![
                    crate::test_support::point(20.0, 20.0, 1.0, 0),
                    crate::test_support::point(40.0, 20.0, 1.0, 16_000),
                ],
            )
            .unwrap();
            let mut dabs = Vec::new();
            DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
            (dabs[1].center.x - dabs[0].center.x, dabs.len())
        };
        let (legacy_step, legacy_count) = step_of(&brush);
        assert!((legacy_step - 0.25).abs() < 1e-4 && legacy_count > 60);

        brush.wet_mix.mix_as_one = true;
        let (one_step, one_count) = step_of(&brush);
        assert!((one_step - 1.0).abs() < 1e-4 && one_count == 21);

        brush.diameter = 150.0;
        brush.spacing = 0.04;
        let (wide_step, _) = step_of(&brush);
        assert!((wide_step - 6.0).abs() < 1e-4);
    }

    #[test]
    fn missing_later_tip_image_keeps_taper_record_copies_matching_prints() {
        let mut brush = layer_core::BrushSnapshot {
            diameter: 20.0,
            spacing: 0.5,
            flow: 1.0,
            shape: layer_core::BrushShape { count: 2, ..Default::default() },
            taper: layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [1.0, 1.0], ..Default::default() },
            mappings: std::sync::Arc::from([layer_core::BrushMapping {
                sensor: BrushSensor::Pressure,
                target: BrushTarget::Diameter,
                combine: layer_core::BrushCombine::Multiply,
                input_min: 0.0,
                input_max: 1.0,
                output_scale: 0.8,
                output_bias: 0.2,
                curve: layer_core::BrushCurve::LINEAR,
                rule: None,
            }]),
            tip: layer_core::BrushTip::Masks {
                assets: std::sync::Arc::from([layer_core::AssetId::from("test:a")]),
                order: layer_core::BrushTipOrder::Repeat,
            },
            tip_images: std::sync::Arc::from([layer_core::BrushTipImage {
                when: vec![layer_core::BrushCondition {
                    sensor: BrushSensor::Random,
                    range: [None, Some(0.2)],
                }],
                weight: 1.0,
                rules: std::sync::Arc::from([]),
            }]),
            ..Default::default()
        };
        brush.stabilization.strength = 0.0;
        let pts: Vec<_> = (0..16u32)
            .map(|i| crate::test_support::point(20.0 + 10.0 * i as f32, 20.0, 1.0, 5_000 * i))
            .collect();
        let mut g = DabGenerator::new(RgbSpace::Srgb);
        g.reset_for_stroke(StrokeId(510), &brush);
        assert!(g.begin_taper(&brush));
        let mut dabs = Vec::new();
        for &p in &pts {
            g.append_committed(p, &brush, &mut dabs);
        }
        g.finish(&brush, &mut dabs);
        let recorded: usize = g.records.iter().map(|r| usize::from(r.copies)).sum();
        assert!(!dabs.is_empty());
        assert!(g.records.iter().any(|r| r.copies == 1), "partial copy group keeps its surviving copy");
        assert_eq!(recorded, dabs.len(), "taper record copies must match emitted prints");

        let mut never = brush.clone();
        never.tip_images = std::sync::Arc::from([layer_core::BrushTipImage {
            when: vec![layer_core::BrushCondition {
                sensor: BrushSensor::Pressure,
                range: [Some(0.5), Some(1.0)],
            }],
            weight: 1.0,
            rules: std::sync::Arc::from([]),
        }]);
        let mut g0 = DabGenerator::new(RgbSpace::Srgb);
        g0.reset_for_stroke(StrokeId(510), &never);
        assert!(g0.begin_taper(&never));
        let mut dabs0 = Vec::new();
        g0.append_committed(crate::test_support::point(20.0, 20.0, 0.2, 0), &never, &mut dabs0);
        g0.finish(&never, &mut dabs0);
        assert!(dabs0.is_empty() && g0.records.is_empty(), "missing first image emits no print and no record");
    }

    #[test]
    fn missing_later_tip_image_does_not_repeat_resumed_run_start() {
        let mut img_brush = layer_core::BrushSnapshot {
            diameter: 20.0,
            spacing: 0.5,
            flow: 0.0,
            shape: layer_core::BrushShape { count: 2, ..Default::default() },
            mappings: std::sync::Arc::from([]),
            tip: layer_core::BrushTip::Masks {
                assets: std::sync::Arc::from([layer_core::AssetId::from("test:a")]),
                order: layer_core::BrushTipOrder::Repeat,
            },
            tip_images: std::sync::Arc::from([layer_core::BrushTipImage {
                when: vec![layer_core::BrushCondition {
                    sensor: BrushSensor::Random,
                    range: [None, Some(0.2)],
                }],
                weight: 1.0,
                rules: std::sync::Arc::from([]),
            }]),
            ..Default::default()
        };
        img_brush.stabilization.strength = 0.0;
        let down = StrokeInk::from_brush(&img_brush);
        let changes = [(0, down), (1, StrokeInk { flow: 1.0, ..down })];
        let pts: Vec<_> = (0..16u32)
            .map(|i| crate::test_support::point(20.0 + 10.0 * i as f32, 20.0, 1.0, 5_000 * i))
            .collect();

        for per_point in [false, true] {
            let mut g = DabGenerator::new(RgbSpace::Srgb);
            g.reset_for_stroke(StrokeId(510), &img_brush);
            let mut dabs = Vec::new();
            if per_point {
                for (i, &p) in pts.iter().enumerate() {
                    g.advance_ink(i, &changes, &img_brush);
                    g.append_committed(p, &img_brush, &mut dabs);
                }
            } else {
                g.append_points_with_ink_checked(&pts, 0, &changes, &[], &img_brush, true, &mut dabs, |_, _| true);
            }
            g.finish(&img_brush, &mut dabs);
            let xs: Vec<f32> = dabs.iter().map(|d| d.center.x).collect();
            let starts: Vec<usize> = dabs.iter().enumerate().filter(|(_, d)| d.live.run_start).map(|(i, _)| i).collect();
            assert_eq!(xs, vec![60.0, 90.0, 140.0, 160.0, 170.0], "per_point={per_point}");
            assert_eq!(starts, vec![0], "per_point={per_point}: only first print carries run_start");
        }
    }

    #[test]
    fn stamp_strength_zero_down_short_gap_rest_departures_and_centers() {
        let make_brush = |filter: layer_core::InputFilter, taper_on: bool, destep: bool| {
            let taper_map = layer_core::BrushMapping {
                sensor: BrushSensor::Pressure,
                target: BrushTarget::Diameter,
                combine: layer_core::BrushCombine::Multiply,
                input_min: 0.0,
                input_max: 1.0,
                output_scale: 0.8,
                output_bias: 0.2,
                curve: layer_core::BrushCurve::LINEAR,
                rule: None,
            };
            let mut b = layer_core::BrushSnapshot {
                execution: layer_core::BrushExecution::Dry,
                diameter: 40.0,
                spacing: 0.25,
                flow: 1.0,
                opacity: 1.0,
                stamp_opacity: 1.0,
                mappings: if taper_on && filter == layer_core::InputFilter::Causal {
                    std::sync::Arc::from([taper_map])
                } else { std::sync::Arc::from([]) },
                taper: if taper_on && filter == layer_core::InputFilter::Causal {
                    layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [1.0, 1.0], ..Default::default() }
                } else { layer_core::BrushTaper::default() },
                ..Default::default()
            };
            b.stabilization.filter = filter;
            b.stabilization.strength = 0.0;
            b.stabilization.pressure_smoothing = 0.0;
            if taper_on && filter == layer_core::InputFilter::Ordered {
                b.options = Some(std::sync::Arc::new(layer_core::BrushOptions {
                    pen_taper: Some([0.4, 0.4, 0.5, 0.0, 0.5]),
                    taper_clock: Some(layer_core::TaperClock::Timed),
                    ..Default::default()
                }));
            }
            let ctx = layer_core::OrderedStrokeContext {
                destep_until: if destep { u32::MAX } else { 0 },
                ..layer_core::OrderedStrokeContext::for_view(true, 1.0, 1.0)
            };
            (b, ctx)
        };
        let run_gen = |brush: &BrushSnapshot, ctx: layer_core::OrderedStrokeContext, pts: &[StrokePoint], changes: &[(u32, StrokeInk)], per_point: bool| {
            let mut g = DabGenerator::new(RgbSpace::Srgb);
            g.reset_for_stroke_with_context(StrokeId(510), brush, ctx);
            g.begin_taper(brush);
            let mut dabs = Vec::new();
            if per_point {
                for (i, &pt) in pts.iter().enumerate() {
                    g.advance_ink(i, changes, brush);
                    if i + 1 == pts.len() { g.append_end(pt, brush, &mut dabs); } else { g.append_committed(pt, brush, &mut dabs); }
                }
                g.finish(brush, &mut dabs);
            } else {
                g.append_points_with_ink_checked(pts, 0, changes, &[], brush, true, &mut dabs, |_, _| true);
                g.finish(brush, &mut dabs);
            }
            if g.taper.is_some() { g.shape_final(brush, &mut dabs, 0); }
            let starts: Vec<usize> = dabs.iter().enumerate().filter(|(_, d)| d.live.run_start).map(|(i, _)| i).collect();
            if brush.taper.mode != layer_core::TaperMode::Off {
                assert!(g.taper.is_some());
            }
            (dabs, starts)
        };
        let pt = |x: f32, t: u32| crate::test_support::point(x, 20.0, 1.0, t);

        for (filter, taper_on, destep) in [
            (layer_core::InputFilter::Causal, false, false),
            (layer_core::InputFilter::Causal, true, false),
            (layer_core::InputFilter::Ordered, false, false),
            (layer_core::InputFilter::Ordered, false, true),
            (layer_core::InputFilter::Ordered, true, false),
        ] {
            let (mut b0, ctx) = make_brush(filter, taper_on, destep);
            let down_full = StrokeInk::from_brush(&b0);
            let pts_zero_down = [pt(20.0, 0), pt(40.0, 10_000), pt(70.0, 20_000), pt(120.0, 120_000)];
            let (ref_dabs, _) = run_gen(&b0, ctx, &pts_zero_down, &[], false);
            b0.flow = 0.0;
            let z_changes = [
                (1, StrokeInk { flow: 0.0, ..down_full }),
                (2, StrokeInk { flow: 0.8, ..down_full }),
                (3, StrokeInk { flow: 0.8, ..down_full }),
            ];
            let (zd_one, zd_starts_one) = run_gen(&b0, ctx, &pts_zero_down, &z_changes, false);
            let (zd_split, zd_starts_split) = run_gen(&b0, ctx, &pts_zero_down, &z_changes, true);
            assert_eq!(zd_one, zd_split, "zero down one vs split ({filter:?}, {taper_on}, {destep})");
            assert_eq!(zd_starts_one, zd_starts_split);
            assert!(!zd_one.is_empty());
            assert!(zd_one[0].center.x > 40.0);
            assert_eq!(zd_starts_one, vec![0], "zero down marks first surviving dab ({filter:?}, {taper_on}, {destep})");
            for d in &zd_one {
                assert!(ref_dabs.iter().any(|r| (r.center.x - d.center.x).abs() < 1e-3), "center {} not in scheduled centers", d.center.x);
            }

            let (b1, ctx) = make_brush(filter, taper_on, destep);
            let down1 = StrokeInk::from_brush(&b1);
            let pts_short_gap = [pt(20.0, 0), pt(40.0, 10_000), pt(43.0, 15_000), pt(46.0, 20_000), pt(90.0, 120_000)];
            let gap_changes = [
                (1, StrokeInk { flow: 1.0, ..down1 }),
                (2, StrokeInk { flow: 0.0, ..down1 }),
                (3, StrokeInk { flow: 1.0, ..down1 }),
            ];
            let (sg_one, sg_starts) = run_gen(&b1, ctx, &pts_short_gap, &gap_changes, false);
            let (sg_split, sg_starts_split) = run_gen(&b1, ctx, &pts_short_gap, &gap_changes, true);
            assert_eq!(sg_one, sg_split);
            assert_eq!(sg_starts, sg_starts_split);
            assert_eq!(sg_starts.len(), 1, "short silent gap marks next surviving dab ({filter:?}, {taper_on}, {destep}): {sg_starts:?}");
            assert!(sg_one[sg_starts[0]].center.x >= 46.0 - 1e-3);

            let pts_rest_pos_zero_pos = [pt(20.0, 0), pt(50.0, 10_000), pt(50.0, 15_000), pt(50.0, 20_000), pt(90.0, 120_000)];
            let rest_changes_a = [
                (1, StrokeInk { flow: 0.9, ..down1 }),
                (2, StrokeInk { flow: 0.0, ..down1 }),
                (3, StrokeInk { flow: 0.7, ..down1 }),
            ];
            let (ra, ra_starts) = run_gen(&b1, ctx, &pts_rest_pos_zero_pos, &rest_changes_a, false);
            let (ra_s, ra_starts_s) = run_gen(&b1, ctx, &pts_rest_pos_zero_pos, &rest_changes_a, true);
            assert_eq!(ra, ra_s);
            assert_eq!(ra_starts, ra_starts_s);
            assert_eq!(ra_starts.len(), 1, "rest pos->0->pos marks departure ({filter:?}, {taper_on}, {destep})");
            let before_rest = ra[ra_starts[0] - 1];
            assert!((before_rest.flow - 0.9).abs() < 0.08, "arrival preserves 0.9, got {}", before_rest.flow);
            assert!((ra[ra_starts[0]].flow - 0.7).abs() < 0.05, "departure uses 0.7, got {}", ra[ra_starts[0]].flow);

            let rest_changes_b = [
                (1, StrokeInk { flow: 0.0, ..down1 }),
                (2, StrokeInk { flow: 0.0, ..down1 }),
                (3, StrokeInk { flow: 0.6, ..down1 }),
            ];
            let (rb, rb_starts) = run_gen(&b1, ctx, &pts_rest_pos_zero_pos, &rest_changes_b, false);
            assert_eq!(rb_starts.len(), 1, "rest 0->pos marks departure ({filter:?}, {taper_on}, {destep})");
            assert!((rb[rb_starts[0]].flow - 0.6).abs() < 0.05);
        }

        let mut one_sided = layer_core::BrushSnapshot::default();
        one_sided.shape.amplitude_law = layer_core::AmplitudeLaw::OneSided;
        one_sided.stabilization.filter = layer_core::InputFilter::Ordered;
        one_sided.stabilization.strength = 0.0;
        one_sided.diameter = 40.0;
        one_sided.spacing = 0.25;
        one_sided.flow = 0.0;
        one_sided.bounds.minimum_opacity = 0.5;
        one_sided.bounds.maximum_opacity = 1.0;
        let ctx = layer_core::OrderedStrokeContext::for_view(true, 1.0, 1.0);
        let (ord_dabs, _) = run_gen(&one_sided, ctx, &[pt(20.0, 0), pt(60.0, 10_000)], &[], false);
        assert!(!ord_dabs.is_empty() && ord_dabs[0].flow > 0.1, "unchanged one-sided keeps ordinary floor");
        one_sided.flow = 0.8;
        let os_down = StrokeInk::from_brush(&one_sided);
        let (live_os, live_os_starts) = run_gen(
            &one_sided, ctx,
            &[pt(20.0, 0), pt(40.0, 10_000), pt(60.0, 20_000), pt(80.0, 30_000)],
            &[(0, os_down), (1, StrokeInk { flow: 0.0, ..os_down }), (2, StrokeInk { flow: 0.0, ..os_down }), (3, os_down)],
            false,
        );
        assert!(live_os.iter().all(|d| d.center.x < 39.0 || d.center.x > 61.0), "explicit live zero suppresses minimum_opacity floor");
        assert_eq!(live_os_starts.len(), 1);

        let mut grain_brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
        grain_brush.contact = None;
        grain_brush.grain = Some(layer_core::BrushGrain {
            placement: layer_core::GrainPlacement::Moving,
            mode: layer_core::GrainBlendMode::Contact,
            depth: 1.0,
            contact_gain: 1.0,
            contact_fill: 1.0,
            contact_contrast: 0.5,
            ..Default::default()
        });
        grain_brush.flow = 0.8;
        grain_brush.stabilization.strength = 0.0;
        let mut gg = DabGenerator::new(RgbSpace::Srgb);
        gg.reset_for_stroke(StrokeId(511), &grain_brush);
        let zpose = dyn_pt(pt(20.0, 0), [1.0; 5], 0.0, 0.0, 0.0, Some(StrokeInk { flow: 0.0, ..StrokeInk::from_brush(&grain_brush) }));
        let eval = gg.eval_dab(zpose, &grain_brush, false);
        assert_eq!(eval.grain_frame.unwrap().load, 0.0);

        let mut img_brush = layer_core::BrushSnapshot {
            diameter: 20.0,
            spacing: 0.5,
            flow: 0.0,
            mappings: std::sync::Arc::from([]),
            tip: layer_core::BrushTip::Masks {
                assets: std::sync::Arc::from([layer_core::AssetId::from("test:a")]),
                order: layer_core::BrushTipOrder::Repeat,
            },
            tip_images: std::sync::Arc::from([layer_core::BrushTipImage {
                when: vec![layer_core::BrushCondition {
                    sensor: BrushSensor::Pressure,
                    range: [Some(0.5), Some(1.0)],
                }],
                weight: 1.0,
                rules: std::sync::Arc::from([]),
            }]),
            ..Default::default()
        };
        img_brush.stabilization.strength = 0.0;
        let idown = StrokeInk::from_brush(&img_brush);
        let (img_dabs, img_starts) = run_gen(
            &img_brush,
            ctx,
            &[
                crate::test_support::point(20.0, 20.0, 0.2, 0),
                crate::test_support::point(30.0, 20.0, 0.2, 5_000),
                crate::test_support::point(40.0, 20.0, 0.9, 10_000),
                crate::test_support::point(60.0, 20.0, 0.9, 20_000),
            ],
            &[(0, idown), (1, StrokeInk { flow: 1.0, ..idown })],
            false,
        );
        assert!(!img_dabs.is_empty());
        assert_eq!(img_starts, vec![0], "pending start survives absent tip image until first surviving dab");
    }

    #[test]
    fn stamp_paired_tip_local_flow_and_independent_normal_child() {
        let make_pair = |join: layer_core::SecondBrushJoin, main_flow: Option<f32>, main_down: f32, child_rate_hz: f32, child_taper: bool| {
            let mut child = layer_core::BrushSnapshot {
                diameter: 20.0,
                spacing: 0.25,
                flow: 0.3,
                opacity: 1.0,
                stamp_opacity: 1.0,
                mappings: std::sync::Arc::from([]),
                ..Default::default()
            };
            child.stabilization.strength = 0.0;
            child.path.continuous_rate_hz = child_rate_hz;
            if child_taper {
                child.mappings = std::sync::Arc::from([layer_core::BrushMapping {
                    sensor: BrushSensor::Pressure,
                    target: BrushTarget::Diameter,
                    combine: layer_core::BrushCombine::Multiply,
                    input_min: 0.0,
                    input_max: 1.0,
                    output_scale: 0.8,
                    output_bias: 0.2,
                    curve: layer_core::BrushCurve::LINEAR,
                    rule: None,
                }]);
                child.taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [1.0, 1.0], ..Default::default() };
            }
            let mut main = layer_core::BrushSnapshot {
                diameter: 20.0,
                spacing: 0.25,
                flow: main_down,
                opacity: 1.0,
                stamp_opacity: 1.0,
                mappings: std::sync::Arc::from([]),
                second_brush: Some(layer_core::BrushSecond {
                    brush: Box::new(child),
                    join,
                    strength: 1.0,
                    size_ratio: 1.0,
                    size_offset: 0.0,
                    main_size: None,
                    main_flow,
                }),
                ..Default::default()
            };
            main.stabilization.strength = 0.0;
            main
        };
        let pts = [
            crate::test_support::point(20.0, 20.0, 1.0, 0),
            crate::test_support::point(60.0, 20.0, 1.0, 20_000),
        ];

        for child_taper in [false, true] {
            let main = make_pair(layer_core::SecondBrushJoin::Normal, Some(0.2), 0.2, 0.0, child_taper);
            let down = StrokeInk::from_brush(&main);
            let changes = [(0, down), (1, StrokeInk { flow: 1.0, ..down })];
            let mut g = DabGenerator::new(RgbSpace::Srgb);
            g.reset_for_stroke(StrokeId(520), &main);
            g.begin_taper(&main);
            let mut dabs = Vec::new();
            g.append_points_with_ink_checked(&pts, 0, &changes, &[], &main, true, &mut dabs, |_, _| true);
            g.finish(&main, &mut dabs);
            g.drain_second(&mut dabs);
            let second_dabs: Vec<_> = dabs.iter().copied().filter(|d| d.is_second_tip()).collect();
            assert!(second_dabs.len() >= 8);
            let mid = second_dabs.iter().find(|d| (d.center.x - 40.0).abs() < 1e-3).expect("x=40 child dab");
            assert!((mid.flow - 0.9).abs() < 1e-4, "at x=40 main=0.6 so child=0.3*(0.6/0.2)=0.9 (not endpoint avg 0.65), got {}", mid.flow);
            let sat = second_dabs.iter().find(|d| (d.center.x - 50.0).abs() < 1e-3).expect("x=50 child dab");
            assert!((sat.flow - 1.0).abs() < 1e-4, "at x=50 main=0.8 so child reaches 1.0, got {}", sat.flow);
        }

        for join in [layer_core::SecondBrushJoin::Multiply, layer_core::SecondBrushJoin::Darken] {
            let main = make_pair(join, Some(0.2), 0.2, 0.0, false);
            let down = StrokeInk::from_brush(&main);
            let changes = [(0, down), (1, StrokeInk { flow: 1.0, ..down })];
            let mut g = DabGenerator::new(RgbSpace::Srgb);
            g.reset_for_stroke(StrokeId(521), &main);
            let mut dabs = Vec::new();
            g.append_points_with_ink_checked(&pts, 0, &changes, &[], &main, true, &mut dabs, |_, _| true);
            g.finish(&main, &mut dabs);
            g.drain_second(&mut dabs);
            for d in dabs.iter().filter(|d| d.is_second_tip()) {
                assert!((d.flow - 0.3).abs() < 1e-4, "{join:?} child stays 0.3, got {}", d.flow);
            }
        }

        let unlinked = make_pair(layer_core::SecondBrushJoin::Normal, None, 0.0, 50.0, false);
        let mut g = DabGenerator::new(RgbSpace::Srgb);
        g.reset_for_stroke(StrokeId(522), &unlinked);
        let mut dabs = Vec::new();
        g.append(crate::test_support::point(20.0, 20.0, 1.0, 0), &unlinked, &mut dabs);
        g.append_rest(120_000, &unlinked, &mut dabs);
        g.drain_second(&mut dabs);
        assert!(dabs.iter().all(|d| d.is_second_tip()), "zero-flow main stays silent");
        assert!(dabs.len() >= 2, "unlinked positive Normal child prints at Down and 120ms rest: {}", dabs.len());
        assert!(dabs.iter().all(|d| (d.flow - 0.3).abs() < 1e-4));

        let linked_zero = make_pair(layer_core::SecondBrushJoin::Normal, Some(0.2), 0.0, 0.0, true);
        let down_z = StrokeInk::from_brush(&linked_zero);
        let mut g2 = DabGenerator::new(RgbSpace::Srgb);
        g2.reset_for_stroke(StrokeId(523), &linked_zero);
        g2.begin_taper(&linked_zero);
        let mut dabs2 = Vec::new();
        g2.append_points_with_ink_checked(&pts, 0, &[(0, down_z), (1, StrokeInk { flow: 0.4, ..down_z })], &[], &linked_zero, true, &mut dabs2, |_, _| true);
        g2.finish(&linked_zero, &mut dabs2);
        let primary_count = dabs2.len();
        g2.drain_second(&mut dabs2);
        assert!(dabs2[0].live.run_start, "primary zero-down start recorded");
        assert!(dabs2[primary_count].live.run_start, "tapered second-tip zero-down start survives staging");

        let red = [0.9, 0.1, 0.1, 0.45];
        let blue = [0.1, 0.2, 0.9, 0.45];
        let green = [0.1, 0.85, 0.2, 1.0];
        let yellow = [0.9, 0.85, 0.1, 1.0];
        let cyan = [0.1, 0.85, 0.9, 1.0];
        let long_pts = [
            crate::test_support::point(20.0, 20.0, 1.0, 0),
            crate::test_support::point(60.0, 20.0, 1.0, 10_000),
            crate::test_support::point(100.0, 20.0, 1.0, 20_000),
            crate::test_support::point(140.0, 20.0, 1.0, 30_000),
        ];

        for child_taper in [false, true] {
            let mut paired = make_pair(layer_core::SecondBrushJoin::Normal, Some(0.2), 0.5, 0.0, child_taper);
            paired.color_rgba_linear = red;
            paired.color_dynamics.secondary_color_rgba_linear = yellow;
            paired.color_dynamics.stroke_secondary_jitter = 0.5;
            paired.second_brush.as_mut().unwrap().brush.color_rgba_linear = green;
            let down = StrokeInk::from_brush(&paired);
            let run = |b: &BrushSnapshot, changes: &[(u32, StrokeInk)]| -> Vec<Dab> {
                let mut g = DabGenerator::new(RgbSpace::Srgb);
                g.reset_for_stroke(StrokeId(530), b);
                g.begin_taper(b);
                let mut out = Vec::new();
                g.append_points_with_ink_checked(&long_pts, 0, changes, &[], b, true, &mut out, |_, _| true);
                g.finish(b, &mut out);
                g.drain_second(&mut out);
                out
            };

            let fixed_sec: Vec<Dab> = run(&paired, &[]).into_iter().filter(|d| d.is_second_tip()).collect();
            let live_sec: Vec<Dab> = run(
                &paired,
                &[(0, down), (1, StrokeInk { color: blue, ..down }), (2, StrokeInk { color: blue, ..down }), (3, down)],
            ).into_iter().filter(|d| d.is_second_tip()).collect();
            assert_eq!(live_sec.len(), fixed_sec.len());
            assert!(live_sec.iter().any(|d| d.live.base_colors() == Some([blue, yellow])));
            assert!(live_sec.last().unwrap().live.base_colors().is_none());
            for (l, f) in live_sec.iter().zip(&fixed_sec) {
                assert_eq!(l.center, f.center, "translucent Down preserves child positions (taper={child_taper})");
                assert_eq!(l.color_rgba_linear[3].to_bits(), f.color_rgba_linear[3].to_bits(), "translucent Down preserves child alpha (taper={child_taper})");
                assert!((l.color_rgba_linear[3] - 1.0).abs() < 1e-5, "child alpha stays 1.0, not translucent 0.45");
                if let Some(pair) = l.live.base_colors() {
                    let mut cp = paired.clone();
                    (cp.color_rgba_linear, cp.color_dynamics.secondary_color_rgba_linear) = (pair[0], pair[1]);
                    let want = DabGenerator::stroke_color_for(RgbSpace::Srgb, StrokeId(530), &cp);
                    assert_eq!(&l.color_rgba_linear[..3], &want[..]);
                    assert_eq!(pair[0][3], 0.45);
                } else {
                    assert_eq!(l.color_rgba_linear, f.color_rgba_linear);
                }
            }

            let sec_only: Vec<Dab> = run(
                &paired,
                &[(0, down), (1, StrokeInk { secondary: cyan, ..down }), (2, StrokeInk { secondary: cyan, ..down }), (3, down)],
            ).into_iter().filter(|d| d.is_second_tip()).collect();
            assert!(sec_only.iter().any(|d| d.live.base_colors() == Some([red, cyan])));
            assert!(sec_only.last().unwrap().live.base_colors().is_none());
            for d in sec_only.iter().filter(|d| d.live.base_colors() == Some([red, cyan])) {
                let mut cp = paired.clone();
                cp.color_dynamics.secondary_color_rgba_linear = cyan;
                assert_eq!(&d.color_rgba_linear[..3], &DabGenerator::stroke_color_for(RgbSpace::Srgb, StrokeId(530), &cp)[..]);
            }

            let mut fixed_sec_b = paired.clone();
            fixed_sec_b.color_dynamics.secondary_color_source = layer_core::SecondColorSource::Brush;
            let fs_down = StrokeInk::from_brush(&fixed_sec_b);
            let fs_sec: Vec<Dab> = run(&fixed_sec_b, &[(0, fs_down), (1, StrokeInk { color: blue, ..fs_down }), (3, fs_down)])
                .into_iter().filter(|d| d.is_second_tip()).collect();
            assert!(fs_sec.iter().any(|d| d.live.base_colors() == Some([blue, yellow])));
        }

        let mut mult = make_pair(layer_core::SecondBrushJoin::Multiply, Some(0.2), 0.5, 0.0, false);
        mult.color_rgba_linear = red;
        mult.second_brush.as_mut().unwrap().brush.color_rgba_linear = green;
        let m_down = StrokeInk::from_brush(&mult);
        let run_m = |changes: &[(u32, StrokeInk)]| -> Vec<Dab> {
            let mut g = DabGenerator::new(RgbSpace::Srgb);
            g.reset_for_stroke(StrokeId(531), &mult);
            let mut out = Vec::new();
            g.append_points_with_ink_checked(&long_pts, 0, changes, &[], &mult, true, &mut out, |_, _| true);
            g.finish(&mult, &mut out);
            g.drain_second(&mut out);
            out.into_iter().filter(|d| d.is_second_tip()).collect()
        };
        assert_eq!(run_m(&[]), run_m(&[(0, m_down), (1, StrokeInk { color: blue, ..m_down }), (3, m_down)]), "Multiply child stays byte-for-byte identical to fixed");

        let mut zero_child = make_pair(layer_core::SecondBrushJoin::Normal, Some(0.2), 0.5, 0.0, false);
        zero_child.color_rgba_linear = red;
        zero_child.second_brush.as_mut().unwrap().strength = 0.0;
        let z_down = StrokeInk::from_brush(&zero_child);
        let mut gz = DabGenerator::new(RgbSpace::Srgb);
        gz.reset_for_stroke(StrokeId(532), &zero_child);
        let mut z_out = Vec::new();
        gz.append_points_with_ink_checked(&long_pts, 0, &[(0, z_down), (1, StrokeInk { color: blue, ..z_down }), (3, z_down)], &[], &zero_child, true, &mut z_out, |_, _| true);
        gz.finish(&zero_child, &mut z_out);
        gz.drain_second(&mut z_out);
        assert!(z_out.iter().all(|d| !d.is_second_tip()), "zero child strength emits no child hits");
        assert!(z_out.iter().any(|d| d.live.base_colors().is_some_and(|c| c[0] == blue)));
    }

    #[test]
    fn one_sided_stamp_follows_mid_stroke_and_recolored_ink_with_and_without_secondary() {
        for with_secondary in [false, true] {
            let mut brush = layer_core::BrushSnapshot::default();
            brush.shape.amplitude_law = layer_core::AmplitudeLaw::OneSided;
            brush.stabilization.filter = layer_core::InputFilter::Ordered;
            brush.stabilization.strength = 0.0;
            brush.diameter = 20.0;
            brush.spacing = 0.5;
            brush.flow = 1.0;
            brush.opacity = 1.0;
            brush.color_rgba_linear = [0.8, 0.1, 0.1, 1.0];
            brush.color_dynamics.secondary_color_rgba_linear = [0.1, 0.1, 0.8, 1.0];
            if with_secondary {
                brush.mappings = std::sync::Arc::from([layer_core::BrushMapping {
                    sensor: BrushSensor::Pressure,
                    target: BrushTarget::SecondaryColor,
                    combine: layer_core::BrushCombine::Add,
                    input_min: 0.0,
                    input_max: 1.0,
                    output_scale: 0.5,
                    output_bias: 0.0,
                    curve: layer_core::BrushCurve::LINEAR,
                    rule: None,
                }]);
            }
            let down = StrokeInk::from_brush(&brush);
            let target_primary = [0.1, 0.75, 0.15, 1.0];
            let target_secondary = [0.7, 0.6, 0.05, 1.0];
            let pts: Vec<_> = [20.0, 40.0, 60.0, 80.0].into_iter().enumerate()
                .map(|(i, x)| crate::test_support::point(x, 20.0, 1.0, i as u32 * 8_000))
                .collect();
            let mut stroke = layer_core::Stroke::new(
                StrokeId(530 + u64::from(with_secondary)),
                layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
                layer_core::StrokeTool::Brush,
                brush.clone(),
                pts,
            ).unwrap();
            stroke.ink_changes = Some(std::sync::Arc::from([
                (0, down),
                (1, down),
                (2, StrokeInk { color: target_primary, secondary: if with_secondary { target_secondary } else { down.secondary }, ..down }),
                (3, StrokeInk { color: target_primary, secondary: if with_secondary { target_secondary } else { down.secondary }, ..down }),
            ]));
            let mut dabs = Vec::new();
            DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
            let first = dabs.first().unwrap().color_rgba_linear;
            let last = dabs.last().unwrap().color_rgba_linear;
            let expected_last = if with_secondary {
                let enc = encoded_rgb(RgbSpace::Srgb, target_primary);
                mixed_as_encoded(RgbSpace::Srgb, enc, target_secondary, 0.5)
            } else { [target_primary[0], target_primary[1], target_primary[2]] };
            assert!(first[0] > first[1] + 0.1, "start keeps red primary");
            for ch in 0..3 {
                assert!((last[ch] - expected_last[ch]).abs() < 1e-3, "mid-stroke channel {ch}: got {} expected {}", last[ch], expected_last[ch]);
            }

            let mut edited = brush.clone();
            let recolor_primary = [0.05, 0.25, 0.85, 1.0];
            let recolor_secondary = [0.85, 0.15, 0.65, 1.0];
            edited.color_rgba_linear = recolor_primary;
            if with_secondary { edited.color_dynamics.secondary_color_rgba_linear = recolor_secondary; }
            let job = crate::live_edit::LiveEditDabJob {
                id: 53,
                target_generation: 1,
                is_settle: true,
                stroke: std::sync::Arc::new(stroke),
                live_holds: std::sync::Arc::from([]),
                last_ink: Some([target_primary, if with_secondary { target_secondary } else { down.secondary }]),
                ink_map: Some(crate::live_edit::LiveInkMap {
                    ref_diameter: down.diameter, ref_flow: down.flow,
                    req_diameter: down.diameter, req_flow: down.flow,
                    down_scale: 1.0, req_scale: 1.0, tip_overrides: 0,
                }),
                seed_stroke_id: StrokeId(530 + u64::from(with_secondary)),
                brush: edited,
                space: RgbSpace::Srgb,
                max_dabs: 100_000,
            };
            let wire = crate::live_edit::LiveEditDabJob::decode_reply(
                crate::live_edit::live_edit_dabs_worker_job(job.encode_request().unwrap()),
            ).0.unwrap().0;
            let direct = job.run().0.unwrap().0;
            assert_eq!(direct, wire);
            let edited_last = direct.last().unwrap().color_rgba_linear;
            let expected_edit = if with_secondary {
                let enc = encoded_rgb(RgbSpace::Srgb, recolor_primary);
                mixed_as_encoded(RgbSpace::Srgb, enc, recolor_secondary, 0.5)
            } else { [recolor_primary[0], recolor_primary[1], recolor_primary[2]] };
            for ch in 0..3 {
                assert!((edited_last[ch] - expected_edit[ch]).abs() < 1e-3, "recolor channel {ch}: got {} expected {}", edited_last[ch], expected_edit[ch]);
            }
        }
    }

    #[test]
    fn taper_stamp_preview_thinning_preserves_run_start_neighbors_and_splits_compensation() {
        let mut brush = layer_core::BrushSnapshot {
            tip: layer_core::BrushTip::AnalyticEllipse,
            hardness: 0.0,
            diameter: 40.0,
            spacing: 0.1,
            flow: 0.08,
            opacity: 1.0,
            stamp_opacity: 1.0,
            taper: layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [0.5, 0.5], ..Default::default() },
            mappings: std::sync::Arc::from([layer_core::BrushMapping {
                sensor: BrushSensor::Pressure,
                target: BrushTarget::Diameter,
                combine: layer_core::BrushCombine::Multiply,
                input_min: 0.0,
                input_max: 1.0,
                output_scale: 0.8,
                output_bias: 0.2,
                curve: layer_core::BrushCurve::LINEAR,
                rule: None,
            }]),
            ..Default::default()
        };
        brush.rendering.accumulation = layer_core::BrushAccumulation::Flow;
        brush.stabilization.strength = 0.0;
        let down = StrokeInk::from_brush(&brush);
        let pts: Vec<_> = (0..=40u32).map(|i| crate::test_support::point(20.0 + i as f32 * 4.0, 40.0, 1.0, i * 4_000)).collect();
        let changes = [
            (19, StrokeInk { flow: 0.08, ..down }),
            (20, StrokeInk { flow: 0.0, ..down }),
            (21, StrokeInk { flow: 0.0, ..down }),
            (22, StrokeInk { flow: 0.08, ..down }),
        ];
        let mut g = DabGenerator::new(RgbSpace::Srgb);
        g.reset_for_stroke(StrokeId(540), &brush);
        assert!(g.begin_taper(&brush));
        let mut held = taper::HeldStroke::with_cuts(&[41]);
        let mut fed = Vec::new();
        for (i, &p) in pts.iter().enumerate() {
            g.advance_ink(i, &changes, &brush);
            g.append_committed(p, &brush, &mut fed);
            held.stage(&mut g, fed.drain(..), i as u32 + 1);
        }
        held.seal();
        let mut preview = Vec::new();
        held.present(&mut g, &brush, 1.0, None, 0, &mut preview);
        let mut full = Vec::new();
        held.release(&g, &brush, taper::Release::All, |s| full.extend_from_slice(s));
        let break_pos = full.windows(2).position(|w| w[1].center.x - w[0].center.x > 5.0).expect("silent gap in full stroke");
        let pred = full[break_pos];
        let open = full[break_pos + 1];
        let p_pred = preview.iter().copied().find(|d| (d.center.x - pred.center.x).abs() < 1e-3).expect("predecessor kept in thinned preview");
        let p_open = preview.iter().copied().find(|d| (d.center.x - open.center.x).abs() < 1e-3).expect("opening kept in thinned preview");
        assert!(preview.len() < full.len(), "preview thinned {} -> {}", full.len(), preview.len());
        let p_pred_idx = preview.iter().position(|d| (d.center.x - pred.center.x).abs() < 1e-3).unwrap();
        assert!((preview[p_pred_idx + 1].center.x - open.center.x).abs() < 1e-3);
        let right_of_pred = (p_pred.flow / pred.flow).max(1.0);
        let left_of_open = (p_open.flow / open.flow).max(1.0);
        assert!(right_of_pred < 3.0 && left_of_open < 3.0, "compensation must not bridge across break: {right_of_pred}, {left_of_open}");
    }

    #[test]
    fn unlinked_one_sided_child_keeps_floor_and_starts_while_linked_goes_silent() {
        let build = |filter: layer_core::InputFilter, join: layer_core::SecondBrushJoin, own_flow: f32, main_flow: Option<f32>| {
            let mut second_brush = layer_core::BrushSnapshot::default();
            second_brush.shape.amplitude_law = layer_core::AmplitudeLaw::OneSided;
            second_brush.stabilization.filter = filter;
            second_brush.stabilization.strength = 0.0;
            second_brush.diameter = 20.0;
            second_brush.spacing = 0.25;
            second_brush.flow = own_flow;
            second_brush.opacity = 1.0;
            second_brush.bounds.minimum_opacity = 0.8;
            second_brush.bounds.maximum_opacity = 1.0;
            let mut brush = layer_core::BrushSnapshot::default();
            brush.stabilization.filter = filter;
            brush.stabilization.strength = 0.0;
            brush.diameter = 20.0;
            brush.spacing = 0.25;
            brush.flow = 0.2;
            brush.opacity = 1.0;
            brush.second_brush = Some(layer_core::BrushSecond {
                brush: Box::new(second_brush),
                size_ratio: 1.0,
                size_offset: 0.0,
                main_size: Some(20.0),
                main_flow,
                join,
                strength: 1.0,
            });
            brush
        };
        let pts: Vec<_> = (0..=11u32).map(|i| crate::test_support::point(20.0 + i as f32 * 20.0, 40.0, 1.0, i * 8_000)).collect();
        let run = |brush: &layer_core::BrushSnapshot, changes: &[(u32, StrokeInk)]| {
            let mut g = DabGenerator::new(RgbSpace::Srgb);
            g.reset_for_stroke(StrokeId(545), brush);
            let mut dabs = Vec::new();
            g.append_points_with_ink_checked(&pts, 0, changes, &[], brush, true, &mut dabs, |_, _| true);
            g.finish(brush, &mut dabs);
            let prim_len = dabs.len();
            g.drain_second(&mut dabs);
            let child_dabs: Vec<Dab> = dabs[prim_len..].to_vec();
            let child_starts: Vec<usize> = child_dabs.iter().enumerate().filter(|(_, d)| d.live.run_start).map(|(i, _)| i).collect();
            (child_dabs, child_starts)
        };
        let floor_flow = 0.8_f32.powf(2.5);
        for (filter, expected) in [(layer_core::InputFilter::Causal, 45usize), (layer_core::InputFilter::Ordered, 32usize)] {
            for (join, main_flow) in [
                (layer_core::SecondBrushJoin::Normal, None),
                (layer_core::SecondBrushJoin::Multiply, None),
                (layer_core::SecondBrushJoin::Multiply, Some(0.2)),
            ] {
                let brush = build(filter, join, 0.0, main_flow);
                let down = StrokeInk::from_brush(&brush);
                let (fixed, fixed_starts) = run(&brush, &[]);
                assert_eq!(fixed.len(), expected, "{filter:?} {join:?} constant child count");
                assert!(fixed_starts.is_empty());
                let moving = [(1, down), (2, StrokeInk { flow: 0.8, ..down }), (4, StrokeInk { flow: 0.4, ..down })];
                let (moved, moved_starts) = run(&brush, &moving);
                assert_eq!(moved.len(), expected, "{filter:?} {join:?} unlinked moving child count");
                assert!(moved_starts.is_empty(), "{filter:?} {join:?} unlinked child must not emit starts");
                for d in &moved {
                    assert!((d.flow - floor_flow).abs() < 1e-5, "{filter:?} {join:?} floor flow: got {}", d.flow);
                }
            }
            let linked = build(filter, layer_core::SecondBrushJoin::Normal, 0.3, Some(0.2));
            let down = StrokeInk::from_brush(&linked);
            let dip = [
                (2, down),
                (3, StrokeInk { flow: 0.0, ..down }),
                (6, StrokeInk { flow: 0.0, ..down }),
                (7, StrokeInk { flow: 0.4, ..down }),
            ];
            let (dabs, starts) = run(&linked, &dip);
            assert!(dabs.len() < expected, "{filter:?} linked child must go silent through zero ({} < {expected})", dabs.len());
            assert_eq!(starts.len(), 1, "{filter:?} linked child must mark resumed start");
            let s = starts[0];
            assert!(s > 0 && dabs[s].center.x - dabs[s - 1].center.x > 40.0, "{filter:?} start lands after zero gap");
        }
    }

    #[test]
    fn dab_live_run_start_preserves_held_first_group_taper_transfer_and_unchanged_presets() {
        let mut ordered = layer_core::BrushSnapshot {
            tip: layer_core::BrushTip::AnalyticEllipse,
            diameter: 20.0,
            spacing: 0.5,
            flow: 0.6,
            opacity: 1.0,
            stamp_opacity: 1.0,
            ..Default::default()
        };
        ordered.stabilization.filter = layer_core::InputFilter::Ordered;
        ordered.stabilization.strength = 0.0;
        ordered.shape.angle_law = layer_core::AngleLaw::Simultaneous;
        ordered.shape.follow_direction = 1.0;
        ordered.shape.count = 2;

        let pts = [
            crate::test_support::point(20.0, 20.0, 1.0, 0),
            crate::test_support::point(40.0, 20.0, 1.0, 8_000),
            crate::test_support::point(70.0, 20.0, 1.0, 16_000),
        ];
        let mut g = DabGenerator::new(RgbSpace::Srgb);
        g.reset_for_stroke(StrokeId(560), &ordered);
        let mut dabs = Vec::new();
        g.append_committed(pts[0], &ordered, &mut dabs);
        assert!(dabs.is_empty() && g.path.first_group.is_some(), "first group is held until heading");
        let mut preview = Vec::new();
        let mut scratch = None;
        g.preview().preview_ordered(&mut scratch, &[], 0, &[], &[], &ordered, &mut preview);
        assert_eq!(preview.len(), 2);
        assert!(preview.iter().all(|d| d.live == layer_render::DabLive::default()));
        let mut tap_finish = Vec::new();
        g.clone().finish(&ordered, &mut tap_finish);
        assert_eq!(tap_finish.len(), 1);
        assert_eq!(tap_finish[0].live, layer_render::DabLive::default());
        g.append_committed(pts[1], &ordered, &mut dabs);
        g.finish(&ordered, &mut dabs);
        assert!(dabs.len() >= 2 && dabs.iter().all(|d| d.live == layer_render::DabLive::default()));

        let mut ordered_zero = ordered.clone();
        ordered_zero.flow = 0.0;
        let down_z = StrokeInk::from_brush(&ordered_zero);
        let changes_z = [(0, down_z), (1, StrokeInk { flow: 0.6, ..down_z }), (2, StrokeInk { flow: 0.6, ..down_z })];
        let mut gz = DabGenerator::new(RgbSpace::Srgb);
        gz.reset_for_stroke(StrokeId(561), &ordered_zero);
        let mut z_dabs = Vec::new();
        gz.append_points_with_ink_checked(&pts, 0, &changes_z, &[], &ordered_zero, true, &mut z_dabs, |_, _| true);
        gz.finish(&ordered_zero, &mut z_dabs);
        assert!(z_dabs.len() >= 2);
        assert!(z_dabs[0].live.run_start, "first surviving copy after zero Down carries run_start");
        assert!(!z_dabs[1].live.run_start, "second copy of resumed group keeps run_start false");

        let mut tapered = layer_core::BrushSnapshot {
            tip: layer_core::BrushTip::AnalyticEllipse,
            diameter: 40.0,
            spacing: 0.25,
            flow: 0.5,
            opacity: 1.0,
            stamp_opacity: 1.0,
            taper: layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [2.0, 2.0], ..Default::default() },
            mappings: std::sync::Arc::from([layer_core::BrushMapping {
                sensor: BrushSensor::Pressure,
                target: BrushTarget::Diameter,
                combine: layer_core::BrushCombine::Multiply,
                input_min: 0.0,
                input_max: 1.0,
                output_scale: 0.8,
                output_bias: 0.2,
                curve: layer_core::BrushCurve::LINEAR,
                rule: None,
            }]),
            ..Default::default()
        };
        tapered.stabilization.strength = 0.0;
        let tdown = StrokeInk::from_brush(&tapered);
        let tpts: Vec<_> = (0..=40u32).map(|i| crate::test_support::point(20.0 + i as f32 * 5.0, 40.0, 1.0, i * 4_000)).collect();
        let tchanges = [(1, tdown), (2, StrokeInk { flow: 0.0, ..tdown }), (3, StrokeInk { flow: 0.5, ..tdown })];
        let mut gt = DabGenerator::new(RgbSpace::Srgb);
        gt.reset_for_stroke(StrokeId(562), &tapered);
        assert!(gt.begin_taper(&tapered));
        let mut held = taper::HeldStroke::with_cuts(&[tpts.len() as u32]);
        let mut fed = Vec::new();
        for (i, &p) in tpts.iter().enumerate() {
            gt.advance_ink(i, &tchanges, &tapered);
            gt.append_committed(p, &tapered, &mut fed);
            for d in &mut fed { d.live.size_scale = 1.75; }
            held.stage(&mut gt, fed.drain(..), i as u32 + 1);
        }
        held.seal();
        let mut prev_t = Vec::new();
        held.present(&mut gt, &tapered, 1.0, None, 0, &mut prev_t);
        let mut rel_t = Vec::new();
        held.release(&gt, &tapered, taper::Release::All, |s| rel_t.extend_from_slice(s));
        for (label, list) in [("present", &prev_t), ("release", &rel_t)] {
            assert!(!list[0].live.run_start, "{label}: ordinary thinned opening must not invent run_start");
            assert_eq!(list[0].live.size_scale, 1.75, "{label}: transfer restores original live.size_scale");
            assert!(list[0].radii[0] < list[list.len() / 2].radii[0] * 0.7, "{label}: opening actually hit transfer");
            let marked: Vec<usize> = list.iter().enumerate().filter(|(_, d)| d.live.run_start).map(|(i, _)| i).collect();
            assert_eq!(marked.len(), 1, "{label}: resumed contact keeps its single run_start through taper transfer");
            let m = marked[0];
            assert!(m > 0 && list[m].radii[0] < list[list.len() / 2].radii[0] * 0.9, "{label}: resumed contact also hit transfer");
            assert_eq!(list[m].live.size_scale, 1.75, "{label}: resumed transfer restores original live.size_scale");
        }

        let sweep_pts: Vec<_> = (0..8u32).map(|i| crate::test_support::point(40.0 + i as f32 * 12.0, 60.0, 0.75, i * 8_000)).collect();
        for preset in layer_core::DefaultBrushPreset::ALL {
            let brush = layer_core::default_brush(preset);
            let mut stroke = layer_core::Stroke::new(
                StrokeId(570),
                layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
                layer_core::StrokeTool::Brush,
                brush,
                sweep_pts.clone(),
            ).unwrap();
            stroke.pen_up = true;
            let mut out = Vec::new();
            DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut out);
            assert!(out.iter().all(|d| d.live == layer_render::DabLive::default()), "{preset:?}: unchanged stroke must keep default DabLive");
        }
    }

    #[test]
    fn causal_stamp_size_spacing_child_bounds_floor_crossing_and_stationary_departure() {
        let mut brush = layer_core::BrushSnapshot {
            tip: layer_core::BrushTip::AnalyticEllipse,
            diameter: 20.0,
            spacing: 0.25,
            flow: 0.2,
            opacity: 1.0,
            stamp_opacity: 1.0,
            mappings: std::sync::Arc::from([]),
            ..Default::default()
        };
        brush.stabilization.strength = 0.0;
        let down = StrokeInk::from_brush(&brush);
        let pts = [
            crate::test_support::point(20.0, 40.0, 1.0, 0),
            crate::test_support::point(60.0, 40.0, 1.0, 20_000),
        ];
        let changes = [(0, down), (1, StrokeInk { diameter: 40.0, flow: 0.8, ..down })];
        let mut g = DabGenerator::new(RgbSpace::Srgb);
        g.reset_for_stroke(StrokeId(600), &brush);
        let mut dabs = Vec::new();
        g.append_points_with_ink_checked(&pts, 0, &changes, &[], &brush, true, &mut dabs, |_, _| true);
        g.finish(&brush, &mut dabs);
        assert!(dabs.len() >= 2);
        assert!((dabs[0].center.x - 20.0).abs() < 1e-4 && (dabs[0].radii[0] * 2.0 - 20.0).abs() < 1e-4);
        assert!((dabs[1].center.x - 25.325938).abs() < 1e-3, "first center {}", dabs[1].center.x);
        assert!((dabs[1].radii[0] * 2.0 - 22.66297).abs() < 1e-3, "first diameter {}", dabs[1].radii[0] * 2.0);
        assert!((dabs[1].flow - 0.279889).abs() < 1e-3, "first flow {}", dabs[1].flow);

        let mut paired = brush.clone();
        let mut child = brush.clone();
        child.flow = 0.5;
        paired.second_brush = Some(layer_core::BrushSecond {
            brush: Box::new(child.clone()),
            join: layer_core::SecondBrushJoin::Normal,
            strength: 1.0,
            size_ratio: 0.5,
            size_offset: 2.0,
            main_size: Some(20.0),
            main_flow: None,
        });
        let pdown = StrokeInk::from_brush(&paired);
        let pchanges = [(0, pdown), (1, StrokeInk { diameter: 40.0, ..pdown })];
        let mut gp = DabGenerator::new(RgbSpace::Srgb);
        gp.reset_for_stroke(StrokeId(601), &paired);
        let mut pdabs = Vec::new();
        gp.append_points_with_ink_checked(&pts, 0, &pchanges, &[], &paired, true, &mut pdabs, |_, _| true);
        gp.finish(&paired, &mut pdabs);
        gp.drain_second(&mut pdabs);
        let c_dabs: Vec<_> = pdabs.iter().copied().filter(|d| d.is_second_tip()).collect();
        assert!((c_dabs[0].radii[0] * 2.0 - 12.0).abs() < 1e-3);
        let c_last = c_dabs.last().unwrap();
        let expected_c_last = 2.0 + 0.5 * (20.0 + 20.0 * (c_last.center.x - 20.0) / 40.0);
        assert!((c_last.radii[0] * 2.0 - expected_c_last).abs() < 1e-3);
        assert!(c_last.radii[0] * 2.0 > 20.0 && c_last.radii[0] * 2.0 <= 22.0 + 1e-3);

        let mut clamped_pair = brush.clone();
        clamped_pair.diameter = 10.0;
        clamped_pair.second_brush = Some(layer_core::BrushSecond {
            brush: Box::new(child),
            join: layer_core::SecondBrushJoin::Normal,
            strength: 1.0,
            size_ratio: 0.5,
            size_offset: -10.0,
            main_size: Some(10.0),
            main_flow: None,
        });
        let cpts = [
            crate::test_support::point(20.0, 40.0, 1.0, 0),
            crate::test_support::point(40.0, 40.0, 1.0, 10_000),
            crate::test_support::point(80.0, 40.0, 1.0, 20_000),
        ];
        let cdown = StrokeInk::from_brush(&clamped_pair);
        let cchanges = [
            (0, StrokeInk { diameter: 10.0, ..cdown }),
            (1, StrokeInk { diameter: 20.0, ..cdown }),
            (2, StrokeInk { diameter: 30.0, ..cdown }),
        ];
        let mut gc = DabGenerator::new(RgbSpace::Srgb);
        gc.reset_for_stroke(StrokeId(602), &clamped_pair);
        let mut cdabs = Vec::new();
        gc.append_points_with_ink_checked(&cpts, 0, &cchanges, &[], &clamped_pair, true, &mut cdabs, |_, _| true);
        gc.finish(&clamped_pair, &mut cdabs);
        gc.drain_second(&mut cdabs);
        let sec: Vec<_> = cdabs.iter().copied().filter(|d| d.is_second_tip()).collect();
        assert!(sec.iter().all(|d| !d.live.run_start), "clamped child never restarts");
        assert!((sec[0].radii[0] * 2.0 - 0.01).abs() < 1e-4, "D=10 -> 0.01");
        let at_20 = sec.iter().min_by(|a, b| (a.center.x - 40.0).abs().total_cmp(&(b.center.x - 40.0).abs())).unwrap();
        assert!((at_20.radii[0] * 2.0 - 0.01).abs() < 1e-4, "D=20 -> 0.01, got {}", at_20.radii[0] * 2.0);
        let at_end = sec.last().unwrap();
        let expected_end = 0.5 * (20.0 + 10.0 * (at_end.center.x - 40.0) / 40.0) - 10.0;
        assert!((at_end.radii[0] * 2.0 - expected_end).abs() < 1e-3 && at_end.radii[0] * 2.0 > 4.5);

        let mut floor_brush = brush.clone();
        floor_brush.diameter = 10.0;
        let fdown = StrokeInk::from_brush(&floor_brush);
        let fpts = [
            crate::test_support::point(10.0, 20.0, 1.0, 0),
            crate::test_support::point(30.0, 20.0, 1.0, 10_000),
            crate::test_support::point(50.0, 20.0, 1.0, 20_000),
        ];
        let fchanges = [
            (0, StrokeInk { diameter: 10.0, ..fdown }),
            (1, StrokeInk { diameter: 0.5, ..fdown }),
            (2, StrokeInk { diameter: 10.0, ..fdown }),
        ];
        let mut gf = DabGenerator::new(RgbSpace::Srgb);
        gf.reset_for_stroke(StrokeId(603), &floor_brush);
        let mut fdabs = Vec::new();
        gf.append_points_with_ink_checked(&fpts, 0, &fchanges, &[], &floor_brush, true, &mut fdabs, |_, _| true);
        gf.finish(&floor_brush, &mut fdabs);
        assert!(fdabs.iter().all(|d| !d.live.run_start));
        assert!(fdabs.windows(2).all(|w| w[1].center.x - w[0].center.x >= MIN_DAB_DISTANCE - 1e-3));
        assert!(fdabs.iter().any(|d| d.radii[0] * 2.0 < 1.0) && fdabs.last().unwrap().radii[0] * 2.0 > 8.0);

        let spts = [
            crate::test_support::point(20.0, 40.0, 1.0, 0),
            crate::test_support::point(20.0, 40.0, 1.0, 8_000),
            crate::test_support::point(50.0, 40.0, 1.0, 16_000),
        ];
        let schanges = [(0, down), (1, StrokeInk { diameter: 40.0, ..down }), (2, StrokeInk { diameter: 40.0, ..down })];
        let mut gs = DabGenerator::new(RgbSpace::Srgb);
        gs.reset_for_stroke(StrokeId(604), &brush);
        let mut sdabs = Vec::new();
        gs.advance_ink(0, &schanges, &brush);
        gs.append_committed(spts[0], &brush, &mut sdabs);
        assert_eq!(sdabs.len(), 1);
        gs.advance_ink(1, &schanges, &brush);
        gs.append_committed(spts[1], &brush, &mut sdabs);
        assert_eq!(sdabs.len(), 1, "stationary real Move must not print");
        gs.advance_ink(2, &schanges, &brush);
        gs.append_committed(spts[2], &brush, &mut sdabs);
        assert!((sdabs[1].center.x - 30.0).abs() < 1e-3 && (sdabs[1].radii[0] * 2.0 - 40.0).abs() < 1e-3);

        let mut pure_f = DabGenerator::new(RgbSpace::Srgb);
        pure_f.reset_for_stroke(StrokeId(605), &brush);
        let mut fd_base = Vec::new();
        pure_f.append_points_with_ink_checked(&pts, 0, &[], &[], &brush, true, &mut fd_base, |_, _| true);
        let mut pure_f2 = DabGenerator::new(RgbSpace::Srgb);
        pure_f2.reset_for_stroke(StrokeId(605), &brush);
        let mut fd_move = Vec::new();
        pure_f2.append_points_with_ink_checked(&pts, 0, &[(0, down), (1, StrokeInk { flow: 0.9, ..down })], &[], &brush, true, &mut fd_move, |_, _| true);
        assert_eq!(
            fd_base.iter().map(|d| [d.center.x.to_bits(), d.center.y.to_bits()]).collect::<Vec<_>>(),
            fd_move.iter().map(|d| [d.center.x.to_bits(), d.center.y.to_bits()]).collect::<Vec<_>>(),
            "pure Strength change keeps exact scheduled centers"
        );
    }

    #[test]
    fn ordered_stamp_size_spacing_phase_integral_rewalk_and_size_scale() {
        for filter in [layer_core::InputFilter::Causal, layer_core::InputFilter::Ordered] {
            let mut phase_brush = layer_core::BrushSnapshot {
                tip: layer_core::BrushTip::Mask(layer_core::AssetId::from("test:mask")),
                diameter: 20.0,
                spacing: 0.5,
                flow: 1.0,
                opacity: 1.0,
                stamp_opacity: 1.0,
                mappings: std::sync::Arc::from([layer_core::BrushMapping {
                    sensor: BrushSensor::StrokeDiameters,
                    target: BrushTarget::Flow,
                    combine: layer_core::BrushCombine::Multiply,
                    input_min: 0.0,
                    input_max: 4.0,
                    output_scale: -0.5,
                    output_bias: 1.0,
                    curve: layer_core::BrushCurve::LINEAR,
                    rule: None,
                }]),
                ..Default::default()
            };
            phase_brush.stabilization.filter = filter;
            phase_brush.stabilization.strength = 0.0;
            phase_brush.wet_mix.charge = 1.0;
            phase_brush.wet_mix.charge_depletion = 0.5;
            let down = StrokeInk::from_brush(&phase_brush);
            let pts = [
                crate::test_support::point(20.0, 40.0, 1.0, 0),
                crate::test_support::point(40.0, 40.0, 1.0, 10_000),
                crate::test_support::point(40.0, 40.0, 1.0, 12_000),
                crate::test_support::point(80.0, 40.0, 1.0, 22_000),
            ];
            let changes = [
                (0, down),
                (1, down),
                (2, StrokeInk { diameter: 40.0, ..down }),
                (3, StrokeInk { diameter: 40.0, ..down }),
            ];
            let mut g = DabGenerator::new(RgbSpace::Srgb);
            g.reset_for_stroke(StrokeId(620), &phase_brush);
            let mut dabs = Vec::new();
            g.append_points_with_ink_checked(&pts, 0, &changes, &[], &phase_brush, true, &mut dabs, |_, _| true);
            g.finish(&phase_brush, &mut dabs);
            assert!((g.path_diameters(&phase_brush) - 2.0).abs() < 1e-3, "{filter:?}: 20/20 + 40/40 = 2.0, got {}", g.path_diameters(&phase_brush));
            let last = dabs.last().unwrap();
            let expected_phase = 1.0 + (last.center.x - 40.0) / 40.0;
            assert!((last.contact[2] - expected_phase).abs() < 1e-3, "{filter:?}: contact[2]={} expected={expected_phase}", last.contact[2]);
            let expected_flow = 1.0 - 0.5 * (expected_phase / 4.0).clamp(0.0, 1.0);
            assert!((last.flow - expected_flow).abs() < 2e-3, "{filter:?}: StrokeDiameters flow={} expected={expected_flow}", last.flow);
            let expected_deposit = (-0.5 * expected_phase).exp();
            assert!((last.material[2] - expected_deposit).abs() < 2e-3, "{filter:?}: paint_left={} expected={expected_deposit}", last.material[2]);
            assert!((last.live.size_scale - 2.0).abs() < 1e-5, "{filter:?}: size_scale=40/20=2.0");
            assert_eq!(dabs[0].live.size_scale, 1.0, "{filter:?}: unchanged Down pose keeps exact 1.0");
        }

        let mut ord = layer_core::BrushSnapshot {
            tip: layer_core::BrushTip::Mask(layer_core::AssetId::from("test:mask")),
            diameter: 20.0,
            spacing: 0.25,
            flow: 0.2,
            opacity: 1.0,
            stamp_opacity: 1.0,
            mappings: std::sync::Arc::from([]),
            ..Default::default()
        };
        ord.stabilization.filter = layer_core::InputFilter::Ordered;
        ord.stabilization.strength = 0.0;
        let down = StrokeInk::from_brush(&ord);
        let pts = [
            crate::test_support::point(20.0, 40.0, 1.0, 0),
            crate::test_support::point(60.0, 40.0, 1.0, 20_000),
        ];
        let changes = [(0, down), (1, StrokeInk { diameter: 40.0, flow: 0.8, ..down })];
        let mut g = DabGenerator::new(RgbSpace::Srgb);
        g.reset_for_stroke(StrokeId(621), &ord);
        let mut dabs = Vec::new();
        g.append_points_with_ink_checked(&pts, 0, &changes, &[], &ord, true, &mut dabs, |_, _| true);
        g.finish(&ord, &mut dabs);
        let ga = f64::from(layer_core::spacing_step_raw_px(0.25, false, 20.0, false, 1.0, 1.0));
        let gb = f64::from(layer_core::spacing_step_raw_px(0.25, false, 40.0, false, 1.0, 1.0));
        let expected_u = spacing_invert(ga, gb, 40.0, 1.0) as f32;
        assert!((dabs[1].center.x - (20.0 + expected_u)).abs() < 1e-3, "ordered first center {}", dabs[1].center.x);
        let expected_d = 20.0 + 20.0 * (expected_u / 40.0);
        assert!((dabs[1].radii[0] * 2.0 - expected_d).abs() < 1e-3);
        assert!((dabs[1].live.size_scale - expected_d / 20.0).abs() < 1e-5);

        let mut child = ord.clone();
        child.flow = 0.5;
        let mut clamped_ord = ord.clone();
        clamped_ord.diameter = 10.0;
        clamped_ord.second_brush = Some(layer_core::BrushSecond {
            brush: Box::new(child.clone()),
            join: layer_core::SecondBrushJoin::Normal,
            strength: 1.0,
            size_ratio: 0.5,
            size_offset: -10.0,
            main_size: Some(10.0),
            main_flow: None,
        });
        let cpts = [
            crate::test_support::point(20.0, 40.0, 1.0, 0),
            crate::test_support::point(40.0, 40.0, 1.0, 10_000),
            crate::test_support::point(80.0, 40.0, 1.0, 20_000),
        ];
        let cdown = StrokeInk::from_brush(&clamped_ord);
        let cchanges = [
            (0, StrokeInk { diameter: 10.0, ..cdown }),
            (1, StrokeInk { diameter: 20.0, ..cdown }),
            (2, StrokeInk { diameter: 30.0, ..cdown }),
        ];
        let mut gco = DabGenerator::new(RgbSpace::Srgb);
        gco.reset_for_stroke(StrokeId(622), &clamped_ord);
        let mut cdabs = Vec::new();
        gco.append_points_with_ink_checked(&cpts, 0, &cchanges, &[], &clamped_ord, true, &mut cdabs, |_, _| true);
        gco.finish(&clamped_ord, &mut cdabs);
        gco.drain_second(&mut cdabs);
        let sec: Vec<_> = cdabs.iter().copied().filter(|d| d.is_second_tip()).collect();
        assert!(sec.iter().all(|d| !d.live.run_start), "ordered clamped child never restarts");
        assert!((sec[0].radii[0] * 2.0 - 0.01).abs() < 1e-4);
        assert!(sec.last().unwrap().radii[0] * 2.0 > 4.0);
        assert!((sec.last().unwrap().live.size_scale - (sec.last().unwrap().radii[0] * 2.0) / 0.01).abs() < 1.0);

        let mut ord_taper = ord.clone();
        ord_taper.shape.amplitude_law = layer_core::AmplitudeLaw::OneSided;
        ord_taper.options = Some(std::sync::Arc::new(layer_core::BrushOptions {
            taper_clock: Some(layer_core::TaperClock::Classic),
            pen_taper: Some([0.2, 0.2, 0.8, 0.0, 0.0]),
            ..Default::default()
        }));
        let tpts: Vec<_> = (0..=10u32).map(|i| crate::test_support::point(20.0 + i as f32 * 10.0, 40.0, 1.0, i * 8_000)).collect();
        let tdown = StrokeInk::from_brush(&ord_taper);
        let tchanges = [(0, tdown), (4, StrokeInk { diameter: 40.0, ..tdown }), (8, tdown)];
        let mut g_whole = DabGenerator::new(RgbSpace::Srgb);
        g_whole.reset_for_stroke(StrokeId(623), &ord_taper);
        let mut whole = Vec::new();
        g_whole.append_points_with_ink_checked(&tpts, 0, &tchanges, &[], &ord_taper, true, &mut whole, |_, _| true);
        g_whole.finish(&ord_taper, &mut whole);
        let mut g_step = DabGenerator::new(RgbSpace::Srgb);
        g_step.reset_for_stroke(StrokeId(623), &ord_taper);
        let mut stepped = Vec::new();
        for (i, &p) in tpts.iter().enumerate() {
            g_step.advance_ink(i, &tchanges, &ord_taper);
            g_step.append_committed(p, &ord_taper, &mut stepped);
        }
        g_step.finish(&ord_taper, &mut stepped);
        assert_eq!(whole, stepped, "ordered taper rewalk matches single-batch and incremental");
        assert_eq!(whole.last().unwrap().live.size_scale, 1.0, "returning to Down diameter restores exact size_scale 1.0");
    }

    #[test]
    fn clamped_child_first_ramp_and_segment_dab_limit_keep_exact_spacing() {
        let mut child = layer_core::BrushSnapshot {
            tip: layer_core::BrushTip::AnalyticEllipse,
            diameter: 20.0,
            spacing: 0.25,
            flow: 0.5,
            opacity: 1.0,
            stamp_opacity: 1.0,
            mappings: std::sync::Arc::from([]),
            ..Default::default()
        };
        child.stabilization.strength = 0.0;
        let mut pair = child.clone();
        pair.diameter = 10.0;
        pair.second_brush = Some(layer_core::BrushSecond {
            brush: Box::new(child.clone()),
            join: layer_core::SecondBrushJoin::Normal,
            strength: 1.0,
            size_ratio: 0.5,
            size_offset: -10.0,
            main_size: Some(10.0),
            main_flow: None,
        });
        let down = StrokeInk::from_brush(&pair);
        let run_child = |brush: &BrushSnapshot, pts: &[StrokePoint], changes: &[(u32, StrokeInk)]| -> Vec<Dab> {
            let mut g = DabGenerator::new(RgbSpace::Srgb);
            g.reset_for_stroke(StrokeId(630), brush);
            let mut out = Vec::new();
            g.append_points_with_ink_checked(pts, 0, changes, &[], brush, true, &mut out, |_, _| true);
            g.finish(brush, &mut out);
            g.drain_second(&mut out);
            out.into_iter().filter(|d| d.is_second_tip()).collect()
        };
        let one_seg = run_child(
            &pair,
            &[crate::test_support::point(20.0, 40.0, 1.0, 0), crate::test_support::point(60.0, 40.0, 1.0, 20_000)],
            &[(0, down), (1, StrokeInk { diameter: 30.0, ..down })],
        );
        let with_mid = run_child(
            &pair,
            &[
                crate::test_support::point(20.0, 40.0, 1.0, 0),
                crate::test_support::point(40.0, 40.0, 1.0, 10_000),
                crate::test_support::point(60.0, 40.0, 1.0, 20_000),
            ],
            &[(0, down), (1, StrokeInk { diameter: 20.0, ..down }), (2, StrokeInk { diameter: 30.0, ..down })],
        );
        assert_eq!(one_seg.len(), 122, "single segment clamped child prints");
        assert_eq!(with_mid.len(), 122, "midpoint clamped child prints");

        let mut capped_child = child.clone();
        capped_child.bounds.minimum_size = 6.0;
        capped_child.options = Some(std::sync::Arc::new(layer_core::BrushOptions { spacing_caps_size: true, ..Default::default() }));
        let mut pair_cap = pair.clone();
        pair_cap.second_brush = Some(layer_core::BrushSecond {
            brush: Box::new(capped_child),
            join: layer_core::SecondBrushJoin::Normal,
            strength: 1.0,
            size_ratio: 0.5,
            size_offset: -4.0,
            main_size: Some(10.0),
            main_flow: None,
        });
        let cdown = StrokeInk::from_brush(&pair_cap);
        let cap_one = run_child(
            &pair_cap,
            &[crate::test_support::point(20.0, 40.0, 1.0, 0), crate::test_support::point(60.0, 40.0, 1.0, 20_000)],
            &[(0, cdown), (1, StrokeInk { diameter: 30.0, ..cdown })],
        );
        let cap_mid = run_child(
            &pair_cap,
            &[
                crate::test_support::point(20.0, 40.0, 1.0, 0),
                crate::test_support::point(40.0, 40.0, 1.0, 10_000),
                crate::test_support::point(60.0, 40.0, 1.0, 20_000),
            ],
            &[(0, cdown), (1, StrokeInk { diameter: 20.0, ..cdown }), (2, StrokeInk { diameter: 30.0, ..cdown })],
        );
        assert_eq!(cap_one.len(), 24);
        assert_eq!(cap_mid.len(), 24);

        let mut limit_brush = layer_core::BrushSnapshot {
            tip: layer_core::BrushTip::AnalyticEllipse,
            diameter: 1.0,
            spacing: 0.125,
            flow: 1.0,
            opacity: 1.0,
            stamp_opacity: 1.0,
            mappings: std::sync::Arc::from([]),
            ..Default::default()
        };
        limit_brush.stabilization.strength = 0.0;
        let ldown = StrokeInk::from_brush(&limit_brush);
        let run_lim = |pts: &[StrokePoint], changes: &[(u32, StrokeInk)]| -> Vec<Dab> {
            let mut g = DabGenerator::new(RgbSpace::Srgb);
            g.reset_for_stroke(StrokeId(631), &limit_brush);
            let mut out = Vec::new();
            g.append_points_with_ink_checked(pts, 0, changes, &[], &limit_brush, true, &mut out, |_, _| true);
            g.finish(&limit_brush, &mut out);
            out
        };
        let past_cap = run_lim(
            &[
                crate::test_support::point(0.0, 20.0, 1.0, 0),
                crate::test_support::point(16_384.125, 20.0, 1.0, 10_000),
                crate::test_support::point(16_385.125, 20.0, 1.0, 20_000),
            ],
            &[(0, ldown), (1, StrokeInk { diameter: 1.5, ..ldown }), (2, StrokeInk { diameter: 1.5, ..ldown })],
        );
        let next_after = past_cap.iter().find(|d| d.center.x > 16_384.0 + 1e-4).expect("print after cap");
        assert!((next_after.center.x - 16_384.25).abs() < 1e-3, "got {}", next_after.center.x);

        let exact_end = run_lim(
            &[
                crate::test_support::point(0.0, 20.0, 1.0, 0),
                crate::test_support::point(16_384.25, 20.0, 1.0, 10_000),
                crate::test_support::point(16_385.25, 20.0, 1.0, 20_000),
            ],
            &[(0, ldown), (1, StrokeInk { diameter: 1.5, ..ldown }), (2, StrokeInk { diameter: 1.5, ..ldown })],
        );
        let next_exact = exact_end.iter().find(|d| d.center.x > 16_384.0 + 1e-4).expect("print at exact cap endpoint");
        assert!((next_exact.center.x - 16_384.25).abs() < 1e-3, "exact endpoint got {}", next_exact.center.x);
    }

    #[test]
    fn ordered_timed_taper_phase_never_falls_under_live_size_jump() {
        let mut brush = layer_core::BrushSnapshot {
            tip: layer_core::BrushTip::AnalyticEllipse,
            diameter: 2.0,
            spacing: 0.12,
            flow: 0.6,
            opacity: 1.0,
            stamp_opacity: 1.0,
            options: Some(std::sync::Arc::new(layer_core::BrushOptions {
                taper_clock: Some(layer_core::TaperClock::Timed),
                pen_taper: Some([0.8, 0.2, 0.8, 0.0, 0.0]),
                ..Default::default()
            })),
            mappings: std::sync::Arc::from([layer_core::BrushMapping {
                sensor: BrushSensor::StrokeDiameters,
                target: BrushTarget::Flow,
                combine: layer_core::BrushCombine::Multiply,
                input_min: 0.0,
                input_max: 8.0,
                output_scale: -0.8,
                output_bias: 1.0,
                curve: layer_core::BrushCurve::LINEAR,
                rule: None,
            }]),
            ..Default::default()
        };
        brush.stabilization.filter = layer_core::InputFilter::Ordered;
        brush.stabilization.strength = 0.0;
        let down = StrokeInk::from_brush(&brush);
        let pts = [
            crate::test_support::point(20.0, 40.0, 1.0, 0),
            crate::test_support::point(60.0, 40.0, 1.0, 10_000),
            crate::test_support::point(65.0, 40.0, 1.0, 20_000),
            crate::test_support::point(130.0, 40.0, 1.0, 30_000),
        ];
        let big = StrokeInk { diameter: 20.0, ..down };
        let changes = [(0, down), (1, big), (2, big), (3, big)];
        let mut g = DabGenerator::new(RgbSpace::Srgb);
        g.reset_for_stroke_with_context(StrokeId(640), &brush, layer_core::OrderedStrokeContext::for_view(true, 1.0, 1.0));
        let mut dabs = Vec::new();
        g.append_points_with_ink_checked(&pts, 0, &changes, &[], &brush, true, &mut dabs, |_, _| true);
        g.finish(&brush, &mut dabs);
        assert!(dabs.len() > 10);
        for (idx, w) in dabs.windows(2).enumerate() {
            assert!(
                w[1].contact[2] >= w[0].contact[2],
                "phase fell at print {idx} -> {}: {} -> {} (x {} -> {})",
                idx + 1, w[0].contact[2], w[1].contact[2], w[0].center.x, w[1].center.x
            );
            assert!(
                w[1].flow <= w[0].flow + 1e-6,
                "flow rose at print {idx} -> {}: {} -> {} (x {} -> {})",
                idx + 1, w[0].flow, w[1].flow, w[0].center.x, w[1].center.x
            );
        }
    }

    #[test]
    fn all_stamp_presets_straight_and_curved_match_main_hashes_bit_for_bit() {
        use layer_core::DefaultBrushPreset as P;
        const MAIN_HASHES: &[(P, u64, u64)] = &[
            (P::SoftEraser, 0x195bd290456f6e02, 0x05408e264f6a27a3),
            (P::Paintbrush, 0xf36bec6c7dd4020a, 0x13678df0028ac31f),
            (P::Airbrush, 0x412e2d6d3e5fecf0, 0x5b708cef4081fda6),
            (P::Marker, 0xb8e795c0a9b0c77a, 0xb14df0812ed9e28c),
            (P::Spray, 0x8c7bcadbf209b835, 0x4c333ee034df2628),
            (P::DualTexture, 0x8dc951f81b93420e, 0x4d3acb8b79d933ca),
            (P::WetRound, 0xa6c6ba6ea7d7b358, 0xba34d9a02b3fdcc7),
            (P::MultiplyGlaze, 0xec7b4828dd07dd96, 0x5859a58d893b3eed),
            (P::OpaqueGouache, 0x81384280298a7915, 0xad38b89fc3ed7152),
            (P::LoadedOil, 0x2708ad6a0719ba95, 0xe39437e02890d816),
            (P::PaletteKnife, 0x1d7dc0a977055aef, 0x3cf71ac57b4de6c9),
            (P::BristlePaintbrush, 0xf34a02ea886a2e87, 0x30c91ed4dd276133),
            (P::WetBlender, 0x3244221a3d668aed, 0x174aa0e4f8988bb5),
            (P::ColorMixer, 0xc1d97d5d9b2b710d, 0x62eb364d11ca2633),
            (P::MixingBrush, 0xc995ca5d417becf7, 0xf4b49f3f167c0701),
            (P::FlyingWhite, 0xf8cadab9c6b3ad96, 0x706c22f48bed04fc),
            (P::Sketcher, 0x001f70cdb546d05c, 0x33f62738d476982f),
            (P::Chisel, 0xac8a5add11967d18, 0x3c1da9a7d0270d03),
            (P::BulletTip, 0xe8048aebc7cb9269, 0x2896c84187a9943d),
            (P::BrushNib, 0xf895811700b1e94c, 0x81f8f1c2cbd82e9d),
            (P::PaintMarker, 0x80bd246108f84a90, 0xa182eb046143da7e),
            (P::Smoky, 0x28447e7a7666f8b5, 0x5be26e4264dee816),
            (P::PowderPastel, 0x04cb0436aac9c9ba, 0xa31791d738cf3edf),
            (P::OilStick, 0x891690694c6aec78, 0xaaa752e7785be57d),
            (P::Scumble, 0x254855559b5b617a, 0xed4fa135ae241ed5),
            (P::Bright, 0xf3908198d5cf3c16, 0x32bad8dde413f4b1),
            (P::SprayCan, 0x074256f3057fd340, 0xcbb8f7f202e8467f),
            (P::Spatter, 0x36ceff06c66db814, 0x8be644bec7b25ff9),
            (P::TexturedSmear, 0x8071bce2cf95723b, 0x96b2675273c2cb62),
            (P::CanvasSmear, 0x9d7877fe948dae9e, 0xda4aa16cdd61a8d2),
            (P::StreakySmear, 0xc5033616e40672c3, 0x140be5b89fb9cca6),
            (P::GouacheFlat, 0x72c1551b90c27087, 0x45141e7bfa6153fe),
            (P::AcrylicRound, 0x9a10260d2fe5e603, 0x509e8e00a410b1fa),
            (P::Scrub, 0x64fbc0b46c6bc79f, 0x894a89efcb95c8df),
            (P::Spotter, 0xc899939325bb9072, 0x8df98403f4c32261),
            (P::AllaPrima, 0xdbb4b72235cdeb3f, 0xe4e3fccbd467bad8),
            (P::HogFlat, 0x11efa7267abd08d3, 0x3bf4b565c90544c3),
            (P::Mongoose, 0xa34871b226894776, 0xab13adb86743e8b4),
            (P::PaintingKnife, 0x53ca97b2ebd16e01, 0x875ca5d72e4807a0),
            (P::InkSplash, 0x6a8c29124caaf25d, 0x01d11840d7edaada),
            (P::TeaGouacheWash, 0x07b50aeabccb76a5, 0xead8858df707c937),
            (P::CoffeeGouacheWash, 0xb2bafdd4de273ee5, 0x9f309e8bcc9ad2a8),
            (P::SoftLayeredGouache, 0xf1f4d01e04619e05, 0xf0c9cbba1550c897),
            (P::DoubleLoadedAcrylicFlat, 0x0fcc4768e1fb46fb, 0xdc669dd27ef00b97),
            (P::ScatteredGouache, 0x12df990af6b2a1a2, 0xd92b86c290472a8b),
            (P::AcrylicFan, 0x2bd6ffa47bcd76b2, 0x8a84831eae50dc92),
            (P::BristleDab, 0x8d8ba216fc6ce2a2, 0x362d8582bf0f50ee),
            (P::OilFineRound, 0x1fec52e1386ca0fe, 0xc2b9fc3aa59857ee),
            (P::OilGlaze, 0x146e7d08a0d6513a, 0x3345a742c2bc91f6),
            (P::HeavySplash, 0x0180af0dcc55160a, 0x6e5758271da1c98d),
            (P::FlicksFlecks, 0x029b9bb8f1c4a258, 0x55a0869555f660fa),
            (P::SeaSponge, 0xa1a83b96d4e1534d, 0xab8bea05055c52fc),
            (P::ToothbrushSpray, 0x81a5133af867252a, 0x46251678213c44ad),
            (P::MistyGrain, 0xffcc7a2e1c437b8a, 0x8b1b5e90be0db975),
            (P::PaintMarkerChisel, 0xfe6e95674445ff0e, 0x43462ee680c15b04),
            (P::SplitPickup, 0x2ffa4cbca93bb47b, 0xb5a14722cacdf2c1),
            (P::CharcoalDust, 0xb1f8df4571040671, 0xe95c2de03112071f),
            (P::PastelStipple, 0x52bc5a229982c28c, 0x02140257fe9c2176),
            (P::KneadedEraser, 0x1de14021f38780d4, 0xb6bab083aa62b632),
            (P::Scrape, 0x85426cdbd62415bd, 0x35955a698303b89a),
            (P::TornPaper, 0xfa429d58126894b0, 0x378a9d2610dacc58),
            (P::PaperTowel, 0x9840047d9f84a3b4, 0x504f1ebaacc6baf4),
            (P::Sumi, 0x06d0d0a89428d00d, 0x65f620c4a51f2f42),
            (P::WetSumi, 0x4e6fb4cdf34af073, 0x297283323bafd207),
            (P::SplitEdgeSumi, 0x3491fb79c22f8ff5, 0x8d5dc1a232131aec),
            (P::GrainySumi, 0x024fe8e06d463d28, 0x496a2ba8e5312793),
            (P::SplinterSumi, 0x6709259abb79edb9, 0x13d03da822ec5f85),
            (P::SplayedSumi, 0x08976f2c653ab569, 0xf1b61f034d93e6d9),
            (P::FadingWash, 0xfaba91172473f61c, 0x483d25f46e0b0f15),
            (P::SplitLiner, 0xb8667128bfb5b869, 0x70962be959d4b19c),
            (P::BandedInk, 0xe6b7093b44d27d75, 0xf21b16bb646cda20),
            (P::Halftone, 0x953ae2887edc30d7, 0x5944f801cbc383c1),
            (P::Flint, 0x69b83cc9a627f291, 0xfdcb4c10e20d0108),
            (P::CrumblingCharcoal, 0x97272993959d054d, 0x7bba8489bd3ed6f2),
            (P::Crosshatch, 0x4fd20015d61fa59e, 0xc6fd880d92289f65),
            (P::Hatching, 0xd21a83fcb09bc2ae, 0x3567a34660e51382),
            (P::PaintRoller, 0xe4d22d9b8430b2eb, 0x4feb2a99b8545583),
            (P::Mistley, 0x75b6543d60adcf61, 0x2a4df84ecdcf9ee8),
            (P::Inkpen, 0x705663da1905342f, 0x35a3c1a487114278),
            (P::BlackboardChalk, 0xd1e3b890d1b30119, 0xb0f722785c8e45d4),
            (P::FlakySpray, 0xe2b6d7d64e81b2aa, 0x9f2145f41d4aadd9),
            (P::PavementChalk, 0xa4d8b4ea4b149219, 0xb3a5f595b6907834),
            (P::ParallelLines, 0x624af0aebe5e321b, 0x488c7359653e68c2),
            (P::Worstead, 0x3ce7a43e5392b59f, 0x8980818a917c09a4),
            (P::Leafield, 0x2aceaacab80a4fca, 0xd1a0a16c92da928a),
            (P::Rake, 0xe4012addb8e40ebc, 0x54e2c4c12749e733),
            (P::BroadCharcoal, 0x214d907e05b0ba10, 0x0abf0e149d1982e2),
            (P::PorousGouache, 0x94826b8b7dfa2cac, 0xaf4dc2c7640eddf7),
            (P::GranulatingWash, 0xe83e92c54acf4f2f, 0x60028a4a08973f43),
            (P::DraggedCharcoal, 0x74c3db218b5da502, 0x4a8d166b38f512a1),
            (P::CurlingSmoke, 0xf012bd48c237d4ac, 0x079852f25bfd2200),
            (P::WaterMarker, 0x2984ad6ad3bb95fc, 0x26174b445ed1b7a1),
            (P::DryScript, 0xdf2ff86686afd940, 0x80b84f9328cfa7c0),
            (P::WornHalftone, 0x0bc8ea9e0a49bb16, 0xf9c35ef2c52efeb6),
            (P::DryFlat, 0xfc94ec1db3b73ea6, 0xc9b8aee514a13352),
            (P::CharcoalVeil, 0x441214d5c84c12ff, 0x6b41146b8f7f4c12),
        ];
        let hash_dabs = |dabs: &[Dab]| -> u64 {
            let mut h = 0xcbf2_9ce4_8422_2325u64;
            let mut mix = |w: u32| { h ^= u64::from(w); h = h.wrapping_mul(0x0000_0100_0000_01b3); };
            mix(dabs.len() as u32);
            for d in dabs {
                assert_eq!(d.live, layer_render::DabLive::default());
                for f in [
                    d.center.x, d.center.y, d.radii[0], d.radii[1], d.rotation[0], d.rotation[1],
                    d.motion[0], d.motion[1], d.color_rgba_linear[0], d.color_rgba_linear[1],
                    d.color_rgba_linear[2], d.color_rgba_linear[3], d.flow, d.hardness,
                    d.texture_sign[0], d.texture_sign[1], d.material[0], d.material[1], d.material[2],
                    d.material[3], d.previous[0], d.previous[1], d.previous[2], d.previous[3],
                    d.contact[0], d.contact[1], d.contact[2], d.contact[3],
                    d.previous_contact[0], d.previous_contact[1], d.previous_contact[2], d.previous_contact[3],
                    d.dilution,
                ] {
                    mix(f.to_bits());
                }
            }
            h
        };
        let straight: Vec<_> = (0..8u32).map(|i| crate::test_support::point(40.0 + i as f32 * 12.0, 60.0, 0.75, i * 8_000)).collect();
        let curved: Vec<_> = (0..12u32).map(|i| {
            let t = i as f32 / 11.0;
            crate::test_support::point(40.0 + i as f32 * 11.0, 60.0 + (t * std::f32::consts::TAU).sin() * 28.0, 0.35 + 0.55 * (t * std::f32::consts::PI).sin(), i * 8_000)
        }).collect();
        let run = |preset: P, pts: &[StrokePoint]| {
            let brush = layer_core::default_brush(preset);
            let mut stroke = layer_core::Stroke::new(
                StrokeId(570),
                layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
                layer_core::StrokeTool::Brush,
                brush,
                pts.to_vec(),
            ).unwrap();
            stroke.pen_up = true;
            let mut out = Vec::new();
            DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut out);
            out
        };
        let stamps: Vec<P> = P::ALL.iter().copied().filter(|&p| layer_core::default_brush(p).is_stamp()).collect();
        assert_eq!(stamps.len(), MAIN_HASHES.len());
        for (&preset, &(expected_preset, want_straight, want_curved)) in stamps.iter().zip(MAIN_HASHES) {
            assert_eq!(preset, expected_preset);
            let s = run(preset, &straight);
            let c = run(preset, &curved);
            assert_eq!(hash_dabs(&s), want_straight, "{preset:?} straight mismatch");
            assert_eq!(hash_dabs(&c), want_curved, "{preset:?} curved mismatch");
        }
    }

    #[test]
    fn timed_schedule_returns_empty_rect_on_silent_tick_and_preserves_moving_gap_and_phase() {
        let mut brush = layer_core::BrushSnapshot {
            tip: layer_core::BrushTip::AnalyticEllipse,
            diameter: 20.0,
            spacing: 0.5,
            flow: 1.0,
            opacity: 1.0,
            stamp_opacity: 1.0,
            path: layer_core::BrushPath { continuous_rate_hz: 100.0, ..Default::default() },
            mappings: std::sync::Arc::from([]),
            ..Default::default()
        };
        brush.stabilization.strength = 0.0;
        let down = StrokeInk::from_brush(&brush);
        let big = StrokeInk { diameter: 40.0, ..down };
        let silent = StrokeInk { diameter: 40.0, flow: 0.0, ..down };

        let mut g = DabGenerator::new(RgbSpace::Srgb);
        g.reset_for_stroke(StrokeId(650), &brush);
        let sched: Arc<[layer_core::TimedInkChange]> = Arc::from([
            layer_core::TimedInkChange { rest_sample: 1, point_count: 2, silence_micros: 110_000, ordinal: 0, elapsed_micros: 10_000, second: false, ink: silent },
            layer_core::TimedInkChange { rest_sample: 1, point_count: 2, silence_micros: 120_000, ordinal: 1, elapsed_micros: 20_000, second: false, ink: big },
        ]);
        g.set_timed_schedule(Some(sched));
        let mut out = Vec::new();
        g.append_committed(crate::test_support::point(20.0, 40.0, 1.0, 0), &brush, &mut out);
        g.append_committed(crate::test_support::point(35.0, 40.0, 1.0, 10_000), &brush, &mut out);
        assert_eq!(g.append_rest(100_000, &brush, &mut out), None, "no tick due at 100 ms");
        assert_eq!(g.append_rest(110_000, &brush, &mut out), Some(Rect::EMPTY), "silent tick returns Some(Rect::EMPTY)");
        let before_tick1 = out.len();
        assert!(g.append_rest(120_000, &brush, &mut out).is_some());
        assert_eq!(out.len(), before_tick1 + 1);
        assert!(out.last().unwrap().live.run_start && (out.last().unwrap().live.size_scale - 2.0).abs() < 1e-4);

        let before_resume = out.len();
        g.advance_ink(2, &[(1, down), (2, big)], &brush);
        g.append_committed(crate::test_support::point(95.0, 40.0, 1.0, 150_000), &brush, &mut out);
        let resumed_first = out[before_resume];

        let mut no_spray = brush.clone();
        no_spray.path.continuous_rate_hz = 0.0;
        let mut ref_g = DabGenerator::new(RgbSpace::Srgb);
        ref_g.reset_for_stroke(StrokeId(650), &no_spray);
        let mut ref_out = Vec::new();
        ref_g.append_committed(crate::test_support::point(20.0, 40.0, 1.0, 0), &no_spray, &mut ref_out);
        ref_g.append_committed(crate::test_support::point(35.0, 40.0, 1.0, 10_000), &no_spray, &mut ref_out);
        ref_g.apply_timed_ink(big, &no_spray);
        let ref_before = ref_out.len();
        ref_g.advance_ink(2, &[(1, down), (2, big)], &no_spray);
        ref_g.append_committed(crate::test_support::point(95.0, 40.0, 1.0, 150_000), &no_spray, &mut ref_out);
        let ref_first = ref_out[ref_before];
        assert_eq!(resumed_first.center, ref_first.center, "timed prints leave moving gap untouched");
        assert_eq!(resumed_first.contact[2].to_bits(), ref_first.contact[2].to_bits(), "timed prints earn no grain phase");
    }

    #[test]
    fn timed_schedule_extends_in_place_once_for_both_tips_and_skips_untimed_counter() {
        let mut untimed = layer_core::BrushSnapshot { diameter: 20.0, spacing: 0.25, ..Default::default() };
        untimed.stabilization.strength = 0.0;
        let mut gu = DabGenerator::new(RgbSpace::Srgb);
        gu.reset_for_stroke(StrokeId(1), &untimed);
        let mut uout = Vec::new();
        gu.append_committed(crate::test_support::point(20.0, 20.0, 1.0, 0), &untimed, &mut uout);
        gu.append_committed(crate::test_support::point(40.0, 20.0, 1.0, 10_000), &untimed, &mut uout);
        assert_eq!(gu.spray_sample, 0, "untimed tool leaves spray_sample untouched");

        let mut child = layer_core::BrushSnapshot {
            tip: layer_core::BrushTip::AnalyticEllipse, diameter: 10.0, spacing: 0.25, flow: 1.0, opacity: 1.0, stamp_opacity: 1.0,
            path: layer_core::BrushPath { continuous_rate_hz: 50.0, ..Default::default() }, mappings: Arc::from([]), ..Default::default()
        };
        child.stabilization.strength = 0.0;
        let mut brush = layer_core::BrushSnapshot {
            tip: layer_core::BrushTip::AnalyticEllipse, diameter: 20.0, spacing: 0.25, flow: 1.0, opacity: 1.0, stamp_opacity: 1.0,
            path: layer_core::BrushPath { continuous_rate_hz: 100.0, ..Default::default() }, mappings: Arc::from([]),
            second_brush: Some(layer_core::BrushSecond {
                brush: Box::new(child), join: layer_core::SecondBrushJoin::Normal, strength: 1.0,
                size_ratio: 0.5, size_offset: 0.0, main_size: Some(20.0), main_flow: Some(1.0),
            }),
            ..Default::default()
        };
        brush.stabilization.strength = 0.0;
        let down = StrokeInk::from_brush(&brush);
        let mut g = DabGenerator::new(RgbSpace::Srgb);
        g.reset_for_stroke(StrokeId(2), &brush);
        let mut collected = Vec::new();
        let mut reallocs = 0usize;
        let mut prev_ptr = std::ptr::null();
        for i in 0..1_000u32 {
            collected.push(layer_core::TimedInkChange {
                rest_sample: 0, point_count: 1, silence_micros: 100_000 + (i + 1) * 10_000, ordinal: i,
                elapsed_micros: (i + 1) * 10_000, second: i % 2 == 1,
                ink: StrokeInk { diameter: 20.0 + (i % 50) as f32, ..down },
            });
            let ptr = collected.as_ptr();
            if ptr != prev_ptr { reallocs += 1; prev_ptr = ptr; }
        }
        let shared: Arc<[layer_core::TimedInkChange]> = Arc::from(collected);
        g.set_timed_schedule(Some(Arc::clone(&shared)));
        assert_eq!(g.timed_entries.as_deref().map(<[_]>::len), Some(1_000));
        assert!(Arc::ptr_eq(g.timed_entries.as_ref().unwrap(), &shared));
        assert!(reallocs <= 16, "1,000 single additions use amortized Vec growth without per-addition copy, got {reallocs}");
        assert!(g.second.as_ref().unwrap().generator.timed_entries.is_none(), "child holds only a cursor, not a copied schedule");
    }

    #[test]
    fn swept_dry_and_eraser_rest_ink_changes_finish_incoming_and_resume_at_new_ink() {
        use layer_core::{DefaultBrushPreset, SourceTarget, StrokeTool};
        let target = SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1));
        let red = [0.95, 0.08, 0.08, 1.0];
        let blue = [0.08, 0.12, 0.95, 1.0];
        let pt = |x: f32, p: f32, ms: u32| StrokePoint {
            position: Point { x, y: 80.0 },
            pressure: p,
            tilt: [0.0, 0.0],
            twist: 0.0,
            elapsed_micros: ms * 1_000,
        };
        let make_brush = |preset: DefaultBrushPreset, with_pressure: bool, with_taper: bool| {
            let mut b = layer_core::default_brush(preset);
            b.diameter = 120.0;
            b.flow = 1.0;
            b.color_rgba_linear = red;
            b.stabilization.strength = 0.0;
            if !with_pressure { b.mappings = Arc::from([]); }
            if with_taper {
                b.taper.mode = layer_core::TaperMode::Fixed;
                b.taper.fixed_widths = [0.5, 0.5];
            }
            b
        };
        let crosses_220 = |d: &Dab| {
            let x0 = d.center.x - d.motion[0];
            let x1 = d.center.x;
            x0.min(x1) <= 220.0 && x0.max(x1) >= 220.0
        };
        let run = |brush: &BrushSnapshot, tool: StrokeTool, pts: Vec<StrokePoint>, changes: Option<Vec<(u32, StrokeInk)>>| {
            let stroke = Stroke::new_with_ink(
                StrokeId(70), target, tool, brush.clone(), pts, changes.map(Arc::from),
            ).unwrap();
            let mut dabs = Vec::new();
            DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
            dabs
        };

        for (preset, tool) in [
            (DefaultBrushPreset::GPen, StrokeTool::Brush),
            (DefaultBrushPreset::HardEraser, StrokeTool::Eraser),
            (DefaultBrushPreset::Pencil, StrokeTool::Brush),
            (DefaultBrushPreset::CloneStamp, StrokeTool::Brush),
            (DefaultBrushPreset::HealingBrush, StrokeTool::Brush),
            (DefaultBrushPreset::SpotHealingBrush, StrokeTool::Brush),
        ] {
            let brush = make_brush(preset, false, false);
            let down = StrokeInk::from_brush(&brush);
            let narrow = StrokeInk { diameter: 12.0, ..down };
            let zero = StrokeInk { flow: 0.0, ..down };
            let to_blue = StrokeInk { color: blue, ..down };
            let plain_ref = run(&brush, tool, vec![pt(80.0, 1.0, 0), pt(300.0, 1.0, 50), pt(350.0, 0.0, 100)], None);
            let full_r = plain_ref.iter().find(|d| d.motion[0] > 0.0).unwrap().radii[0];
            let narrow_r = full_r * (12.0 / 120.0);

            for held in [false, true] {
                let mut pts = vec![pt(80.0, 1.0, 0), pt(90.0, 1.0, 50)];
                let mut t = 100u32;
                if held {
                    for _ in 0..3 { pts.push(pt(90.0, 1.0, t)); t += 50; }
                }
                let change_idx = pts.len() as u32;
                pts.push(pt(90.0, 1.0, t));
                pts.push(pt(300.0, 1.0, t + 50));
                pts.push(pt(350.0, 0.0, t + 100));

                let d_size = run(&brush, tool, pts.clone(), Some(vec![(change_idx - 1, down), (change_idx, narrow)]));
                let at_90: Vec<&Dab> = d_size.iter().filter(|d| (d.center.x - 90.0).abs() < 1e-3 && d.motion[0] > 0.0).collect();
                assert!(!at_90.is_empty() && at_90.iter().all(|d| (d.radii[0] - full_r).abs() < 0.5),
                    "{preset:?} held={held}: old width complete at x=90 (want {full_r}): {at_90:?}");
                let at_220: Vec<&Dab> = d_size.iter().filter(|d| crosses_220(d)).collect();
                assert!(!at_220.is_empty(), "{preset:?} held={held}: stroke crosses x=220");
                assert!(at_220.iter().all(|d| d.radii[0] <= narrow_r + 0.5 && d.previous[0] <= narrow_r + 0.5),
                    "{preset:?} held={held}: nothing outside new width {narrow_r} at x=220: {at_220:?}");
                if has_completions(&brush) {
                    assert_eq!(d_size.iter().filter(|d| (d.center.x - 90.0).abs() < 1e-3 && d.motion == [0.0, 0.0]).count(), 0,
                        "{preset:?} held={held}: resize at rest adds no duplicate Pencil caps at x=90");
                }

                let d_zero = run(&brush, tool, pts.clone(), Some(vec![(change_idx - 1, down), (change_idx, zero)]));
                assert!(d_zero.iter().any(|d| (d.center.x - 90.0).abs() < 1e-3 && (d.radii[0] - full_r).abs() < 0.5),
                    "{preset:?} held={held}: Strength->0 keeps incoming mark up to x=90: {d_zero:?}");
                assert!(d_zero.iter().all(|d| d.center.x <= 90.0 + 1e-3),
                    "{preset:?} held={held}: Strength->0 emits nothing past x=90: {d_zero:?}");

                if tool == StrokeTool::Brush && brush.follows_live_color() {
                    let d_col = run(&brush, tool, pts.clone(), Some(vec![(change_idx - 1, down), (change_idx, to_blue)]));
                    let inc_col: Vec<&Dab> = d_col.iter().filter(|d| d.center.x <= 90.0 + 1e-3).collect();
                    let dep_col: Vec<&Dab> = d_col.iter().filter(|d| crosses_220(d)).collect();
                    assert!(!inc_col.is_empty() && inc_col.iter().all(|d| d.color_rgba_linear[0] > 0.7 && d.color_rgba_linear[2] < 0.2),
                        "{preset:?} held={held}: incoming stays red");
                    assert!(!dep_col.is_empty() && dep_col.iter().all(|d| d.color_rgba_linear[2] > 0.7 && d.color_rgba_linear[0] < 0.2),
                        "{preset:?} held={held}: departing turns blue");
                }

                let ret_changes = vec![(0, down), (1, narrow), (change_idx - 1, narrow), (change_idx, down)];
                let d_ret = run(&brush, tool, pts.clone(), Some(ret_changes));
                let ret_220: Vec<&Dab> = d_ret.iter().filter(|d| crosses_220(d)).collect();
                assert!(!ret_220.is_empty() && ret_220.iter().all(|d| (d.radii[0] - full_r).abs() < 0.5 && (d.previous[0] - full_r).abs() < 0.5),
                    "{preset:?} held={held}: return to pen-down width at rest resumes full width {full_r}: {ret_220:?}");

                let mut lift_pts = vec![pt(80.0, 1.0, 0), pt(90.0, 1.0, 50)];
                let mut lt = 100u32;
                if held {
                    for _ in 0..3 { lift_pts.push(pt(90.0, 1.0, lt)); lt += 50; }
                }
                let lift_idx = lift_pts.len() as u32;
                lift_pts.push(pt(90.0, 0.0, lt));
                for lift_ink in [narrow, zero] {
                    let d_lift = run(&brush, tool, lift_pts.clone(), Some(vec![(lift_idx - 1, down), (lift_idx, lift_ink)]));
                    assert!(d_lift.iter().any(|d| (d.center.x - 90.0).abs() < 1e-3 && (d.radii[0] - full_r).abs() < 0.5),
                        "{preset:?} held={held}: change only at lift finishes incoming 80->90 at old width {full_r}");
                }
            }

            let taper_b = make_brush(preset, false, true);
            let t_down = StrokeInk::from_brush(&taper_b);
            let t_narrow = StrokeInk { diameter: 12.0, ..t_down };
            let t_pts = vec![pt(80.0, 1.0, 0), pt(90.0, 1.0, 50), pt(90.0, 1.0, 100), pt(300.0, 1.0, 150), pt(350.0, 0.0, 200)];
            let d_taper = run(&taper_b, tool, t_pts, Some(vec![(1, t_down), (2, t_narrow)]));
            let t_220: Vec<&Dab> = d_taper.iter().filter(|d| crosses_220(d)).collect();
            assert!(!t_220.is_empty() && t_220.iter().all(|d| d.radii[0] <= narrow_r + 0.5 && d.previous[0] <= narrow_r + 0.5),
                "{preset:?} taper: departing span stays within new width {narrow_r}: {t_220:?}");

            let mut map_b = make_brush(preset, false, false);
            map_b.mappings = Arc::from([layer_core::BrushMapping::pressure_size()]);
            let m_down = StrokeInk::from_brush(&map_b);
            let m_narrow = StrokeInk { diameter: 12.0, ..m_down };
            let m_pts = vec![pt(80.0, 0.5, 0), pt(90.0, 0.5, 50), pt(90.0, 0.5, 100), pt(300.0, 0.5, 150), pt(350.0, 0.0, 200)];
            let d_map_plain = run(&map_b, tool, m_pts.clone(), None);
            let d_map = run(&map_b, tool, m_pts, Some(vec![(1, m_down), (2, m_narrow)]));
            let old_r = d_map_plain.iter().find(|d| (d.center.x - 90.0).abs() < 1e-3 || d.center.x > 80.0).unwrap().radii[0];
            let new_r = old_r * (12.0 / 120.0);
            assert!(d_map.iter().any(|d| (d.center.x - 90.0).abs() < 1e-3 && (d.radii[0] - old_r).abs() < 1.0),
                "{preset:?} mapped: incoming keeps old mapped width");
            let m_220: Vec<&Dab> = d_map.iter().filter(|d| crosses_220(d)).collect();
            assert!(!m_220.is_empty() && m_220.iter().all(|d| d.radii[0] <= new_r + 0.5 && d.previous[0] <= new_r + 0.5),
                "{preset:?} mapped: departing uses new mapped width {new_r}: {m_220:?}");

            let steady_pts = vec![pt(80.0, 1.0, 0), pt(120.0, 1.0, 50), pt(200.0, 1.0, 100), pt(300.0, 1.0, 150), pt(350.0, 0.0, 200)];
            assert_eq!(
                run(&brush, tool, steady_pts.clone(), None),
                run(&brush, tool, steady_pts.clone(), Some(vec![])),
                "{preset:?}: unchanged stroke keeps identical dabs",
            );
            let d_move = run(&brush, tool, steady_pts, Some(vec![(1, down), (2, narrow)]));
            let at_200 = d_move.iter().find(|d| (d.center.x - 200.0).abs() < 1e-3 && d.motion[0] > 0.0).unwrap();
            assert!((at_200.previous[0] - full_r).abs() < 0.5 && at_200.radii[0] <= narrow_r + 0.5,
                "{preset:?}: change in motion interpolates directly without rest anchor: {at_200:?}");
        }
    }

    #[test]
    fn live_placement_leafield_rules_radial_shift_onesided_and_child() {
        use layer_core::{
            AmplitudeLaw, BrushCombine, BrushCurve, BrushMapping, BrushSecond, BrushSensor, BrushTarget, BrushTip,
            BrushTipImage, DefaultBrushPreset, SecondBrushJoin, StrokeInk, StrokeInkTip,
            default_brush,
        };

        let pt = |x: f32, y: f32, pressure: f32, ms: u32| StrokePoint {
            position: Point { x, y }, pressure, tilt: [0.0; 2], twist: 0.0, elapsed_micros: ms * 1_000,
        };
        let render = |brush: &BrushSnapshot, pts: &[StrokePoint], changes: Option<&[(u32, StrokeInk)]>| -> Vec<Dab> {
            let mut g = DabGenerator::new(RgbSpace::Srgb);
            let ctx = layer_core::OrderedStrokeContext::for_view(true, 1.0, 1.0);
            g.reset_for_stroke_with_context(StrokeId(5201), brush, ctx);
            let mut dabs = Vec::new();
            g.append_points_with_ink_checked(pts, 0, changes.unwrap_or(&[]), &[], brush, true, &mut dabs, |_, _| true);
            dabs
        };
        let set_fixed_scatter = |brush: &mut BrushSnapshot, target: BrushTarget, value: f32| {
            let by_rule = brush.scatter_by_rule(target);
            match target {
                BrushTarget::ScatterAlong => brush.path.jitter_along = if by_rule { 0.0 } else { value },
                BrushTarget::ScatterAcross => brush.path.jitter_across = if by_rule { 0.0 } else { value },
                _ => {}
            }
            let mut rules = brush.mappings.to_vec();
            let at = rules.iter().position(|r| r.target == target).unwrap_or(rules.len());
            if brush.starting_value(target).is_some() { rules.remove(at); }
            if by_rule && value != 0.0 { rules.insert(at, BrushMapping::constant(target, BrushCombine::Replace, value)); }
            brush.mappings = rules.into();
        };

        let mut leaf = default_brush(DefaultBrushPreset::Leafield);
        leaf.stabilization.strength = 0.0;
        leaf.stabilization.pressure_smoothing = 0.0;
        assert!((leaf.displayed_scatter(1) - 0.3).abs() < 1e-5);
        let leaf_pts: Vec<_> = (0..=40u32).map(|i| pt(40.0 + i as f32 * 12.0, 200.0, 0.7, i * 10)).collect();
        let leaf_down = StrokeInk::from_brush(&leaf);
        let leaf_at = |v: f32| StrokeInk { tip: StrokeInkTip::with_scatter(1, v).normalize(&leaf), ..leaf_down };
        let leaf_changes = [
            (0u32, leaf_down),
            (10, leaf_down), (11, leaf_at(0.5)),
            (20, leaf_at(0.5)), (21, leaf_at(0.0)),
            (30, leaf_at(0.0)), (31, leaf_at(0.3)),
            (40, leaf_down),
        ];
        assert!(leaf_at(0.3).tip.is_empty());
        let leaf_live = render(&leaf, &leaf_pts, Some(&leaf_changes));
        let fixed_for = |v: f32| {
            let mut b = leaf.clone();
            set_fixed_scatter(&mut b, BrushTarget::ScatterAcross, v);
            render(&b, &leaf_pts, None)
        };
        let (f03, f05, f00) = (fixed_for(0.3), fixed_for(0.5), fixed_for(0.0));
        assert_eq!(leaf_live.len(), f03.len());
        let mut seen = [0usize; 4];
        for (i, d) in leaf_live.iter().enumerate() {
            let x = f03[i].center.x;
            if x < 40.0 + 9.0 * 12.0 { assert_eq!(d, &f03[i], "Leafield 0.3 opening #{i}"); seen[0] += 1; }
            else if x > 40.0 + 12.0 * 12.0 && x < 40.0 + 19.0 * 12.0 { assert_eq!(d, &f05[i], "Leafield 0.5 #{i}"); seen[1] += 1; }
            else if x > 40.0 + 22.0 * 12.0 && x < 40.0 + 29.0 * 12.0 { assert_eq!(d, &f00[i], "Leafield 0.0 #{i}"); seen[2] += 1; }
            else if x > 40.0 + 32.0 * 12.0 { assert_eq!(d, &f03[i], "Leafield 0.3 return #{i}"); seen[3] += 1; }
        }
        assert!(seen.iter().all(|&n| n >= 4), "Leafield checked every segment: {seen:?}");

        let base_stamp = || {
            let mut b = default_brush(DefaultBrushPreset::Airbrush);
            b.tip = BrushTip::AnalyticEllipse;
            b.diameter = 40.0;
            b.spacing = 0.5;
            b.hardness = 1.0;
            b.flow = 1.0;
            b.taper.mode = layer_core::TaperMode::Off;
            b.stabilization.strength = 0.0;
            b.stabilization.pressure_smoothing = 0.0;
            b.path = layer_core::BrushPath::default();
            b.mappings = Arc::from([]);
            b
        };
        let line_pts: Vec<_> = (0..=16u32).map(|i| pt(40.0 + i as f32 * 20.0, 200.0, 0.5, i * 10)).collect();
        let compare_rule_case = |label: &str, brush: BrushSnapshot, target: BrushTarget, axis: usize, live_v: f32| {
            let down = StrokeInk::from_brush(&brush);
            let changed = StrokeInk { tip: StrokeInkTip::with_scatter(axis, live_v).normalize(&brush), ..down };
            let live = render(&brush, &line_pts, Some(&[(0, down), (4, down), (5, changed), (16, changed)]));
            let mut fixed_b = brush.clone();
            set_fixed_scatter(&mut fixed_b, target, live_v);
            let fixed = render(&fixed_b, &line_pts, None);
            assert_eq!(live.len(), fixed.len(), "{label}: count");
            let tail = live.iter().zip(fixed.iter()).enumerate().filter(|&(_, (a, _))| a.center.x >= 40.0 + 7.0 * 20.0).count();
            assert!(tail >= 4, "{label}: enough tail dabs");
            for (i, (a, b)) in live.iter().zip(fixed.iter()).enumerate() {
                if a.center.x >= 40.0 + 7.0 * 20.0 { assert_eq!(a, b, "{label}: dab #{i}"); }
            }
        };

        let mut formula = base_stamp();
        formula.mappings = Arc::from([
            BrushMapping::constant(BrushTarget::ScatterAcross, BrushCombine::Replace, 0.3),
            BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::ScatterAcross, combine: BrushCombine::Multiply, input_min: 0.0, input_max: 1.0, output_scale: 1.0, output_bias: 0.0, curve: BrushCurve::LINEAR, rule: None },
            BrushMapping::constant(BrushTarget::ScatterAcross, BrushCombine::Add, 0.1),
        ]);
        compare_rule_case("0.6*0.5+0.1=0.4", formula.clone(), BrushTarget::ScatterAcross, 1, 0.6);
        let f_live = render(&formula, &line_pts, Some(&[(0, StrokeInk::from_brush(&formula)), (4, StrokeInk::from_brush(&formula)), (5, StrokeInk { tip: StrokeInkTip::with_scatter(1, 0.6), ..StrokeInk::from_brush(&formula) })]));
        let mut f_plain = base_stamp();
        f_plain.path.jitter_across = 0.4;
        let f_plain_dabs = render(&f_plain, &line_pts, None);
        for (a, b) in f_live.iter().zip(f_plain_dabs.iter()) {
            if a.center.x >= 40.0 + 7.0 * 20.0 { assert!((a.center.y - b.center.y).abs() < 1e-4, "0.6*0.5+0.1 matches flat 0.4"); }
        }

        let mut add_only = base_stamp();
        add_only.path.jitter_across = 0.2;
        add_only.mappings = Arc::from([BrushMapping::constant(BrushTarget::ScatterAcross, BrushCombine::Add, 0.15)]);
        compare_rule_case("add_only", add_only, BrushTarget::ScatterAcross, 1, 0.55);

        let mut no_start = base_stamp();
        no_start.mappings = Arc::from([
            BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::ScatterAcross, combine: BrushCombine::Multiply, input_min: 0.0, input_max: 1.0, output_scale: 1.0, output_bias: 0.0, curve: BrushCurve::LINEAR, rule: None },
        ]);
        compare_rule_case("no_starting_constant", no_start, BrushTarget::ScatterAcross, 1, 0.8);

        let mut later_rep = base_stamp();
        later_rep.mappings = Arc::from([
            BrushMapping::constant(BrushTarget::ScatterAcross, BrushCombine::Replace, 0.3),
            BrushMapping::constant(BrushTarget::ScatterAcross, BrushCombine::Replace, 0.75),
        ]);
        compare_rule_case("later_replace", later_rep, BrushTarget::ScatterAcross, 1, 0.5);

        let mut img_rep = base_stamp();
        img_rep.tip = BrushTip::Masks {
            assets: Arc::from([layer_core::AssetId::from("a"), layer_core::AssetId::from("b")]),
            order: layer_core::BrushTipOrder::Repeat,
        };
        img_rep.mappings = Arc::from([BrushMapping::constant(BrushTarget::ScatterAcross, BrushCombine::Replace, 0.3)]);
        img_rep.tip_images = Arc::from([
            BrushTipImage { when: Vec::new(), weight: 1.0, rules: Arc::from([BrushMapping::constant(BrushTarget::ScatterAcross, BrushCombine::Replace, 0.9)]) },
            BrushTipImage { when: Vec::new(), weight: 1.0, rules: Arc::from([]) },
        ]);
        compare_rule_case("image_replace", img_rep, BrushTarget::ScatterAcross, 1, 0.5);

        let mut radial = base_stamp();
        radial.path.scatter_radial = true;
        radial.path.jitter_across = 0.5;
        radial.mappings = Arc::from([BrushMapping::constant(BrushTarget::ScatterAlong, BrushCombine::Replace, 0.3)]);
        compare_rule_case("radial_sole_constant_to_zero", radial.clone(), BrushTarget::ScatterAlong, 0, 0.0);
        let rad_down = StrokeInk::from_brush(&radial);
        let rad_zero = render(&radial, &line_pts, Some(&[(0, rad_down), (4, rad_down), (5, StrokeInk { tip: StrokeInkTip::with_scatter(0, 0.0), ..rad_down })]));
        let mut rad_only_across = base_stamp();
        rad_only_across.path.scatter_radial = true;
        rad_only_across.path.jitter_across = 0.5;
        let rad_ref = render(&rad_only_across, &line_pts, None);
        for (a, b) in rad_zero.iter().zip(rad_ref.iter()) {
            if a.center.x >= 40.0 + 7.0 * 20.0 { assert_eq!(a.center, b.center, "skipped sole constant at zero copies radial axis"); }
        }

        let mut rand_child = base_stamp();
        rand_child.mappings = Arc::from([
            BrushMapping::constant(BrushTarget::ScatterAcross, BrushCombine::Replace, 0.3),
            BrushMapping { sensor: BrushSensor::Random, target: BrushTarget::Rotation, combine: BrushCombine::Add, input_min: 0.0, input_max: 1.0, output_scale: 1.5, output_bias: 0.0, curve: BrushCurve::LINEAR, rule: None },
        ]);
        let mut child_b = base_stamp();
        child_b.diameter = 16.0;
        child_b.path.jitter_across = 0.25;
        rand_child.second_brush = Some(BrushSecond {
            brush: Box::new(child_b), join: SecondBrushJoin::Normal, strength: 1.0,
            size_ratio: 0.4, size_offset: 0.0, main_size: Some(40.0), main_flow: Some(1.0),
        });
        let rc_down = StrokeInk::from_brush(&rand_child);
        let rc_base = render(&rand_child, &line_pts, None);
        let rc_live = render(&rand_child, &line_pts, Some(&[(0, rc_down), (4, rc_down), (5, StrokeInk { tip: StrokeInkTip::with_scatter(1, 0.9), ..rc_down })]));
        let prim_base: Vec<_> = rc_base.iter().filter(|d| !d.is_second_tip()).collect();
        let prim_live: Vec<_> = rc_live.iter().filter(|d| !d.is_second_tip()).collect();
        let sec_base: Vec<_> = rc_base.iter().filter(|d| d.is_second_tip()).collect();
        let sec_live: Vec<_> = rc_live.iter().filter(|d| d.is_second_tip()).collect();
        assert_eq!(prim_base.len(), prim_live.len());
        assert_eq!(sec_base, sec_live, "child tip motion stays untouched by main placement");
        for (a, b) in prim_base.iter().zip(prim_live.iter()) {
            assert_eq!(a.rotation, b.rotation, "unrelated random rotation rule preserved");
        }

        let shift_b = base_stamp();
        let sh_down = StrokeInk::from_brush(&shift_b);
        let sh_ink = StrokeInk { tip: StrokeInkTip::with_shift(0, 0.25).merge(StrokeInkTip::with_shift(1, -0.5)), ..sh_down };
        let right_pts = [pt(100.0, 200.0, 1.0, 0), pt(120.0, 200.0, 1.0, 10), pt(140.0, 200.0, 1.0, 20), pt(160.0, 200.0, 1.0, 30)];
        let right_dabs = render(&shift_b, &right_pts, Some(&[(0, sh_down), (1, sh_ink), (3, sh_ink)]));
        let last_r = right_dabs.last().unwrap();
        assert!((last_r.center.x - (160.0 + 10.0)).abs() < 1e-3 && (last_r.center.y - (200.0 - 20.0)).abs() < 1e-3,
            "rightward shift (+0.25, -0.5) at d=40 -> (+10, -20), got {:?}", last_r.center);
        let down_pts = [pt(200.0, 100.0, 1.0, 0), pt(200.0, 120.0, 1.0, 10), pt(200.0, 140.0, 1.0, 20), pt(200.0, 160.0, 1.0, 30)];
        let down_dabs = render(&shift_b, &down_pts, Some(&[(0, sh_down), (1, sh_ink), (3, sh_ink)]));
        let last_d = down_dabs.last().unwrap();
        assert!((last_d.center.x - (200.0 + 20.0)).abs() < 1e-3 && (last_d.center.y - (160.0 + 10.0)).abs() < 1e-3,
            "downward shift (+0.25, -0.5) at d=40 -> (+20, +10), got {:?}", last_d.center);

        let mut os = base_stamp();
        os.shape.amplitude_law = AmplitudeLaw::OneSided;
        os.path.jitter_across = 0.2;
        compare_rule_case("onesided_reach", os, BrushTarget::ScatterAcross, 1, 1.2);

        for target in [BrushTarget::ShiftAcross, BrushTarget::ScatterAcross] {
            let mut ov = base_stamp();
            ov.diameter = 40.0;
            ov.aspect = 1.0;
            ov.shape.size_jitter = 0.0;
            ov.path.jitter_along = 0.0;
            ov.path.jitter_across = 0.0;
            ov.path.shift = [0.0, 0.0];
            ov.path.continuous_rate_hz = 20.0;
            ov.mappings = Arc::from((0..9).map(|_| BrushMapping::constant(target, BrushCombine::Multiply, 32768.0)).collect::<Vec<_>>());
            let ov_down = StrokeInk::from_brush(&ov);
            let ov_one = StrokeInk {
                tip: if target == BrushTarget::ShiftAcross { StrokeInkTip::with_shift(1, 1.0) } else { StrokeInkTip::with_scatter(1, 1.0) },
                ..ov_down
            };
            let ov_pts: Vec<_> = (0..=10u32).map(|i| pt(100.0 + i as f32 * 20.0, 100.0, 1.0, i * 10)).collect();
            let real_s = Stroke::new_with_timed_ink(
                StrokeId(5210), layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
                layer_core::StrokeTool::Brush, ov.clone(), ov_pts.clone(),
                Some(Arc::from([(0, ov_down), (2, ov_down), (3, ov_one), (6, ov_one), (7, ov_down), (10, ov_down)])),
                None,
            ).unwrap();
            let mut real_dabs = Vec::new();
            DabGenerator::generate(&real_s, RgbSpace::Srgb, &mut real_dabs);
            assert!(real_dabs.iter().any(|d| (d.center.y - 100.0).abs() > 200.0), "{target:?} real overflow moves far");
            assert!(real_dabs.iter().all(|d| d.center.y >= real_s.bounds.min.y && d.center.y <= real_s.bounds.max.y),
                "{target:?} real bounds {:?} cover every dab center", real_s.bounds);

            let timed_changes = Arc::from([
                layer_core::TimedInkChange { rest_sample: 0, point_count: 1, silence_micros: 160_000, ordinal: 0, elapsed_micros: 50_000, second: false, ink: ov_one },
                layer_core::TimedInkChange { rest_sample: 0, point_count: 1, silence_micros: 220_000, ordinal: 1, elapsed_micros: 100_000, second: false, ink: ov_down },
            ]);
            let timed_pts = vec![pt(100.0, 100.0, 1.0, 0), pt(100.0, 100.0, 1.0, 260)];
            let timed_s = Stroke::new_with_timed_ink(
                StrokeId(5211), layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
                layer_core::StrokeTool::Brush, ov, timed_pts, None, Some(timed_changes),
            ).unwrap();
            let mut timed_dabs = Vec::new();
            DabGenerator::generate(&timed_s, RgbSpace::Srgb, &mut timed_dabs);
            assert!(timed_dabs.iter().any(|d| (d.center.y - 100.0).abs() > 200.0), "{target:?} timed overflow moves far");
            assert!(timed_dabs.iter().all(|d| d.center.y >= timed_s.bounds.min.y && d.center.y <= timed_s.bounds.max.y),
                "{target:?} timed bounds {:?} cover every dab center", timed_s.bounds);
        }
    }
}
