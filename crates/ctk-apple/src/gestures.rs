use ctk_runtime::router::RouterInput;
use ctk_runtime::state::GesturePhase;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GesturePart {
    Scale,
    Rotate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GestureStage {
    Began,
    Changed,
    Ended,
    Cancelled,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct GestureStep {
    pub(crate) part: GesturePart,
    pub(crate) stage: GestureStage,
    pub(crate) factor: f32,
    pub(crate) rotation_radians: f32,
    pub(crate) origin_logical: [f32; 2],
    pub(crate) scale_factor: f32,
    pub(crate) time_ns: u64,
    pub(crate) explicit_end: bool,
}

#[derive(Default)]
pub(crate) struct TrackpadGesture {
    active: [bool; 2],
    scale: f32,
    cancelled: bool,
    explicit_end: bool,
}

impl TrackpadGesture {
    fn apply(&mut self, factor: f32) -> f32 {
        if factor.is_finite() && factor > 0. { self.scale = (self.scale * factor).max(0.01); }
        self.scale
    }

    pub(crate) fn step(&mut self, step: GestureStep) -> [Option<RouterInput>; 2] {
        let slot = step.part as usize;
        let moved = (step.factor.is_finite() && step.factor > 0. && (step.factor - 1.).abs() > 1e-6) || step.rotation_radians != 0.;
        let pinch = |phase, gesture_scale, rotation_radians, explicit_end| RouterInput::Pinch {
            phase, origin_logical: Some(step.origin_logical), delta_logical: [0., 0.],
            scale_factor: step.scale_factor, gesture_scale, rotation_radians, time_ns: step.time_ns, explicit_end,
        };
        match step.stage {
            GestureStage::Began => {
                let starts = !self.active.contains(&true);
                self.active[slot] = true;
                if starts {
                    (self.scale, self.cancelled, self.explicit_end) = (1., false, step.explicit_end);
                    let update = moved.then(|| {
                        let scale = self.apply(step.factor);
                        pinch(GesturePhase::Update, Some(scale), step.rotation_radians, self.explicit_end)
                    });
                    [Some(pinch(GesturePhase::Begin, Some(1.), 0., self.explicit_end)), update]
                } else {
                    let update = moved.then(|| {
                        let scale = self.apply(step.factor);
                        pinch(GesturePhase::Update, Some(scale), step.rotation_radians, self.explicit_end)
                    });
                    [update, None]
                }
            }
            GestureStage::Changed if self.active[slot] => {
                let scale = self.apply(step.factor);
                [Some(pinch(GesturePhase::Update, Some(scale), step.rotation_radians, self.explicit_end)), None]
            }
            GestureStage::Changed => [None, None],
            GestureStage::Ended | GestureStage::Cancelled => {
                if !std::mem::take(&mut self.active[slot]) { return [None, None]; }
                let cancelled = step.stage == GestureStage::Cancelled;
                self.cancelled |= cancelled;
                let update = (!self.cancelled && moved).then(|| {
                    let scale = self.apply(step.factor);
                    pinch(GesturePhase::Update, Some(scale), step.rotation_radians, self.explicit_end)
                });
                if self.active.contains(&true) { return [update, None]; }
                let phase = if std::mem::take(&mut self.cancelled) { GesturePhase::Cancel } else { GesturePhase::End };
                [update, Some(pinch(phase, None, 0., self.explicit_end))]
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(part: GesturePart, stage: GestureStage, factor: f32, rotation_radians: f32) -> GestureStep {
        GestureStep { part, stage, factor, rotation_radians, origin_logical: [40., 30.], scale_factor: 2., time_ns: 10, explicit_end: true }
    }

    fn shapes(inputs: [Option<RouterInput>; 2]) -> Vec<(GesturePhase, Option<f32>, f32)> {
        inputs.into_iter().flatten().map(|input| match input {
            RouterInput::Pinch { phase, gesture_scale, rotation_radians, origin_logical, scale_factor, .. } => {
                assert_eq!((origin_logical, scale_factor), (Some([40., 30.]), 2.));
                (phase, gesture_scale, rotation_radians)
            }
            other => panic!("unexpected {other:?}"),
        }).collect()
    }

    #[test]
    fn mob_6_trackpad_magnify_and_rotate_become_one_pinch_gesture() {
        let mut gesture = TrackpadGesture::default();
        let mut run = |part, stage, factor, rotation| shapes(gesture.step(step(part, stage, factor, rotation)));
        assert_eq!(run(GesturePart::Scale, GestureStage::Changed, 2., 0.), [], "a change before its start is dropped");
        assert_eq!(run(GesturePart::Scale, GestureStage::Began, 1., 0.), [(GesturePhase::Begin, Some(1.), 0.)]);
        assert_eq!(run(GesturePart::Rotate, GestureStage::Began, 1., 0.), [], "rotation joins the running pinch");
        assert_eq!(run(GesturePart::Scale, GestureStage::Changed, 1.5, 0.), [(GesturePhase::Update, Some(1.5), 0.)]);
        assert_eq!(run(GesturePart::Rotate, GestureStage::Changed, 1., 0.25), [(GesturePhase::Update, Some(1.5), 0.25)]);
        assert_eq!(run(GesturePart::Scale, GestureStage::Changed, 2., 0.), [(GesturePhase::Update, Some(3.), 0.)]);
        assert_eq!(run(GesturePart::Scale, GestureStage::Ended, 1., 0.), [], "the pinch lasts while rotation continues");
        assert_eq!(run(GesturePart::Rotate, GestureStage::Ended, 1., 0.), [(GesturePhase::End, None, 0.)]);
        assert_eq!(run(GesturePart::Rotate, GestureStage::Began, 1., 0.), [(GesturePhase::Begin, Some(1.), 0.)], "the next gesture starts at scale 1");
    }

    #[test]
    fn trackpad_gesture_preserves_cancellation_and_edge_increments() {
        let mut gesture = TrackpadGesture::default();
        let mut run = |part, stage, factor, rotation| shapes(gesture.step(step(part, stage, factor, rotation)));
        assert_eq!(run(GesturePart::Scale, GestureStage::Began, 0.9, 0.), [
            (GesturePhase::Begin, Some(1.), 0.),
            (GesturePhase::Update, Some(0.9), 0.),
        ]);
        assert_eq!(run(GesturePart::Rotate, GestureStage::Began, 1., 0.1), [(GesturePhase::Update, Some(0.9), 0.1)]);
        assert_eq!(run(GesturePart::Scale, GestureStage::Cancelled, 0.8, 0.), []);
        assert_eq!(run(GesturePart::Rotate, GestureStage::Ended, 1., 0.2), [(GesturePhase::Cancel, None, 0.)]);

        assert_eq!(run(GesturePart::Scale, GestureStage::Began, 1., 0.), [(GesturePhase::Begin, Some(1.), 0.)]);
        assert_eq!(run(GesturePart::Scale, GestureStage::Ended, 0.6, 0.), [
            (GesturePhase::Update, Some(0.6), 0.),
            (GesturePhase::End, None, 0.),
        ]);
    }
}
