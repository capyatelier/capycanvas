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
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct GestureStep {
    pub(crate) part: GesturePart,
    pub(crate) stage: GestureStage,
    pub(crate) factor: f32,
    pub(crate) rotation_radians: f32,
    pub(crate) origin_logical: [f32; 2],
    pub(crate) scale_factor: f32,
}

#[derive(Default)]
pub(crate) struct TrackpadGesture {
    active: [bool; 2],
    scale: f32,
}

impl TrackpadGesture {
    pub(crate) fn step(&mut self, step: GestureStep) -> Option<RouterInput> {
        let slot = step.part as usize;
        let pinch = |phase, gesture_scale, rotation_radians| RouterInput::Pinch {
            phase,
            origin_logical: Some(step.origin_logical),
            delta_logical: [0., 0.],
            scale_factor: step.scale_factor,
            gesture_scale,
            rotation_radians,
        };
        match step.stage {
            GestureStage::Began => {
                let starts = !self.active.contains(&true);
                self.active[slot] = true;
                starts.then(|| {
                    self.scale = 1.;
                    pinch(GesturePhase::Begin, Some(1.), 0.)
                })
            }
            GestureStage::Changed if self.active[slot] => {
                self.scale = (self.scale * step.factor).max(0.01);
                Some(pinch(GesturePhase::Update, Some(self.scale), step.rotation_radians))
            }
            GestureStage::Changed => None,
            GestureStage::Ended => {
                let ends = std::mem::take(&mut self.active[slot]) && !self.active.contains(&true);
                ends.then(|| pinch(GesturePhase::End, None, 0.))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(part: GesturePart, stage: GestureStage, factor: f32, rotation_radians: f32) -> GestureStep {
        GestureStep { part, stage, factor, rotation_radians, origin_logical: [40., 30.], scale_factor: 2. }
    }

    fn shape(input: Option<RouterInput>) -> Option<(GesturePhase, Option<f32>, f32)> {
        match input? {
            RouterInput::Pinch { phase, gesture_scale, rotation_radians, origin_logical, scale_factor, .. } => {
                assert_eq!((origin_logical, scale_factor), (Some([40., 30.]), 2.));
                Some((phase, gesture_scale, rotation_radians))
            }
            _ => None,
        }
    }

    #[test]
    fn mob_6_trackpad_magnify_and_rotate_become_one_pinch_gesture() {
        let mut gesture = TrackpadGesture::default();
        let mut run = |part, stage, factor, rotation| shape(gesture.step(step(part, stage, factor, rotation)));
        assert_eq!(run(GesturePart::Scale, GestureStage::Changed, 2., 0.), None, "a change before its start is dropped");
        assert_eq!(run(GesturePart::Scale, GestureStage::Began, 1., 0.), Some((GesturePhase::Begin, Some(1.), 0.)));
        assert_eq!(run(GesturePart::Rotate, GestureStage::Began, 1., 0.), None, "rotation joins the running pinch");
        assert_eq!(run(GesturePart::Scale, GestureStage::Changed, 1.5, 0.), Some((GesturePhase::Update, Some(1.5), 0.)));
        assert_eq!(run(GesturePart::Rotate, GestureStage::Changed, 1., 0.25), Some((GesturePhase::Update, Some(1.5), 0.25)));
        assert_eq!(run(GesturePart::Scale, GestureStage::Changed, 2., 0.), Some((GesturePhase::Update, Some(3.), 0.)));
        assert_eq!(run(GesturePart::Scale, GestureStage::Ended, 1., 0.), None, "the pinch lasts while rotation continues");
        assert_eq!(run(GesturePart::Rotate, GestureStage::Ended, 1., 0.), Some((GesturePhase::End, None, 0.)));
        assert_eq!(run(GesturePart::Rotate, GestureStage::Began, 1., 0.), Some((GesturePhase::Begin, Some(1.), 0.)), "the next gesture starts at scale 1");
    }
}
