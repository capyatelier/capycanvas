//! Platform-neutral policy for the replaceable tip of an active stroke.

use crate::input::{PenEvent, SampleFlags, ToolKind};
use layer_core::{Point, StrokePoint};
use std::collections::VecDeque;

mod drawing_state;
mod local_motion;
#[cfg(test)]
mod local_motion_tests;
mod motion_fit;
mod output;
mod prediction_clock;
#[cfg(test)]
mod test_support;
mod tip;
pub(crate) use tip::{PreviewTip, TipInput, tip_times};

pub(crate) const MAX_FINALIZATION_LAG_MICROS: u32 = 50_000;
const MAX_PREDICTION_HORIZON_MICROS: u32 = 64_000;
const MAX_PREDICTION_DISTANCE_PX: f32 = 512.0;
/// Real input newer than this remains in the replaceable tail.
const FINALIZATION_LAG_MICROS: u32 = 8_000;
const DELIVERY_WINDOW: usize = 8;
/// Physical-pixel distance limit, independent of document zoom. Smooth Motion
/// prediction applies this to future travel beyond frame time, separately
/// compensating for input age; total extrapolation is still capped at 512 px.
/// Native predictors measure this from the latest observation.
const PREDICTION_DISTANCE_PX: f32 = 96.0;
/// Below this physical-pixel velocity, the engine does not extrapolate.
const MINIMUM_PREDICTION_SPEED: f32 = 12.0;

/// Runtime-tunable instant-feedback policy. This is interaction state, not part
/// of a brush preset or persisted stroke.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct InstantFeedbackConfig {
    pub enabled: bool,
    pub use_platform_prediction: bool,
    /// Input clock quantum, supplied by the host (GTK/GDK and iPadOS Pencil:
    /// 1 ms). This is measurement uncertainty, not prediction time or a user
    /// preference.
    pub timestamp_resolution_micros: u32,
    /// Engine lookahead, also used without a presentation timestamp. Native
    /// samples use their own horizon, capped independently at 64 ms.
    pub prediction_horizon_micros: u32,
}

impl Default for InstantFeedbackConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            use_platform_prediction: true,
            timestamp_resolution_micros: 1,
            prediction_horizon_micros: 8_000,
        }
    }
}

impl InstantFeedbackConfig {
    pub fn validate(self) -> Result<(), FeedbackConfigError> {
        if self.timestamp_resolution_micros > MAX_PREDICTION_HORIZON_MICROS
            || self.prediction_horizon_micros > MAX_PREDICTION_HORIZON_MICROS
        {
            return Err(FeedbackConfigError);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FeedbackConfigError;

impl std::fmt::Display for FeedbackConfigError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("invalid instant-feedback configuration")
    }
}

impl std::error::Error for FeedbackConfigError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TipSource {
    Real,
    Platform,
    Engine,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TipEstimate {
    pub point: StrokePoint,
    pub source: TipSource,
}

impl TipEstimate {
    fn new(point: StrokePoint, source: TipSource) -> Self {
        Self { point, source }
    }
}

/// Per-contact, preview-only state. Never changes recorded stroke samples.
#[derive(Clone, Debug, Default)]
pub(crate) struct PredictionState {
    correction_field: Option<output::CorrectionField>,
    pressure: VecDeque<(u64, f32)>,
    output: Option<output::Output>,
    immediate: MotionState,
    sustained: MotionState,
    policy: Option<InstantFeedbackConfig>,
    last_motion: Option<motion_fit::MotionFit>,
    continuing: bool,
    transform: Option<[f32; 6]>,
    arrivals: VecDeque<(u32, u32)>,
}

/// Motion and timing components of Smooth Motion. Neither is an independently
/// selectable predictor: the immediate component supplies prompt stop/turn
/// response, while the sustained component preserves ordinary preview continuity.
#[derive(Clone, Debug, Default)]
struct MotionState {
    clock: prediction_clock::PredictionClock,
    local: Option<local_motion::LocalMotion>,
    lead_time: Option<(u32, u32, f64)>,
}

impl MotionState {
    fn forecast(
        &mut self,
        real: &[StrokePoint],
        motion: &motion_fit::MotionFit,
        timing: (u32, u32, u32),
        transform: [f32; 6],
        config: InstantFeedbackConfig,
        drawing: (Option<drawing_state::DrawingState>, f64),
    ) -> Option<output::Output> {
        let (requested, now, lifetime) = timing;
        let (history, continuity) = drawing;
        let age = now.saturating_sub(real.last()?.elapsed_micros);
        let requested = requested
            .saturating_sub(now.max(real.last()?.elapsed_micros))
            .min(config.prediction_horizon_micros);
        let horizon = if requested == 0 {
            0
        } else {
            self.clock.horizon(
                motion,
                requested,
                now,
                lifetime,
                config,
                history.map_or(0., |h| h.reach),
            )
        };
        let memory = history.map(|h| (config.prediction_horizon_micros, h.smooth));
        let coherence = history.map_or(continuity, |h| h.continuity);
        if requested == 0 || (horizon == 0 && coherence == 0.) {
            self.lead_time = None;
            // Preserve hidden sustained motion through a temporary statistical
            // confidence loss; timing phase must not pulse off and on.
            self.local = memory.and_then(|memory| {
                local_motion::LocalMotion::fit(
                    real,
                    transform,
                    config.timestamp_resolution_micros,
                    config.prediction_horizon_micros,
                    Some(memory),
                    self.local.as_ref(),
                    continuity,
                )
            });
            return None;
        }
        let mut output = output::Output::new(
            motion.clone(),
            horizon,
            transform,
            motion.display_distance_budget(age),
        )
        .with_local_motion(real, config, age, memory, self.local.as_ref(), continuity);
        // Preserve display lead through fit-window confidence changes. Fresh
        // local geometry still follows the pen; a confirmed stop/turn clears
        // coherence and bypasses this length memory immediately.
        let sample = real.last()?.elapsed_micros;
        let desired = f64::from(output.horizon) - f64::from(age);
        let lead = self.lead_time.map_or(desired, |(before, before_now, old)| {
            if coherence > 0. && sample >= before && sample - before <= 32_000 {
                if sample == before {
                    // No new evidence: consume the existing forecast instead
                    // of advancing its endpoint on every repaint.
                    return old - f64::from(now.saturating_sub(before_now));
                }
                desired
                    + (old - desired)
                        * (-f64::from(sample - before)
                            / (if desired > old {
                                8_000.
                            } else {
                                48_000. * coherence
                            }))
                        .exp()
            } else {
                desired
            }
        });
        self.lead_time = Some((sample, now, lead));
        output.horizon = (f64::from(age) + lead).round().max(0.) as u32;
        output.horizon = output
            .horizon
            .min(age.saturating_add(requested))
            .min(MAX_PREDICTION_HORIZON_MICROS);
        self.local = output.local_motion();
        (output.horizon > 0).then_some(output)
    }
}

impl PredictionState {
    pub fn observe(&mut self, event: PenEvent) {
        if event.flags.contains(SampleFlags::PREDICTED)
            || event.flags.contains(SampleFlags::CORRECTION)
        {
            return;
        }
        if event.flags.contains(SampleFlags::ESTIMATED)
            || !matches!(
                event.tool,
                ToolKind::Pen
                    | ToolKind::Eraser
                    | ToolKind::Brush
                    | ToolKind::Pencil
                    | ToolKind::Airbrush
            )
            || !event.pressure.is_finite()
        {
            self.pressure.clear();
            return;
        }
        if let Some(&(time, pressure)) = self.pressure.back() {
            if event.timestamp_ns <= time {
                return;
            }
            // A rebound ends the release gesture; do not keep an old falling
            // trend alive through a fresh press or a gap in the input stream.
            if event.pressure > pressure + 0.01 || event.timestamp_ns - time > 32_000_000 {
                self.pressure.clear();
            }
        }
        self.pressure
            .push_back((event.timestamp_ns, event.pressure.clamp(0.0, 1.0)));
        while self.pressure.len() > 16
            || self
                .pressure
                .front()
                .is_some_and(|&(time, _)| event.timestamp_ns - time > 24_000_000)
        {
            self.pressure.pop_front();
        }
    }

    fn lift_horizon(&self) -> Option<u32> {
        if self.pressure.len() < 3 {
            return None;
        }
        let &(start, first) = self.pressure.front()?;
        let &(end, last) = self.pressure.back()?;
        if end - start < 6_000_000 || first - last < 0.04 {
            return None;
        }
        let n = self.pressure.len() as f64;
        let mean_t = self
            .pressure
            .iter()
            .map(|&(t, _)| (t - start) as f64 / 1000.0)
            .sum::<f64>()
            / n;
        let mean_p = self
            .pressure
            .iter()
            .map(|&(_, p)| f64::from(p))
            .sum::<f64>()
            / n;
        let mut covariance = 0.0;
        let mut variance = 0.0;
        for &(time, pressure) in &self.pressure {
            let dt = (time - start) as f64 / 1000.0 - mean_t;
            covariance += dt * (f64::from(pressure) - mean_p);
            variance += dt * dt;
        }
        let slope = covariance / variance;
        if slope >= -0.000_001 {
            return None;
        }
        // Predict only halfway to the estimated zero-pressure time. This is a
        // safety bound, not a synthetic pen-up or a brush-pressure adjustment.
        Some((f64::from(last) / -slope * 0.5).clamp(0.0, 64_000.0) as u32)
    }

    #[cfg(test)]
    pub fn estimate(
        &mut self,
        real: &[StrokePoint],
        platform: &[StrokePoint],
        requested: u32,
        transform: [f32; 6],
        config: InstantFeedbackConfig,
    ) -> Option<TipEstimate> {
        self.estimate_for(
            real,
            platform,
            requested,
            real.last()?.elapsed_micros,
            transform,
            config,
        )
    }

    pub fn estimate_for(
        &mut self,
        real: &[StrokePoint],
        platform: &[StrokePoint],
        requested: u32,
        now: u32,
        transform: [f32; 6],
        config: InstantFeedbackConfig,
    ) -> Option<TipEstimate> {
        if self.policy != Some(config) || self.transform != Some(transform) {
            self.immediate = MotionState::default();
            self.sustained = MotionState::default();
            self.correction_field = None;
            self.last_motion = None;
            self.continuing = false;
            self.output = None;
            self.policy = Some(config);
            self.transform = Some(transform);
        }
        let latest = *real.last()?;
        let previous_output = self.output.take();
        let horizon = self.lift_horizon();
        let mut drawing = drawing_state::DrawingState::measure(real, transform);
        let interrupted = drawing.interrupted
            || drawing.stop_in_micros
                <= f64::from(
                    config
                        .prediction_horizon_micros
                        // Pressure release confirms an earlier stop alarm.
                        // Otherwise use an 8 ms warning beyond the target.
                        .saturating_add(if horizon.is_some_and(|h| h < 48_000) {
                            24_000
                        } else {
                            8_000
                        })
                        .saturating_add(now.saturating_sub(latest.elapsed_micros)),
                );
        if let Some(p) = previous_output.as_ref() {
            if latest.elapsed_micros > p.sample_time() {
                self.continuing = true;
            }
        } else {
            self.continuing = false;
        }
        // A continuation requires an existing forecast and a fresh report.
        // Repainting the first forecast must not manufacture this evidence.
        if !self.continuing {
            drawing.continuity = 0.;
        }
        if interrupted {
            drawing.continuity = 0.;
            self.last_motion = None;
            self.correction_field = None;
        }
        let mut intervals = [0; 8];
        let mut count = 0;
        for pair in real.windows(2).rev() {
            if pair[1].elapsed_micros > pair[0].elapsed_micros {
                intervals[count] = pair[1].elapsed_micros - pair[0].elapsed_micros;
                count += 1;
                if count == intervals.len() {
                    break;
                }
            }
        }
        intervals[..count].sort_unstable();
        let period = if count > 0 {
            intervals[count / 2]
        } else {
            config.prediction_horizon_micros
        };
        let lifetime = period
            .saturating_mul(2)
            .max(config.prediction_horizon_micros)
            .min(MAX_PREDICTION_HORIZON_MICROS);
        if self
            .arrivals
            .back()
            .is_none_or(|&(sample, _)| sample != latest.elapsed_micros)
        {
            if self.arrivals.len() > DELIVERY_WINDOW {
                self.arrivals.pop_front();
            }
            self.arrivals.push_back((latest.elapsed_micros, now));
        }
        let seen = self.arrivals.back().map_or(now, |&(_, seen)| seen);
        let mut spans = [0; DELIVERY_WINDOW];
        let deliveries = self.arrivals.len().saturating_sub(1);
        for (span, (&(_, earlier), &(_, later))) in spans
            .iter_mut()
            .zip(self.arrivals.iter().zip(self.arrivals.iter().skip(1)))
        {
            *span = later.saturating_sub(earlier);
        }
        spans[..deliveries].sort_unstable();
        let span = spans[deliveries / 2];
        let silence = period
            .max(span)
            .saturating_mul(2)
            .min(MAX_PREDICTION_HORIZON_MICROS);
        if now.saturating_sub(seen) > silence {
            return Some(TipEstimate::new(latest, TipSource::Real));
        }
        let requested = requested.max(latest.elapsed_micros);
        let limited = horizon.map_or(requested, |h| {
            requested.min(latest.elapsed_micros.saturating_add(h))
        });
        if !config.use_platform_prediction {
            let measured =
                motion_fit::MotionFit::fit(real, transform, config.timestamp_resolution_micros);
            // Model-window selection can briefly fail on correlated report noise.
            // Bridge only a corroborated continuation, never a stop/turn or stale
            // stream. Local geometry is still refit from the latest real samples.
            let motion = measured.clone().or_else(|| {
                self.last_motion
                    .as_ref()
                    .filter(|old| {
                        drawing.continuity > 0.25
                            && latest
                                .elapsed_micros
                                .checked_sub(old.point_at(0).elapsed_micros)
                                .is_some_and(|age| age <= 24_000)
                    })
                    .map(|old| old.advanced_to(latest, transform))
            });
            if measured.is_some() {
                self.last_motion = measured;
            }
            if let Some(motion) = motion {
                let requested = if interrupted { limited } else { requested };
                // Two components of Smooth Motion: keep the immediate fit warm
                // while sustained motion retains confidence and corrections.
                // The expensive trajectory fit and drawing-state scan are shared.
                let immediate = self.immediate.forecast(
                    real,
                    &motion,
                    (requested, now, lifetime),
                    transform,
                    config,
                    (None, if interrupted { 0. } else { drawing.continuity }),
                );
                let sustained = self.sustained.forecast(
                    real,
                    &motion,
                    (requested, now, lifetime),
                    transform,
                    config,
                    (Some(drawing), 0.),
                );
                let output = if drawing.speed < 1400. || interrupted || drawing.reach == 0. {
                    immediate
                } else {
                    sustained
                };
                self.output = if interrupted {
                    self.correction_field = None;
                    output
                } else {
                    output.map(|output| {
                        let (output, field) = output.smooth_corrections(
                            self.correction_field.as_ref(),
                            now,
                            drawing.smooth,
                        );
                        self.correction_field = Some(field);
                        output
                    })
                };
                return Some(match self.output.as_ref() {
                    Some(output) => {
                        TipEstimate::new(output.point_at(output.horizon), TipSource::Engine)
                    }
                    None => TipEstimate::new(latest, TipSource::Real),
                });
            }
            self.immediate = MotionState::default();
            self.sustained = MotionState::default();
            return Some(TipEstimate::new(latest, TipSource::Real));
        }

        self.immediate = MotionState::default();
        self.sustained = MotionState::default();
        self.correction_field = None;
        self.last_motion = None;
        self.continuing = false;
        let estimate = platform_tip(real, platform, limited, transform, config)?;
        if surface_distance(latest.position, estimate.point.position, transform) == 0.0 {
            return Some(TipEstimate::new(latest, TipSource::Real));
        }
        Some(estimate)
    }

    /// Intermediate engine samples follow the same model and accepted horizon
    /// as the endpoint. Evaluating a shorter time preserves the curve geometry.
    pub fn engine_intermediates(&self) -> impl Iterator<Item = StrokePoint> + '_ {
        self.output.iter().flat_map(|output| {
            (1..=output.horizon.saturating_sub(1) / motion_fit::STEP_MICROS)
                .map(|i| output.point_at(i * motion_fit::STEP_MICROS))
        })
    }

    pub fn preview_points<'a>(
        &'a self,
        latest: StrokePoint,
        platform: &'a [StrokePoint],
        estimate: TipEstimate,
    ) -> impl Iterator<Item = StrokePoint> + 'a {
        let native = platform.iter().copied().filter(move |point| {
            estimate.source == TipSource::Platform
                && point.elapsed_micros > latest.elapsed_micros
                && point.elapsed_micros < estimate.point.elapsed_micros
        });
        let terminal = (estimate.point.elapsed_micros > latest.elapsed_micros
            || estimate.point.position != latest.position)
            .then_some(estimate.point);
        native.chain(self.engine_intermediates()).chain(terminal)
    }
}

pub(crate) fn finalized_count(real: &[StrokePoint], already_finalized: usize) -> usize {
    finalized_count_at(real, already_finalized, 0)
}

pub(crate) fn finalized_count_at(real: &[StrokePoint], already_finalized: usize, silence_micros: u32) -> usize {
    let Some(latest) = real.last() else {
        return 0;
    };
    let cutoff = latest.elapsed_micros.saturating_add(silence_micros).saturating_sub(FINALIZATION_LAG_MICROS);
    let stable = real.partition_point(|point| point.elapsed_micros <= cutoff);
    stable.max(1).max(already_finalized).min(real.len())
}

fn platform_tip(
    real: &[StrokePoint],
    platform: &[StrokePoint],
    requested_elapsed_micros: u32,
    document_to_surface: [f32; 6],
    config: InstantFeedbackConfig,
) -> Option<TipEstimate> {
    let latest = *real.last()?;
    let target_time = requested_elapsed_micros.min(
        latest
            .elapsed_micros
            .saturating_add(MAX_PREDICTION_HORIZON_MICROS),
    );
    let first = platform
        .iter()
        .position(|point| point.elapsed_micros > latest.elapsed_micros)
        .unwrap_or(platform.len());
    let motion = motion_fit::MotionFit::fit(
        real,
        document_to_surface,
        config.timestamp_resolution_micros,
    );
    let reached = sample_at_time(latest, &platform[first..], target_time);
    let path = platform[first..]
        .iter()
        .copied()
        .take_while(|point| point.elapsed_micros < reached.elapsed_micros)
        .chain([reached]);
    let budget = match &motion {
        Some(motion) => motion.display_distance_budget(0),
        None => real
            .iter()
            .rev()
            .find(|point| point.elapsed_micros < latest.elapsed_micros)
            .map_or(0., |previous| {
                surface_distance(previous.position, latest.position, document_to_surface)
                    * target_time.saturating_sub(latest.elapsed_micros) as f32
                    / (latest.elapsed_micros - previous.elapsed_micros) as f32
            })
            .min(PREDICTION_DISTANCE_PX),
    };
    let mut previous = latest;
    let mut walked = 0.;
    for point in path {
        let length = surface_distance(previous.position, point.position, document_to_surface);
        if walked + length > budget {
            let fraction = (budget - walked) / length;
            let elapsed = previous.elapsed_micros
                + (point.elapsed_micros.saturating_sub(previous.elapsed_micros) as f32 * fraction)
                    as u32;
            return Some(TipEstimate::new(
                interpolate(previous, point, fraction, elapsed),
                TipSource::Platform,
            ));
        }
        walked += length;
        previous = point;
    }
    let tip = motion.as_ref().map_or(reached, |motion| {
        continue_motion(motion, latest, reached, target_time, budget, walked)
    });
    Some(TipEstimate::new(tip, TipSource::Platform))
}

fn sample_at_time(anchor: StrokePoint, predicted: &[StrokePoint], target: u32) -> StrokePoint {
    let mut previous = anchor;
    for current in predicted.iter().copied() {
        if current.elapsed_micros >= target {
            let span = current
                .elapsed_micros
                .saturating_sub(previous.elapsed_micros);
            let fraction = if span == 0 {
                1.0
            } else {
                target.saturating_sub(previous.elapsed_micros) as f32 / span as f32
            };
            return interpolate(previous, current, fraction.clamp(0.0, 1.0), target);
        }
        previous = current;
    }
    previous
}

fn continue_motion(
    motion: &motion_fit::MotionFit,
    latest: StrokePoint,
    from: StrokePoint,
    target: u32,
    budget: f32,
    walked: f32,
) -> StrokePoint {
    if target <= from.elapsed_micros {
        return from;
    }
    let start = from.elapsed_micros.saturating_sub(latest.elapsed_micros);
    let travelled = motion.travel(f64::from(start) / 1000.) as f32;
    let end = motion.motion_horizon(
        motion.confidence_horizon(target.saturating_sub(latest.elapsed_micros)),
        budget + travelled - walked.max(travelled),
    );
    if end <= start {
        return from;
    }
    let (before, after) = (motion.point_at(start), motion.point_at(end));
    StrokePoint {
        position: Point {
            x: from.position.x + after.position.x - before.position.x,
            y: from.position.y + after.position.y - before.position.y,
        },
        elapsed_micros: latest.elapsed_micros + end,
        ..from
    }
}

fn clamp_prediction(
    anchor: StrokePoint,
    mut prediction: StrokePoint,
    document_to_surface: [f32; 6],
    maximum_distance_px: f32,
) -> StrokePoint {
    let mut delta = Point {
        x: prediction.position.x - anchor.position.x,
        y: prediction.position.y - anchor.position.y,
    };
    let surface_delta = transform_vector(document_to_surface, delta);
    let surface_distance = surface_delta.x.hypot(surface_delta.y);
    if surface_distance > maximum_distance_px && surface_distance > 0.0 {
        let scale = maximum_distance_px / surface_distance;
        delta.x *= scale;
        delta.y *= scale;
        prediction.position = Point {
            x: anchor.position.x + delta.x,
            y: anchor.position.y + delta.y,
        };
    }
    prediction
}

fn interpolate(a: StrokePoint, b: StrokePoint, t: f32, elapsed_micros: u32) -> StrokePoint {
    let mix = |a: f32, b: f32| a + (b - a) * t;
    StrokePoint {
        position: Point {
            x: mix(a.position.x, b.position.x),
            y: mix(a.position.y, b.position.y),
        },
        pressure: mix(a.pressure, b.pressure),
        tilt: [mix(a.tilt[0], b.tilt[0]), mix(a.tilt[1], b.tilt[1])],
        twist: mix_angle(a.twist, b.twist, t),
        elapsed_micros,
    }
}

fn mix_angle(a: f32, b: f32, t: f32) -> f32 {
    let period = std::f32::consts::TAU;
    let delta = (b - a + period * 0.5).rem_euclid(period) - period * 0.5;
    (a + delta * t).rem_euclid(period)
}

pub(crate) fn transform_vector(transform: [f32; 6], vector: Point) -> Point {
    Point {
        x: transform[0].mul_add(vector.x, transform[2] * vector.y),
        y: transform[1].mul_add(vector.x, transform[3] * vector.y),
    }
}

pub(crate) fn surface_distance(a: Point, b: Point, transform: [f32; 6]) -> f32 {
    let delta = transform_vector(
        transform,
        Point {
            x: a.x - b.x,
            y: a.y - b.y,
        },
    );
    delta.x.hypot(delta.y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::PenPhase;
    use crate::test_support::IDENTITY;

    fn estimate_tip(
        real: &[StrokePoint],
        platform: &[StrokePoint],
        requested_elapsed_micros: u32,
        document_to_surface: [f32; 6],
        config: InstantFeedbackConfig,
    ) -> Option<TipEstimate> {
        let latest = *real.last()?;
        let target_time = requested_elapsed_micros.min(
            latest
                .elapsed_micros
                .saturating_add(config.prediction_horizon_micros),
        );

        if config.use_platform_prediction
            && platform
                .iter()
                .any(|point| point.elapsed_micros > latest.elapsed_micros)
        {
            return platform_tip(
                real,
                platform,
                requested_elapsed_micros,
                document_to_surface,
                config,
            );
        }

        if target_time > latest.elapsed_micros {
            return PredictionState::default().estimate_for(
                real,
                &[],
                target_time,
                latest.elapsed_micros,
                document_to_surface,
                config,
            );
        }

        Some(TipEstimate::new(latest, TipSource::Real))
    }

    fn pressure_sample(index: u64, pressure: f32) -> PenEvent {
        PenEvent {
            device_id: 1,
            sequence: index,
            timestamp_ns: index * 4_000_000,
            view_revision: 1,
            surface_position: Point {
                x: index as f32 * 4.,
                y: 0.,
            },
            pressure,
            tilt_radians: [0.; 2],
            twist_radians: 0.,
            distance: 0.,
            phase: PenPhase::Move,
            tool: ToolKind::Pen,
            flags: SampleFlags::PRIMARY,
        }
    }

    #[test]
    fn platform_tip_reaches_the_requested_time_at_full_length_at_different_frame_rates_and_zoom() {
        let config = InstantFeedbackConfig::default();
        for zoom in [0.25, 1., 4.] {
            for frame in [4_000, 8_000, 16_000] {
                for speed in [0.3, 1.2, 6.] {
                    let transform = [zoom, 0., 0., zoom, 0., 0.];
                    let line = |time: u32| point(time as f32 * speed * 0.001 / zoom, 0., time);
                    let mut state = PredictionState::default();
                    for now in (frame..400_000).step_by(frame as usize) {
                        let latest = now / 4_000 * 4_000;
                        let real: Vec<_> = (0..=latest).step_by(4_000).map(line).collect();
                        let reach = 12_000 + now % 5_000;
                        let platform: Vec<_> = (latest + 4_000..=latest + reach)
                            .step_by(4_000)
                            .map(line)
                            .collect();
                        let requested = latest + 23_000;
                        let tip = state
                            .estimate_for(&real, &platform, requested, now, transform, config)
                            .unwrap();
                        if latest < 40_000 {
                            continue;
                        }
                        let lead =
                            surface_distance(line(latest).position, tip.point.position, transform);
                        let label = format!("zoom {zoom}, frame {frame}, speed {speed}, now {now}");
                        assert_eq!(tip.source, TipSource::Platform, "{label}");
                        assert!(
                            (lead - (speed * 23.).min(96.)).abs() < 0.01,
                            "{label}: lead {lead}"
                        );
                        if speed * 23. < 96. {
                            assert_eq!(tip.point.elapsed_micros, requested, "{label}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn speed_wobble_and_gentle_curves_keep_the_full_platform_lead() {
        let config = InstantFeedbackConfig::default();
        let radius = 500.;
        let arc = |travel: f32, time: u32| {
            point(
                radius * (travel / radius).sin(),
                radius * (1. - (travel / radius).cos()),
                time,
            )
        };
        let mut state = PredictionState::default();
        let mut real = Vec::new();
        let mut travel = 0.;
        for i in 0..100u32 {
            let time = i * 4_000;
            travel += if i % 3 == 0 { 1.2 } else { 3.2 };
            real.push(arc(travel, time));
            let platform: Vec<_> = (1..=3)
                .map(|k| arc(travel + 2.5 * k as f32, time + 4_000 * k))
                .collect();
            let requested = time + 10_000;
            let tip = state
                .estimate(&real, &platform, requested, IDENTITY, config)
                .unwrap();
            if i >= 8 {
                assert_eq!(tip.source, TipSource::Platform, "report {i}");
                assert_eq!(
                    tip.point,
                    sample_at_time(real[i as usize], &platform, requested),
                    "report {i}"
                );
            }
        }
    }

    #[test]
    fn platform_continuation_stops_where_measured_braking_stops() {
        let stop = 120_000.;
        let position = |time: u32| {
            let t = (time as f32).min(stop);
            0.002 * t * (1. - t / (2. * stop))
        };
        let real: Vec<_> = (0..=100_000)
            .step_by(4_000)
            .map(|t| point(position(t), 0., t))
            .collect();
        let platform = [
            point(position(104_000), 0., 104_000),
            point(position(108_000), 0., 108_000),
        ];
        let tip = PredictionState::default()
            .estimate(
                &real,
                &platform,
                140_000,
                IDENTITY,
                InstantFeedbackConfig::default(),
            )
            .unwrap();
        assert_eq!(tip.source, TipSource::Platform);
        assert!(
            tip.point.position.x > platform[1].position.x + 0.5,
            "{:?}",
            tip.point
        );
        assert!(
            tip.point.position.x <= position(120_000) + 0.05,
            "{:?}",
            tip.point
        );
        assert!(tip.point.elapsed_micros <= 120_000, "{:?}", tip.point);
    }

    #[test]
    fn late_input_batches_keep_the_tip_until_two_deliveries_are_missing() {
        let config = InstantFeedbackConfig::default();
        let line = |time: u32| point(time as f32 * 0.001, 0., time);
        let mut state = PredictionState::default();
        let mut real = Vec::new();
        let mut platform = Vec::new();
        for batch in 0..20u32 {
            let newest = batch * 8_334 + 4_167;
            real.extend([newest - 4_167, newest].map(line));
            platform = vec![line(newest + 12_500)];
            let now = newest + 14_000;
            let tip = state
                .estimate_for(&real, &platform, now + 16_667, now, IDENTITY, config)
                .unwrap();
            assert_eq!(tip.source, TipSource::Platform, "batch {batch}");
        }
        let arrived = real.last().unwrap().elapsed_micros + 14_000;
        for (silence, source) in [
            (8_334, TipSource::Platform),
            (16_000, TipSource::Platform),
            (25_000, TipSource::Real),
        ] {
            let now = arrived + silence;
            let tip = state
                .estimate_for(&real, &platform, now + 16_667, now, IDENTITY, config)
                .unwrap();
            assert_eq!(tip.source, source, "{silence} us without a delivery");
        }
    }

    #[test]
    fn native_prediction_aims_at_the_requested_time_before_the_platform_first_predicts() {
        let config = InstantFeedbackConfig::default();
        let real: Vec<_> = (0..8)
            .map(|i| point(i as f32 * 4., 0., i * 4_000))
            .collect();
        let latest = *real.last().unwrap();
        let tip = PredictionState::default()
            .estimate(&real, &[], latest.elapsed_micros + 20_000, IDENTITY, config)
            .unwrap();
        assert_eq!(tip.source, TipSource::Platform);
        assert_eq!(tip.point.elapsed_micros, latest.elapsed_micros + 20_000);
        assert!(
            (tip.point.position.x - latest.position.x - 20.).abs() < 0.5,
            "{:?}",
            tip.point
        );
    }

    #[test]
    fn silence_is_two_missed_deliveries_whatever_the_prediction_amount() {
        for horizon in [8_000, 64_000] {
            let config = InstantFeedbackConfig {
                use_platform_prediction: false,
                prediction_horizon_micros: horizon,
                ..InstantFeedbackConfig::default()
            };
            let mut state = PredictionState::default();
            let mut real = Vec::new();
            let mut now = 0;
            for frame in 1..30u32 {
                now = frame * 16_667;
                while real.len() as u32 * 4_000 <= now {
                    let time = real.len() as u32 * 4_000;
                    real.push(point(time as f32 * 0.001, 0., time));
                }
                state.estimate_for(&real, &[], now + horizon, now, IDENTITY, config);
            }
            let tip = |state: &mut PredictionState, silence: u32| {
                let at = now + silence;
                state
                    .estimate_for(&real, &[], at + horizon, at, IDENTITY, config)
                    .unwrap()
                    .source
            };
            assert_ne!(
                tip(&mut state, 25_000),
                TipSource::Real,
                "horizon {horizon}"
            );
            assert_eq!(
                tip(&mut state, 40_000),
                TipSource::Real,
                "horizon {horizon}"
            );
        }
    }

    #[test]
    fn a_late_last_delivery_does_not_extend_the_silence() {
        let config = InstantFeedbackConfig {
            use_platform_prediction: false,
            ..InstantFeedbackConfig::default()
        };
        let mut state = PredictionState::default();
        let mut real = Vec::new();
        let mut now = 0;
        for frame in 1..30u32 {
            now = frame * 8_333 + if frame == 29 { 8_000 } else { 0 };
            while real.len() as u32 * 4_000 <= now {
                let time = real.len() as u32 * 4_000;
                real.push(point(time as f32 * 0.001, 0., time));
            }
            state.estimate_for(&real, &[], now + 8_000, now, IDENTITY, config);
        }
        let at = now + 17_500;
        let tip = state
            .estimate_for(&real, &[], at + 8_000, at, IDENTITY, config)
            .unwrap();
        assert_eq!(tip.source, TipSource::Real);
    }

    #[test]
    fn stop_reversal_and_pressure_release_retract_without_filter_lag() {
        for (last, moving) in [
            (point(8., 0., 12_000), false),
            (point(6., 0., 12_000), true),
            (point(8., 4., 12_000), true),
        ] {
            let ahead = point(last.position.x + 1., last.position.y, 14_000);
            for platform in [&[][..], &[ahead]] {
                let mut state = PredictionState::default();
                let mut real = vec![point(0., 0., 0), point(4., 0., 4_000), point(8., 0., 8_000)];
                state
                    .estimate(
                        &real,
                        &[point(40., 0., 16_000)],
                        16_000,
                        IDENTITY,
                        InstantFeedbackConfig::default(),
                    )
                    .unwrap();
                real.push(last);
                let tip = state
                    .estimate(
                        &real,
                        platform,
                        20_000,
                        IDENTITY,
                        InstantFeedbackConfig::default(),
                    )
                    .unwrap();
                assert_eq!(
                    tip.point,
                    platform.last().copied().filter(|_| moving).unwrap_or(last)
                );
            }
        }
        let mut state = PredictionState::default();
        let real = [
            point(0., 0., 0),
            point(4., 0., 4_000),
            point(8., 0., 8_000),
            point(12., 0., 12_000),
        ];
        state
            .estimate(
                &real[..3],
                &[],
                16_000,
                IDENTITY,
                InstantFeedbackConfig::default(),
            )
            .unwrap();
        for (i, p) in [0.8, 0.6, 0.4, 0.2].into_iter().enumerate() {
            state.observe(pressure_sample(i as u64, p));
        }
        for platform in [&[point(28., 0., 28_000)][..]] {
            let tip = state
                .estimate(
                    &real,
                    platform,
                    20_000,
                    IDENTITY,
                    InstantFeedbackConfig::default(),
                )
                .unwrap();
            assert!(
                tip.point.position.x <= 14.01,
                "release limits even a previously extended tail"
            );
        }
    }

    #[test]
    fn pressure_gate_ignores_light_steady_noisy_and_non_pen_input() {
        for values in [
            [0.08; 5],
            [0.6, 0.59, 0.61, 0.6, 0.59],
            [0.8, 0.6, 0.4, 0.2, 0.3],
        ] {
            let mut state = PredictionState::default();
            for (i, p) in values.into_iter().enumerate() {
                state.observe(pressure_sample(i as u64, p));
            }
            assert_eq!(state.lift_horizon(), None);
        }
        for (tool, flags) in [
            (ToolKind::Mouse, SampleFlags::NONE),
            (ToolKind::Finger, SampleFlags::NONE),
            (ToolKind::Pen, SampleFlags::PREDICTED),
            (ToolKind::Pen, SampleFlags::CORRECTION),
            (ToolKind::Pen, SampleFlags::ESTIMATED),
        ] {
            let mut state = PredictionState::default();
            for (i, p) in [0.8, 0.6, 0.4, 0.2].into_iter().enumerate() {
                state.observe(PenEvent {
                    tool,
                    flags,
                    ..pressure_sample(i as u64, p)
                });
            }
            assert_eq!(state.lift_horizon(), None);
        }
    }

    #[test]
    fn native_continuation_is_cut_on_its_own_curve() {
        let radius = 200.;
        let real: Vec<_> = (0..12)
            .map(|i| {
                let angle = i as f32 * 0.02;
                point(radius * angle.sin(), radius * (1. - angle.cos()), i * 1_000)
            })
            .collect();
        let latest = *real.last().unwrap();
        let tip = PredictionState::default()
            .estimate(
                &real,
                &[],
                latest.elapsed_micros + 64_000,
                IDENTITY,
                InstantFeedbackConfig::default(),
            )
            .unwrap();
        let from_centre = tip.point.position.x.hypot(tip.point.position.y - radius);
        assert!((from_centre - radius).abs() < 2., "{:?}", tip.point);
    }

    #[test]
    fn native_budget_counts_the_fit_travel_when_it_outruns_the_platform() {
        let real: Vec<_> = (0..12)
            .map(|i| point(i as f32 * 4., 0., i * 1_000))
            .collect();
        let latest = *real.last().unwrap();
        let (reported, fitted) = (16., 32.);
        let platform = [point(
            latest.position.x + reported,
            0.,
            latest.elapsed_micros + 8_000,
        )];
        let tip = PredictionState::default()
            .estimate(
                &real,
                &platform,
                latest.elapsed_micros + 40_000,
                IDENTITY,
                InstantFeedbackConfig::default(),
            )
            .unwrap();
        let lead = tip.point.position.x - latest.position.x;
        let expected = reported + PREDICTION_DISTANCE_PX - fitted;
        assert!((lead - expected).abs() < 0.5, "{lead}");
    }

    #[test]
    fn at_a_reversal_without_a_fit_native_samples_reach_only_as_far_as_the_pen_moves() {
        let real = [
            point(0., 0., 0),
            point(12., 0., 4_000),
            point(24., 0., 8_000),
            point(30., 0., 12_000),
            point(28., 0., 16_000),
        ];
        assert!(motion_fit::MotionFit::fit(&real, IDENTITY, 1).is_none());
        let latest = real[4];
        let platform = [point(71., 0., 32_000)];
        let tip = PredictionState::default()
            .estimate(
                &real,
                &platform,
                32_000,
                IDENTITY,
                InstantFeedbackConfig::default(),
            )
            .unwrap();
        let lead = surface_distance(latest.position, tip.point.position, IDENTITY);
        assert!((lead - 8.).abs() < 0.01, "{lead}");
    }

    #[test]
    fn native_horizon_is_independent_of_manual_time_and_entire_tail_is_bounded() {
        let real: Vec<_> = (0..=4).map(|i| point(i as f32, 0., i * 1_000)).collect();
        let latest = real[4];
        let config = InstantFeedbackConfig {
            prediction_horizon_micros: 0,
            ..InstantFeedbackConfig::default()
        };
        let platform = [point(10., 0., 8_000), point(20., 0., 20_000)];
        let tip = estimate_tip(&real, &platform, 20_000, IDENTITY, config).unwrap();
        assert_eq!(tip.point, platform[1]);
        let looping = [point(400., 200., 6_000), point(20., 0., 20_000)];
        let mut state = PredictionState::default();
        let tip = state
            .estimate(&real, &looping, 20_000, IDENTITY, config)
            .unwrap();
        let drawn: Vec<_> = std::iter::once(latest)
            .chain(state.preview_points(latest, &looping, tip))
            .collect();
        let length: f32 = drawn
            .windows(2)
            .map(|pair| surface_distance(pair[0].position, pair[1].position, IDENTITY))
            .sum();
        assert!((length - PREDICTION_DISTANCE_PX).abs() < 0.01, "{length}");
        let toward = surface_distance(latest.position, looping[0].position, IDENTITY);
        assert!(
            surface_distance(
                tip.point.position,
                Point {
                    x: 4. + 396. * PREDICTION_DISTANCE_PX / toward,
                    y: 200. * PREDICTION_DISTANCE_PX / toward,
                },
                IDENTITY,
            ) < 0.01,
            "{:?}",
            tip.point
        );
    }

    fn point(x: f32, y: f32, elapsed_micros: u32) -> StrokePoint {
        crate::test_support::point(x, y, 0.5, elapsed_micros)
    }

    #[test]
    fn finalization_is_timestamp_based() {
        let points = [
            point(0.0, 0.0, 0),
            point(4.0, 0.0, 4_000),
            point(8.0, 0.0, 8_000),
            point(12.0, 0.0, 12_000),
        ];
        assert_eq!(finalized_count(&points, 0), 2);
        assert_eq!(finalized_count(&points[..3], 2), 2);
    }

    #[test]
    fn platform_prediction_is_interpolated_to_presentation_time() {
        let real = [point(0.0, 0.0, 0), point(10.0, 0.0, 10_000)];
        let predicted = [point(14.0, 0.0, 14_000), point(18.0, 0.0, 18_000)];
        let estimate = estimate_tip(
            &real,
            &predicted,
            16_000,
            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            InstantFeedbackConfig::default(),
        )
        .unwrap();
        assert_eq!(estimate.source, TipSource::Platform);
        assert!((estimate.point.position.x - 16.0).abs() < 0.001);
    }

    #[test]
    fn disabling_platform_prediction_uses_engine_even_when_platform_samples_exist() {
        let real = [
            point(-20., 0., 0),
            point(-10., 0., 10_000),
            point(0., 0., 20_000),
            point(10., 0., 30_000),
        ];
        let predicted = [point(14.0, 8.0, 34_000), point(18.0, 16.0, 38_000)];
        for enabled in [true, false] {
            let estimate = estimate_tip(
                &real,
                &predicted,
                38_000,
                [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                InstantFeedbackConfig {
                    use_platform_prediction: enabled,
                    ..InstantFeedbackConfig::default()
                },
            )
            .unwrap();
            assert_eq!(
                estimate.source,
                if enabled {
                    TipSource::Platform
                } else {
                    TipSource::Engine
                }
            );
            assert_eq!(
                estimate.point.position,
                Point {
                    // The default adaptive model may shorten a forecast with
                    // only 30 ms of history. It must still follow the real
                    // line at its honest output time, not the native bend.
                    x: if enabled {
                        18.0
                    } else {
                        10. + (estimate.point.elapsed_micros - 30_000) as f32 * 0.001
                    },
                    y: if enabled { 16.0 } else { 0.0 }
                }
            );
        }
    }

    #[test]
    fn engine_prediction_stops_at_a_reversal() {
        let real = [
            point(0.0, 0.0, 0),
            point(10.0, 0.0, 10_000),
            point(4.0, 0.0, 20_000),
        ];
        let estimate = estimate_tip(
            &real,
            &[],
            28_000,
            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            InstantFeedbackConfig::default(),
        )
        .unwrap();
        assert_eq!(estimate.source, TipSource::Real);
        assert_eq!(estimate.point.position, real[2].position);
    }

    #[test]
    fn engine_prediction_clamps_in_surface_pixels() {
        let real = [
            point(70., 0., 0),
            point(80., 0., 1_000),
            point(90., 0., 2_000),
            point(100., 0., 3_000),
        ];
        let estimate = estimate_tip(
            &real,
            &[],
            9_000,
            [16.0, 0.0, 0.0, 16.0, 0.0, 0.0],
            InstantFeedbackConfig {
                use_platform_prediction: false,
                ..InstantFeedbackConfig::default()
            },
        )
        .unwrap();
        assert_eq!(estimate.source, TipSource::Engine);
        assert!((estimate.point.position.x - 106.0).abs() < 0.001);
    }
}
