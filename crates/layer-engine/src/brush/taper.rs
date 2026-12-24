use super::{
    completion, connect_contact, contact_diameter, dry_radii, extend_strands, has_completions, has_strands,
    incoming_heading, pool_scale, random_variant, size_jitter, supports_tip_variation, tip_diameter,
    BreakupHistory, BreakupResponse, DabGenerator, DynamicPoint, EvaluatedDab, Evaluation,
};
use layer_core::{
    BrushAccumulation, BrushBlendMode, BrushCombine, BrushDryMedia, BrushExecution, BrushMapping, BrushSensor,
    BrushSnapshot, BrushTarget, Point, TaperMode, MAX_BRUSH_MAPPINGS,
};
use layer_render::Dab;
use std::collections::{HashMap, VecDeque};

const PROPORTIONAL_LIMIT_WIDTHS: f32 = 50.;
const MAX_HELD_CONTACTS: usize = 16384;
const MAX_HELD_BYTES: usize = 4 << 20;
const MAX_HELD_PAGES: usize = 256;
const MAX_HELD_DRAWN_PAGES: usize = 32;
const PREVIEW_RUN: usize = 32;
const MAX_INSERTIONS: f32 = 64.;
const SAVED: Resolution = Resolution { share: 0.02, minimum: 0.05, preview: None };
const PATH_SHARE: f32 = 0.02;
const THIN_SHARE: f32 = 0.02;
const PREVIEW_SHARE: f32 = 0.04;
const STAMP_STEP: f32 = 0.50;
const SOFT_FLOW_MAX_HARDNESS: f32 = 0.25;
const HARD_OPAQUE_MIN_HARDNESS: f32 = 0.85;
const SOFT_FLOW_MAX_DOSE: f32 = 0.58;
const SPAN_DOSE_TOL: f32 = 0.04;
const FIRST_SAMPLE: f32 = 1e-4;
const SAMPLE_RATIO: f32 = 1.5;
const BLUNTEST: f32 = 0.12;
const POOL_REACH_WIDTHS: f32 = 1.4;
const POOL_STOPS_IN_REACH: usize = 8;

#[derive(Clone, Copy, Debug)]
struct Resolution {
    share: f32,
    minimum: f32,
    preview: Option<f32>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TaperPlan {
    proportional: bool,
    speed_end: bool,
    extra_sizes: bool,
    pooling: f32,
    lengths: [f32; 2],
    exponent: f32,
    mapping: usize,
    pub(super) full_width: f32,
    unit: f32,
    contact_unit: f32,
    pages: usize,
    stamp: Option<StampThin>,
    breakup: bool,
    exact: bool,
}

#[derive(Clone, Copy, Debug)]
struct StampThin { flow: bool, analytic: bool, dab_grain: bool, keep_all: bool }

fn dab_dose(dab: &Dab) -> f32 { (dab.flow * dab.color_rgba_linear[3]).clamp(0., 1.) }
fn span_dose(dose: f32, span: usize) -> f32 { 1. - (1. - dose).powf(span as f32) }

impl StampThin {
    fn new(brush: &BrushSnapshot) -> Self {
        let (acc, analytic) = (brush.rendering.accumulation, brush.tip == layer_core::BrushTip::AnalyticEllipse);
        let flow = acc == BrushAccumulation::Flow;
        let grain = brush.grain.as_ref();
        let elig = brush.stamp_grain_eligibility();
        let dab_grain = elig.per_dab();
        let has = |t| brush.mappings.iter().take(MAX_BRUSH_MAPPINGS).any(|m| m.target == t);
        let base_dose = (brush.flow * brush.color_rgba_linear[3]).clamp(0., 1.);
        let var_dose = has(BrushTarget::Flow) || has(BrushTarget::Opacity)
            || brush.path.falloff_distance > 0. || brush.shape.amplitude_law == layer_core::AmplitudeLaw::OneSided;
        let (min_d, max_d) = if var_dose { (0., 1.) } else { (base_dose, base_dose) };
        let soft_cap = if has(BrushTarget::Opacity) { SOFT_FLOW_MAX_DOSE } else { brush.color_rgba_linear[3].clamp(0., 1.).min(SOFT_FLOW_MAX_DOSE) };
        let can_soft = analytic && (brush.hardness <= SOFT_FLOW_MAX_HARDNESS || has(BrushTarget::Hardness)) && (min_d == 0. || span_dose(min_d, 2) <= soft_cap + 1e-6);
        let can_hard = analytic && (brush.hardness >= HARD_OPAQUE_MIN_HARDNESS || has(BrushTarget::Hardness)) && max_d >= 1. - 1e-4;
        let always_multi = brush.shape.count != 1 && brush.shape.count_jitter == 0. && !has(BrushTarget::Count);
        let keep_all = varies(brush) || always_multi || elig.is_local() || elig.contact
            || (!flow && acc != BrushAccumulation::Max)
            || (flow && (!analytic || (dab_grain && grain.is_some_and(|g| g.depth > 0.) && !has(BrushTarget::GrainDepth)) || (!can_soft && !can_hard)));
        Self { flow, analytic, dab_grain, keep_all }
    }

    fn unmodulated(self, d: &Dab) -> bool { (!self.dab_grain || d.material[0] <= 0.) && d.previous_contact[0] == 0. && d.previous_contact[1] == 0. }
    fn opaque_hard(self, d: &Dab) -> bool { self.analytic && self.unmodulated(d) && d.hardness >= HARD_OPAQUE_MIN_HARDNESS && dab_dose(d) >= 1. - 1e-4 }
    fn soft_flow(self, d: &Dab) -> bool { self.analytic && self.unmodulated(d) && d.hardness <= SOFT_FLOW_MAX_HARDNESS }

    fn skippable(self, dab: &Dab, copies: u8) -> bool {
        if self.keep_all || copies != 1 || dab.previous_contact[0] != 0. || dab.previous_contact[1] != 0. { return false; }
        if !self.flow || self.opaque_hard(dab) { return true; }
        if !self.soft_flow(dab) { return false; }
        let dose = dab_dose(dab);
        dose == 0. || span_dose(dose, 2) <= dab.color_rgba_linear[3].clamp(0., 1.).min(SOFT_FLOW_MAX_DOSE) + 1e-6
    }

    fn pair_fits(self, (a, ad, ac): (Dab, f32, u8), (b, bd, bc): (Dab, f32, u8), span: usize) -> bool {
        if !self.skippable(&a, ac) || !self.skippable(&b, bc) || !stamp_fits(&a, &b, (bd - ad).max(0.)) { return false; }
        let (da, db) = (dab_dose(&a), dab_dose(&b));
        if span > 1 && (da > 0.) != (db > 0.) { return false; }
        if self.flow && span > 1 && !(self.opaque_hard(&a) && self.opaque_hard(&b)) {
            let fits = |d: &Dab, dose: f32| self.soft_flow(d) && (dose == 0. || span_dose(dose, span) <= d.color_rgba_linear[3].clamp(0., 1.).min(SOFT_FLOW_MAX_DOSE) + 1e-6);
            if !fits(&a, da) || !fits(&b, db) || (span_dose(da, span) - span_dose(db, span)).abs() > 2. * SPAN_DOSE_TOL { return false; }
        }
        same_look(&a, &a, &b, 0., 0.05)
    }

    fn inner_ok(self, (a, b): (&Dab, &Dab), mid: &Dab, copies: u8, span: usize, scale: f32) -> bool {
        let (da, db, dm) = (dab_dose(a), dab_dose(b), dab_dose(mid));
        self.skippable(mid, copies) && (dm > 0.) == (da > 0.)
            && redundant_at(a, b, mid, scale, PREVIEW_SHARE).is_some_and(|t| {
                same_look(a, b, mid, t, 0.02)
                    && (!self.flow || span <= 1 || (self.opaque_hard(a) && self.opaque_hard(b) && self.opaque_hard(mid))
                        || (span_dose(dm, span) - span_dose(da + (db - da) * t, span)).abs() <= SPAN_DOSE_TOL)
            })
    }
}

#[derive(Clone, Copy, Debug)]
struct Cap {
    frozen: f32,
    edge: f32,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Profile {
    plan: TaperPlan,
    zones: [f32; 2],
    entry: f32,
    length: f32,
    scale: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ContactRecord {
    pub(super) pose: DynamicPoint,
    pub(super) variant: u32,
    pub(super) index: u32,
    pub(super) copy_seed: u32,
    pub(super) copies: u8,
    pub(super) interval: f32,
    pub(super) peak: f32,
    pub(super) reach: f32,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Transfer {
    pub(super) mapping: usize,
    progress: f32,
    exponent: f32,
    pub(super) pressure: f32,
    floor: f32,
}

impl Transfer {
    pub(super) fn apply(self, value: f32, scale: impl Fn(f32) -> f32) -> f32 {
        shaped(value, scale(self.pressure), scale(self.floor), self.progress, self.exponent)
    }
}

pub(super) fn exponent(pointiness: f32) -> f32 {
    if pointiness >= 0.5 { pointiness } else { BLUNTEST + (0.5 - BLUNTEST) * 2. * pointiness }
}

pub(super) fn outline(progress: f32, exponent: f32) -> f32 {
    let inside = 1. - progress;
    (1. - inside * inside).powf(exponent)
}

pub(super) fn shaped(value: f32, reference: f32, floor: f32, progress: f32, exponent: f32) -> f32 {
    let profile = reference * outline(progress, exponent);
    let entry = (2. * progress - 1.).clamp(0., 1.);
    profile + (value.max(floor) - profile) * entry * entry * (3. - 2. * entry)
}

pub(super) fn mapping_output(brush: &BrushSnapshot, mapping: &BrushMapping, input: f32, transfer: Option<Transfer>) -> f32 {
    let width = mapping.input_max - mapping.input_min;
    let normalize = |input: f32| if width.abs() > f32::EPSILON { (input - mapping.input_min) / width } else { 0.0 };
    let natural = (brush.curve_evaluator == layer_core::CurveEvaluator::NaturalTable && mapping.sensor == BrushSensor::Pressure)
        .then(|| {
            let set = brush.natural_curves.as_ref()?;
            layer_core::ResponseChannel::for_pressure_target(mapping.target)
                .and_then(|ch| set.table(ch))
                .or_else(|| set.table(layer_core::ResponseChannel::PressureOverall))
        })
        .flatten();
    let sample = |x: f32| natural.map_or_else(|| mapping.curve.sample(x), |table| table.sample(x));
    let output = sample(normalize(input));
    match transfer {
        None => output.mul_add(mapping.output_scale, mapping.output_bias),
        Some(transfer) if mapping.output_scale == 0. => transfer.apply(1., |_| 1.) * mapping.output_bias,
        Some(transfer) => transfer.apply(output, |pressure| sample(normalize(pressure))).mul_add(mapping.output_scale, mapping.output_bias),
    }
}

pub(super) fn combine(target: f32, contribution: f32, combine: BrushCombine) -> f32 {
    match combine {
        BrushCombine::Replace => contribution,
        BrushCombine::Add => target + contribution,
        BrushCombine::Multiply => target * contribution,
    }
}

fn mapped_width(brush: &BrushSnapshot, mapping: &BrushMapping, pressure: f32, transfer: Option<Transfer>) -> f32 {
    tip_diameter(brush, combine(brush.resolved_diameter(), mapping_output(brush, mapping, pressure, transfer), mapping.combine))
}

fn full_width(brush: &BrushSnapshot, mapping: &BrushMapping) -> f32 {
    let base = brush.resolved_diameter();
    let finite = [0., 1.].into_iter().all(|pressure| {
        let output = mapping_output(brush, mapping, pressure, None);
        output.is_finite() && combine(base, output, mapping.combine).is_finite()
    });
    if finite { mapped_width(brush, mapping, 1., None) } else { tip_diameter(brush, brush.resolved_size_bounds().1) }
}

pub(crate) fn tapers(brush: &BrushSnapshot) -> bool {
    TaperPlan::new(brush, 1.).is_some()
}

pub fn can_taper(brush: &BrushSnapshot) -> bool {
    size_mapping(brush).is_some_and(|size| size.tapers)
}

struct SizeMapping<'a> {
    index: usize,
    pressure: &'a BrushMapping,
    extra_sizes: bool,
    tapers: bool,
}

fn size_mapping(brush: &BrushSnapshot) -> Option<SizeMapping<'_>> {
    let rendering = brush.rendering;
    let allowed_blend = rendering.blend_mode == BrushBlendMode::Normal
        || (brush.contact.is_some() && rendering.blend_mode == BrushBlendMode::Multiply);
    if brush.execution != BrushExecution::Dry
        || brush.mixes_stamp_paint()
        || !allowed_blend
        || rendering.edge_width != 0.
        || brush.transport.is_some()
        || brush.stabilization.filter == layer_core::InputFilter::Ordered
        || brush.diameter.partial_cmp(&0.) != Some(std::cmp::Ordering::Greater)
    {
        return None;
    }
    if let Some(contact) = brush.contact {
        let expected = if contact.dry.is_some() { BrushAccumulation::Flow } else { BrushAccumulation::Uniform };
        if contact.bristles.is_some()
            || rendering.accumulation != expected
            || rendering.wet_edge != 0.
            || rendering.burnt_edge != 0.
        {
            return None;
        }
    }
    let (mut pressure_size, mut extra_sizes, mut tapers) = (None, false, true);
    for (index, mapping) in brush.mappings.iter().take(MAX_BRUSH_MAPPINGS).enumerate() {
        if mapping.target != BrushTarget::Diameter {
            continue;
        }
        if mapping.sensor == BrushSensor::Pressure {
            if pressure_size.is_some() {
                return None;
            }
            pressure_size = Some((index, mapping));
        } else {
            extra_sizes = true;
            tapers &= mapping.combine == BrushCombine::Multiply;
        }
    }
    let (index, size) = pressure_size?;
    let rising = size.output_scale.partial_cmp(&0.) == Some(std::cmp::Ordering::Greater);
    let flat = size.output_scale == 0.
        && size.output_bias.is_finite()
        && size.output_bias > 0.
        && size.combine != BrushCombine::Add;
    if size.input_max.partial_cmp(&size.input_min) != Some(std::cmp::Ordering::Greater)
        || !(rising || flat)
        || size.curve.samples.windows(2).any(|pair| pair[1].partial_cmp(&pair[0]).is_none_or(std::cmp::Ordering::is_lt))
    {
        return None;
    }
    Some(SizeMapping { index, pressure: size, extra_sizes, tapers })
}

impl TaperPlan {
    pub(crate) fn new(brush: &BrushSnapshot, diameter_scale: f32) -> Option<Self> {
        let pooling = if brush.contact_pooling_active() { brush.contact.map_or(0., |c| c.pooling) } else { 0. };
        let size = size_mapping(brush)?;
        let lengths = match brush.taper.lengths() {
            Some(lengths) if size.tapers => lengths,
            _ if pooling > 0. => [0.; 2],
            _ => return None,
        };
        let full_width = full_width(brush, size.pressure);
        let page_width = if size.extra_sizes {
            let upper = brush.mapped_target_range(BrushTarget::Diameter, false).1;
            let bound = if upper.is_finite() { tip_diameter(brush, upper) } else { tip_diameter(brush, brush.resolved_size_bounds().1) };
            full_width.max(bound)
        } else {
            full_width
        };
        let extent = brush.contact.and_then(|c| c.dry).map_or(1., BrushDryMedia::extent);
        let pointiness = if brush.taper.mode == TaperMode::Auto {
            layer_core::BrushTaper::AUTO_POINTINESS
        } else {
            brush.taper.pointiness
        };
        Some(Self {
            proportional: brush.taper.mode == TaperMode::Proportional,
            speed_end: brush.taper.mode == TaperMode::Auto,
            extra_sizes: size.extra_sizes,
            pooling,
            lengths,
            exponent: exponent(pointiness),
            mapping: size.index,
            full_width,
            unit: brush.resolved_diameter(),
            contact_unit: contact_diameter(brush, diameter_scale),
            pages: MAX_HELD_PAGES.max(Self::contact_pages(page_width * extent)),
            stamp: brush.contact.is_none().then(|| StampThin::new(brush)),
            breakup: brush.contact_breakup_active(),
            exact: brush.contact_breakup_active() || pooling > 0.,
        })
    }

    fn contact_pages(width: f32) -> usize {
        let tile = layer_core::raster::TILE_SIZE as f32;
        let radius = 0.5 * width;
        let swept = Dab {
            center: Point { x: 0., y: 0. },
            radii: [radius; 2],
            rotation: [1., 0.],
            motion: [0.; 2],
            color_rgba_linear: [0.; 4],
            flow: 0.,
            hardness: 0.,
            texture_sign: [1.; 2],
            material: [0.; 4],
            previous: [radius, radius, 1., 0.],
            contact: [0.; 4],
            previous_contact: [0.; 4],
        }
        .bounds();
        let span = ((swept.max.x - swept.min.x) / tile).ceil() as usize + 1;
        span * span
    }

    fn end_scale(&self, lift_speed: f32) -> f32 {
        if !self.speed_end {
            return 1.0;
        }
        let widths_per_sec = lift_speed / self.contact_unit;
        let low = 1.0 + 3.0 * self.pooling;
        let high = 12.0;
        let t = ((widths_per_sec - low) / (high - low).max(1.0)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    fn zones(&self, length: f32, cap: Option<Cap>, end_scale: f32) -> [f32; 2] {
        let grown = cap.map_or(length, |cap| length.min(cap.frozen));
        let [start, end] = if self.proportional {
            self.lengths.map(|len| (len * grown).min(PROPORTIONAL_LIMIT_WIDTHS * self.full_width))
        } else {
            let total = (self.lengths[0] + self.lengths[1]) * self.full_width;
            let fit = if total > 0. { (grown / total).min(1.) } else { 0. };
            self.lengths.map(|len| len * self.full_width * fit)
        };
        [start, cap.map_or(end, |cap| end.min(length - cap.edge)) * end_scale]
    }

    fn edge(&self, length: f32, cap: Option<Cap>) -> f32 {
        length - self.zones(length, cap, 1.0)[1]
    }

    fn profile_from(&self, real: f32, visible: f32, cap: Option<Cap>, entry: f32, end_scale: f32) -> Profile {
        let zones = self.zones(real, cap, end_scale);
        let scale = if self.proportional || cap.is_some() { 1. } else { (real / (2. * self.full_width)).min(1.) };
        Profile { plan: *self, zones, entry, length: visible, scale }
    }

    fn settled(&self, last: Option<&ContactRecord>, length: f32, window: &Window) -> bool {
        let Some(last) = last else {
            return true;
        };
        let cap = window.cap;
        let start = cap.is_some()
            || self.lengths == [0.; 2]
            || if self.proportional {
                self.lengths[0] <= 0. || self.lengths[0] * length >= PROPORTIONAL_LIMIT_WIDTHS * self.full_width
            } else {
                length >= (self.lengths[0] + self.lengths[1]).max(2.) * self.full_width
            };
        let end = (self.lengths[1] <= 0. || last.pose.stroke_distance <= self.edge(length, cap))
            && (self.pooling <= 0.
                || last.pose.stroke_distance <= length - self.pool_reach()
                || window.front().is_none_or(|front| last.index < front));
        start && end
    }

    fn overfilled(&self, [records, tiles, pages, drawn]: [usize; 4]) -> bool {
        let tile = layer_core::raster::TILE_SIZE as usize;
        (self.exact && drawn > MAX_HELD_DRAWN_PAGES * tile * tile)
            || records > 1
                && (records > MAX_HELD_CONTACTS
                    || records * std::mem::size_of::<ContactRecord>() + tiles * std::mem::size_of::<Dab>() > MAX_HELD_BYTES
                    || pages > self.pages)
    }

    pub(super) fn pool_reach(&self) -> f32 {
        POOL_REACH_WIDTHS * self.contact_unit
    }

    fn pool_scale(&self, pose: DynamicPoint) -> f32 {
        pool_scale(self.pooling, self.contact_unit, pose)
    }

    fn progress_at(&self, outline: f32) -> f32 {
        1. - (1. - outline.max(0.).powf(1. / self.exponent)).max(0.).sqrt()
    }

    fn transfer(&self, progress: f32, pressure: f32, floor: f32) -> Option<Transfer> {
        (progress < 1.).then(|| Transfer { mapping: self.mapping, progress: progress.max(0.), exponent: self.exponent, pressure, floor })
    }
}

impl Profile {
    fn edge(&self) -> f32 {
        self.length - self.zones[1]
    }

    fn reach_after(&self, before: &ContactRecord, pressure: f32) -> f32 {
        let reach = if before.pose.stroke_distance >= self.edge() { before.reach } else { self.entry };
        reach.max(pressure)
    }

    fn distance(&self, zone: usize, progress: f32) -> f32 {
        let along = 1. - (1. - progress) / self.scale;
        if zone == 0 { along * self.zones[0] } else { self.length - along * self.zones[1] }
    }

    fn progress(&self, zone: usize, distance: f32) -> f32 {
        if self.zones[zone] <= 0. {
            return 1.;
        }
        let along = if zone == 0 { distance / self.zones[0] } else { (self.length - distance) / self.zones[1] };
        1. - self.scale * (1. - along)
    }

    pub(super) fn transfer(&self, distance: f32, peak: f32, reach: f32) -> Option<Transfer> {
        let starting = self.plan.transfer(self.progress(0, distance), peak, 0.);
        let ending = self.plan.transfer(self.progress(1, distance), reach, reach.min(self.entry));
        match (starting, ending) {
            (Some(starting), Some(ending)) if ending.progress < starting.progress => Some(ending),
            (starting, ending) => starting.or(ending),
        }
    }

    fn insertions(
        &self,
        from: f32,
        to: f32,
        ends: [(f32, f32); 2],
        tolerance: f32,
        tone_tolerance: Option<f32>,
        at: impl Fn(f32) -> (f32, f32),
    ) -> Vec<f32> {
        let mut inserted = Vec::new();
        if to.partial_cmp(&from) != Some(std::cmp::Ordering::Greater) {
            return inserted;
        }
        let parameter = |distance: f32| ((distance - from) / (to - from)).clamp(0., 1.);
        let value = |distance: f32| match distance {
            _ if distance == from => ends[0],
            _ if distance == to => ends[1],
            _ => at(parameter(distance)),
        };
        let total_zones = self.zones[0] + self.zones[1];
        let meeting = if total_zones > 0. { self.length * self.zones[0] / total_zones } else { 0. };
        let parts = [(0, from, to.min(self.zones[0]).min(meeting)), (1, from.max(self.length - self.zones[1]).max(meeting), to)];
        for (zone, low, high) in parts.into_iter().filter(|(zone, low, high)| self.zones[*zone] > 0. && high > low) {
            if tone_tolerance.is_some() && low > from {
                let boundary = parameter(low);
                if inserted.last().is_none_or(|&last| boundary > last) {
                    inserted.push(boundary);
                }
            }
            let (width_low, tone_low) = value(low);
            let (width_high, tone_high) = value(high);
            let width_steps = ((width_high - width_low).abs() / tolerance).ceil();
            let tone_steps = tone_tolerance.map_or(0., |limit| ((tone_high - tone_low).abs() / limit).ceil());
            let steps = width_steps.max(tone_steps).min(MAX_INSERTIONS);
            let shape = |distance: f32| outline(self.progress(zone, distance).clamp(0., 1.), self.plan.exponent);
            let (start, end) = (shape(low), shape(high));
            if steps > 1. && start != end {
                inserted.extend((1..steps as usize).map(|step| {
                    let along = 1. - (1. - self.plan.progress_at(start + (end - start) * step as f32 / steps)) / self.scale;
                    parameter(if zone == 0 { along * self.zones[0] } else { self.length - along * self.zones[1] })
                }));
            }
            if tone_tolerance.is_some() && high < to {
                let boundary = parameter(high);
                if inserted.last().is_none_or(|&last| boundary > last) {
                    inserted.push(boundary);
                }
            }
        }
        inserted
    }
}

fn between(from: DynamicPoint, to: DynamicPoint, t: f32) -> DynamicPoint {
    let elapsed = (f64::from(from.point.elapsed_micros)
        + (f64::from(to.point.elapsed_micros) - f64::from(from.point.elapsed_micros)) * f64::from(t)) as u32;
    let twist = super::mix_angle_unwrapped(from.point.twist, to.point.twist, t, std::f32::consts::TAU);
    let dir = super::mix_angle_unwrapped(from.direction_turns, to.direction_turns, t, 1.0);
    super::lerp_dynamic(from, to, t, elapsed, twist, dir)
}

#[derive(Clone, Copy, Debug, Default)]
struct HeldSlice {
    end: u32,
    records: usize,
    dabs: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Release {
    Settled,
    All,
    First(usize),
}

#[derive(Clone, Debug, Default)]
struct Maxima(Vec<VecDeque<f32>>);

impl Maxima {
    fn push(&mut self, value: f32) {
        let len = self.0.first().map_or(0, VecDeque::len) + 1;
        let mut level = 0;
        while 1 << level <= len {
            let span = 1 << level;
            let next = match level {
                0 => value,
                _ => self.0[level - 1][len - span].max(self.0[level - 1][len - span / 2]),
            };
            if self.0.len() == level {
                self.0.push(VecDeque::new());
            }
            self.0[level].push_back(next);
            level += 1;
        }
    }

    fn drain(&mut self, count: usize) {
        for level in &mut self.0 {
            level.drain(..count.min(level.len()));
        }
    }

    fn max(&self, from: usize, to: usize) -> f32 {
        let level = (usize::BITS - 1 - (to + 1 - from).leading_zeros()) as usize;
        self.0[level][from].max(self.0[level][to + 1 - (1 << level)])
    }
}

#[derive(Clone, Debug, Default)]
struct Outline {
    staged: u64,
    kept: VecDeque<u64>,
    anchor: Option<(Dab, f32, u64, u8)>,
    run: Vec<(Dab, f32, u8)>,
    multiple: usize,
    intervals: Maxima,
}

impl Outline {
    fn push(&mut self, record: &ContactRecord, dab: Dab, unit: f32, stamp: Option<StampThin>, exact: bool) {
        let sequence = self.staged;
        self.staged += 1;
        self.multiple += usize::from(record.copies != 1);
        if exact || stamp.is_some_and(|s| s.keep_all) { return; }
        let mark = if stamp.is_some() { record.pose.stroke_distance } else { (record.pose.stroke_distance / unit).floor() };
        let node = (dab, mark, sequence, record.copies);
        let Some(anchor) = self.anchor else {
            self.kept.push_back(sequence);
            self.anchor = Some(node);
            return;
        };
        if let Some(&latest) = self.run.last() {
            let before_mark = self.run.len().checked_sub(2).map_or(anchor.1, |index| self.run[index].1);
            let fits = self.run.len() < PREVIEW_RUN && match stamp {
                Some(s) => {
                    let span = (sequence - anchor.2) as usize;
                    s.pair_fits((anchor.0, anchor.1, anchor.3), (dab, mark, record.copies), span)
                        && self.run.iter().all(|&(inner, _, copies)| s.inner_ok((&anchor.0, &dab), &inner, copies, span, f32::INFINITY))
                }
                None => latest.1 == before_mark && self.run.iter().all(|(inner, _, _)| redundant_at(&anchor.0, &dab, inner, f32::INFINITY, PATH_SHARE).is_some()),
            };
            if !fits {
                self.kept.push_back(sequence - 1);
                self.anchor = Some((latest.0, latest.1, sequence - 1, latest.2));
                self.run.clear();
            }
        }
        if stamp.is_some_and(|s| !s.skippable(&dab, record.copies) || !s.skippable(&self.anchor.unwrap().0, self.anchor.unwrap().3)) {
            if self.kept.back() != Some(&sequence) { self.kept.push_back(sequence); }
            self.anchor = Some(node);
            self.run.clear();
            return;
        }
        self.run.push((dab, mark, record.copies));
    }

    fn drain(&mut self, drained: impl Iterator<Item = ContactRecord>, remaining: usize) {
        let mut count = 0;
        for record in drained {
            self.multiple -= usize::from(record.copies != 1);
            count += 1;
        }
        self.intervals.drain(count);
        let base = self.staged - remaining as u64;
        while self.kept.front().is_some_and(|sequence| *sequence < base) {
            self.kept.pop_front();
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Footprint {
    pages: [i32; 4],
    area: usize,
}

impl Footprint {
    fn of(dab: &Dab) -> Self {
        let tile = layer_core::raster::TILE_SIZE as f32;
        let bounds = dab.bounds();
        if bounds.is_empty() {
            return Self { pages: [0, 0, -1, -1], area: 0 };
        }
        Self {
            pages: [bounds.min.x, bounds.min.y, bounds.max.x, bounds.max.y].map(|edge| (edge / tile).floor() as i32),
            area: ((bounds.max.x - bounds.min.x) * (bounds.max.y - bounds.min.y)).ceil() as usize,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Window {
    records: VecDeque<(f32, u32, usize)>,
    tiles: VecDeque<Footprint>,
    pages: HashMap<[i32; 2], u32>,
    drawn: usize,
    cap: Option<Cap>,
}

impl Window {
    fn front(&self) -> Option<u32> {
        self.records.front().map(|(_, index, _)| *index)
    }

    fn cover(&mut self, [x0, y0, x1, y1]: [i32; 4], added: bool) {
        for key in (y0..=y1).flat_map(|y| (x0..=x1).map(move |x| [x, y])) {
            let count = self.pages.entry(key).or_insert(0);
            if added {
                *count += 1;
            } else {
                *count -= 1;
                if *count == 0 {
                    self.pages.remove(&key);
                }
            }
        }
    }
}

trait Allowance {
    fn held(&self) -> [usize; 4];
    fn add(&mut self, footprint: Footprint);
    fn first_from(&self, distance: f32) -> Option<u32>;
    fn enter(&mut self, record: (f32, u32, usize));
    fn leave(&mut self) -> Option<f32>;
    fn cap(&mut self) -> &mut Option<Cap>;

    fn push<'a>(&mut self, plan: &TaperPlan, record: &ContactRecord, dabs: impl IntoIterator<Item = &'a Dab>) {
        let mut count = 0;
        for dab in dabs {
            self.add(Footprint::of(dab));
            count += 1;
        }
        self.enter((record.pose.stroke_distance, record.index, count));
        while plan.overfilled(self.held()) {
            let edge = self.leave().unwrap_or(record.pose.stroke_distance);
            let cap = self.cap();
            *cap = Some(Cap { frozen: cap.map_or(record.pose.stroke_distance, |cap| cap.frozen), edge });
        }
    }
}

impl Allowance for Window {
    fn held(&self) -> [usize; 4] {
        [self.records.len(), self.tiles.len(), self.pages.len(), self.drawn]
    }

    fn add(&mut self, footprint: Footprint) {
        self.cover(footprint.pages, true);
        self.drawn += footprint.area;
        self.tiles.push_back(footprint);
    }

    fn first_from(&self, distance: f32) -> Option<u32> {
        self.records.get(self.records.partition_point(|(at, _, _)| *at < distance)).map(|(_, index, _)| *index)
    }

    fn enter(&mut self, record: (f32, u32, usize)) {
        self.records.push_back(record);
    }

    fn leave(&mut self) -> Option<f32> {
        let (_, _, dabs) = self.records.pop_front().unwrap_or_default();
        for _ in 0..dabs {
            if let Some(footprint) = self.tiles.pop_front() {
                self.cover(footprint.pages, false);
                self.drawn -= footprint.area;
            }
        }
        self.records.front().map(|(distance, _, _)| *distance)
    }

    fn cap(&mut self) -> &mut Option<Cap> {
        &mut self.cap
    }
}

struct Speculation<'a> {
    window: &'a Window,
    left: usize,
    left_tiles: usize,
    records: VecDeque<(f32, u32, usize)>,
    tiles: VecDeque<Footprint>,
    pages: HashMap<[i32; 2], i64>,
    covered: usize,
    drawn: usize,
    cap: Option<Cap>,
}

impl<'a> Speculation<'a> {
    fn new(window: &'a Window) -> Self {
        Self {
            window,
            left: 0,
            left_tiles: 0,
            records: VecDeque::new(),
            tiles: VecDeque::new(),
            pages: HashMap::new(),
            covered: window.pages.len(),
            drawn: window.drawn,
            cap: window.cap,
        }
    }

    fn front(&self) -> Option<(f32, u32, usize)> {
        self.window.records.get(self.left).or(self.records.front()).copied()
    }

    fn cover(&mut self, [x0, y0, x1, y1]: [i32; 4], step: i64) {
        for key in (y0..=y1).flat_map(|y| (x0..=x1).map(move |x| [x, y])) {
            let held = i64::from(self.window.pages.get(&key).copied().unwrap_or(0));
            let delta = self.pages.entry(key).or_insert(0);
            let before = held + *delta;
            *delta += step;
            match (before > 0, before + step > 0) {
                (false, true) => self.covered += 1,
                (true, false) => self.covered -= 1,
                _ => {}
            }
        }
    }
}

impl Allowance for Speculation<'_> {
    fn held(&self) -> [usize; 4] {
        [
            self.window.records.len() - self.left + self.records.len(),
            self.window.tiles.len() - self.left_tiles + self.tiles.len(),
            self.covered,
            self.drawn,
        ]
    }

    fn add(&mut self, footprint: Footprint) {
        self.cover(footprint.pages, 1);
        self.drawn += footprint.area;
        self.tiles.push_back(footprint);
    }

    fn first_from(&self, distance: f32) -> Option<u32> {
        let held = &self.window.records;
        held.get(held.partition_point(|(at, _, _)| *at < distance).max(self.left))
            .or_else(|| self.records.get(self.records.partition_point(|(at, _, _)| *at < distance)))
            .map(|(_, index, _)| *index)
    }

    fn enter(&mut self, record: (f32, u32, usize)) {
        self.records.push_back(record);
    }

    fn leave(&mut self) -> Option<f32> {
        if let Some(&(_, _, dabs)) = self.window.records.get(self.left) {
            self.left += 1;
            for _ in 0..dabs {
                if let Some(&footprint) = self.window.tiles.get(self.left_tiles) {
                    self.left_tiles += 1;
                    self.cover(footprint.pages, -1);
                    self.drawn -= footprint.area;
                }
            }
        } else if let Some((_, _, dabs)) = self.records.pop_front() {
            for _ in 0..dabs {
                if let Some(footprint) = self.tiles.pop_front() {
                    self.cover(footprint.pages, -1);
                    self.drawn -= footprint.area;
                }
            }
        }
        self.front().map(|(distance, _, _)| distance)
    }

    fn cap(&mut self) -> &mut Option<Cap> {
        &mut self.cap
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct PoolStop {
    pub(super) distance: f32,
    scale: f32,
    pub(super) floor: u32,
}

#[derive(Clone, Debug, Default)]
pub(super) struct PoolStops {
    stops: Vec<PoolStop>,
    dwell: f32,
}

impl PoolStops {
    fn note(&mut self, plan: &TaperPlan, record: &ContactRecord, held: &impl Allowance) {
        let pose = record.pose;
        if plan.pooling > 0. && pose.pool_dwell > self.dwell && pose.stroke_distance > 0. {
            let scale = plan.pool_scale(pose);
            let floor = held.first_from(pose.stroke_distance - plan.pool_reach()).unwrap_or(record.index);
            match self.stops.last_mut() {
                Some(stop) if stop.distance == pose.stroke_distance && stop.floor == floor => stop.scale = stop.scale.max(scale),
                _ => self.stops.push(PoolStop { distance: pose.stroke_distance, scale, floor }),
            }
        }
        self.dwell = pose.pool_dwell;
    }

    fn drain_before(&mut self, distance: f32) {
        let passed = self.stops.partition_point(|stop| stop.distance < distance);
        self.stops.drain(..passed);
    }
}

#[derive(Clone, Debug)]
pub(super) struct Reach {
    counted: usize,
    sealed: usize,
    base: f32,
    tail: Vec<f32>,
}

impl Reach {
    fn at(&self, intervals: &Maxima, index: usize) -> f32 {
        let held = (index >= self.counted && self.counted < self.sealed).then(|| intervals.max(self.counted, index.min(self.sealed - 1)));
        let tail = index.checked_sub(self.sealed).and_then(|offset| self.tail.get(offset)).copied();
        self.base.max(held.unwrap_or(0.)).max(tail.unwrap_or(0.))
    }
}

#[derive(Clone, Copy)]
struct Chain<'a> {
    held: &'a VecDeque<ContactRecord>,
    sealed: usize,
    tail: &'a [ContactRecord],
    previous: Option<ContactRecord>,
}

impl Chain<'_> {
    fn len(&self) -> usize {
        self.sealed + self.tail.len()
    }

    fn get(&self, index: usize) -> ContactRecord {
        if index < self.sealed { self.held[index] } else { self.tail[index - self.sealed] }
    }

    fn before(&self, index: usize) -> Option<ContactRecord> {
        index.checked_sub(1).map(|index| self.get(index)).or(self.previous)
    }

    fn distance(&self, index: usize) -> f32 {
        self.get(index).pose.stroke_distance
    }

    fn after(&self, distance: f32) -> usize {
        let held = self.held.partition_point(|record| record.pose.stroke_distance < distance).min(self.sealed);
        if held < self.sealed { held } else { self.sealed + self.tail.partition_point(|record| record.pose.stroke_distance < distance) }
    }

    fn nearest(&self, distance: f32) -> usize {
        match self.after(distance) {
            0 => 0,
            after if after >= self.len() => self.len() - 1,
            after if distance - self.distance(after - 1) <= self.distance(after) - distance => after - 1,
            after => after,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Scratch {
    records: Vec<ContactRecord>,
    dabs: Vec<Dab>,
    shaped: Vec<Dab>,
    group: Vec<Dab>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct HeldStroke {
    cuts: Vec<u32>,
    sealed: usize,
    sealed_end: u32,
    released: usize,
    slices: VecDeque<HeldSlice>,
    records: VecDeque<ContactRecord>,
    dabs: VecDeque<Dab>,
    open: HeldSlice,
    previous: Option<(ContactRecord, Dab)>,
    breakup_history: Option<Box<BreakupHistory>>,
    completion: Option<completion::Path>,
    outline: Outline,
    window: Window,
    pool: PoolStops,
    scratch: Scratch,
}

impl HeldStroke {
    pub(crate) fn with_cuts(cuts: &[u32]) -> Self {
        Self { cuts: cuts.to_vec(), ..Self::default() }
    }

    pub(crate) fn cuts(&self) -> &[u32] {
        &self.cuts
    }

    pub(crate) fn fed(&self) -> u32 {
        self.sealed_end.max(self.open.end)
    }

    pub(crate) fn released(&self) -> usize {
        self.released
    }

    pub(crate) fn released_points(&self) -> usize {
        self.released.checked_sub(1).map_or(0, |last| self.cuts[last] as usize)
    }

    pub(crate) fn stage(&mut self, generator: &mut DabGenerator, dabs: impl IntoIterator<Item = Dab>, end: u32) {
        let first = self.records.len();
        self.open.records += generator.records.len();
        self.records.extend(generator.records.drain(..));
        let before = self.dabs.len();
        self.dabs.extend(dabs);
        self.open.dabs += self.dabs.len() - before;
        self.open.end = self.open.end.max(end);
        let unit = generator.taper.map_or(0.01, |plan| plan.unit);
        let stamp = generator.taper.and_then(|plan| plan.stamp);
        let exact = generator.taper.is_some_and(|plan| plan.exact);
        let mut dab = before;
        for record in self.records.range(first..) {
            let copies = usize::from(record.copies);
            if let Some(&first_copy) = self.dabs.get(dab) {
                self.outline.push(record, first_copy, unit, stamp, exact);
            }
            if let Some(plan) = &generator.taper {
                self.window.push(plan, record, self.dabs.range(dab.min(self.dabs.len())..(dab + copies).min(self.dabs.len())));
                self.pool.note(plan, record, &self.window);
            }
            dab += copies;
        }
    }

    pub(super) fn holding(plan: &TaperPlan, records: Vec<ContactRecord>, dabs: &[Dab]) -> Self {
        let mut held = Self::default();
        let mut dab = 0;
        for record in &records {
            let copies = usize::from(record.copies);
            held.outline.intervals.push(record.interval);
            held.window.push(plan, record, dabs.get(dab..dab + copies).unwrap_or_default());
            held.pool.note(plan, record, &held.window);
            dab += copies;
        }
        held.records = records.into();
        held
    }

    #[cfg(test)]
    pub(crate) fn capped(&self) -> bool {
        self.window.cap.is_some()
    }

    #[cfg(test)]
    pub(crate) fn retained(&self) -> usize {
        self.records.len()
    }

    #[cfg(test)]
    pub(super) fn stops(&self) -> &[PoolStop] {
        &self.pool.stops
    }

    pub(crate) fn at_cut(&self, end: u32) -> bool {
        self.cuts.get(self.sealed) == Some(&end)
    }

    pub(crate) fn finishes_alone(&self, end: u32) -> bool {
        self.at_cut(end) && self.cuts.get(self.sealed + 1) == Some(&end)
    }

    pub(crate) fn seal(&mut self) {
        let end = self.open.end.max(self.sealed_end);
        if end == self.sealed_end && self.open.records == 0 && self.open.dabs == 0 {
            return;
        }
        if let Some(&cut) = self.cuts.get(self.sealed) {
            debug_assert_eq!(cut, end, "a regenerated group ends at its recorded cut");
        }
        let first = self.records.len() - self.open.records;
        for record in self.records.range(first..) {
            self.outline.intervals.push(record.interval);
        }
        self.sealed += 1;
        self.sealed_end = end;
        self.slices.push_back(HeldSlice { end, ..self.open });
        self.open = HeldSlice::default();
    }

    fn chain<'a>(&'a self, tail: &'a [ContactRecord]) -> Chain<'a> {
        Chain { held: &self.records, sealed: self.records.len() - self.open.records, tail, previous: self.previous.map(|(record, _)| record) }
    }

    fn profile(&self, plan: &TaperPlan, tail: &[ContactRecord], real: f32, visible: f32, lift_speed: f32, cap: Option<Cap>) -> (Profile, Reach) {
        let chain = self.chain(tail);
        let end_scale = plan.end_scale(lift_speed);
        let edge = visible - plan.zones(real, cap, end_scale)[1];
        let inner = chain.after(edge);
        let before = chain.before(inner);
        let entry = before.filter(|_| inner < chain.len()).map(|from| {
            let (from, to) = (from.pose, chain.get(inner).pose);
            let t = (edge - from.stroke_distance) / (to.stroke_distance - from.stroke_distance);
            from.point.pressure + (to.point.pressure - from.point.pressure) * t
        });
        let counted = if before.is_some_and(|before| before.pose.stroke_distance >= edge) { inner } else { inner + 1 };
        let base = if inner < chain.len() { chain.get(inner).pose.point.pressure } else { 0. }.max(entry.unwrap_or(0.));
        let mut running = 0f32;
        let tail = (chain.sealed..chain.len())
            .map(|index| {
                if index >= counted {
                    running = running.max(chain.get(index).interval);
                }
                running
            })
            .collect();
        let reach = Reach { counted, sealed: chain.sealed, base, tail };
        (plan.profile_from(real, visible, cap, entry.unwrap_or(f32::INFINITY), end_scale), reach)
    }

    fn reached(&self, reach: &Reach, chain: &Chain, index: usize) -> ContactRecord {
        ContactRecord { reach: reach.at(&self.outline.intervals, index), ..chain.get(index) }
    }

    pub(super) fn profiled(&self, plan: &TaperPlan, length: f32, lift_speed: f32) -> (Profile, Vec<ContactRecord>) {
        let (profile, reach) = self.profile(plan, &[], length, length, lift_speed, self.window.cap);
        let chain = self.chain(&[]);
        (profile, (0..chain.len()).map(|index| self.reached(&reach, &chain, index)).collect())
    }

    pub(crate) fn release(
        &mut self,
        generator: &DabGenerator,
        brush: &BrushSnapshot,
        release: Release,
        mut emit: impl FnMut(&[Dab]),
    ) {
        let Some(plan) = generator.taper else {
            return;
        };
        let complete = has_completions(brush);
        let length = generator.modeled_length();
        let (profile, reach) = self.profile(&plan, &[], length, length, generator.lift_speed(), self.window.cap);
        let breakup_response = plan.breakup.then(|| generator.breakup_response(brush));
        let mut breakup_history = plan.breakup.then(|| self.breakup_history.get_or_insert_with(|| Box::new(BreakupHistory::default())).as_mut());
        let (mut records_done, mut dabs_done, mut count, mut group_end, mut recorded) = (0, 0, 0, None, 0);
        let Scratch { records: owned, dabs: input, shaped, group } = &mut self.scratch;
        group.clear();
        for slice in &self.slices {
            let last = slice.records.checked_sub(1).map(|offset| &self.records[records_done + offset]);
            let settled = match release {
                Release::All => true,
                Release::First(target) => count < target,
                Release::Settled => plan.settled(last, length, &self.window),
            };
            if !settled {
                break;
            }
            owned.clear();
            owned.extend((records_done..records_done + slice.records).map(|index| ContactRecord {
                reach: reach.at(&self.outline.intervals, index),
                ..self.records[index]
            }));
            input.clear();
            input.extend(self.dabs.range(dabs_done..dabs_done + slice.dabs));
            shaped.clear();
            generator.shape(brush, &profile, owned, self.previous, input, false, SAVED, &self.pool.stops, breakup_response.zip(breakup_history.as_deref_mut()), shaped);
            self.previous = owned.last().copied().zip(shaped.last().copied()).or(self.previous);
            if complete {
                let final_recorded = release == Release::All
                    && self.released + recorded + 1 == self.cuts.len()
                    && count + 1 == self.slices.len();
                complete_dabs(self.completion.get_or_insert_default(), shaped, final_recorded);
            }
            if self.released + recorded < self.cuts.len() {
                debug_assert_eq!(self.cuts[self.released + recorded], slice.end, "a recorded group is released whole");
                emit(shaped);
                recorded += 1;
            } else {
                group.extend_from_slice(shaped);
                group_end = Some(slice.end);
            }
            records_done += slice.records;
            dabs_done += slice.dabs;
            count += 1;
        }
        if release == Release::All && complete && let Some(path) = self.completion.as_mut() {
            path.finish_shaped(group);
        }
        if let Some(end) = group_end {
            emit(group);
            self.cuts.push(end);
            recorded += 1;
        } else if !group.is_empty() {
            emit(group);
            if self.released + recorded >= self.cuts.len() {
                self.cuts.push(self.sealed_end);
            }
            recorded += 1;
        }
        self.slices.drain(..count);
        let remaining = self.records.len() - records_done;
        self.outline.drain(self.records.drain(..records_done), remaining);
        self.dabs.drain(..dabs_done);
        if let Some((previous, _)) = self.previous {
            self.pool.drain_before(previous.pose.stroke_distance);
        }
        self.released += recorded;
    }

    pub(crate) fn present(&self, tip: &mut DabGenerator, brush: &BrushSnapshot, scale: f32, real: Option<f32>, start: usize, output: &mut Vec<Dab>) {
        let Some(plan) = tip.taper else {
            return;
        };
        let breakup_response = plan.breakup.then(|| tip.breakup_response(brush));
        let mut preview_history = plan.breakup.then(|| self.breakup_history.as_deref().cloned().unwrap_or_default());
        let strands = has_strands(brush).then(|| contact_diameter(brush, tip.diameter_scale));
        let tail = std::mem::take(&mut tip.records);
        let chain = self.chain(&tail);
        if chain.len() == 0 {
            Self::finish_present(output, start, 0, Vec::new(), self.previous, Vec::new(), strands, breakup_response.zip(preview_history.as_mut()));
            if has_completions(brush) && let Some(mut path) = self.completion.clone() {
                let mut preview = output.split_off(start);
                complete_dabs(&mut path, &mut preview, true);
                output.extend(preview);
            }
            return;
        }
        let (held, sealed_dabs) = (chain.sealed, self.dabs.len() - self.open.dabs);
        let recorded = tail.iter().map(|record| usize::from(record.copies)).sum::<usize>();
        let firsts: Vec<usize> = if self.outline.multiple == 0 && recorded == tail.len() {
            Vec::new()
        } else {
            (0..chain.len())
                .scan(0, |dabs, index| {
                    let first = *dabs;
                    *dabs += usize::from(chain.get(index).copies);
                    Some(first)
                })
                .collect()
        };
        let first = |index: usize| firsts.get(index).copied().unwrap_or(index);
        let dab = |at: usize| if at < sealed_dabs { self.dabs[at] } else { output[start + at - sealed_dabs] };
        let visible = tip.modeled_length();
        let mut window = Speculation::new(&self.window);
        let mut pool = self.pool.clone();
        let mut at = start;
        for record in &tail {
            let copies = usize::from(record.copies);
            window.push(&plan, record, output.get(at..at + copies).unwrap_or_default());
            pool.note(&plan, record, &window);
            at += copies;
        }
        let pool_stops = pool.stops;
        let (profile, reach) = self.profile(&plan, &tail, real.unwrap_or(visible), visible, tip.lift_speed(), window.cap);
        let resolution = if plan.exact { SAVED } else { Resolution { share: PREVIEW_SHARE, minimum: 0.5 / scale.max(f32::EPSILON), preview: Some(scale.max(f32::EPSILON)) } };
        let collect_contacts = |indices: &mut dyn Iterator<Item = usize>| -> (Vec<_>, Vec<_>) {
            let (mut recs, mut dabs) = (Vec::new(), Vec::new());
            for index in indices {
                let base_dab = first(index);
                dabs.extend((base_dab..base_dab + usize::from(chain.get(index).copies)).map(dab));
                recs.push(self.reached(&reach, &chain, index));
            }
            (recs, dabs)
        };
        let mut stamp_indices = Vec::new();
        let ((held_records, held_dabs), (tail_records, tail_dabs)) = if plan.exact || plan.stamp.is_some_and(|s| s.keep_all) {
            (collect_contacts(&mut (0..held)), collect_contacts(&mut (held..chain.len())))
        } else {
            let base = self.outline.staged - self.records.len() as u64;
            let mut kept: Vec<usize> = self.outline.kept.iter().map(|sequence| (sequence - base) as usize).filter(|index| *index < held).collect();
            kept.extend([0, held.saturating_sub(1)].into_iter().filter(|_| held > 0));
            kept.extend(held..chain.len());
            for zone in [0, 1].into_iter().filter(|zone| profile.zones[*zone] > 0.) {
                kept.extend(samples().map(|progress| profile.distance(zone, progress)).filter(|target| target.is_finite()).map(|target| chain.nearest(target)));
            }
            let varies = varies(brush);
            if varies {
                kept.extend(0..chain.after(profile.distance(0, 1.)));
                kept.extend(chain.after(profile.distance(1, 1.))..chain.len());
            }
            kept.sort_unstable();
            kept.dedup();
            if !varies {
                let eval = |index: usize| {
                    let (current, original) = (self.reached(&reach, &chain, index), dab(first(index)));
                    let transfer = profile.transfer(current.pose.stroke_distance, current.peak, current.reach);
                    let shaped = transfer.map_or(original, |transfer| if plan.stamp.is_some() {
                        let evaluated = tip.evaluate_variant(&mut Evaluation::default(), current.pose, brush, current.variant, current.index, Some(transfer));
                        let mut dab = tip.finish_stamp_copy(brush, Some(&evaluated), &current, original, 0);
                        if index >= held { dab.center = original.center; }
                        dab
                    } else {
                        tip.estimated(brush, &plan, &original, &current, current.pose, Some(transfer))
                    });
                    (shaped, transfer.is_some())
                };
                let mut list: Vec<(usize, Dab, bool)> = Vec::with_capacity(kept.len());
                for index in kept {
                    let (shaped, tapered) = eval(index);
                    if let Some(stamp) = plan.stamp
                        && let Some(&(prev, prev_dab, _)) = list.last()
                        && index > prev + 1
                        && !stamp.pair_fits((prev_dab, chain.distance(prev), chain.get(prev).copies), (shaped, chain.distance(index), chain.get(index).copies), index - prev)
                    {
                        list.extend((prev + 1..index).map(|inner| (inner, eval(inner).0, false)));
                    }
                    list.push((index, shaped, plan.stamp.is_some() && index < held && !tapered && self.outline.kept.binary_search(&(base + index as u64)).is_ok()));
                }
                kept = selection_by(list.len(), |a, m, e| match plan.stamp {
                    Some(stamp) => {
                        let ((ia, da, _), (im, dm, pin), (ie, de, _)) = (list[a], list[m], list[e]);
                        let span = ie - ia;
                        !pin && stamp.pair_fits((da, chain.distance(ia), chain.get(ia).copies), (de, chain.distance(ie), chain.get(ie).copies), span)
                            && stamp.inner_ok((&da, &de), &dm, chain.get(im).copies, span, scale)
                    }
                    None => (chain.distance(list[m].0) / plan.unit).floor() == (chain.distance(list[m - 1].0) / plan.unit).floor()
                        && redundant_at(&list[a].1, &list[e].1, &list[m].1, scale, THIN_SHARE).is_some(),
                }).into_iter().map(|pos| list[pos].0).collect();
            }
            let split = kept.partition_point(|index| *index < held);
            let collected = (collect_contacts(&mut kept[..split].iter().copied()), collect_contacts(&mut kept[split..].iter().copied()));
            if plan.stamp.is_some_and(|s| s.flow && s.analytic && !s.keep_all) { stamp_indices = kept; }
            collected
        };
        let mut shaped = Vec::new();
        tip.shape(brush, &profile, &held_records, self.previous, &held_dabs, false, resolution, &pool_stops, breakup_response.zip(preview_history.as_mut()), &mut shaped);
        let joint = held_records.last().copied().zip(shaped.last().copied()).or(self.previous);
        let mut body = Vec::new();
        tip.shape(brush, &profile, &tail_records, joint, &tail_dabs, true, resolution, &pool_stops, breakup_response.zip(preview_history.as_mut()), &mut body);
        Self::finish_present(output, start, recorded, body, joint, shaped, strands, breakup_response.zip(preview_history.as_mut()));
        if !stamp_indices.is_empty() { compensate_stamp_flow(&chain, &stamp_indices, &mut output[start..]); }
        if has_completions(brush) {
            let mut path = self.completion.clone().unwrap_or_default();
            let mut preview = output.split_off(start);
            complete_dabs(&mut path, &mut preview, true);
            output.extend(preview);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_present(
        output: &mut Vec<Dab>, start: usize, recorded: usize, body: Vec<Dab>,
        joint: Option<(ContactRecord, Dab)>, held: Vec<Dab>, strands: Option<f32>,
        mut breakup: Option<(BreakupResponse, &mut BreakupHistory)>,
    ) {
        let (carry_breakup, shaped) = (breakup.is_some(), body.len());
        output.splice(start..start + recorded, body);
        if let Some(mut link) = output[start..start + shaped].last().copied().or(joint.map(|(_, dab)| dab)) {
            for dab in &mut output[start + shaped..] {
                let (incoming, p_start, p_end) = (incoming_heading(&link), dab.material[2], dab.material[1]);
                let rest_override = carry_breakup && (p_start - link.material[1]).abs() > 1e-6;
                *dab = Dab {
                    center: dab.center, motion: dab.motion,
                    previous: [link.radii[0], link.radii[1], link.rotation[0], link.rotation[1]],
                    previous_contact: link.contact, ..link
                };
                if carry_breakup {
                    dab.material[2] = if rest_override { p_start } else { link.material[1] };
                    if rest_override { dab.material[1] = p_end; }
                }
                if let Some(diameter) = strands { extend_strands(incoming, dab, diameter); }
                if let Some((response, history)) = breakup.as_mut() { history.stamp_and_push(dab, *response); }
                if strands.is_some() { link = *dab; }
            }
        }
        output.splice(start..start, held);
    }
}

pub(super) fn in_reach<'a>(stops: impl Iterator<Item = &'a PoolStop>, reach: f32, to: f32, index: u32) -> impl Iterator<Item = &'a PoolStop> {
    stops.take_while(move |stop| stop.distance - reach <= to && index >= stop.floor).take(POOL_STOPS_IN_REACH)
}

fn samples() -> impl Iterator<Item = f32> {
    let geometric = std::iter::successors(Some(FIRST_SAMPLE), |progress| Some(progress * SAMPLE_RATIO)).take_while(|progress| *progress < 1.);
    [0., 0.5, 1.].into_iter().chain(geometric)
}

fn varies(brush: &BrushSnapshot) -> bool {
    (supports_tip_variation(brush) && brush.shape.size_jitter != 0.)
        || brush.mappings.iter().take(MAX_BRUSH_MAPPINGS).any(|mapping| {
            mapping.target == BrushTarget::Diameter && mapping.sensor == BrushSensor::Random
        })
        || (brush.is_stamp()
            && (brush.path.jitter_along != 0.
                || brush.path.jitter_across != 0.
                || brush.mappings.iter().any(|mapping| {
                    matches!(mapping.target, BrushTarget::ScatterAlong | BrushTarget::ScatterAcross)
                })))
}

fn redundant_at(from: &Dab, to: &Dab, dab: &Dab, scale: f32, share: f32) -> Option<f32> {
    let along = [to.center.x - from.center.x, to.center.y - from.center.y];
    let length = along[0] * along[0] + along[1] * along[1];
    let t = if length > 0. {
        (((dab.center.x - from.center.x) * along[0] + (dab.center.y - from.center.y) * along[1]) / length).clamp(0., 1.)
    } else {
        0.
    };
    let mix = |a: f32, b: f32| a + (b - a) * t;
    let tolerance = (0.5 / scale.max(f32::EPSILON)).max(share * dab.radii[0].min(dab.radii[1]));
    let offset = (dab.center.x - mix(from.center.x, to.center.x)).hypot(dab.center.y - mix(from.center.y, to.center.y));
    (offset + (dab.radii[0] - mix(from.radii[0], to.radii[0])).abs().max((dab.radii[1] - mix(from.radii[1], to.radii[1])).abs())
        <= tolerance
        && (dab.contact[0] - mix(from.contact[0], to.contact[0])).abs() <= 0.02
        && (dab.rotation[0] - mix(from.rotation[0], to.rotation[0])).abs().max((dab.rotation[1] - mix(from.rotation[1], to.rotation[1])).abs()) <= 0.02)
        .then_some(t)
}

fn same_look(a: &Dab, b: &Dab, dab: &Dab, t: f32, tol: f32) -> bool {
    let mix = |x: f32, y: f32| x + (y - x) * t;
    dab.previous[3] == a.previous[3] && dab.texture_sign == a.texture_sign
        && (dab.flow - mix(a.flow, b.flow)).abs() <= tol && (dab.hardness - mix(a.hardness, b.hardness)).abs() <= tol
        && (dab.material[0] - mix(a.material[0], b.material[0])).abs() <= tol
        && (0..4).all(|i| (dab.color_rgba_linear[i] - mix(a.color_rgba_linear[i], b.color_rgba_linear[i])).abs() <= tol)
}

fn stamp_fits(a: &Dab, b: &Dab, arc: f32) -> bool {
    let (dx, dy) = (b.center.x - a.center.x, b.center.y - a.center.y);
    let dist = dx.hypot(dy);
    let radius = |d: &Dab| {
        if dist <= f32::EPSILON { return d.radii[0].min(d.radii[1]); }
        let (ux, uy) = (dx / dist, dy / dist);
        let denom = ((d.rotation[0] * ux + d.rotation[1] * uy) / d.radii[0].max(f32::EPSILON))
            .hypot((-d.rotation[1] * ux + d.rotation[0] * uy) / d.radii[1].max(f32::EPSILON));
        if denom > 0. { 1. / denom } else { d.radii[0].min(d.radii[1]) }
    };
    arc.max(dist) <= STAMP_STEP * (radius(a) + radius(b))
}

fn compensate_stamp_flow(chain: &Chain<'_>, kept: &[usize], dabs: &mut [Dab]) {
    let mut offset = 0;
    for (pos, &index) in kept.iter().enumerate() {
        let copies = usize::from(chain.get(index).copies);
        let weight = 0.5 * (if pos > 0 { index - kept[pos - 1] } else { 1 } + if pos + 1 < kept.len() { kept[pos + 1] - index } else { 1 }) as f32;
        if copies == 1 && weight > 1. && let Some(dab) = dabs.get_mut(offset) && dab.hardness <= SOFT_FLOW_MAX_HARDNESS {
            let alpha = dab.color_rgba_linear[3].clamp(0., 1.);
            let dose = (dab.flow * alpha).clamp(0., 1.);
            if alpha > 0. && dose > 0. && dose < 1. { dab.flow = ((1. - (1. - dose).powf(weight)) / alpha).clamp(0., 1.); }
        }
        offset += copies;
    }
}

fn complete_dabs(path: &mut completion::Path, dabs: &mut Vec<Dab>, finish: bool) {
    let body = std::mem::take(dabs);
    dabs.reserve(body.len() + 2);
    for dab in body {
        path.push_shaped(dab, dabs);
    }
    if finish {
        path.finish_shaped(dabs);
    }
}

#[cfg(test)]
pub(super) fn selection(dabs: &[Dab], scale: f32, share: impl Fn(&Dab) -> f32) -> Vec<usize> {
    selection_by(dabs.len(), |a, m, e| dabs[m].contact[2].floor() == dabs[m - 1].contact[2].floor() && redundant_at(&dabs[a], &dabs[e], &dabs[m], scale, share(&dabs[m])).is_some())
}

fn selection_by(len: usize, may_skip: impl Fn(usize, usize, usize) -> bool) -> Vec<usize> {
    let mut kept = Vec::with_capacity(len.min(64));
    let mut anchor = 0;
    while anchor < len {
        kept.push(anchor);
        let mut next = anchor + 1;
        while next + 1 < len
            && next + 1 - anchor <= PREVIEW_RUN
            && (anchor + 1..=next).all(|middle| may_skip(anchor, middle, next + 1))
        {
            next += 1;
        }
        anchor = next;
    }
    kept
}

pub(crate) fn landing_preview(brush: &BrushSnapshot, dabs: &[Dab], scale: f32) -> Vec<Dab> {
    if TaperPlan::new(brush, 1.).is_none_or(|plan| plan.exact) || varies(brush) || brush.contact.is_none() {
        return dabs.to_vec();
    }
    let heading = has_strands(brush);
    let mut linked: Option<Dab> = None;
    selection_by(dabs.len(), |a, m, e| dabs[m].contact[2].floor() == dabs[m - 1].contact[2].floor() && redundant_at(&dabs[a], &dabs[e], &dabs[m], scale, PREVIEW_SHARE).is_some())
        .into_iter()
        .map(|index| {
            let mut dab = dabs[index];
            if linked.is_some() {
                connect_contact(linked, &mut dab, heading, false);
            }
            linked = Some(dab);
            dab
        })
        .collect()
}

impl DabGenerator {
    fn mapped_diameter(
        &self,
        brush: &BrushSnapshot,
        plan: &TaperPlan,
        pose: DynamicPoint,
        record: &ContactRecord,
        transfer: Option<Transfer>,
    ) -> f32 {
        if !plan.extra_sizes {
            return mapped_width(brush, &brush.mappings[plan.mapping], pose.point.pressure, transfer);
        }
        let (mut diameter, scaled_diameter) = self.diameters(brush);
        for (index, mapping) in brush.mappings.iter().take(MAX_BRUSH_MAPPINGS).enumerate() {
            if mapping.target != BrushTarget::Diameter {
                continue;
            }
            let input = super::sensor_value(
                pose,
                mapping.sensor,
                record.variant,
                index as u32,
                record.index,
                self.stroke_seed,
                brush.path.fade_steps,
                scaled_diameter,
            );
            diameter = combine(diameter, mapping_output(brush, mapping, input, transfer.filter(|t| t.mapping == index)), mapping.combine);
        }
        tip_diameter(brush, diameter)
    }

    fn estimated(
        &self,
        brush: &BrushSnapshot,
        plan: &TaperPlan,
        template: &Dab,
        record: &ContactRecord,
        pose: DynamicPoint,
        transfer: Option<Transfer>,
    ) -> Dab {
        let pressure = pose.point.pressure;
        let shaped = transfer.map_or(pressure, |transfer| transfer.apply(pressure, |pressure| pressure));
        let mut contact = template.contact;
        let jitter = size_jitter(brush, random_variant(record.copy_seed));
        let diameter = layer_core::OrderedStrokeContext::apply_diameter_scale(
            self.mapped_diameter(brush, plan, pose, record, transfer),
            self.diameter_scale,
        ) * jitter;
        if let Some(dry) = brush.contact.and_then(|c| c.dry) {
            let tilt = pose.point.tilt[0].hypot(pose.point.tilt[1]);
            let radii = dry_radii([diameter * 0.5, diameter * 0.5 / brush.aspect], dry.pose(tilt));
            contact[0] = (shaped * brush.contact.unwrap().pressure_gain).clamp(0., 1.) * brush.flow;
            return Dab { radii, contact, ..*template };
        }
        let ratio = diameter / (2. * template.radii[0]).max(f32::EPSILON);
        contact[0] = shaped;
        contact[2] = pose.stroke_distance / brush.resolved_diameter();
        Dab { radii: template.radii.map(|radius| radius * ratio), contact, ..*template }
    }

    pub(crate) fn begin_taper(&mut self, brush: &BrushSnapshot) -> bool {
        self.taper = TaperPlan::new(brush, self.diameter_scale);
        if self.taper.is_some() {
            self.dry_completion = None;
        }
        self.taper.is_some()
    }

    pub(crate) fn modeled_length(&self) -> f32 {
        self.last.map_or(0., |last| last.stroke_distance)
    }

    pub(crate) fn lift_speed(&self) -> f32 {
        self.last.map_or(0., |last| last.speed)
    }

    pub(crate) fn shape_final(&mut self, brush: &BrushSnapshot, dabs: &mut Vec<Dab>, start: usize) -> bool {
        let Some(plan) = self.taper else {
            return false;
        };
        let complete = has_completions(brush);
        let held = HeldStroke::holding(&plan, std::mem::take(&mut self.records), &dabs[start..]);
        let (profile, records) = held.profiled(&plan, self.modeled_length(), self.lift_speed());
        let mut shaped = Vec::new();
        let breakup_response = plan.breakup.then(|| self.breakup_response(brush));
        let mut breakup_history = plan.breakup.then(BreakupHistory::default);
        let pool_stops = &held.pool.stops;
        if (!records.iter().any(|record| profile.transfer(record.pose.stroke_distance, record.peak, record.reach).is_some()) && pool_stops.is_empty())
            || !self.shape(brush, &profile, &records, None, &dabs[start..], false, SAVED, pool_stops, breakup_response.zip(breakup_history.as_mut()), &mut shaped)
        {
            if let Some((response, history)) = breakup_response.zip(breakup_history.as_mut()) {
                for dab in &mut dabs[start..] { history.stamp_and_push(dab, response); }
            }
            if complete && dabs.len() > start + 1 {
                let mut completed = dabs.split_off(start);
                complete_dabs(&mut completion::Path::default(), &mut completed, true);
                dabs.extend(completed);
            }
            return false;
        }
        if complete {
            complete_dabs(&mut completion::Path::default(), &mut shaped, true);
        }
        dabs.splice(start.., shaped);
        true
    }

    fn finish_stamp_copy(&self, brush: &BrushSnapshot, evaluated: Option<&EvaluatedDab>, record: &ContactRecord, original: Dab, copy: u32) -> Dab {
        let copy_seed = super::stamp_dab_seed(self.stroke_seed, record.index, copy + 1);
        if let Some(evaluated) = evaluated {
            let mut dab = self.copy_contact(evaluated, brush, copy_seed).0;
            super::pack_native_stamp_grain(brush, evaluated, copy, copy_seed, brush.resolved_diameter(), &mut dab);
            dab
        } else {
            let mut dab = original;
            if !brush.stamp_grain_eligibility().follows_stroke() {
                dab.previous_contact = super::pack_stamp_dab_metadata(
                    [original.previous_contact[0], original.previous_contact[1]],
                    original.previous_contact[2],
                    brush.resolved_diameter(),
                );
            }
            dab.previous[3] = super::stamp_tip_index(&brush.tip, record.index, copy, copy_seed) as f32;
            dab
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn shape(
        &self,
        brush: &BrushSnapshot,
        profile: &Profile,
        records: &[ContactRecord],
        mut previous: Option<(ContactRecord, Dab)>,
        input: &[Dab],
        anchored: bool,
        resolution: Resolution,
        pool_stops: &[PoolStop],
        mut breakup: Option<(BreakupResponse, &mut BreakupHistory)>,
        output: &mut Vec<Dab>,
    ) -> bool {
        if records.iter().map(|record| usize::from(record.copies)).sum::<usize>() != input.len() {
            debug_assert!(false, "every tapered dab belongs to one record");
            return false;
        }
        let dry = brush.contact.is_some_and(|c| c.dry.is_some());
        let stamp = brush.is_stamp();
        let connected = brush.contact.is_some();
        let heading = has_strands(brush);
        let carry_breakup = breakup.is_some();
        let reach = profile.plan.pool_reach();
        let nearby = |from: f32, to: f32, index: u32| {
            in_reach(pool_stops[pool_stops.partition_point(|stop| stop.distance < from)..].iter(), reach, to, index)
        };
        let pool_fillet_mult = |pose: DynamicPoint, index: u32| -> f32 {
            if pool_stops.is_empty() {
                return 1.0;
            }
            let distance = pose.stroke_distance;
            let mut stops = nearby(distance, distance, index).peekable();
            if stops.peek().is_none() {
                return 1.0;
            }
            let own = profile.plan.pool_scale(pose).max(1e-4);
            let target = stops.fold(own, |target, stop| {
                let u = ((distance - (stop.distance - reach)) / reach).clamp(0.0, 1.0);
                target.max(1.0 + (stop.scale - 1.0) * u * u * (3.0 - 2.0 * u))
            });
            (target / own).max(1.0)
        };
        let shaped_dab = |e: &EvaluatedDab, s| if dry { e.dab } else { self.copy_contact(e, brush, s).0 };
        let thinning = resolution.preview;
        let mut linked = previous.map(|(_, dab)| dab);
        let mut push = |mut dab: Dab, start_breakup: Option<f32>, output: &mut Vec<Dab>| {
            if connected {
                connect_contact(linked, &mut dab, heading, carry_breakup);
                if carry_breakup && let Some(sb) = start_breakup { dab.material[2] = sb; }
                if let Some((response, history)) = breakup.as_mut() { history.stamp_and_push(&mut dab, *response); }
            }
            linked = Some(dab);
            output.push(dab);
            dab
        };
        let mut input = input.iter();
        for record in records {
            let evaluated = profile.transfer(record.pose.stroke_distance, record.peak, record.reach).map(|transfer| {
                self.evaluate_variant(&mut Evaluation::default(), record.pose, brush, record.variant, record.index, Some(transfer))
            });
            let mut seed = record.copy_seed;
            let mult = pool_fillet_mult(record.pose, record.index);
            for (copy, original) in input.by_ref().take(record.copies.into()).enumerate() {
                let mut dab = if stamp {
                    self.finish_stamp_copy(brush, evaluated.as_ref(), record, *original, copy as u32)
                } else {
                    seed = random_variant(seed);
                    evaluated.as_ref().map_or(*original, |evaluated| shaped_dab(evaluated, seed))
                };
                if mult > 1.0 { dab.radii = dab.radii.map(|radius| radius * mult); }
                if anchored {
                    dab.center = original.center;
                    if brush.stamp_grain_eligibility().follows_stroke() {
                        let path_point = record.pose.position();
                        dab.previous[1] = dab.center.x - path_point.x;
                        dab.previous[2] = dab.center.y - path_point.y;
                    }
                }
                if connected && copy == 0 && let Some((before, last)) = previous {
                    let (from, to) = (before.pose.stroke_distance, record.pose.stroke_distance);
                    let transfer_at = |pose: DynamicPoint| {
                        let pressure = pose.point.pressure;
                        profile.transfer(pose.stroke_distance, before.peak.max(pressure), profile.reach_after(&before, pressure))
                    };
                    let measure = |dab: &Dab| (dab.radii[0] * 2., if dry { dab.contact[0] } else { 0. });
                    let at = |t: f32| {
                        let pose = between(before.pose, record.pose, t);
                        let transfer = transfer_at(pose);
                        measure(&self.evaluate_variant(&mut Evaluation::default(), pose, brush, record.variant, record.index, transfer).dab)
                    };
                    let ends = [measure(&last), measure(&dab)];
                    let tolerance = (resolution.share * ends[0].0.max(ends[1].0)).max(resolution.minimum);
                    let mut inserted = profile.insertions(from, to, ends, tolerance, dry.then_some(resolution.share), at);
                    let mut stops = nearby(from, to, record.index).peekable();
                    if !pool_stops.is_empty() && to > from + 0.25 * profile.plan.contact_unit && stops.peek().is_some() {
                        let span = to - from;
                        let step = (0.25 * profile.plan.contact_unit).max(2.0);
                        for stop in stops {
                            let lo = from.max(stop.distance - reach);
                            let hi = to.min(stop.distance);
                            if hi > lo + 1.0 {
                                let count = (((hi - lo) / step).ceil() as usize).clamp(1, 8);
                                for k in 0..=count {
                                    let d = lo + (hi - lo) * k as f32 / count as f32;
                                    let t = ((d - from) / span).clamp(0.0, 1.0);
                                    if t > 1e-4 && t < 1.0 - 1e-4 {
                                        inserted.push(t);
                                    }
                                }
                            }
                        }
                        inserted.sort_by(f32::total_cmp);
                        inserted.dedup_by(|a, b| (*a - *b).abs() < 1e-4);
                    }
                    let inserted = match thinning {
                        Some(scale) => {
                            let candidate = |t: f32| {
                                let pose = between(before.pose, record.pose, t);
                                let transfer = transfer_at(pose);
                                let centre = Point { x: last.center.x + (dab.center.x - last.center.x) * t, y: last.center.y + (dab.center.y - last.center.y) * t };
                                Dab { center: centre, ..self.estimated(brush, &profile.plan, &dab, record, pose, transfer) }
                            };
                            let candidates: Vec<_> =
                                std::iter::once(last).chain(inserted.iter().map(|&t| candidate(t))).chain(std::iter::once(dab)).collect();
                            let bucket = |index: usize| {
                                let distance = if index == 0 {
                                    from
                                } else if index <= inserted.len() {
                                    from + (to - from) * inserted[index - 1]
                                } else {
                                    to
                                };
                                (distance / profile.plan.unit).floor()
                            };
                            selection_by(candidates.len(), |a, m, e| bucket(m) == bucket(m - 1) && redundant_at(&candidates[a], &candidates[e], &candidates[m], scale, PREVIEW_SHARE).is_some())
                                .into_iter()
                                .filter(|&index| index > 0 && index <= inserted.len())
                                .map(|index| inserted[index - 1])
                                .collect()
                        }
                        None => inserted,
                    };
                    let mut pending_start = carry_breakup.then(|| record.pose.breakup_start()).flatten();
                    let seg_start_b = pending_start.unwrap_or(last.material[1]);
                    for t in inserted {
                        let mut pose = between(before.pose, record.pose, t);
                        if carry_breakup { pose.clear_breakup_start(); }
                        let transfer = transfer_at(pose);
                        let evaluated = self.evaluate_variant(&mut Evaluation::default(), pose, brush, record.variant, record.index, transfer);
                        let mut inserted = shaped_dab(&evaluated, random_variant(record.copy_seed));
                        let mult = pool_fillet_mult(pose, record.index);
                        if mult > 1.0 {
                            inserted.radii = inserted.radii.map(|radius| radius * mult);
                        }
                        if carry_breakup { inserted.material[1] = seg_start_b + (dab.material[1] - seg_start_b) * t; }
                        if anchored {
                            inserted.center = Point {
                                x: last.center.x + (dab.center.x - last.center.x) * t,
                                y: last.center.y + (dab.center.y - last.center.y) * t,
                            };
                        }
                        push(inserted, pending_start.take(), output);
                    }
                    previous = Some((*record, push(dab, pending_start, output)));
                    continue;
                }
                let start_breakup = if carry_breakup && copy == 0 { record.pose.breakup_start() } else { None };
                previous = Some((*record, push(dab, start_breakup, output)));
            }
        }
        true
    }
}
