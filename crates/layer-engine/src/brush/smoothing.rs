use layer_core::{BrushStabilization, Point, StrokePoint};

const MAX_TIME_SECONDS: f64 = 0.2;
const INTERVAL_RESPONSE_SECONDS: f64 = 0.015;

mod curve;
mod preview;
pub(crate) use curve::FieldTime;
pub(crate) use preview::{CurveModel, PositionField, CurvePreview, pen_up_settlement_micros};

#[derive(Clone, Debug, Default)]
pub(super) struct PositionSmoother {
    previous: Option<StrokePoint>,
    sample: Option<(Point, f32)>,
    interval: f64,
    curve: Option<curve::Curve>,
}
impl PositionSmoother {
    pub(super) fn previous(&self) -> Option<StrokePoint> { self.previous }
    pub(super) fn settled_position(&self) -> Option<Point> {
        self.curve.as_ref().map(|curve| curve.latest().position)
    }
    pub(super) fn observe(&mut self, point: StrokePoint) { self.previous = Some(point); }
    pub(super) fn lift(&self, point: StrokePoint) -> StrokePoint {
        self.previous.map_or(point, |last| StrokePoint { pressure: last.pressure, ..point })
    }
    pub(super) fn preview_model(&self, settings: &BrushStabilization, real: &[StrokePoint], ending: bool, landing: Option<(Point, f32)>) -> Option<CurveModel> {
        CurveModel::from_smoother(self.clone(), settings, real, ending, landing)
    }
    pub(super) fn append(&mut self, point: StrokePoint, settings: &BrushStabilization) -> (Point, f32) {
        let previous = self.previous.replace(point);
        let raw = (point.position, point.pressure);
        if settings.strength == 0. {
            self.sample = Some(raw);
            return raw;
        }
        let elapsed = previous.map_or(0., |p| f64::from(point.elapsed_micros.saturating_sub(p.elapsed_micros)) * 1e-6);
        if elapsed > 0. {
            let response = -(-elapsed/INTERVAL_RESPONSE_SECONDS).exp_m1();
            self.interval = if self.interval == 0. { elapsed } else { self.interval+response*(elapsed-self.interval) };
        }
        let tau = f64::from(settings.strength)*MAX_TIME_SECONDS;
        let Some(last) = self.sample else {
            self.sample = Some(raw);
            self.curve = Some(curve::Curve::new(point));
            return raw;
        };
        let next = if elapsed == 0. {
            if previous.is_some_and(|p| p.elapsed_micros > 0) {
                self.curve.as_mut().unwrap().append(point, curve::calibrated_support(tau, self.interval));
                last
            } else {
                self.curve = Some(curve::Curve::new(point));
                raw
            }
        } else {
            self.curve.as_mut().unwrap().append(point, curve::calibrated_support(tau, self.interval))
        };
        self.sample = Some(next);
        next
    }
    pub(super) fn completion_model(&self) -> Option<CurveModel> {
        self.curve
            .as_ref()
            .filter(|curve| curve.latest().elapsed_micros > 0)
            .cloned()
            .map(CurveModel::completion)
    }
    pub(super) fn take_completion_model(&mut self) -> Option<CurveModel> {
        self.curve.take().filter(|curve| curve.latest().elapsed_micros > 0).map(CurveModel::completion)
    }
    pub(super) fn curve_sample(&self, time: f64) -> Option<(Point, f32)> { self.curve.as_ref().map(|c| c.sample(time)) }
    pub(super) fn retain_from(&mut self, time: u32) { if let Some(curve) = &mut self.curve { curve.retain_from(time); } }
    pub(super) fn at(&self, time: f64) -> FieldTime {
        self.curve.as_ref().map_or(FieldTime { time, clock: 0., rate: 0. }, |curve| curve.at(time))
    }
    pub(super) fn acceleration_bound(&self, begin: FieldTime, end: FieldTime) -> f64 {
        self.curve.as_ref().map_or(0., |curve| curve.acceleration_bound(begin, end))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::point;

    fn filter(points: &[StrokePoint], settings: BrushStabilization) -> Vec<Point> {
        let mut smoother = PositionSmoother::default();
        points.iter().map(|&p| smoother.append(p, &settings).0).collect()
    }

    #[test]
    fn disabled_and_untimed_paths_preserve_every_position() {
        let points: Vec<_> = (0..30).map(|i| point(i as f32, (i % 3) as f32, 1., i * 4000)).collect();
        let settings = BrushStabilization { strength: 0., ..Default::default() };
        assert_eq!(filter(&points, settings), points.iter().map(|p| p.position).collect::<Vec<_>>());
        let untimed: Vec<_> = points.iter().map(|&p| StrokePoint { elapsed_micros: 0, ..p }).collect();
        let settings = BrushStabilization { strength: 1., ..Default::default() };
        assert_eq!(filter(&untimed, settings), untimed.iter().map(|p| p.position).collect::<Vec<_>>());
    }

    #[test]
    fn duplicate_timed_release_does_not_jump_to_the_raw_pen_position() {
        let points = [point(0., 0., 1., 0), point(100., 0., 1., 4000), point(100., 0., 0., 4000)];
        let output = filter(&points, BrushStabilization { strength: 1., ..Default::default() });
        assert_eq!(output[1], output[2]);
        assert!(output[2].x < 10.);
    }

    #[test]
    fn curve_fit_is_causal_across_strengths_and_input_rates() {
        for interval in [1000, 4000, 8333, 16000] {
            let points: Vec<_> = (0..300).map(|i| point(i as f32, (i as f32 * 0.17).sin() * 20., 1., i * interval)).collect();
            for strength in [0.01, 0.06, 0.3, 0.5, 1.] {
                let settings = BrushStabilization { strength, ..Default::default() };
                let fitted = filter(&points, settings);
                for end in [80, 120, 160] { assert_eq!(filter(&points[..end], settings), fitted[..end]); }
            }
        }
    }

    #[test]
    fn subdividing_a_landing_evaluates_each_split_clock_once() {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        brush.stabilization.strength = 0.1;
        let mut generator = crate::brush::DabGenerator::new(layer_core::color::RgbSpace::Srgb);
        let mut dabs = Vec::new();
        for i in 0..=24 {
            let u = i as f32 / 24.;
            generator.append(point(300. * (1. - (1. - 2. * u).abs()), 40. * u, 1., i * 4167), &brush, &mut dabs);
        }
        let counts = || (curve::CLOCKS.with(std::cell::Cell::get), curve::SAMPLES.with(std::cell::Cell::get));
        let before = counts();
        generator.finish(&brush, &mut dabs);
        let (clocks, samples) = (counts().0 - before.0, counts().1 - before.1);
        assert!(samples >= 8, "{samples} samples");
        assert!(clocks <= 2 * samples + 1, "{clocks} clock evaluations for {samples} samples");
    }

    #[test]
    fn smoothing_is_independent_of_speed_and_view_scale() {
        let points = |speed: f32| (0..300).map(|i| point(i as f32 * 0.004 * speed, 0., 1., i * 4000)).collect::<Vec<_>>();
        let settings = BrushStabilization { strength: 0.25, ..Default::default() };
        let slow = filter(&points(60.), settings);
        let fast = filter(&points(1200.), settings);
        for (a, b) in slow.iter().zip(&fast) { assert!((a.x * 20. - b.x).abs() < 0.001); }
        let zoomed = filter(&points(60.), BrushStabilization { input_scale: 2., ..settings });
        assert_eq!(slow, zoomed);
    }

    #[test]
    fn equal_zero_timestamps_followed_by_timed_sample_never_snap_back_to_origin() {
        let points = [
            point(0., 0., 0.5, 0),
            point(25., 0., 0.6, 0),
            point(50., 0., 0.7, 0),
            point(60., 0., 0.7, 1000),
            point(70., 0., 0.7, 2000),
        ];
        let output = filter(&points, BrushStabilization { strength: 0.1, ..Default::default() });
        for pair in output.windows(2) {
            assert!(pair[1].x >= pair[0].x - 1e-3, "smoothed x snapped backwards: {output:?}");
        }
    }

}
