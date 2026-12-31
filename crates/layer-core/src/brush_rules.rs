use crate::effects::{curve_segment, segment_value};
use crate::{BrushCombine, BrushMapping, BrushSensor, BrushTarget};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const MAX_RULE_VALUE: f32 = 32768.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrushRule {
    pub key: u32,
    pub curve: Option<RuleCurve>,
    pub when: Vec<BrushCondition>,
    pub scale: Option<BrushRuleScale>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrushCondition {
    pub sensor: BrushSensor,
    pub range: [Option<f32>; 2],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrushRuleScale {
    pub sensor: BrushSensor,
    pub input_min: f32,
    pub input_max: f32,
    pub curve: Option<RuleCurve>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrushTipImage {
    pub when: Vec<BrushCondition>,
    pub weight: f32,
    pub rules: Arc<[BrushMapping]>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RuleCurve(Vec<[[f32; 4]; 2]>);

impl RuleCurve {
    pub fn new(points: &[[f32; 2]], straight: bool) -> Self {
        Self((1..points.len()).map(|end| {
            let ([x0, y0], [x1, y1]) = (points[end - 1], points[end]);
            if straight { [[x0, x1, y1, 0.0], [y0, y1 - y0, 0.0, 0.0]] } else { curve_segment(points, end - 1) }
        }).collect())
    }

    pub fn sample(&self, x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        let segment = &self.0[self.0.partition_point(|[[_, end, ..], _]| *end < x).min(self.0.len() - 1)];
        segment_value(segment, (x - segment[0][0]) / (segment[0][1] - segment[0][0]))
    }

    fn points(&self) -> Vec<[f32; 2]> {
        self.0.first().map(|[[x, ..], [y, ..]]| [*x, *y]).into_iter().chain(self.0.iter().map(|[[_, x, y, _], _]| [*x, *y])).collect()
    }

    pub(crate) fn straight_points(&self) -> Option<Vec<[f32; 2]>> {
        let line = |[[_, _, end, cubic], [_, slope, square, last]]: &[[f32; 4]; 2]| [*cubic, *square, *last] == [0.0; 3] && slope.is_finite() && end.is_finite();
        self.0.iter().all(line).then(|| self.points())
    }

    pub(crate) fn smooth_points(&self) -> Option<Vec<[f32; 2]>> {
        self.straight_points().is_none().then(|| self.points())
    }

    pub fn heights(&self) -> impl Iterator<Item = f32> {
        self.0.first().map(|segment| segment[1][0]).into_iter().chain(self.0.iter().map(|segment| segment[0][2]))
    }
}

#[inline]
pub fn combine(value: f32, change: f32, how: BrushCombine) -> f32 {
    match how {
        BrushCombine::Replace => change,
        BrushCombine::Add => value + change,
        BrushCombine::Multiply => value * change,
    }
}

#[inline]
fn limited(value: f32, most: f32) -> f32 { if value.abs() <= most { value } else { value.clamp(-most, most) } }

#[derive(Clone, Copy, Debug)]
pub struct RuleSum {
    value: f32,
    factor: f32,
    extra: f32,
    most: f32,
}

impl RuleSum {
    #[inline]
    pub fn new(target: BrushTarget, value: f32) -> Self {
        let most = if target == BrushTarget::Rotation { MAX_RULE_VALUE.to_radians() } else { MAX_RULE_VALUE };
        Self { value, factor: 1.0, extra: 0.0, most }
    }

    #[inline]
    pub fn take(&mut self, how: BrushCombine, change: f32) {
        match how {
            BrushCombine::Replace => (self.value, self.factor, self.extra) = (change, 1.0, 0.0),
            BrushCombine::Add => self.extra = limited(self.extra + change, self.most),
            BrushCombine::Multiply => self.factor = limited(self.factor * change, MAX_RULE_VALUE),
        }
    }

    #[inline(never)]
    pub fn take_share(&mut self, how: BrushCombine, change: f32, share: f32) {
        self.take(how, match how {
            BrushCombine::Replace => share.mul_add(change - self.value, self.value),
            BrushCombine::Add => share * change,
            BrushCombine::Multiply => share.mul_add(change - 1.0, 1.0),
        });
    }

    #[inline]
    pub fn total(&self) -> f32 { limited(self.value * self.factor + self.extra, self.most) }
}

#[inline]
fn progress(sensor: BrushSensor, [min, max]: [f32; 2], input: f32) -> f32 {
    let width = max - min;
    if !sensor.turns() || (min..=max).contains(&input) {
        return if width.abs() > f32::EPSILON { (input - min) / width } else { 0.0 };
    }
    let (width, past) = (if width < 0.0 { width + 1.0 } else { width }, (input - min).rem_euclid(1.0));
    if past <= width { past / width } else { f32::from(past - width < 1.0 - past) }
}

impl BrushTipImage {
    pub(crate) fn valid(&self) -> bool { self.weight.is_finite() && self.weight > 0.0 && self.when.iter().all(BrushCondition::valid) }
}

impl BrushCondition {
    pub const LEANING: Self = Self { sensor: BrushSensor::TiltMagnitude, range: [Some(0.001_f64.to_radians() as f32), None] };

    fn valid(&self) -> bool { self.range.iter().flatten().all(|end| end.is_finite()) }

    pub fn holds(&self, input: f32) -> bool {
        let [from, to] = self.range;
        let started = from.is_none_or(|from| input >= from);
        let ended = to.is_some_and(|to| if self.sensor == BrushSensor::FadeSteps { input > to } else { input >= to });
        if self.sensor.turns() && from.zip(to).is_some_and(|(from, to)| from > to) { started || !ended } else { started && !ended }
    }
}

impl BrushRuleScale {
    pub fn height(&self, input: f32) -> f32 {
        let t = progress(self.sensor, [self.input_min, self.input_max], input).clamp(0.0, 1.0);
        self.curve.as_ref().map_or(t, |curve| curve.sample(t)).clamp(0.0, 1.0)
    }
}

impl BrushMapping {
    pub fn constant(target: BrushTarget, combine: BrushCombine, value: f32) -> Self {
        Self { sensor: BrushSensor::StrokeDistance, target, combine, output_scale: 0.0, output_bias: value, ..Self::pressure_size() }
    }

    pub fn is_constant(&self) -> bool { self.sensor == BrushSensor::StrokeDistance && self.output_scale == 0.0 && (self.input_min, self.input_max) == (0.0, 1.0) }

    pub fn is_starting_value(&self) -> bool { self.target.starts_in_a_rule() && self.combine == BrushCombine::Replace && self.rule.is_none() && self.is_constant() }

    #[inline]
    pub fn when(&self) -> &[BrushCondition] { self.rule.as_deref().map_or(&[], |rule| &rule.when) }
    #[inline]
    pub fn scale(&self) -> Option<&BrushRuleScale> { self.rule.as_deref()?.scale.as_ref() }

    pub fn sensors(&self) -> impl Iterator<Item = BrushSensor> {
        std::iter::once(self.sensor).chain(self.when().iter().map(|when| when.sensor)).chain(self.scale().map(|scale| scale.sensor))
    }

    pub fn change_ranges(&mut self, sensor: BrushSensor, change: impl Fn(f32) -> f32) {
        if self.sensor == sensor { (self.input_min, self.input_max) = (change(self.input_min), change(self.input_max)); }
        let Some(rule) = self.rule.as_mut().map(Arc::make_mut) else { return };
        for end in rule.when.iter_mut().filter(|when| when.sensor == sensor).flat_map(|when| when.range.iter_mut().flatten()) { *end = change(*end); }
        if let Some(scale) = rule.scale.as_mut().filter(|scale| scale.sensor == sensor) { (scale.input_min, scale.input_max) = (change(scale.input_min), change(scale.input_max)); }
    }

    #[inline]
    pub fn progress(&self, input: f32) -> f32 { progress(self.sensor, [self.input_min, self.input_max], input) }

    #[inline]
    pub fn sample(&self, x: f32) -> f32 {
        self.rule.as_deref().and_then(|rule| rule.curve.as_ref()).map_or_else(|| self.curve.sample(x), |curve| curve.sample(x))
    }

    pub fn heights(&self) -> Vec<f32> {
        self.rule.as_deref().and_then(|rule| rule.curve.as_ref()).map_or_else(|| self.curve.samples.to_vec(), |curve| curve.heights().collect())
    }

    pub(crate) fn valid(&self) -> bool {
        let span = |min: f32, max: f32| min.is_finite() && max.is_finite() && (max - min).abs() > f32::EPSILON;
        let curved = |curve: &Option<RuleCurve>| curve.as_ref().is_none_or(|curve| !curve.0.is_empty() && curve.0.iter().flatten().flatten().all(|v| v.is_finite()));
        span(self.input_min, self.input_max)
            && self.curve.samples.iter().chain([&self.output_scale, &self.output_bias]).all(|v| v.is_finite())
            && self.rule.as_deref().is_none_or(|rule| curved(&rule.curve) && rule.when.iter().all(BrushCondition::valid)
                && rule.scale.as_ref().is_none_or(|scale| span(scale.input_min, scale.input_max) && curved(&scale.curve)))
    }
}
