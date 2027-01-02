use super::{InstantFeedbackConfig, PredictionState, TipSource};
use crate::brush::{
    CurvePreview, DabGenerator, HeldStroke, LiftPreview, PositionField, has_completions, is_swept_contact,
    lock_dab_tail, scatters_clear_for_tip, scatters_clear_of_line, sharpens, taper_prediction,
};
use layer_core::{BrushSnapshot, StrokePoint};
use layer_render::Dab;

#[derive(Clone, Debug, Default)]
pub(crate) struct PreviewTip {
    pub prediction: PredictionState,
    pub curve_preview: CurvePreview,
    pub preview_taper: bool,
    pub frame_lift: Option<LiftPreview>,
    real: Option<f32>,
    real_only: Option<bool>,
    checked_ink: usize,
    ordered_scratch: Option<Box<crate::brush::ordered_filter::OrderedInputPipeline>>,
    predicted: Vec<StrokePoint>,
}

pub(crate) struct TipInput<'a> {
    pub real: &'a [StrokePoint],
    pub pending: &'a [StrokePoint],
    pub ink_changes: &'a [(u32, layer_core::StrokeInk)],
    pub platform: &'a [StrokePoint],
    pub brush: &'a BrushSnapshot,
    pub feedback: InstantFeedbackConfig,
    pub transform: [f32; 6],
    pub now: u32,
    pub requested: u32,
    pub ending: Option<u32>,
    pub boundary: bool,
    pub held: Option<&'a HeldStroke>,
    pub landing: Option<(&'a [Dab], f32)>,
    pub curve: Option<(layer_core::GuideCurve, Option<f64>, f64)>,
}

pub(crate) fn tip_times(feedback: InstantFeedbackConfig, latest: StrokePoint, elapsed: impl Fn(u64) -> u32,
    timestamp_ns: Option<u64>, presentation_timestamp_ns: Option<u64>) -> (u32, u32) {
    let fallback = timestamp_ns.map(|timestamp| timestamp.saturating_add(u64::from(feedback.prediction_horizon_micros).saturating_mul(1_000)));
    let requested = presentation_timestamp_ns.filter(|_| feedback.use_platform_prediction).or(fallback).map(&elapsed)
        .unwrap_or_else(|| latest.elapsed_micros.saturating_add(feedback.prediction_horizon_micros));
    (timestamp_ns.map(elapsed).unwrap_or(latest.elapsed_micros), requested)
}

impl PreviewTip {
    pub fn reset_placement(&mut self) { self.real_only = None; self.checked_ink = 0; }
    pub fn reset_prediction(&mut self) { self.prediction = PredictionState::default(); self.reset_placement(); }

    pub fn build(&mut self, generator: &DabGenerator, input: TipInput<'_>, start: usize, output: &mut Vec<Dab>) -> Option<TipSource> {
        if let (Some(ready), Some((landing, path_diameters))) = (input.ending, input.landing) {
            let hidden = generator.preview_model(input.brush, input.real, true).map_or(0., |model| {
                self.curve_preview.land(input.now, ready, model);
                self.curve_preview.remaining()
            });
            if input.brush.active_second_brush().is_some() || sharpens(input.brush) {
                let main_d = input.brush.diameter.max(0.01);
                let second_d = input.brush.active_second_brush().map_or(main_d, |s| s.resolved_diameter(input.brush.resolved_diameter()).max(0.01));
                let reach = path_diameters * main_d - hidden;
                output.extend(landing.iter().filter(|dab| {
                    hidden <= 0. || dab.contact[2] * if dab.is_second_tip() { second_d } else { main_d } <= reach
                }));
            } else {
                output.extend_from_slice(&landing[..revealed(landing, hidden)]);
            }
            return None;
        }
        let now = if input.ending.is_some() || input.boundary {
            input.real.last()?.elapsed_micros
        } else {
            input.now
        };
        let lift = self.frame_lift.take();
        let pending_start = input.real.len().saturating_sub(input.pending.len());
        generator.preview_lift(
            input.brush,
            input.pending,
            pending_start,
            input.ink_changes,
            input.ending.is_some(),
            now,
            lift,
            start,
            output,
            |tip, frozen, output| {
                self.real = None;
                let source = if frozen { None } else { self.build_main(generator, tip, &input, start, output) };
                generator.preview_corners(tip, &output[start..], input.brush);
                if let Some(held) = input.held {
                    held.present(tip, input.brush, input.transform[0].hypot(input.transform[1]), self.real.take(), start, output);
                } else {
                    tip.drain_preview_corners(output);
                }
                tip.drain_second_preview(output);
                source
            },
        )
    }

    fn build_main(
        &mut self,
        generator: &DabGenerator,
        tip: &mut DabGenerator,
        input: &TipInput<'_>,
        start: usize,
        output: &mut Vec<Dab>,
    ) -> Option<TipSource> {
        let latest = *input.real.last()?;
        let pending_start = input.real.len().saturating_sub(input.pending.len());
        let wide = self.real_only.get_or_insert_with(|| scatters_clear_of_line(input.brush));
        if !*wide {
            let tail = input.ink_changes.get(self.checked_ink..).unwrap_or(input.ink_changes);
            self.checked_ink = input.ink_changes.len();
            let child = input.brush.active_second_brush()
                .filter(|s| s.join.paints_outside_main() && tail.iter().any(|(_, i)| i.linked.has_placement()))
                .map(|s| s.resolved_brush(input.brush));
            *wide = generator.has_wide_placement(input.brush) || tail.iter().any(|(_, i)| {
                (i.tip.has_placement() && scatters_clear_for_tip(input.brush, i.tip))
                    || child.as_ref().is_some_and(|c| i.linked.has_placement() && scatters_clear_for_tip(c, i.linked))
            });
        }
        if *wide {
            self.predicted.clear();
            self.preview_taper = false;
            tip.append_points_with_ink_checked(input.pending, pending_start, input.ink_changes, &[], input.brush, false, output, |_, _| true);
            self.real = Some(tip.modeled_length());
            tip.flush_contact(input.brush, output);
            return None;
        }
        let mut estimate = if input.feedback.enabled && input.ending.is_none() && !input.boundary {
            self.prediction.estimate_for(input.real, input.platform, input.requested, input.now, input.transform, input.feedback)
        } else { None };
        self.predicted.clear();
        if input.ending.is_none() {
            if let Some(est) = estimate {
                self.predicted.extend(self.prediction.preview_points(latest, input.platform, est));
                if let Some((curve, prog, tol_doc)) = input.curve && !self.predicted.is_empty() {
                    let (mut prev_t, mut prev) = (prog.unwrap_or_else(|| curve.follow(None, latest.position)), latest);
                    for mut pt in std::mem::take(&mut self.predicted) {
                        let next_t = curve.follow(Some(prev_t), pt.position);
                        pt.position = curve.at(next_t);
                        for (u, pos) in curve.between(prev_t, next_t, tol_doc) {
                            self.predicted.push(StrokePoint { position: pos, ..crate::brush::interpolate_point(prev, pt, u) });
                        }
                        self.predicted.push(pt);
                        (prev_t, prev) = (next_t, pt);
                    }
                    if let Some(&point) = self.predicted.last() { estimate = Some(super::TipEstimate { point, ..est }); }
                }
            }
            self.preview_taper = estimate.is_some_and(|estimate| estimate.source != TipSource::Real);
        }
        if tip.is_ordered() {
            tip.preview_ordered(&mut self.ordered_scratch, input.pending, pending_start, input.ink_changes, &self.predicted, input.brush, output);
            return estimate.filter(|_| input.ending.is_none()).map(|e| e.source);
        }
        let has_field = if let Some(model) = generator.preview_model(input.brush, input.real, input.ending.is_some()).filter(|_| input.feedback.enabled) {
            if let Some(ready) = input.ending {
                self.curve_preview.land(input.now, ready, model);
            } else {
                self.curve_preview.observe(input.now, model, &input.brush.stabilization, &self.predicted);
            }
            self.curve_preview.is_present()
        } else { false };
        let field = has_field.then_some(&self.curve_preview as &dyn PositionField);
        let swept = is_swept_contact(input.brush);
        let prediction_start = output.len();
        for (offset, point) in input.pending.iter().copied().enumerate() {
            tip.advance_ink(pending_start + offset, input.ink_changes, input.brush);
            tip.append_preview(point, input.brush, field, output);
        }
        self.real = Some(tip.modeled_length());
        if has_completions(input.brush) {
            tip.flush_contact(input.brush, output);
        }
        if has_field {
            let extra_start = output.len();
            let taper_start = tip.modeled_position().unwrap_or(latest.position);
            if let Some(point) = self.curve_preview.endpoint(latest) {
                tip.append_continuation(point, input.brush, &self.curve_preview, output);
            }
            tip.flush_contact(input.brush, output);
            if swept && let Some(endpoint) = tip.modeled_position() {
                tip.reach_endpoint(endpoint, start, self.preview_taper, input.brush, output);
            }
            if swept && self.preview_taper && input.ending.is_none() {
                taper_prediction(&mut output[extra_start..], taper_start, 1.);
            }
            return estimate.filter(|_| input.ending.is_none()).map(|estimate| estimate.source);
        }
        let Some(estimate) = estimate else {
            tip.flush_contact(input.brush, output);
            return None;
        };
        let predicted_dab_start = output.len();
        let taper_start = tip.modeled_position().unwrap_or(latest.position);
        let taper = estimate.source != TipSource::Real;
        for point in self.predicted.iter().copied() {
            tip.append_preview(point, input.brush, field, output);
        }
        // Flush the actual swept endpoint just as finalization does. Coverage
        // by an earlier, wider contact is not the final pressure/pose.
        tip.flush_contact(input.brush, output);
        let modeled_endpoint = tip.modeled_position().unwrap_or(latest.position);
        let endpoint = estimate.point.position;
        if swept && input.brush.stabilization.strength == 0. {
            lock_dab_tail(&mut output[prediction_start..], modeled_endpoint, endpoint);
            tip.reach_endpoint(endpoint, start, taper, input.brush, output);
        }
        if swept && taper {
            taper_prediction(&mut output[predicted_dab_start..], taper_start, 1.);
        }
        (output.len() > start).then_some(estimate.source)
    }
}

fn revealed(dabs: &[Dab], hidden: f32) -> usize {
    if hidden <= 0. {
        return dabs.len();
    }
    let mut travel = 0.;
    dabs.iter()
        .rposition(|dab| {
            travel += dab.motion[0].hypot(dab.motion[1]);
            travel > hidden
        })
        .map_or(0, |index| index + 1)
}
