use super::{
    completion, connect_contact, corners::{CornerPoint, is_corner_dab, sharpens}, dry_radii, extend_link, has_completions, ContactLink,
    incoming_heading, random_variant, size_jitter, supports_tip_variation, tip_diameter, tip_diameter_in,
    DabGenerator, DynamicPoint, EvaluatedDab, Evaluation,
};
use layer_core::{
    BrushAccumulation, BrushBlendMode, BrushCombine, BrushDryMedia, BrushExecution, BrushMapping, BrushSensor,
    BrushSnapshot, BrushTarget, Point, StrokeInk, TaperMode, MAX_BRUSH_MAPPINGS, combine, color::RgbSpace,
};
use layer_render::Dab;
use std::collections::{HashMap, VecDeque};

const PROPORTIONAL_LIMIT_WIDTHS: f32 = 50.;
const MAX_HELD_CONTACTS: usize = 16384;
const MAX_HELD_WEIGHT: usize = 4 << 20;
const HELD_RECORD_WEIGHT: usize = 92;
const HELD_PRINT_WEIGHT: usize = 132;
const MAX_HELD_PAGES: usize = 256;
const PREVIEW_RUN: usize = 32;
const MAX_INSERTIONS: f32 = 64.;
const SAVED: Resolution = Resolution { share: 0.02, minimum: 0.05, preview: None };
const PATH_SHARE: f32 = 0.02;
const THIN_SHARE: f32 = 0.02;
const PREVIEW_SHARE: f32 = 0.04;
const STAMP_STEP: f32 = 0.50;
const SOFT_FLOW_MAX_HARDNESS: f32 = 0.15;
const HARD_OPAQUE_MIN_HARDNESS: f32 = 0.85;
const SOFT_FLOW_MAX_DOSE: f32 = 0.42;
const SPAN_DOSE_TOL: f32 = 0.04;
const FIRST_SAMPLE: f32 = 1e-4;
const SAMPLE_RATIO: f32 = 1.5;
const BLUNTEST: f32 = 0.12;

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
    lengths: [f32; 2],
    exponent: f32,
    mapping: usize,
    pub(super) full_width: f32,
    unit: f32,
    pages: usize,
    stamp: Option<StampThin>,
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
        let has = |t| brush.changes(t);
        let alpha = (brush.color_rgba_linear[3] * brush.stamp_opacity).clamp(0., 1.);
        let base_dose = (brush.flow * alpha).clamp(0., 1.);
        let var_dose = has(BrushTarget::Flow) || has(BrushTarget::Opacity)
            || brush.path.falloff_distance > 0. || brush.shape.amplitude_law == layer_core::AmplitudeLaw::OneSided;
        let (min_d, max_d) = if var_dose { (0., 1.) } else { (base_dose, base_dose) };
        let soft_cap = if has(BrushTarget::Opacity) { SOFT_FLOW_MAX_DOSE } else { alpha.min(SOFT_FLOW_MAX_DOSE) };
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
        if a.live.base_colors() != b.live.base_colors() || !self.skippable(&a, ac) || !self.skippable(&b, bc) || !stamp_fits(&a, &b, (bd - ad).max(0.)) { return false; }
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
        mid.live.base_colors() == a.live.base_colors() && self.skippable(mid, copies) && (dm > 0.) == (da > 0.)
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
    pub(super) run_start: bool,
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

#[inline(never)]
fn natural_height(brush: &BrushSnapshot, mapping: &BrushMapping, x: f32) -> Option<f32> {
    let set = brush.natural_curves.as_ref()?;
    let table = layer_core::ResponseChannel::for_pressure_target(mapping.target)
        .and_then(|ch| set.table(ch))
        .or_else(|| set.table(layer_core::ResponseChannel::PressureOverall))?;
    Some(table.sample(x))
}

#[inline(always)]
fn curve_height(brush: &BrushSnapshot, mapping: &BrushMapping, input: f32) -> f32 {
    let x = mapping.progress(input);
    let natural = brush.curve_evaluator == layer_core::CurveEvaluator::NaturalTable && mapping.sensor == BrushSensor::Pressure;
    natural.then(|| natural_height(brush, mapping, x)).flatten().unwrap_or_else(|| mapping.sample(x))
}

#[inline]
pub(super) fn mapping_output(brush: &BrushSnapshot, mapping: &BrushMapping, input: f32, transfer: Option<Transfer>) -> f32 {
    if let Some(transfer) = transfer { return thinned_output(brush, mapping, input, transfer); }
    curve_height(brush, mapping, input).mul_add(mapping.output_scale, mapping.output_bias)
}

#[inline(never)]
fn thinned_output(brush: &BrushSnapshot, mapping: &BrushMapping, input: f32, transfer: Transfer) -> f32 {
    if mapping.output_scale == 0. { return transfer.apply(1., |_| 1.) * mapping.output_bias; }
    let height = |input| curve_height(brush, mapping, input);
    transfer.apply(height(input), height).mul_add(mapping.output_scale, mapping.output_bias)
}

fn mapped_width(brush: &BrushSnapshot, base: f32, bounds: (f32, f32), mapping: &BrushMapping, pressure: f32, transfer: Option<Transfer>) -> f32 {
    tip_diameter_in(bounds, base, combine(base, mapping_output(brush, mapping, pressure, transfer), mapping.combine))
}

fn full_width(brush: &BrushSnapshot, mapping: &BrushMapping) -> f32 {
    let base = brush.resolved_diameter();
    let bounds = brush.resolved_size_bounds();
    let finite = [0., 1.].into_iter().all(|pressure| {
        let output = mapping_output(brush, mapping, pressure, None);
        output.is_finite() && combine(base, output, mapping.combine).is_finite()
    });
    if finite { mapped_width(brush, base, bounds, mapping, 1., None) } else { tip_diameter(brush, bounds.1) }
}

pub(crate) fn tapers(brush: &BrushSnapshot) -> bool {
    TaperPlan::new(brush).is_some()
}

pub fn can_taper(brush: &BrushSnapshot) -> bool {
    size_mapping(brush).is_some()
}

pub fn shows_stroke_tail(brush: &BrushSnapshot) -> bool {
    !(brush.mixes_stamp_paint()
        || brush.execution == BrushExecution::Watercolor
        || scatters_clear_of_line(brush))
}

struct SizeMapping<'a> {
    index: usize,
    pressure: &'a BrushMapping,
    extra_sizes: bool,
}

fn size_mapping(brush: &BrushSnapshot) -> Option<SizeMapping<'_>> {
    let rendering = brush.rendering;
    let allowed_blend = rendering.blend_mode == BrushBlendMode::Normal
        || (brush.contact.is_some() && rendering.blend_mode == BrushBlendMode::Multiply);
    if brush.execution != BrushExecution::Dry
        || brush.mixes_stamp_paint()
        || !allowed_blend
        || brush.transport.is_some()
        || brush.stabilization.filter == layer_core::InputFilter::Ordered
        || brush.diameter.partial_cmp(&0.) != Some(std::cmp::Ordering::Greater)
    {
        return None;
    }
    if let Some(contact) = brush.contact {
        let expected = if contact.dry.is_some() { BrushAccumulation::Flow } else { BrushAccumulation::Uniform };
        if rendering.accumulation != expected {
            return None;
        }
    }
    let (mut pressure_size, mut extra_sizes) = (None, false);
    for (index, mapping) in brush.mappings.iter().take(MAX_BRUSH_MAPPINGS).enumerate().filter(|(_, mapping)| mapping.target == BrushTarget::Diameter) {
        if pressure_size.is_none() && thins_with_pressure(mapping) {
            pressure_size = Some((index, mapping));
        } else {
            extra_sizes = true;
        }
    }
    let (index, size) = pressure_size?;
    Some(SizeMapping { index, pressure: size, extra_sizes })
}

fn thins_with_pressure(size: &BrushMapping) -> bool {
    let rising = size.output_scale.partial_cmp(&0.) == Some(std::cmp::Ordering::Greater);
    let flat = size.output_scale == 0.
        && size.output_bias.is_finite()
        && size.output_bias > 0.
        && size.combine != BrushCombine::Add;
    size.sensor == BrushSensor::Pressure
        && size.when().is_empty()
        && size.scale().is_none()
        && size.input_max.partial_cmp(&size.input_min) == Some(std::cmp::Ordering::Greater)
        && (rising || flat)
        && size.heights().windows(2).all(|pair| pair[1].partial_cmp(&pair[0]).is_some_and(std::cmp::Ordering::is_ge))
}

impl TaperPlan {
    pub(crate) fn new(brush: &BrushSnapshot) -> Option<Self> {
        let size = size_mapping(brush)?;
        let lengths = brush.taper.lengths()?;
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
            lengths,
            exponent: exponent(pointiness),
            mapping: size.index,
            full_width,
            unit: brush.resolved_diameter(),
            pages: MAX_HELD_PAGES.max(Self::contact_pages(page_width * extent)),
            stamp: brush.contact.is_none().then(|| StampThin::new(brush)),
        })
    }

    fn contact_pages(width: f32) -> usize {
        let tile = layer_core::raster::TILE_SIZE as f32;
        let radius = 0.5 * width;
        let swept = Dab {
            center: Point { x: 0., y: 0. },
            radii: [radius; 2],
            rotation: [1., 0.],
            dilution: 0.0, motion: [0.; 2],
            color_rgba_linear: [0.; 4],
            flow: 0.,
            hardness: 0.,
            texture_sign: [1.; 2],
            material: [0.; 4],
            previous: [radius, radius, 1., 0.],
            contact: [0.; 4],
            previous_contact: [0.; 4],
            live: Default::default(),
        }
        .bounds();
        let span = ((swept.max.x - swept.min.x) / tile).ceil() as usize + 1;
        span * span
    }

    fn end_scale(&self, lift_speed: f32) -> f32 {
        if !self.speed_end {
            return 1.0;
        }
        let widths_per_sec = lift_speed / self.unit;
        let t = ((widths_per_sec - 1.0) / 11.0).clamp(0.0, 1.0);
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

    fn settled(&self, last: Option<&ContactRecord>, length: f32, cap: Option<Cap>) -> bool {
        let Some(last) = last else {
            return true;
        };
        let start = cap.is_some()
            || if self.proportional {
                self.lengths[0] <= 0. || self.lengths[0] * length >= PROPORTIONAL_LIMIT_WIDTHS * self.full_width
            } else {
                length >= (self.lengths[0] + self.lengths[1]).max(2.) * self.full_width
            };
        start && (self.lengths[1] <= 0. || last.pose.stroke_distance <= self.edge(length, cap))
    }

    pub(super) fn overfilled(&self, [records, tiles, pages]: [usize; 3]) -> bool {
        records > 1
            && (records > MAX_HELD_CONTACTS
                || records * HELD_RECORD_WEIGHT + tiles * HELD_PRINT_WEIGHT > MAX_HELD_WEIGHT
                || pages > self.pages)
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

fn between(from: DynamicPoint, to: DynamicPoint, t: f32, down: (StrokeInk, [f32; 3]), space: RgbSpace) -> DynamicPoint {
    let elapsed = (f64::from(from.point.elapsed_micros)
        + (f64::from(to.point.elapsed_micros) - f64::from(from.point.elapsed_micros)) * f64::from(t)) as u32;
    let twist = super::mix_angle_unwrapped(from.point.twist, to.point.twist, t, std::f32::consts::TAU);
    let dir = super::mix_angle_unwrapped(from.direction_turns, to.direction_turns, t, 1.0);
    super::lerp_dynamic(from, to, t, elapsed, twist, dir, (down, space))
}

fn primary_tip(ink: Option<StrokeInk>) -> layer_core::StrokeInkTip {
    ink.map_or_default(|i| i.tip)
}

fn same_ink_tone(a: Option<StrokeInk>, b: Option<StrokeInk>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x.flow == y.flow && x.color == y.color && x.secondary == y.secondary && x.tip == y.tip,
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct HeldSlice {
    end: u32,
    records: usize,
    dabs: usize,
    corners: usize,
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
    anchor: Option<(Dab, f32, u64, u8, Option<StrokeInk>)>,
    run: Vec<(Dab, f32, u8, Option<StrokeInk>)>,
    multiple: usize,
    intervals: Maxima,
}

impl Outline {
    fn push(&mut self, record: &ContactRecord, dab: Option<Dab>, unit: f32, stamp: Option<StampThin>, primary: bool) {
        let sequence = self.staged;
        self.staged += 1;
        self.multiple += usize::from(record.copies != 1);
        if stamp.is_some_and(|s| s.keep_all) { return; }
        let Some(dab) = dab else {
            if !self.run.is_empty() { self.kept.push_back(sequence - 1); }
            if self.kept.back() != Some(&sequence) { self.kept.push_back(sequence); }
            self.anchor = None;
            self.run.clear();
            return;
        };
        let mark = if stamp.is_some() { record.pose.stroke_distance } else { (record.pose.stroke_distance / unit).floor() };
        let node = (dab, mark, sequence, record.copies, record.pose.base_ink);
        let Some(anchor) = self.anchor else {
            self.kept.push_back(sequence);
            self.anchor = Some(node);
            return;
        };
        if record.run_start {
            if !self.run.is_empty() { self.kept.push_back(sequence - 1); }
            if self.kept.back() != Some(&sequence) { self.kept.push_back(sequence); }
            self.anchor = Some(node);
            self.run.clear();
            return;
        }
        if let Some(&latest) = self.run.last() {
            let before_mark = self.run.len().checked_sub(2).map_or(anchor.1, |index| self.run[index].1);
            let fits = self.run.len() < PREVIEW_RUN && match stamp {
                Some(s) => {
                    let span = (sequence - anchor.2) as usize;
                    let rt = primary_tip(record.pose.base_ink);
                    (!primary || primary_tip(anchor.4) == rt)
                        && s.pair_fits((anchor.0, anchor.1, anchor.3), (dab, mark, record.copies), span)
                        && self.run.iter().all(|&(inner, _, copies, bi)| {
                            (!primary || primary_tip(bi) == rt) && s.inner_ok((&anchor.0, &dab), &inner, copies, span, f32::INFINITY)
                        })
                }
                None => latest.1 == before_mark && same_ink_tone(anchor.4, record.pose.base_ink)
                    && self.run.iter().all(|(inner, _, _, bi)| same_ink_tone(*bi, record.pose.base_ink) && redundant_at(&anchor.0, &dab, inner, f32::INFINITY, PATH_SHARE).is_some()),
            };
            if !fits {
                self.kept.push_back(sequence - 1);
                self.anchor = Some((latest.0, latest.1, sequence - 1, latest.2, latest.3));
                self.run.clear();
            }
        }
        if stamp.is_some_and(|s| !s.skippable(&dab, record.copies) || !s.skippable(&self.anchor.unwrap().0, self.anchor.unwrap().3)) {
            if self.kept.back() != Some(&sequence) { self.kept.push_back(sequence); }
            self.anchor = Some(node);
            self.run.clear();
            return;
        }
        self.run.push((dab, mark, record.copies, record.pose.base_ink));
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

type Footprint = [i32; 4];

fn footprint(dab: &Dab) -> Footprint {
    let tile = layer_core::raster::TILE_SIZE as f32;
    let bounds = dab.bounds();
    if bounds.is_empty() {
        return [0, 0, -1, -1];
    }
    [bounds.min.x, bounds.min.y, bounds.max.x, bounds.max.y].map(|edge| (edge / tile).floor() as i32)
}

#[derive(Clone, Debug, Default)]
struct Window {
    records: VecDeque<(f32, usize)>,
    tiles: VecDeque<Footprint>,
    pages: HashMap<[i32; 2], u32>,
    cap: Option<Cap>,
}

impl Window {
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
    fn held(&self) -> [usize; 3];
    fn add(&mut self, footprint: Footprint);
    fn enter(&mut self, record: (f32, usize));
    fn leave(&mut self) -> Option<f32>;
    fn cap(&mut self) -> &mut Option<Cap>;

    fn push<'a>(&mut self, plan: &TaperPlan, record: &ContactRecord, dabs: impl IntoIterator<Item = &'a Dab>) {
        let mut count = 0;
        for dab in dabs {
            self.add(footprint(dab));
            count += 1;
        }
        self.enter((record.pose.stroke_distance, count));
        while plan.overfilled(self.held()) {
            let edge = self.leave().unwrap_or(record.pose.stroke_distance);
            let cap = self.cap();
            *cap = Some(Cap { frozen: cap.map_or(record.pose.stroke_distance, |cap| cap.frozen), edge });
        }
    }
}

impl Allowance for Window {
    fn held(&self) -> [usize; 3] {
        [self.records.len(), self.tiles.len(), self.pages.len()]
    }

    fn add(&mut self, footprint: Footprint) {
        self.cover(footprint, true);
        self.tiles.push_back(footprint);
    }

    fn enter(&mut self, record: (f32, usize)) {
        self.records.push_back(record);
    }

    fn leave(&mut self) -> Option<f32> {
        let (_, dabs) = self.records.pop_front().unwrap_or_default();
        for _ in 0..dabs {
            if let Some(footprint) = self.tiles.pop_front() {
                self.cover(footprint, false);
            }
        }
        self.records.front().map(|(distance, _)| *distance)
    }

    fn cap(&mut self) -> &mut Option<Cap> {
        &mut self.cap
    }
}

struct Speculation<'a> {
    window: &'a Window,
    left: usize,
    left_tiles: usize,
    records: VecDeque<(f32, usize)>,
    tiles: VecDeque<Footprint>,
    pages: HashMap<[i32; 2], i64>,
    covered: usize,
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
            cap: window.cap,
        }
    }

    fn front(&self) -> Option<(f32, usize)> {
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
    fn held(&self) -> [usize; 3] {
        [
            self.window.records.len() - self.left + self.records.len(),
            self.window.tiles.len() - self.left_tiles + self.tiles.len(),
            self.covered,
        ]
    }

    fn add(&mut self, footprint: Footprint) {
        self.cover(footprint, 1);
        self.tiles.push_back(footprint);
    }

    fn enter(&mut self, record: (f32, usize)) {
        self.records.push_back(record);
    }

    fn leave(&mut self) -> Option<f32> {
        if let Some(&(_, dabs)) = self.window.records.get(self.left) {
            self.left += 1;
            for _ in 0..dabs {
                if let Some(&footprint) = self.window.tiles.get(self.left_tiles) {
                    self.left_tiles += 1;
                    self.cover(footprint, -1);
                }
            }
        } else if let Some((_, dabs)) = self.records.pop_front() {
            for _ in 0..dabs {
                if let Some(footprint) = self.tiles.pop_front() {
                    self.cover(footprint, -1);
                }
            }
        }
        self.front().map(|(distance, _)| distance)
    }

    fn cap(&mut self) -> &mut Option<Cap> {
        &mut self.cap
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
    corners: VecDeque<CornerPoint>,
    open: HeldSlice,
    previous: Option<(ContactRecord, Dab)>,
    completion: Option<completion::Path>,
    outline: Outline,
    window: Window,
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
        self.open.corners += generator.corner_points.len();
        self.corners.extend(generator.corner_points.drain(..));
        self.open.end = self.open.end.max(end);
        let unit = generator.taper.map_or(0.01, |plan| plan.unit);
        let stamp = generator.taper.and_then(|plan| plan.stamp);
        let primary = generator.child_ink.is_none();
        let mut dab = before;
        for record in self.records.range(first..) {
            let copies = usize::from(record.copies);
            if copies == 0 {
                self.outline.push(record, None, unit, stamp, primary);
            } else if let Some(&first_copy) = self.dabs.get(dab) {
                self.outline.push(record, Some(first_copy), unit, stamp, primary);
            }
            if let Some(plan) = &generator.taper {
                self.window.push(plan, record, self.dabs.range(dab.min(self.dabs.len())..(dab + copies).min(self.dabs.len())));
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
            dab += copies;
        }
        held.records = records.into();
        held
    }

    #[cfg(test)]
    pub(crate) fn capped(&self) -> bool {
        self.window.cap.is_some()
    }

    pub(crate) fn at_cut(&self, end: u32) -> bool {
        self.cuts.get(self.sealed) == Some(&end)
    }

    pub(crate) fn finishes_alone(&self, end: u32) -> bool {
        self.at_cut(end) && self.cuts.get(self.sealed + 1) == Some(&end)
    }

    pub(crate) fn seal(&mut self) {
        let end = self.open.end.max(self.sealed_end);
        if end == self.sealed_end && self.open.records == 0 && self.open.dabs == 0 && self.open.corners == 0 {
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

    #[allow(clippy::too_many_arguments)]
    fn push_corners(
        &self, generator: &DabGenerator, brush: &BrushSnapshot, profile: &Profile, reach: &Reach, chain: &Chain,
        range: std::ops::Range<usize>, extra: &[CornerPoint], output: &mut Vec<Dab>,
    ) {
        for point in self.corners.range(range).chain(extra) {
            let (scale, pressure) = point.record.as_ref().and_then(|record| {
                let r = if chain.len() > 0 { reach.at(&self.outline.intervals, chain.nearest(record.pose.stroke_distance)) } else { 0.0 };
                let transfer = profile.transfer(record.pose.stroke_distance, record.peak, r)?;
                let thinned = generator.mapped_diameter(brush, &profile.plan, record.pose, record, Some(transfer)) * size_jitter(brush, random_variant(record.copy_seed));
                Some((f64::from(thinned * 0.5 / point.dab.radii[0].max(f32::EPSILON)), Some(transfer.apply(record.pose.point.pressure, |p| p))))
            }).unwrap_or((1.0, None));
            point.push_dabs(scale, pressure, |dab| { output.push(dab); true });
        }
    }

    pub(super) fn profiled(&self, plan: &TaperPlan, length: f32, lift_speed: f32) -> (Profile, Reach, Vec<ContactRecord>) {
        let (profile, reach) = self.profile(plan, &[], length, length, lift_speed, self.window.cap);
        let chain = self.chain(&[]);
        let records = (0..chain.len()).map(|index| self.reached(&reach, &chain, index)).collect();
        (profile, reach, records)
    }

    pub(crate) fn release(
        &mut self,
        generator: &DabGenerator,
        brush: &BrushSnapshot,
        release: Release,
        mut emit: impl FnMut(&[Dab]),
    ) {
        let Some(plan) = generator.taper else { return };
        let complete = has_completions(brush);
        let length = generator.modeled_length();
        let (profile, reach) = self.profile(&plan, &[], length, length, generator.lift_speed(), self.window.cap);
        let (mut records_done, mut dabs_done, mut corners_done, mut count, mut group_end, mut recorded) = (0, 0, 0, 0, None, 0);
        let mut scratch = std::mem::take(&mut self.scratch);
        let Scratch { records: owned, dabs: input, shaped, group } = &mut scratch;
        group.clear();
        for slice in &self.slices {
            let last = slice.records.checked_sub(1).map(|offset| &self.records[records_done + offset]);
            let settled = match release {
                Release::All => true,
                Release::First(target) => count < target,
                Release::Settled => plan.settled(last, length, self.window.cap),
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
            let (_, next_prev) = generator.shape(brush, &profile, owned, self.previous, input, false, SAVED, shaped);
            self.previous = next_prev;
            if complete {
                let final_recorded = release == Release::All
                    && self.released + recorded + 1 == self.cuts.len()
                    && count + 1 == self.slices.len();
                complete_dabs(self.completion.get_or_insert_default(), shaped, final_recorded);
            }
            if slice.corners > 0 {
                let chain = self.chain(&[]);
                self.push_corners(generator, brush, &profile, &reach, &chain, corners_done..corners_done + slice.corners, &[], shaped);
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
            corners_done += slice.corners;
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
        self.scratch = scratch;
        self.slices.drain(..count);
        let remaining = self.records.len() - records_done;
        self.outline.drain(self.records.drain(..records_done), remaining);
        self.dabs.drain(..dabs_done);
        self.corners.drain(..corners_done);
        self.released += recorded;
    }

    pub(crate) fn present(&self, tip: &mut DabGenerator, brush: &BrushSnapshot, scale: f32, real: Option<f32>, start: usize, output: &mut Vec<Dab>) {
        let Some(plan) = tip.taper else {
            return;
        };
        let linking = (ContactLink::of(brush), brush.resolved_diameter());
        let tail = std::mem::take(&mut tip.records);
        let preview_corners = std::mem::take(&mut tip.corner_points);
        let chain = self.chain(&tail);
        if chain.len() == 0 {
            Self::finish_present(output, start, 0, Vec::new(), self.previous, Vec::new(), linking);
            if self.corners.len() > self.open.corners || !preview_corners.is_empty() {
                let visible = tip.modeled_length();
                let (profile, reach) = self.profile(&plan, &tail, real.unwrap_or(visible), visible, tip.lift_speed(), self.window.cap);
                self.push_corners(tip, brush, &profile, &reach, &chain, 0..self.corners.len() - self.open.corners, &preview_corners, output);
            }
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
        let mut at = start;
        for record in &tail {
            let copies = usize::from(record.copies);
            window.push(&plan, record, output.get(at..at + copies).unwrap_or_default());
            at += copies;
        }
        let (profile, reach) = self.profile(&plan, &tail, real.unwrap_or(visible), visible, tip.lift_speed(), window.cap);
        let resolution = Resolution { share: PREVIEW_SHARE, minimum: 0.5 / scale.max(f32::EPSILON), preview: Some(scale.max(f32::EPSILON)) };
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
        let ((held_records, held_dabs), (tail_records, tail_dabs)) = if plan.stamp.is_some_and(|s| s.keep_all) {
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
                    let current = self.reached(&reach, &chain, index);
                    let transfer = profile.transfer(current.pose.stroke_distance, current.peak, current.reach);
                    if current.copies == 0 {
                        let evaluated = tip.evaluate_variant(&mut Evaluation::default(), current.pose, brush, current.variant, current.index, transfer);
                        return (evaluated.dab, transfer.is_some());
                    }
                    let original = dab(first(index));
                    let shaped = transfer.map_or(original, |transfer| if plan.stamp.is_some() {
                        let evaluated = tip.evaluate_variant(&mut Evaluation::default(), current.pose, brush, current.variant, current.index, Some(transfer));
                        let mut dab = tip.finish_stamp_copy(brush, Some((&evaluated, transfer)), &current, original, 0);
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
                        && !chain.get(index).run_start
                        && !(prev + 1..index).any(|inner| chain.get(inner).run_start)
                        && !stamp.pair_fits((prev_dab, chain.distance(prev), chain.get(prev).copies), (shaped, chain.distance(index), chain.get(index).copies), index - prev)
                    {
                        list.extend((prev + 1..index).map(|inner| (inner, eval(inner).0, false)));
                    }
                    let pinned = chain.get(index).copies == 0
                        || (index > 0 && chain.get(index).run_start)
                        || (plan.stamp.is_some() && index < held && !tapered && self.outline.kept.binary_search(&(base + index as u64)).is_ok());
                    list.push((index, shaped, pinned));
                }
                kept = if let Some(stamp) = plan.stamp {
                    let primary = tip.child_ink.is_none();
                    list.chunk_by(|_, b| !chain.get(b.0).run_start).flat_map(|sub| {
                        selection_by(sub.len(), |a, m, e| {
                            let ((ia, da, _), (im, dm, pin), (ie, de, _)) = (sub[a], sub[m], sub[e]);
                            let span = ie - ia;
                            let mt = primary_tip(chain.get(im).pose.base_ink);
                            !pin && (!primary || (primary_tip(chain.get(ia).pose.base_ink) == mt && primary_tip(chain.get(ie).pose.base_ink) == mt))
                                && stamp.pair_fits((da, chain.distance(ia), chain.get(ia).copies), (de, chain.distance(ie), chain.get(ie).copies), span)
                                && stamp.inner_ok((&da, &de), &dm, chain.get(im).copies, span, scale)
                        }).into_iter().map(|pos| sub[pos].0)
                    }).collect()
                } else {
                    selection_by(list.len(), |a, m, e| {
                        chain.get(list[a].0).copies > 0
                            && chain.get(list[m].0).copies > 0 && !chain.get(list[m].0).run_start
                            && chain.get(list[e].0).copies > 0 && !chain.get(list[e].0).run_start
                            && same_ink_tone(chain.get(list[a].0).pose.base_ink, chain.get(list[m].0).pose.base_ink)
                            && same_ink_tone(chain.get(list[e].0).pose.base_ink, chain.get(list[m].0).pose.base_ink)
                            && (chain.distance(list[m].0) / plan.unit).floor() == (chain.distance(list[m - 1].0) / plan.unit).floor()
                            && redundant_at(&list[a].1, &list[e].1, &list[m].1, scale, THIN_SHARE).is_some()
                    }).into_iter().map(|pos| list[pos].0).collect()
                };
            }
            let split = kept.partition_point(|index| *index < held);
            let collected = (collect_contacts(&mut kept[..split].iter().copied()), collect_contacts(&mut kept[split..].iter().copied()));
            if plan.stamp.is_some_and(|s| s.flow && s.analytic && !s.keep_all) { stamp_indices = kept; }
            collected
        };
        let mut shaped = Vec::new();
        let (_, joint) = tip.shape(brush, &profile, &held_records, self.previous, &held_dabs, false, resolution, &mut shaped);
        let mut body = Vec::new();
        tip.shape(brush, &profile, &tail_records, joint, &tail_dabs, true, resolution, &mut body);
        Self::finish_present(output, start, recorded, body, joint, shaped, linking);
        if !stamp_indices.is_empty() { compensate_stamp_flow(&chain, &stamp_indices, &mut output[start..]); }
        self.push_corners(tip, brush, &profile, &reach, &chain, 0..self.corners.len() - self.open.corners, &preview_corners, output);
        if has_completions(brush) {
            let mut path = self.completion.clone().unwrap_or_default();
            let mut preview = output.split_off(start);
            complete_dabs(&mut path, &mut preview, true);
            output.extend(preview);
        }
    }

    fn finish_present(
        output: &mut Vec<Dab>, start: usize, recorded: usize, body: Vec<Dab>,
        joint: Option<(ContactRecord, Dab)>, held: Vec<Dab>, (linking, diameter): (ContactLink, f32),
    ) {
        let shaped = body.len();
        output.splice(start..start + recorded, body);
        if let Some(mut link) = output[start..start + shaped].last().copied().or(joint.map(|(_, dab)| dab)) {
            for dab in &mut output[start + shaped..] {
                let incoming = incoming_heading(&link, linking);
                *dab = Dab {
                    center: dab.center, motion: dab.motion,
                    previous: [link.radii[0], link.radii[1], link.rotation[0], link.rotation[1]],
                    previous_contact: link.contact, ..link
                };
                if linking != ContactLink::Pose { extend_link(incoming, dab, diameter, linking); }
                link = *dab;
            }
        }
        output.splice(start..start, held);
    }
}

fn samples() -> impl Iterator<Item = f32> {
    let geometric = std::iter::successors(Some(FIRST_SAMPLE), |progress| Some(progress * SAMPLE_RATIO)).take_while(|progress| *progress < 1.);
    [0., 0.5, 1.].into_iter().chain(geometric)
}

const OFFSET_AXES: [(BrushTarget, BrushTarget); 2] = [
    (BrushTarget::ScatterAlong, BrushTarget::ShiftAlong),
    (BrushTarget::ScatterAcross, BrushTarget::ShiftAcross),
];

pub(crate) fn scatters_clear_of_line(brush: &BrushSnapshot) -> bool {
    brush.is_stamp()
        && OFFSET_AXES.into_iter().zip([brush.path.jitter_along, brush.path.jitter_across]).any(|((scatter, shift), base)| {
            let added = brush.mapped_target_range(scatter, false).1;
            let spread = (base + if added.is_finite() { added } else { 0. }).max(0.);
            let (lo, hi) = brush.mapped_target_range(shift, false);
            let shift = [lo, hi].into_iter().filter(|v| v.is_finite()).map(f32::abs).fold(0_f32, f32::max);
            spread + shift > 0.5
        })
}

fn varies(brush: &BrushSnapshot) -> bool {
    (supports_tip_variation(brush) && brush.shape.size_jitter != 0.)
        || brush.all_rules().any(|mapping| mapping.target == BrushTarget::Diameter && mapping.sensor == BrushSensor::Random)
        || !brush.tip_images.is_empty()
        || (brush.is_stamp()
            && (brush.path.jitter_along != 0.
                || brush.path.jitter_across != 0.
                || OFFSET_AXES.into_iter().any(|(scatter, shift)| brush.changes(scatter) || brush.changes(shift))))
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
    let marked = from.is_uniform_change() || dab.is_uniform_change() || to.is_uniform_change();
    (offset + (dab.radii[0] - mix(from.radii[0], to.radii[0])).abs().max((dab.radii[1] - mix(from.radii[1], to.radii[1])).abs())
        <= tolerance
        && (!marked
            || (from.flow == dab.flow && to.flow == dab.flow
                && from.color_rgba_linear == dab.color_rgba_linear && to.color_rgba_linear == dab.color_rgba_linear
                && from.texture_sign[0] == dab.texture_sign[0] && to.texture_sign[0] == dab.texture_sign[0]))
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
        let left = if pos > 0 && !chain.get(index).run_start { index - kept[pos - 1] } else { 1 };
        let right = if pos + 1 < kept.len() && !chain.get(kept[pos + 1]).run_start { kept[pos + 1] - index } else { 1 };
        let weight = 0.5 * (left + right) as f32;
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
    if TaperPlan::new(brush).is_none() || varies(brush) || brush.contact.is_none() {
        return dabs.to_vec();
    }
    let (heading, corners) = (ContactLink::of(brush), sharpens(brush));
    let (points, dabs): (Vec<Dab>, Vec<Dab>) = dabs.iter().copied().partition(|dab| corners && is_corner_dab(dab));
    let mut linked: Option<Dab> = None;
    selection_by(dabs.len(), |a, m, e| dabs[m].contact[2].floor() == dabs[m - 1].contact[2].floor() && redundant_at(&dabs[a], &dabs[e], &dabs[m], scale, PREVIEW_SHARE).is_some())
        .into_iter()
        .map(|index| {
            let mut dab = dabs[index];
            if let Some(prev) = linked && (dab.motion != [0., 0.] || dab.center == prev.center) {
                connect_contact(linked, &mut dab, heading);
            }
            linked = Some(dab);
            dab
        })
        .chain(points)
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
        let base = self.local_diameter(pose.base_ink, brush);
        let bounds = self.local_size_bounds(pose.base_ink, brush);
        if !plan.extra_sizes {
            return mapped_width(brush, base, bounds, &brush.mappings[plan.mapping], pose.point.pressure, transfer);
        }
        let inputs = self.rule_inputs(pose, brush, record.variant, record.index);
        let mut sum = layer_core::RuleSum::new(BrushTarget::Diameter, inputs.diameter);
        for (index, mapping) in brush.mappings.iter().take(MAX_BRUSH_MAPPINGS).enumerate().filter(|(_, mapping)| mapping.target == BrushTarget::Diameter) {
            inputs.take(&mut sum, brush, index, mapping, transfer);
        }
        tip_diameter_in(bounds, base, sum.total())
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
        let diameter = self.mapped_diameter(brush, plan, pose, record, transfer) * jitter;
        if let Some(dry) = brush.contact.and_then(|c| c.dry) {
            let tilt = pose.point.tilt[0].hypot(pose.point.tilt[1]);
            let radii = dry_radii([diameter * 0.5, diameter * 0.5 / self.pose_aspect(pose, brush)], dry.pose(tilt));
            let base_flow = self.local_flow(pose.base_ink, brush);
            contact[0] = (shaped * brush.contact.unwrap().pressure_gain).clamp(0., 1.) * base_flow;
            return Dab { radii, contact, ..*template };
        }
        let ratio = diameter / (2. * template.radii[0]).max(f32::EPSILON);
        contact[0] = shaped;
        contact[2] = if self.size_changed { pose.stroke_diameters } else { pose.stroke_distance / brush.resolved_diameter() };
        Dab { radii: template.radii.map(|radius| radius * ratio), contact, ..*template }
    }

    pub(crate) fn begin_taper(&mut self, brush: &BrushSnapshot) -> bool {
        self.taper = TaperPlan::new(brush);
        if self.taper.is_some() {
            self.dry_completion = None;
        }
        self.begin_second_taper();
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
        let mut held = HeldStroke::holding(&plan, std::mem::take(&mut self.records), &dabs[start..]);
        held.corners = std::mem::take(&mut self.corner_points).into();
        let (profile, reach, records) = held.profiled(&plan, self.modeled_length(), self.lift_speed());
        let chain = held.chain(&[]);
        let mut shaped = Vec::new();
        if (!records.iter().any(|record| profile.transfer(record.pose.stroke_distance, record.peak, record.reach).is_some())
            && !records.iter().any(|record| record.copies == 0))
            || !self.shape(brush, &profile, &records, None, &dabs[start..], false, SAVED, &mut shaped).0
        {
            if complete && dabs.len() > start + 1 {
                let mut completed = dabs.split_off(start);
                complete_dabs(&mut completion::Path::default(), &mut completed, true);
                dabs.extend(completed);
            }
            if held.corners.is_empty() { return false; }
            held.push_corners(self, brush, &profile, &reach, &chain, 0..held.corners.len(), &[], dabs);
            return true;
        }
        held.push_corners(self, brush, &profile, &reach, &chain, 0..held.corners.len(), &[], &mut shaped);
        if complete {
            complete_dabs(&mut completion::Path::default(), &mut shaped, true);
        }
        dabs.splice(start.., shaped);
        true
    }

    fn finish_stamp_copy(&self, brush: &BrushSnapshot, thinned: Option<(&EvaluatedDab, Transfer)>, record: &ContactRecord, original: Dab, copy: u32) -> Dab {
        let copy_seed = super::stamp_dab_seed(self.stroke_seed, record.index, copy + 1);
        if let Some((evaluated, transfer)) = thinned {
            let image = original.previous[3] as u32;
            let own = self.printed(evaluated, brush, image, copy_seed, Some(transfer));
            let evaluated = own.as_ref().unwrap_or(evaluated);
            let mut dab = self.copy_contact(evaluated, brush, image, copy_seed).0;
            super::pack_native_stamp_grain(evaluated, image, brush.resolved_diameter(), &mut dab);
            dab.live = original.live;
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
        output: &mut Vec<Dab>,
    ) -> (bool, Option<(ContactRecord, Dab)>) {
        if records.iter().map(|record| usize::from(record.copies)).sum::<usize>() != input.len() {
            debug_assert!(false, "every tapered dab belongs to one record");
            return (false, previous);
        }
        let dry = brush.contact.is_some_and(|c| c.dry.is_some());
        let stamp = brush.is_stamp();
        let connected = brush.contact.is_some();
        let heading = ContactLink::of(brush);
        let shaped_dab = |e: &EvaluatedDab, s| if dry { e.dab } else { self.copy_contact(e, brush, 0, s).0 };
        let thinning = resolution.preview;
        let mut linked = previous.map(|(_, dab)| dab);
        let mut prev_end = previous.map(|(r, _)| (r.pose, r.variant, r.index, profile.transfer(r.pose.stroke_distance, r.peak, r.reach)));
        let push = |linked: &mut Option<Dab>, prev_end: &mut Option<(DynamicPoint, u32, u32, Option<Transfer>)>, mut dab: Dab, curr_end: (DynamicPoint, u32, u32, Option<Transfer>), output: &mut Vec<Dab>| {
            if connected { connect_contact(*linked, &mut dab, heading); }
            if dry
                && let Some((prev_pose, prev_variant, prev_index, prev_transfer)) = *prev_end
                && let Some(contact) = self.dry_end_contact(prev_pose, curr_end.0, brush, prev_variant, prev_index, prev_transfer)
            {
                dab.previous_contact[0] = contact;
            }
            *linked = Some(dab);
            *prev_end = Some(curr_end);
            output.push(dab);
            dab
        };
        let mut input = input.iter();
        for record in records {
            if record.run_start {
                (linked, previous, prev_end) = (None, None, None);
            }
            let transfer = profile.transfer(record.pose.stroke_distance, record.peak, record.reach);
            let evaluated = (record.copies == 0 || transfer.is_some()).then(|| {
                self.evaluate_variant(&mut Evaluation::default(), record.pose, brush, record.variant, record.index, transfer)
            });
            if record.copies == 0 {
                let eval = evaluated.as_ref().unwrap();
                let mut anchor = shaped_dab(eval, random_variant(record.copy_seed));
                if connected { connect_contact(None, &mut anchor, heading); }
                if anchored { anchor.center = record.pose.position(); }
                if dry { output.push(anchor); }
                linked = Some(anchor);
                prev_end = Some((record.pose, record.variant, record.index, transfer));
                previous = Some((*record, anchor));
                continue;
            }
            let curr_end = (record.pose, record.variant, record.index, transfer);
            let mut seed = record.copy_seed;
            for (copy, original) in input.by_ref().take(record.copies.into()).enumerate() {
                let mut dab = if stamp {
                    self.finish_stamp_copy(brush, evaluated.as_ref().zip(transfer), record, *original, copy as u32)
                } else {
                    seed = random_variant(seed);
                    evaluated.as_ref().map_or(*original, |evaluated| {
                        let mut dab = shaped_dab(evaluated, seed);
                        if !dry { dab.texture_sign[0] = original.texture_sign[0]; }
                        dab
                    })
                };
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
                    let down = self.base_down_ink(brush);
                    let at = |t: f32| {
                        let pose = between(before.pose, record.pose, t, down, self.space);
                        let transfer = transfer_at(pose);
                        measure(&self.evaluate_variant(&mut Evaluation::default(), pose, brush, record.variant, record.index, transfer).dab)
                    };
                    let ends = [measure(&last), measure(&dab)];
                    let tolerance = (resolution.share * ends[0].0.max(ends[1].0)).max(resolution.minimum);
                    let inserted = profile.insertions(from, to, ends, tolerance, dry.then_some(resolution.share), at);
                    let inserted = match thinning {
                        Some(scale) => {
                            let candidate = |t: f32| {
                                let pose = between(before.pose, record.pose, t, down, self.space);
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
                            selection_by(candidates.len(), |a, m, e| same_ink_tone(before.pose.base_ink, record.pose.base_ink)
                                && bucket(m) == bucket(m - 1)
                                && redundant_at(&candidates[a], &candidates[e], &candidates[m], scale, PREVIEW_SHARE).is_some())
                                .into_iter()
                                .filter(|&index| index > 0 && index <= inserted.len())
                                .map(|index| inserted[index - 1])
                                .collect()
                        }
                        None => inserted,
                    };
                    for t in inserted {
                        let pose = between(before.pose, record.pose, t, down, self.space);
                        let transfer = transfer_at(pose);
                        let evaluated = self.evaluate_variant(&mut Evaluation::default(), pose, brush, record.variant, record.index, transfer);
                        let mut inserted = shaped_dab(&evaluated, random_variant(record.copy_seed));
                        if !dry { inserted.texture_sign[0] = original.texture_sign[0]; }
                        if anchored {
                            inserted.center = Point {
                                x: last.center.x + (dab.center.x - last.center.x) * t,
                                y: last.center.y + (dab.center.y - last.center.y) * t,
                            };
                        }
                        push(&mut linked, &mut prev_end, inserted, (pose, record.variant, record.index, transfer), output);
                    }
                    previous = Some((*record, push(&mut linked, &mut prev_end, dab, curr_end, output)));
                    continue;
                }
                previous = Some((*record, push(&mut linked, &mut prev_end, dab, curr_end, output)));
            }
        }
        (true, previous)
    }
}
