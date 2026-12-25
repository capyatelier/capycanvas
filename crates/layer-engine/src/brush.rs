//! Deterministic brush dynamics compiled into renderer-ready dabs.
//!
//! The sequential, low-volume work stays here on the CPU: input-derived
//! sensors, curve evaluation, swept-path simplification, stamp resampling, and
//! deterministic variation. Render backends receive only resolved, fixed-size dab geometry.

use layer_core::color::RgbSpace;
use layer_core::{
    BrushMapping, BrushSensor, BrushSnapshot, BrushTarget, MAX_BRUSH_DIAMETER,
    MAX_BRUSH_MAPPINGS, MAX_BRUSH_SCATTER_DIAMETERS, Point, Rect, Stroke, StrokeId, StrokePoint,
};
use layer_render::{Dab, DabPreview};
use std::{
    collections::VecDeque,
    sync::{Arc, LazyLock},
};

mod breakup;
mod smoothing;
pub mod ordered_filter;
mod ordered_taper;
mod completion;
mod taper;
#[cfg(test)]
mod rest_tests;
#[cfg(test)]
mod taper_tests;
use breakup::{breakup_pose_changed, BreakupHistory, BreakupResponse, BreakupState};
#[cfg(test)]
use breakup::{dab_start_frame, decode_rear_reach, ellipse_reach, encode_rear_reach_ceil};
pub(crate) use smoothing::{CurveModel, FieldTime, PositionField, CurvePreview};
#[cfg(test)]
pub(crate) use smoothing::pen_up_settlement_micros;
pub use taper::can_taper;
pub(crate) use taper::{landing_preview, tapers, HeldStroke, Release};
use taper::{ContactRecord, TaperPlan, Transfer};

const SPEED_FILTER_SECONDS: f32 = 0.015;
const POOL_DWELL_MAX_SECONDS: f32 = 1.2;
const POOL_DWELL_DECAY_SECONDS: f32 = 0.03;
const POOL_NIB_DIAMETER: f32 = 64.0;
const BARREL_TWIST_RESPONSE_SECONDS: f32 = 0.025;
const HOVER_NOISE_RADIUS_PX: f32 = 3.5;
const HOVER_HEADING_SMOOTH_PX: f32 = 8.0;
const HOVER_HEADING_JUMP_PX: f32 = 160.0;
const MIN_DAB_DISTANCE: f32 = 0.25;
const REST_DISTANCE_PX: f32 = 3.;
const LANDING_TIP_FRACTION: f32 = 0.125;
const LANDING_TURN_COS: f32 = 0.94;
const TAP_DISTANCE_PX: f32 = 1.;
const REST_WINDOW_MICROS: u32 = 100_000;
const REST_PRESSURE_STEP: f32 = 0.05;
const MAX_DABS_PER_SEGMENT: usize = 65_536;
/// Power applied to the smooth endpoint-correction envelope.
const CORRECTION_EASING: f32 = 1.5;
const MAX_FAN_ARCS: f32 = 64.0;
const FAN_TURN_RADIANS: f64 = 0.05;
const FAN_LIFT: f32 = 2.;
const MAX_FAN_PENDING: usize = 512;
static EMPTY_CONTACTS: LazyLock<Arc<Vec<Dab>>> = LazyLock::new(Default::default);

#[derive(Clone, Copy, Debug)]
struct Rest {
    pose: DynamicPoint,
    tap_pressure: Option<f32>,
}

#[derive(Clone, Copy, Debug)]
struct SprayRest {
    anchor: Point,
    start_micros: u32,
    latest: StrokePoint,
    emitted: u32,
}

#[derive(Clone, Debug)]
struct Anchor {
    pose: DynamicPoint,
    variant: u32,
    landing: Option<Arc<CurveModel>>,
}

#[derive(Clone, Copy, Debug)]
struct DynamicPoint {
    point: StrokePoint,
    response_lanes: [f32; 5],
    speed: f32,
    pool_dwell: f32,
    speed_known: bool,
    direction_turns: f32,
    direction_unwrapped: f32,
    stroke_distance: f32,
}

impl DynamicPoint {
    pub(super) fn breakup(self) -> f32 { self.response_lanes[2] }
    pub(super) fn set_breakup(&mut self, level: f32) { self.response_lanes[2] = level; }
    pub(super) fn breakup_start(self) -> Option<f32> { (self.response_lanes[3] >= 0.0).then_some(self.response_lanes[3]) }
    pub(super) fn set_breakup_start(&mut self, level: f32) { self.response_lanes[3] = level; }
    pub(super) fn clear_breakup_start(&mut self) { self.response_lanes[3] = -1.0; }
}

#[cold]
#[inline(never)]
fn pool_pose_changed(
    brush: &BrushSnapshot,
    diameter_scale: f32,
    start: DynamicPoint,
    last: DynamicPoint,
    current: DynamicPoint,
) -> bool {
    let start_pool = contact_pool_scale(brush, start, diameter_scale);
    let last_pool = contact_pool_scale(brush, last, diameter_scale);
    let curr_pool = contact_pool_scale(brush, current, diameter_scale);
    let span = current.stroke_distance - start.stroke_distance;
    let frac = if span > 1e-6 {
        ((last.stroke_distance - start.stroke_distance) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let chord_pool = start_pool + (curr_pool - start_pool) * frac;
    (curr_pool - start_pool).abs() > 0.015
        || (last_pool - start_pool).abs() > 0.015
        || (last_pool - chord_pool).abs() > 0.01
        || (curr_pool > 1.0) != (start_pool > 1.0)
        || (last_pool > 1.0) != (start_pool > 1.0)
}

#[derive(Clone, Copy, Debug)]
struct Registers {
    diameter: f32,
    opacity: f32,
    flow: f32,
    hardness: f32,
    spacing: f32,
    aspect: f32,
    rotation: f32,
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
    deform_strength: f32,
    count: f32,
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
    azimuth: Option<f32>,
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
    first_group: Option<FirstGroup>,
    moved: bool,
    emitted_copies: usize,
    grain_read: [f32; 2],
    grain_prev: [f32; 2],
    taper: Option<Box<ordered_taper::OrderedTaper>>,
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

/// Stateful emitter for one stroke. Reset it with the committed stroke ID so
/// live rendering and transient stroke correction produce the same variation.
/// Colors are straight linear document RGB; HSL dynamics use its encoded RGB.
#[derive(Clone, Debug)]
pub struct DabGenerator {
    space: RgbSpace,
    last: Option<DynamicPoint>,
    stabilized_input: Option<StrokePoint>,
    input: InputPipeline,
    path: OrderedPath,
    diameter_scale: f32,
    barrel_twist: bool,
    hover_heading: HoverHeading,
    fan_slide: f32,
    touchdown: Point,
    tap_peak: Option<DynamicPoint>,
    fan_roll: f32,
    fan_axis: [f32; 2],
    fan_heading: [f32; 2],
    fan_travel: [f32; 2],
    fan_dragging: bool,
    fan_deepest: f32,
    fan_pressed: f32,
    pending_contacts: Arc<Vec<Dab>>,
    dry_completion: Option<completion::Path>,
    rest: Option<Rest>,
    anchor: Option<Anchor>,
    rest_history: Arc<VecDeque<StrokePoint>>,
    distance_until_next: f32,
    filtered_speed: f32,
    pool_dwell: f32,
    speed_known: bool,
    caches_ready: bool,
    contact_heading: bool,
    breakup: Option<Box<BreakupState>>,
    rng: u32,
    stroke_seed: u32,
    dab_index: u32,
    initial_direction: Option<f32>,
    held_imprint: Option<DynamicPoint>,
    landing: Option<[f32; 2]>,
    turned_landing: bool,
    second_until_next: f32,
    second_index: u32,
    second_hits: Vec<Dab>,
    evaluation: Evaluation,
    last_contact: Option<Dab>,
    pooling: bool,
    spray_rest: Option<SprayRest>,
    taper: Option<TaperPlan>,
    records: Vec<ContactRecord>,
    interval_peak: f32,
    prefix_peak: f32,
    dab_budget: Option<usize>,
    budget_emitted: usize,
    budget_exceeded: bool,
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
        && brush.rendering.accumulation == layer_core::BrushAccumulation::Flow
}

fn freezes_end(previous: Option<u32>, now: u32, brush: &BrushSnapshot) -> bool {
    has_completions(brush)
        && previous.is_some_and(|previous| now.saturating_sub(previous) >= REST_WINDOW_MICROS)
}

pub(crate) fn can_paint(brush: &BrushSnapshot) -> bool {
    match brush.execution_class() {
        layer_core::BrushExecution::Liquify => brush.deform.strength > 0.,
        layer_core::BrushExecution::Dry if brush.shape.amplitude_law == layer_core::AmplitudeLaw::OneSided => {
            brush.dry_style_opacity() > 0.
        }
        _ if brush.shape.amplitude_law == layer_core::AmplitudeLaw::OneSided => brush.resolved_opacity() > 0.,
        _ => brush.flow > 0. && brush.resolved_opacity() > 0.,
    }
}

fn is_swept_contact(brush: &BrushSnapshot) -> bool {
    brush.contact.is_some() && brush.execution != layer_core::BrushExecution::Watercolor
}

pub fn supports_timed_emission(brush: &BrushSnapshot) -> bool {
    brush.is_stamp()
        || (brush.execution == layer_core::BrushExecution::Liquify
            && brush.deform.mode != layer_core::LiquifyMode::Push)
}

pub fn supports_tip_variation(brush: &BrushSnapshot) -> bool {
    matches!(
        brush.execution_class(),
        layer_core::BrushExecution::Dry | layer_core::BrushExecution::Watercolor
    ) && brush.contact.is_none_or(|c| c.dry.is_none() && c.bristles.is_none())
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
            input: InputPipeline::default(),
            path: OrderedPath::default(),
            diameter_scale: 1.0,
            barrel_twist: false,
            hover_heading: HoverHeading::default(),
            fan_slide: 0.,
            touchdown: Point { x: 0., y: 0. },
            tap_peak: None,
            fan_roll: 0.,
            fan_axis: [0.; 2],
            fan_heading: [0.; 2],
            fan_travel: [0.; 2],
            fan_dragging: false,
            fan_deepest: 0.,
            fan_pressed: 0.,
            pending_contacts: EMPTY_CONTACTS.clone(),
            dry_completion: Some(Default::default()),
            rest: None,
            anchor: None,
            rest_history: Arc::default(),
            distance_until_next: 0.0,
            filtered_speed: 0.0,
            pool_dwell: 0.0,
            speed_known: false,
            caches_ready: false,
            contact_heading: false,
            breakup: None,
            rng: 1,
            stroke_seed: 1,
            dab_index: 0,
            initial_direction: None,
            held_imprint: None,
            landing: None,
            turned_landing: false,
            second_until_next: 0.,
            second_index: 0,
            second_hits: Vec::new(),
            evaluation: Evaluation::default(),
            last_contact: None,
            pooling: false,
            spray_rest: None,
            taper: None,
            records: Vec::new(),
            interval_peak: 0.,
            prefix_peak: 0.,
            dab_budget: None,
            budget_emitted: 0,
            budget_exceeded: false,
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
    }

    pub(crate) fn budget_exceeded(&self) -> bool {
        self.budget_exceeded
    }

    pub(crate) fn cursor_seed(&mut self, id: StrokeId, brush: &BrushSnapshot) {
        self.rng = mix_seed(brush.seed, id.0);
        self.stroke_seed = self.rng;
    }
    fn init_contact_caches(&mut self, brush: &BrushSnapshot) {
        self.breakup = brush.contact_breakup_active().then(|| BreakupState::new(brush, self.diameter_scale));
        self.contact_heading = self.breakup.is_some() || has_strands(brush);
        self.pooling = brush.contact_pooling_active();
        self.caches_ready = true;
    }

    fn breakup_response(&self, brush: &BrushSnapshot) -> BreakupResponse {
        self.breakup.as_deref().map_or_else(|| BreakupResponse::new(brush, self.diameter_scale), |b| b.response)
    }

    fn presses_at_rest(&self, brush: &BrushSnapshot) -> bool {
        (self.pooling || brush.taper.mode == layer_core::TaperMode::Auto) && brush.plain_dry_ink_contact()
    }

    #[cold]
    #[inline(never)]
    fn flush_pending_before_rest(&mut self, last: DynamicPoint, brush: &BrushSnapshot, output: &mut Vec<Dab>, damage: &mut Rect) {
        if self.evaluation.last.is_none_or(|s| last.stroke_distance > s.stroke_distance) {
            self.place_stamp(last, brush, output, damage);
        }
    }

    #[cold]
    #[inline(never)]
    fn handle_stationary_rest(
        &mut self, last: DynamicPoint, elapsed_micros: u32, brush: &BrushSnapshot, output: &mut Vec<Dab>, damage: &mut Rect,
    ) -> f32 {
        self.flush_pending_before_rest(last, brush, output, damage);
        if self.breakup.is_some() {
            let seconds = elapsed_micros.saturating_sub(last.point.elapsed_micros) as f32 / 1_000_000.0;
            let old_level = self.breakup.as_deref().map_or(0.0, |b| b.response.level);
            let next_level = self.advance_breakup(0.0, seconds);
            if let Some(breakup) = self.breakup.as_deref_mut()
                && ((next_level - old_level).abs() > 0.0 || breakup.rest_start.is_some())
            {
                breakup.rest_start = Some(next_level);
            }
            next_level
        } else {
            0.0
        }
    }

    /// Resolve a cursor contact through the painting dynamics without advancing
    /// spacing, random state or committed input. Hover updates sensors only.
    pub fn cursor_contacts(&mut self, point: StrokePoint, brush: &BrushSnapshot) -> Vec<Dab> {
        self.cursor_contacts_with_heading(point, brush, None)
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
        self.cursor_contacts_with_heading(point, brush, Some(doc_heading))
    }

    fn cursor_contacts_with_heading(
        &mut self,
        point: StrokePoint,
        brush: &BrushSnapshot,
        hover_heading: Option<Option<[f32; 2]>>,
    ) -> Vec<Dab> {
        self.init_contact_caches(brush);
        let lanes = if brush.curve_evaluator == layer_core::CurveEvaluator::NaturalTable {
            ordered_filter::eval_response_lanes(brush.natural_curves.as_deref(), point.pressure)
        } else { [point.pressure; 5] };
        let prev_initial = self.initial_direction;
        let mut current = self.characterize_lanes(point, lanes);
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
        if let Some(breakup) = self.breakup.as_deref_mut() {
            breakup.response.level = 0.0;
            breakup.history.clear();
            breakup.rest_start = None;
            current.set_breakup(0.0);
            current.clear_breakup_start();
        }
        let mut preview = self.preview();
        let evaluated = preview.evaluate(current, brush);
        let mut output = Vec::new();
        let mut damage = Rect::EMPTY;
        if brush.execution == layer_core::BrushExecution::Liquify || has_completions(brush) {
            output.push(evaluated.dab);
        } else {
            preview.emit_contacts(evaluated, brush, &mut output, &mut damage);
        }
        if brush.contact.is_some_and(|c| c.bristles.is_some()) {
            output = output.last().or(preview.pending_contacts.last()).copied().into_iter().collect();
            for fan in &mut output {
                fan.texture_sign = [1.; 2];
            }
        }
        self.evaluation.azimuth = preview.evaluation.azimuth;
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
        let pending_contacts = std::mem::replace(&mut self.pending_contacts, EMPTY_CONTACTS.clone());
        *self = Self { pending_contacts, ..Self::new(self.space) };
        if !self.pending_contacts.is_empty() { Arc::make_mut(&mut self.pending_contacts).clear(); }
        self.cursor_seed(stroke_id, brush);
        self.diameter_scale = ctx.diameter_scale(brush);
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
    pub(crate) fn set_ordered_destep_until(&mut self, cut: u32) {
        if let Some(ctx) = &mut self.path.ctx { ctx.destep_until = cut; }
        if let InputPipeline::Ordered(o) = &mut self.input { Arc::make_mut(o).set_destep_until(cut); }
    }
    pub(crate) fn is_ordered(&self) -> bool { self.path.ctx.is_some() }
    pub(crate) fn holds_contacts(&self) -> bool {
        !self.pending_contacts.is_empty()
    }
    pub(crate) fn staged_from_micros(&self) -> Option<u32> {
        self.path.taper.as_ref()?.poses.front().map(|pending| pending.pose.point.elapsed_micros)
    }
    pub(crate) fn pen_up_settlement_micros(&self, brush: &BrushSnapshot, awaiting_sensor: bool) -> u32 {
        match self.input {
            InputPipeline::Causal(_) => smoothing::pen_up_settlement_micros(&brush.stabilization, awaiting_sensor),
            InputPipeline::Ordered(_) => if awaiting_sensor { 32_000 } else { 0 },
        }
    }
    pub(crate) fn preview_ordered(
        &mut self,
        scratch: &mut Option<Box<ordered_filter::OrderedInputPipeline>>,
        pending: &[StrokePoint],
        predicted: &[StrokePoint],
        brush: &BrushSnapshot,
        output: &mut Vec<Dab>,
    ) {
        if !can_paint(brush) { return; }
        let InputPipeline::Ordered(src) = std::mem::take(&mut self.input) else { return };
        let pipe = match scratch {
            Some(existing) => { existing.copy_from(&src); existing }
            None => scratch.insert(Box::new((*src).clone())),
        };
        drop(src);
        for &pt in pending.iter().chain(predicted) {
            self.step_ordered(pipe, Some(pt), true, brush, output);
            self.track_spray_rest(pt, brush, output);
        }
        self.step_ordered(pipe, None, true, brush, output);
        if let Some(show_end) = self.path.taper.as_ref().map(|t| t.plan.animate_tip) {
            self.drain_ordered_taper(brush, show_end, false, false, output);
        }
        if let Some(fg) = self.path.first_group.take() { output.extend_from_slice(&fg.dabs); }
        self.flush_contact(brush, output);
    }
    fn step_ordered(
        &mut self,
        pipe: &mut ordered_filter::OrderedInputPipeline,
        point: Option<StrokePoint>,
        defer_first: bool,
        brush: &BrushSnapshot,
        output: &mut Vec<Dab>,
    ) -> Rect {
        if let Some(pt) = point && let Some(taper) = self.path.taper.as_mut() {
            taper.raw.push(pt, taper.plan);
        }
        let mut damage = Rect::EMPTY;
        let destep = pipe.destep_active();
        pipe.step(point, |s| {
            let pt = s.to_stroke_point();
            self.stabilized_input = Some(pt);
            let d = if brush.is_stamp() {
                self.feed_ordered(pt, s.response_lanes, s.dt_ms, destep, defer_first, brush, output)
            } else {
                self.append_modeled_lanes(pt, s.response_lanes, brush, output)
            };
            damage = damage.union(d);
        });
        if point.is_none() && brush.is_stamp() && let Some((c, end)) = self.last.zip(self.path.next.take()) {
            damage = damage.union(self.step_ordered_chord(c, end, None, brush, output));
        }
        damage
    }
    fn run_ordered(
        &mut self, point: Option<StrokePoint>, defer_first: bool, brush: &BrushSnapshot, output: &mut Vec<Dab>,
    ) -> Rect {
        let InputPipeline::Ordered(mut o) = std::mem::take(&mut self.input) else { unreachable!() };
        let mut damage = self.step_ordered(Arc::make_mut(&mut o), point, defer_first, brush, output);
        self.input = InputPipeline::Ordered(o);
        if point.is_some() && self.path.taper.is_some() {
            damage = damage.union(self.drain_ordered_taper(brush, false, false, true, output));
        }
        damage
    }
    fn tip_geometry(
        &self, pose: DynamicPoint, v: Registers, brush: &BrushSnapshot, chord: [f32; 2],
        taper: Option<ordered_taper::TaperQuery<'_>>,
    ) -> TipGeometry {
        query_tip_geometry(
            brush, self.ordered_context(), self.diameter_scale, (v.diameter, v.aspect), pose, chord, taper,
        )
    }
    fn ordered_step(
        &self, pose: DynamicPoint, brush: &BrushSnapshot, taper: Option<ordered_taper::TaperQuery<'_>>,
    ) -> f32 {
        let v = self.mapped_values(pose, brush, 0, self.dab_index, None, self.diameters(brush));
        let q = taper.filter(|t| t.plan.needs_rewalk());
        let g = self.tip_geometry(pose, v, brush, self.path.chord, q);
        let (round, thin) = g.taper.map_or((g.roundness, 1.0), |t| (t.round_out, t.d));
        let legacy = brush.options.as_deref().is_some_and(|o| o.legacy_spacing_stride);
        layer_core::spacing_step_px(
            brush.spacing, legacy, g.diameter, brush.tip == layer_core::BrushTip::AnalyticEllipse, round, thin,
        )
    }
    fn place_ordered_first(
        &mut self, curr: DynamicPoint, defer_first: bool, taper: Option<ordered_taper::TaperQuery<'_>>,
        brush: &BrushSnapshot, output: &mut Vec<Dab>,
    ) -> Rect {
        if holds_first_imprint(brush) { self.held_imprint = Some(curr); return Rect::EMPTY; }
        let mut damage = Rect::EMPTY;
        if taper.is_none() { self.open_second(curr, brush); }
        let eff = if brush.shape.follow_tilt > 0.5 && self.ordered_context().is_pen {
            0.0
        } else {
            brush.shape.follow_direction
        };
        if !defer_first {
            self.place_stamp_taper(curr, taper, brush, output, &mut damage);
            return damage;
        }
        let mut first = Vec::new();
        self.place_stamp_taper(curr, taper, brush, &mut first, &mut damage);
        if eff != 0.0 || first.len() > 1 {
            let rest = resting_heading(eff, self.stroke_turn(brush));
            self.path.first_group = Some(FirstGroup { dabs: Arc::from(first), rest, eff });
            return Rect::EMPTY;
        }
        output.extend(first);
        damage
    }
    #[allow(clippy::too_many_arguments)]
    fn feed_ordered(
        &mut self, pt: StrokePoint, lanes: [f32; 5], dt_ms: Option<f64>, destep: bool,
        defer_first: bool, brush: &BrushSnapshot, output: &mut Vec<Dab>,
    ) -> Rect {
        let ctx = self.ordered_context();
        let Some(c) = self.last else {
            let curr = dyn_pt(pt, lanes, 0.0, 0.0);
            self.last = Some(curr);
            if self.path.taper.is_some() {
                self.open_second(curr, brush);
                self.path.taper.as_mut().unwrap().poses.push_back(ordered_taper::PendingPose {
                    pose: curr, chord: [0.0; 2], heading_rad: None, initial_direction: None, first: true,
                });
                return Rect::EMPTY;
            }
            return self.place_ordered_first(curr, defer_first, None, brush, output);
        };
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
            let slot = self.path.next.as_mut().or(self.last.as_mut()).unwrap();
            slot.point = StrokePoint { position: slot.position(), ..pt };
            (slot.response_lanes, slot.speed) = (lanes, speed);
            return Rect::EMPTY;
        }
        let curr = dyn_pt(pt, lanes, speed, tail.stroke_distance + px);
        if ctx.exact {
            return self.step_ordered_chord(c, curr, None, brush, output);
        }
        let Some(mut mid) = self.path.next.replace(curr) else { return Rect::EMPTY; };
        if !destep {
            let d0 = (mid.position().x - c.position().x).hypot(mid.position().y - c.position().y);
            let w = ((4.0 - q * d0.max(px)) * 0.5).clamp(0.0, 1.0);
            mid.point.position.x += ((c.position().x + curr.position().x) * 0.25 - mid.position().x * 0.5) * w;
            mid.point.position.y += ((c.position().y + curr.position().y) * 0.25 - mid.position().y * 0.5) * w;
        }
        self.step_ordered_chord(c, mid, Some(curr), brush, output)
    }
    fn step_ordered_chord(
        &mut self, p1: DynamicPoint, p2: DynamicPoint, p3: Option<DynamicPoint>,
        brush: &BrushSnapshot, output: &mut Vec<Dab>,
    ) -> Rect {
        let p0 = if p3.is_some() || !self.ordered_context().exact { self.path.prev } else { None };
        let Some(mut taper) = self.path.taper.take() else {
            let (end_pt, damage) = self.walk_ordered_chord(p0, p1, p2, p3, None, None, brush, output);
            (self.path.prev, self.last) = (Some(p1), Some(end_pt));
            return damage;
        };
        let cp = self.walk_checkpoint(taper.pose_end());
        let clen = (p2.position().x - p1.position().x).hypot(p2.position().y - p1.position().y);
        if clen > 1e-4 { self.step_second(p1, p2, clen, brush); }
        let end_distance = if taper.raw.start_settled(taper.plan) && taper.start_walked {
            let mut poses = std::mem::take(&mut taper.poses);
            let query = taper.query(p2.stroke_distance, false);
            let (end_pt, _) = self.walk_ordered_chord(p0, p1, p2, p3, Some(query), Some(&mut poses), brush, output);
            taper.poses = poses;
            let d = end_pt.stroke_distance;
            if taper.plan.end_rewalks() {
                taper.push_chord(ordered_taper::RecordedChord { p0, p1, p2, p3, end_distance: d, cp });
            } else { taper.push_knot(d); }
            d
        } else {
            let d = chord_arc_length(p0, p1, p2, p3);
            taper.push_chord(ordered_taper::RecordedChord { p0, p1, p2, p3, end_distance: d, cp });
            self.settle_taper_start(&mut taper, d, brush);
            d
        };
        self.path.taper = Some(taper);
        (self.path.prev, self.last) = (Some(p1), Some(DynamicPoint { stroke_distance: end_distance, ..p2 }));
        Rect::EMPTY
    }
    fn walk_checkpoint(&self, pose_ordinal: usize) -> ordered_taper::WalkCheckpoint {
        ordered_taper::WalkCheckpoint {
            heading_vec: self.path.heading_vec, heading_rad: self.path.heading_rad,
            initial_direction: self.initial_direction, pending_gap: self.path.pending_gap,
            gap_index: self.path.gap_index, moved: self.path.moved, pose_ordinal,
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
                let [c, s] = d.rotation;
                d.rotation = [c * dc - s * ds, s * dc + c * ds];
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
        let d_ref = layer_core::OrderedStrokeContext::apply_diameter_scale(
            brush.resolved_diameter(), self.diameter_scale,
        );
        let sp_speed = brush.options.as_deref().map_or(0.0, |o| o.spacing_speed);
        let max_poses = self.dab_budget.map_or(400_000, |b| b.min(400_000));
        let (mut from, mut arc, mut damage) = (p1, p1.stroke_distance, Rect::EMPTY);
        for i in 1..=pieces {
            let t = i as f32 / pieces as f32;
            let mut to = ordered_interpolate(p1, p2, t);
            to.point.position = if i < pieces {
                catmull_rom(
                    p0.map(DynamicPoint::position), p1.position(), p2.position(), p3.map(DynamicPoint::position), t,
                )
            } else { p2.position() };
            let (dx, dy) = (to.position().x - from.position().x, to.position().y - from.position().y);
            let l = dx.hypot(dy);
            arc += l;
            to.stroke_distance = arc;
            if l <= 1e-4 { from = to; continue; }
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
            if poses.is_none() { self.step_second(from, to, l, brush); }
            let (mut last, mut done) = (self.ordered_step(from, brush, taper), 0.0_f32);
            while !self.budget_exceeded
                && self.path.emitted_copies + poses.as_ref().map_or(0, |b| b.len()) < max_poses
            {
                let rem = self.path.pending_gap.take().unwrap_or_else(|| {
                    let at = ordered_interpolate(from, to, (done / l).clamp(0.0, 1.0));
                    let j = if brush.path.spacing_jitter > 0.0 {
                        let c = brush.natural_curve_sample(
                            layer_core::ResponseChannel::PlotSpacingJitter, at.response_lanes[4].clamp(0.0, 1.0),
                        );
                        let seed = stamp_dab_seed(self.stroke_seed, self.path.gap_index, 0x7f4a_7c15);
                        c * brush.path.spacing_jitter * 10.0 * half_open_unit(seed)
                    } else { 0.0 };
                    let widen = at.speed.clamp(0.0, 1.0) * sp_speed * 10.0 + j;
                    self.path.gap_index = self.path.gap_index.wrapping_add(1);
                    last = ((1.0 + widen.max(0.0)) * 0.5 * (last + self.ordered_step(at, brush, taper))).max(0.25);
                    last
                });
                if done + rem > l { self.path.pending_gap = Some(done + rem - l); break; }
                done += rem;
                let at = ordered_interpolate(from, to, (done / l).clamp(0.0, 1.0));
                if let Some(buf) = poses.as_deref_mut() {
                    buf.push_back(ordered_taper::PendingPose {
                        pose: at, chord: self.path.chord, heading_rad: self.path.heading_rad,
                        initial_direction: self.initial_direction, first: false,
                    });
                } else {
                    self.place_stamp_taper(at, taper, brush, output, &mut damage);
                }
            }
            from = to;
        }
        self.path.chord = [0.0; 2];
        (from, damage)
    }
    fn rewalk_taper_from(
        &mut self, taper: &mut ordered_taper::OrderedTaper, idx: usize, walked: f32, end_active: bool,
        brush: &BrushSnapshot,
    ) {
        let Some(first) = taper.chords.get(idx) else { return; };
        let cp = first.cp;
        (self.path.heading_vec, self.path.heading_rad, self.initial_direction) =
            (cp.heading_vec, cp.heading_rad, cp.initial_direction);
        (self.path.pending_gap, self.path.gap_index, self.path.moved) = (cp.pending_gap, cp.gap_index, cp.moved);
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
            c.cp = self.walk_checkpoint(taper.emitted_poses + poses.len());
            self.walk_ordered_chord(c.p0, c.p1, c.p2, c.p3, Some(query), Some(&mut poses), brush, &mut dummy);
        }
        (taper.poses, taper.chords) = (poses, chords);
    }
    fn emit_pending_pose(
        &mut self, p: ordered_taper::PendingPose, query: ordered_taper::TaperQuery<'_>,
        tap_lift: bool, brush: &BrushSnapshot, output: &mut Vec<Dab>, damage: &mut Rect,
    ) {
        let saved = (self.path.chord, self.path.heading_rad, self.initial_direction);
        if p.first {
            (self.path.chord, self.path.heading_rad, self.initial_direction) = ([0.0; 2], None, None);
            if tap_lift {
                let (mut first, mut tmp) = (Vec::new(), Rect::EMPTY);
                self.place_stamp_taper(p.pose, Some(query), brush, &mut first, &mut tmp);
                if let Some(&d) = first.first() { include_dab(damage, d); output.push(d); }
            } else {
                *damage = damage.union(self.place_ordered_first(p.pose, true, Some(query), brush, output));
                if let Some(dir) = p.heading_rad { self.flush_first_group(dir, brush, output, damage); }
            }
        } else {
            (self.path.chord, self.path.heading_rad, self.initial_direction) =
                (p.chord, p.heading_rad, p.initial_direction);
            self.place_stamp_taper(p.pose, Some(query), brush, output, damage);
        }
        (self.path.chord, self.path.heading_rad, self.initial_direction) = saved;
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
                    point: StrokePoint { position: pos, ..cur.point }, stroke_distance: cur.stroke_distance + h, ..cur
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
            let query = taper.query(walked, end_active);
            for p in batch { self.emit_pending_pose(p, query, lift && walked <= 0.0, brush, output, &mut damage); }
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
        if preview.tap_peak.take().is_some() {
            preview.last_contact = self.pending_contacts.first().copied();
            preview.pending_contacts = EMPTY_CONTACTS.clone();
        }
        preview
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

    pub(crate) fn append_points(&mut self, points: &[StrokePoint], brush: &BrushSnapshot, ending: bool, output: &mut Vec<Dab>) -> Rect {
        self.append_points_checked(points, &[], brush, ending, output, |_, _| true)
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
        ending: bool,
        now: u32,
    ) -> LiftPreview {
        let mut generator = self.clone();
        let mut dabs = Vec::new();
        generator.append_points(pending, brush, ending, &mut dabs);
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
        } = prepared.unwrap_or_else(|| self.prepare_lift(brush, pending, ending, now));
        if accepted < pending.len() {
            tip.append_points(&pending[accepted..], brush, ending, &mut lift);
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
            {
                let opening = main_tip.imprint(rest.pose, brush);
                main_tip.last_contact = Some(opening.dab);
                main_tip.evaluation.last = Some(rest.pose);
                output.push(opening.dab);
                main_tip.record_contact(opening.pose, opening.variant, opening.index, 0, 1);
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
    }

    pub fn reset_for_replay(&mut self, stroke: &Stroke) {
        let ctx = stroke.ordered_context.unwrap_or_else(|| layer_core::OrderedStrokeContext::for_view(true, stroke.brush.stabilization.input_scale, 1.0));
        self.reset_for_stroke_with_context(stroke.id, &stroke.brush, ctx);
        self.barrel_twist = stroke.barrel_twist;
        self.begin_taper(&stroke.brush);
    }

    pub fn append(&mut self, point: StrokePoint, brush: &BrushSnapshot, output: &mut Vec<Dab>) -> Rect {
        if self.is_ordered() {
            return if can_paint(brush) {
                self.run_ordered(Some(point), false, brush, output).union(self.track_spray_rest(point, brush, output))
            } else { Rect::EMPTY };
        }
        self.append_with_field(point, brush, None, output)
    }

    pub(crate) fn append_committed(
        &mut self, point: StrokePoint, brush: &BrushSnapshot, output: &mut Vec<Dab>,
    ) -> Rect {
        self.append_with_field(point, brush, None, output)
    }

    pub(crate) fn preview_model(&self, brush: &BrushSnapshot, real: &[StrokePoint], ending: bool) -> Option<CurveModel> {
        self.input.causal()?.preview_model(&brush.stabilization, real, ending)
    }

    pub(crate) fn append_with_field(
        &mut self,
        point: StrokePoint,
        brush: &BrushSnapshot,
        field: Option<&dyn PositionField>,
        output: &mut Vec<Dab>,
    ) -> Rect {
        if !can_paint(brush) {
            return Rect::EMPTY;
        }
        if self.is_ordered() {
            return self.run_ordered(Some(point), true, brush, output)
                .union(self.track_spray_rest(point, brush, output));
        }
        let previous = self.stabilized_input;
        let stabilized = self.stabilize(point, brush, field);
        let end = f64::from(point.elapsed_micros) * 1e-6;
        let curved = self.append_curve_to(
            previous, stabilized, end, brush.stabilization.strength > 0., field, brush, output, Self::append_modeled,
        );
        let damage = curved.union(self.track_spray_rest(point, brush, output));
        if let Some(s) = self.input.causal_mut() { s.retain_from(point.elapsed_micros); }
        damage
    }

    pub(crate) fn append_rest(&mut self, silence_micros: u32, brush: &BrushSnapshot, output: &mut Vec<Dab>) -> Option<Rect> {
        if !can_paint(brush) || !supports_timed_emission(brush) || brush.path.continuous_rate_hz <= 0.0 || self.taper.is_some() { return None; }
        self.spray_for(silence_micros, brush, output)
    }

    fn track_spray_rest(&mut self, point: StrokePoint, brush: &BrushSnapshot, output: &mut Vec<Dab>) -> Rect {
        if !supports_timed_emission(brush) || brush.path.continuous_rate_hz <= 0.0 || self.taper.is_some() { return Rect::EMPTY; }
        let epsilon = rest_radius(brush);
        match &mut self.spray_rest {
            Some(rest) if (point.position.x - rest.anchor.x).hypot(point.position.y - rest.anchor.y) < epsilon => rest.latest = point,
            slot => {
                *slot = Some(SprayRest { anchor: point.position, start_micros: point.elapsed_micros, latest: point, emitted: 0 });
                return Rect::EMPTY;
            }
        }
        self.spray_for(0, brush, output).unwrap_or(Rect::EMPTY)
    }

    fn spray_for(&mut self, silence_micros: u32, brush: &BrushSnapshot, output: &mut Vec<Dab>) -> Option<Rect> {
        let rest = self.spray_rest.as_mut()?;
        let duration = u64::from(rest.latest.elapsed_micros.saturating_sub(rest.start_micros)) + u64::from(silence_micros);
        let spray_micros = duration.checked_sub(u64::from(REST_WINDOW_MICROS))?;
        let target = (spray_micros as f64 * f64::from(brush.path.continuous_rate_hz) / 1_000_000.0).floor().min(f64::from(u32::MAX)) as u32;
        let count = (target.saturating_sub(rest.emitted) as usize).min(MAX_DABS_PER_SEGMENT);
        if count == 0 { return None; }
        rest.emitted = rest.emitted.saturating_add(count as u32);
        let pose = self.last.map_or_else(
            || dyn_pt(rest.latest, [rest.latest.pressure; 5], 0., 0.),
            |last| DynamicPoint { point: rest.latest, speed: 0., ..last },
        );
        let mut damage = Rect::EMPTY;
        self.release_imprint(None, brush, output, &mut damage);
        for _ in 0..count {
            if self.budget_exceeded { break; }
            let evaluated = self.eval_dab(pose, brush, false);
            if !liquify_skipped(evaluated.dab, brush) { self.emit_copies(&evaluated, brush, false, output, &mut damage); }
        }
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
        if !can_paint(brush) {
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
        let mut damage = Rect::EMPTY;
        if subdivide && let Some(prev) = previous && f64::from(prev.elapsed_micros) * 1e-6 < end_time {
            let begin = self.field_time(field, f64::from(prev.elapsed_micros) * 1e-6);
            let end = self.field_time(field, end_time);
            let tol = 0.05 / f64::from(brush.stabilization.input_scale).max(1e-6);
            damage = self.append_curve_interval(prev, target, begin, end, field, tol, brush, output, feed);
        }
        damage.union(feed(self, target, brush, output))
    }

    fn field_time(&self, field: Option<&dyn PositionField>, time: f64) -> FieldTime {
        field.map_or_else(|| self.input.causal().map_or(FieldTime { time, clock: 0., rate: 0. }, |s| s.at(time)), |field| field.at(time))
    }

    #[allow(clippy::too_many_arguments)]
    fn append_curve_interval(&mut self, previous: StrokePoint, current: StrokePoint, begin: FieldTime, end: FieldTime,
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
            previous, current, begin, middle, field, tolerance, brush, output, feed,
        );
        let duration = current.elapsed_micros.saturating_sub(previous.elapsed_micros);
        let fraction = if duration == 0 { 0. } else { ((middle.time * 1e6 - f64::from(previous.elapsed_micros)) / f64::from(duration)) as f32 };
        let mut sample = interpolate_point(previous, current, fraction);
        (sample.position, sample.pressure) = field.map_or_else(|| self.input.causal().and_then(|s| s.curve_sample(middle.time)).unwrap(), |field| field.sample(middle.time));
        damage = damage.union(feed(self, sample, brush, output));
        damage.union(self.append_curve_interval(
            previous, current, middle, end, field, tolerance, brush, output, feed,
        ))
    }

    pub(crate) fn append_continuation(&mut self, endpoint: StrokePoint, brush: &BrushSnapshot, field: &dyn PositionField, output: &mut Vec<Dab>) -> Rect {
        let prev = if has_completions(brush) { self.last.map(|l| l.point) } else { self.stabilized_input };
        let Some(previous) = prev else { return Rect::EMPTY; };
        let end = f64::from(endpoint.elapsed_micros) * 1e-6;
        if end <= f64::from(previous.elapsed_micros) * 1e-6 { return Rect::EMPTY; }
        let endpoint = StrokePoint { position: endpoint.position, pressure: field.sample(end).1, ..previous };
        let feed = if has_completions(brush) { Self::feed_point } else { Self::append_modeled };
        self.stabilized_input = Some(endpoint);
        self.append_curve_to(Some(previous), endpoint, end, true, Some(field), brush, output, feed)
    }

    fn append_modeled(&mut self, point: StrokePoint, brush: &BrushSnapshot, output: &mut Vec<Dab>) -> Rect {
        self.append_modeled_lanes(point, [point.pressure; 5], brush, output)
    }

    fn landed(&mut self, point: StrokePoint, brush: &BrushSnapshot, output: &mut Vec<Dab>, damage: &mut Rect) -> StrokePoint {
        let (Some(mark), Some(last)) = (self.landing, self.last) else { return point };
        let at = last.position();
        let [dx, dy] = [point.position.x - at.x, point.position.y - at.y];
        let travel = dx.hypot(dy);
        if travel <= f32::EPSILON { return point; }
        if travel >= rest_radius(brush).min(contact_diameter(brush, self.diameter_scale) * LANDING_TIP_FRACTION) {
            self.turned_landing = self.held_imprint.is_none() && mark[0] * dx + mark[1] * dy < LANDING_TURN_COS * travel;
            self.landing = None;
            return point;
        }
        if self.held_imprint.is_some() {
            self.landing = Some([dx / travel, dy / travel]);
            let turns = (dy.atan2(dx) / std::f32::consts::TAU).rem_euclid(1.0);
            let seconds = point.elapsed_micros.saturating_sub(last.point.elapsed_micros).max(1) as f32 * 1e-6;
            self.release_imprint(Some(DynamicPoint { direction_turns: turns, direction_unwrapped: turns, speed: travel / seconds, ..last }), brush, output, damage);
        }
        StrokePoint { position: at, elapsed_micros: last.point.elapsed_micros, ..point }
    }

    fn append_modeled_lanes(
        &mut self, point: StrokePoint, lanes: [f32; 5], brush: &BrushSnapshot, output: &mut Vec<Dab>,
    ) -> Rect {
        if !has_completions(brush) {
            let mut damage = Rect::EMPTY;
            let point = self.landed(point, brush, output, &mut damage);
            return damage.union(self.feed_point_lanes(point, lanes, brush, output));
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
                return Rect::EMPTY;
            }
            self.rest = None;
            if self.opening() {
                let opening = self.imprint(rest.pose, brush);
                self.last_contact = Some(opening.dab);
                self.evaluation.last = Some(rest.pose);
                if self.taper.is_some() {
                    output.push(opening.dab);
                    self.record_contact(opening.pose, opening.variant, opening.index, 0, 1);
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

    fn feed_point(&mut self, point: StrokePoint, brush: &BrushSnapshot, output: &mut Vec<Dab>) -> Rect {
        self.feed_point_lanes(point, [point.pressure; 5], brush, output)
    }
    fn feed_point_lanes(
        &mut self, point: StrokePoint, lanes: [f32; 5], brush: &BrushSnapshot, output: &mut Vec<Dab>,
    ) -> Rect {
        let mut current = self.characterize_lanes(point, lanes);
        if self.taper.is_some() && let Some(last) = self.last {
            self.interval_peak = self.interval_peak.max(last.point.pressure);
        }

        let mut damage = Rect::EMPTY;
        let Some(mut last) = self.last else {
            if !self.caches_ready {
                self.init_contact_caches(brush);
            }
            if let Some(breakup) = self.breakup.as_deref_mut() {
                breakup.response.level = 0.0;
                breakup.history.clear();
                breakup.rest_start = None;
                current.set_breakup(0.0);
                current.clear_breakup_start();
            }
            if brush.contact.is_some_and(|c| c.dry.is_some()) && !has_completions(brush) {
                self.touchdown = current.position();
                self.tap_peak = Some(current);
            }
            self.last = Some(current);
            if brush.is_stamp() && holds_first_imprint(brush) {
                self.held_imprint = Some(current);
                self.landing = Some([0.; 2]);
                return damage;
            }
            self.open_second(current, brush);
            let gap = self.place_stamp(current, brush, output, &mut damage);
            if !is_swept_contact(brush) { self.distance_until_next = gap; }
            return damage;
        };

        if let Some(peak) = &mut self.tap_peak {
            let travel = (current.position().x-self.touchdown.x).hypot(current.position().y-self.touchdown.y);
            if current.point.pressure > peak.point.pressure { *peak = current; }
            if travel * brush.stabilization.input_scale > TAP_DISTANCE_PX {
                self.tap_peak = None;
                let start = output.len();
                output.extend(Arc::make_mut(&mut self.pending_contacts).drain(..).skip(1));
                damage = damage_for_dabs(&output[start..]);
            }
        }

        let dx = current.point.position.x - last.point.position.x;
        let dy = current.point.position.y - last.point.position.y;
        let distance = dx.hypot(dy);
        let watercolor_due = brush.execution == layer_core::BrushExecution::Watercolor
            && current.point.pressure > 0.0
            && self.evaluation.last.is_none_or(|emitted| {
                current.point.elapsed_micros.saturating_sub(emitted.point.elapsed_micros) >= 4_000
            });
        if distance <= f32::EPSILON {
            if let Some(held) = &mut self.held_imprint
                && current.point.pressure > held.point.pressure
            {
                *held = current;
            }
            if brush.contact.is_some_and(|c| c.bristles.is_some()) {
                self.append_swept(last, current, brush, output, &mut damage);
            } else if watercolor_due {
                self.distance_until_next = self.place_stamp(current, brush, output, &mut damage);
            } else if brush.plain_dry_ink_contact() {
                let next = self.handle_stationary_rest(last, current.point.elapsed_micros, brush, output, &mut damage);
                if self.breakup.is_some() {
                    current.set_breakup(next);
                    current.clear_breakup_start();
                }
                if self.presses_at_rest(brush)
                    && current.speed_known
                    && self.evaluation.last.is_none_or(|emitted| {
                        current.point.pressure > emitted.point.pressure + 0.02
                            || (self.pooling
                                && contact_pool_scale(brush, current, self.diameter_scale)
                                    > contact_pool_scale(brush, emitted, self.diameter_scale) + 0.015)
                    })
                {
                    self.place_stamp(current, brush, output, &mut damage);
                }
            }
            self.last = Some(current);
            return damage;
        }

        if is_swept_contact(brush) {
            if self.breakup.is_none() {
                self.append_swept(last, current, brush, output, &mut damage);
                self.last = Some(current);
                return damage;
            }
            return self.append_swept_breakup(last, current, distance, brush, output, damage);
        }

        if last.stroke_distance == 0.0 && brush.is_stamp() {
            last.direction_turns = current.direction_turns;
            last.direction_unwrapped = current.direction_unwrapped;
            last.speed = current.speed;
        }
        self.release_imprint(Some(last), brush, output, &mut damage);
        self.step_second(last, current, distance, brush);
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
        let (mut traveled, mut emitted) = (self.distance_until_next, 0);
        while traveled <= distance && emitted < MAX_DABS_PER_SEGMENT && !self.budget_exceeded {
            traveled += self.place_stamp(interpolate(seg_start, current, traveled / distance), brush, output, &mut damage);
            emitted += 1;
        }
        if emitted == 0 && watercolor_due {
            self.distance_until_next = self.place_stamp(current, brush, output, &mut damage);
        } else {
            self.distance_until_next = (traveled - distance).max(0.0);
        }
        self.last = Some(current);
        damage
    }

    #[cold]
    #[inline(never)]
    fn append_swept_breakup(
        &mut self, last: DynamicPoint, mut current: DynamicPoint, distance: f32,
        brush: &BrushSnapshot, output: &mut Vec<Dab>, mut damage: Rect,
    ) -> Rect {
        let seconds = current.point.elapsed_micros.saturating_sub(last.point.elapsed_micros) as f32 / 1_000_000.0;
        let breakup = self.breakup.as_deref_mut().unwrap();
        breakup.response.level = breakup.response.advance(breakup.response.level, current.speed, distance, seconds);
        current.set_breakup(breakup.response.level);
        current.clear_breakup_start();
        let breakup = breakup.response;
        let (target, step_px) = (breakup.target(current.speed), 0.125 / breakup.inv_diameter);
        if (target - last.breakup()).abs() > 0.015 && distance > step_px {
            let (mut prev, mut level, mut traveled) = (last, last.breakup(), 0.0);
            while distance - traveled > step_px && (target - level).abs() > 0.01 {
                traveled += step_px;
                let mut mid = interpolate(last, current, traveled / distance);
                level = breakup.advance(level, current.speed, step_px, 0.0);
                mid.set_breakup(level);
                mid.clear_breakup_start();
                if self.taper.is_some() { self.interval_peak = self.interval_peak.max(prev.point.pressure); }
                self.append_swept(prev, mid, brush, output, &mut damage);
                prev = mid;
            }
            if self.taper.is_some() { self.interval_peak = self.interval_peak.max(prev.point.pressure); }
            self.append_swept(prev, current, brush, output, &mut damage);
        } else {
            self.append_swept(last, current, brush, output, &mut damage);
        }
        self.last = Some(current);
        damage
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
        let bristles = brush.contact.is_some_and(|c| c.bristles.is_some());
        let reference = brush.reference_diameter();
        let radius = self.last_contact.map_or(reference * 0.5, |dab| {
            if bristles {
                dab.radii[0].max(dab.radii[1])
            } else if brush.contact.is_some_and(|c| c.rectangular) {
                0.0
            } else {
                dab.radii[0].min(dab.radii[1])
            }
        });
        let tolerance = (radius * 0.01).max(0.25);
        let traveled = f64::from((current.stroke_distance - start.stroke_distance).max(0.));
        let path_tolerance = if bristles {
            (FAN_TURN_RADIANS * traveled / 7.).max(0.25)
        } else {
            f64::from(tolerance)
        };
        let path_tolerance = if brush.stabilization.strength > 0. {
            path_tolerance.min((0.05 / f64::from(brush.stabilization.input_scale).max(1e-6)).max(f64::from(radius) * 0.01))
        } else { path_tolerance };
        let dx = f64::from(current.position().x) - f64::from(start.position().x);
        let dy = f64::from(current.position().y) - f64::from(start.position().y);
        // Every intervening vertex lies inside the ellipse whose focal points
        // are the endpoints and whose major axis is the traveled path length.
        // Its minor radius bounds the error without retaining a point list.
        let error2 = (traveled * traveled - dx * dx - dy * dy).max(0.) * 0.25;
        let pressure_change = (current.point.pressure - start.point.pressure).abs()
            * reference * 0.5;
        let tilt_change = (current.point.tilt[0] - start.point.tilt[0])
            .hypot(current.point.tilt[1] - start.point.tilt[1]);
        let twist_change = (current.point.twist - start.point.twist + std::f32::consts::PI)
            .rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        let pose_changed = pressure_change > tolerance
            || tilt_change > 0.04
            || twist_change.abs() > 0.04
            || (self.breakup.is_some() && breakup_pose_changed(
                start.breakup(), last.breakup(), current.breakup(),
                start.stroke_distance, last.stroke_distance, current.stroke_distance,
            ))
            || (self.pooling && pool_pose_changed(brush, self.diameter_scale, start, last, current));
        // Keep the pose before a pressure/tilt transition just as we keep the
        // vertex before a bend. Otherwise a release narrows an earlier span.
        if (error2 > path_tolerance.powi(2) || pose_changed)
            && last.stroke_distance > start.stroke_distance
        {
            self.place_stamp(last, brush, output, damage);
        }

        let start = self.evaluation.last.unwrap_or(last);
        // Bound live spacing too: prediction can expose the pending endpoint,
        // but committed ink must also advance when prediction is disabled.
        // Large, steady brushes retain coarse sampling rather than emitting at
        // the input rate. Pen-up flushes the final pending pose in finish().
        if current.stroke_distance - start.stroke_distance >= (reference * 0.5).max(4.)
            || pose_changed
        {
            self.place_stamp(current, brush, output, damage);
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
        let mut generator = Self::new(space);
        generator.reset_for_replay(stroke);
        let start = output.len();
        let damage = generator.append_points_checked(
            &stroke.points, &stroke.rests, &stroke.brush, stroke.pen_up, output, |_, _| true,
        );
        let damage = damage.union(generator.finish(&stroke.brush, output));
        let damage = if generator.shape_final(&stroke.brush, output, start) { damage.union(damage_for_dabs(&output[start..])) } else { damage };
        damage.union(generator.drain_second(output))
    }

    /// Close the last sub-spacing segment using the final pressure/pose. This
    /// matters for a pointed lift: copying the preceding large dab rounds it off.
    /// A bristle fan then lifts off the paper.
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
        let (Some(last), Some(contact)) = (self.last, self.last_contact) else { return Vec::new(); };
        let count = (36. * brush.deform.momentum).ceil() as u32;
        let duration = count as f32 / 60.;
        let travel = (last.speed * duration * 0.5).min(brush.resolved_diameter() * brush.deform.momentum);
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
            damage = damage.union(self.append_continuation(m.endpoint(), brush, &m, output));
        }
        if has_completions(brush) {
            damage = damage.union(self.flush_contact(brush, output));
            if let Some(path) = &mut self.dry_completion {
                for dab in path.finish() {
                    include_dab(&mut damage, dab);
                    output.push(dab);
                }
            }
            return damage;
        }
        if let Some(peak) = self.tap_peak.take() {
            Arc::make_mut(&mut self.pending_contacts).clear();
            self.dry_completion = Some(Default::default());
            self.last_contact = None;
            self.place_stamp(peak, brush, output, &mut damage);
            return damage;
        }
        damage.union(self.flush_contact(brush, output))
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
        let evaluated = self.eval_dab_taper(pose, brush, true, taper);
        let gap = spacing_for(evaluated.dab, evaluated.spacing, brush.path.spacing_offset_px);
        self.emit_contacts(evaluated, brush, output, damage);
        gap
    }

    fn step_second(&mut self, from: DynamicPoint, to: DynamicPoint, distance: f32, brush: &BrushSnapshot) {
        let Some(second) = second_path(brush) else { return; };
        let (gap, mut at, mut placed) = (second_gap(second, brush), self.second_until_next, 0);
        while at <= distance && placed < MAX_DABS_PER_SEGMENT && !self.budget_exceeded {
            self.emit_second(interpolate(from, to, at / distance), second, brush);
            at += gap;
            placed += 1;
        }
        self.second_until_next = (at - distance).max(0.0);
    }

    fn release_imprint(&mut self, moving: Option<DynamicPoint>, brush: &BrushSnapshot, output: &mut Vec<Dab>, damage: &mut Rect) {
        if let Some(held) = self.held_imprint.take() {
            let pose = moving.map_or(held, |m| DynamicPoint {
                direction_turns: m.direction_turns, direction_unwrapped: m.direction_unwrapped, speed: m.speed, ..held
            });
            self.open_second(pose, brush);
            self.distance_until_next = self.place_stamp(pose, brush, output, damage);
        }
    }

    fn open_second(&mut self, pose: DynamicPoint, brush: &BrushSnapshot) {
        if let Some(second) = second_path(brush) {
            self.emit_second(pose, second, brush);
            self.second_until_next = second_gap(second, brush);
        }
    }

    fn emit_second(&mut self, pose: DynamicPoint, second: &layer_core::BrushSecondTip, brush: &BrushSnapshot) {
        let base_diameter = brush.resolved_diameter();
        let width = second.width(base_diameter);
        let index = self.second_index;
        self.second_index = self.second_index.wrapping_add(1);
        let heading = pose.direction_unwrapped * std::f32::consts::TAU;
        let (sin, cos) = heading.sin_cos();
        let position = pose.position();
        let distance = pose.stroke_distance / base_diameter;
        for copy in 0..u32::from(second.count) {
            if !self.consume_dab_budget() {
                return;
            }
            let seed = stamp_dab_seed(self.stroke_seed ^ SECOND_TIP_SEED, index, copy);
            let signed = |salt: u32| hash_to_unit(seed ^ salt) * 2.0 - 1.0;
            let along = signed(0x616c_6f6e) * second.scatter_along * width;
            let across = signed(0x6163_726f) * second.scatter_across * width;
            let angle = second.angle + heading * second.follow + signed(0x616e_676c) * std::f32::consts::PI * second.rotation_jitter;
            let ordinal = index.wrapping_mul(u32::from(second.count)).wrapping_add(copy);
            self.second_hits.push(Dab::second_tip(
                Point { x: position.x + cos * along - sin * across, y: position.y + sin * along + cos * across },
                [width * 0.5, width * 0.5 * second.roundness],
                [angle.cos(), angle.sin()],
                stamp_tip_index(&second.tip, ordinal, 0, seed ^ 0x696d_6167),
                distance,
            ));
        }
    }

    pub(crate) fn path_diameters(&self, brush: &BrushSnapshot) -> f32 {
        self.last.map_or(0., |last| last.stroke_distance / brush.diameter.max(0.01))
    }

    pub(crate) fn drain_second(&mut self, output: &mut Vec<Dab>) -> Rect {
        let damage = damage_for_dabs(&self.second_hits);
        output.append(&mut self.second_hits);
        damage
    }

    pub(crate) fn flush_contact(&mut self, brush: &BrushSnapshot, output: &mut Vec<Dab>) -> Rect {
        let mut damage = Rect::EMPTY;
        self.release_imprint(None, brush, output, &mut damage);
        let Some(contact) = brush.contact.filter(|_| is_swept_contact(brush)) else {
            return damage;
        };
        let (Some(last), Some(dab)) = (self.last, self.last_contact) else {
            return damage;
        };
        let pool_grew = self.pooling
            && self.evaluation.last.is_none_or(|emitted| {
                contact_pool_scale(brush, last, self.diameter_scale)
                    > contact_pool_scale(brush, emitted, self.diameter_scale) + 0.005
            });
        if (last.position().x - dab.center.x).hypot(last.position().y - dab.center.y) > 0.0001 || pool_grew {
            self.place_stamp(last, brush, output, &mut damage);
        }
        if contact.bristles.is_some() {
            damage = damage.union(self.lift_fan(contact.bristles.is_some_and(|b| b.groups > 0), output));
        }
        damage
    }

    pub(crate) fn modeled_position(&self) -> Option<Point> {
        self.last.map(|point| point.point.position)
    }

    pub(super) fn diameters(&self, brush: &BrushSnapshot) -> (f32, f32) {
        let nominal = brush.resolved_diameter();
        (nominal, layer_core::OrderedStrokeContext::apply_diameter_scale(nominal, self.diameter_scale))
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
        let incoming = incoming_heading(&dab);
        let linked = dab.previous[0] > 0.0;
        let modeled = if linked {
            dab.previous = [dab.radii[0], dab.radii[1], dab.rotation[0], dab.rotation[1]];
            dab.previous_contact = dab.contact;
            if let Some(breakup) = self.breakup.as_deref() {
                if let Some(rest_b) = breakup.rest_start {
                    dab.material[2] = rest_b;
                    dab.material[1] = rest_b;
                } else {
                    dab.material[2] = dab.material[1];
                }
            }
            dab.center
        } else {
            self.modeled_position().unwrap_or(endpoint)
        };
        if brush.is_stamp() && endpoint == dab.center {
            return;
        }
        dab.center = endpoint;
        dab.motion = [endpoint.x - modeled.x, endpoint.y - modeled.y];
        if dab.motion == [0.; 2] && is_swept_contact(brush) { return; }
        if brush.stamp_grain_eligibility().follows_stroke() {
            let resolved_diameter = self.diameters(brush).1.max(0.01);
            let (base_arc, base_dir) = self.last.map_or(
                (dab.contact[2] * resolved_diameter, dab.previous_contact[2]),
                |last| (last.stroke_distance, last.direction_unwrapped * std::f32::consts::TAU),
            );
            let step = dab.motion[0].hypot(dab.motion[1]);
            dab.contact[2] = (base_arc + step) / resolved_diameter;
            dab.previous_contact[2] = if step > f32::EPSILON {
                dab.motion[1].atan2(dab.motion[0])
            } else {
                base_dir
            };
            dab.previous[1] = 0.0;
            dab.previous[2] = 0.0;
        }
        if linked && self.contact_heading && has_strands(brush) {
            extend_strands(incoming, &mut dab, contact_diameter(brush, self.diameter_scale));
        }
        if let Some(breakup) = self.breakup.as_deref() {
            breakup.history.stamp_readonly(&mut dab, breakup.response);
        }
        output.push(dab);
    }

    #[cfg(test)]
    fn characterize(&mut self, point: StrokePoint) -> DynamicPoint {
        self.characterize_lanes(point, [point.pressure; 5])
    }

    #[cold]
    #[inline(never)]
    fn advance_breakup(&mut self, distance: f32, seconds: f32) -> f32 {
        let Some(breakup) = self.breakup.as_deref_mut() else { return 0.0; };
        breakup.response.level = breakup.response.advance(breakup.response.level, self.filtered_speed, distance, seconds);
        breakup.response.level
    }

    fn characterize_lanes(&mut self, point: StrokePoint, response_lanes: [f32; 5]) -> DynamicPoint {
        let Some(last) = self.last else { return dyn_pt(point, response_lanes, 0.0, 0.0); };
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
            if self.pooling && distance <= f32::EPSILON {
                self.pool_dwell = (self.pool_dwell + seconds).min(POOL_DWELL_MAX_SECONDS);
            } else if self.pool_dwell > 0.0 {
                self.pool_dwell *= (-seconds / POOL_DWELL_DECAY_SECONDS).exp();
            }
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
        DynamicPoint {
            point,
            response_lanes,
            speed: self.filtered_speed,
            pool_dwell: self.pool_dwell,
            speed_known: self.speed_known,
            direction_turns,
            direction_unwrapped,
            stroke_distance: last.stroke_distance + distance,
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
        let (position, pressure) = if let Some(field) = field {
            if let Some(s) = self.input.causal_mut() { s.observe(point); }
            let time = f64::from(point.elapsed_micros) * 1e-6;
            field.sample(time)
        } else if let Some(s) = self.input.causal_mut() {
            s.append(point, &brush.stabilization)
        } else {
            (point.position, point.pressure)
        };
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
        let elapsed = point.elapsed_micros.saturating_sub(last.elapsed_micros) as f32 / 1_000_000.0;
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
            twist: mix_angle(
                last.twist,
                point.twist,
                if self.barrel_twist && brush.contact.is_some_and(|c| c.bristles.is_some()) {
                    1.0 - (-elapsed / BARREL_TWIST_RESPONSE_SECONDS).exp()
                } else {
                    1.
                },
                std::f32::consts::TAU,
            ),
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

    fn mapped_values(
        &self, point: DynamicPoint, brush: &BrushSnapshot, variant: u32, dab_index: u32, transfer: Option<Transfer>,
        (nominal_diameter, scaled_diameter): (f32, f32),
    ) -> Registers {
        let mut values = Registers {
            diameter: nominal_diameter,
            opacity: 1.,
            flow: 1.,
            hardness: brush.hardness,
            spacing: brush.spacing,
            aspect: brush.aspect,
            rotation: brush.angle_radians,
            scatter_along: 0.0,
            scatter_across: 0.0,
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
            deposit: 1.0,
            deform_strength: brush.deform.strength
                * (1.0 - brush.deform.pressure + brush.deform.pressure * point.point.pressure),
            count: f32::from(brush.shape.count),
        };
        for (index, mapping) in brush.mappings.iter().take(MAX_BRUSH_MAPPINGS).enumerate() {
            if brush.execution == layer_core::BrushExecution::Liquify && mapping.sensor == BrushSensor::Twist && !self.barrel_twist { continue; }
            apply_mapping(
                &mut values,
                brush,
                mapping,
                sensor_value(
                    point,
                    mapping.sensor,
                    variant,
                    index as u32,
                    dab_index,
                    self.stroke_seed,
                    brush.path.fade_steps,
                    scaled_diameter,
                ),
                transfer.filter(|transfer| transfer.mapping == index),
            );
        }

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
        let (nominal_diameter, scaled_diameter) = self.diameters(brush);
        let mut values = self.mapped_values(point, brush, variant, dab_index, transfer, (nominal_diameter, scaled_diameter));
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
        let lean = point.point.tilt[0].hypot(point.point.tilt[1]);
        let (tilt_direction, tilt) = (point.point.tilt[1].atan2(point.point.tilt[0]), (lean / 1.2).clamp(0.0, 1.0));
        let chord = [if self.path.chord[1] > 0.0 { self.path.chord[0] } else { direction }, self.path.chord[1]];
        let geom = self.tip_geometry(point, values, brush, chord, taper);
        let mut taper_hit = geom.taper;
        let (diameter, mut radii) = (geom.diameter, geom.radii);
        let center = Point { x: point.position().x + geom.offset[0], y: point.position().y + geom.offset[1] };
        let mut grain_turn = 0.0;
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
            let (turned, own) = (st + eff_follow * heading, brush.angle_radians + az + roll);
            grain_turn = wrap_pi(std::f32::consts::FRAC_PI_4 + turned) + own
                - if pen_rot { std::f32::consts::PI } else { 0.0 };
            turned + own
        } else {
            finite_or(values.rotation, brush.angle_radians)
                + direction * brush.shape.follow_direction
                + tilt_direction * brush.shape.follow_tilt
                + point.point.twist * brush.shape.follow_twist
        };
        let mut contact_tilt = tilt;
        let mut dry_relief = None;
        if let Some(contact) = brush.contact {
            if let Some(bristles) = contact.bristles {
                (rotation, radii, contact_tilt) = self.fan_pose(
                    &mut evaluation.azimuth, point.point, (tilt, tilt_direction), diameter, bristles, brush.angle_radians,
                );
            } else if let Some(dry) = contact.dry {
                contact_tilt = (lean / std::f32::consts::FRAC_PI_2).clamp(0., 1.);
                let pose = dry.pose(lean);
                radii = dry_radii(radii, pose);
                dry_relief = Some(pose.relief);
                if contact_tilt > 0.02 {
                    rotation += tilt_direction * (1.-brush.shape.follow_tilt);
                }
            } else if self.pooling {
                let scale = contact_pool_scale(brush, point, self.diameter_scale);
                radii = radii.map(|radius| radius * scale);
            }
        }
        let (rotation_sin, rotation_cos) = rotation.sin_cos();
        let liquify = brush.execution == layer_core::BrushExecution::Liquify;
        if liquify { radii = radii.map(|radius| radius.max(1.)); }
        let motion = evaluation.last.map_or([0.0; 2], |last| {
            [point.position().x - last.position().x, point.position().y - last.position().y]
        });
        let elapsed_dt = evaluation.last.map_or(0.0, |last| {
            point.point.elapsed_micros.saturating_sub(last.point.elapsed_micros) as f32 * 1e-6
        });
        let prev_pressure = evaluation.last.map_or(point.point.pressure, |last| last.point.pressure);
        if motion[0].hypot(motion[1]) > 0. {
            let length = motion[0].hypot(motion[1]);
            evaluation.edge_normal = [-motion[1] / length, motion[0] / length];
        }
        evaluation.last = Some(point);
        let charge = brush.wet_mix.charge
            * (-brush.wet_mix.charge_depletion * point.stroke_distance / scaled_diameter).exp();
        let one_sided = brush.shape.amplitude_law == layer_core::AmplitudeLaw::OneSided;
        let one_sided_stamp = one_sided && brush.is_stamp();
        let (strength, grad_tilt, grain_tilt, bleed) =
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
                    brush.flow * brush.opacity.clamp(0.0, 1.0).powf(2.5)
                } else { brush.flow };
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
                values.opacity = if capped { cap } else { 1.0 };
                let (b0, b1) = (o.bleed[0], (o.bleed[1] * reach(Tc::Bleed)).clamp(0.0, 1.0));
                let bp = taper_hit.filter(|h| h.fading)
                    .map_or(point.response_lanes[2], |h| point.response_lanes[2] * h.k).clamp(0.0, 1.0);
                let bleed = (brush.is_stamp() && b0 + b1 > 0.0).then(|| (b0 + b1, (b0 * bp + b1) / (b0 + b1)));
                let gt = if o.tilt_enabled(Tc::GrainDepth) { reach(Tc::GrainDepth) } else { 0.0 };
                (alpha.clamp(0.0, 1.0), reach(Tc::Gradation), gt, bleed)
            } else {
                let falloff = if brush.path.falloff_distance > 0.0 {
                    (1.0 - point.stroke_distance / (brush.path.falloff_distance * diameter).max(0.01)).clamp(0.0, 1.0)
                } else { 1.0 };
                values.opacity = (values.opacity * falloff).clamp(0.0, 1.0);
                (brush.flow * finite_or(values.flow, 1.).clamp(0.0, 1.0), tilt, 0.0, None)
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
        let hardness = finite_or(values.hardness, brush.hardness)
            .clamp(0., if liquify { layer_core::liquify::MAX_HARDNESS } else { 1. });
        let deformation = values.deform_strength.clamp(0., 1.);
        let mut dab = Dab {
            center,
            radii,
            rotation: [rotation_cos, rotation_sin],
            motion,
            color_rgba_linear: resolve_color(
                self.space,
                brush.color_rgba_linear,
                values,
                brush,
                variant,
                self.stroke_seed,
            ),
            flow,
            hardness,
            texture_sign: [1.0, 1.0],
            material: [
                values.grain_depth.clamp(0.0, if brush.contact.is_some_and(|c| c.dry.is_some()) { 2. } else { 1. }),
                values.pull.clamp(0.0, 1.0),
                (values.deposit * charge).clamp(0.0, 1.0),
                dry_relief.map_or(bleed.map_or(if one_sided_stamp { 0.0 } else { values.deform_strength.clamp(0., 1.) }, |b| b.0), |_| {
                    let t = (contact_tilt * std::f32::consts::FRAC_PI_2
                        / layer_core::BrushDryMedia::WRITING_TILT_RADIANS).clamp(0., 1.);
                    t * t * (3. - 2. * t)
                }),
            ],
            previous: [0.0; 4],
            contact: dry_relief.map_or([
                if brush.contact.and_then(|c| c.bristles).is_some_and(|b| b.clumped()) {
                    fan_press(shaped_pressure, tilt)
                } else {
                    shaped_pressure
                },
                contact_tilt,
                point.stroke_distance / scaled_diameter,
                bleed.map_or((self.stroke_seed & 65535) as f32, |b| b.1),
            ], |r| [pressure, r[0], r[1], r[2]]),
            previous_contact: if liquify {
                [layer_core::liquify::substeps(brush.deform.mode, radii, hardness, deformation, motion) as f32,
                    (dab_index & 0xffffff) as f32, evaluation.edge_normal[0], evaluation.edge_normal[1]]
            } else if brush.execution == layer_core::BrushExecution::Watercolor {
                [elapsed_dt, prev_pressure, tilt_direction, lean.sin()]
            } else { [0.; 4] },
        };
        if self.breakup.is_some() {
            let breakup = point.breakup();
            dab.material = [0.0, breakup, breakup, 0.0];
            dab.contact[1] = 0.0;
        }
        let grain_frame = brush.grain.as_ref().and_then(|grain| {
            let eg = layer_core::StampGrainEligibility::resolve(
                brush.supports_native_stamp_grain(), Some(grain), true, false, brush.rendering.accumulation, false,
            );
            (eg.follows_stroke() || eg.contact).then(|| {
                let p = point.point.pressure.clamp(0.0, 1.0);
                let w = finite_or(values.grain_texture_width, grain.texture_width).clamp(0.05, 16.0);
                let fill = finite_or(values.grain_fill_gaps, grain.contact_fill).clamp(0.0, 4.0);
                let raw_load = (grain.contact_gain * p).min(1.0) * fill;
                let load_cap = if eg.paper_tooth {
                    let pt = grain.paper_tooth.clamp(0.0, 1.0).min(grain.contact_contrast);
                    (grain.contact_contrast - pt).clamp(0.0, 1.0)
                } else {
                    grain.contact_contrast
                };
                EvaluatedGrain {
                    follows_stroke: eg.follows_stroke(), contact: eg.contact,
                    moving_contact: eg.placement == layer_core::ResolvedGrainPlacement::Moving,
                    path_direction, stroke_width: (diameter * w * grain.spread_scale(p)).max(0.01),
                    load: if grain.gaps_stay_empty { raw_load.min(load_cap) } else { raw_load }.max(0.0),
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
                (finite_or(values.spacing, brush.spacing)
                    * (1.0 + signed_unit(hash32(variant ^ 0x7f4a_7c15)) * brush.path.spacing_jitter))
                    .max(0.005)
            } else {
                finite_or(values.spacing, brush.spacing).max(0.005)
            },
            direction_radians: direction,
            base_angle: rotation,
            grain_meta: [grain_turn, grain_tilt],
            grain_frame,
            roundness: geom.roundness,
            tilt_fade,
            taper: taper_hit,
            values,
            pose: point,
            variant,
            index: dab_index,
        }
    }

    fn fan_pose(
        &self,
        bristle_azimuth: &mut Option<f32>,
        point: StrokePoint,
        (tilt, azimuth): (f32, f32),
        diameter: f32,
        bristles: layer_core::BrushBristles,
        angle: f32,
    ) -> (f32, [f32; 2], f32) {
        let previous = bristle_azimuth.unwrap_or(if tilt > 0.02 { azimuth } else { 0. });
        let facing = if tilt > 0.08 {
            mix_angle_unwrapped(
                previous,
                azimuth,
                ((tilt - 0.08) * 4.).clamp(0., 1.),
                std::f32::consts::TAU,
            )
        } else {
            previous
        };
        *bristle_azimuth = Some(facing);
        let roll = angle + if self.barrel_twist { point.twist - facing } else { 0. };
        let (lean_sin, lean_cos) = (tilt * 1.2).sin_cos();
        let (roll_sin, roll_cos) = roll.sin_cos();
        let (azimuth_sin, azimuth_cos) = facing.sin_cos();
        let fan_x = -azimuth_sin * roll_cos - lean_cos * azimuth_cos * roll_sin;
        let fan_y = azimuth_cos * roll_cos - lean_cos * azimuth_sin * roll_sin;
        let pressure = point.pressure.clamp(0., 1.);
        let spread = if bristles.clumped() { fan_press(pressure, tilt) } else { pressure };
        let radius = diameter * 0.5;
        let width =
            radius * fan_x.hypot(fan_y) * (1. - 0.5 * bristles.splay * (1. - spread.sqrt()));
        let depth = radius * (0.02 + 0.3 * pressure * pressure.sqrt() + 0.1 * tilt);
        (
            (-fan_x).atan2(fan_y),
            [depth.max(0.5), width.max(0.5)],
            lean_sin * roll_sin,
        )
    }

    fn emit_contacts(
        &mut self,
        evaluated: EvaluatedDab,
        brush: &BrushSnapshot,
        output: &mut Vec<Dab>,
        damage: &mut Rect,
    ) {
        if liquify_skipped(evaluated.dab, brush) {
            return;
        }
        if brush.contact.is_some_and(|c| c.bristles.is_some()) {
            self.emit_fan(evaluated.dab, output, damage);
            return;
        }
        if brush.contact.is_some_and(|c| c.dry.is_some()) {
            self.emit_dry(evaluated, has_completions(brush), output, damage);
            return;
        }
        let (copy_seed, count) = self.emit_copies(&evaluated, brush, true, output, damage);
        self.record_contact(evaluated.pose, evaluated.variant, evaluated.index, copy_seed, count);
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

    fn emit_copies(&mut self, evaluated: &EvaluatedDab, brush: &BrushSnapshot, connect: bool, output: &mut Vec<Dab>, damage: &mut Rect) -> (u32, u8) {
        let stamp = brush.is_stamp();
        let count = if !stamp { 1 } else if brush.shape.count_law == layer_core::CountLaw::GatedExcess {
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
        for particle in 0..count {
            if (self.is_ordered() && self.path.emitted_copies >= 400_000) || !self.consume_dab_budget() {
                return (copy_seed, particle);
            }
            let variant = if stamp {
                stamp_dab_seed(self.stroke_seed, evaluated.index, u32::from(particle) + 1)
            } else {
                self.next_random()
            };
            let (mut dab, size_s, spread, unthinned_center) = self.copy_contact(evaluated, brush, variant);
            if stamp {
                pack_native_stamp_grain(brush, evaluated, u32::from(particle), variant, brush.diameter, &mut dab);
                if self.turned_landing && evaluated.index == 1 && particle == 0 { dab.previous[0] = -1.; }
                if brush.shape.amplitude_law == layer_core::AmplitudeLaw::OneSided {
                    if let Some(t) = evaluated.taper { dab.previous_contact[1] = 1.0 + t.s; }
                    self.apply_ordered_grain(evaluated, brush, variant, size_s, spread, unthinned_center, &mut dab);
                }
            } else if is_swept_contact(brush) {
                let has_breakup = self.breakup.is_some();
                connect_contact(
                    connect.then_some(self.last_contact).flatten(),
                    &mut dab,
                    self.contact_heading,
                    has_breakup,
                );
                if has_breakup {
                    self.stamp_emitted_breakup(&mut dab, connect);
                }
            }
            include_dab(damage, dab);
            if connect { self.last_contact = Some(dab); }
            self.path.emitted_copies = self.path.emitted_copies.saturating_add(1);
            output.push(dab);
        }
        (copy_seed, count)
    }

    #[cold]
    #[inline(never)]
    fn stamp_emitted_breakup(&mut self, dab: &mut Dab, connect: bool) {
        if let Some(breakup) = self.breakup.as_deref_mut() {
            if connect {
                let rest_b = if self.taper.is_none() { breakup.rest_start.take() } else { breakup.rest_start };
                if let Some(rb) = rest_b { dab.material[2] = rb; }
            }
            if connect && self.taper.is_none() { breakup.history.stamp_and_push(dab, breakup.response); }
            else { BreakupHistory::clear_lanes(dab); }
        }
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

    fn record_contact(&mut self, mut pose: DynamicPoint, variant: u32, index: u32, copy_seed: u32, copies: u8) {
        if self.taper.is_none() {
            return;
        }
        if let Some(breakup) = self.breakup.as_deref_mut() && let Some(rb) = breakup.rest_start.take() {
            pose.set_breakup_start(rb);
        }
        let interval = self.interval_peak.max(pose.point.pressure);
        self.prefix_peak = self.prefix_peak.max(interval);
        self.records.push(ContactRecord {
            pose,
            variant,
            index,
            copy_seed,
            copies,
            interval,
            peak: self.prefix_peak,
            reach: 0.,
        });
        self.interval_peak = 0.;
    }

    fn copy_contact(&self, evaluated: &EvaluatedDab, brush: &BrushSnapshot, variant: u32) -> (Dab, f32, f32, Point) {
        let mut dab = evaluated.dab;
        let (mut size_s, mut spread) = (1.0_f32, 0.0_f32);
        let stamp = brush.is_stamp();
        let diameter = dab.radii[0] * 2.0;
        let distortion = if brush.execution == layer_core::BrushExecution::Liquify
            && !matches!(brush.deform.mode, layer_core::LiquifyMode::Crystals | layer_core::LiquifyMode::Reconstruct)
            { brush.deform.distortion * 0.1 } else { 0. };
        let mut scatter_reach = 1.0_f32;
        let (max_along, max_across) = if stamp && brush.shape.amplitude_law == layer_core::AmplitudeLaw::OneSided {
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
                axis(brush.path.jitter_along, Tc::ScatterAlong, Rc::PlotJitterLongitudinal),
                axis(brush.path.jitter_across, Tc::ScatterAcross, Rc::PlotJitter),
            )
        } else {
            let spread = |j: f32, m: f32| if stamp { (j + finite_or(m, 0.0)).max(0.0) } else { 0.0 };
            let (mut a, mut b) = (spread(brush.path.jitter_along, evaluated.values.scatter_along),
                spread(brush.path.jitter_across, evaluated.values.scatter_across));
            if stamp && brush.path.scatter_radial {
                let set = |j: f32, t| j > 0.0 || brush.mappings.iter().any(|m| m.target == t);
                let (sa, sb) = (set(brush.path.jitter_along, layer_core::BrushTarget::ScatterAlong),
                    set(brush.path.jitter_across, layer_core::BrushTarget::ScatterAcross));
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
                    if e > 0.0 { 1.0 - e * half_open_unit(hash32(variant ^ salt)) } else { 1.0 }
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
                let size = size_jitter(brush, variant);
                dab.radii = [dab.radii[0] * size, dab.radii[1] * size];
            }
            let angle = if brush.shape.angle_law == layer_core::AngleLaw::Simultaneous {
                let sc = brush.shape.rotation_jitter.clamp(0.0, 1.0)
                    * brush.natural_curve_sample(layer_core::ResponseChannel::ShapeScatter, p);
                spread = if sc > 0.0 {
                    (2.0 * half_open_unit(hash32(variant ^ 0x967a_889b)) - 1.0) * sc * std::f32::consts::TAU
                } else { 0.0 };
                evaluated.base_angle + spread
            } else {
                let delta = signed_unit(hash32(variant ^ 0x967a_889b))
                    * brush.shape.rotation_jitter * std::f32::consts::TAU;
                dab.rotation[1].atan2(dab.rotation[0]) + delta
            };
            let (rotation_sin, rotation_cos) = angle.sin_cos();
            dab.rotation = [rotation_cos, rotation_sin];
        }
        dab.texture_sign = if stamp {
            [
                if hash_to_unit(hash32(variant ^ 0xa511_e9b3)) < brush.shape.flip_x_probability {
                    -1.0
                } else {
                    1.0
                },
                if hash_to_unit(hash32(variant ^ 0x63d8_35d9)) < brush.shape.flip_y_probability {
                    -1.0
                } else {
                    1.0
                },
            ]
        } else {
            [1.0, 1.0]
        };
        dab.color_rgba_linear = if stamp && brush.shape.amplitude_law == layer_core::AmplitudeLaw::OneSided {
            resolve_one_sided_color(
                self.space, brush, evaluated.pose, self.ordered_context().has_tilt(),
                brush.color_rgba_linear[3] * evaluated.values.opacity.clamp(0.0, 1.0), variant, self.stroke_seed,
            )
        } else {
            resolve_color(self.space, brush.color_rgba_linear, evaluated.values, brush, variant, self.stroke_seed)
        };
        (dab, size_s, spread, unthinned_center)
    }

    fn emit_dry(
        &mut self,
        evaluated: EvaluatedDab,
        completions: bool,
        output: &mut Vec<Dab>,
        damage: &mut Rect,
    ) {
        let mut dab = evaluated.dab;
        let opening = self.last_contact.is_none();
        connect_contact(self.last_contact, &mut dab, false, false);
        self.last_contact = Some(dab);
        if dab.motion != [0.; 2] || opening {
            let ending = if completions {
                self.dry_completion
                    .as_mut()
                    .map(|path| path.append(dab))
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            if !opening || !completions {
                if self.tap_peak.is_some() {
                    Arc::make_mut(&mut self.pending_contacts).push(dab);
                } else {
                    if !self.consume_dab_budget() {
                        return;
                    }
                    include_dab(damage, dab);
                    output.push(dab);
                    self.record_contact(evaluated.pose, evaluated.variant, evaluated.index, 0, 1);
                }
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
        let values = self.mapped_values(anchor.pose, brush, anchor.variant, self.dab_index, None, self.diameters(brush));
        let geom = self.tip_geometry(anchor.pose, values, brush, [0.0; 2], None);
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
            if let Some(mut rest) = rest {
                if let Some(peak) = rest.tap_pressure {
                    rest.pose.point.pressure = rest.pose.point.pressure.max(peak);
                }
                let tap = self.imprint(rest.pose, brush);
                include_dab(&mut damage, tap.dab);
                output.push(tap.dab);
                self.record_contact(tap.pose, tap.variant, tap.index, 0, 1);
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
        self.emit_dry(end, true, output, &mut damage);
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

    fn emit_fan(&mut self, dab: Dab, output: &mut Vec<Dab>, damage: &mut Rect) {
        let from = self.last_contact.unwrap_or(dab);
        let start_angle = from.rotation[1].atan2(from.rotation[0]);
        let turn = mix_angle_unwrapped(
            start_angle,
            dab.rotation[1].atan2(dab.rotation[0]),
            1.,
            std::f32::consts::TAU,
        ) - start_angle;
        let reach = from.radii[1].max(dab.radii[1]);
        let depth = from.radii[0].min(dab.radii[0]);
        let arcs = (turn.abs() * reach / depth).ceil().clamp(1., MAX_FAN_ARCS) as usize;
        let mut previous = from;
        for arc in 1..=arcs {
            if self.budget_exceeded {
                return;
            }
            let mut next = dab;
            if arc < arcs {
                let t = arc as f32 / arcs as f32;
                let (sin, cos) = (start_angle + turn * t).sin_cos();
                next.center = Point {
                    x: mix(from.center.x, dab.center.x, t),
                    y: mix(from.center.y, dab.center.y, t),
                };
                next.radii = [mix(from.radii[0], dab.radii[0], t), mix(from.radii[1], dab.radii[1], t)];
                next.rotation = [cos, sin];
                for channel in 0..3 {
                    next.contact[channel] = mix(from.contact[channel], dab.contact[channel], t);
                }
            }
            next.previous = [previous.radii[0], previous.radii[1], previous.rotation[0], previous.rotation[1]];
            next.previous_contact = previous.contact;
            next.motion = [next.center.x - previous.center.x, next.center.y - previous.center.y];
            let turn = (previous.rotation[0] * next.rotation[1] - previous.rotation[1] * next.rotation[0])
                .atan2(previous.rotation[0] * next.rotation[0] + previous.rotation[1] * next.rotation[1]);
            let opening = self.last_contact.is_none() && arc == 1;
            if opening {
                self.touchdown = previous.center;
            }
            self.fan_roll += turn;
            self.fan_slide = self.fan_slide.max(
                (next.center.x - self.touchdown.x).hypot(next.center.y - self.touchdown.y)
                    + self.fan_roll.abs() * next.radii[1] * 0.5,
            );
            let start_heading = heading_angle(previous.rotation, self.fan_heading);
            self.turn_fan_heading(next.motion, next.radii);
            let coherent = self.fan_axis[0].hypot(self.fan_axis[1]) + self.fan_roll.abs() * next.radii[1] * 0.5;
            next.material = [0., 1., next.material[2], 1.];
            next.texture_sign = [start_heading, heading_angle(next.rotation, self.fan_heading)];
            if self.fan_dragging {
                if !self.consume_dab_budget() {
                    return;
                }
                include_dab(damage, next);
                output.push(next);
            } else {
                Arc::make_mut(&mut self.pending_contacts).push(next);
                self.fan_deepest = self.fan_deepest.max(next.radii[0]);
                self.fan_pressed = self.fan_pressed.max(next.contact[0]);
                if self.fan_slide.min(coherent) > self.fan_deepest + 4. {
                    self.fan_dragging = true;
                    self.release_pending(true, output, damage);
                } else if self.pending_contacts.len() >= MAX_FAN_PENDING {
                    self.release_pending(false, output, damage);
                }
            }
            previous = next;
        }
        self.last_contact = Some(previous);
    }

    /// Until the fan has dragged further than its deepest contact, beyond sensor
    /// jitter, a stroke may still be a tap. Its first spans wait here. A drag
    /// releases them streaked along its travel, so streaks run from the
    /// trailing edge right back to where the brush touched down; a tap releases
    /// them as a pressed imprint, carrying in deposit strength how hard it was
    /// pressed.
    fn release_pending(&mut self, dragged: bool, output: &mut Vec<Dab>, damage: &mut Rect) {
        let streak = f32::from(u8::from(dragged));
        let pending = std::mem::take(Arc::make_mut(&mut self.pending_contacts));
        for mut span in pending {
            if !self.consume_dab_budget() {
                return;
            }
            span.material[1] = streak;
            span.material[3] = streak;
            if !dragged {
                span.material[2] = self.fan_pressed;
            }
            span.texture_sign = if dragged {
                [
                    heading_angle([span.previous[2], span.previous[3]], self.fan_heading),
                    heading_angle(span.rotation, self.fan_heading),
                ]
            } else {
                [hair_axis(span.texture_sign[0]), hair_axis(span.texture_sign[1])]
            };
            include_dab(damage, span);
            output.push(span);
        }
    }

    /// Spans commit the paint their trailing edge leaves behind. Lifting the fan
    /// commits what is still under it: the last pose, left where it is.
    fn lift_fan(&mut self, clumped: bool, output: &mut Vec<Dab>) -> Rect {
        let Some(pose) = self.last_contact else {
            return Rect::EMPTY;
        };
        let mut damage = Rect::EMPTY;
        let dragged = self.fan_dragging;
        self.release_pending(dragged, output, &mut damage);
        let mut lift = pose;
        lift.motion = [0.; 2];
        lift.previous = [pose.radii[0], pose.radii[1], pose.rotation[0], pose.rotation[1]];
        lift.previous_contact = pose.contact;
        let heading = heading_angle(pose.rotation, self.fan_heading);
        lift.texture_sign = match (dragged, clumped) {
            (true, true) => [heading_angle(pose.rotation, self.fan_travel), heading],
            (true, false) => [heading; 2],
            (false, _) => [hair_axis(heading); 2],
        };
        let streak = f32::from(u8::from(dragged));
        let pressed = if dragged { pose.material[2] } else { self.fan_pressed };
        lift.material = [FAN_LIFT, streak, pressed, streak];
        include_dab(&mut damage, lift);
        output.push(lift);
        damage
    }

    /// Follows the axis of travel over about the fan's half width, so a quick
    /// reversal or a tight turn does not swing the streaks around. The heading
    /// keeps a continuous sense along that axis.
    fn turn_fan_heading(&mut self, motion: [f32; 2], radii: [f32; 2]) {
        let step = motion[0].hypot(motion[1]);
        if step <= 0.0001 {
            return;
        }
        self.fan_travel = motion;
        let retained = (-step / radii[1].max(radii[0] * 2.).max(4.)).exp();
        let doubled = [(motion[0] * motion[0] - motion[1] * motion[1]) / step, 2. * motion[0] * motion[1] / step];
        self.fan_axis = [self.fan_axis[0] * retained + doubled[0], self.fan_axis[1] * retained + doubled[1]];
        let (sin, cos) = (self.fan_axis[1].atan2(self.fan_axis[0]) * 0.5).sin_cos();
        let reference = if self.fan_heading == [0.; 2] { motion } else { self.fan_heading };
        let sense = if cos * reference[0] + sin * reference[1] < 0. { -1. } else { 1. };
        self.fan_heading = [cos * sense, sin * sense];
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
    p0: Option<DynamicPoint>, p1: DynamicPoint, p2: DynamicPoint, p3: Option<DynamicPoint>,
) -> f32 {
    let clen = (p2.position().x - p1.position().x).hypot(p2.position().y - p1.position().y);
    let pieces = if clen.is_finite() { ((clen / 4.0).ceil() as usize).clamp(1, 64) } else { 1 };
    let (mut prev, mut arc) = (p1.position(), p1.stroke_distance);
    for i in 1..=pieces {
        let to = if i < pieces {
            catmull_rom(
                p0.map(DynamicPoint::position), p1.position(), p2.position(), p3.map(DynamicPoint::position),
                i as f32 / pieces as f32,
            )
        } else { p2.position() };
        arc += (to.x - prev.x).hypot(to.y - prev.y);
        prev = to;
    }
    arc
}

fn query_tip_geometry(
    brush: &BrushSnapshot, ctx: layer_core::OrderedStrokeContext, z: f32,
    (diameter_reg, aspect_reg): (f32, f32), pose: DynamicPoint, [heading, chord_len]: [f32; 2],
    taper: Option<ordered_taper::TaperQuery<'_>>,
) -> TipGeometry {
    if brush.shape.amplitude_law == layer_core::AmplitudeLaw::Symmetric {
        let d = layer_core::OrderedStrokeContext::apply_diameter_scale(tip_diameter(brush, diameter_reg), z);
        let a = finite_or(aspect_reg, brush.aspect).clamp(0.02, 50.0);
        return TipGeometry {
            diameter: d, roundness: 1.0 / a, radii: [d * 0.5, d * 0.5 / a], offset: [0.0; 2], taper: None,
        };
    }
    let def = layer_core::BrushOptions::default();
    let (o, (lower_raw, upper_raw), base_d) =
        (brush.options.as_deref().unwrap_or(&def), brush.resolved_size_bounds(), brush.resolved_diameter());
    let d0 = if base_d.is_finite() { (z * base_d).max(0.5) } else { 1.0 };
    let (l, u) = (d0.min(z * lower_raw), d0.max(z * upper_raw));
    let h_cap = if o.spacing_caps_size {
        layer_core::spacing_ceiling_px(brush.spacing, brush.tip == layer_core::BrushTip::AnalyticEllipse)
    } else { MAX_BRUSH_DIAMETER };
    let eval_z = |x: f32| (l + (d0 - l) * x.max(0.0)).min(u).min(if z > 1.0 { h_cap } else { f32::INFINITY });
    let sz_p = mapping_amount(brush, BrushTarget::Diameter, BrushSensor::Pressure);
    let sz_s = mapping_amount(brush, BrushTarget::Diameter, BrushSensor::Speed);
    let a = if ctx.pressure_active() { signed_pressure_factor(sz_p, pose.response_lanes[0]) } else { 1.0 };
    let x = (a * signed_speed_factor(sz_s, pose.speed).max(0.0)).max(0.0);
    let (point, lanes) = (pose.point, pose.response_lanes);
    let (drawn, lean) = (eval_z(x), point.tilt[0].hypot(point.tilt[1]));
    let alpha = (if lean > 0.0 { point.tilt[1].atan2(point.tilt[0]) } else { 0.0 }) - std::f32::consts::FRAC_PI_2;
    let reach = |ch| layer_core::tilt_reach(lean, o.effective_tilt_angle(ch));
    let r_size = if ctx.has_tilt() && o.size_tilt > 0.0 { reach(layer_core::TiltGateChannel::Size) } else { 0.0 };
    let comp_f = layer_core::tilt_compression_factor(o.tilt_compression, heading, alpha, chord_len);
    let g = (o.size_tilt * r_size * comp_f * layer_core::tip_size_unit_px(&brush.tip) * z).max(0.0);
    let d = (drawn + g).min(drawn.max(h_cap * z.min(1.0)));
    let w = (d - g).max(0.001);
    let base_r = (if brush.aspect > 1.0 { 1.0 / brush.aspect } else { brush.aspect }).clamp(0.05, 1.0);
    let r0 = base_r * (1.0 - o.pressure_roundness_amount * (1.0 - lanes[3].clamp(0.0, 1.0)));
    let old_r_ratio = (w / (w + g)) * eval_z(x * r0) / drawn.max(0.001) + (g / (w + g));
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
        if fading && drawn > 0.0 { s *= eval_z(x1) / drawn; }
        let j = w / (w + g);
        let d_factor = j * s + (1.0 - j);
        let round_out = if (fading || j < 1.0) && old_r_ratio > 0.0 {
            let j_new = if d_factor > 0.0 { j * s / d_factor } else { j };
            let r_new = if fading { (lanes[3] * k).clamp(0.0, 1.0) } else { lanes[3].clamp(0.0, 1.0) };
            let r0_new = base_r * (1.0 - o.pressure_roundness_amount * (1.0 - r_new));
            let new_r_ratio = 1.0 - j_new + j_new * eval_z(x1 * r0_new) / eval_z(x1).max(0.001);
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

fn tip_diameter(brush: &BrushSnapshot, diameter: f32) -> f32 {
    let (lower, upper) = brush.resolved_size_bounds();
    finite_or(diameter, brush.diameter).clamp(lower, upper).clamp(0.01, MAX_BRUSH_DIAMETER)
}

fn contact_pool_scale(brush: &BrushSnapshot, pose: DynamicPoint, diameter_scale: f32) -> f32 {
    pool_scale(brush.contact.map_or(0.0, |contact| contact.pooling), contact_diameter(brush, diameter_scale), pose)
}

fn pool_scale(pooling: f32, diameter: f32, pose: DynamicPoint) -> f32 {
    if !pose.speed_known {
        return 1.0;
    }
    let nib = diameter.min(POOL_NIB_DIAMETER);
    let widths_per_sec = pose.speed / nib;
    let move_t = (widths_per_sec / 6.0).clamp(0.0, 1.0);
    let slow = 1.0 - move_t * move_t * (3.0 - 2.0 * move_t);
    let travel_t = ((pose.stroke_distance / nib - 0.35) / 0.65).clamp(0.0, 1.0);
    let travel_gate = travel_t * travel_t * (3.0 - 2.0 * travel_t);
    let dwell = if pose.pool_dwell > 0.0 {
        ((1.0 - (-pose.pool_dwell / 0.35).exp()) / (1.0 - (-POOL_DWELL_MAX_SECONDS / 0.35_f32).exp())).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let slow_pool = 0.28 * slow * travel_gate;
    1.0 + pooling * (nib / diameter) * (slow_pool + 0.18 * dwell).max(layer_core::MAX_CONTACT_POOL_GROWTH * dwell)
}

fn connect_contact(previous: Option<Dab>, dab: &mut Dab, heading: bool, carry_breakup: bool) {
    let previous = previous.unwrap_or(*dab);
    dab.previous = [previous.radii[0], previous.radii[1], previous.rotation[0], previous.rotation[1]];
    dab.previous_contact = previous.contact;
    if carry_breakup {
        dab.material[2] = previous.material[1];
    }
    dab.motion = [dab.center.x - previous.center.x, dab.center.y - previous.center.y];
    if heading { carry_heading(incoming_heading(&previous), dab); }
}

pub(super) fn incoming_heading(dab: &Dab) -> [f32; 2] {
    if dab.motion[0] != 0.0 || dab.motion[1] != 0.0 { dab.motion } else { [dab.previous_contact[1], dab.previous_contact[3]] }
}

pub(super) fn contact_diameter(brush: &BrushSnapshot, diameter_scale: f32) -> f32 {
    layer_core::OrderedStrokeContext::apply_diameter_scale(brush.resolved_diameter(), diameter_scale).max(0.01)
}

pub(super) fn has_strands(brush: &BrushSnapshot) -> bool {
    is_swept_contact(brush) && brush.contact.is_some_and(|c| {
        c.dry.is_none() && c.bristles.is_none() && ((c.fibers > 0. && c.fiber_strength > 0.) || brush.contact_breakup_active())
    })
}

fn carry_heading(incoming: [f32; 2], dab: &mut Dab) {
    let length = incoming[0].hypot(incoming[1]);
    let heading = if length > 0. { incoming.map(|v| v / length) } else { [0.; 2] };
    [dab.previous_contact[1], dab.previous_contact[3]] = heading;
}

pub(super) fn extend_strands(incoming: [f32; 2], dab: &mut Dab, diameter: f32) {
    carry_heading(incoming, dab);
    dab.contact[2] = dab.previous_contact[2] + dab.motion[0].hypot(dab.motion[1]) / diameter;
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

pub(crate) fn taper_prediction(dabs: &mut [Dab], origin: Point, amount: f32, scale_previous: bool) {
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
        if scale_previous {
            dab.previous[0] *= previous_size;
            dab.previous[1] *= previous_size;
        }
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

fn apply_mapping(registers: &mut Registers, brush: &BrushSnapshot, mapping: &BrushMapping, input: f32, transfer: Option<Transfer>) {
    let contribution = taper::mapping_output(brush, mapping, input, transfer);
    let target = match mapping.target {
        BrushTarget::Diameter => &mut registers.diameter,
        BrushTarget::Opacity => &mut registers.opacity,
        BrushTarget::Flow => &mut registers.flow,
        BrushTarget::Hardness => &mut registers.hardness,
        BrushTarget::Spacing => &mut registers.spacing,
        BrushTarget::Aspect => &mut registers.aspect,
        BrushTarget::Rotation => &mut registers.rotation,
        BrushTarget::ScatterAlong => &mut registers.scatter_along,
        BrushTarget::ScatterAcross => &mut registers.scatter_across,
        BrushTarget::Hue => &mut registers.hue,
        BrushTarget::Saturation => &mut registers.saturation,
        BrushTarget::Lightness => &mut registers.lightness,
        BrushTarget::SecondaryColor => &mut registers.secondary_color,
        BrushTarget::GrainDepth => &mut registers.grain_depth,
        BrushTarget::GrainFillGaps => &mut registers.grain_fill_gaps,
        BrushTarget::GrainInteriorStreaks => &mut registers.grain_interior_streaks,
        BrushTarget::GrainEdgeSoftness => &mut registers.grain_edge_softness,
        BrushTarget::GrainTextureWidth => &mut registers.grain_texture_width,
        BrushTarget::Pull => &mut registers.pull,
        BrushTarget::Deposit => &mut registers.deposit,
        BrushTarget::DeformStrength => &mut registers.deform_strength,
        BrushTarget::Count => &mut registers.count,
    };
    *target = taper::combine(*target, contribution, mapping.combine);
}

#[allow(clippy::too_many_arguments)]
fn sensor_value(
    point: DynamicPoint,
    sensor: BrushSensor,
    variant: u32,
    index: u32,
    dab_index: u32,
    stroke_seed: u32,
    fade_steps: u32,
    resolved_diameter: f32,
) -> f32 {
    match sensor {
        BrushSensor::Pressure => point.point.pressure,
        BrushSensor::Speed => point.speed,
        BrushSensor::Direction => point.direction_turns,
        BrushSensor::TiltMagnitude => point.point.tilt[0].hypot(point.point.tilt[1]).min(1.0),
        BrushSensor::TiltDirection => {
            (point.point.tilt[1].atan2(point.point.tilt[0]) / std::f32::consts::TAU).rem_euclid(1.0)
        }
        BrushSensor::Twist => (point.point.twist / std::f32::consts::TAU).rem_euclid(1.0),
        BrushSensor::StrokeDistance => point.stroke_distance,
        BrushSensor::StrokeTime => point.point.elapsed_micros as f32 / 1_000_000.0,
        BrushSensor::Random => hash_to_unit(variant ^ index.wrapping_mul(0x9e37_79b9)),
        BrushSensor::FadeSteps => {
            if fade_steps > 0 {
                (dab_index as f32 / fade_steps as f32).clamp(0.0, 1.0)
            } else {
                0.0
            }
        }
        BrushSensor::StrokeRandom => hash_to_unit(hash32(stroke_seed ^ index.wrapping_mul(0x9e37_79b9) ^ 0x517c_c1b7)),
        BrushSensor::StrokeDiameters => point.stroke_distance / resolved_diameter.max(0.01),
    }
}

pub(super) fn pack_stamp_dab_metadata(tilt_fade: [f32; 2], grain_direction_radians: f32, diameter: f32) -> [f32; 4] {
    [tilt_fade[0], tilt_fade[1], grain_direction_radians, diameter.max(0.01)]
}

fn pack_native_stamp_grain(
    brush: &BrushSnapshot,
    evaluated: &EvaluatedDab,
    copy: u32,
    variant: u32,
    legacy_diameter: f32,
    dab: &mut Dab,
) {
    dab.previous_contact = pack_stamp_dab_metadata(
        evaluated.tilt_fade,
        evaluated.direction_radians,
        legacy_diameter,
    );
    dab.previous[3] = stamp_tip_index(&brush.tip, evaluated.index, copy, variant) as f32;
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

pub(super) fn stamp_tip_index(tip: &layer_core::BrushTip, index: u32, particle: u32, variant: u32) -> u32 {
    let layer_core::BrushTip::Masks { assets, order } = tip else { return 0 };
    let count = assets.len() as u32;
    if count <= 1 {
        return 0;
    }
    let step = index.wrapping_add(particle);
    match order {
        layer_core::BrushTipOrder::Repeat => step % count,
        layer_core::BrushTipOrder::Reverse => {
            let period = 2 * count - 2;
            let pos = step % period;
            if pos < count { pos } else { period - pos }
        }
        layer_core::BrushTipOrder::Random => hash32(variant ^ 0x5f37_59df) % count,
        layer_core::BrushTipOrder::Once => step.min(count - 1),
    }
}

const SECOND_TIP_SEED: u32 = 0x5345_4332;

pub(crate) fn second_path(brush: &BrushSnapshot) -> Option<&layer_core::BrushSecondTip> {
    brush.active_second_tip().filter(|second| second.mode.follows_path())
}

fn second_gap(second: &layer_core::BrushSecondTip, brush: &BrushSnapshot) -> f32 {
    (second.width(brush.resolved_diameter()) * second.spacing).max(0.25)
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

fn lerp_dynamic(a: DynamicPoint, b: DynamicPoint, t: f32, elapsed: u32, twist: f32, dir: f32) -> DynamicPoint {
    DynamicPoint {
        point: lerp_stroke_point(a.point, b.point, t, elapsed, twist),
        response_lanes: std::array::from_fn(|i| mix(a.response_lanes[i], b.response_lanes[i], t)),
        speed: mix(a.speed, b.speed, t),
        pool_dwell: mix(a.pool_dwell, b.pool_dwell, t),
        speed_known: a.speed_known || b.speed_known,
        direction_turns: dir,
        direction_unwrapped: mix(a.direction_unwrapped, b.direction_unwrapped, t),
        stroke_distance: mix(a.stroke_distance, b.stroke_distance, t),
    }
}

fn interpolate_point(a: StrokePoint, b: StrokePoint, t: f32) -> StrokePoint {
    let elapsed = (f64::from(a.elapsed_micros)
        + f64::from(b.elapsed_micros.saturating_sub(a.elapsed_micros)) * f64::from(t)).round() as u32;
    lerp_stroke_point(a, b, t, elapsed, mix_angle(a.twist, b.twist, t, std::f32::consts::TAU))
}

fn interpolate(a: DynamicPoint, b: DynamicPoint, t: f32) -> DynamicPoint {
    let elapsed = mix(a.point.elapsed_micros as f32, b.point.elapsed_micros as f32, t) as u32;
    lerp_dynamic(a, b, t, elapsed, mix_angle(a.point.twist, b.point.twist, t, std::f32::consts::TAU),
        mix_angle(a.direction_turns, b.direction_turns, t, 1.0))
}

fn ordered_interpolate(a: DynamicPoint, b: DynamicPoint, t: f32) -> DynamicPoint {
    if t <= 0.0 { return a; }
    let (la, lb) = (a.point.tilt[0].hypot(a.point.tilt[1]), b.point.tilt[0].hypot(b.point.tilt[1]));
    let lean = mix(la, lb, t);
    let elapsed = (f64::from(a.point.elapsed_micros)
        + (f64::from(b.point.elapsed_micros) - f64::from(a.point.elapsed_micros)) * f64::from(t)).round() as u32;
    let mut out = lerp_dynamic(a, b, t, elapsed, b.point.twist, b.direction_turns);
    out.point.tilt = if lb > 0.0 {
        [b.point.tilt[0] * (lean / lb), b.point.tilt[1] * (lean / lb)]
    } else { [lean, 0.0] };
    out
}

fn dyn_pt(point: StrokePoint, response_lanes: [f32; 5], speed: f32, stroke_distance: f32) -> DynamicPoint {
    DynamicPoint {
        point,
        response_lanes,
        speed,
        pool_dwell: 0.0,
        speed_known: false,
        direction_turns: 0.0,
        direction_unwrapped: 0.0,
        stroke_distance,
    }
}

fn tilt_gate(brush: &BrushSnapshot, has_tilt: bool, lean: f32, ch: layer_core::TiltGateChannel) -> f32 {
    let Some(o) = brush.options.as_deref().filter(|o| has_tilt && o.tilt_enabled(ch)) else { return 1.0; };
    layer_core::tilt_reach(lean, o.effective_tilt_angle(ch))
}

fn rest_radius(brush: &BrushSnapshot) -> f32 { REST_DISTANCE_PX / brush.stabilization.input_scale }

fn holds_first_imprint(brush: &BrushSnapshot) -> bool {
    brush.shape.angle_law != layer_core::AngleLaw::Simultaneous
        && (brush.shape.follow_direction != 0.0
            || second_path(brush).is_some_and(|second| second.follow != 0.0)
            || brush.stamp_grain_eligibility().follows_stroke()
            || brush.mappings.iter().any(|m| m.sensor == BrushSensor::Speed))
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

fn fan_press(pressure: f32, tilt: f32) -> f32 {
    let pressure = pressure.clamp(0., 1.);
    if tilt <= 0. { pressure } else { (pressure.powf(1.5) + tilt / 3.).powf(2. / 3.).min(1.) }
}

/// The travel direction as an angle from the fan's normal.
fn heading_angle(normal: [f32; 2], travel: [f32; 2]) -> f32 {
    if travel[0].hypot(travel[1]) <= 0.0001 {
        return 0.;
    }
    (normal[0] * travel[1] - normal[1] * travel[0]).atan2(normal[0] * travel[0] + normal[1] * travel[1])
}

/// The hair axis nearest a heading, for a pressed imprint.
fn hair_axis(heading: f32) -> f32 {
    if heading.abs() > std::f32::consts::FRAC_PI_2 {
        std::f32::consts::PI.copysign(heading)
    } else {
        0.
    }
}

fn mix_angle(a: f32, b: f32, t: f32, period: f32) -> f32 {
    mix_angle_unwrapped(a, b, t, period).rem_euclid(period)
}

// Preserve the directed material frame: folding an ellipse angle into [0, PI)
// mirrors its bristles whenever a gently curving stroke crosses horizontal.
fn mix_angle_unwrapped(a: f32, b: f32, t: f32, period: f32) -> f32 {
    let delta = (b - a + period * 0.5).rem_euclid(period) - period * 0.5;
    a + delta * t
}

fn spacing_for(dab: Dab, spacing: f32, offset_px: f32) -> f32 {
    (dab.radii[0] * 2.0 * spacing.max(0.005) + offset_px.max(0.0)).max(MIN_DAB_DISTANCE)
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

fn resolve_one_sided_color(
    space: RgbSpace, brush: &BrushSnapshot, pose: DynamicPoint, has_tilt: bool,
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
    let primary = brush.color_rgba_linear;
    let id = dh == 0.0 && sk == 1.0 && sb == 0.0 && vk == 1.0 && vb == 0.0;
    if id && mix == 0.0 { return [primary[0], primary[1], primary[2], alpha]; }
    let mut enc = [0, 1, 2].map(|i| space.encode(f64::from(primary[i])) as f32);
    if !id {
        let val = enc[0].max(enc[1]).max(enc[2]);
        let delta = val - enc[0].min(enc[1]).min(enc[2]);
        let (h0, s0) = if delta <= 1e-5 { (0.0, 0.0) } else {
            (hue_turns(enc.map(f64::from), f64::from(val), f64::from(delta)) as f32, delta / val)
        };
        let (h, s, v) = ((h0 + dh).rem_euclid(1.0), (sk * s0 + sb).clamp(0.0, 1.0), (vk * val + vb).clamp(0.0, 1.0));
        enc = [5.0, 3.0, 1.0].map(|n| {
            let k = 6.0 * (h + n / 6.0).rem_euclid(1.0);
            v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
        });
    }
    if mix > 0.0 {
        for i in 0..3 {
            enc[i] += (space.encode(f64::from(dyn_.secondary_color_rgba_linear[i])) as f32 - enc[i]) * mix;
        }
    }
    let lin = enc.map(|c| space.decode(f64::from(c)) as f32);
    [lin[0], lin[1], lin[2], alpha]
}

fn resolve_color(
    space: RgbSpace, primary: [f32; 4], values: Registers,
    brush: &BrushSnapshot, stamp_variant: u32, stroke_seed: u32,
) -> [f32; 4] {
    let d = brush.color_dynamics;
    let stamp = [
        signed_unit(hash32(stamp_variant ^ 0xa341_316c)), signed_unit(hash32(stamp_variant ^ 0xc801_3ea4)),
        signed_unit(hash32(stamp_variant ^ 0xad90_777d)), hash_to_unit(hash32(stamp_variant ^ 0x7e95_761e)),
    ];
    let stroke = [
        signed_unit(hash32(stroke_seed ^ 0x9e37_79b9)), signed_unit(hash32(stroke_seed ^ 0x243f_6a88)),
        signed_unit(hash32(stroke_seed ^ 0xb7e1_5163)), hash_to_unit(hash32(stroke_seed ^ 0x85a3_08d3)),
    ];
    let secondary_mix =
        (values.secondary_color + stamp[3] * d.stamp_secondary_jitter + stroke[3] * d.stroke_secondary_jitter)
            .clamp(0.0, 1.0);
    let sec = d.secondary_color_rgba_linear;
    let mut linear = [0, 1, 2].map(|i| mix_color(primary[i], sec[i], secondary_mix));
    let hue = values.hue + stamp[0] * d.stamp_hue_jitter + stroke[0] * d.stroke_hue_jitter;
    let sat = values.saturation + stamp[1] * d.stamp_saturation_jitter + stroke[1] * d.stroke_saturation_jitter;
    let lit = values.lightness + stamp[2] * d.stamp_lightness_jitter + stroke[2] * d.stroke_lightness_jitter;
    if hue != 0.0 || sat != 0.0 || lit != 0.0 {
        let encoded = linear.map(|v| space.encode(f64::from(v)));
        let (low, high) = (encoded.into_iter().fold(0.0_f64, f64::min), encoded.into_iter().fold(1.0_f64, f64::max));
        let span = high - low;
        let (h, s, l) = rgb_to_hsl(encoded.map(|v| (v - low) / span));
        let rgb = hsl_to_rgb((h + f64::from(hue)).rem_euclid(1.0), (s + f64::from(sat)).clamp(0.0, 1.0),
            (l + f64::from(lit)).clamp(0.0, 1.0));
        linear = rgb.map(|v| space.decode(v * span + low) as f32);
    }
    [linear[0], linear[1], linear[2], mix_color(primary[3], sec[3], secondary_mix) * values.opacity.clamp(0.0, 1.0)]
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
    (value as f64 / u32::MAX as f64) as f32
}

#[cfg(test)]
#[path = "brush/color_tests.rs"]
mod color_tests;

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
        live.append_points(&stroke.points, &brush, true, &mut dabs);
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
        let mut strokes=Vec::new();
        for accumulation in [layer_core::BrushAccumulation::Uniform,layer_core::BrushAccumulation::Flow] {
            brush.rendering.accumulation=accumulation;
            let mut generator=DabGenerator::default();
            let mut dabs=Vec::new();
            for i in 0..=2000 {
                let angle=i as f32*0.01;
                let mut sample=crate::test_support::point(175.*angle.cos(),30.*angle.sin(),1.,i*4_000);
                sample.tilt=[std::f32::consts::FRAC_PI_4,0.];
                generator.append(sample,&brush,&mut dabs);
            }
            generator.finish(&brush,&mut dabs);
            strokes.push(dabs);
        }
        let completions=strokes[1].iter().filter(|d|d.is_completion()).count();
        assert!(completions>2 && completions<=24,
            "{completions} corrections for {} ordinary segments",strokes[0].len());
        let ordinary:Vec<_>=strokes[1].iter().copied().filter(|d|!d.is_completion()).collect();
        assert!(ordinary.len() <= strokes[0].len());
        assert_eq!(
            ordinary.last().unwrap().center,
            strokes[0].last().unwrap().center
        );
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
        taper_prediction(&mut ordinary, origin, 1., true);
        taper_prediction(&mut prefixed, origin, 1., true);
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
        taper_prediction(&mut dabs, Point::default(), 1., true);
        taper_prediction(&mut alternate, Point::default(), 1., true);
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
            assert_eq!(
                generator.pending_contacts, control.pending_contacts,
                "{preset:?}"
            );
        }
    }

    #[test]
    fn cursor_reuses_shape_dynamics_without_advancing_paint_randomness() {
        let mut brush = BrushSnapshot::default();
        brush.shape.rotation_jitter = 0.7;
        brush.shape.size_jitter = 0.3;
        brush.shape.flip_x_probability = 0.6;
        brush.shape.count = 3;
        brush.aspect = 2.5;
        brush.angle_radians = 0.4;
        let mut paint = DabGenerator::default();
        paint.reset_for_stroke(StrokeId(29), &brush);
        let mut cursor = paint.clone();
        let sample = point(20.0, 0.4, 0);
        let expected = cursor.cursor_contacts(sample, &brush);
        assert_eq!(cursor.cursor_contacts(sample, &brush), expected);
        let mut actual = Vec::new();
        paint.append(sample, &brush, &mut actual);
        assert_eq!(actual, expected);
        assert_eq!(actual.len(), 3);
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
                motion: [0.0; 2],
                color_rgba_linear: [0.0, 0.0, 0.0, 1.0],
                flow: 1.0,
                hardness: 1.0,
                texture_sign: [1.0; 2],
                material: [0.0; 4],
                previous: [0.0; 4],
                contact: [0.0; 4],
                previous_contact: [0.0; 4],
            },
        );
        assert_eq!(damage.min, Point { x: 18.0, y: 19.0 });
        assert_eq!(damage.max, Point { x: 22.0, y: 41.0 });
    }

    fn bristle_generator(twist: bool) -> (layer_core::BrushSnapshot, DabGenerator) {
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::BristlePaintbrush);
        let mut generator = DabGenerator::default();
        generator.reset_for_stroke(StrokeId(7), &brush);
        generator.set_barrel_twist(twist);
        (brush, generator)
    }

    #[test]
    fn a_hovering_fan_outlines_its_full_contact() {
        let (brush, mut generator) = bristle_generator(false);
        let mut hover = point(40., 1., 0);
        hover.tilt = [0.5, 0.2];
        let outline = generator.cursor_contacts(hover, &brush);
        assert_eq!(outline.len(), 1);
        assert_eq!(outline[0].texture_sign, [1.; 2], "the outline is never flipped or collapsed");
        assert!(outline[0].radii[0] > 1. && outline[0].radii[1] > outline[0].radii[0]);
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

    #[test]
    fn a_held_fan_spreads_with_pressure_and_rolls_through_short_arcs() {
        let (mut brush, mut generator) = bristle_generator(true);
        brush.stabilization.strength = 0.03;
        let mut dabs = Vec::new();
        let mut light = point(0., 0.05, 0);
        light.twist = 0.02;
        generator.append(light, &brush, &mut dabs);
        let light_width = generator.last_contact.unwrap().radii[1];
        let mut heavy = light;
        heavy.pressure = 0.9;
        heavy.elapsed_micros = 10_000;
        generator.append(heavy, &brush, &mut dabs);
        let heavy_width = generator.last_contact.unwrap().radii[1];
        assert!(heavy_width > light_width * 1.15, "pressure spreads the fan");
        assert!(heavy_width < light_width * 1.6, "without changing its size as much as its paint");
        dabs.clear();
        let mut rolled = heavy;
        rolled.twist = std::f32::consts::FRAC_PI_2;
        for step in 2..=20 {
            rolled.elapsed_micros = step * 10_000;
            generator.append(rolled, &brush, &mut dabs);
        }
        assert!(dabs.len() > 4, "a held roll sweeps arcs no longer than the contact depth");
        for pair in dabs.windows(2) {
            let turn = (pair[0].rotation[0] * pair[1].rotation[1] - pair[0].rotation[1] * pair[1].rotation[0]).asin();
            assert!(turn.abs() * pair[1].radii[1] <= pair[1].radii[0] * 1.01);
            assert_eq!(pair[1].previous[2..], pair[0].rotation);
        }
        let last = dabs.last().unwrap();
        assert!(last.rotation[0].abs() < 0.05 && last.rotation[1] > 0.99, "the fan settles on the barrel angle");
        let mut a = generator.characterize(rolled);
        let mut b = a;
        a.point.twist = std::f32::consts::TAU - 0.02;
        b.point.twist = 0.02;
        let middle = interpolate(a, b, 0.5);
        assert!(middle.point.twist.sin().abs() < 0.001, "wrap must take the short arc");
    }

    #[test]
    fn leaning_a_clumped_fan_bears_on_the_paper_like_pressing_it() {
        let pose = |groups: u8, pressure: f32, tilt: [f32; 2]| {
            let (mut brush, mut generator) = bristle_generator(false);
            brush.contact.as_mut().unwrap().bristles.as_mut().unwrap().groups = groups;
            let mut sample = point(0., pressure, 0);
            sample.tilt = tilt;
            generator.append(sample, &brush, &mut Vec::new());
            generator.last_contact.unwrap()
        };
        let leans = [[0., 0.], [std::f32::consts::FRAC_PI_4, 0.], [1.22, 0.]];
        let plain = leans.map(|tilt| pose(0, 0.2, tilt));
        let clumped = leans.map(|tilt| pose(5, 0.2, tilt));
        assert_eq!(clumped[0], plain[0], "without a lean clumps change nothing about the fan");
        for (plain, clumped) in plain.iter().zip(&clumped) {
            assert_eq!(plain.contact[0], 0.2, "an even fan keeps the pen pressure");
            assert_eq!(clumped.radii[0], plain.radii[0], "the lean deepens both fans alike");
        }
        for pair in clumped.windows(2) {
            assert!(pair[1].contact[0] > pair[0].contact[0] + 0.1, "leaning bears down harder: {:?}", clumped.map(|d| d.contact[0]));
            assert!(pair[1].radii[1] > pair[0].radii[1], "and spreads the hairs");
        }
        assert!(clumped[2].contact[0] < 1., "a light lean never bears as hard as a full press");
        assert_eq!(pose(5, 1., [1.22, 0.]).contact[0], 1.);
    }

    #[test]
    fn a_measured_barrel_sets_the_fan_while_an_unmeasured_one_faces_the_lean() {
        let pose = |twist: bool, tilt: [f32; 2], roll: f32| {
            let (brush, mut generator) = bristle_generator(twist);
            let mut sample = point(0., 0.7, 0);
            sample.tilt = tilt;
            sample.twist = roll;
            let mut dabs = Vec::new();
            generator.append(sample, &brush, &mut dabs);
            generator.last_contact.unwrap()
        };
        let facing = pose(false, [0., 0.9], 1.3);
        assert!((facing.rotation[1].atan2(facing.rotation[0]) - std::f32::consts::FRAC_PI_2).abs() < 0.001);
        let upright = pose(true, [0.; 2], 1.3);
        assert!((upright.rotation[1].atan2(upright.rotation[0]) - 1.3).abs() < 0.001);
        let flat = pose(true, [1.1, 0.], 0.);
        let edge = pose(true, [1.1, 0.], std::f32::consts::FRAC_PI_2);
        assert!(edge.radii[1] < flat.radii[1] * 0.5, "rolling a leaning fan foreshortens it");
        let opposite = pose(true, [1.1, 0.], -std::f32::consts::FRAC_PI_2);
        assert!(edge.contact[1] > 0.5 && opposite.contact[1] < -0.5, "opposite rolls lift opposite edges");
        assert_eq!(flat.contact[1], 0.);
    }

    #[test]
    fn moving_across_the_fan_does_not_rotate_it_to_follow_the_path() {
        let (brush, _) = bristle_generator(false);
        let ending_pose = |across: bool| {
            let mut generator = DabGenerator::default();
            let mut dabs = Vec::new();
            for i in 0..20 {
                let mut sample = point(i as f32 * 30., 0.55, i * 4_000);
                sample.tilt = [0.6, 0.];
                if across { std::mem::swap(&mut sample.position.x, &mut sample.position.y); }
                generator.append(sample, &brush, &mut dabs);
            }
            generator.finish(&brush, &mut dabs);
            *dabs.last().unwrap()
        };
        let along = ending_pose(false);
        let across = ending_pose(true);
        assert_eq!(along.rotation, across.rotation);
        assert_eq!(along.radii, across.radii);
        assert_ne!(along.center, across.center);
        let off_axis = |angle: f32| angle.abs().min(std::f32::consts::PI - angle.abs());
        assert!(off_axis(along.texture_sign[1]) < 0.2, "{:?}", along.texture_sign);
        assert!((off_axis(across.texture_sign[1]) - std::f32::consts::FRAC_PI_2).abs() < 0.2, "{:?}", across.texture_sign);
    }

    #[test]
    fn a_drag_streaks_its_first_spans_along_its_travel() {
        let (mut brush, mut generator) = bristle_generator(true);
        brush.diameter = 60.;
        let mut dabs = Vec::new();
        for i in 0..=60 {
            let mut sample = point(0., (i as f32 / 10.).min(1.) * 0.7, i * 4_000);
            sample.position.y = (i as f32 - 20.).max(0.) * 2.;
            generator.append(sample, &brush, &mut dabs);
            if i == 20 {
                assert!(dabs.is_empty(), "a pressed fan may still be a tap");
                let mut preview = Vec::new();
                generator.clone().flush_contact(&brush, &mut preview);
                assert!(preview.len() > 1, "the preview shows it meanwhile");
            }
        }
        assert!(dabs.len() > 10);
        for dab in &dabs {
            assert_eq!([dab.material[1], dab.material[3]], [1.; 2], "every span of a drag streaks");
            for angle in dab.texture_sign {
                assert!((angle.abs() - std::f32::consts::FRAC_PI_2).abs() < 0.2, "streaks follow the sideways drag: {angle}");
            }
        }
        for pair in dabs.windows(2) {
            assert_eq!(pair[1].texture_sign[0], pair[0].texture_sign[1]);
        }
    }

    #[test]
    fn a_jittery_tap_keeps_its_imprint() {
        let (brush, mut generator) = bristle_generator(true);
        let mut dabs = Vec::new();
        for i in 0..12 {
            let jitter = |salt: f32| ((i as f32 * 12.9898 + salt).sin() * 43758.547).fract() - 0.5;
            let mut sample = point(610. + jitter(1.) * 1.5, (i as f32 / 11. * std::f32::consts::PI).sin().max(0.).sqrt(), i * 4_166);
            sample.position.y = 130. + jitter(7.) * 1.5;
            sample.twist = 0.4 + jitter(3.) * 0.05;
            generator.append(sample, &brush, &mut dabs);
        }
        assert!(dabs.is_empty(), "a stroke waits until it is a tap or a drag");
        generator.finish(&brush, &mut dabs);
        assert_eq!(dabs.pop().unwrap().material[0], FAN_LIFT);
        assert!(dabs.len() > 4);
        for dab in &dabs {
            assert_eq!([dab.material[0], dab.material[1], dab.material[3]], [0.; 3], "a tap leaves an imprint");
        }
        for dab in &dabs {
            for angle in dab.texture_sign {
                let off_axis = angle.abs().min(std::f32::consts::PI - angle.abs());
                assert!(off_axis < 0.5, "jitter must not turn a tap's texture off its hairs: {angle}");
            }
        }
    }

    #[test]
    fn a_fan_lifts_off_the_paper_where_it_last_rested() {
        let (mut brush, mut generator) = bristle_generator(true);
        brush.diameter = 40.;
        let mut dabs = Vec::new();
        for i in 0..=80 {
            generator.append(point(i as f32 * 4., 0.7, i * 4_000), &brush, &mut dabs);
        }
        generator.finish(&brush, &mut dabs);
        let (lift, last) = (dabs[dabs.len() - 1], dabs[dabs.len() - 2]);
        assert!(dabs[..dabs.len() - 1].iter().all(|d| d.material[0] != FAN_LIFT));
        assert_eq!(lift.material[0], FAN_LIFT);
        assert_eq!((lift.center, lift.radii, lift.rotation, lift.contact), (last.center, last.radii, last.rotation, last.contact));
        assert_eq!(lift.motion, [0.; 2], "the fan lifts where it stopped");
        assert_eq!(lift.previous, [last.radii[0], last.radii[1], last.rotation[0], last.rotation[1]]);
        assert_eq!(lift.texture_sign, [last.texture_sign[1]; 2]);

        let (brush, mut generator) = bristle_generator(true);
        let mut tap = Vec::new();
        generator.append(point(10., 0.5, 0), &brush, &mut tap);
        generator.finish(&brush, &mut tap);
        assert_eq!(tap.len(), 2);
        assert_eq!(tap[1].material[0], FAN_LIFT, "a tap lifts its imprint");
    }

    #[test]
    fn a_fan_lifts_its_hair_tips_toward_its_last_travel_after_a_reversal() {
        let lift_after = |path: &[f32]| {
            let (mut brush, mut generator) = bristle_generator(true);
            brush.diameter = 256.;
            brush.contact.as_mut().unwrap().bristles.as_mut().unwrap().groups = 5;
            let mut dabs = Vec::new();
            for (i, &x) in path.iter().enumerate() {
                generator.append(point(x, 0.7, i as u32 * 4_000), &brush, &mut dabs);
            }
            generator.finish(&brush, &mut dabs);
            let lift = dabs.pop().unwrap();
            assert_eq!(lift.material[..2], [FAN_LIFT, 1.]);
            lift
        };
        let forward: Vec<f32> = (0..=16).map(|i| i as f32 * 16.).collect();
        let reversed: Vec<f32> = forward.iter().copied().chain((1..=24).map(|i| 256. - i as f32 * 16.)).collect();
        let stopped: Vec<f32> = reversed.iter().copied().chain([-128.; 6]).collect();
        for (path, travel) in [(&forward, 1.), (&reversed, -1.), (&stopped, -1.)] {
            let lift = lift_after(path);
            let leaving = lift.texture_sign[0].cos() * lift.rotation[0] * travel;
            assert!(leaving > 0.5, "the tips leave toward the last travel {travel}: {:?} {:?}", lift.texture_sign, lift.rotation);
        }
        assert!(lift_after(&reversed).texture_sign[1].cos() * lift_after(&forward).texture_sign[1].cos() > 0.,
            "the streak axis keeps its sense through the reversal");
    }

    #[test]
    fn quick_reversals_keep_the_streaks_on_the_axis_of_travel() {
        let (mut brush, mut generator) = bristle_generator(true);
        brush.diameter = 60.;
        let mut dabs = Vec::new();
        for i in 0..=240 {
            let phase = (i as f32 / 30.).fract();
            let x = 200. + 50. * (1. - (2. * phase - 1.).abs());
            let mut sample = point(x + i as f32 * 0.2, 0.7, i * 4_000);
            sample.position.y = 30. * (i as f32 * 0.02).sin();
            generator.append(sample, &brush, &mut dabs);
        }
        dabs.retain(|d| d.material[0] != FAN_LIFT);
        let turns: Vec<f32> = dabs
            .iter()
            .map(|d| (d.texture_sign[1] - d.texture_sign[0] + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI)
            .collect();
        assert!(turns.iter().all(|t| t.abs() < 0.5), "a reversal swung the streaks across the stroke within a span: {turns:?}");
        for pair in dabs.windows(2) {
            assert_eq!(pair[1].texture_sign[0], pair[0].texture_sign[1]);
        }
    }

    #[test]
    fn fan_contacts_chain_through_turns_and_the_lift() {
        let (mut brush, mut generator) = bristle_generator(false);
        brush.diameter = 30.;
        let mut dabs = Vec::new();
        for i in 0..=120 {
            let t = i as f32 / 120.;
            let mut sample = point(t * 240., 0.8, i * 4_000);
            sample.position.y = 5. * (t * std::f32::consts::PI).sin();
            generator.append(sample, &brush, &mut dabs);
        }
        generator.finish(&brush, &mut dabs);
        dabs.retain(|d| d.material[0] != FAN_LIFT);
        assert!(dabs.iter().all(|d| d.rotation[0] > 0.99), "the fan keeps its frame across turns");
        for pair in dabs.windows(2) {
            let start = [pair[1].center.x - pair[1].motion[0], pair[1].center.y - pair[1].motion[1]];
            assert!((start[0] - pair[0].center.x).abs() < 0.001 && (start[1] - pair[0].center.y).abs() < 0.001);
            assert_eq!(pair[1].previous_contact, pair[0].contact);
            assert_eq!(pair[1].texture_sign[0], pair[0].texture_sign[1], "spans share their heading at each join");
        }
        let heading = dabs[dabs.len() / 2].texture_sign[1];
        assert!(heading.abs() < 0.2, "the stroke travels along the hairs: {heading}");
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
                    curve: BrushCurve::LINEAR,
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
                curve: BrushCurve::LINEAR,
            },
            BrushMapping {
                sensor: BrushSensor::StrokeRandom,
                target: BrushTarget::Opacity,
                combine: BrushCombine::Replace,
                input_min: 0.0,
                input_max: 1.0,
                output_scale: 0.5,
                output_bias: 0.5,
                curve: BrushCurve::LINEAR,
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
                if !dabs.is_empty() { first = first.or(Some(i)); }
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
            assert!(steady.iter().all(|dab| !dab.reloads_paint()), "{preset:?}: a clean start keeps its paint");
            for wobble in [[[0.0, 0.0], [-1.0, 0.0], [-2.0, 0.0]], [[0.0, 0.0], [0.0, 1.0], [0.0, 2.0]]] {
                let (dabs, first) = stroke(&brush, &wobble);
                assert!(first <= on_time, "{preset:?}: the first mark waits for sample {first} after {wobble:?}, not {on_time}");
                let copies = dabs.iter().take_while(|dab| !dab.reloads_paint()).count();
                assert_eq!(dabs.iter().filter(|dab| dab.reloads_paint()).count(), 1, "{preset:?} after {wobble:?}");
                for (dab, steady) in dabs.iter().zip(&steady).skip(copies) {
                    let turn = apart(dab, steady);
                    assert!(turn.abs() < 15.0, "{preset:?} is turned {turn} degrees after {wobble:?}");
                }
            }
        }
        assert!(turning > 0);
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

    fn dual_brush(mode: Option<layer_core::SecondTipMode>, follow: f32) -> BrushSnapshot {
        BrushSnapshot {
            diameter: 20.0,
            mappings: std::sync::Arc::from([]),
            second_tip: mode.map(|mode| layer_core::BrushSecondTip {
                mode,
                size: 0.5,
                spacing: 0.5,
                follow,
                tip: layer_core::BrushTip::Mask(layer_core::AssetId::from("test:second")),
                ..Default::default()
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
        for mode in [layer_core::SecondTipMode::Off, layer_core::SecondTipMode::Color] {
            let (dabs, hits) = dual_stroke(&dual_brush(Some(mode), 0.0), 10.0);
            assert_eq!(dabs, plain, "{mode:?}");
            assert!(hits.is_empty(), "{mode:?} lays no path hits");
        }
        let (dabs, hits) = dual_stroke(&dual_brush(Some(layer_core::SecondTipMode::Multiply), 0.0), 10.0);
        assert_eq!(dabs, plain, "the second tip never touches the first tip's dabs or random sequence");
        assert!(dabs.iter().all(|dab| !dab.is_second_tip()));
        assert_eq!(hits.len(), 21, "a hit every 5 px over 100 px, starting at pen-down");
        for (i, hit) in hits.iter().enumerate() {
            assert!(hit.is_second_tip());
            assert!((hit.center.x - (10.0 + 5.0 * i as f32)).abs() < 1e-3 && hit.center.y == 50.0, "hit {i} at {:?}", hit.center);
            assert_eq!(hit.radii, [5.0, 5.0]);
            assert!((hit.contact[2] - 5.0 * i as f32 / 20.0).abs() < 1e-4, "hit {i} distance {}", hit.contact[2]);
        }
    }

    #[test]
    fn second_tip_hits_do_not_depend_on_how_densely_the_pen_is_sampled() {
        let brush = dual_brush(Some(layer_core::SecondTipMode::Multiply), 0.0);
        let (_, coarse) = dual_stroke(&brush, 10.0);
        let (_, fine) = dual_stroke(&brush, 2.5);
        assert_eq!(coarse.len(), fine.len());
        for (a, b) in coarse.iter().zip(&fine) {
            assert!((a.center.x - b.center.x).abs() < 1e-3 && (a.contact[2] - b.contact[2]).abs() < 1e-4, "{:?} != {:?}", a.center, b.center);
        }
    }

    #[test]
    fn a_direction_following_second_tip_waits_for_a_heading_like_the_first_tip() {
        let brush = dual_brush(Some(layer_core::SecondTipMode::Multiply), 1.0);
        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(8), &brush);
        let (mut dabs, mut hits) = (Vec::new(), Vec::new());
        for held in 0..3u32 {
            generator.append(crate::test_support::point(100.0, 100.0, 0.8, held * 50_000), &brush, &mut dabs);
            generator.drain_second(&mut hits);
        }
        assert!(dabs.is_empty() && hits.is_empty(), "nothing is laid while the pen rests");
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
            curve: BrushCurve::LINEAR,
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
            curve: BrushCurve::LINEAR,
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
            curve: layer_core::BrushCurve::LINEAR,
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
        tip.preview_ordered(&mut scratch, &[], &[], &ordered, &mut preview);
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
        tip_x.preview_ordered(&mut scratch, &[], &[crate::test_support::point(120.0, 40.0, 0.9, 17 * 4_167)], &active, &mut preview_x);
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
            g.append_points(&stroke.points, &stroke.brush, stroke.pen_up, &mut d);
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
    fn ink_breakup_scales_with_resolved_diameter_and_preserves_short_bursts() {
        let mut small = layer_core::default_brush(layer_core::DefaultBrushPreset::Fude);
        small.diameter = 40.0;
        small.stabilization.strength = 0.0;
        small.taper.mode = layer_core::TaperMode::Off;
        small.contact.as_mut().unwrap().breakup = 0.6;
        small.contact.as_mut().unwrap().breakup_speed = 8.0;

        let mut large = small.clone();
        large.diameter = 80.0;

        let make_dabs = |brush: &BrushSnapshot, points: Vec<StrokePoint>| {
            let stroke = layer_core::Stroke::new(
                StrokeId(801),
                layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
                layer_core::StrokeTool::Brush,
                brush.clone(),
                points,
            )
            .unwrap();
            let mut dabs = Vec::new();
            DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
            dabs
        };

        let run_speed = |brush: &BrushSnapshot, speed_px_s: f32, pressure: f32| {
            let steps = 100u32;
            let dt_us = 4_000u32;
            let step_px = speed_px_s * (dt_us as f32 * 1e-6);
            let points = (0..=steps)
                .map(|i| crate::test_support::point(20.0 + step_px * i as f32, 60.0, pressure, i * dt_us))
                .collect();
            make_dabs(brush, points).last().unwrap().material[1]
        };

        let b_small = run_speed(&small, 4.0 * 40.0, 0.9);
        let b_large = run_speed(&large, 4.0 * 80.0, 0.9);
        let b_light = run_speed(&large, 4.0 * 80.0, 0.25);
        assert!(b_small > 0.15 && b_small < 0.55, "mid-range breakup: {b_small}");
        assert!((b_small - b_large).abs() < 1e-3, "speed scales with resolved diameter: {b_small} vs {b_large}");
        assert!((b_large - b_light).abs() < 1e-3, "speed threshold is pressure-independent: {b_large} vs {b_light}");

        let mut burst = large.clone();
        burst.diameter = 80.0;
        let mut burst_points = vec![
            crate::test_support::point(20.0, 60.0, 0.8, 0),
            crate::test_support::point(24.0, 60.0, 0.8, 120_000),
            crate::test_support::point(38.0, 60.0, 0.8, 125_000),
            crate::test_support::point(52.0, 60.0, 0.8, 130_000),
        ];
        for i in 1..=11u32 {
            burst_points.push(crate::test_support::point(52.0 + 16.0 * i as f32, 60.0, 0.8, 130_000 + i * 200_000));
        }
        let mut burst_off = burst.clone();
        burst_off.contact.as_mut().unwrap().breakup = 0.0;
        let dabs_on = make_dabs(&burst, burst_points.clone());
        let dabs_off = make_dabs(&burst_off, burst_points);
        let peak_on = dabs_on.iter().map(|d| d.material[1]).fold(0.0_f32, f32::max);
        assert!(peak_on > 0.14, "short burst inside one footprint retains peak breakup: {dabs_on:?}");
        assert!(dabs_on.len() > dabs_off.len(), "simplifier keeps breakup burst vertices ({} vs {})", dabs_on.len(), dabs_off.len());
        assert!(dabs_on.last().unwrap().material[1] < 0.05, "slow tail recovers after burst");
    }

    #[test]
    fn ink_breakup_links_previous_values_through_spans_tapers_and_extensions() {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Fude);
        brush.diameter = 60.0;
        brush.stabilization.strength = 0.0;
        brush.taper.mode = layer_core::TaperMode::Fixed;
        brush.taper.fixed_widths = [4.0, 4.0];
        brush.contact.as_mut().unwrap().breakup = 0.65;
        brush.contact.as_mut().unwrap().breakup_speed = 8.0;

        let mut points = Vec::new();
        let mut x = 20.0_f32;
        let mut t = 0u32;
        points.push(crate::test_support::point(x, 80.0, 0.85, t));
        for _ in 0..15 {
            x += 12.0;
            t += 120_000;
            points.push(crate::test_support::point(x, 80.0, 0.85, t));
        }
        for _ in 0..25 {
            x += 18.0;
            t += 10_000;
            points.push(crate::test_support::point(x, 80.0, 0.85, t));
        }
        for _ in 0..15 {
            x += 10.0;
            t += 120_000;
            points.push(crate::test_support::point(x, 80.0, 0.85, t));
        }
        let stroke = layer_core::Stroke::new(
            StrokeId(802),
            layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
            layer_core::StrokeTool::Brush,
            brush.clone(),
            points.clone(),
        )
        .unwrap();
        let mut dabs = Vec::new();
        DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
        assert!(dabs.len() > 10);
        assert_eq!(dabs[0].contact[2], 0.0);
        for pair in dabs.windows(2) {
            assert_eq!(pair[1].material[2], pair[0].material[1], "previous breakup carries across every span join");
            let prev_len = pair[0].motion[0].hypot(pair[0].motion[1]);
            if prev_len > 1e-4 {
                let heading = [pair[1].previous_contact[1], pair[1].previous_contact[3]];
                assert!(
                    (heading[0] - pair[0].motion[0] / prev_len).abs() < 1e-4
                        && (heading[1] - pair[0].motion[1] / prev_len).abs() < 1e-4,
                    "incoming heading carried across span join: {heading:?} vs {:?}",
                    pair[0].motion
                );
            }
        }

        let preview = taper::landing_preview(&brush, &dabs, 1.0);
        for pair in preview.windows(2) {
            assert_eq!(pair[1].material[2], pair[0].material[1], "landing_preview preserves previous breakup");
        }

        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(803), &brush);
        let mut live = Vec::new();
        for &p in &points[..30] {
            generator.append(p, &brush, &mut live);
        }
        let last = *live.last().unwrap();
        let mut ext = Vec::new();
        generator.reach_endpoint(Point { x: last.center.x + 25.0, y: last.center.y }, 0, true, &brush, &mut ext);
        assert_eq!(ext.len(), 1);
        assert_eq!(ext[0].material[2], last.material[1], "reach_endpoint carries previous breakup");
        assert_eq!(ext[0].material[1], last.material[1]);
    }

    #[test]
    fn ink_breakup_off_keeps_wet_blend_relief_fan_and_ink_dab_layouts_unchanged() {
        let points: Vec<StrokePoint> = (0..12)
            .map(|i| StrokePoint {
                position: Point { x: 20.0 + 18.0 * i as f32, y: 60.0 + (i as f32 * 0.4).sin() * 6.0 },
                pressure: 0.75,
                tilt: [0.3, 0.1],
                twist: 0.2 * i as f32,
                elapsed_micros: i * 10_000,
            })
            .collect();
        for preset in [
            layer_core::DefaultBrushPreset::RoughGPen,
            layer_core::DefaultBrushPreset::Fude,
            layer_core::DefaultBrushPreset::FlyingWhite,
            layer_core::DefaultBrushPreset::WetRound,
            layer_core::DefaultBrushPreset::Smudge,
            layer_core::DefaultBrushPreset::Pencil,
            layer_core::DefaultBrushPreset::BristlePaintbrush,
        ] {
            let mut brush = layer_core::default_brush(preset);
            brush.stabilization.strength = 0.0;
            brush.taper.mode = layer_core::TaperMode::Off;
            assert!(!brush.contact_breakup_active(), "{preset:?}");
            let stroke = layer_core::Stroke::new(
                StrokeId(804),
                layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
                layer_core::StrokeTool::Brush,
                brush.clone(),
                points.clone(),
            )
            .unwrap();
            let mut dabs = Vec::new();
            DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
            assert!(!dabs.is_empty(), "{preset:?}");
            match preset {
                layer_core::DefaultBrushPreset::WetRound => {
                    assert!(dabs.iter().any(|d| d.material[1] > 0.0 && d.material[2] > 0.0));
                }
                layer_core::DefaultBrushPreset::Smudge => {
                    assert!(dabs.iter().all(|d| (d.material[1] - brush.wet_mix.pull).abs() < 1e-4));
                }
                layer_core::DefaultBrushPreset::Pencil => {
                    assert!(dabs.iter().all(|d| d.material[1] == 0.0 && d.material[2] == 1.0));
                }
                layer_core::DefaultBrushPreset::BristlePaintbrush => {
                    assert!(dabs.iter().any(|d| d.material[1] == 1.0 || d.material[2] == 1.0));
                }
                _ => {
                    assert!(
                        dabs.iter().all(|d| d.material[1] == 0.0 && d.material[2] == 1.0),
                        "{preset:?} off layout keeps material.yz = [0, 1]: {:?}",
                        dabs[0].material
                    );
                }
            }
        }
    }

    #[test]
    fn ink_breakup_stays_inactive_and_matches_off_generation_for_one_sided_and_ordered() {
        let points: Vec<StrokePoint> = (0..18)
            .map(|i| StrokePoint {
                position: Point { x: 24.0 + 18.0 * i as f32, y: 64.0 },
                pressure: 0.3 + 0.7 * (i as f32 / 17.0),
                tilt: [0.0, 0.0],
                twist: 0.0,
                elapsed_micros: i * 4_000,
            })
            .collect();
        for (label, configure) in [
            ("one_sided", (|b: &mut BrushSnapshot| {
                b.shape.amplitude_law = layer_core::AmplitudeLaw::OneSided;
                b.mappings = vec![layer_core::BrushMapping {
                    sensor: layer_core::BrushSensor::Pressure,
                    target: layer_core::BrushTarget::Flow,
                    combine: layer_core::BrushCombine::Multiply,
                    input_min: 0.0,
                    input_max: 1.0,
                    output_scale: 0.8,
                    output_bias: 0.0,
                    curve: layer_core::BrushCurve::LINEAR,
                }]
                .into();
            }) as fn(&mut BrushSnapshot)),
            ("ordered", (|b: &mut BrushSnapshot| {
                b.stabilization.filter = layer_core::InputFilter::Ordered;
            }) as fn(&mut BrushSnapshot)),
        ] {
            let mut off = layer_core::default_brush(layer_core::DefaultBrushPreset::Fude);
            off.stabilization.strength = 0.0;
            off.taper.mode = layer_core::TaperMode::Off;
            configure(&mut off);
            off.validate().unwrap();
            let mut with_breakup = off.clone();
            with_breakup.contact.as_mut().unwrap().breakup = 0.6;
            with_breakup.contact.as_mut().unwrap().breakup_speed = 8.0;
            assert!(!off.supports_contact_breakup(), "{label}");
            assert!(!with_breakup.supports_contact_breakup(), "{label}");
            assert!(!with_breakup.contact_breakup_active(), "{label}");
            assert!(with_breakup.validate().is_err(), "{label}");

            let run = |brush: &BrushSnapshot| -> Vec<Dab> {
                let mut generator = DabGenerator::new(RgbSpace::Srgb);
                generator.reset_for_stroke(StrokeId(805), brush);
                let mut dabs = Vec::new();
                generator.append_points(&points, brush, true, &mut dabs);
                generator.finish(brush, &mut dabs);
                dabs
            };
            let off_dabs = run(&off);
            let on_dabs = run(&with_breakup);
            assert!(!off_dabs.is_empty(), "{label}");
            assert_eq!(on_dabs, off_dabs, "{label} generation must stay identical to breakup off");
            assert!(
                on_dabs.iter().all(|d| d.material[1] == 0.0 && d.material[2] == 1.0),
                "{label} must not write breakup lanes"
            );

            let style = layer_render::DabStyle::for_brush(&with_breakup, layer_core::StrokeTool::Brush);
            assert!(!style.contact_breakup_active(), "{label} style agreement");
            assert_eq!(style.contact.unwrap().breakup, 0.0, "{label} style zeroes inactive breakup");
            assert_eq!(with_breakup.contact.unwrap().breakup, 0.6, "{label} retains stored breakup");
        }
    }

    #[test]
    fn ink_breakup_rear_profile_matches_polyline_across_shapes() {
        let unpack_pair = |packed: f32| -> (f32, f32) {
            let hi = (packed / 2048.0).floor();
            let lo = packed - hi * 2048.0;
            (hi / 2047.0, lo / 2047.0)
        };
        let eval_dab_rear = |dab: &Dab, back: f32| -> (u32, f32, f32) {
            let r_code = (dab.contact[1] / 2048.0).floor() as u32;
            let b0 = dab.material[2];
            if r_code == 0 {
                return (0, 0.0, b0);
            }
            let r_q = decode_rear_reach(r_code);
            let (t1, b1) = unpack_pair(dab.material[0]);
            let (t2, b2) = unpack_pair(dab.material[3]);
            let bf = (dab.contact[1] - (r_code as f32) * 2048.0) / 2047.0;
            let t = (back / r_q).clamp(0.0, 1.0);
            let val = if t <= 0.0 {
                b0
            } else if t <= t1 {
                if t1 > 0.0 { b0 + (b1 - b0) * (t / t1) } else { b1 }
            } else if t <= t2 {
                let dt = t2 - t1;
                if dt > 0.0 { b1 + (b2 - b1) * ((t - t1) / dt) } else { b2 }
            } else {
                let dt = 1.0 - t2;
                if dt > 0.0 { b2 + (bf - b2) * ((t - t2) / dt) } else { bf }
            };
            (r_code, r_q, val)
        };

        let dab_rear_reach = |dab: &Dab, max_boundary: f32, inv_diameter: f32| -> f32 {
            let (orient, start_heading) = dab_start_frame(dab);
            ellipse_reach([dab.previous[0], dab.previous[1]], orient, start_heading) * max_boundary * inv_diameter
        };
        for code in 0u32..=2047 {
            let exp = code >> 7;
            let mant = code & 0x7f;
            let expected = if code == 0 {
                0.0
            } else if exp == 0 {
                mant as f32 / 4096.0
            } else {
                (1.0 + mant as f32 / 128.0) * 2.0_f32.powi(exp as i32 - 6)
            };
            assert_eq!(decode_rear_reach(code).to_bits(), expected.to_bits(), "code={code}");
            if code > 0 {
                let (enc, dec) = encode_rear_reach_ceil(expected);
                assert_eq!(enc, code, "exact roundtrip code={code}");
                assert_eq!(dec.to_bits(), expected.to_bits());
                if code < 2047 {
                    let mid = 0.5 * (expected + decode_rear_reach(code + 1));
                    let (enc_mid, dec_mid) = encode_rear_reach_ceil(mid);
                    assert_eq!(enc_mid, code + 1, "ceil midpoint after code={code}");
                    assert!(dec_mid >= mid);
                }
            }
        }

        let mut fude = layer_core::default_brush(layer_core::DefaultBrushPreset::Fude);
        fude.diameter = 64.0;
        fude.stabilization.strength = 0.0;
        fude.taper.mode = layer_core::TaperMode::Off;
        fude.contact.as_mut().unwrap().breakup = 0.6;
        fude.contact.as_mut().unwrap().breakup_speed = 8.0;
        let resp = BreakupResponse::new(&fude, 1.0);

        let make_dab = |s_prev: f32, s_curr: f32, b_prev: f32, b_curr: f32, r_px: f32| -> Dab {
            Dab {
                center: Point { x: s_curr * 64.0, y: 64.0 },
                radii: [r_px, r_px],
                rotation: [1.0, 0.0],
                motion: [(s_curr - s_prev) * 64.0, 0.0],
                color_rgba_linear: [0.0, 0.0, 0.0, 1.0],
                flow: 1.0,
                hardness: 0.97,
                texture_sign: [1.0, 1.0],
                material: [0.0, b_curr, b_prev, 0.0],
                previous: [r_px, r_px, 1.0, 0.0],
                contact: [1.0, 0.0, s_curr, 1.0],
                previous_contact: [1.0, 1.0, s_prev, 0.0],
            }
        };

        let mut flat = BreakupHistory::default();
        for i in 0..8 {
            let mut d = make_dab(i as f32 * 0.25, (i + 1) as f32 * 0.25, 0.55, 0.55, 32.0);
            flat.stamp_and_push(&mut d, resp);
            let (r_code, _, v) = eval_dab_rear(&d, 0.25);
            assert_eq!(r_code, 0, "constant window uses r_code 0");
            assert_eq!(v, 0.55);
        }
        assert!(flat.knots.len() <= 2, "collinear steady run collapses: {}", flat.knots.len());

        let mut far_probe = make_dab(1.0, 1.1, 0.08, 0.08, 32.0);
        let r_far = dab_rear_reach(&far_probe, resp.max_boundary, resp.inv_diameter);
        let step_s = 1.0 - r_far;
        let mut step_at_far = BreakupHistory::default();
        for &(s, b) in &[(0.0, 0.58), (step_s, 0.58), (step_s, 0.08), (1.0, 0.08)] {
            step_at_far.push_knot(s, b, resp.retain_diam);
        }
        step_at_far.stamp_readonly(&mut far_probe, resp);
        assert_eq!(eval_dab_rear(&far_probe, 0.25).0, 0, "step right at s_far leaves interior constant");

        let mut step_at_start = BreakupHistory::default();
        for &(s, b) in &[(0.0, 0.58), (0.50, 0.58)] {
            step_at_start.push_knot(s, b, resp.retain_diam);
        }
        let mut start_probe = make_dab(0.50, 0.60, 0.08, 0.08, 32.0);
        step_at_start.stamp_readonly(&mut start_probe, resp);
        let (start_code, _, at_rear) = eval_dab_rear(&start_probe, 0.02);
        assert!(start_code > 0, "step right at s_start emits rear profile");
        assert!((at_rear - 0.58).abs() <= 0.002, "rear immediately behind step keeps left limit: {at_rear}");

        struct RearCase<'a> {
            label: &'a str,
            poly: &'a [(f32, f32)],
            s_start: f32,
            b_start: f32,
            tol: f32,
        }
        let cases = [
            RearCase { label: "1-piece", poly: &[(0.0, 0.1), (0.6, 0.4)], s_start: 0.6, b_start: 0.4, tol: 0.002 },
            RearCase { label: "2-piece-peak", poly: &[(0.0, 0.1), (0.35, 0.52), (0.55, 0.30)], s_start: 0.55, b_start: 0.30, tol: 0.002 },
            RearCase { label: "3-piece-valley", poly: &[(0.0, 0.55), (0.20, 0.18), (0.38, 0.46), (0.55, 0.22)], s_start: 0.55, b_start: 0.22, tol: 0.002 },
            RearCase { label: "zero-ends-after-rest", poly: &[(0.0, 0.60), (0.35, 0.60), (0.45, 0.0), (0.50, 0.0)], s_start: 0.50, b_start: 0.0, tol: 0.002 },
            RearCase { label: "coincident-jump", poly: &[(0.0, 0.58), (0.30, 0.58), (0.30, 0.12), (0.50, 0.04)], s_start: 0.50, b_start: 0.04, tol: 0.004 },
            RearCase { label: "multi-span-decay", poly: &[(0.0, 0.60), (0.15, 0.60), (0.25, 0.54), (0.35, 0.49), (0.45, 0.44), (0.55, 0.40), (0.65, 0.36)], s_start: 0.65, b_start: 0.36, tol: 0.007 },
        ];
        for RearCase { label, poly, s_start, b_start, tol } in cases {
            let mut hist = BreakupHistory::default();
            for &(s, b) in poly {
                hist.push_knot(s, b, resp.retain_diam);
            }
            let mut probe = make_dab(s_start, s_start + 0.1, b_start, 0.0, 32.0);
            hist.stamp_readonly(&mut probe, resp);
            let (r_code, r_q, at_zero) = eval_dab_rear(&probe, 0.0);
            assert!(r_code > 0, "{label}: expected nonzero rear profile");
            assert_eq!(at_zero, b_start, "{label}: back=0 preserves exact b_start");
            let win_peak = poly
                .iter()
                .filter(|&&(s, _)| s >= (s_start - r_q).max(0.0) - 1e-6)
                .map(|&(_, b)| b)
                .fold(b_start, f32::max);
            for k in 0..=40 {
                let back = 0.5 * k as f32 / 40.0;
                let s = (s_start - back).max(0.0);
                let truth = hist.sample_right(s);
                let (_, _, pred) = eval_dab_rear(&probe, back);
                assert!(pred <= win_peak + 1e-5, "{label} back={back}: pred={pred} exceeded window peak={win_peak}");
                if label != "coincident-jump" || (s - 0.30).abs() > 0.006 {
                    assert!(
                        (pred - truth).abs() <= tol,
                        "{label} back={back}: pred={pred} truth={truth} tol={tol}"
                    );
                }
            }
        }

        let mut wide = fude.clone();
        wide.aspect = 0.02;
        wide.angle_radians = std::f32::consts::FRAC_PI_2;
        let wide_resp = BreakupResponse::new(&wide, 1.0);
        assert!(wide_resp.retain_diam >= 25.0, "wide aspect 0.02 retains >= 25 D: {}", wide_resp.retain_diam);
        let mut wide_hist = BreakupHistory::default();
        wide_hist.push_knot(0.0, 0.58, wide_resp.retain_diam);
        wide_hist.push_knot(10.0, 0.58, wide_resp.retain_diam);
        wide_hist.push_knot(26.0, 0.20, wide_resp.retain_diam);
        let mut wide_dab = Dab {
            center: Point { x: 27.0 * 64.0, y: 64.0 },
            radii: [32.0, 32.0 / 0.02],
            rotation: [0.0, 1.0],
            motion: [64.0, 0.0],
            color_rgba_linear: [0.0, 0.0, 0.0, 1.0],
            flow: 1.0,
            hardness: 0.97,
            texture_sign: [1.0, 1.0],
            material: [0.0, 0.15, 0.20, 0.0],
            previous: [32.0, 32.0 / 0.02, 0.0, 1.0],
            contact: [1.0, 0.0, 27.0, 1.0],
            previous_contact: [1.0, 1.0, 26.0, 0.0],
        };
        wide_hist.stamp_readonly(&mut wide_dab, wide_resp);
        let (wide_code, wide_rq, at_20d) = eval_dab_rear(&wide_dab, 20.0);
        assert!(wide_code > 0 && wide_rq >= 25.0, "wide nib reach not truncated at 4 D: code={wide_code} r_q={wide_rq}");
        assert!((at_20d - 0.58).abs() <= 0.003, "wide nib back=20D expected 0.58, got {at_20d}");
    }

    #[test]
    fn ink_breakup_held_cuts_and_speculative_preview_preserve_and_regenerate_history() {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Fude);
        brush.diameter = 56.0;
        brush.stabilization.strength = 0.0;
        brush.taper.mode = layer_core::TaperMode::Fixed;
        brush.taper.fixed_widths = [3.0, 3.0];
        brush.contact.as_mut().unwrap().breakup = 0.6;
        brush.contact.as_mut().unwrap().breakup_speed = 8.0;

        let mut points = Vec::new();
        let mut x = 32.0_f32;
        let mut t = 0u32;
        points.push(crate::test_support::point(x, 80.0, 0.85, t));
        for _ in 0..30 {
            x += 12.0;
            t += 7_000;
            points.push(crate::test_support::point(x, 80.0, 0.85, t));
        }
        for _ in 0..24 {
            x += 8.0;
            t += 120_000;
            points.push(crate::test_support::point(x, 80.0, 0.85, t));
        }
        let stroke = layer_core::Stroke::new(
            StrokeId(812),
            layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
            layer_core::StrokeTool::Brush,
            brush.clone(),
            points.clone(),
        )
        .unwrap();
        let mut replay_dabs = Vec::new();
        DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut replay_dabs);

        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(812), &brush);
        assert!(generator.begin_taper(&brush));
        let mut held = HeldStroke::default();
        let mut released_dabs = Vec::new();
        let mut raw = Vec::new();
        for (idx, &pt) in points.iter().enumerate() {
            raw.clear();
            let ending = idx + 1 == points.len();
            if ending {
                generator.append_end(pt, &brush, &mut raw);
            } else {
                generator.append_committed(pt, &brush, &mut raw);
            }
            held.stage(&mut generator, raw.drain(..), idx as u32 + 1);
            if idx % 6 == 5 || ending {
                held.seal();
                let mut tip = generator.preview();
                let mut preview_out = Vec::new();
                if let Some(last) = tip.last_contact {
                    tip.reach_endpoint(
                        Point { x: last.center.x + 18.0, y: last.center.y },
                        0,
                        true,
                        &brush,
                        &mut preview_out,
                    );
                }
                held.present(&mut tip, &brush, 1.0, None, 0, &mut preview_out);
                assert!(!preview_out.is_empty());
                held.release(&generator, &brush, Release::Settled, |slice| {
                    released_dabs.extend_from_slice(slice);
                });
            }
        }
        raw.clear();
        generator.finish(&brush, &mut raw);
        held.stage(&mut generator, raw.drain(..), points.len() as u32);
        held.seal();
        held.release(&generator, &brush, Release::All, |slice| {
            released_dabs.extend_from_slice(slice);
        });
        assert!(held.cuts().len() >= 2, "expected multiple held cuts: {:?}", held.cuts());
        assert_eq!(released_dabs, replay_dabs, "multi-cut held release with speculative previews must match replay bit-for-bit");

        let mut no_taper_brush = brush.clone();
        no_taper_brush.taper.fixed_widths = [0.0, 0.0];
        let mut no_taper_gen = DabGenerator::new(RgbSpace::Srgb);
        no_taper_gen.reset_for_stroke(StrokeId(813), &no_taper_brush);
        let mut direct = Vec::new();
        no_taper_gen.append_points(&points, &no_taper_brush, true, &mut direct);
        no_taper_gen.finish(&no_taper_brush, &mut direct);
        let before_hist = no_taper_gen.breakup.as_deref().unwrap().history.knots.clone();
        let last_c = no_taper_gen.last_contact.unwrap();
        let mut ext = Vec::new();
        no_taper_gen.reach_endpoint(Point { x: last_c.center.x + 20.0, y: last_c.center.y }, 0, true, &no_taper_brush, &mut ext);
        assert_eq!(
            no_taper_gen.breakup.as_deref().unwrap().history.knots,
            before_hist,
            "reach_endpoint must never mutate committed history"
        );
        assert_eq!(ext.len(), 1);
        let mut indep_ext = last_c;
        indep_ext.center = Point { x: last_c.center.x + 20.0, y: last_c.center.y };
        connect_contact(Some(last_c), &mut indep_ext, true, true);
        extend_strands(incoming_heading(&last_c), &mut indep_ext, contact_diameter(&no_taper_brush, no_taper_gen.diameter_scale));
        let mut indep_hist = no_taper_gen.breakup.as_deref().unwrap().history.clone();
        indep_hist.stamp_and_push(&mut indep_ext, no_taper_gen.breakup.as_deref().unwrap().response);
        assert_eq!(ext[0].material, indep_ext.material);
        assert_eq!(ext[0].contact, indep_ext.contact);
        assert_eq!(ext[0].previous_contact, indep_ext.previous_contact);
        assert!(direct.iter().any(|d| d.contact[1] > 0.0), "changing slowdown dabs carry rear profiles");
    }

    #[test]
    fn ink_breakup_preserves_shape_scatter_rotation_jitter_at_pressure() {
        let mut off = layer_core::default_brush(layer_core::DefaultBrushPreset::Fude);
        off.aspect = 2.0;
        off.angle_radians = 0.0;
        off.stabilization.strength = 0.0;
        off.stabilization.pressure_smoothing = 0.0;
        off.taper.mode = layer_core::TaperMode::Off;
        off.shape.follow_direction = 0.0;
        off.shape.follow_tilt = 0.0;
        off.shape.follow_twist = 0.0;
        off.shape.angle_law = layer_core::AngleLaw::Simultaneous;
        off.shape.rotation_jitter = 0.25;
        off.natural_curves = Some(layer_core::CompiledCurveSet::compile_updating(
            None,
            [(layer_core::ResponseChannel::ShapeScatter, [[0.0, 0.0], [0.5, 0.25], [1.0, 1.0]].as_slice())],
        ));
        let mut on = off.clone();
        on.contact.as_mut().unwrap().breakup = 0.6;
        on.contact.as_mut().unwrap().breakup_speed = 8.0;

        let tap = [crate::test_support::point(64.0, 64.0, 1.0, 0)];
        let sweep: Vec<_> = (0..=4u32)
            .map(|i| crate::test_support::point(64.0 + i as f32 * 4.0, 64.0, 1.0, i * 100_000))
            .collect();
        let run_case = |brush: &BrushSnapshot, pts: &[StrokePoint], taper: layer_core::TaperMode| -> Vec<Dab> {
            let mut b = brush.clone();
            b.taper.mode = taper;
            if taper == layer_core::TaperMode::Fixed {
                b.taper.fixed_widths = [3.0, 0.0];
            }
            let stroke = layer_core::Stroke::new(
                StrokeId(901),
                layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
                layer_core::StrokeTool::Brush,
                b,
                pts.to_vec(),
            )
            .unwrap();
            let mut dabs = Vec::new();
            DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
            dabs
        };
        let mut cursor_off = DabGenerator::new(RgbSpace::Srgb);
        cursor_off.reset_for_stroke(StrokeId(901), &off);
        let mut cursor_on = DabGenerator::new(RgbSpace::Srgb);
        cursor_on.reset_for_stroke(StrokeId(901), &on);
        let (mut c_off, mut c_on) = (Vec::new(), Vec::new());
        cursor_off.append_committed(tap[0], &off, &mut c_off);
        cursor_on.append_committed(tap[0], &on, &mut c_on);
        let angle_deg = |d: &Dab| d.rotation[1].atan2(d.rotation[0]).to_degrees();
        assert!(
            angle_deg(&c_off[0]).abs() > 20.0,
            "off baseline must scatter rotation (~34.7 deg): {}",
            angle_deg(&c_off[0])
        );
        assert!(
            (angle_deg(&c_on[0]) - angle_deg(&c_off[0])).abs() < 1e-4,
            "cursor tap rotation changed when breakup enabled: off={} on={}",
            angle_deg(&c_off[0]),
            angle_deg(&c_on[0])
        );
        for (label, pts, mode) in [
            ("tap", &tap[..], layer_core::TaperMode::Off),
            ("slow-sweep", &sweep[..], layer_core::TaperMode::Off),
            ("held-sweep", &sweep[..], layer_core::TaperMode::Fixed),
        ] {
            let d_off = run_case(&off, pts, mode);
            let d_on = run_case(&on, pts, mode);
            assert_eq!(d_off.len(), d_on.len(), "{label} dab count");
            for (i, (a, b)) in d_off.iter().zip(&d_on).enumerate() {
                assert!(
                    (a.rotation[0] - b.rotation[0]).abs() < 1e-5 && (a.rotation[1] - b.rotation[1]).abs() < 1e-5,
                    "{label} dab {i} rotation diverged: off={:?} ({:.2} deg) on={:?} ({:.2} deg)",
                    a.rotation,
                    angle_deg(a),
                    b.rotation,
                    angle_deg(b)
                );
            }
        }
    }

    #[test]
    fn ink_breakup_retention_handles_mapped_aspect_and_screen_size_bounds() {
        let mut aspect_brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Fude);
        aspect_brush.diameter = 56.0;
        aspect_brush.aspect = 50.0;
        aspect_brush.angle_radians = std::f32::consts::FRAC_PI_2;
        aspect_brush.contact.as_mut().unwrap().breakup = 0.6;
        aspect_brush.mappings = std::sync::Arc::from([layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::Pressure,
            target: layer_core::BrushTarget::Aspect,
            combine: layer_core::BrushCombine::Multiply,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: 0.0,
            output_bias: 0.0004,
            curve: layer_core::BrushCurve::LINEAR,
        }]);
        let aspect_resp = BreakupResponse::new(&aspect_brush, 1.0);
        assert!(
            aspect_resp.retain_diam >= 25.0,
            "aspect 50 * 0.0004 => aspect 0.02 (25 D semi-axis) must retain >= 25 D, got {}",
            aspect_resp.retain_diam
        );
        let mut hist = BreakupHistory::default();
        hist.push_knot(0.0, 0.55, aspect_resp.retain_diam);
        hist.push_knot(14.0, 0.40, aspect_resp.retain_diam);
        hist.push_knot(20.0, 0.60, aspect_resp.retain_diam);
        hist.push_knot(30.0, 0.15, aspect_resp.retain_diam);
        let mut dab = Dab {
            center: Point { x: 31.0 * 56.0, y: 64.0 },
            radii: [28.0, 28.0 / 0.02],
            rotation: [0.0, 1.0],
            motion: [56.0, 0.0],
            color_rgba_linear: [0.0, 0.0, 0.0, 1.0],
            flow: 1.0,
            hardness: 0.97,
            texture_sign: [1.0, 1.0],
            material: [0.0, 0.10, 0.15, 0.0],
            previous: [28.0, 28.0 / 0.02, 0.0, 1.0],
            contact: [1.0, 0.0, 31.0, 1.0],
            previous_contact: [1.0, 1.0, 30.0, 0.0],
        };
        hist.stamp_readonly(&mut dab, aspect_resp);
        let unpack = |packed: f32| -> (f32, f32) {
            let hi = (packed / 2048.0).floor();
            let lo = packed - hi * 2048.0;
            (hi / 2047.0, lo / 2047.0)
        };
        let r_code = (dab.contact[1] / 2048.0).floor() as u32;
        let r_q = decode_rear_reach(r_code);
        assert!(r_q >= 25.0, "mapped aspect rear reach should cover 25 D: {r_q}");
        let (t1, b1) = unpack(dab.material[0]);
        let (t2, b2) = unpack(dab.material[3]);
        let bf = (dab.contact[1] - r_code as f32 * 2048.0) / 2047.0;
        let eval = |back: f32| -> f32 {
            let t = (back / r_q).clamp(0.0, 1.0);
            if t <= t1 {
                if t1 > 0.0 { 0.15 + (b1 - 0.15) * (t / t1) } else { b1 }
            } else if t <= t2 {
                let dt = t2 - t1;
                if dt > 0.0 { b1 + (b2 - b1) * ((t - t1) / dt) } else { b2 }
            } else {
                let dt = 1.0 - t2;
                if dt > 0.0 { b2 + (bf - b2) * ((t - t2) / dt) } else { bf }
            }
        };
        let at_10d = eval(10.0);
        assert!((at_10d - 0.60).abs() <= 0.02, "expected earlier knot 0.60 at 10 D back, got {at_10d}");

        let mut screen_brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Fude);
        screen_brush.diameter = 16.0;
        screen_brush.options = Some(std::sync::Arc::new(layer_core::BrushOptions {
            screen_size: true,
            ..Default::default()
        }));
        screen_brush.contact.as_mut().unwrap().breakup = 0.6;
        screen_brush.mappings = std::sync::Arc::from([layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::Pressure,
            target: layer_core::BrushTarget::Diameter,
            combine: layer_core::BrushCombine::Replace,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: 0.0,
            output_bias: 160.0,
            curve: layer_core::BrushCurve::LINEAR,
        }]);
        let ctx = layer_core::OrderedStrokeContext::for_view(true, 0.125, 1.0);
        let scale = ctx.diameter_scale(&screen_brush);
        let screen_resp = BreakupResponse::new(&screen_brush, scale);
        assert!(
            screen_resp.retain_diam >= 5.0,
            "screen size 1/8 zoom with Replace 160 => 10x drawn diameter (5 D radius) must retain >= 5 D, got {}",
            screen_resp.retain_diam
        );

        let mut huge = aspect_brush.clone();
        huge.diameter = 1.0;
        huge.aspect = 1.0;
        huge.mappings = std::sync::Arc::from([layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::Pressure,
            target: layer_core::BrushTarget::Diameter,
            combine: layer_core::BrushCombine::Replace,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: 0.0,
            output_bias: 4096.0,
            curve: layer_core::BrushCurve::LINEAR,
        }]);
        let huge_resp = BreakupResponse::new(&huge, 1.0);
        assert!(huge_resp.retain_diam.is_finite() && (huge_resp.retain_diam - 1020.0).abs() < 1e-3);
        let (sat_code, sat_r) = encode_rear_reach_ceil(2048.0);
        assert_eq!(sat_code, 2047);
        assert!((sat_r - 1020.0).abs() < 1e-3);

        let mut pooled = layer_core::default_brush(layer_core::DefaultBrushPreset::Fude);
        pooled.diameter = 56.0;
        pooled.aspect = 50.0;
        pooled.angle_radians = std::f32::consts::FRAC_PI_2;
        pooled.shape.size_jitter = 0.0;
        pooled.contact.as_mut().unwrap().edge_roughness = 0.0;
        pooled.contact.as_mut().unwrap().pooling = 1.0;
        pooled.contact.as_mut().unwrap().breakup = 0.6;
        pooled.mappings = std::sync::Arc::from([layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::Pressure,
            target: layer_core::BrushTarget::Aspect,
            combine: layer_core::BrushCombine::Multiply,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: 0.0,
            output_bias: 0.003,
            curve: layer_core::BrushCurve::LINEAR,
        }]);
        let pooled_resp = BreakupResponse::new(&pooled, 1.0);
        assert!(
            pooled_resp.retain_diam >= 7.4 && pooled_resp.retain_diam < 10.0,
            "aspect 50 * 0.003 with pooling 1 must retain >= 7.4 D without double-scaling: {}",
            pooled_resp.retain_diam
        );
        let mut p_hist = BreakupHistory::default();
        p_hist.push_knot(0.0, 0.25, pooled_resp.retain_diam);
        p_hist.push_knot(10.0, 0.58, pooled_resp.retain_diam);
        p_hist.push_knot(12.5, 0.30, pooled_resp.retain_diam);
        p_hist.push_knot(15.0, 0.12, pooled_resp.retain_diam);
        let mut p_dab = Dab {
            center: Point { x: 16.0 * 56.0, y: 64.0 },
            radii: [28.0 * 1.46, (28.0 / 0.15) * 1.46],
            rotation: [0.0, 1.0],
            motion: [56.0, 0.0],
            color_rgba_linear: [0.0, 0.0, 0.0, 1.0],
            flow: 1.0,
            hardness: 0.97,
            texture_sign: [1.0, 1.0],
            material: [0.0, 0.10, 0.12, 0.0],
            previous: [28.0 * 1.46, (28.0 / 0.15) * 1.46, 0.0, 1.0],
            contact: [1.0, 0.0, 16.0, 1.0],
            previous_contact: [1.0, 1.0, 15.0, 0.0],
        };
        p_hist.stamp_readonly(&mut p_dab, pooled_resp);
        let pr_code = (p_dab.contact[1] / 2048.0).floor() as u32;
        let pr_q = decode_rear_reach(pr_code);
        assert!(pr_q >= 5.4, "pooled aspect 0.15 rear reach should cover 5.45 D: {pr_q}");
        let (pt1, pb1) = unpack(p_dab.material[0]);
        let (pt2, pb2) = unpack(p_dab.material[3]);
        let pbf = (p_dab.contact[1] - pr_code as f32 * 2048.0) / 2047.0;
        let t_5d = (5.0 / pr_q).clamp(0.0, 1.0);
        let at_5d = if t_5d <= pt1 {
            if pt1 > 0.0 { 0.12 + (pb1 - 0.12) * (t_5d / pt1) } else { pb1 }
        } else if t_5d <= pt2 {
            let dt = pt2 - pt1;
            if dt > 0.0 { pb1 + (pb2 - pb1) * ((t_5d - pt1) / dt) } else { pb2 }
        } else {
            let dt = 1.0 - pt2;
            if dt > 0.0 { pb2 + (pbf - pb2) * ((t_5d - pt2) / dt) } else { pbf }
        };
        assert!((at_5d - 0.58).abs() <= 0.02, "expected earlier knot 0.58 at 5 D back, got {at_5d}");

        let mut nat = layer_core::default_brush(layer_core::DefaultBrushPreset::Fude);
        nat.diameter = 16.0;
        nat.curve_evaluator = layer_core::CurveEvaluator::NaturalTable;
        nat.natural_curves = Some(layer_core::CompiledCurveSet::compile_updating(
            None,
            [(layer_core::ResponseChannel::PressureSize, [[0.0, 0.0], [1.0, 1.0]].as_slice())],
        ));
        nat.taper.mode = layer_core::TaperMode::Fixed;
        nat.taper.fixed_widths = [3.0, 3.0];
        nat.contact.as_mut().unwrap().breakup = 0.6;
        nat.mappings = std::sync::Arc::from([layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::Pressure,
            target: layer_core::BrushTarget::Diameter,
            combine: layer_core::BrushCombine::Multiply,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: 8.0,
            output_bias: 0.0,
            curve: layer_core::BrushCurve { samples: [0.1; 16] },
        }]);
        let nat_resp = BreakupResponse::new(&nat, 1.0);
        assert!(nat_resp.retain_diam >= 8.0, "NaturalTable diameter mapping must not be underestimated: {}", nat_resp.retain_diam);
    }

    #[test]
    fn ink_breakup_synthetic_extension_uses_scaled_diameter_and_matches_linked_profile() {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Fude);
        brush.diameter = 56.0;
        brush.stabilization.strength = 0.0;
        brush.stabilization.pressure_smoothing = 0.0;
        brush.taper.mode = layer_core::TaperMode::Off;
        brush.options = Some(std::sync::Arc::new(layer_core::BrushOptions {
            screen_size: true,
            ..Default::default()
        }));
        brush.contact.as_mut().unwrap().breakup = 0.6;
        brush.contact.as_mut().unwrap().breakup_speed = 8.0;

        let ctx = layer_core::OrderedStrokeContext::for_view(true, 0.125, 1.0);
        let drawn = layer_core::OrderedStrokeContext::apply_diameter_scale(
            brush.resolved_diameter(),
            ctx.diameter_scale(&brush),
        );
        assert_eq!(drawn, 448.0);
        let mut pts = Vec::new();
        for i in 0..=18u32 {
            pts.push(crate::test_support::point(20.0 + i as f32 * 40.0, 80.0, 0.85, i * 4_000));
        }
        pts.push(crate::test_support::point(748.0, 80.0, 0.85, 18 * 4_000 + 200_000));

        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke_with_context(StrokeId(840), &brush, ctx);
        let mut dabs = Vec::new();
        generator.append_points(&pts, &brush, true, &mut dabs);
        generator.finish(&brush, &mut dabs);
        let last = generator.last_contact.unwrap();
        let ahead = Point { x: last.center.x + 12.0, y: last.center.y };
        let mut ext = Vec::new();
        generator.reach_endpoint(ahead, 0, true, &brush, &mut ext);
        assert_eq!(ext.len(), 1);
        let advance = ext[0].contact[2] - ext[0].previous_contact[2];
        assert!(
            (advance - 12.0 / drawn).abs() < 1e-4,
            "synthetic extension must advance by 12/448, got {advance}"
        );

        let mut indep = generator.clone();
        let mut indep_dabs = Vec::new();
        let mut next = last;
        next.center = ahead;
        connect_contact(Some(last), &mut next, true, true);
        let incoming = if last.motion[0].hypot(last.motion[1]) > 0.0 {
            last.motion
        } else {
            [last.previous_contact[1], last.previous_contact[3]]
        };
        extend_strands(incoming, &mut next, drawn);
        if let Some(breakup) = indep.breakup.as_deref_mut() {
            breakup.history.stamp_and_push(&mut next, breakup.response);
        }
        indep_dabs.push(next);
        assert_eq!(ext[0].material, indep_dabs[0].material);
        assert_eq!(ext[0].contact, indep_dabs[0].contact);
        assert_eq!(ext[0].previous_contact, indep_dabs[0].previous_contact);

        let mut zero_motion_last = last;
        zero_motion_last.motion = [0.0, 0.0];
        zero_motion_last.previous_contact[1] = 1.0;
        zero_motion_last.previous_contact[3] = 0.0;
        let mut zm_gen = generator.clone();
        zm_gen.last_contact = Some(zero_motion_last);
        let turn_pt = Point { x: zero_motion_last.center.x, y: zero_motion_last.center.y + 12.0 };
        let mut zm_ext = Vec::new();
        zm_gen.reach_endpoint(turn_pt, 0, true, &brush, &mut zm_ext);
        assert_eq!(zm_ext.len(), 1);
        assert!((zm_ext[0].previous_contact[1] - 1.0).abs() < 1e-5 && zm_ext[0].previous_contact[3].abs() < 1e-5);
        assert!((zm_ext[0].contact[2] - zm_ext[0].previous_contact[2] - 12.0 / drawn).abs() < 1e-4);

        let mut tapered_brush = brush.clone();
        tapered_brush.taper.mode = layer_core::TaperMode::Fixed;
        tapered_brush.taper.fixed_widths = [3.0, 0.0];
        let mut t_gen = DabGenerator::new(RgbSpace::Srgb);
        t_gen.reset_for_stroke_with_context(StrokeId(841), &tapered_brush, ctx);
        assert!(t_gen.begin_taper(&tapered_brush));
        let mut held = HeldStroke::default();
        let mut raw = Vec::new();
        for (i, &pt) in pts.iter().enumerate() {
            raw.clear();
            t_gen.append_committed(pt, &tapered_brush, &mut raw);
            held.stage(&mut t_gen, raw.drain(..), i as u32 + 1);
        }
        held.seal();
        let mut tip = t_gen.preview();
        let mut t_preview = Vec::new();
        let t_last = tip.last_contact.unwrap();
        let t_turn = Point { x: t_last.center.x, y: t_last.center.y + 12.0 };
        tip.reach_endpoint(t_turn, 0, true, &tapered_brush, &mut t_preview);
        held.present(&mut tip, &tapered_brush, 1.0, None, 0, &mut t_preview);
        let synth = t_preview.last().copied().unwrap();
        assert!((synth.contact[2] - synth.previous_contact[2] - 12.0 / drawn).abs() < 1e-4);
        let before_synth = t_preview[t_preview.len() - 2];
        assert!((synth.previous_contact[1] - incoming_heading(&before_synth)[0] / incoming_heading(&before_synth)[0].hypot(incoming_heading(&before_synth)[1])).abs() < 1e-4);
    }

    #[test]
    fn ink_breakup_rest_preserves_pending_prefix_without_stationary_disc() {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Fude);
        brush.diameter = 56.0;
        brush.stabilization.strength = 0.0;
        brush.stabilization.pressure_smoothing = 0.0;
        brush.taper.mode = layer_core::TaperMode::Off;
        brush.contact.as_mut().unwrap().breakup = 0.6;
        brush.contact.as_mut().unwrap().breakup_speed = 8.0;

        let mut prefix: Vec<StrokePoint> = (0..=21u32)
            .map(|i| crate::test_support::point(40.0 + 30.0 * i as f32, 80.0, 0.85, 20_000 * i))
            .collect();
        prefix.push(crate::test_support::point(690.0, 80.0, 0.85, 434_000));
        let gen_stroke = |pts: Vec<StrokePoint>| -> Vec<Dab> {
            let stroke = layer_core::Stroke::new(
                StrokeId(901),
                layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
                layer_core::StrokeTool::Brush,
                brush.clone(),
                pts,
            )
            .unwrap();
            let mut dabs = Vec::new();
            DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
            dabs
        };
        let mut no_rest_pts = prefix.clone();
        no_rest_pts.push(crate::test_support::point(690.0, 80.0, 0.85, 434_000));
        let no_rest = gen_stroke(no_rest_pts);

        for rest_us in [200_000u32, 800_000u32] {
            let mut lift_pts = prefix.clone();
            lift_pts.push(crate::test_support::point(690.0, 80.0, 0.85, 434_000 + rest_us));
            lift_pts.push(crate::test_support::point(690.0, 80.0, 0.85, 434_000 + rest_us));
            let lifted = gen_stroke(lift_pts);
            assert_eq!(lifted, no_rest, "lifting at {rest_us} us rest must match no-rest flush");

            let mut resume_pts = prefix.clone();
            resume_pts.push(crate::test_support::point(690.0, 80.0, 0.85, 434_000 + rest_us));
            resume_pts.push(crate::test_support::point(698.0, 80.0, 0.85, 434_000 + rest_us + 120_000));
            resume_pts.push(crate::test_support::point(698.0, 80.0, 0.85, 434_000 + rest_us + 120_000));
            let resumed = gen_stroke(resume_pts);
            assert_eq!(
                &resumed[..no_rest.len()],
                &no_rest[..],
                "moving prefix through 690 after {rest_us} us rest must match no-rest flush"
            );
            assert!(
                resumed[no_rest.len()..].iter().all(|d| d.motion[0].hypot(d.motion[1]) > 0.0),
                "no stationary disc emitted at {rest_us} us rest"
            );
            let outgoing = resumed[no_rest.len()];
            assert!(
                outgoing.material[2] < 0.2,
                "outgoing link after {rest_us} us rest must start refilled, got {}",
                outgoing.material[2]
            );
        }

        let mut emitted_prefix: Vec<StrokePoint> = (0..=21u32)
            .map(|i| crate::test_support::point(40.0 + 30.0 * i as f32, 80.0, 0.85, 20_000 * i))
            .collect();
        emitted_prefix.push(crate::test_support::point(700.0, 80.0, 0.85, 440_000));
        let mut emitted_no_rest = emitted_prefix.clone();
        emitted_no_rest.push(*emitted_prefix.last().unwrap());
        let emitted_base = gen_stroke(emitted_no_rest);
        let mut emitted_rest_lift = emitted_prefix.clone();
        emitted_rest_lift.push(crate::test_support::point(700.0, 80.0, 0.85, 640_000));
        emitted_rest_lift.push(crate::test_support::point(700.0, 80.0, 0.85, 640_000));
        assert_eq!(gen_stroke(emitted_rest_lift), emitted_base, "already-emitted approach + rest lift must match");

        let mut pose_change_rest = prefix.clone();
        pose_change_rest.push(StrokePoint {
            position: Point { x: 690.0, y: 80.0 },
            pressure: 1.0,
            tilt: [0.5, 0.0],
            twist: 0.0,
            elapsed_micros: 434_000,
        });
        pose_change_rest.push(StrokePoint {
            position: Point { x: 690.0, y: 80.0 },
            pressure: 1.0,
            tilt: [0.5, 0.0],
            twist: 0.0,
            elapsed_micros: 434_000,
        });
        assert_eq!(
            gen_stroke(pose_change_rest),
            no_rest,
            "first stationary sample changing pressure/tilt with 0 dt must still preserve pending moving pose"
        );

        let mut fixed = brush.clone();
        fixed.taper.mode = layer_core::TaperMode::Fixed;
        fixed.taper.fixed_widths = [3.0, 0.0];
        let mut resume_pts = prefix.clone();
        resume_pts.push(crate::test_support::point(690.0, 80.0, 0.85, 634_000));
        resume_pts.push(crate::test_support::point(698.0, 80.0, 0.85, 754_000));
        resume_pts.push(crate::test_support::point(698.0, 80.0, 0.85, 754_000));
        let fixed_stroke = layer_core::Stroke::new(
            StrokeId(901),
            layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
            layer_core::StrokeTool::Brush,
            fixed.clone(),
            resume_pts.clone(),
        )
        .unwrap();
        let mut fixed_replay = Vec::new();
        DabGenerator::generate(&fixed_stroke, RgbSpace::Srgb, &mut fixed_replay);
        let mut g = DabGenerator::new(RgbSpace::Srgb);
        g.reset_for_stroke(StrokeId(901), &fixed);
        assert!(g.begin_taper(&fixed));
        let mut held = HeldStroke::default();
        let mut released = Vec::new();
        let mut raw = Vec::new();
        for (idx, &pt) in resume_pts.iter().enumerate() {
            raw.clear();
            if idx + 1 == resume_pts.len() {
                g.append_end(pt, &fixed, &mut raw);
            } else {
                g.append_committed(pt, &fixed, &mut raw);
            }
            held.stage(&mut g, raw.drain(..), idx as u32 + 1);
            if idx == prefix.len() || idx + 1 == resume_pts.len() {
                held.seal();
                held.release(&g, &fixed, Release::Settled, |s| released.extend_from_slice(s));
            }
        }
        raw.clear();
        g.finish(&fixed, &mut raw);
        held.stage(&mut g, raw.drain(..), resume_pts.len() as u32);
        held.seal();
        held.release(&g, &fixed, Release::All, |s| released.extend_from_slice(s));
        assert_eq!(released, fixed_replay, "Fixed 3/0 with cut at pause must match replay");
    }

    #[test]
    fn ink_breakup_prediction_taper_preserves_packed_corner_center_and_reach() {
        use crate::feedback::{InstantFeedbackConfig, PreviewTip, TipInput, TipSource};

        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Fude);
        brush.diameter = 56.0;
        brush.stabilization.strength = 0.0;
        brush.stabilization.pressure_smoothing = 0.0;
        brush.taper.mode = layer_core::TaperMode::Off;
        brush.contact.as_mut().unwrap().breakup = 0.6;
        brush.contact.as_mut().unwrap().breakup_speed = 8.0;

        let mut prefix: Vec<StrokePoint> = (0..=21u32)
            .map(|i| crate::test_support::point(40.0 + 30.0 * i as f32, 80.0, 0.85, 20_000 * i))
            .collect();
        prefix.push(crate::test_support::point(690.0, 80.0, 0.85, 434_000));
        let platform = [
            StrokePoint { position: Point { x: 690.0, y: 87.0 }, pressure: 0.85, tilt: [0.1, 0.0], twist: 0.0, elapsed_micros: 438_000 },
            StrokePoint { position: Point { x: 690.0, y: 88.0 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: 442_000 },
        ];

        let mut generator = DabGenerator::new(RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(901), &brush);
        let mut committed = Vec::new();
        generator.append_points(&prefix, &brush, true, &mut committed);

        let mut tip = PreviewTip::default();
        let mut preview = Vec::new();
        let source = tip.build(
            &generator,
            TipInput {
                real: &prefix,
                pending: &[],
                platform: &platform,
                brush: &brush,
                feedback: InstantFeedbackConfig { enabled: true, use_platform_prediction: true, ..Default::default() },
                transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                now: 434_000,
                requested: 442_000,
                ending: None,
                boundary: false,
                held: None,
                landing: None,
            },
            0,
            &mut preview,
        );
        assert_eq!(source, Some(TipSource::Platform));
        let pn = preview.len();
        assert!(pn >= 2);
        assert!((preview[pn - 2].motion[0]).abs() < 1e-4 && (preview[pn - 2].motion[1] - 7.0).abs() < 0.05, "got {:?}", preview[pn - 2].motion);
        assert!((preview[pn - 1].motion[0]).abs() < 1e-4 && (preview[pn - 1].motion[1] - 1.0).abs() < 0.05, "got {:?}", preview[pn - 1].motion);

        let mut accepted_pts = prefix.clone();
        accepted_pts.extend_from_slice(&platform);
        accepted_pts.push(platform[1]);
        let stroke = layer_core::Stroke::new(
            StrokeId(901),
            layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
            layer_core::StrokeTool::Brush,
            brush.clone(),
            accepted_pts,
        )
        .unwrap();
        let mut accepted = Vec::new();
        DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut accepted);
        let an = accepted.len();
        let real_last = accepted[an - 1];
        let prev_last = preview[pn - 1];
        let mid_scale = 779.0 / 1024.0;
        assert!((prev_last.previous[0] / real_last.previous[0] - mid_scale).abs() < 1e-5);
        assert!((prev_last.radii[0] / real_last.radii[0] - 0.75).abs() < 1e-5);

        let decode_corner = |dab: &Dab, size: f32| -> Option<(Point, [f32; 2], f32)> {
            if dab.texture_sign[0] < 8_388_608.0 { return None; }
            let raw_x = dab.texture_sign[0].round() as u32;
            let raw_y = dab.texture_sign[1].round() as u32;
            let theta = ((raw_x >> 11) & 4095) as f32 * (std::f32::consts::TAU / 4096.0);
            let u_perp = ((raw_x & 2047) as f32 * (1.0 / 2046.0)) * 2.0 - 1.0;
            let scale = size * 2.0_f32.powi(((raw_y >> 20) & 15) as i32 - 4);
            let u_along = ((raw_y >> 10) & 1023) as f32 * (1.0 / 1023.0);
            let u_reach = (raw_y & 1023) as f32 * (1.0 / 1023.0);
            let start = Point { x: dab.center.x - dab.motion[0], y: dab.center.y - dab.motion[1] };
            let (_, start_heading) = breakup::dab_start_frame(dab);
            let start_normal = [-start_heading[1], start_heading[0]];
            let leg = [
                start_heading[0] * (u_along * scale) + start_normal[0] * (u_perp * scale),
                start_heading[1] * (u_along * scale) + start_normal[1] * (u_perp * scale),
            ];
            Some((Point { x: start.x - leg[0], y: start.y - leg[1] }, [theta.cos(), theta.sin()], u_reach * scale * 2.0))
        };
        let (real_corner, real_heading, real_reach) = decode_corner(&real_last, brush.diameter).expect("real corner tagged");
        let (prev_corner, prev_heading, prev_reach) = decode_corner(&prev_last, brush.diameter).expect("preview corner tagged");
        assert!((real_corner.x - 690.0).abs() < 0.05 && (real_corner.y - 80.0).abs() < 0.05, "real corner {real_corner:?}");
        assert!((prev_corner.x - real_corner.x).abs() < 1e-4 && (prev_corner.y - real_corner.y).abs() < 1e-4, "preview corner drifted: {real_corner:?} -> {prev_corner:?}");
        assert!((prev_heading[0] - real_heading[0]).abs() < 1e-4 && (prev_heading[1] - real_heading[1]).abs() < 1e-4);
        assert!((prev_reach - real_reach).abs() < 1e-4, "preview reach drifted: {real_reach} -> {prev_reach}");
        assert!((prev_reach - real_last.previous[0]).abs() < 0.1, "reach={prev_reach} expected ~{}", real_last.previous[0]);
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
            curve: layer_core::BrushCurve::LINEAR,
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

        let mut generator = DabGenerator::default();
        generator.reset_for_stroke(StrokeId(99), &brush);
        let mut live = Vec::new();
        generator.append(crate::test_support::point(0.0, 0.0, 0.8, 0), &brush, &mut live);
        generator.append(crate::test_support::point(30.0, 0.0, 0.8, 4_000), &brush, &mut live);
        generator.append(crate::test_support::point(35.0, 0.0, 0.8, 6_000), &brush, &mut live);
        let rng_before = generator.rng;
        let mut at_end = live.clone();
        generator.reach_endpoint(Point { x: 35.0, y: 0.0 }, 0, true, &brush, &mut at_end);
        assert_eq!(generator.rng, rng_before);
        let modeled_end = at_end.last().unwrap();
        assert!((modeled_end.contact[2] - 35.0 / 40.0).abs() < 1e-4, "modeled end arc lost residual: {}", modeled_end.contact[2]);
        assert!(modeled_end.previous_contact[2].abs() < 1e-4);

        let mut preview = live.clone();
        generator.reach_endpoint(Point { x: 55.0, y: 20.0 }, 0, true, &brush, &mut preview);
        assert_eq!(generator.rng, rng_before);
        let reached = preview.last().unwrap();
        assert_eq!(reached.previous[0], 0.0);
        assert_eq!(reached.previous[1], 0.0);
        assert_eq!(reached.previous[2], 0.0);
        assert!(reached.contact[2] > modeled_end.contact[2]);
        assert!((reached.previous_contact[2] - std::f32::consts::FRAC_PI_4).abs() < 1e-3);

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
            curve: layer_core::BrushCurve::LINEAR,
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

        let mut pred = dabs_40.clone();
        taper_prediction(&mut pred, Point::default(), 0.5, !brush.stamp_grain_eligibility().preserves_previous_lanes);
        for (before, after) in dabs_40.iter().zip(&pred) {
            assert_eq!(after.previous[0], 0.0);
            assert_eq!(after.previous[1], before.previous[1]);
            assert_eq!(after.previous[2], before.previous[2]);
        }

        let mut ordered_moving = moving.clone();
        ordered_moving.stabilization.filter = layer_core::InputFilter::Ordered;
        assert!(!ordered_moving.stamp_grain_eligibility().preserves_previous_lanes);
        let mut ord_pred = vec![
            Dab { center: Point { x: 10.0, y: 0.0 }, motion: [10.0, 0.0], previous: [10.0, 4.0, -6.0, 0.0], ..dabs_40[0] },
            Dab { center: Point { x: 20.0, y: 0.0 }, motion: [10.0, 0.0], previous: [10.0, 4.0, -6.0, 0.0], ..dabs_40[0] },
        ];
        taper_prediction(&mut ord_pred, Point::default(), 1.0, !ordered_moving.stamp_grain_eligibility().preserves_previous_lanes);
        assert!((ord_pred[1].previous[1] - 3.5).abs() < 1e-4 && (ord_pred[1].previous[2] + 6.0).abs() < 1e-5);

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
}
